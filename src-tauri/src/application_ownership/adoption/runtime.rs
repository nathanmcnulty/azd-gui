//! Linux x64 only. An installer must independently
//! admit the exact Core 7.6 distribution, immutable for the lifetime of
//! this lease, and reserve scratch exclusively for the host. Identity
//! checks detect drift; they cannot sandbox a hostile same-uid installer.
use super::*;
use std::{collections::BTreeMap, os::fd::AsRawFd};

const DISTRIBUTION_SHA256: &str =
    "f276b24e7114d2d30f0db09a1940d494bb377adc7e2a8591218f8b68b2089688";
const BOOTSTRAP_SHA256: &str = "ce08514d6f9c3a55d250bd6f7228bc1a882842ab0bc0288f2ffe5e4d53a13ac1";

// Intentionally sealed. Neither renderer data nor local discovery can
// supply an approval. Expected bytes come from the independent admission.
struct Admission {
    executable: PathBuf,
    distribution_sha256: String,
    scratch: PathBuf,
}

fn trusted(meta: &fs::Metadata) -> bool {
    // SAFETY: geteuid has no preconditions.
    (meta.uid() == 0 || meta.uid() == unsafe { libc::geteuid() }) && meta.mode() & 0o7022 == 0
}

struct Directory {
    path: PathBuf,
    root: Root,
}

impl Directory {
    fn open(path: PathBuf, private: bool) -> Option<Self> {
        if !path.is_absolute()
            || path.canonicalize().ok()?.as_os_str() != path.as_os_str()
            || !path.ancestors().all(|part| {
                part.symlink_metadata()
                    .is_ok_and(|m| m.is_dir() && trusted(&m))
            })
        {
            return None;
        }
        let root = Root::open(&path).ok()?;
        let meta = root.directory().metadata().ok()?;
        // SAFETY: geteuid has no preconditions.
        if private && (meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o7777 != 0o700) {
            return None;
        }
        Some(Self { path, root })
    }

    fn check(&self, private: bool) -> Option<()> {
        let current = Self::open(self.path.clone(), private)?;
        let a = self.root.directory().metadata().ok()?;
        let b = current.root.directory().metadata().ok()?;
        (a.dev() == b.dev() && a.ino() == b.ino()).then_some(())
    }
}

#[derive(PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    changed: (i64, i64),
    size: u64,
    mode: u32,
}

fn stamp(meta: &fs::Metadata) -> Stamp {
    Stamp {
        device: meta.dev(),
        inode: meta.ino(),
        changed: (meta.ctime(), meta.ctime_nsec()),
        size: meta.len(),
        mode: meta.mode(),
    }
}

type Inventory = BTreeMap<String, Stamp>;

fn inventory(home: &Path) -> Option<Inventory> {
    let mut entries = Inventory::new();
    let mut pending = vec![home.to_owned()];
    let mut total = 0u64;
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(dir).ok()? {
            let path = item.ok()?.path();
            let relative = path.strip_prefix(home).ok()?.to_str()?.to_owned();
            let meta = path.symlink_metadata().ok()?;
            if entries.len() >= 4096 || relative.len() > 1024 || !trusted(&meta) {
                return None;
            }
            if meta.is_dir() {
                pending.push(path);
            } else if !meta.is_file() || meta.nlink() != 1 || meta.len() > 64 * 1024 * 1024 {
                return None;
            }
            total = total.checked_add(meta.len())?;
            if total > 512 * 1024 * 1024 || entries.insert(relative, stamp(&meta)).is_some() {
                return None;
            }
        }
    }
    Some(entries)
}

fn disjoint(a: &Path, b: &Path) -> bool {
    !a.starts_with(b) && !b.starts_with(a)
}

pub(super) struct Runtime {
    home: Directory,
    scratch: Directory,
    exe: fs::File,
    inventory: Inventory,
    measurements: [String; RUNTIME_FILES.len()],
    _scratch_dir: Option<tempfile::TempDir>,
}

