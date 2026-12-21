use crate::{
    error::{AppError, AppResult},
    evidence::OperationEvidenceContext,
    models::{OperationEvent, OperationOutcome},
    persistence::Database,
    redaction::redact,
};
use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tauri::{AppHandle, Emitter};
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::oneshot,
};
use uuid::Uuid;

mod workflow_capture;
#[cfg(test)]
pub(crate) use workflow_capture::ArmReplies;
pub(crate) use workflow_capture::PriorTarget;
mod workflow_producer;

#[cfg(test)]
tokio::task_local! {
    pub(crate) static READ_ONLY_WIZARD: ();
}

const MAX_CAPTURE_BYTES_PER_STREAM: usize = 4 * 1024 * 1024;
const MAX_STREAM_LINE_BYTES: usize = 64 * 1024;
const OUTPUT_TRUNCATED_MARKER: &str = "\n[output truncated]\n";

#[cfg(windows)]
pub(crate) struct ProcessTree {
    job: std::os::windows::io::OwnedHandle,
}

#[cfg(windows)]
impl ProcessTree {
    fn attach(child: &tokio::process::Child) -> std::io::Result<Self> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use windows_sys::Win32::{
            Foundation::HANDLE,
            System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            },
        };

        let raw_job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if raw_job.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let job = unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(raw_job.cast()) };
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let configured = unsafe {
            SetInformationJobObject(
                job.as_raw_handle() as HANDLE,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                std::mem::size_of_val(&limits) as u32,
            )
        };
        if configured == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let process = child
            .raw_handle()
            .ok_or_else(|| std::io::Error::other("Child process handle is unavailable."))?;
        let assigned =
            unsafe { AssignProcessToJobObject(job.as_raw_handle() as HANDLE, process as HANDLE) };
        if assigned == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Self { job })
    }

    fn terminate(&self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::HANDLE, System::JobObjects::TerminateJobObject};
        unsafe {
            TerminateJobObject(self.job.as_raw_handle() as HANDLE, 1);
        }
    }
}

#[cfg(unix)]
pub(crate) struct ProcessTree {
    process_group: i32,
}

#[cfg(unix)]
impl ProcessTree {
    fn attach(child: &tokio::process::Child) -> std::io::Result<Self> {
        let process_group = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .ok_or_else(|| std::io::Error::other("Child process ID is unavailable."))?;
        Ok(Self { process_group })
    }

    fn terminate(&self) {
        unsafe {
            libc::kill(-self.process_group, libc::SIGKILL);
        }
    }
}

impl Drop for ProcessTree {
    fn drop(&mut self) {
        self.terminate();
    }
}

pub(crate) fn attach_process_tree(
    child: &mut tokio::process::Child,
) -> AppResult<Option<ProcessTree>> {
    match ProcessTree::attach(child) {
        Ok(tree) => Ok(Some(tree)),
        Err(_) if child.try_wait()?.is_some() => Ok(None),
        Err(error) => Err(AppError::Io(error)),
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Executable {
    Azd,
    AzureCli,
    PowerShell,
    Git,
    #[cfg(test)]
    Test(&'static str),
}

impl Executable {
    fn command(self) -> &'static str {
        match self {
            Self::Azd => "azd",
            Self::AzureCli => {
                #[cfg(windows)]
                {
                    // The official Windows MSI exposes Azure CLI through this command shim.
                    "az.cmd"
                }
                #[cfg(not(windows))]
                {
                    "az"
                }
            }
            Self::PowerShell => "pwsh",
            Self::Git => "git",
            #[cfg(test)]
            Self::Test(command) => command,
        }
    }

    fn resolve(self, environment: &[(String, String)]) -> AppResult<PathBuf> {
        resolve_executable(self.command(), environment)
    }
}

pub(crate) fn resolve_system_executable(command: &str) -> AppResult<PathBuf> {
    resolve_executable(command, &[])
}

fn resolve_executable(command: &str, environment: &[(String, String)]) -> AppResult<PathBuf> {
    let path = environment
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATH"))
        .map(|(_, value)| OsString::from(value))
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let extensions = executable_extensions(command, environment);
    for directory in std::env::split_paths(&path) {
        let directory = if directory.is_absolute() {
            directory
        } else if let Ok(current) = std::env::current_dir() {
            current.join(directory)
        } else {
            continue;
        };
        for extension in &extensions {
            let candidate = directory.join(format!("{command}{}", extension.to_string_lossy()));
            if is_executable_file(&candidate) {
                return candidate.canonicalize().map_err(AppError::Io);
            }
        }
    }
    Err(AppError::MissingExecutable(command.into()))
}

#[cfg(windows)]
fn executable_extensions(command: &str, environment: &[(String, String)]) -> Vec<OsString> {
    if Path::new(command).extension().is_some() {
        return vec![OsString::new()];
    }
    let path_extensions = environment
        .iter()
        .rev()
        .find(|(key, _)| key.eq_ignore_ascii_case("PATHEXT"))
        .map(|(_, value)| value.clone())
        .or_else(|| std::env::var("PATHEXT").ok())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".into());
    path_extensions
        .split(';')
        .filter(|value| !value.is_empty())
        .map(OsString::from)
        .collect()
}

#[cfg(not(windows))]
fn executable_extensions(_command: &str, _environment: &[(String, String)]) -> Vec<OsString> {
    vec![OsString::new()]
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(windows)]
    {
        metadata.is_file()
    }
}

fn display_executable(path: &Path) -> String {
    let display = path.to_string_lossy();
    display.strip_prefix(r"\\?\").unwrap_or(&display).into()
}

#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub executable: Executable,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub environment: Vec<(String, String)>,
    pub assets: Option<Arc<tempfile::TempDir>>,
    pub directory_guards: Vec<Arc<crate::pim_pilot::Root>>,
    reviewed_azd_executable: Option<PathBuf>,
    #[cfg(all(test, windows))]
    offline_workflow_powershell: Option<PathBuf>,
}

// Template transport never inherits repository, credential-helper, or proxy policy
// from the desktop's launch environment. Application-owned values are applied afterward.
fn isolate_git_environment(command: &mut Command, keys: impl IntoIterator<Item = OsString>) {
    for key in keys {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if name.starts_with("GIT_") || name.starts_with("GCM_") || name.ends_with("_PROXY") {
            command.env_remove(key);
        }
    }
}

pub(crate) fn git_command(
    cwd: &Path,
    args: impl IntoIterator<Item = impl Into<String>>,
) -> CommandSpec {
    let mut restricted_args = [
        "-c",
        "http.followRedirects=false",
        "-c",
        "http.proxy=",
        "-c",
        "http.sslVerify=true",
        "-c",
        "credential.helper=",
        "-c",
        "credential.interactive=false",
        "-c",
        "http.extraHeader=",
        "-c",
        "http.cookieFile=",
        "-c",
        "http.saveCookies=false",
    ]
    .into_iter()
    .map(String::from)
    .collect::<Vec<_>>();
    restricted_args.extend(args.into_iter().map(Into::into));
    let empty_config = if cfg!(windows) { "NUL" } else { "/dev/null" };
    CommandSpec::new(Executable::Git, restricted_args)
        .cwd(cwd)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", empty_config)
        .env("GIT_CONFIG_GLOBAL", empty_config)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "Never")
        .env("GIT_ALLOW_PROTOCOL", "https")
        // Prevent libcurl's optional netrc lookup from finding the user's credentials.
        .env("HOME", cwd.display().to_string())
        .env("USERPROFILE", cwd.display().to_string())
}

