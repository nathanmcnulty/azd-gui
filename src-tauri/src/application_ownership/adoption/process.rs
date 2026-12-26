//! The borrowed callbacks stay on the transaction thread. A joined I/O
//! thread owns the child and its Tokio runtime, even inside a current-thread
//! wizard runtime. No detached work can outlive the project exclusion.
use super::{
    protocol::{exchange, Request},
    *,
};
use crate::command_runner::attach_process_tree;
use std::{
    fs,
    io::Write,
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::PathBuf,
    process::Stdio,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
};
use tokio::{process::Command, time::timeout};

const BOOTSTRAP: &[u8] = include_bytes!("../../adoption_worker.ps1");
const LEGACY_BOOTSTRAP: &[u8] = include_bytes!("../../legacy_worker.ps1");
const RUNTIME_FILES: [&str; 6] = [
    "pwsh",
    "System.Management.Automation.dll",
    "Microsoft.PowerShell.Commands.Utility.dll",
    "Microsoft.PowerShell.Commands.Management.dll",
    "Microsoft.CodeAnalysis.dll",
    "Microsoft.CodeAnalysis.CSharp.dll",
];

#[path = "runtime.rs"]
mod runtime;

// Only a validated installation can issue a single-use worker. The
// reviewed package is owned here and never reopened from project paths.
pub(crate) struct Provision {
    runtime: Arc<runtime::Runtime>,
    producer: Producer,
}

impl Provision {
    #[cfg(test)]
    pub(crate) fn migration_fixture() -> Self {
        let path = PathBuf::from(std::env::var_os("AZD_GUI_TEST_LEGACY_PIN_DIR").unwrap());
        let bytes = legacy::FIXTURE.map(|(name, len, expected)| {
            let bytes = fs::read(path.join(name)).unwrap();
            assert_eq!(bytes.len(), len);
            assert_eq!(hash(&bytes), expected);
            bytes
        });
        Self {
            runtime: runtime::fixture(),
            producer: Producer(bytes),
        }
    }
    fn new(runtime: Option<Arc<runtime::Runtime>>, assets: [Vec<u8>; 4]) -> Option<Self> {
        let runtime = runtime?;
        runtime.check()?;
        Some(Self {
            runtime,
            producer: Producer::pinned(assets)?,
        })
    }

    #[cfg(not(test))]
    pub(crate) fn enroll(app: &tauri::AppHandle) -> Option<Self> {
        use tauri::Manager;
        let installation = app.path().resource_dir().ok()?.join("application-adoption");
        let app_data = app.path().app_data_dir().ok()?;
        let runtime = runtime::Runtime::enroll(&installation, &app_data)?;
        Self::from_reviewed_package(runtime, &installation.join("producer"))
    }

    // The host supplies a validated runtime and an independently staged
    // package directory. Keep only the bounded, pinned bytes after admission.
    fn from_reviewed_package(runtime: Arc<runtime::Runtime>, package: &Path) -> Option<Self> {
        let package = Root::open(package).ok()?;
        let assets: Vec<_> = ASSETS
            .iter()
            .map(|&(name, length, _)| {
                let file = package.file(name).ok()?;
                crate::component_provenance::bounded_bytes(file, length as u64).ok()
            })
            .collect::<Option<_>>()?;
        Self::new(Some(runtime), assets.try_into().ok()?)
    }

    pub(in crate::application_ownership) fn issue(self) -> Option<(Producer, Worker)> {
        self.runtime.check()?;
        Some((
            self.producer,
            Worker {
                runtime: self.runtime,
                used: AtomicBool::new(false),
                budget: Duration::from_secs(20),
                #[cfg(test)]
                fixture: None,
                #[cfg(test)]
                pid: std::sync::atomic::AtomicU32::new(0),
                #[cfg(test)]
                clean_response: AtomicBool::new(false),
            },
        ))
    }
}

pub(in crate::application_ownership) struct Worker {
    runtime: Arc<runtime::Runtime>,
    used: AtomicBool,
    budget: Duration,
    #[cfg(test)]
    fixture: Option<&'static str>,
    #[cfg(test)]
    pid: std::sync::atomic::AtomicU32,
    #[cfg(test)]
    clean_response: AtomicBool,
}

fn measure(path: &Path) -> Option<String> {
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 64 * 1024 * 1024 {
        return None;
    }
    let mut bytes = Vec::new();
    fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .ok()?
        .take(meta.len() + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 == meta.len()).then(|| hash(&bytes))
}

fn stage(root: &Path, name: &str, bytes: &[u8]) -> Option<()> {
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o400)
        .open(root.join(name))
        .ok()?;
    file.write_all(bytes).ok()
}