impl Runtime {
    pub(super) fn enroll(installation: &Path, app_data: &Path) -> Option<Arc<Self>> {
        Directory::open(app_data.to_owned(), false)?;
        let scratch = tempfile::Builder::new()
            .prefix("application-adoption-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(app_data)
            .ok()?;
        let mut runtime = Self::validate(Admission {
            executable: installation.join("powershell-7.6.6/pwsh"),
            distribution_sha256: DISTRIBUTION_SHA256.into(),
            scratch: scratch.path().to_owned(),
        })?;
        runtime._scratch_dir = Some(scratch);
        Some(Arc::new(runtime))
    }

    fn validate(admission: Admission) -> Option<Self> {
        let Admission {
            executable,
            distribution_sha256,
            scratch,
        } = admission;
        let home = Directory::open(executable.parent()?.to_owned(), false)?;
        let scratch = Directory::open(scratch, true)?;
        if !cfg!(target_arch = "x86_64")
            || !disjoint(&home.path, &scratch.path)
            || executable.as_os_str() != home.path.join("pwsh").as_os_str()
            || hash(BOOTSTRAP) != BOOTSTRAP_SHA256
        {
            return None;
        }
        let files = inventory(&home.path)?;
        let mut digest = Sha256::new();
        let mut measurements = [const { String::new() }; RUNTIME_FILES.len()];
        // Sorted UTF-8 relative names, NUL, then 64 lowercase SHA-256 hex bytes.
        for (name, info) in &files {
            if info.mode & libc::S_IFMT != libc::S_IFREG {
                continue;
            }
            let value = measure(&home.path.join(name))?;
            digest.update(name.as_bytes());
            digest.update([0]);
            digest.update(value.as_bytes());
            if let Some(i) = RUNTIME_FILES.iter().position(|n| *n == name) {
                measurements[i] = value;
            }
        }
        if hex::encode(digest.finalize()) != distribution_sha256
            || measurements.iter().any(String::is_empty)
        {
            return None;
        }
        let exe = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(executable)
            .ok()?;
        let result = Self {
            home,
            scratch,
            exe,
            inventory: files,
            measurements,
            _scratch_dir: None,
        };
        result.check()?;
        Some(result)
    }

    pub(super) fn check(&self) -> Option<()> {
        self.home.check(false)?;
        self.scratch.check(true)?;
        let meta = self.exe.metadata().ok()?;
        (meta.mode() & 0o111 != 0
            && self.inventory.get("pwsh")? == &stamp(&meta)
            && inventory(&self.home.path)? == self.inventory)
            .then_some(())
    }

    pub(super) fn workspace(&self, project: &Path) -> Option<tempfile::TempDir> {
        self.check()?;
        if !disjoint(project, &self.home.path)
            || !disjoint(project, &self.scratch.path)
            || !RUNTIME_FILES
                .iter()
                .zip(&self.measurements)
                .all(|(name, expected)| {
                    measure(&self.home.path.join(name)).as_ref() == Some(expected)
                })
        {
            return None;
        }
        // Keep creation and cleanup relative to the original private directory.
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(format!(
                "/proc/self/fd/{}",
                self.scratch.root.directory().as_raw_fd()
            ))
            .ok()
    }

    #[cfg(test)]
    pub(super) fn launch(&self, stage: &Path) -> Option<(PathBuf, PathBuf)> {
        self.launch_for(stage, false)
    }
    pub(super) fn launch_for(&self, stage: &Path, migration: bool) -> Option<(PathBuf, PathBuf)> {
        let legacy_digest = hash(LEGACY_BOOTSTRAP);
        let bootstrap = if migration {
            ("worker.ps1", LEGACY_BOOTSTRAP.len(), legacy_digest.as_str())
        } else {
            ("worker.ps1", BOOTSTRAP.len(), BOOTSTRAP_SHA256)
        };
        self.check()?;
        let dir = self.scratch.path.join(stage.file_name()?);
        if stage.canonicalize().ok()? != dir {
            return None;
        }
        Directory::open(dir.clone(), true)?;
        // Never load additional files alongside the bootstrap.
        for entry in fs::read_dir(&dir).ok()? {
            let name = entry.ok()?.file_name();
            #[cfg(test)]
            if name == "fixture.ps1" {
                continue;
            }
            if name != "worker.ps1" && !ASSETS.iter().any(|(asset, _, _)| name == *asset) {
                return None;
            }
        }
        for (name, len, digest) in (if migration { legacy::assets()? } else { ASSETS })
            .into_iter()
            .chain([bootstrap])
        {
            let file = dir.join(name);
            let meta = file.symlink_metadata().ok()?;
            if meta.mode() & 0o7777 != 0o400
                || meta.nlink() != 1
                || meta.len() != len as u64
                || measure(&file)? != digest
            {
                return None;
            }
        }
        Some((
            PathBuf::from(format!("/proc/self/fd/{}", self.exe.as_raw_fd())),
            dir,
        ))
    }
}

#[cfg(test)]
pub(super) fn fixture() -> Arc<Runtime> {
    static BASELINE: std::sync::OnceLock<Arc<Runtime>> = std::sync::OnceLock::new();
    BASELINE
        .get_or_init(|| {
            Arc::new(
                Runtime::validate(Admission {
                    executable: std::env::var_os("AZD_GUI_TEST_ADOPTION_PWSH")
                        .unwrap()
                        .into(),
                    scratch: std::env::var_os("AZD_GUI_TEST_SCRATCH").unwrap().into(),
                    // Offline Linux x64 fixture only, 7.6.6, 580 files.
                    distribution_sha256: DISTRIBUTION_SHA256.into(),
                })
                .expect("independently pinned private test runtime"),
            )
        })
        .clone()
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