impl CommandSpec {
    pub fn new(executable: Executable, args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            executable,
            args: args.into_iter().map(Into::into).collect(),
            cwd: None,
            environment: Vec::new(),
            assets: None,
            directory_guards: Vec::new(),
            reviewed_azd_executable: None,
            #[cfg(all(test, windows))]
            offline_workflow_powershell: None,
        }
    }

    pub fn cwd(mut self, value: impl Into<PathBuf>) -> Self {
        self.cwd = Some(value.into());
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.environment.push((key.into(), value.into()));
        self
    }

    pub(crate) fn validate(&self) -> AppResult<()> {
        if self.args.len() > 128 {
            return Err(AppError::Invalid("Too many process arguments".into()));
        }
        if self
            .args
            .iter()
            .any(|arg| arg.contains('\0') || arg.len() > 16_384)
        {
            return Err(AppError::Invalid("Unsafe process argument".into()));
        }
        #[cfg(windows)]
        if matches!(self.executable, Executable::AzureCli)
            && self.args.iter().any(|arg| {
                arg.chars()
                    .any(|character| "&|<>^()%!\"\r\n".contains(character))
            })
        {
            return Err(AppError::Invalid(
                "Unsafe character in Azure CLI argument".into(),
            ));
        }
        if let Some(cwd) = &self.cwd {
            if !cwd.is_absolute() || !cwd.is_dir() {
                return Err(AppError::Invalid(format!(
                    "Working directory must be an existing absolute path: {}",
                    cwd.display()
                )));
            }
        }
        Ok(())
    }

    fn process(&self) -> AppResult<(Command, PathBuf)> {
        #[cfg(test)]
        assert!(
            READ_ONLY_WIZARD.try_with(|_| ()).is_err(),
            "unexpected wizard child command"
        );
        self.validate()?;
        let executable = match &self.reviewed_azd_executable {
            Some(path) => path.clone(),
            None => self.executable.resolve(&self.environment)?,
        };
        let mut command = Command::new(&executable);
        if self.reviewed_azd_executable.is_some() {
            command.env_clear();
        }
        #[cfg(all(test, windows))]
        if let Some(approved) = self.offline_workflow_powershell.as_ref() {
            if &executable != approved {
                return Err(AppError::Invalid(
                    "The offline PowerShell executable changed.".into(),
                ));
            }
            command.env_clear();
            command.env(
                "SystemRoot",
                std::env::var_os("SystemRoot")
                    .ok_or_else(|| AppError::Invalid("SystemRoot is unavailable.".into()))?,
            );
            command.env("PSModulePath", executable.with_file_name("Modules"));
        }
        command
            .args(&self.args)
            .kill_on_drop(true)
            .stdin(Stdio::null());
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        if let Some(cwd) = &self.cwd {
            command.current_dir(cwd);
        }
        if matches!(self.executable, Executable::Git) {
            isolate_git_environment(&mut command, std::env::vars_os().map(|(key, _)| key));
        }
        for (key, value) in &self.environment {
            command.env(key, value);
        }
        Ok((command, executable))
    }
}

#[derive(Clone, Default)]
pub struct OperationManager {
    registry: Arc<Mutex<OperationRegistry>>,
}

#[derive(Default)]
struct OperationRegistry {
    cancellations: HashMap<String, Option<oneshot::Sender<()>>>,
    capturing_workflow: bool,
    exclusive_work: bool,
    clearing: bool,
}

pub struct OperationGuard {
    registry: Arc<Mutex<OperationRegistry>>,
    clearing: bool,
}

impl Drop for OperationGuard {
    fn drop(&mut self) {
        if let Ok(mut registry) = self.registry.lock() {
            if self.clearing {
                registry.clearing = false;
            } else {
                registry.exclusive_work = false;
            }
        }
    }
}

#[derive(Clone)]
pub struct OperationPersistence {
    database: Arc<Database>,
    project_path: String,
    context: Option<OperationEvidenceContext>,
    requirements: Option<crate::requirements::RequirementSnapshot>,
}

impl OperationPersistence {
    pub fn new(database: Arc<Database>, project_path: String) -> Self {
        Self {
            database,
            project_path,
            context: None,
            requirements: None,
        }
    }

    pub fn with_context(
        database: Arc<Database>,
        project_path: String,
        context: OperationEvidenceContext,
    ) -> Self {
        Self {
            database,
            project_path,
            context: Some(context),
            requirements: None,
        }
    }

    pub fn with_requirements(
        mut self,
        requirements: Option<crate::requirements::RequirementSnapshot>,
    ) -> Self {
        self.requirements = requirements;
        self
    }

    fn record(&self, event: &OperationEvent) -> bool {
        if let Err(error) = self.database.record_operation_with_context(
            event,
            &self.project_path,
            self.context.as_ref(),
        ) {
            eprintln!(
                "Could not persist operation {}: {error}",
                event.operation_id
            );
            return false;
        }
        true
    }

    fn begin(&self, operation_id: &str, kind: &str) -> AppResult<()> {
        self.database.begin_operation(
            operation_id,
            kind,
            &self.project_path,
            self.context.as_ref(),
        )?;
        if let Some(snapshot) = &self.requirements {
            self.database.save_requirement_snapshot(
                operation_id,
                &self.project_path,
                kind,
                snapshot,
            )?;
        }
        Ok(())
    }