impl Worker {
    fn prepare(&self, producer: &Producer, decision: &Decision) -> Option<tempfile::TempDir> {
        let dir = self.runtime.workspace(Path::new(&decision.project_root))?;
        let pins = if decision.migration.is_some() {
            legacy::assets()?
        } else {
            ASSETS
        };
        for ((name, bytes), (_, length, expected)) in producer.files().zip(pins) {
            if bytes.len() != length || hash(bytes) != expected {
                return None;
            }
            stage(dir.path(), name, bytes)?;
        }
        let bootstrap = if decision.migration.is_some() {
            if !decision.approved || decision.expected_state_sha256 != "absent" {
                return None;
            }
            LEGACY_BOOTSTRAP
        } else {
            BOOTSTRAP
        };
        stage(dir.path(), "worker.ps1", bootstrap)?;
        #[cfg(test)]
        if let Some(script) = self.fixture {
            stage(
                dir.path(),
                "fixture.ps1",
                tests::PEER.replace("SCENARIO", script).as_bytes(),
            )?;
        }
        Some(dir)
    }

    async fn run(
        &self,
        dir: &Path,
        operation: Uuid,
        decision: &Decision,
        owner: mpsc::Sender<Request>,
        start: Instant,
    ) -> Option<Response> {
        let entry = "worker.ps1";
        #[cfg(test)]
        let entry = if self.fixture.is_some() {
            "fixture.ps1"
        } else {
            entry
        };
        let (executable, dir) = self.runtime.launch_for(dir, decision.migration.is_some())?;
        let mut command = Command::new(executable);
        command
            .env_clear()
            .current_dir(&dir)
            .env("HOME", &dir)
            .env("TMPDIR", &dir)
            .env("XDG_CACHE_HOME", &dir)
            .env("DOTNET_CLI_HOME", &dir)
            .env("DOTNET_EnableDiagnostics", "0")
            .env("POWERSHELL_TELEMETRY_OPTOUT", "1")
            .env("POWERSHELL_UPDATECHECK", "Off")
            .env("PSModulePath", "")
            .env("PATH", "")
            .env("LANG", "C.UTF-8")
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
            .arg(dir.join(entry))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        let parent = std::process::id();
        // SAFETY: only async-signal-safe Linux syscalls between fork and exec.
        // Recheck ppid to close the parent-death race before prctl.
        unsafe {
            command.pre_exec(move || {
                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                    || libc::getppid() as u32 != parent
                {
                    return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
                }
                Ok(())
            });
        }
        self.budget.checked_sub(start.elapsed())?;
        #[cfg(test)]
        tests::record_spawn_attempt(&decision.project_root);
        let mut child = command.spawn().ok()?;
        #[cfg(test)]
        self.pid
            .store(child.id().unwrap_or_default(), Ordering::Release);
        let tree = attach_process_tree(&mut child).ok().flatten();
        let remaining = self.budget.saturating_sub(start.elapsed());
        let result = timeout(remaining, async {
            tree.as_ref()?;
            self.runtime.check()?;
            let result = exchange(
                child.stdin.take()?,
                child.stdout.take()?,
                child.id()?,
                operation,
                decision,
                owner,
            )
            .await?;
            child.wait().await.ok()?.success().then_some(result)
        })
        .await
        .ok()
        .flatten();
        #[cfg(test)]
        self.clean_response
            .store(result.is_some(), Ordering::Release);
        drop(tree);
        if result.is_none() {
            let _ = child.start_kill();
            if child.wait().await.is_err() {
                return Some(Response::CommitUncertain {});
            }
        }
        result
    }
}

impl Checkpoint for Worker {
    fn apply(
        &self,
        producer: &Producer,
        decision: &Decision,
        operation: Uuid,
        read: &mut dyn FnMut(&Decision) -> Option<Value>,
        recheck: &mut dyn FnMut(&Decision) -> bool,
    ) -> Option<Response> {
        let start = Instant::now();
        if self.used.swap(true, Ordering::AcqRel) || operation.is_nil() {
            return Some(Response::FailedBeforeCommit {});
        }
        let Some(dir) = self.prepare(producer, decision) else {
            return Some(Response::FailedBeforeCommit {});
        };
        let (sender, receiver) = mpsc::channel(); // One outstanding request, at most two total.
        let mut consumed = false;
        let result = std::thread::scope(|scope| {
            let handle = std::thread::Builder::new()
                .spawn_scoped(scope, move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .ok()?;
                    runtime.block_on(self.run(dir.path(), operation, decision, sender, start))
                })
                .ok()?;
            for request in receiver {
                if start.elapsed() >= self.budget {
                    break;
                }
                match request {
                    Request::Read(reply) => {
                        let Some(value) = read(decision) else {
                            break;
                        };
                        if reply.send(value).is_err() {
                            break;
                        }
                    }
                    Request::Recheck(reply) => {
                        consumed = recheck(decision);
                        // Mark consumption even if delivery fails or the timer fires.
                        if start.elapsed() >= self.budget || reply.send(consumed).is_err() {
                            break;
                        }
                    }
                }
            }
            handle.join().unwrap_or(Some(Response::CommitUncertain {}))
        });
        result.or(Some(if consumed {
            Response::CommitUncertain {}
        } else {
            Response::FailedBeforeCommit {}
        }))
    }
}

#[cfg(test)]
#[path = "process_tests.rs"]
pub(super) mod tests;