    fn apply_environment(&self, spec: &mut CommandSpec, operation_id: &str, kind: &str) {
        spec.environment
            .push(("AZD_GUI_OPERATION_ID".into(), operation_id.into()));
        spec.environment
            .push(("AZD_GUI_OPERATION_KIND".into(), kind.into()));
        if let Some(context) = &self.context {
            for (key, value) in [
                ("AZD_GUI_PROJECT_ID", Some(context.project_id.as_str())),
                ("AZD_GUI_ENVIRONMENT", Some(context.environment.as_str())),
                ("AZD_GUI_AZURE_CLOUD", context.azure_cloud.as_deref()),
                ("AZD_GUI_TEMPLATE_ID", Some(context.template_id.as_str())),
                ("AZD_GUI_SOURCE_REVISION", context.revision.as_deref()),
                (
                    "AZD_GUI_CONTRACT_DIGEST",
                    context.contract_digest.as_deref(),
                ),
            ] {
                if let Some(value) = value {
                    spec.environment.push((key.into(), value.into()));
                }
            }
        }
    }
}

impl OperationManager {
    pub async fn is_idle(&self) -> bool {
        self.registry
            .lock()
            .map(|registry| {
                registry.cancellations.is_empty() && !registry.exclusive_work && !registry.clearing
            })
            .unwrap_or(false)
    }

    pub fn begin_preparation(&self) -> AppResult<OperationGuard> {
        self.begin_exclusive(false)
    }

    pub fn begin_environment_change(&self) -> AppResult<OperationGuard> {
        self.begin_exclusive(false)
    }

    pub fn begin_clear(&self) -> AppResult<OperationGuard> {
        self.begin_exclusive(true)
    }

    fn begin_exclusive(&self, clearing: bool) -> AppResult<OperationGuard> {
        let mut registry = self
            .registry
            .lock()
            .map_err(|_| AppError::Invalid("Operation registry is unavailable.".into()))?;
        if !registry.cancellations.is_empty() || registry.exclusive_work || registry.clearing {
            return Err(AppError::Invalid(
                "Wait for the active operation to finish before continuing.".into(),
            ));
        }
        if clearing {
            registry.clearing = true;
        } else {
            registry.exclusive_work = true;
        }
        Ok(OperationGuard {
            registry: self.registry.clone(),
            clearing,
        })
    }

    pub async fn cancel(&self, operation_id: &str) -> bool {
        self.registry
            .lock()
            .ok()
            .and_then(|mut registry| registry.cancellations.get_mut(operation_id)?.take())
            .map(|sender| sender.send(()).is_ok())
            .unwrap_or(false)
    }

    fn reserve(
        &self,
        operation_id: &str,
        capture_workflow: bool,
    ) -> AppResult<oneshot::Receiver<()>> {
        let (sender, receiver) = oneshot::channel();
        let mut registry = self
            .registry
            .lock()
            .map_err(|_| AppError::Invalid("Operation registry is unavailable.".into()))?;
        if registry.exclusive_work
            || registry.clearing
            || registry.capturing_workflow
            || (capture_workflow && !registry.cancellations.is_empty())
            || registry.cancellations.contains_key(operation_id)
        {
            return Err(AppError::Invalid(
                "Wait for the active operation to finish before continuing.".into(),
            ));
        }
        registry.capturing_workflow = capture_workflow;
        registry
            .cancellations
            .insert(operation_id.to_string(), Some(sender));
        Ok(receiver)
    }

    fn spawn_reviewed_if_reserved<T>(
        &self,
        operation_id: &str,
        spawn: impl FnOnce() -> T,
    ) -> AppResult<Option<T>> {
        let registry = self
            .registry
            .lock()
            .map_err(|_| AppError::Invalid("Operation registry is unavailable.".into()))?;
        // Use the same lock as cancel() to establish which action wins.
        if !registry.capturing_workflow
            || !matches!(registry.cancellations.get(operation_id), Some(Some(_)))
        {
            return Ok(None);
        }
        Ok(Some(spawn()))
    }

    // Return whether the reservation finished without an accepted cancellation.
    // cancel() takes the sender under the same lock before waking the child.
    fn remove(&self, operation_id: &str) -> bool {
        let Ok(mut registry) = self.registry.lock() else {
            return false;
        };
        let cancellation = registry.cancellations.remove(operation_id);
        if cancellation.is_some() {
            registry.capturing_workflow = false;
        }
        cancellation.flatten().is_some()
    }
}

#[derive(Debug)]
pub struct CapturedOutput {
    pub stdout: String,
    pub stderr: String,
    pub success: bool,
    pub executable_path: String,
}

async fn read_bounded_output(
    mut reader: impl AsyncRead + Unpin,
    limit: usize,
) -> std::io::Result<Vec<u8>> {
    let mut captured = Vec::with_capacity(limit.min(64 * 1024));
    let mut chunk = vec![0_u8; 8 * 1024];
    let mut truncated = false;
    loop {
        let count = reader.read(&mut chunk).await?;
        if count == 0 {
            break;
        }
        let remaining = limit.saturating_sub(captured.len());
        captured.extend_from_slice(&chunk[..count.min(remaining)]);
        truncated |= count > remaining;
    }
    if truncated {
        let marker = OUTPUT_TRUNCATED_MARKER.as_bytes();
        captured.truncate(limit.saturating_sub(marker.len()));
        captured.extend_from_slice(&marker[..marker.len().min(limit)]);
    }
    Ok(captured)
}

#[derive(Default)]
struct BoundedLineBuffer {
    pending: Vec<u8>,
    truncated: bool,
}

impl BoundedLineBuffer {
    fn push(&mut self, bytes: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        for byte in bytes {
            if *byte == b'\n' {
                lines.push(self.take_line());
            } else if self.pending.len() < MAX_STREAM_LINE_BYTES {
                self.pending.push(*byte);
            } else {
                self.truncated = true;
            }
        }
        lines
    }

    fn finish(&mut self) -> Option<String> {
        (!self.pending.is_empty() || self.truncated).then(|| self.take_line())
    }

    fn take_line(&mut self) -> String {
        if self.pending.last() == Some(&b'\r') {
            self.pending.pop();
        }
        let mut line = String::from_utf8_lossy(&self.pending).into_owned();
        if self.truncated {
            line.push_str(OUTPUT_TRUNCATED_MARKER.trim());
        }
        self.pending.clear();
        self.truncated = false;
        line
    }
}

pub async fn capture(spec: CommandSpec, timeout: Duration) -> AppResult<CapturedOutput> {
    let result = capture_raw(spec, timeout, MAX_CAPTURE_BYTES_PER_STREAM).await?;
    Ok(CapturedOutput {
        stdout: redact(&String::from_utf8_lossy(&result.stdout)),
        stderr: redact(&String::from_utf8_lossy(&result.stderr)),
        success: result.success,
        executable_path: result.executable_path,
    })
}

struct RawCapturedOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    success: bool,
    executable_path: String,
}

async fn capture_raw(
    spec: CommandSpec,
    timeout: Duration,
    limit: usize,
) -> AppResult<RawCapturedOutput> {
    capture_raw_with_spawn(spec, timeout, limit, |command| Ok(Some(command.spawn()))).await
}

async fn capture_raw_with_spawn(
    spec: CommandSpec,
    timeout: Duration,
    limit: usize,
    spawn: impl FnOnce(&mut Command) -> AppResult<Option<std::io::Result<tokio::process::Child>>>,
) -> AppResult<RawCapturedOutput> {
    let executable_name = spec.executable.command().to_string();
    let (mut command, executable) = spec.process()?;
    let executable_path = display_executable(&executable);
    command.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = spawn(&mut command)?
        .ok_or_else(|| AppError::Invalid("Operation cancelled before launch.".into()))?
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                AppError::MissingExecutable(executable_name)
            } else {
                AppError::Io(error)
            }
        })?;
    let _tree = attach_process_tree(&mut child)?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| AppError::Invalid("Child stdout was not captured".into()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| AppError::Invalid("Child stderr was not captured".into()))?;
    let (status, stdout, stderr) = tokio::time::timeout(timeout, async {
        tokio::join!(
            child.wait(),
            read_bounded_output(stdout, limit),
            read_bounded_output(stderr, limit)
        )
    })
    .await
    .map_err(|_| AppError::Timeout(executable_path.clone()))?;
    let status = status?;
    Ok(RawCapturedOutput {
        stdout: stdout?,
        stderr: stderr?,
        success: status.success(),
        executable_path,
    })
}

type OperationEvents = Arc<dyn Fn(OperationEvent) + Send + Sync>;

#[allow(clippy::too_many_arguments)]
async fn stream_output(
    mut reader: impl AsyncRead + Unpin,
    events: &OperationEvents,
    operation_id: &str,
    kind: &str,
    stream: &str,
    level: &str,
    progress: Option<&AtomicU8>,
) {
    let mut chunk = vec![0_u8; 8 * 1024];
    let mut lines = BoundedLineBuffer::default();
    loop {
        let count = match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(count) => count,
        };
        for line in lines.push(&chunk[..count]) {
            let inferred = progress.and_then(|value| {
                let inferred = inferred_progress(&line);
                if let Some(inferred) = inferred {
                    value.fetch_max(inferred, Ordering::Relaxed);
                }
                inferred
            });
            emit_event(
                events,
                operation_id,
                kind,
                "running",
                stream,
                level,
                line,
                inferred,
                None,
            );
        }
    }
    if let Some(line) = lines.finish() {
        emit_event(
            events,
            operation_id,
            kind,
            "running",
            stream,
            level,
            line,
            None,
            None,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_event(
    events: &OperationEvents,
    operation_id: &str,
    kind: &str,
    state: &str,
    stream: &str,
    level: &str,
    message: impl Into<String>,
    progress: Option<u8>,
    exit_code: Option<i32>,
) -> OperationEvent {
    let event = OperationEvent {
        operation_id: operation_id.into(),
        kind: kind.into(),
        state: state.into(),
        timestamp: crate::timestamp::now(),
        stream: stream.into(),
        level: level.into(),
        message: redact(&message.into()),
        progress,
        outcome: terminal_outcome(kind, state),
        environment_binding: None,
        exit_code,
    };
    events(event.clone());
    event
}

fn operation_timeout(kind: &str) -> Duration {
    match kind {
        "up" | "provision" | "deploy" | "down" => Duration::from_secs(4 * 60 * 60),
        "preview" => Duration::from_secs(60 * 60),
        "refresh" | "show" => Duration::from_secs(30 * 60),
        "validate" => Duration::from_secs(5 * 60),
        _ if kind.starts_with("login:") => Duration::from_secs(15 * 60),
        _ if kind.starts_with("install:") => Duration::from_secs(30 * 60),
        _ => Duration::from_secs(60 * 60),
    }
}

fn terminal_outcome(kind: &str, state: &str) -> Option<OperationOutcome> {
    let mutating = matches!(kind, "up" | "provision" | "deploy" | "down");
    let may_run_hooks = kind == "preview";
    if !mutating && !matches!(kind, "preview" | "refresh" | "show" | "validate") {
        return None;
    }
    let action = match kind {
        "up" => "Deployment",
        "provision" => "Provisioning",
        "preview" => "Infrastructure preview",
        "deploy" => "Service deployment",
        "refresh" => "Environment refresh",
        "show" => "Project refresh",
        "validate" => "Read-only validation",
        "down" => "Resource removal",
        _ => unreachable!("known lifecycle action"),
    };
    let (resource_state, summary, guidance, retryable) = match state {
        "succeeded" => (
            if mutating {
                "changed"
            } else if may_run_hooks {
                "possiblyModified"
            } else {
                "unchanged"
            },
            format!("{action} completed successfully."),
            if mutating {
                "Refresh project state to inspect the resulting Azure resources."
            } else if may_run_hooks {
                "Template hooks may have changed local files, Azure resources, or directory objects. Review the output and refresh project state before continuing."
            } else {
                "No Azure resource changes were applied by this action."
            }
            .into(),
            false,
        ),
        "failed" => (
            if mutating || may_run_hooks {
                "possiblyModified"
            } else {
                "unchanged"
            },
            format!("{action} did not complete."),
            if mutating || may_run_hooks {
                "Review the output and template hooks before retrying. Local files, Azure resources, or directory objects may contain partial changes."
            } else {
                "Review the output, correct the reported issue, and retry the same action."
            }
            .into(),
            true,
        ),
        "cancelled" => (
            if mutating || may_run_hooks {
                "possiblyModified"
            } else {
                "unchanged"
            },
            format!("{action} was cancelled."),
            if mutating || may_run_hooks {
                "The local process stopped, but template hooks or Azure operations already accepted may continue. Review the output and refresh state before retrying."
            } else {
                "No Azure resource changes were applied by this action. Retry when ready."
            }
            .into(),
            true,
        ),
        _ => return None,
    };
    Some(OperationOutcome {
        resource_state: resource_state.into(),
        summary,
        guidance,
        retryable,
    })
}

fn inferred_progress(message: &str) -> Option<u8> {
    let lower = message.to_ascii_lowercase();
    if lower.contains("provision") {
        Some(55)
    } else if lower.contains("package") {
        Some(75)
    } else if lower.contains("deploy") {
        Some(88)
    } else if lower.contains("success") || lower.contains("complete") {
        Some(98)
    } else {
        None
    }
}

enum OperationLaunch {
    Command(CommandSpec),
    // The pinned producer still requires a native-owned deployment handoff.
    #[cfg_attr(not(test), allow(dead_code))]
    ReviewedWorkflow(Box<workflow_capture::Capture>),
    #[cfg_attr(not(all(test, unix)), allow(dead_code))]
    ReviewedDeployment {
        azd: CommandSpec,
        azd_executable: PathBuf,
        capture: Box<workflow_capture::Capture>,
    },
}

pub fn spawn_operation(
    app: AppHandle,
    operations: OperationManager,
    kind: impl Into<String>,
    spec: CommandSpec,
    persistence: Option<OperationPersistence>,
) -> AppResult<String> {
    spawn_native_operation(
        Arc::new(move |event| {
            let _ = app.emit("operation-event", event);
        }),
        operations,
        kind.into(),
        OperationLaunch::Command(spec),
        persistence,
    )
}

fn spawn_native_operation(
    events: OperationEvents,
    operations: OperationManager,
    kind: String,
    launch: OperationLaunch,
    persistence: Option<OperationPersistence>,
) -> AppResult<String> {
    #[cfg(test)]
    assert!(
        READ_ONLY_WIZARD.try_with(|_| ()).is_err(),
        "unexpected wizard lifecycle or hook launch"
    );
    let operation_id = Uuid::new_v4().to_string();
    let (mut spec, deployment, workflow) = match launch {
        OperationLaunch::Command(spec) => (spec, None, None),
        OperationLaunch::ReviewedWorkflow(mut capture) => {
            let (spec, generation) = capture.prepare(&kind, persistence.as_ref())?;
            (spec, None, Some((capture, generation)))
        }
        OperationLaunch::ReviewedDeployment {
            mut azd,
            azd_executable,
            mut capture,
        } => {
            // The native caller supplies its own resolved executable and explicit
            // process environment. Generic desktop discovery is outside this launch.
            if !matches!(azd.executable, Executable::Azd)
                || !azd_executable.is_absolute()
                || !is_executable_file(&azd_executable)
            {
                return Err(AppError::Invalid(
                    "The reviewed azd executable is unavailable.".into(),
                ));
            }
            azd.reviewed_azd_executable = Some(azd_executable.canonicalize()?);
            let admitted = capture.attach_deployment(&kind, persistence.as_ref(), &mut azd)?;
            (azd, Some((capture, admitted)), None)
        }
    };
    let captures_workflow = workflow.is_some() || deployment.is_some();
    if let Some(persistence) = persistence.as_ref() {
        persistence.apply_environment(&mut spec, &operation_id, &kind);
    }
    spec.validate()?;
    let mut cancel_receiver = operations.reserve(&operation_id, captures_workflow)?;
    if let Some(persistence) = persistence.as_ref() {
        if let Err(error) = persistence.begin(&operation_id, &kind) {
            operations.remove(&operation_id);
            return Err(error);
        }
    }
    emit_event(
        &events,
        &operation_id,
        &kind,
        "queued",
        "system",
        "info",
        "Operation queued.",
        Some(0),
        None,
    );

    let result_id = operation_id.clone();
    tauri::async_runtime::spawn(async move {
        let (spec, workflow) = if let Some((mut capture, admitted)) = deployment {
            let persistence = persistence
                .as_ref()
                .expect("reviewed deployment persistence");
            let result = tokio::select! {
                biased;
                _ = &mut cancel_receiver => None,
                result = capture_raw_with_spawn(spec, operation_timeout(&kind), 0, |command| {
                    operations.spawn_reviewed_if_reserved(&operation_id, || {
                        capture.checked_deployment_project(persistence)?;
                        Ok(command.spawn())
                    })?.transpose()
                }) => Some(result),
            };
            let next = result.map(|result| {
                if !result?.success {
                    return Err(AppError::Invalid("The reviewed deployment failed.".into()));
                }
                let (mut hook, prepared) =
                    capture.prepare_after_deployment(&kind, persistence, admitted)?;
                persistence.apply_environment(&mut hook, &operation_id, &kind);
                Ok((hook, Some((capture, prepared))))
            });
            match next {
                Some(Ok(next)) => next,
                failure => {
                    let cancelled = failure.is_none() || cancel_receiver.try_recv().is_ok();
                    let (state, level, message) = if cancelled {
                        ("cancelled", "warning", "Operation cancelled.")
                    } else {
                        (
                            "failed",
                            "error",
                            "The reviewed deployment could not supply workflow evidence.",
                        )
                    };
                    let event = emit_event(
                        &events,
                        &operation_id,
                        &kind,
                        state,
                        "system",
                        level,
                        message,
                        None,
                        None,
                    );
                    persistence.record(&event);
                    operations.remove(&operation_id);
                    return;
                }
            }
        } else {
            (spec, workflow)
        };
        let workflow = if let Some((capture, prepared)) = workflow {
            let persistence = persistence.as_ref().expect("reviewed workflow persistence");
            let readback = tokio::select! {
                biased;
                _ = &mut cancel_receiver => None,
                result = prepared.verify(persistence) => Some(result),
            };
            match readback {
                Some(Ok(verified)) => Some((capture, verified)),
                outcome => {
                    let (state, level, message) = match outcome {
                        None => ("cancelled", "warning", "Operation cancelled.".to_owned()),
                        Some(Err(error)) => ("failed", "error", error.to_string()),
                        Some(Ok(_)) => unreachable!(),
                    };
                    let event = emit_event(
                        &events,
                        &operation_id,
                        &kind,
                        state,
                        "system",
                        level,
                        &message,
                        None,
                        None,
                    );
                    persistence.record(&event);
                    operations.remove(&operation_id);
                    return;
                }
            }
        } else {
            None
        };
        let _assets = spec.assets.clone();
        let _directories = spec.directory_guards.clone();
        let (mut command, executable) = match spec.process() {
            Ok(command) => command,
            Err(error) => {
                let event = emit_event(
                    &events,
                    &operation_id,
                    &kind,
                    "failed",
                    "system",
                    "error",
                    error.to_string(),
                    None,
                    None,
                );
                if let Some(persistence) = persistence.as_ref() {
                    persistence.record(&event);
                }
                operations.remove(&operation_id);
                return;
            }
        };
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
        let spawn = if workflow.is_some() {
            operations.spawn_reviewed_if_reserved(&operation_id, || command.spawn())
        } else {
            Ok(Some(command.spawn()))
        };
        let spawned = match spawn {
            Ok(Some(child)) => child,
            outcome => {
                let (state, level, message) = match outcome {
                    Ok(None) => ("cancelled", "warning", "Operation cancelled.".to_owned()),
                    Err(error) => ("failed", "error", error.to_string()),
                    Ok(Some(_)) => unreachable!(),
                };
                let event = emit_event(
                    &events,
                    &operation_id,
                    &kind,
                    state,
                    "system",
                    level,
                    &message,
                    None,
                    None,
                );
                if let Some(persistence) = persistence.as_ref() {
                    persistence.record(&event);
                }
                operations.remove(&operation_id);
                return;
            }
        };
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                let message = if error.kind() == std::io::ErrorKind::NotFound {
                    format!(
                        "Required executable is not available: {}",
                        spec.executable.command()
                    )
                } else {
                    error.to_string()
                };
                let event = emit_event(
                    &events,
                    &operation_id,
                    &kind,
                    "failed",
                    "system",
                    "error",
                    message,
                    None,
                    None,
                );
                if let Some(persistence) = persistence.as_ref() {
                    persistence.record(&event);
                }
                operations.remove(&operation_id);
                return;
            }
        };
        let tree = match attach_process_tree(&mut child) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.kill().await;
                let event = emit_event(
                    &events,
                    &operation_id,
                    &kind,
                    "failed",
                    "system",
                    "error",
                    format!("Could not supervise the process tree: {error}"),
                    None,
                    None,
                );
                if let Some(persistence) = persistence.as_ref() {
                    persistence.record(&event);
                }
                operations.remove(&operation_id);
                return;
            }
        };

        emit_event(
            &events,
            &operation_id,
            &kind,
            "running",
            "system",
            "info",
            format!("Started {}.", display_executable(&executable)),
            Some(2),
            None,
        );

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let last_progress = Arc::new(AtomicU8::new(2));
        let stdout_events = events.clone();
        let stdout_id = operation_id.clone();
        let stdout_kind = kind.clone();
        let stdout_progress = last_progress.clone();
        let mut stdout_task = tauri::async_runtime::spawn(async move {
            if let Some(stdout) = stdout {
                if captures_workflow {
                    return workflow_capture::read_observation(stdout).await;
                }
                stream_output(
                    stdout,
                    &stdout_events,
                    &stdout_id,
                    &stdout_kind,
                    "stdout",
                    "info",
                    Some(&stdout_progress),
                )
                .await;
            }
            None
        });
        let stderr_events = events.clone();
        let stderr_id = operation_id.clone();
        let stderr_kind = kind.clone();
        let mut stderr_task = tauri::async_runtime::spawn(async move {
            if let Some(mut stderr) = stderr {
                if captures_workflow {
                    return tokio::io::copy(&mut stderr, &mut tokio::io::sink())
                        .await
                        .is_ok();
                }
                stream_output(
                    stderr,
                    &stderr_events,
                    &stderr_id,
                    &stderr_kind,
                    "stderr",
                    "warning",
                    None,
                )
                .await;
                return true;
            }
            false
        });

        let mut cancelled = false;
        let mut timed_out = false;
        let timeout = tokio::time::sleep(operation_timeout(&kind));
        tokio::pin!(timeout);
        let status = tokio::select! {
            biased;
            _ = &mut cancel_receiver => {
                cancelled = true;
                if let Some(tree) = &tree {
                    tree.terminate();
                }
                let _ = child.kill().await;
                child.wait().await
            }
            value = child.wait() => value,
            _ = &mut timeout => {
                timed_out = true;
                if let Some(tree) = &tree {
                    tree.terminate();
                }
                let _ = child.kill().await;
                child.wait().await
            }
        };
        let observation = match tokio::time::timeout(Duration::from_secs(5), async {
            let (stdout, stderr) = tokio::join!(&mut stdout_task, &mut stderr_task);
            if stderr.unwrap_or(false) {
                stdout.ok().flatten()
            } else {
                None
            }
        })
        .await
        {
            Ok(observation) => observation,
            Err(_) => {
                stdout_task.abort();
                stderr_task.abort();
                None
            }
        };
        if captures_workflow && cancel_receiver.try_recv().is_ok() {
            cancelled = true;
        }
        if !captures_workflow {
            operations.remove(&operation_id);
        }
        let terminal_progress = last_progress.load(Ordering::Relaxed);

        let event = if cancelled {
            emit_event(
                &events,
                &operation_id,
                &kind,
                "cancelled",
                "system",
                "warning",
                "Operation cancelled.",
                Some(terminal_progress),
                None,
            )
        } else if timed_out {
            emit_event(
                &events,
                &operation_id,
                &kind,
                "failed",
                "system",
                "error",
                "Operation exceeded its time limit and was stopped.",
                Some(terminal_progress),
                None,
            )
        } else {
            match status {
                Ok(status) => {
                    let (state, level, message, progress) = if status.success() {
                        (
                            "succeeded",
                            "success",
                            "Operation completed successfully.".into(),
                            100,
                        )
                    } else {
                        (
                            "failed",
                            "error",
                            format!("Process exited with status {status}."),
                            terminal_progress,
                        )
                    };
                    emit_event(
                        &events,
                        &operation_id,
                        &kind,
                        state,
                        "system",
                        level,
                        message,
                        Some(progress),
                        status.code().filter(|_| kind == "validate"),
                    )
                }
                Err(error) => emit_event(
                    &events,
                    &operation_id,
                    &kind,
                    "failed",
                    "system",
                    "error",
                    error.to_string(),
                    Some(terminal_progress),
                    None,
                ),
            }
        };
        if let Some(persistence) = persistence {
            let saved = persistence.record(&event);
            if let Some((capture, generation)) = workflow {
                if operations.remove(&operation_id) && saved {
                    capture.complete(&event, &persistence, generation, observation);
                }
            }
        }
    });

    Ok(result_id)
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn accepted_cancellation_prevents_reviewed_hook_launch() {
        let operations = super::OperationManager::default();
        let mut cancellation = operations.reserve("reviewed", true).unwrap();
        assert!(operations.cancel("reviewed").await);
        assert!(cancellation.try_recv().is_ok());
        let result = operations
            .spawn_reviewed_if_reserved("reviewed", || panic!("cancelled hook would have started"))
            .unwrap();
        assert_eq!(result, None::<()>);
        assert!(!operations.remove("reviewed"));

        let _cancellation = operations.reserve("admitted", true).unwrap();
        assert_eq!(
            operations
                .spawn_reviewed_if_reserved("admitted", || "started")
                .unwrap(),
            Some("started")
        );
        assert!(operations.remove("admitted"));
    }

    #[test]
    fn executable_check_rejects_directories_and_missing_files() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("candidate.exe");
        assert!(!super::is_executable_file(directory.path()));
        assert!(!super::is_executable_file(&file));
        std::fs::write(&file, b"").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert!(!super::is_executable_file(&file));
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert!(super::is_executable_file(&file));
    }

    #[tokio::test]
    async fn git_pins_transport_and_rejects_redirects() {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            loop {
                let mut bytes = [0; 1024];
                let count = socket.read(&mut bytes).await.unwrap();
                if count == 0 {
                    break;
                }
                request.extend_from_slice(&bytes[..count]);
                assert!(request.len() < 16384);
                if request.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            socket.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://redirect.invalid/repo.git\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
            String::from_utf8(request).unwrap()
        });
        let directory = tempfile::tempdir().unwrap();
        let result = capture(
            super::git_command(
                directory.path(),
                [
                    "-c".to_string(),
                    format!("http.curloptResolve=pinning.invalid:{port}:127.0.0.1"),
                    "ls-remote".to_string(),
                    format!("http://pinning.invalid:{port}/repo.git"),
                    "HEAD".to_string(),
                ],
            )
            .env("GIT_ALLOW_PROTOCOL", "http"),
            Duration::from_secs(10),
        )
        .await
        .unwrap();
        let request = tokio::time::timeout(Duration::from_secs(2), server)
            .await
            .unwrap()
            .unwrap();
        assert!(request.contains("/repo.git/info/refs"));
        assert!(!request.to_ascii_lowercase().contains("authorization:"));
        assert!(!result.success);
        assert!(result.stderr.contains("302"), "{}", result.stderr);
    }

    #[test]
    fn git_removes_inherited_configuration_and_proxies() {
        let keys = [
            "GIT_CONFIG_COUNT",
            "GIT_SSL_NO_VERIFY",
            "GCM_PROVIDER",
            "https_proxy",
        ];
        let mut command = tokio::process::Command::new("git");
        for key in keys {
            command.env(key, "untrusted");
        }
        super::isolate_git_environment(&mut command, keys.into_iter().map(Into::into));
        assert!(command
            .as_std()
            .get_envs()
            .all(|(_, value)| value.is_none()));
    }

    use super::{
        capture, operation_timeout, read_bounded_output, terminal_outcome, BoundedLineBuffer,
        CommandSpec, Executable, OperationManager, OperationPersistence, OUTPUT_TRUNCATED_MARKER,
    };
    use crate::{error::AppError, evidence::OperationEvidenceContext, persistence::Database};
    #[cfg(windows)]
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn immediate_cancellation_reaches_a_reserved_operation() {
        let operations = OperationManager::default();
        let receiver = operations.reserve("operation-pending", false).unwrap();

        assert!(operations.cancel("operation-pending").await);
        assert!(receiver.await.is_ok());
        assert!(!operations.is_idle().await);
        operations.remove("operation-pending");
        assert!(operations.is_idle().await);
    }

    #[tokio::test]
    async fn preparation_and_data_clear_exclude_each_other_and_command_starts() {
        let operations = OperationManager::default();
        let preparation = operations.begin_preparation().unwrap();
        assert!(!operations.is_idle().await);
        assert!(operations.begin_preparation().is_err());
        assert!(operations.begin_clear().is_err());
        assert!(operations.reserve("during-preparation", false).is_err());
        assert!(operations.begin_environment_change().is_err());
        drop(preparation);

        let clearing = operations.begin_clear().unwrap();
        assert!(!operations.is_idle().await);
        assert!(operations.begin_preparation().is_err());
        assert!(operations.begin_clear().is_err());
        assert!(operations.reserve("during-clear", false).is_err());
        assert!(operations.begin_environment_change().is_err());
        drop(clearing);

        let environment_change = operations.begin_environment_change().unwrap();
        assert!(operations.begin_clear().is_err());
        assert!(operations.begin_preparation().is_err());
        assert!(operations
            .reserve("during-environment-change", false)
            .is_err());
        drop(environment_change);

        let _receiver = operations.reserve("after-clear", false).unwrap();
        assert!(operations.begin_preparation().is_err());
        assert!(operations.begin_clear().is_err());
        assert!(operations.begin_environment_change().is_err());
        operations.remove("after-clear");
        assert!(operations.is_idle().await);
    }

    #[tokio::test]
    async fn captured_output_is_bounded_and_drained() {
        let (mut writer, reader) = tokio::io::duplex(32);
        let writer_task = tokio::spawn(async move {
            writer.write_all(&vec![b'x'; 256]).await.unwrap();
        });

        let output = read_bounded_output(reader, 64).await.unwrap();
        writer_task.await.unwrap();

        assert_eq!(output.len(), 64);
        assert!(String::from_utf8_lossy(&output).ends_with(OUTPUT_TRUNCATED_MARKER));
    }

    #[test]
    fn operation_identity_is_injected_without_target_identifiers() {
        let directory = tempfile::tempdir().unwrap();
        let persistence = OperationPersistence::with_context(
            Arc::new(Database::open(&directory.path().join("state.sqlite")).unwrap()),
            directory.path().display().to_string(),
            OperationEvidenceContext {
                project_id: "project-example".into(),
                environment: "dev".into(),
                azure_cloud: Some("AzureCloud".into()),
                tenant_id: Some("00000000-0000-0000-0000-000000000000".into()),
                subscription_id: Some("11111111-1111-1111-1111-111111111111".into()),
                resource_group: Some("rg-example-dev".into()),
                template_id: "example".into(),
                revision: Some("0".repeat(40)),
                contract_digest: Some("a".repeat(64)),
            },
        );
        let mut spec = CommandSpec::new(Executable::Test("test"), std::iter::empty::<String>());
        persistence.apply_environment(&mut spec, "22222222-2222-2222-2222-222222222222", "up");
        let values = spec
            .environment
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(values["AZD_GUI_OPERATION_KIND"], "up");
        assert_eq!(values["AZD_GUI_PROJECT_ID"], "project-example");
        assert_eq!(
            values["AZD_GUI_SOURCE_REVISION"],
            "0000000000000000000000000000000000000000"
        );
        assert!(!values.contains_key("AZURE_TENANT_ID"));
        assert!(!values.contains_key("AZURE_RESOURCE_GROUP"));
    }

    #[test]
    fn bounded_capture_future_keeps_its_buffer_off_stack() {
        let future = read_bounded_output(tokio::io::empty(), 64);

        assert!(
            std::mem::size_of_val(&future) < 1024,
            "bounded capture future is too large: {} bytes",
            std::mem::size_of_val(&future)
        );
    }

    #[test]
    fn streamed_lines_are_bounded_across_chunks() {
        let mut buffer = BoundedLineBuffer::default();
        assert!(buffer.push(&vec![b'x'; 64 * 1024]).is_empty());
        let lines = buffer.push(b"extra\nnext\n");

        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with(OUTPUT_TRUNCATED_MARKER.trim()));
        assert!(lines[0].len() <= 64 * 1024 + OUTPUT_TRUNCATED_MARKER.trim().len());
        assert_eq!(lines[1], "next");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn windows_azure_cli_uses_the_command_shim_from_path() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(
            directory.path().join("az.cmd"),
            "@echo off\r\necho {\"azure-cli\":\"9.8.7\"}\r\n",
        )
        .unwrap();
        let output = capture(
            CommandSpec::new(Executable::AzureCli, ["version", "--output", "json"])
                .env("PATH", directory.path().display().to_string()),
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        assert!(output.success);
        assert!(output.stdout.contains("9.8.7"));
        let resolved = PathBuf::from(&output.executable_path);
        assert!(resolved.is_absolute());
        assert_eq!(resolved.file_name().unwrap(), "az.cmd");
    }

    #[cfg(windows)]
    #[test]
    fn windows_azure_cli_rejects_command_shell_metacharacters() {
        let spec = CommandSpec::new(
            Executable::AzureCli,
            ["rest", "--url", "https://example.test/?safe=true&run=other"],
        );

        assert!(matches!(spec.validate(), Err(AppError::Invalid(_))));
    }

    #[cfg(windows)]
    fn shell(command: &'static str) -> CommandSpec {
        CommandSpec::new(Executable::Test("cmd"), ["/D", "/S", "/C", command])
    }

    #[cfg(not(windows))]
    fn shell(command: &'static str) -> CommandSpec {
        CommandSpec::new(Executable::Test("sh"), ["-c", command])
    }

    #[tokio::test]
    async fn fake_executable_captures_and_redacts_output() {
        let output = capture(
            shell("echo Authorization: Bearer abcdefghijklmnopqrstuvwxyz012345"),
            Duration::from_secs(5),
        )
        .await
        .unwrap();

        assert!(output.success);
        assert!(output.stdout.contains("[REDACTED]"));
        assert!(!output.stdout.contains("abcdefghijklmnopqrstuvwxyz012345"));

        let url_output = capture(
            shell("echo https://example.test/callback?code=credential-value"),
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert!(url_output.success);
        assert!(url_output.stdout.contains("code=[REDACTED]"));
        assert!(!url_output.stdout.contains("credential-value"));
    }

    #[tokio::test]
    async fn fake_executable_timeout_is_reported() {
        #[cfg(windows)]
        let spec = shell("ping -n 3 127.0.0.1 >NUL");
        #[cfg(not(windows))]
        let spec = shell("sleep 1");

        let error = capture(spec, Duration::from_millis(10)).await.unwrap_err();
        assert!(matches!(error, AppError::Timeout(_)));
    }

    #[tokio::test]
    async fn missing_fake_executable_is_reported() {
        let error = capture(
            CommandSpec::new(
                Executable::Test("azd-gui-executable-that-does-not-exist"),
                std::iter::empty::<&str>(),
            ),
            Duration::from_secs(1),
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AppError::MissingExecutable(_)));
    }

    #[test]
    fn failed_mutating_operation_reports_possible_partial_changes() {
        let outcome = terminal_outcome("up", "failed").unwrap();
        assert_eq!(outcome.resource_state, "possiblyModified");
        assert!(outcome.retryable);
        assert!(outcome.guidance.contains("partial changes"));
    }

    #[test]
    fn preview_outcomes_report_possible_hook_changes() {
        let succeeded = terminal_outcome("preview", "succeeded").unwrap();
        assert_eq!(succeeded.resource_state, "possiblyModified");
        assert!(succeeded.guidance.contains("Template hooks"));

        let outcome = terminal_outcome("preview", "failed").unwrap();
        assert_eq!(outcome.resource_state, "possiblyModified");
        assert!(outcome.retryable);

        let cancelled = terminal_outcome("preview", "cancelled").unwrap();
        assert_eq!(cancelled.resource_state, "possiblyModified");
    }

    #[test]
    fn non_lifecycle_operations_do_not_claim_resource_outcomes() {
        assert!(terminal_outcome("login:azd", "failed").is_none());
    }

    #[test]
    fn operation_deadlines_are_bounded_by_operation_kind() {
        assert_eq!(operation_timeout("login:azd"), Duration::from_secs(15 * 60));
        assert_eq!(operation_timeout("preview"), Duration::from_secs(60 * 60));
        assert_eq!(operation_timeout("up"), Duration::from_secs(4 * 60 * 60));
    }
    #[test]
    fn validation_operation_persists_started_terminal_and_bound_context() {
        let root = tempfile::tempdir().unwrap();
        let database = Arc::new(Database::open(&root.path().join("state.sqlite")).unwrap());
        let path = root.path().display().to_string();
        database
            .upsert_project(&crate::models::ProjectSummary {
                id: "check".into(),
                name: "Check".into(),
                path: path.clone(),
                environment: Some("dev".into()),
                template_id: Some("deployment-check".into()),
                revision: Some(crate::project_verification::REVISION.into()),
                last_operation: None,
                state: "ready".into(),
            })
            .unwrap();
        let context = OperationEvidenceContext {
            project_id: "check".into(),
            environment: "dev".into(),
            azure_cloud: Some("AzureCloud".into()),
            tenant_id: Some("11111111-1111-4111-8111-111111111111".into()),
            subscription_id: Some("22222222-2222-4222-8222-222222222222".into()),
            resource_group: Some("rg-fixture".into()),
            template_id: "deployment-check".into(),
            revision: Some(crate::project_verification::REVISION.into()),
            contract_digest: Some("a".repeat(64)),
        };
        let persistence =
            OperationPersistence::with_context(database.clone(), path.clone(), context.clone());
        for state in ["succeeded", "failed", "cancelled"] {
            let id = format!("validation-{state}");
            persistence.begin(&id, "validate").unwrap();
            assert!(database
                .evidence_operations(&path)
                .unwrap()
                .iter()
                .any(|op| op.id == id && op.context.as_ref() == Some(&context)));
            let outcome = terminal_outcome("validate", state).unwrap();
            assert_eq!(outcome.resource_state, "unchanged");
            persistence.record(&crate::models::OperationEvent {
                operation_id: id.clone(),
                kind: "validate".into(),
                state: state.into(),
                stream: "system".into(),
                level: "info".into(),
                message: "Validation completed".into(),
                progress: Some(100),
                timestamp: crate::timestamp::now(),
                outcome: Some(outcome),
                environment_binding: None,
                exit_code: None,
            });
            let history = database.operation_history(&path).unwrap();
            assert!(history
                .iter()
                .any(|op| op.operation_id == id && op.kind == "validate" && op.state == state));
        }
        assert!(persistence
            .begin("not-supported", "arbitrary-template")
            .is_err());
    }
}
