//! One Microsoft Graph PowerShell session and its registered reads live in one pwsh process.
//! Evidence from this adapter is deliberately NOT a grant for azd child hooks.
use crate::{
    command_runner::{attach_process_tree, resolve_system_executable, ProcessTree},
    error::{AppError, AppResult},
    requirements::RequirementSnapshot,
};
use serde::{Deserialize, Serialize};
use std::{
    process::Stdio,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{watch, Mutex as AsyncMutex},
};
use uuid::Uuid;

const LIMIT: u64 = 65_536;
const TIMEOUT: Duration = Duration::from_secs(30);
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(180);
const SESSION_LIFETIME: Duration = Duration::from_secs(15 * 60);
include!(concat!(env!("OUT_DIR"), "/graph_adapter_assets.rs"));

fn invalid(message: &str) -> AppError {
    AppError::Invalid(message.into())
}

/// azd launches independent hook processes. No worker proof can authorize them.
pub fn reject_unadapted_execution(
    contract: &crate::models::ProjectTemplateSnapshot,
) -> AppResult<()> {
    if crate::catalog::is_cli_pilot(&contract.entry) {
        return Err(invalid("Open the prepared project in your own terminal and run the reviewed azd command. Graph consent and deployment approvals belong to the standard CLI flow."));
    }
    if contract.entry.manifest.as_ref().is_some_and(|manifest| {
        manifest
            .connections
            .iter()
            .any(|connection| connection.id == "graphPowerShell")
            || manifest
                .permission_checks
                .iter()
                .any(|check| check.id == "graph-delegated-scopes")
    }) {
        return Err(invalid("This template needs process-bound Graph execution. Separate azd hooks and terminals cannot use the owned Graph check session. A reviewed execution adapter is required before initialization or lifecycle execution."));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GraphBinding {
    pub requirements_digest: String,
    pub account: String,
    pub tenant_id: String,
    pub client_id: String,
    pub resource: String,
    pub scopes: Vec<String>,
    pub probe_uri: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
}

pub(crate) const GRAPH_SDK_CLIENT_ID: &str = "14d82eec-204b-4c2f-b7e8-296a70dab67e";

impl GraphBinding {
    pub fn from_requirements(snapshot: &RequirementSnapshot, account: String) -> AppResult<Self> {
        let mut scopes = snapshot
            .requirements
            .connections
            .iter()
            .filter(|c| c.id == "graphPowerShell")
            .flat_map(|c| c.scopes.iter().cloned())
            .collect::<Vec<_>>();
        scopes.sort_by_key(|s| s.to_ascii_lowercase());
        scopes.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        let has = |scope: &str| scopes.iter().any(|s| s.eq_ignore_ascii_case(scope));
        let probe = if has("Directory.Read.All") || has("Directory.ReadWrite.All") {
            "https://graph.microsoft.com/v1.0/organization?$select=id"
        } else if has("Policy.Read.All") || has("Policy.ReadWrite.ConditionalAccess") {
            "https://graph.microsoft.com/v1.0/identity/conditionalAccess/policies?$top=1&$select=id"
        } else if has("User.Read") {
            "https://graph.microsoft.com/v1.0/me?$select=id"
        } else {
            return Err(invalid("No registered Graph read is covered by these requested scopes. No extra scopes will be requested."));
        };
        let binding = Self {
            requirements_digest: snapshot.digest.clone(),
            account: account.trim().to_ascii_lowercase(),
            tenant_id: snapshot
                .requirements
                .target
                .tenant_id
                .clone()
                .unwrap_or_default(),
            client_id: GRAPH_SDK_CLIENT_ID.into(),
            resource: "https://graph.microsoft.com".into(),
            scopes,
            probe_uri: probe.into(),
            purpose: None,
        };
        binding.validate()?;
        Ok(binding)
    }

    pub(crate) fn validate(&self) -> AppResult<()> {
        if self
            .purpose
            .as_deref()
            .is_some_and(|purpose| !matches!(purpose, "pimPlan" | "pimPilot"))
        {
            return Err(invalid("Unknown Graph session purpose."));
        }
        if self.requirements_digest.len() != 64
            || !self
                .requirements_digest
                .bytes()
                .all(|c| c.is_ascii_hexdigit())
            || self.account.len() > 320
            || !self.account.contains('@')
            || !self.account.is_ascii()
            || self
                .account
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
            || [&self.tenant_id, &self.client_id]
                .iter()
                .any(|v| Uuid::parse_str(v).map_or(true, |id| id.is_nil()))
            || self.resource != "https://graph.microsoft.com"
            || self.scopes.is_empty()
            || self.scopes.len() > 64
            || self.scopes.iter().any(|s| {
                s.is_empty()
                    || s.len() > 512
                    || !s
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                    || s == ".default"
            })
        {
            return Err(invalid("Graph session needs an exact account, tenant, client, resource and bounded delegated scope names."));
        }
        Ok(())
    }
}

// Private worker RPC only. Never export this cross-provider comparison key.
#[derive(Clone, Deserialize, PartialEq, Eq)]
struct ReviewSubject(String);

impl std::fmt::Debug for ReviewSubject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[private subject]")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ContextEvidence {
    account: String,
    tenant_id: String,
    client_id: String,
    resource: String,
    pub scopes: Vec<String>,
    auth_type: String,
    context_scope: String,
    environment: String,
    #[serde(default)]
    principal_fingerprint: Option<String>,
    #[serde(default, skip_serializing)]
    review_subject: Option<ReviewSubject>,
    #[serde(default)]
    verification_reads: u32,
    #[serde(default)]
    pim_reads_attempted: u32,
    #[serde(default)]
    pim_reads_completed: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProcessEvidence {
    active: bool,
    process_id: u32,
    session_id: String,
    context: ContextEvidence,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
enum CancellationSnapshotSource {
    NativeRequestRevocationV1,
    AlreadyRevokedNativeWorkerV1,
    HistoricalProcessEvidenceV1,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PimCancellationReceipt {
    requirements_digest: String,
    snapshot_source: CancellationSnapshotSource,
    // This is native RPC state, never proof of an interrupted HTTP transfer.
    // None means this action did not capture a fresh owned revocation.
    pim_plan_request_in_flight_at_revocation: Option<bool>,
    process_evidence: ProcessEvidence,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProgressFrame {
    sequence: u64,
    session_id: String,
    requirements_digest: String,
    process_id: u32,
    kind: String,
    evidence: ContextEvidence,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reply {
    sequence: u64,
    session_id: String,
    requirements_digest: String,
    process_id: u32,
    action: String,
    ok: bool,
    evidence: Option<ContextEvidence>,
    #[serde(default)]
    pim_plan: Option<serde_json::Value>,
    #[serde(default)]
    application_read: Option<ApplicationReadReply>,
    #[serde(default)]
    arm_read: Option<String>,
    #[serde(default)]
    error_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApplicationReadReply {
    pub(crate) status: u16,
    pub(crate) body: Option<String>,
}

struct Transport {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    sequence: u64,
    _tree: Option<ProcessTree>,
    _files: tempfile::TempDir,
}

// An aborted request also revokes cached availability before Transport drops.
const PIM_REQUEST_IN_FLIGHT: u8 = 1;
const REQUESTS_REVOKED: u8 = 2;

struct PimRequestGuard<'a> {
    state: &'a AtomicU8,
}

impl<'a> PimRequestGuard<'a> {
    fn begin(state: &'a AtomicU8) -> AppResult<Self> {
        state
            .compare_exchange(
                0,
                PIM_REQUEST_IN_FLIGHT,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map_err(|_| invalid("PIM request is cancelled or unavailable."))?;
        Ok(Self { state })
    }
}

impl Drop for PimRequestGuard<'_> {
    fn drop(&mut self) {
        // Preserve permanent revocation when completion/abort races with cancel.
        self.state
            .fetch_and(!PIM_REQUEST_IN_FLIGHT, Ordering::AcqRel);
    }
}

struct RequestRevocation<'a> {
    cancel: watch::Sender<bool>,
    request_state: &'a AtomicU8,
    armed: bool,
}
impl Drop for RequestRevocation<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.request_state
                .fetch_or(REQUESTS_REVOKED, Ordering::AcqRel);
            self.cancel.send_replace(true);
        }
    }
}

pub struct GraphWorker {
    // Native-only provenance. Generic refresh has no saved project selection.
    saved_review: bool,
    created: Instant,
    session_id: String,
    pid: u32,
    binding: GraphBinding,
    transport: AsyncMutex<Option<Transport>>,
    cancel: watch::Sender<bool>,
    observed: Mutex<Option<ContextEvidence>>,
    request_state: AtomicU8,
    #[cfg(any(not(test), target_os = "linux"))]
    arm_lease: Mutex<Weak<PriorArmSession>>,
}

impl GraphWorker {
    pub async fn spawn(binding: GraphBinding) -> AppResult<Arc<Self>> {
        Self::spawn_with_module(binding, None).await
    }

    async fn spawn_with_module(
        binding: GraphBinding,
        module: Option<&std::path::Path>,
    ) -> AppResult<Arc<Self>> {
        Self::spawn_scoped(binding, module, None).await
    }

    pub(crate) async fn spawn_selected(
        binding: GraphBinding,
        snapshot: &RequirementSnapshot,
    ) -> AppResult<Arc<Self>> {
        Self::spawn_scoped(binding, None, Some(snapshot)).await
    }

    pub(crate) fn saved_review(snapshot: &RequirementSnapshot) -> bool {
        snapshot
            .requirements
            .controller_values
            .contains_key(crate::application_ownership::review_profile::SWITCH)
    }

    async fn spawn_scoped(
        binding: GraphBinding,
        module: Option<&std::path::Path>,
        snapshot: Option<&RequirementSnapshot>,
    ) -> AppResult<Arc<Self>> {
        if snapshot.is_some_and(|s| binding.requirements_digest != s.digest) {
            return Err(invalid("Graph requirement digest changed."));
        }
        let saved_review = snapshot.is_some_and(Self::saved_review);
        binding.validate()?;
        let files = tempfile::tempdir()?;
        for (name, bytes) in GRAPH_ADAPTER_ASSETS {
            std::fs::write(files.path().join(name), bytes)?;
        }
        std::fs::write(
            files.path().join("GraphAdapter.psm1"),
            include_str!("GraphAdapter.psm1"),
        )?;
        std::fs::write(
            files.path().join("pim_pilot.ps1"),
            include_str!("pim_pilot.ps1"),
        )?;
        let script = files.path().join("graph-worker.ps1");
        std::fs::write(&script, include_str!("graph_worker.ps1"))?;
        for (name, content) in [
            (
                "AzdPim.Common.psm1",
                include_str!("../pim-template/AzdPim.Common.psm1"),
            ),
            (
                "AzdPim.Graph.psm1",
                include_str!("../pim-template/AzdPim.Graph.psm1"),
            ),
        ] {
            std::fs::write(files.path().join(name), content)?;
        }
        let executable = resolve_system_executable("pwsh")?;
        let mut command = Command::new(executable);
        command
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
            .arg(script)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(module) = module {
            command.arg("-AdapterModule").arg(module);
        } else if saved_review {
            command
                .arg("-AzureCliPath")
                .arg(resolve_system_executable("az")?);
        }
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn()?;
        let tree = attach_process_tree(&mut child)?;
        let pid = child
            .id()
            .ok_or_else(|| invalid("Graph worker has no process identity."))?;
        let input = child
            .stdin
            .take()
            .ok_or_else(|| invalid("Graph worker stdin unavailable."))?;
        let output = BufReader::new(
            child
                .stdout
                .take()
                .ok_or_else(|| invalid("Graph worker stdout unavailable."))?,
        );
        let (cancel, _) = watch::channel(false);
        let worker = Arc::new(Self {
            created: Instant::now(),
            saved_review,
            session_id: Uuid::new_v4().to_string(),
            pid,
            binding,
            transport: AsyncMutex::new(Some(Transport {
                child,
                input,
                output,
                sequence: 0,
                _tree: tree,
                _files: files,
            })),
            cancel,
            observed: Mutex::new(None),
            request_state: AtomicU8::new(0),
            #[cfg(any(not(test), target_os = "linux"))]
            arm_lease: Mutex::new(Weak::new()),
        });
        worker.request("initialize", false).await?;
        Ok(worker)
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(crate) async fn block_transport(&self) -> impl Drop + '_ {
        self.transport.lock().await
    }

    /// Call only after an exact native sign-in approval. Probes never authenticate.
    pub async fn authenticate(&self) -> AppResult<()> {
        self.request("authenticate", true).await.map(|_| ())
    }

    pub async fn probe(&self) -> AppResult<ContextEvidence> {
        if self.saved_review {
            return Err(invalid(
                "Saved application reviews require a fresh native selection.",
            ));
        }
        self.checked_probe(|| Ok(())).await
    }

    async fn checked_probe(
        &self,
        check: impl FnOnce() -> AppResult<()>,
    ) -> AppResult<ContextEvidence> {
        self.request_admitted("probe", false, TIMEOUT, None, check)
            .await?
            .evidence
            .ok_or_else(|| invalid("Fresh Graph read evidence absent."))
    }

    async fn request(&self, action: &str, allow_interactive: bool) -> AppResult<Reply> {
        self.request_with_timeout(
            action,
            allow_interactive,
            if allow_interactive {
                SIGN_IN_TIMEOUT
            } else {
                TIMEOUT
            },
        )
        .await
    }

    async fn request_with_timeout(
        &self,
        action: &str,
        allow_interactive: bool,
        timeout: Duration,
    ) -> AppResult<Reply> {
        self.request_parameters(action, allow_interactive, timeout, None)
            .await
    }

    pub async fn pilot(
        &self,
        apply: bool,
        parameters: serde_json::Value,
    ) -> AppResult<serde_json::Value> {
        self.request_parameters(
            if apply {
                "pimPilotApply"
            } else {
                "pimPilotReview"
            },
            false,
            Duration::from_secs(180),
            Some(parameters),
        )
        .await?
        .pim_plan
        .ok_or_else(|| invalid("Pilot result absent."))
    }

    pub async fn pim_roles(&self) -> AppResult<serde_json::Value> {
        self.request_parameters("pimRoles", false, Duration::from_secs(180), None)
            .await?
            .pim_plan
            .ok_or_else(|| invalid("Role catalog absent."))
    }

    pub async fn pim_plan(
        &self,
        configuration: &crate::pim_plan::Configuration,
    ) -> AppResult<serde_json::Value> {
        self.request_parameters(
            "pimPlan",
            false,
            Duration::from_secs(180),
            Some(serde_json::to_value(configuration)?),
        )
        .await?
        .pim_plan
        .ok_or_else(|| invalid("PIM plan artifact absent."))
    }

    async fn request_parameters(
        &self,
        action: &str,
        allow_interactive: bool,
        timeout: Duration,
        parameters: Option<serde_json::Value>,
    ) -> AppResult<Reply> {
        self.request_admitted(action, allow_interactive, timeout, parameters, || Ok(()))
            .await
    }

    async fn request_admitted(
        &self,
        action: &str,
        allow_interactive: bool,
        timeout: Duration,
        parameters: Option<serde_json::Value>,
        check: impl FnOnce() -> AppResult<()>,
    ) -> AppResult<Reply> {
        let mut guard = self.transport.lock().await;
        let mut transport = guard
            .take()
            .ok_or_else(|| invalid("Graph session is closed or cancelled."))?;
        let mut revocation = RequestRevocation {
            cancel: self.cancel.clone(),
            request_state: &self.request_state,
            armed: true,
        };
        let mut cancelled = self.cancel.subscribe();
        if *cancelled.borrow() || self.created.elapsed() >= SESSION_LIFETIME {
            return Err(invalid("Graph session cancelled."));
        }
        transport.sequence += 1;
        let sequence = transport.sequence;
        let mut request = serde_json::json!({"action":action,"sequence":sequence,"sessionId":self.session_id,
            "requirementsDigest":self.binding.requirements_digest,"binding":self.binding,"allowInteractive":allow_interactive,"parameters":parameters});
        if action == "initialize" && self.saved_review {
            request["binding"]["savedReview"] = true.into();
        }
        let mut bytes = serde_json::to_vec(&request)?;
        bytes.push(b'\n');
        // Only an admitted PIM planner/catalog RPC counts. Waiting on the transport mutex,
        // authentication, probing and a completed reply never create this marker.
        let _pim_request = if matches!(
            action,
            "pimPlan" | "pimRoles" | "pimPilotReview" | "pimPilotApply"
        ) {
            Some(PimRequestGuard::begin(&self.request_state)?)
        } else {
            None
        };
        let io = async {
            let limit = if matches!(
                action,
                "pimPlan" | "pimRoles" | "pimPilotReview" | "pimPilotApply"
            ) {
                16 * 1024 * 1024
            } else {
                LIMIT
            };
            // The transport mutex may have been contended for the entire
            // lifetime of the caller's authority. Check at the first write.
            check()?;
            transport.input.write_all(&bytes).await?;
            transport.input.flush().await?;
            for _ in 0..if matches!(
                action,
                "pimPlan" | "pimRoles" | "pimPilotReview" | "pimPilotApply"
            ) {
                512
            } else {
                64
            } {
                let mut line = Vec::new();
                let count = (&mut transport.output)
                    .take(limit)
                    .read_until(b'\n', &mut line)
                    .await?;
                if count == 0 || count as u64 >= limit {
                    return Err(invalid("Graph worker closed or returned oversized output."));
                }
                if let Some(data) = line.strip_prefix(b"AZD_GRAPH_PROGRESS:") {
                    if !matches!(
                        self.binding.purpose.as_deref(),
                        Some("pimPlan" | "pimPilot")
                    ) || !matches!(
                        action,
                        "pimPlan" | "pimRoles" | "pimPilotReview" | "pimPilotApply" | "probe"
                    ) || data.len() > LIMIT as usize
                    {
                        return Err(invalid("Unexpected Graph progress frame."));
                    }
                    let progress: ProgressFrame = serde_json::from_slice(data)
                        .map_err(|_| invalid("Invalid Graph progress frame."))?;
                    self.validate_progress(progress, action, sequence)?;
                    continue;
                }
                if let Some(data) = line.strip_prefix(b"AZD_GRAPH_RPC:") {
                    // Do not expose unexpected SDK output or raw parse errors.
                    let reply: Reply = serde_json::from_slice(data)
                        .map_err(|_| invalid("Invalid Graph worker protocol response."))?;
                    return self.validate_reply(reply, action, sequence);
                }
            }
            Err(invalid(
                "Graph worker did not return bounded protocol evidence.",
            ))
        };
        let result = tokio::select! {
            result=tokio::time::timeout(timeout,io)=>result.unwrap_or_else(|_|Err(invalid("Graph worker timed out; session discarded."))),
            _=cancelled.changed()=>Err(invalid("Graph session cancelled; response discarded.")),
        };
        match result {
            Ok(reply) => {
                if self.created.elapsed() >= SESSION_LIFETIME || *cancelled.borrow() {
                    self.cancel();
                    let _ = transport.child.kill().await;
                    let _ = transport.child.wait().await;
                    return Err(invalid(
                        "Graph session expired or changed during operation.",
                    ));
                }
                *guard = Some(transport);
                revocation.armed = false;
                Ok(reply)
            }
            Err(error) => {
                self.cancel();
                let _ = transport.child.kill().await;
                let _ = transport.child.wait().await;
                Err(error)
            }
        }
        // Dropping an interrupted request drops Transport, its process tree and
        // kill_on_drop child. A cancelled caller can never leave reusable proof.
    }

    fn validate_reply(&self, reply: Reply, action: &str, sequence: u64) -> AppResult<Reply> {
        if reply.sequence != sequence
            || reply.session_id != self.session_id
            || reply.process_id != self.pid
            || reply.requirements_digest != self.binding.requirements_digest
            || reply.action != action
        {
            return Err(invalid(
                "Graph worker evidence did not match this operation/session.",
            ));
        }
        if !reply.ok {
            let message = match reply.error_code.as_deref() {
                Some("ArmReviewUnavailable") => "The selected Graph session could not provide a matching, already-authorized ARM read.",
                Some("ApplicationReadRejected") => "The owned application lookup was rejected or did not complete.",
                Some("ApplicationReadUnavailable") => "The owned session cannot provide an existing application-read credential without refresh.",
                Some("GraphReadDenied") => "Graph read denied; stop and review the existing account's access. No permissions were changed.",
                Some("GraphDelegatedScopeMissing") => "The returned delegated grant does not include the required read permission. Do not grant consent automatically.",
                Some("GraphIdentityMismatch" | "GraphIdentityOrGrantsChanged") => "Graph identity or delegated grants did not match the approved session.",
                Some("PimVerificationBudgetExceeded" | "PimReadBudgetOrSessionRejected" | "PimResponseLimitExceeded") => "PIM read budget or response limit rejected the operation.",
                Some("GraphReadBadRequest") => "The protected Graph request was rejected as invalid (HTTP 400). Review the registered query contract; no retry was made.",
                Some("GraphReadNotFound") => "The registered Graph read returned not found (HTTP 404); no retry was made.",
                Some("GraphReadThrottled") => "Graph throttled the protected read (HTTP 429); no retry was made.",
                Some("GraphRedirectRejected") => "The protected Graph read returned a redirect. It was rejected without following it or retrying.",
                Some("GraphReadFailed") => "The protected Graph read failed; no retry was made.",
                Some("PimPlannerRejectedConfiguration") => "PIM planner could not build a plan from the selected configuration and returned policy data. No plan was accepted; the session was discarded.",
                Some("PimContextAlreadyExists") => "An authentication context with the planned name already exists. Ownership/adoption review is required; nothing was adopted or changed.",
                Some("PimContextDuplicateNames") => "Multiple authentication contexts have the planned name. Resolve the naming conflict before another plan; nothing was changed.",
                Some("PimContextSlotsFull") => "No unused authentication context slot is available to this planner. Review existing context usage; nothing was changed.",
                Some("PimConditionalAccessAlreadyExists") => "A Conditional Access policy with the planned name already exists. Ownership/adoption review is required; nothing was adopted or changed.",
                Some("PimConditionalAccessCreatePending") => "A pending Conditional Access creation has no visible matching policy. Do not retry the create. Recheck later and investigate the original write before manually reconciling durable state. Checkpoints and receipts are retained.",
                Some("PimConditionalAccessDuplicateNames") => "Multiple Conditional Access policies have the planned name. Resolve the naming conflict before another plan; nothing was changed.",
                Some("PimRoleContextConflict") => "A selected role already requires a different authentication context. Review that conflict before another plan; nothing was adopted or changed.",
                Some("PimPlannerPolicyDataInvalid") => "Returned planner inventory is incomplete or has an unsupported data shape. No plan was accepted; the session was discarded.",
                Some("PimRoleReferenceDataInvalid") => "Returned role-policy reference data is incomplete or has an unsupported shape. No plan was accepted; the session was discarded.",
                Some("PimContextIdentityDataInvalid") => "Returned authentication context identity data is incomplete or has an unsupported shape. No plan was accepted; the session was discarded.",
                Some("PimContextSlotDataInvalid") => "Returned authentication context availability or ownership metadata is incomplete or has an unsupported shape. No plan was accepted; the session was discarded.",
                Some("PimConditionalAccessReferenceDataInvalid") => "Returned Conditional Access reference data has an unsupported shape. No plan was accepted; the session was discarded.",
                Some("PimRolePolicyDataInvalid") => "Returned role-policy assignment or rule data is incomplete or has an unsupported shape. No plan was accepted; the session was discarded.",
                Some("PimReadFailed") => "PIM read failed validation or exceeded its time limit; the session was discarded.",
                Some("GraphAuthenticationFailed") => "Graph sign-in failed. Stop on consent, unexpected identity or an alternate authentication flow.",
                Some("GraphInteractionRequired" | "GraphTokenRefreshFailed") => "Silent Graph refresh could not complete. No interactive fallback was attempted; review the account before another approved sign-in.",
                _ => "Graph worker rejected the operation; session discarded.",
            };
            return Err(invalid(message));
        }
        if reply.arm_read.is_some() != (action == "priorArmRead")
            || reply
                .arm_read
                .as_ref()
                .is_some_and(|body| body.len() > 8 * 1024)
        {
            return Err(invalid("Unexpected ARM read reply."));
        }
        if reply.application_read.is_some() != (action == "applicationRead")
            || reply.application_read.as_ref().is_some_and(|application| {
                !(100..=599).contains(&application.status)
                    || (application.status != 200 && application.body.is_some())
            })
        {
            return Err(invalid("Unexpected application read reply."));
        }
        if action != "initialize" {
            let evidence = reply
                .evidence
                .as_ref()
                .ok_or_else(|| invalid("Graph context evidence absent."))?;
            let needs_subject = self.saved_review && action != "authenticate";
            if needs_subject != evidence.review_subject.is_some()
                || evidence.review_subject.as_ref().is_some_and(|s| {
                    evidence.verification_reads == 0
                        || s.0.len() != 64
                        || !s
                            .0
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
                || evidence.account != self.binding.account
                || evidence.auth_type != "Delegated"
                || evidence.context_scope != "Process"
                || evidence.environment != "Global"
                || !evidence
                    .tenant_id
                    .eq_ignore_ascii_case(&self.binding.tenant_id)
                || !evidence
                    .client_id
                    .eq_ignore_ascii_case(&self.binding.client_id)
                || evidence.resource != self.binding.resource
                || self
                    .binding
                    .scopes
                    .iter()
                    .any(|s| !evidence.scopes.iter().any(|a| s.eq_ignore_ascii_case(a)))
            {
                return Err(invalid(
                    "Graph identity/resource/scopes changed; session discarded.",
                ));
            }
            self.observe(evidence)?;
        }
        Ok(reply)
    }

    fn observe(&self, evidence: &ContextEvidence) -> AppResult<()> {
        let mut observed = self
            .observed
            .lock()
            .map_err(|_| invalid("Graph evidence unavailable."))?;
        if matches!(
            self.binding.purpose.as_deref(),
            Some("pimPlan" | "pimPilot")
        ) && (evidence
            .principal_fingerprint
            .as_ref()
            .is_none_or(|s| s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()))
            || evidence.verification_reads > 1
            || evidence.pim_reads_attempted > 100
            || evidence.pim_reads_completed > evidence.pim_reads_attempted
            || evidence.pim_reads_attempted - evidence.pim_reads_completed > 1)
        {
            return Err(invalid("Invalid PIM execution evidence."));
        }
        if let Some(previous) = observed.as_ref() {
            if (previous.review_subject.is_some()
                && previous.review_subject != evidence.review_subject)
                || evidence.principal_fingerprint != previous.principal_fingerprint
                || evidence.scopes.len() != previous.scopes.len()
                || evidence
                    .scopes
                    .iter()
                    .zip(&previous.scopes)
                    .any(|(actual, prior)| !actual.eq_ignore_ascii_case(prior))
                || evidence.verification_reads < previous.verification_reads
                || evidence.pim_reads_attempted < previous.pim_reads_attempted
                || evidence.pim_reads_completed < previous.pim_reads_completed
            {
                return Err(invalid(
                    "Observed Graph identity, grants or counters changed unexpectedly.",
                ));
            }
        }
        *observed = Some(evidence.clone());
        Ok(())
    }

    fn validate_progress(
        &self,
        progress: ProgressFrame,
        action: &str,
        sequence: u64,
    ) -> AppResult<()> {
        let previous = self
            .observed
            .lock()
            .map_err(|_| invalid("Graph evidence unavailable."))?
            .clone()
            .ok_or_else(|| invalid("No prior verified Graph evidence."))?;
        let evidence = &progress.evidence;
        let valid = evidence.verification_reads == 1
            && match progress.kind.as_str() {
                "verificationStarted" => {
                    action == "probe"
                        && previous.verification_reads == 0
                        && evidence.pim_reads_attempted == 0
                        && evidence.pim_reads_completed == 0
                }
                "verificationCompleted" => {
                    action == "probe"
                        && previous.verification_reads == 1
                        && evidence.pim_reads_attempted == 0
                        && evidence.pim_reads_completed == 0
                }
                "readStarted"
                    if matches!(
                        action,
                        "pimPlan" | "pimRoles" | "pimPilotReview" | "pimPilotApply"
                    ) =>
                {
                    evidence.pim_reads_attempted == previous.pim_reads_attempted + 1
                        && evidence.pim_reads_completed == previous.pim_reads_completed
                }
                "readCompleted"
                    if matches!(
                        action,
                        "pimPlan" | "pimRoles" | "pimPilotReview" | "pimPilotApply"
                    ) =>
                {
                    evidence.pim_reads_completed == previous.pim_reads_completed + 1
                        && evidence.pim_reads_attempted == previous.pim_reads_attempted
                }
                _ => false,
            };
        if !valid {
            return Err(invalid("Invalid PIM read progress sequence."));
        }
        self.validate_reply(
            Reply {
                sequence: progress.sequence,
                session_id: progress.session_id,
                requirements_digest: progress.requirements_digest,
                process_id: progress.process_id,
                action: action.into(),
                ok: true,
                evidence: Some(progress.evidence),
                pim_plan: None,
                application_read: None,
                arm_read: None,
                error_code: None,
            },
            action,
            sequence,
        )?;
        Ok(())
    }

    pub(crate) fn process_evidence(&self) -> AppResult<ProcessEvidence> {
        let context = self
            .observed
            .lock()
            .map_err(|_| invalid("Graph evidence unavailable."))?
            .clone()
            .ok_or_else(|| invalid("Verified Graph evidence absent."))?;
        let exited = self.transport.try_lock().ok().is_some_and(|mut transport| {
            transport.as_mut().is_none_or(|transport| {
                transport
                    .child
                    .try_wait()
                    .map_or(true, |status| status.is_some())
            })
        });
        if exited || self.created.elapsed() >= SESSION_LIFETIME {
            self.cancel();
        }
        Ok(ProcessEvidence {
            active: self.request_state.load(Ordering::Acquire) & REQUESTS_REVOKED == 0
                && !*self.cancel.borrow(),
            process_id: self.pid,
            session_id: self.session_id.clone(),
            context,
        })
    }

    pub fn cancel(&self) {
        let _ = self.cancel_with_snapshot();
    }

    fn cancel_with_snapshot(&self) -> Option<bool> {
        let previous = self
            .request_state
            .fetch_or(REQUESTS_REVOKED, Ordering::AcqRel);
        self.cancel.send_replace(true);
        (previous & REQUESTS_REVOKED == 0).then_some(previous & PIM_REQUEST_IN_FLIGHT != 0)
    }

    pub async fn close(&self) {
        self.cancel();
        if let Some(mut transport) = self.transport.lock().await.take() {
            // Closing stdin asks the loop to exit; forcibly terminate if needed.
            let _ = transport.input.shutdown().await;
            if tokio::time::timeout(Duration::from_secs(2), transport.child.wait())
                .await
                .is_err()
            {
                let _ = transport.child.kill().await;
                let _ = transport.child.wait().await;
            }
        }
    }
}

#[derive(Default)]
struct Registry {
    // Local display evidence only. Installation alone is not a completed sign-in.
    review_sign_in_complete: bool,
    generation: Uuid,
    requirements_digest: Option<String>,
    worker: Option<Arc<GraphWorker>>,
    acknowledgement_catalog: Option<Arc<crate::acknowledgement_provider::Observation>>,
    role_refresh: Uuid,
}

impl Registry {
    fn revoke(&mut self) -> Option<Arc<GraphWorker>> {
        self.generation = Uuid::new_v4();
        self.requirements_digest = None;
        self.review_sign_in_complete = false;
        let old = self.worker.take();
        if let Some(worker) = &old {
            worker.cancel();
        }
        old
    }
}

/// Snapshot of an already approved worker for a native selector. It cannot
/// substitute for the lease returned by a successful application read.
#[derive(Clone)]
pub(crate) struct ApplicationWorker {
    registry: Weak<Mutex<Registry>>,
    generation: Uuid,
    #[cfg(not(test))]
    pub(crate) subscription: Option<String>,
    worker: Weak<GraphWorker>,
    pub(crate) binding: GraphBinding,
    pub(crate) operator: String,
}

impl ApplicationWorker {
    pub(crate) async fn revoked(&self) {
        let Some(mut cancelled) = self
            .worker
            .upgrade()
            .map(|worker| worker.cancel.subscribe())
        else {
            return;
        };
        // Includes cancellation before subscription and sender disappearance.
        let _ = cancelled.wait_for(|value| *value).await;
    }

    #[cfg(test)]
    pub(crate) fn is_saved_review(&self) -> bool {
        self.worker.upgrade().is_some_and(|w| w.saved_review)
    }

    pub(crate) fn while_arm_user<T>(
        &self,
        tenant: &str,
        account: &str,
        subject: &str,
        dispatch: impl FnOnce() -> T,
    ) -> Option<T> {
        let registry = self.registry.upgrade()?;
        let registry = registry.try_lock().ok()?;
        let worker = registry.worker.as_ref()?;
        if registry.generation != self.generation
            || !self.worker.ptr_eq(&Arc::downgrade(worker))
            || !worker.saved_review
            || worker.binding != self.binding
        {
            return None;
        }
        let observed = worker.process_evidence().ok()?;
        let context = observed.context;
        (observed.active
            && context.verification_reads > 0
            && context.tenant_id == tenant
            && context.account == account
            && context.principal_fingerprint.as_ref() == Some(&self.operator)
            && context.review_subject.is_some_and(|s| s.0 == subject))
        .then(dispatch)
    }

    pub(crate) fn while_current<T>(
        &self,
        sessions: &GraphSessions,
        action: impl FnOnce() -> T,
    ) -> Option<T> {
        let registry = sessions.current.lock().ok()?;
        let worker = registry.worker.as_ref()?;
        if registry.generation != self.generation || !self.worker.ptr_eq(&Arc::downgrade(worker)) {
            return None;
        }
        let observed = worker.process_evidence().ok()?;
        (observed.active
            && observed.context.verification_reads > 0
            && observed.context.principal_fingerprint.as_ref() == Some(&self.operator))
        .then(action)
    }

    pub(crate) fn current(&self, sessions: &GraphSessions) -> bool {
        self.while_current(sessions, || ()).is_some()
    }
}

/// Exclusive ARM capability tied to the Graph worker that admitted it.
#[cfg(any(not(test), target_os = "linux"))]
pub(crate) struct PriorArmSession {
    selection: ApplicationWorker,
    worker: Arc<GraphWorker>,
    subject: String,
}

#[cfg(any(not(test), target_os = "linux"))]
impl PriorArmSession {
    pub(crate) fn enroll(selection: &ApplicationWorker, tenant: &str) -> Option<Arc<Self>> {
        let worker = selection.worker.upgrade()?;
        let evidence = worker.process_evidence().ok()?;
        let subject = evidence.context.review_subject?.0;
        selection.while_arm_user(tenant, &selection.binding.account, &subject, || {
            let mut active = worker.arm_lease.try_lock().ok()?;
            if let Some(lease) = active.upgrade() {
                // A retired selection can retain the one worker lease for
                // checkpoint recovery. Re-selection uses that same lease.
                return (lease.selection.generation == selection.generation
                    && lease.selection.registry.ptr_eq(&selection.registry)
                    && lease.subject == subject)
                    .then_some(lease);
            }
            let lease = Arc::new(Self {
                selection: selection.clone(),
                worker: worker.clone(),
                subject: subject.clone(),
            });
            *active = Arc::downgrade(&lease);
            Some(lease)
        })?
    }

    // The adoption caller may already hold the Graph registry. Only hold
    // the lease here. Revocation marks the owned worker cancelled.
    pub(crate) fn guard<T>(&self, action: impl FnOnce() -> T) -> Option<T> {
        let slot = self.worker.arm_lease.try_lock().ok()?;
        if !std::ptr::eq(slot.as_ptr(), self)
            || *self.worker.cancel.borrow()
            || self.worker.created.elapsed() >= SESSION_LIFETIME
        {
            return None;
        }
        Some(action())
    }

    fn check(&self, current: &impl Fn() -> bool) -> AppResult<()> {
        if !current() {
            return Err(invalid("The ARM review is no longer admitted."));
        }
        self.selection
            .while_arm_user(
                &self.selection.binding.tenant_id,
                &self.selection.binding.account,
                &self.subject,
                || self.guard(|| ()),
            )
            .flatten()
            .ok_or_else(|| invalid("The ARM review session changed."))
    }

    pub(crate) async fn read(
        &self,
        parameters: serde_json::Value,
        current: impl Fn() -> bool,
    ) -> AppResult<Vec<u8>> {
        self.check(&current)?;
        let reply = self
            .worker
            .request_admitted(
                "priorArmRead",
                false,
                Duration::from_secs(20),
                Some(parameters),
                || self.check(&current),
            )
            .await?;
        self.check(&current)?;
        reply
            .arm_read
            .map(String::into_bytes)
            .ok_or_else(|| invalid("Owned ARM read absent."))
    }
}

/// Opaque lease on the worker that provided the application review.
#[cfg_attr(test, derive(Clone))]
pub(crate) struct AdoptionSession {
    tenant: Uuid,
    operator: String,
    account: String,
    registry: Weak<Mutex<Registry>>,
    generation: Uuid,
    worker: Weak<GraphWorker>,
}

impl AdoptionSession {
    pub(crate) fn same_worker(&self, other: &Self) -> bool {
        self.generation == other.generation
            && self.registry.ptr_eq(&other.registry)
            && self.worker.ptr_eq(&other.worker)
            && self.identity() == other.identity()
            && self.account == other.account
    }

    pub(crate) fn identity(&self) -> (Uuid, &str) {
        (self.tenant, &self.operator)
    }

    pub(crate) fn account(&self) -> &str {
        &self.account
    }

    pub(crate) fn while_current<T>(
        &self,
        tenant: Uuid,
        operator: &str,
        action: impl FnOnce() -> T,
    ) -> Option<T> {
        let registry = self.registry.upgrade()?;
        let registry = registry.lock().ok()?;
        let worker = self.worker.upgrade()?;
        if self.tenant != tenant
            || self.operator != operator
            || registry.generation != self.generation
            || !registry
                .worker
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &worker))
        {
            return None;
        }
        let observed = worker.process_evidence().ok()?;
        if !observed.active
            || observed.context.verification_reads == 0
            || observed.context.account.to_ascii_lowercase() != self.account
            || Uuid::parse_str(&observed.context.tenant_id).ok() != Some(tenant)
            || observed.context.principal_fingerprint.as_deref() != Some(operator)
        {
            return None;
        }
        // Session replacement uses this same registry lock.
        Some(action())
    }
}

#[derive(Default)]
pub struct GraphSessions {
    #[cfg(test)]
    replace_before_lookup: Mutex<Option<Arc<GraphWorker>>>,
    current: Arc<Mutex<Registry>>,
    last_pim_failure: Mutex<Option<(String, ProcessEvidence)>>,
}

impl GraphSessions {
    pub fn pilot_worker(&self, digest: &str) -> AppResult<Arc<GraphWorker>> {
        self.current
            .lock()
            .map_err(|_| invalid("Graph sessions unavailable."))?
            .worker
            .clone()
            .filter(|w| {
                w.binding.purpose.as_deref() == Some("pimPilot")
                    && w.binding.requirements_digest == digest
            })
            .ok_or_else(|| invalid("Review and connect the selected project pilot first."))
    }

    pub async fn dispose_pim_with_receipt(
        &self,
        digest: &str,
    ) -> AppResult<Option<PimCancellationReceipt>> {
        let (worker, mut receipt) = {
            let mut registry = self
                .current
                .lock()
                .map_err(|_| invalid("Graph sessions unavailable."))?;
            if registry.requirements_digest.as_deref() == Some(digest) {
                let receipt = registry
                    .worker
                    .as_ref()
                    .filter(|worker| {
                        matches!(
                            worker.binding.purpose.as_deref(),
                            Some("pimPlan" | "pimPilot")
                        ) && worker.binding.requirements_digest == digest
                    })
                    .and_then(|worker| {
                        // Linearize the marker with revocation before any await.
                        // Later counters are metadata observations, not wire proof.
                        let snapshot = worker.cancel_with_snapshot();
                        worker.process_evidence().ok().map(|mut evidence| {
                            evidence.active = false;
                            PimCancellationReceipt {
                                requirements_digest: digest.into(),
                                snapshot_source: if snapshot.is_some() {
                                    CancellationSnapshotSource::NativeRequestRevocationV1
                                } else {
                                    CancellationSnapshotSource::AlreadyRevokedNativeWorkerV1
                                },
                                pim_plan_request_in_flight_at_revocation: snapshot,
                                process_evidence: evidence,
                            }
                        })
                    });
                // Also revokes a pending installation with no worker/evidence.
                (registry.revoke(), receipt)
            } else {
                (None, None)
            }
        };
        if let Ok(mut cache) = self.last_pim_failure.lock() {
            if cache.as_ref().is_some_and(|(owner, _)| owner == digest) {
                if worker.is_none() && receipt.is_none() {
                    receipt = cache.take().map(|(_, mut evidence)| {
                        evidence.active = false;
                        PimCancellationReceipt {
                            requirements_digest: digest.into(),
                            snapshot_source:
                                CancellationSnapshotSource::HistoricalProcessEvidenceV1,
                            pim_plan_request_in_flight_at_revocation: None,
                            process_evidence: evidence,
                        }
                    });
                } else {
                    *cache = None;
                }
            }
        }
        // Missing metadata must never prevent pending/auth/request cancellation.
        if let Some(worker) = worker {
            worker.close().await;
        }
        Ok(receipt)
    }
    pub fn pim_evidence(&self, digest: &str) -> AppResult<Option<ProcessEvidence>> {
        let registry = self
            .current
            .lock()
            .map_err(|_| invalid("Graph sessions unavailable."))?;
        let active = registry
            .worker
            .as_ref()
            .filter(|w| {
                w.binding.purpose.as_deref() == Some("pimPlan")
                    && w.binding.requirements_digest == digest
            })
            .map(|w| w.process_evidence())
            .transpose()?;
        if active.is_some() {
            return Ok(active);
        }
        Ok(self
            .last_pim_failure
            .lock()
            .map_err(|_| invalid("PIM receipt unavailable."))?
            .as_ref()
            .filter(|(owner, _)| owner == digest)
            .map(|(_, evidence)| evidence.clone()))
    }

    pub fn retain_pim_failure(&self, worker: &GraphWorker) {
        if worker.binding.purpose.as_deref() != Some("pimPlan") {
            return;
        }
        let Ok(registry) = self.current.lock() else {
            return;
        };
        if !registry
            .worker
            .as_ref()
            .is_some_and(|current| std::ptr::eq(current.as_ref(), worker))
        {
            return;
        }
        if let (Ok(mut cache), Ok(mut evidence)) =
            (self.last_pim_failure.lock(), worker.process_evidence())
        {
            evidence.active = false;
            *cache = Some((worker.binding.requirements_digest.clone(), evidence));
        }
    }
    pub fn acknowledgement_catalog(
        &self,
    ) -> Option<Arc<crate::acknowledgement_provider::Observation>> {
        self.current.lock().ok()?.acknowledgement_catalog.clone()
    }

    pub fn clear_acknowledgement_catalog(&self) {
        if let Ok(mut registry) = self.current.lock() {
            registry.acknowledgement_catalog = None;
            registry.role_refresh = Uuid::new_v4();
        }
    }

    pub async fn refresh_pim_roles(
        &self,
        digest: &str,
        cache: &std::path::Path,
    ) -> AppResult<crate::pim_roles::Catalog> {
        let (worker, ticket, refresh) = {
            let mut registry = self
                .current
                .lock()
                .map_err(|_| invalid("Graph sessions unavailable."))?;
            registry.acknowledgement_catalog = None;
            registry.role_refresh = Uuid::new_v4();
            let worker = registry
                .worker
                .clone()
                .filter(|w| {
                    w.binding.requirements_digest == digest
                        && w.binding.purpose.as_deref() == Some("pimPlan")
                })
                .ok_or_else(|| {
                    invalid("Connect the reviewed PIM identity before refreshing roles.")
                })?;
            (worker, registry.generation, registry.role_refresh)
        };
        let result = worker.pim_roles().await;
        if result.is_err() {
            self.retain_pim_failure(&worker);
            self.invalidate_worker(&worker);
        }
        let catalog = crate::pim_roles::Catalog::live(&worker.binding.tenant_id, result?)?;
        // Publication and cancellation/tenant changes share the registry lock.
        let mut registry = self
            .current
            .lock()
            .map_err(|_| invalid("Graph sessions unavailable."))?;
        if registry.generation != ticket
            || registry.role_refresh != refresh
            || registry
                .worker
                .as_ref()
                .is_none_or(|w| !Arc::ptr_eq(w, &worker))
            || !worker.process_evidence()?.active
        {
            return Err(invalid(
                "Role refresh cancelled or superseded; result discarded.",
            ));
        }
        catalog.save(cache)?;
        registry.acknowledgement_catalog =
            crate::acknowledgement_provider::Observation::from_live_catalog(&catalog).map(Arc::new);
        Ok(catalog)
    }

    pub async fn pim_plan(&self, review: &crate::pim_plan::Review) -> AppResult<serde_json::Value> {
        let (worker, ticket) = {
            let mut registry = self
                .current
                .lock()
                .map_err(|_| invalid("Graph sessions unavailable."))?;
            if registry
                .worker
                .as_ref()
                .is_some_and(|w| w.binding != review.binding)
            {
                registry.revoke();
            }
            let worker = registry
                .worker
                .clone()
                .filter(|w| w.binding == review.binding)
                .ok_or_else(|| {
                    invalid("Approve an owned session for this exact PIM configuration first.")
                })?;
            (worker, registry.generation)
        };
        let result = worker.pim_plan(&review.configuration).await;
        if result.is_err() {
            self.retain_pim_failure(&worker);
            self.invalidate_worker(&worker);
        }
        let plan = result?;
        self.ensure_current(ticket, &worker)?;
        if plan
            .get("tenantId")
            .and_then(|v| v.as_str())
            .is_none_or(|tenant| !tenant.eq_ignore_ascii_case(&review.binding.tenant_id))
            || plan.get("mode").and_then(|v| v.as_str()) != Some("plan")
        {
            self.invalidate_worker(&worker);
            return Err(invalid("PIM plan identity or mode mismatch."));
        }
        if let Err(error) = review.configuration.validate_preview_result(&plan) {
            self.invalidate_worker(&worker);
            return Err(error);
        }
        let execution_evidence = worker.process_evidence()?;
        if !execution_evidence.active {
            return Err(invalid("PIM session was cancelled; artifact discarded."));
        }
        Ok(
            serde_json::json!({ "schemaVersion": "1.0", "sourceCommit": review.source_commit,
            "requirementsDigest": review.binding.requirements_digest, "identity": review.binding,
            "configuration": review.configuration, "previewExistingObjects": review.configuration.preview_existing_objects,
            "ownershipReviewRequired": true, "ownershipEstablished": false, "executionAuthorized": false,
            "ownershipReviewNotice": review.configuration.existing_objects_notice(),
            "executionEvidence": execution_evidence, "plan": plan }),
        )
    }
    // Reserve intent BEFORE a dialog or asynchronous process startup. A cancel
    // with no installed worker still revokes this pending authentication ticket.
    pub fn begin(&self, binding: &GraphBinding) -> AppResult<Uuid> {
        let mut registry = self
            .current
            .lock()
            .map_err(|_| invalid("Graph sessions unavailable."))?;
        registry.revoke();
        registry.requirements_digest = Some(binding.requirements_digest.clone());
        Ok(registry.generation)
    }

    pub async fn install(&self, ticket: Uuid, worker: Arc<GraphWorker>) -> AppResult<()> {
        let old = {
            let mut registry = self
                .current
                .lock()
                .map_err(|_| invalid("Graph sessions unavailable."))?;
            if registry.generation != ticket
                || registry.requirements_digest.as_deref()
                    != Some(&worker.binding.requirements_digest)
            {
                worker.cancel();
                return Err(invalid(
                    "Graph sign-in was cancelled or replaced before installation.",
                ));
            }
            registry.review_sign_in_complete = false;
            registry.worker.replace(worker)
        };
        if let Some(old) = old {
            old.close().await;
        }
        Ok(())
    }

    pub fn ensure_current(&self, ticket: Uuid, worker: &Arc<GraphWorker>) -> AppResult<()> {
        let registry = self
            .current
            .lock()
            .map_err(|_| invalid("Graph sessions unavailable."))?;
        if registry.generation != ticket
            || !registry
                .worker
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, worker))
        {
            return Err(invalid(
                "Graph sign-in/session changed; late completion discarded.",
            ));
        }
        Ok(())
    }

    pub fn invalidate_ticket(&self, ticket: Uuid) {
        if let Ok(mut registry) = self.current.lock() {
            if registry.generation == ticket {
                registry.revoke();
            }
        }
    }

    // Invoked only after the scoped probe and final saved requirements check.
    // Keep the generic IPC result unchanged and withhold the private binding
    // for a saved review. The review panel reads its own local status.
    pub(crate) fn finish_sign_in(
        &self,
        ticket: Uuid,
        worker: &Arc<GraphWorker>,
        snapshot: &RequirementSnapshot,
    ) -> AppResult<Option<GraphBinding>> {
        let mut registry = self
            .current
            .lock()
            .map_err(|_| invalid("Graph sessions unavailable."))?;
        if registry.generation != ticket
            || !registry
                .worker
                .as_ref()
                .is_some_and(|w| Arc::ptr_eq(w, worker))
        {
            return Err(invalid("The Graph sign-in changed."));
        }
        if !worker.saved_review {
            return Ok(Some(worker.binding.clone()));
        }
        self.checked_application_worker(&registry, snapshot)?;
        registry.review_sign_in_complete = true;
        Ok(None)
    }

    pub(crate) fn review_sign_in_verified(&self, snapshot: &RequirementSnapshot) -> bool {
        self.completed_review_worker(snapshot).is_ok()
    }

    // Snapshot the completed sign-in and exact worker under one registry lock.
    pub(crate) fn completed_review_worker(
        &self,
        snapshot: &RequirementSnapshot,
    ) -> AppResult<ApplicationWorker> {
        let unavailable = || invalid("Complete sign-in for this saved review.");
        let registry = self.current.lock().map_err(|_| unavailable())?;
        if !GraphWorker::saved_review(snapshot) || !registry.review_sign_in_complete {
            return Err(unavailable());
        }
        self.checked_application_worker(&registry, snapshot)
    }

    pub(crate) fn application_worker(
        &self,
        requirements: &RequirementSnapshot,
    ) -> AppResult<ApplicationWorker> {
        let registry = self
            .current
            .lock()
            .map_err(|_| invalid("Use the verified Graph session for this saved project."))?;
        self.checked_application_worker(&registry, requirements)
    }

    fn checked_application_worker(
        &self,
        registry: &Registry,
        requirements: &RequirementSnapshot,
    ) -> AppResult<ApplicationWorker> {
        let unavailable = || invalid("Use the verified Graph session for this saved project.");
        let worker = registry.worker.as_ref().ok_or_else(unavailable)?;
        let binding =
            GraphBinding::from_requirements(requirements, worker.binding.account.clone())?;
        if worker.saved_review != GraphWorker::saved_review(requirements)
            || binding != worker.binding
            || registry.requirements_digest.as_ref() != Some(&requirements.digest)
            || !binding
                .scopes
                .iter()
                .any(|s| s.eq_ignore_ascii_case("Application.Read.All"))
        {
            return Err(unavailable());
        }
        let observed = worker.process_evidence()?;
        if !observed.active || observed.context.verification_reads == 0 {
            return Err(unavailable());
        }
        let operator = observed
            .context
            .principal_fingerprint
            .filter(|id| {
                id.len() == 64
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
            .ok_or_else(unavailable)?;
        Ok(ApplicationWorker {
            registry: Arc::downgrade(&self.current),
            binding,
            operator,
            generation: registry.generation,
            #[cfg(not(test))]
            subscription: requirements.requirements.target.subscription_id.clone(),
            worker: Arc::downgrade(worker),
        })
    }

    pub(crate) async fn read_selected_application(
        &self,
        selection: &ApplicationWorker,
        object_id: Uuid,
        current: impl Fn() -> bool,
    ) -> AppResult<crate::application_ownership::ApplicationRead> {
        self.read_application(
            &selection.binding,
            &selection.operator,
            object_id,
            Some(selection),
            current,
        )
        .await
    }

    // Only low-level worker tests may request a read without an admitted worker.
    #[cfg(test)]
    pub(crate) async fn read_existing_application(
        &self,
        binding: &GraphBinding,
        operator: &str,
        object_id: Uuid,
    ) -> AppResult<crate::application_ownership::ApplicationRead> {
        self.read_application(binding, operator, object_id, None, || true)
            .await
    }

    async fn read_application(
        &self,
        binding: &GraphBinding,
        operator: &str,
        object_id: Uuid,
        selection: Option<&ApplicationWorker>,
        current: impl Fn() -> bool,
    ) -> AppResult<crate::application_ownership::ApplicationRead> {
        if object_id.is_nil()
            || operator.len() != 64
            || !operator
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || binding.purpose.is_some()
            || !binding
                .scopes
                .iter()
                .any(|scope| scope.eq_ignore_ascii_case("Application.Read.All"))
        {
            return Err(invalid(
                "An exact application and approved read session are required.",
            ));
        }
        #[cfg(test)]
        {
            // Force replacement after all caller prechecks, before acquisition.
            let next = self.replace_before_lookup.lock().unwrap().take();
            if let Some(next) = next {
                self.replace(next).await?;
            }
        }
        let (worker, generation) = {
            let registry = self
                .current
                .lock()
                .map_err(|_| invalid("Graph sessions unavailable."))?;
            let worker = registry
                .worker
                .as_ref()
                .filter(|worker| {
                    &worker.binding == binding
                        && selection.is_none_or(|selected| {
                            selected.generation == registry.generation
                                && selected.worker.ptr_eq(&Arc::downgrade(worker))
                        })
                })
                .cloned()
                .ok_or_else(|| invalid("No owned Graph session for this application review."))?;
            (worker, registry.generation)
        };
        let observed = worker.process_evidence()?;
        if !observed.active
            || observed.context.verification_reads == 0
            || observed.context.principal_fingerprint.as_deref() != Some(operator)
        {
            return Err(invalid(
                "Graph verification for the approved operator is unavailable.",
            ));
        }
        let response = worker
            .request_admitted(
                "applicationRead",
                false,
                TIMEOUT,
                Some(serde_json::json!({
                    "tenantId": binding.tenant_id,
                    "operatorFingerprint": operator,
                    "objectId": object_id
                })),
                || {
                    if !current() || selection.is_some_and(|s| !s.current(self)) {
                        return Err(invalid("The application read is no longer admitted."));
                    }
                    self.ensure_current(generation, &worker)
                },
            )
            .await;
        let reply = match response {
            Ok(reply) => reply,
            Err(error) => {
                self.invalidate_worker(&worker);
                return Err(error);
            }
        };
        self.ensure_current(generation, &worker)?;
        let evidence = reply
            .evidence
            .ok_or_else(|| invalid("Owned Graph identity absent."))?;
        let tenant =
            Uuid::parse_str(&evidence.tenant_id).map_err(|_| invalid("Invalid Graph tenant."))?;
        if evidence.verification_reads == 0
            || evidence.principal_fingerprint.as_deref() != Some(operator)
            || evidence.account != binding.account
            || !evidence.tenant_id.eq_ignore_ascii_case(&binding.tenant_id)
        {
            return Err(invalid("Application read identity changed."));
        }
        let response = reply
            .application_read
            .ok_or_else(|| invalid("Owned application evidence absent."))?;
        // This is the only minting site. Never look up a fresh lease after a read.
        let session = AdoptionSession {
            registry: Arc::downgrade(&self.current),
            generation,
            worker: Arc::downgrade(&worker),
            tenant,
            operator: operator.into(),
            account: evidence.account.to_ascii_lowercase(),
        };
        crate::application_ownership::ApplicationRead::from_worker(session, response)
    }

    pub async fn verified_binding(
        &self,
        tenant: Option<&str>,
        on_failure: impl FnOnce() -> AppResult<()>,
    ) -> AppResult<Option<(GraphBinding, ContextEvidence)>> {
        let (worker, ticket) = {
            let registry = self
                .current
                .lock()
                .map_err(|_| invalid("Graph sessions unavailable."))?;
            let Some(worker) = registry.worker.as_ref().filter(|worker| {
                !worker.saved_review
                    && tenant
                        .is_none_or(|tenant| worker.binding.tenant_id.eq_ignore_ascii_case(tenant))
            }) else {
                return Ok(None);
            };
            (worker.clone(), registry.generation)
        };
        let result = worker
            .checked_probe(|| self.ensure_current(ticket, &worker))
            .await;
        let mut registry = self
            .current
            .lock()
            .map_err(|_| invalid("Graph sessions unavailable."))?;
        if registry.generation != ticket
            || !registry
                .worker
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, &worker))
        {
            return Ok(None);
        }
        match result {
            Ok(observation) => Ok(Some((worker.binding.clone(), observation))),
            Err(_) => {
                // Keep revocation and approval clearing in the same registry generation.
                registry.revoke();
                on_failure()?;
                Ok(None)
            }
        }
    }

    pub(crate) async fn probe_selected(
        &self,
        ticket: Uuid,
        worker: &Arc<GraphWorker>,
        state: &crate::AppState,
        selection: &crate::requirements::RequirementSelection,
    ) -> AppResult<ContextEvidence> {
        self.probe_exact(ticket, worker, Some((state, selection)))
            .await
    }

    async fn probe_exact(
        &self,
        ticket: Uuid,
        worker: &Arc<GraphWorker>,
        selected: Option<(&crate::AppState, &crate::requirements::RequirementSelection)>,
    ) -> AppResult<ContextEvidence> {
        self.ensure_current(ticket, worker)?;
        let result = worker
            .checked_probe(|| {
                self.ensure_current(ticket, worker)?;
                if worker.saved_review {
                    let (state, selection) =
                        selected.ok_or_else(|| invalid("Saved project selection required."))?;
                    // Resolve without invalidating a replacement that may now
                    // belong to a different selection.
                    let snapshot = crate::resolve_effective_requirements(
                        state,
                        selection.reviewed_contract_digest.clone(),
                        selection.project_path.clone(),
                        selection.environment.clone(),
                        selection.environment_values.clone(),
                        selection.target.clone(),
                    )?;
                    if snapshot.digest != worker.binding.requirements_digest {
                        return Err(invalid("The saved application review changed."));
                    }
                }
                self.ensure_current(ticket, worker)
            })
            .await;
        let evidence = result.inspect_err(|_| self.invalidate_worker(worker))?;
        self.ensure_current(ticket, worker)?;
        Ok(evidence)
    }

    pub fn invalidate_worker(&self, worker: &Arc<GraphWorker>) {
        if let Ok(mut registry) = self.current.lock() {
            if registry
                .worker
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, worker))
            {
                registry.revoke();
            }
        }
    }

    pub fn requirements_changed(&self, digest: &str) -> bool {
        if let Ok(mut registry) = self.current.lock() {
            if registry
                .requirements_digest
                .as_deref()
                .is_some_and(|current| current != digest)
            {
                registry.revoke();
                return true;
            }
        }
        false
    }

    pub fn binding_for(&self, snapshot: &RequirementSnapshot) -> AppResult<GraphBinding> {
        let current = self
            .current
            .lock()
            .map_err(|_| invalid("Graph sessions unavailable."))?
            .worker
            .clone()
            .ok_or_else(|| {
                invalid("Approve an owned Graph session for these requirements first.")
            })?;
        let expected =
            match GraphBinding::from_requirements(snapshot, current.binding.account.clone()) {
                Ok(expected) => expected,
                Err(error) => {
                    self.invalidate_worker(&current);
                    return Err(error);
                }
            };
        if expected != current.binding {
            self.invalidate_worker(&current);
            return Err(invalid(
                "Graph requirements changed; sign-in session discarded.",
            ));
        }
        Ok(expected)
    }

    pub async fn dispose(&self) {
        let worker = self
            .current
            .lock()
            .ok()
            .and_then(|mut registry| registry.revoke());
        if let Ok(mut cache) = self.last_pim_failure.lock() {
            *cache = None;
        }
        if let Some(worker) = worker {
            worker.close().await;
        }
    }

    #[cfg(test)]
    pub async fn replace(&self, worker: Arc<GraphWorker>) -> AppResult<()> {
        let ticket = self.begin(&worker.binding)?;
        self.install(ticket, worker).await
    }

    pub fn invalidate(&self) {
        if let Ok(mut registry) = self.current.lock() {
            registry.revoke();
        }
    }

    pub async fn probe(&self, binding: &GraphBinding) -> AppResult<ContextEvidence> {
        let (worker, ticket) = {
            let mut registry = self
                .current
                .lock()
                .map_err(|_| invalid("Graph sessions unavailable."))?;
            if registry
                .worker
                .as_ref()
                .is_some_and(|worker| &worker.binding != binding)
            {
                registry.revoke();
            }
            (
                registry.worker.clone().ok_or_else(|| {
                    invalid("No owned Graph session for these exact requirements and identity.")
                })?,
                registry.generation,
            )
        };
        if worker.saved_review {
            return Err(invalid(
                "Generic probing cannot refresh an application review.",
            ));
        }
        self.probe_exact(ticket, &worker, None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn binding() -> GraphBinding {
        let mut entry = crate::catalog::entry_by_id("myworkid").unwrap();
        entry.manifest = Some(
            serde_json::from_str(include_str!(
                "../../src/lib/fixtures/conditional-requirements-v1.1.json"
            ))
            .unwrap(),
        );
        let contract = crate::models::ProjectTemplateSnapshot::new(entry).unwrap();
        let snapshot = crate::requirements::resolve(
            &contract,
            &Default::default(),
            "dev",
            crate::models::ExecutionTarget {
                tenant_id: Some("11111111-1111-4111-8111-111111111111".into()),
                subscription_id: None,
                location: None,
                resource_group: None,
            },
        )
        .unwrap();
        GraphBinding::from_requirements(&snapshot, "operator@example.test".into()).unwrap()
    }

    struct Fixture {
        root: tempfile::TempDir,
    }
    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let managed=std::env::var_os("AZD_GUI_GRAPH_TEST_ADAPTER_DIR")
                .expect("Run tools/Test-GraphProcessAdapter.ps1 to build the managed offline substitutes first.");
            for entry in std::fs::read_dir(managed).unwrap() {
                let path = entry.unwrap().path();
                if path.extension().is_some_and(|extension| extension == "dll") {
                    std::fs::copy(&path, root.path().join(path.file_name().unwrap())).unwrap();
                }
            }
            std::fs::write(
                root.path().join("Fake.Graph.psm1"),
                include_str!("../tests/fixtures/graph/Fake.Graph.psm1"),
            )
            .unwrap();
            let fixture = Self { root };
            fixture.control("good", 0);
            fixture
        }
        fn control(&self, mode: &str, delay_ms: u64) {
            std::fs::write(
                self.root.path().join("control.json"),
                json!({"account":"operator@example.test","mode":mode,"delayMs":delay_ms})
                    .to_string(),
            )
            .unwrap();
        }
        async fn worker(&self) -> Arc<GraphWorker> {
            GraphWorker::spawn_with_module(
                binding(),
                Some(&self.root.path().join("Fake.Graph.psm1")),
            )
            .await
            .unwrap()
        }
        fn calls(&self) -> Vec<Value> {
            std::fs::read_to_string(self.root.path().join("calls.jsonl"))
                .unwrap_or_default()
                .lines()
                .filter_map(|s| serde_json::from_str(s).ok())
                .collect()
        }
        async fn wait_for_read(&self) {
            tokio::time::timeout(Duration::from_secs(8), async {
                while !self
                    .calls()
                    .iter()
                    .any(|v| v["kind"] == "protected-read-start")
                {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
            })
            .await
            .expect("fake protected operation did not start");
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "requires the owned Graph adapter with synthetic identity and HTTP dependencies"]
    async fn owned_arm_reader_requires_the_verified_graph_subject_and_projects_only_safe_fields() {
        let (binding, snapshot) =
            crate::application_ownership::tests::selection::typed::probe_inputs();
        for mode in [
            "ok",
            "missingWorkflow",
            "armForeignSubject",
            "armForeignScope",
            "armConsentRequired",
        ] {
            let fixture = Fixture::new();
            let worker = GraphWorker::spawn_scoped(
                binding.clone(),
                Some(&fixture.root.path().join("Fake.Graph.psm1")),
                Some(&snapshot),
            )
            .await
            .unwrap();
            worker.authenticate().await.unwrap();
            worker.checked_probe(|| Ok(())).await.unwrap();
            let sessions = GraphSessions::default();
            let ticket = sessions.begin(&binding).unwrap();
            sessions.install(ticket, worker.clone()).await.unwrap();
            sessions.finish_sign_in(ticket, &worker, &snapshot).unwrap();
            let candidate = sessions.completed_review_worker(&snapshot).unwrap();
            assert!(PriorArmSession::enroll(&candidate, "foreign-tenant").is_none());
            let lease = PriorArmSession::enroll(&candidate, &binding.tenant_id).unwrap();
            let retained = PriorArmSession::enroll(&candidate, &binding.tenant_id).unwrap();
            assert!(Arc::ptr_eq(&lease, &retained));
            let missing_workflow = mode == "missingWorkflow";
            fixture.control(if missing_workflow { "ok" } else { mode }, 0);
            std::fs::write(
                fixture.root.path().join("arm.json"),
                json!({
                    "basePath": "https://example.logic.azure.com/workflows/offline/triggers/manual/paths/invoke",
                    "value": "https://example.logic.azure.com/workflows/offline?sig=private-fixture"
                }).to_string(),
            )
            .unwrap();
            let parameters = json!({
                "subscription": "22222222-2222-4222-8222-222222222222",
                "group": "rg-fixture",
                "deployment": "dev-fixture",
                "workflow": if missing_workflow { "" } else { "fixture" },
                "operation": "callback"
            });
            let response = lease.read(parameters.clone(), || true).await;
            let calls = fixture.calls();
            let reads: Vec<_> = calls
                .iter()
                .filter(|call| call["kind"] == "arm-read")
                .collect();
            if mode == "ok" {
                let body = response.unwrap();
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).unwrap(),
                    json!({
                        "basePath": "https://example.logic.azure.com/workflows/offline/triggers/manual/paths/invoke"
                    })
                );
                assert_eq!(reads.len(), 1);
                assert_eq!(reads[0]["method"], "POST");
                assert_eq!(reads[0]["path"], "/subscriptions/22222222-2222-4222-8222-222222222222/resourceGroups/rg-fixture/providers/Microsoft.Logic/workflows/fixture/triggers/manual/listCallbackUrl");
                let arm_fixture = fixture.root.path().join("arm.json");
                let mut deployment_request = parameters.clone();
                deployment_request["workflow"] = json!("");
                deployment_request["operation"] = json!("deployment");
                let principal_output = "AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID";
                let deployment = json!({
                    "id": "/subscriptions/22222222-2222-4222-8222-222222222222/resourceGroups/rg-fixture/providers/Microsoft.Resources/deployments/dev-fixture",
                    "properties": {
                        "provisioningState": "Succeeded",
                        "outputs": {
                            "AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID": {"type":"String","value":"workflow-resource-id"},
                            (principal_output): {"type":"String","value":"cccccccc-cccc-4ccc-8ccc-cccccccccccc"},
                            "unreviewed": {"type":"String","value":"private-fixture"}
                        }
                    }
                });
                std::fs::write(&arm_fixture, deployment.to_string()).unwrap();
                let body = lease.read(deployment_request, || true).await.unwrap();
                let mut expected = deployment.clone();
                expected["properties"]["outputs"]
                    .as_object_mut()
                    .unwrap()
                    .remove("unreviewed");
                assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), expected);
                assert_eq!(
                    fixture
                        .calls()
                        .iter()
                        .rfind(|call| call["kind"] == "arm-read")
                        .unwrap()["query"],
                    "?api-version=2025-04-01"
                );

                let next = PriorArmSession::enroll(&candidate, &binding.tenant_id).unwrap();
                assert!(Arc::ptr_eq(&retained, &next));
                worker.cancel();
                assert!(next.guard(|| ()).is_none());
                assert!(next.read(parameters, || true).await.is_err());
                assert_eq!(
                    fixture
                        .calls()
                        .iter()
                        .filter(|call| call["kind"] == "arm-read")
                        .count(),
                    2
                );
            } else {
                assert!(response.is_err(), "{mode}");
                assert!(reads.is_empty(), "{mode}");
            }
            worker.close().await;
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline verified /me response and synthetic authentication"]
    async fn typed_subject_rejects_ambiguous_foreign_and_oversized_me() {
        let (binding, snapshot) =
            crate::application_ownership::tests::selection::typed::probe_inputs();
        let id = "abababab-abab-4bab-8bab-abababababab";
        let valid = json!({"id":id}).to_string();
        for body in [
            "{}".into(),
            json!({"id":Uuid::nil()}).to_string(),
            json!({"id":APPLICATION_OBJECT}).to_string(),
            json!({"id":id,"Id":id}).to_string(),
            format!(r#"{{"id":"{id}","id":"{id}"}}"#),
            json!({"id":id,"@odata.type":"#microsoft.graph.servicePrincipal"}).to_string(),
            format!("{valid}{}", " ".repeat(4097 - valid.len())),
        ] {
            let f = Fixture::new();
            std::fs::write(f.root.path().join("me.json"), body).unwrap();
            let worker = GraphWorker::spawn_scoped(
                binding.clone(),
                Some(&f.root.path().join("Fake.Graph.psm1")),
                Some(&snapshot),
            )
            .await
            .unwrap();
            worker.authenticate().await.unwrap();
            assert!(
                worker.checked_probe(|| Ok(())).await.is_err(),
                "invalid subject accepted"
            );
            assert!(!worker.process_evidence().unwrap().active);
            assert_eq!(
                f.calls()
                    .iter()
                    .filter(|v| v["kind"] == "protected-read-start")
                    .count(),
                1
            );
            assert!(!f.calls().iter().any(|v| v["kind"] == "application-read"));
            worker.close().await;
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline owned adapter with synthetic /me body"]
    async fn typed_subject_is_private_and_legacy_me_remains_status_only() {
        let (binding, snapshot) =
            crate::application_ownership::tests::selection::typed::probe_inputs();
        let f = Fixture::new();
        let module = f.root.path().join("Fake.Graph.psm1");
        let raw = "abababab-abab-4bab-8bab-abababababab";
        let digest = "55347dbc0fc6b75c423a8a07c3a8295a1328a90d0b99660e6d23eabe3883faf8";
        let mut body = json!({"id":raw}).to_string().into_bytes();
        body.resize(4096, b' ');
        std::fs::write(f.root.path().join("me.json"), body).unwrap();
        let worker = GraphWorker::spawn_scoped(binding.clone(), Some(&module), Some(&snapshot))
            .await
            .unwrap();
        worker.authenticate().await.unwrap();
        let evidence = worker.checked_probe(|| Ok(())).await.unwrap();
        assert_eq!(evidence.review_subject.as_ref().unwrap().0, digest);
        let process = worker.process_evidence().unwrap();
        for text in [
            serde_json::to_string(&process).unwrap(),
            format!("{process:?}"),
            json!(f.calls()).to_string(),
        ] {
            assert!(
                !text.contains(raw) && !text.contains(digest) && !text.contains("reviewSubject")
            );
        }
        assert_eq!(
            f.calls()
                .iter()
                .filter(|v| v["kind"] == "protected-read-start")
                .count(),
            1
        );
        worker.close().await;
        std::fs::write(f.root.path().join("me.json"), b"{}").unwrap();
        let legacy = GraphWorker::spawn_with_module(binding, Some(&module))
            .await
            .unwrap();
        legacy.authenticate().await.unwrap();
        assert!(legacy.probe().await.unwrap().review_subject.is_none());
        legacy.close().await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline typed review with synthetic authentication, Graph and ARM, real pinned PIM"]
    async fn typed_review_uses_only_saved_gui_ids() {
        let fixture = Fixture::new();
        std::fs::write(
            fixture.root.path().join("application.json"),
            crate::application_ownership::tests::application_body().to_string(),
        )
        .unwrap();
        let start = async |binding: GraphBinding, snapshot: RequirementSnapshot| {
            let worker = GraphWorker::spawn_scoped(
                binding,
                Some(&fixture.root.path().join("Fake.Graph.psm1")),
                Some(&snapshot),
            )
            .await
            .unwrap();
            worker.authenticate().await.unwrap();
            worker.checked_probe(|| Ok(())).await.unwrap();
            let sessions = GraphSessions::default();
            sessions.replace(worker).await.unwrap();
            sessions
        };
        let reads = || {
            fixture
                .calls()
                .iter()
                .filter(|c| c["kind"] == "application-read")
                .count()
        };
        crate::command_runner::READ_ONLY_WIZARD
            .scope(
                (),
                crate::application_ownership::tests::selection::typed::exercise_typed(start, reads),
            )
            .await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "synthetic exclusive ARM provider and offline Graph worker"]
    async fn typed_arm_lease_rejects_untrusted_or_replaced_context() {
        dispatch_fixture("arm-lease").await;
        dispatch_fixture("arm-foreign-worker").await;
    }

    #[cfg(target_os = "linux")]
    async fn dispatch_fixture(case: &str) {
        let fixture = Fixture::new();
        if case == "arm-foreign-worker" {
            fixture.control("otherReviewUser", 0);
        }
        std::fs::write(
            fixture.root.path().join("application.json"),
            crate::application_ownership::tests::application_body().to_string(),
        )
        .unwrap();
        let start = async |binding: GraphBinding, snapshot: RequirementSnapshot| {
            let worker = GraphWorker::spawn_scoped(
                binding,
                Some(&fixture.root.path().join("Fake.Graph.psm1")),
                Some(&snapshot),
            )
            .await
            .unwrap();
            if !matches!(case, "status" | "pilot") {
                worker.authenticate().await.unwrap();
                worker.checked_probe(|| Ok(())).await.unwrap();
            }
            worker
        };
        let counts = || {
            let calls = fixture.calls();
            (
                calls
                    .iter()
                    .filter(|v| v["kind"] == "protected-read-start")
                    .count(),
                calls
                    .iter()
                    .filter(|v| v["kind"] == "application-read")
                    .count(),
            )
        };
        crate::command_runner::READ_ONLY_WIZARD
            .scope(
                (),
                crate::application_ownership::tests::selection::typed::dispatch_case(
                    case, start, counts,
                ),
            )
            .await;
    }
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline scoped sign-in with synthetic authentication and Graph"]
    async fn saved_review_status_is_local_and_bound_to_completed_sign_in() {
        dispatch_fixture("status").await;
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[tokio::test]
    #[ignore = "offline saved command route with synthetic Graph and ARM"]
    async fn saved_pilot_selection_reaches_verifier_without_writes() {
        dispatch_fixture("pilot").await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline synthetic Graph and ARM"]
    async fn pending_selection_revocation_releases_guards_and_rejects_late_input() {
        for case in [
            "modal-picker",
            "modal-confirm",
            "modal-picker-saved",
            "modal-confirm-saved",
        ] {
            dispatch_fixture(case).await;
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline synthetic Graph and ARM"]
    async fn dispatch_guard_refresh() {
        dispatch_fixture("refresh").await;
    }
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline synthetic Graph and ARM"]
    async fn dispatch_guard_arm() {
        for case in ["arm", "verify", "confirm"] {
            dispatch_fixture(case).await;
        }
    }
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline synthetic Graph and ARM"]
    async fn dispatch_guard_transport() {
        dispatch_fixture("transport").await;
    }
    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline normal GUI intent and synthetic azd writer"]
    async fn dispatch_guard_gui_save() {
        dispatch_fixture("save").await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline synthetic Graph and ARM"]
    async fn dispatch_guard_checkpoint_and_generation() {
        for case in [
            "checkpoint",
            "replacement",
            "queued-checkpoint",
            "queued-ticket",
            "probe",
        ] {
            dispatch_fixture(case).await;
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline synthetic Graph"]
    async fn dispatch_guard_ordinary_refresh() {
        let fixture = Fixture::new();
        let worker = fixture.application_worker(true).await;
        worker.authenticate().await.unwrap();
        let sessions = GraphSessions::default();
        sessions.replace(worker.clone()).await.unwrap();
        assert!(sessions
            .verified_binding(Some("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"), || {
                panic!("a foreign target must not invalidate approvals")
            })
            .await
            .unwrap()
            .is_none());
        let (binding, _) = sessions
            .verified_binding(Some(&worker.binding.tenant_id), || Ok(()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(binding, worker.binding);
        assert_eq!(
            fixture
                .calls()
                .iter()
                .filter(|v| v["kind"] == "protected-read-start")
                .count(),
            1
        );
        fixture.control("applicationExpired", 0);
        let mut revoked = false;
        assert!(sessions
            .verified_binding(Some(&worker.binding.tenant_id), || {
                revoked = true;
                Ok(())
            })
            .await
            .unwrap()
            .is_none());
        assert!(revoked);
        assert!(sessions
            .verified_binding(Some(&worker.binding.tenant_id), || {
                panic!("an already revoked session must not clear approvals again")
            })
            .await
            .unwrap()
            .is_none());
        worker.close().await;
    }

    const APPLICATION_TENANT: &str = "11111111-1111-4111-8111-111111111111";
    const APPLICATION_OBJECT: &str = "33333333-3333-4333-8333-333333333333";
    const APPLICATION_URI: &str = "https://graph.microsoft.com/v1.0/applications/33333333-3333-4333-8333-333333333333?$select=id,appId,signInAudience,identifierUris,api";

    impl Fixture {
        async fn application_worker(&self, grant_scope: bool) -> Arc<GraphWorker> {
            let mut binding = binding();
            if grant_scope {
                binding.scopes.push("Application.Read.All".into());
            }
            GraphWorker::spawn_with_module(binding, Some(&self.root.path().join("Fake.Graph.psm1")))
                .await
                .unwrap()
        }
    }

    async fn request_application(worker: &GraphWorker, parameters: Value) -> AppResult<Reply> {
        worker
            .request_parameters("applicationRead", false, TIMEOUT, Some(parameters))
            .await
    }

    fn application_parameters(tenant: &str, operator: &str, object: &str) -> Value {
        json!({"tenantId":tenant, "operatorFingerprint":operator, "objectId":object})
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell application worker; substitutes MSAL and HTTP"]
    async fn wizard_prior_deployment_reads_only_before_native_decision() {
        use crate::application_ownership::tests as ownership;
        let fixture = Fixture::new();
        std::fs::write(
            fixture.root.path().join("application.json"),
            ownership::application_body().to_string(),
        )
        .unwrap();
        let sessions = GraphSessions::default();
        let worker = GraphWorker::spawn_with_module(
            ownership::selector_binding(),
            Some(&fixture.root.path().join("Fake.Graph.psm1")),
        )
        .await
        .unwrap();
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        sessions.replace(worker.clone()).await.unwrap();
        crate::command_runner::READ_ONLY_WIZARD
            .scope(
                (),
                ownership::exercise_wizard(
                    &sessions,
                    #[cfg(target_os = "linux")]
                    fixture.root.path(),
                ),
            )
            .await;
        let calls = fixture.calls();
        #[cfg(target_os = "linux")]
        assert_eq!(
            calls.len(),
            8 + crate::application_ownership::adoption::tests::graph_reads()
        );
        #[cfg(not(target_os = "linux"))]
        assert_eq!(calls.len(), 8);
        for read in &calls[3..] {
            assert_eq!(read["kind"], "application-read");
            assert_eq!(read["method"], "GET");
            assert_eq!(read["uri"], APPLICATION_URI);
        }
        worker.close().await;
    }

    #[tokio::test]
    #[ignore = "offline prior-deployment selector with synthetic ARM and Graph"]
    async fn prior_deployment_requires_archived_principal_before_workflow_read() {
        let (_fixture, sessions, worker) = selection_worker().await;
        crate::command_runner::READ_ONLY_WIZARD
            .scope(
                (),
                crate::application_ownership::tests::selection::archived_principal_required(
                    &sessions,
                ),
            )
            .await;
        worker.close().await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline host with synthetic ARM, identity and dialogs and pinned PIM"]
    async fn native_host_selection_review_recovery_and_one_shot_adoption() {
        use crate::application_ownership::tests as ownership;
        let (_fixture, sessions, worker) = selection_worker().await;
        crate::command_runner::READ_ONLY_WIZARD
            .scope((), ownership::selection::host_flow(sessions))
            .await;
        worker.close().await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline host with a verified worker and a withheld adoption provision"]
    async fn missing_provision_spends_the_held_review_before_confirmation_or_spawn() {
        use crate::application_ownership::tests::selection;
        let (fixture, sessions, worker) = selection_worker().await;
        crate::command_runner::READ_ONLY_WIZARD
            .scope((), selection::missing_provision(sessions))
            .await;
        // Selection, selection recheck and review only. No adoption evidence requests.
        assert_eq!(
            fixture
                .calls()
                .iter()
                .filter(|c| c["kind"] == "application-read")
                .count(),
            3
        );
        worker.close().await;
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline wizard lifetime with verified worker and fake dialogs"]
    async fn dropped_and_expired_selection_release_both_guards_without_late_admission() {
        use crate::application_ownership::tests as ownership;
        let (fixture, sessions, worker) = selection_worker().await;
        crate::command_runner::READ_ONLY_WIZARD
            .scope((), ownership::selection::selection_lifetime(sessions))
            .await;
        // Only the cancelled confirmation reached the first Graph read.
        assert_eq!(
            fixture
                .calls()
                .iter()
                .filter(|v| v["kind"] == "application-read")
                .count(),
            1
        );
        worker.close().await;
    }

    async fn selection_worker() -> (Fixture, GraphSessions, Arc<GraphWorker>) {
        use crate::application_ownership::tests as ownership;
        let fixture = Fixture::new();
        let root = fixture.root.path();
        std::fs::write(
            root.join("application.json"),
            ownership::application_body().to_string(),
        )
        .unwrap();
        let sessions = GraphSessions::default();
        let worker = GraphWorker::spawn_with_module(
            ownership::selector_binding(),
            Some(&root.join("Fake.Graph.psm1")),
        )
        .await
        .unwrap();
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        sessions.replace(worker.clone()).await.unwrap();
        (fixture, sessions, worker)
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    #[ignore = "offline post-admission dispatch with real owned workers and synthetic MSAL, HTTP and ARM"]
    async fn replacement_at_dispatch_never_receives_a_post_admission_read() {
        use crate::application_ownership::tests as ownership;
        let mut dispatches = Vec::new();
        for adoption in [false, true] {
            let original = Fixture::new();
            let replacement = Fixture::new();
            let mut workers = Vec::new();
            for fixture in [&original, &replacement] {
                let root = fixture.root.path();
                std::fs::write(
                    root.join("application.json"),
                    ownership::application_body().to_string(),
                )
                .unwrap();
                let worker = GraphWorker::spawn_with_module(
                    ownership::selector_binding(),
                    Some(&root.join("Fake.Graph.psm1")),
                )
                .await
                .unwrap();
                worker.authenticate().await.unwrap();
                let identity = worker.probe().await.unwrap().principal_fingerprint.unwrap();
                workers.push((worker, identity));
            }
            let (next, principal) = workers.pop().unwrap();
            let (first, operator) = workers.pop().unwrap();
            assert_eq!(operator, principal);
            assert_eq!(first.binding, next.binding);
            let sessions = GraphSessions::default();
            sessions.replace(first.clone()).await.unwrap();
            crate::command_runner::READ_ONLY_WIZARD
                .scope((), async {
                    let reads = || {
                        replacement
                            .calls()
                            .iter()
                            .filter(|c| c["kind"] == "application-read")
                            .count()
                    };
                    assert_eq!(reads(), 0);
                    ownership::selection::dispatch(&sessions, adoption, || {
                        *sessions.replace_before_lookup.lock().unwrap() = Some(next.clone());
                    })
                    .await;
                    assert!(sessions.replace_before_lookup.lock().unwrap().is_none());
                    assert!(Arc::ptr_eq(
                        sessions.current.lock().unwrap().worker.as_ref().unwrap(),
                        &next
                    ));
                    dispatches.push(reads());
                })
                .await;
            sessions.invalidate();
            first.close().await;
            next.close().await;
        }
        assert_eq!(
            dispatches,
            [0, 0],
            "reads on replacement during verification and adoption"
        );
    }

    #[tokio::test]
    #[ignore = "offline native selector with real owned PowerShell worker and synthetic MSAL, HTTP and ARM"]
    async fn application_worker_native_selection_rechecks_scope_identity_and_revocation() {
        use crate::application_ownership::tests::{self as ownership, selection};
        let fixture = Fixture::new();
        let graph = fixture.root.path();
        let module = graph.join("Fake.Graph.psm1");
        std::fs::write(
            graph.join("application.json"),
            ownership::application_body().to_string(),
        )
        .unwrap();
        let sessions = GraphSessions::default();
        crate::command_runner::READ_ONLY_WIZARD
            .scope((), async {
                selection::blocked(&sessions,4).await;
                for case in ["digest", "scope", "purpose", "unverified"] {
                    let mut binding = ownership::selector_binding();
                    match case {
                        "purpose" => {
                            binding.purpose=Some("pimPlan".into());
                            binding.probe_uri="https://graph.microsoft.com/v1.0/identity/conditionalAccess/policies?$top=1&$select=id".into();
                            binding.scopes=vec!["Policy.Read.All".into()];
                        }
                        "digest" => binding.requirements_digest = "b".repeat(64),
                        "scope" => binding.scopes.retain(|s| s != "Application.Read.All"),
                        _ => (),
                    }
                    let worker = GraphWorker::spawn_with_module(binding, Some(&module))
                        .await
                        .unwrap();
                    worker.authenticate().await.unwrap();
                    if case != "unverified" {
                        worker.probe().await.unwrap();
                    }
                    sessions.replace(worker.clone()).await.unwrap();
                    selection::blocked(&sessions,4).await;
                    sessions.invalidate();
                    worker.close().await;
                }
                assert!(fixture
                    .calls()
                    .iter()
                    .all(|c| c["kind"] != "application-read"));
                let worker =
                    GraphWorker::spawn_with_module(ownership::selector_binding(), Some(&module))
                        .await
                        .unwrap();
                worker.authenticate().await.unwrap();
                let principal = worker.probe().await.unwrap().principal_fingerprint;
                sessions.replace(worker.clone()).await.unwrap();
                let next =
                    GraphWorker::spawn_with_module(ownership::selector_binding(), Some(&module))
                        .await
                        .unwrap();
                next.authenticate().await.unwrap();
                assert_eq!(principal, next.probe().await.unwrap().principal_fingerprint);
                selection::exercise(&sessions, graph, async || {
                    sessions.replace(next.clone()).await.unwrap();
                })
                .await;
                let before = fixture.calls().len();
                fixture.control("applicationExpired", 0);
                selection::blocked(&sessions,0).await;
                assert_eq!(fixture.calls().len(), before);
                sessions.invalidate();
                next.close().await;
                worker.close().await;
            })
            .await;
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell application worker; substitutes MSAL and HTTP"]
    async fn application_worker_replacement_cannot_adopt_an_earlier_read() {
        use crate::application_ownership::tests as ownership;
        let fixture = Fixture::new();
        std::fs::write(
            fixture.root.path().join("application.json"),
            ownership::application_body().to_string(),
        )
        .unwrap();
        let object = Uuid::parse_str(APPLICATION_OBJECT).unwrap();
        for replacement in ["same-binding", "no-application-scope", "pimPlan"] {
            let sessions = GraphSessions::default();
            let worker = fixture.application_worker(true).await;
            worker.authenticate().await.unwrap();
            let operator = worker.probe().await.unwrap().principal_fingerprint.unwrap();
            sessions.replace(worker.clone()).await.unwrap();
            let read = sessions
                .read_existing_application(&worker.binding, &operator, object)
                .await
                .unwrap();
            let receipt = ownership::verify_worker_response(read, 200, None).unwrap();
            assert!(receipt.is_current());

            let next = if replacement == "pimPlan" {
                let mut plan = binding();
                plan.purpose = Some("pimPlan".into());
                plan.probe_uri = "https://graph.microsoft.com/v1.0/identity/conditionalAccess/policies?$top=1&$select=id".into();
                plan.scopes = vec!["Policy.Read.All".into()];
                GraphWorker::spawn_with_module(
                    plan,
                    Some(&fixture.root.path().join("Fake.Graph.psm1")),
                )
                .await
                .unwrap()
            } else {
                fixture
                    .application_worker(replacement == "same-binding")
                    .await
            };
            next.authenticate().await.unwrap();
            let verified = next.probe().await.unwrap();
            assert_eq!(
                verified.principal_fingerprint.as_deref(),
                Some(operator.as_str())
            );
            sessions.replace(next.clone()).await.unwrap();
            let new_read = sessions
                .read_existing_application(&next.binding, &operator, object)
                .await;
            if replacement == "same-binding" {
                assert!(
                    ownership::verify_worker_response(new_read.unwrap(), 200, None)
                        .unwrap()
                        .is_current()
                );
            } else {
                assert!(new_read.is_err());
            }
            assert!(!receipt.is_current());
            sessions.invalidate();
            next.close().await;
            worker.close().await;
        }
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell application worker; substitutes MSAL and HTTP"]
    async fn application_worker_reads_exact_object_once_and_reuses_only_verified_credential() {
        use crate::application_ownership::{tests as ownership, Unknown};

        for (status, mode, expected, probes) in [
            (200, "good", None, 1),
            (200, "good", None, 2),
            (403, "good", Some(Unknown::AccessDenied), 1),
            (302, "good", Some(Unknown::Incomplete), 1),
            (
                200,
                "applicationOversizedStream",
                Some(Unknown::Incomplete),
                1,
            ),
        ] {
            let fixture = Fixture::new();
            let worker = fixture.application_worker(true).await;
            worker.authenticate().await.unwrap();
            let mut verified = worker.probe().await.unwrap();
            for _ in 1..probes {
                verified = worker.probe().await.unwrap();
            }
            let operator = verified.principal_fingerprint.unwrap();
            std::fs::write(
                fixture.root.path().join("application.json"),
                ownership::application_body().to_string(),
            )
            .unwrap();
            std::fs::write(
                fixture.root.path().join("control.json"),
                json!({"account":"operator@example.test","mode":mode,"delayMs":0,"responseStatus":status}).to_string(),
            )
            .unwrap();

            let sessions = GraphSessions::default();
            sessions.replace(worker.clone()).await.unwrap();
            let object = Uuid::parse_str(APPLICATION_OBJECT).unwrap();
            let mut foreign = worker.binding.clone();
            foreign.tenant_id = "44444444-4444-4444-8444-444444444444".into();
            let other_operator = "0".repeat(64);
            for (binding, supplied_operator, object) in [
                (&foreign, operator.as_str(), object),
                (&worker.binding, other_operator.as_str(), object),
                (&worker.binding, operator.as_str(), Uuid::nil()),
            ] {
                assert!(sessions
                    .read_existing_application(binding, supplied_operator, object)
                    .await
                    .is_err());
            }
            assert_eq!(fixture.calls().len(), 2 * probes as usize + 1);
            let response = sessions
                .read_existing_application(&worker.binding, &operator, object)
                .await
                .unwrap();
            let context = worker.process_evidence().unwrap().context;
            assert_eq!(context.tenant_id, APPLICATION_TENANT);
            assert_eq!(
                context.principal_fingerprint.as_deref(),
                Some(operator.as_str())
            );
            assert_eq!(context.verification_reads, probes);
            let receipt = ownership::verify_worker_response(response, status, expected);
            let calls = fixture.calls();
            assert_eq!(calls.len(), 2 * probes as usize + 2);
            let authenticate = &calls[0];
            let read = calls.last().unwrap();
            let (probe_calls, remainder) = calls[1..calls.len() - 1].as_chunks::<2>();
            assert!(remainder.is_empty());
            for [start, end] in probe_calls {
                assert_eq!(start["kind"], "protected-read-start");
                assert_eq!(end["kind"], "protected-read-end");
            }
            assert_eq!(authenticate["kind"], "connect");
            assert_eq!(
                authenticate["scopes"],
                json!(["Directory.Read.All", "Application.Read.All"])
            );
            assert_eq!(read["kind"], "application-read");
            assert_eq!(read["method"], "GET");
            assert_eq!(read["uri"], APPLICATION_URI);
            assert!(calls.iter().all(|call| call["pid"] == worker.pid));
            sessions.invalidate();
            if let Some(receipt) = receipt {
                assert!(!receipt.is_current());
            }
            worker.close().await;
        }
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell application worker; substitutes MSAL and HTTP"]
    async fn application_worker_rejects_unverified_scope_identity_and_arbitrary_request() {
        for case in [
            "unverified",
            "tenant",
            "operator",
            "missingScope",
            "extraGrant",
            "changedClient",
            "expiredCredential",
            "object",
            "endpoint",
            "interactive",
        ] {
            let fixture = Fixture::new();
            if case == "extraGrant" {
                fixture.control("unrequestedApplicationGrant", 0);
            }
            let worker = fixture
                .application_worker(!matches!(case, "missingScope" | "extraGrant"))
                .await;
            worker.authenticate().await.unwrap();
            let evidence = if case == "unverified" {
                worker.process_evidence().unwrap().context
            } else {
                worker.probe().await.unwrap()
            };
            let operator = evidence.principal_fingerprint.unwrap();
            let mut parameters =
                application_parameters(APPLICATION_TENANT, &operator, APPLICATION_OBJECT);
            match case {
                "tenant" => parameters["tenantId"] = json!(Uuid::new_v4()),
                "operator" => parameters["operatorFingerprint"] = json!("f".repeat(64)),
                "object" => parameters["objectId"] = json!("00000000-0000-0000-0000-000000000000"),
                "endpoint" => parameters["uri"] = json!("https://example.invalid/"),
                "changedClient" => fixture.control("client", 0),
                "expiredCredential" => fixture.control("applicationExpired", 0),
                _ => {}
            }
            let rejected = if case == "interactive" {
                worker
                    .request_parameters("applicationRead", true, TIMEOUT, Some(parameters))
                    .await
            } else {
                request_application(&worker, parameters).await
            };
            assert!(rejected.is_err(), "{case}");
            assert!(
                !fixture
                    .calls()
                    .iter()
                    .any(|call| call["kind"] == "application-read"),
                "{case}"
            );
            worker.close().await;
        }
    }

    #[test]
    fn exact_binding_never_adds_probe_permissions_or_accepts_default_scope() {
        let expected = binding();
        assert_eq!(expected.scopes, ["Directory.Read.All"]);
        assert!(!expected.scopes.iter().any(|s| s == "User.Read"));
        let mut invalid_binding = expected;
        invalid_binding.scopes = vec![".default".into()];
        assert!(invalid_binding.validate().is_err());
    }

    #[test]
    fn graph_binding_uses_the_sdk_default_without_caller_client_input() {
        let binding = binding();
        assert_eq!(binding.client_id, GRAPH_SDK_CLIENT_ID);
        assert!(binding.validate().is_ok());
    }

    fn pim_review() -> crate::pim_plan::Review {
        pim_review_with_preview(false)
    }

    fn pim_review_with_preview(preview: bool) -> crate::pim_plan::Review {
        serde_json::from_value::<crate::pim_plan::Input>(json!({
            "reviewId":"99999999-9999-4999-8999-999999999999", "account":"operator@example.test", "tenantId":"11111111-1111-4111-8111-111111111111",
            "configuration": {
                "previewExistingObjects":preview,
                "privilegedRoleIds":["33333333-3333-4333-8333-333333333333"], "lessPrivilegedRoleIds":[],
                "privilegedAuthenticationProfile":"mfa", "lessPrivilegedAuthenticationProfile":"mfa",
                "privilegedDeviceRequirement":"none", "lessPrivilegedDeviceRequirement":"none"
            }
        })).unwrap().review().unwrap()
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell role catalog; substitutes MSAL and HTTP"]
    async fn role_catalog_refresh_commits_only_complete_current_results() {
        const URI: &str =
            "https://graph.microsoft.com/v1.0/roleManagement/directory/roleDefinitions";
        let fixture = Fixture::new();
        let review = pim_review();
        let worker = fixture.pim_worker(&review).await;
        let mut responses: Value =
            serde_json::from_str(include_str!("../graph-adapter-tests/pim-responses.json"))
                .unwrap();
        responses[URI] = json!({"value":[],"@odata.nextLink":format!("{URI}?$skiptoken=roles")});
        responses[format!("{URI}?$skiptoken=roles")] = json!({"value":[{"id":"33333333-3333-4333-8333-333333333333", "displayName":"Custom pilot role", "isBuiltIn":false,"isEnabled":true}]});
        std::fs::write(
            fixture.root.path().join("responses.json"),
            responses.to_string(),
        )
        .unwrap();
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let sessions = GraphSessions::default();
        let ticket = sessions.begin(&review.binding).unwrap();
        sessions.install(ticket, worker.clone()).await.unwrap();
        let cache = fixture.root.path().join("role-cache");
        let catalog = sessions
            .refresh_pim_roles(&review.binding.requirements_digest, &cache)
            .await
            .unwrap();
        assert_eq!(catalog.roles.len(), 1);
        assert_eq!(catalog.roles[0].is_built_in, Some(false));
        assert_eq!(catalog.roles[0].is_privileged, Some(true));
        let observed = sessions.acknowledgement_catalog().unwrap();
        let declaration = crate::acknowledgement_provider::Declaration {
            id: crate::acknowledgement_provider::Provider::EntraPimRoleDefinitions,
            classification: crate::acknowledgement_provider::Classification::Privileged,
            selected_ids_field: None,
        };
        let tenant = review.binding.tenant_id.parse().unwrap();
        assert_eq!(
            observed.view(tenant, &declaration).unwrap().ids,
            [catalog.roles[0].id.clone()]
        );
        let saved = crate::pim_roles::Catalog::load(&cache, &review.binding.tenant_id)
            .unwrap()
            .unwrap();
        assert_eq!(saved.source, "cached");
        assert_eq!(saved.retrieved_at, catalog.retrieved_at);
        // Second-page failure must retain the prior complete cache and close the worker.
        responses[format!("{URI}?$skiptoken=roles")] = json!({"invalid":[]});
        std::fs::write(
            fixture.root.path().join("responses.json"),
            responses.to_string(),
        )
        .unwrap();
        assert!(sessions
            .refresh_pim_roles(&review.binding.requirements_digest, &cache)
            .await
            .is_err());
        assert!(sessions.acknowledgement_catalog().is_none());
        let retained = crate::pim_roles::Catalog::load(&cache, &review.binding.tenant_id)
            .unwrap()
            .unwrap();
        assert_eq!(retained.retrieved_at, saved.retrieved_at);
        assert_eq!(retained.roles, saved.roles);
        assert!(!worker.process_evidence().unwrap().active);
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell role cancellation; substitutes MSAL and HTTP"]
    async fn cancelled_role_refresh_does_not_publish_late_cache() {
        let fixture = Fixture::new();
        let review = pim_review();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        std::fs::write(
            fixture.root.path().join("control.json"),
            json!({"account":"operator@example.test","mode":"pim","delayMs":1500}).to_string(),
        )
        .unwrap();
        let sessions = Arc::new(GraphSessions::default());
        let ticket = sessions.begin(&review.binding).unwrap();
        sessions.install(ticket, worker.clone()).await.unwrap();
        let cache = fixture.root.path().join("cancelled-cache");
        let path = cache.clone();
        let copy = sessions.clone();
        let digest = review.binding.requirements_digest.clone();
        let task = tokio::spawn(async move { copy.refresh_pim_roles(&digest, &path).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        sessions.dispose().await;
        assert!(task.await.unwrap().is_err());
        assert!(!cache.exists());
        assert!(sessions.acknowledgement_catalog().is_none());
    }

    #[test]
    fn pim_diagnostic_locations_match_the_exact_pinned_planner() {
        use sha2::{Digest, Sha256};
        let planner = include_str!("../pim-template/AzdPim.Graph.psm1");
        let worker = include_str!("graph_worker.ps1");
        assert!(worker.contains(&hex::encode(Sha256::digest(planner.as_bytes()))));
        for (line, text) in [
            (344, "$policy.rules"),
            (345, "$rule.isEnabled"),
            (607, "$_.displayName"),
            (609, "Multiple authentication contexts"),
            (613, "already exists as"),
            (623, "$unused ="),
            (634, "No unused authentication context slots"),
            (794, "Multiple Conditional Access policies"),
            (808, "Do not retry the POST"),
            (812, "Conditional Access policy"),
            (925, "already requires authentication context"),
        ] {
            assert!(planner.lines().nth(line - 1).unwrap().contains(text));
        }
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM diagnostics; substitutes MSAL and HTTP"]
    async fn pinned_planner_failures_have_closed_safe_diagnostics_and_revoke_the_worker() {
        const CONTEXTS: &str = "https://graph.microsoft.com/v1.0/identity/conditionalAccess/authenticationContextClassReferences";
        const POLICIES: &str =
            "https://graph.microsoft.com/beta/identity/conditionalAccess/policies?$top=999";
        const ROLE_POLICIES: &str = "https://graph.microsoft.com/v1.0/policies/roleManagementPolicies?$filter=scopeId%20eq%20%27%2F%27%20and%20scopeType%20eq%20%27DirectoryRole%27&$expand=rules&$top=999";
        const INVENTORY: &str = "https://graph.microsoft.com/beta/roleManagement/directory/roleDefinitions?$filter=isPrivileged%20eq%20true&$skiptoken=offline-fixture";
        const SECRET: &str = "fixture-sensitive-role-or-policy-value";
        for (case, expected) in [
            (
                "context_exists",
                "An authentication context with the planned name already exists.",
            ),
            (
                "context_duplicate",
                "Multiple authentication contexts have the planned name.",
            ),
            (
                "slots_full",
                "No unused authentication context slot is available",
            ),
            (
                "ca_exists",
                "A Conditional Access policy with the planned name already exists.",
            ),
            (
                "ca_duplicate",
                "Multiple Conditional Access policies have the planned name.",
            ),
            (
                "role_conflict",
                "A selected role already requires a different authentication context.",
            ),
            (
                "context_identity",
                "Returned authentication context identity data is incomplete",
            ),
            (
                "context_slot",
                "Returned authentication context availability or ownership metadata is incomplete",
            ),
            (
                "role_references",
                "Returned role-policy reference data is incomplete",
            ),
            (
                "ca_references",
                "Returned Conditional Access reference data has an unsupported shape.",
            ),
            (
                "role_policy",
                "Returned role-policy assignment or rule data is incomplete",
            ),
            ("changed_pin", "PIM planner could not build a plan"),
        ] {
            let fixture = Fixture::new();
            let review = pim_review();
            let worker = fixture.pim_worker(&review).await;
            let mut responses: Value =
                serde_json::from_str(include_str!("../graph-adapter-tests/pim-responses.json"))
                    .unwrap();
            responses[INVENTORY]["value"][0]["displayName"] = json!(SECRET);
            match case {
                "context_exists" | "changed_pin" => responses[CONTEXTS]["value"] = json!([{ "id":SECRET, "displayName":"PIM Privileged Roles" }]),
                "context_duplicate" => responses[CONTEXTS]["value"] = json!([{ "id":SECRET, "displayName":"PIM Privileged Roles" }, {"id":"c2", "displayName":"PIM Privileged Roles"}]),
                "slots_full" => responses[CONTEXTS]["value"] = json!((1..=25).map(|n| json!({"id":format!("c{n}"),"displayName":format!("{SECRET}-{n}"),"isAvailable":true,"description":SECRET})).collect::<Vec<_>>()),
                "ca_exists" => responses[POLICIES]["value"] = json!([{ "id":SECRET, "displayName":"PIM - Privileged Roles - Require reauthentication", "conditions":{} }]),
                "ca_duplicate" => responses[POLICIES]["value"] = json!([{ "id":SECRET, "displayName":"PIM - Privileged Roles - Require reauthentication", "conditions":{} }, {"id":"second-policy","displayName":"PIM - Privileged Roles - Require reauthentication","conditions":{}}]),
                "role_conflict" => { responses[ROLE_POLICIES]["value"][0]["rules"][0]["isEnabled"] = json!(true); responses[ROLE_POLICIES]["value"][0]["rules"][0]["claimValue"] = json!("c2"); },
                "context_identity" => responses[CONTEXTS]["value"] = json!([{ "id":SECRET }]),
                "context_slot" => responses[CONTEXTS]["value"] = json!([{ "id":"c1", "displayName":"", "description":SECRET }]),
                "role_references" => { responses[ROLE_POLICIES]["value"][0].as_object_mut().unwrap().remove("rules"); },
                "ca_references" => responses[POLICIES]["value"] = json!([{ "id":SECRET, "conditions":{"applications":{"includeAuthenticationContextClassReferences":SECRET}} }]),
                "role_policy" => responses[ROLE_POLICIES]["value"][0]["rules"] = json!([]),
                _ => unreachable!(),
            }
            std::fs::write(
                fixture.root.path().join("responses.json"),
                responses.to_string(),
            )
            .unwrap();
            if case == "changed_pin" {
                let transport = worker.transport.lock().await;
                let planner = transport
                    .as_ref()
                    .unwrap()
                    ._files
                    .path()
                    .join("AzdPim.Graph.psm1");
                let mut source = std::fs::read_to_string(&planner).unwrap();
                source.push_str("\n# offline changed-pin diagnostic guard\n");
                std::fs::write(planner, source).unwrap();
            }
            worker.authenticate().await.unwrap();
            worker.probe().await.unwrap();
            let error = worker
                .pim_plan(&review.configuration)
                .await
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "{case}: {error}");
            assert!(
                !error.contains(SECRET),
                "{case}: private fixture value leaked"
            );
            assert!(!error.contains("AzdPim.Graph.psm1") && !error.contains("PropertyNotFound"));
            assert!(*worker.cancel.borrow());
            let calls = fixture.calls().len();
            assert!(worker.pim_plan(&review.configuration).await.is_err());
            assert_eq!(fixture.calls().len(), calls, "{case}: retry was dispatched");
            assert!(worker.transport.lock().await.is_none());
        }
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell HTTP diagnostics; substitutes MSAL and HTTP"]
    async fn http_failure_categories_are_fixed_and_revoke_without_retry() {
        for (status, expected) in [
            (400, "rejected as invalid (HTTP 400)"),
            (401, "Graph read denied"),
            (403, "Graph read denied"),
            (404, "returned not found (HTTP 404)"),
            (429, "throttled the protected read (HTTP 429)"),
            (300, "returned a redirect"),
            (302, "returned a redirect"),
            (307, "returned a redirect"),
            (399, "returned a redirect"),
            (409, "protected Graph read failed; no retry"),
            (500, "protected Graph read failed; no retry"),
            (503, "protected Graph read failed; no retry"),
        ] {
            let fixture = Fixture::new();
            let review = pim_review();
            let worker = fixture.pim_worker(&review).await;
            worker.authenticate().await.unwrap();
            worker.probe().await.unwrap();
            std::fs::write(fixture.root.path().join("control.json"), json!({
                "account":"operator@example.test", "mode":"pim", "delayMs":0, "responseStatus":status
            }).to_string()).unwrap();
            let error = worker
                .pim_plan(&review.configuration)
                .await
                .unwrap_err()
                .to_string();
            assert!(error.contains(expected), "HTTP {status}: {error}");
            assert!(
                !error.contains("offline-only-token")
                    && !error.contains("https://")
                    && !error.contains("operator@example.test")
            );
            assert!(*worker.cancel.borrow());
            let attempts = fixture
                .calls()
                .iter()
                .filter(|call| call["kind"] == "protected-read-start")
                .count();
            assert_eq!(attempts, 2, "HTTP {status}: unexpected redirect or retry");
            assert!(worker.pim_plan(&review.configuration).await.is_err());
            assert_eq!(
                fixture
                    .calls()
                    .iter()
                    .filter(|call| call["kind"] == "protected-read-start")
                    .count(),
                attempts
            );
            assert!(worker.transport.lock().await.is_none());
        }
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM evidence; substitutes MSAL and HTTP"]
    async fn pim_observed_receipt_and_polling_never_add_reads_or_authorize_after_failure() {
        let fixture = Fixture::new();
        let review = pim_review();
        let worker = fixture.pim_worker(&review).await;
        let control = fixture.root.path().join("control.json");
        std::fs::write(
            &control,
            json!({"account":"operator@example.test","mode":"pim","delayMs":0,"extraGrants":true})
                .to_string(),
        )
        .unwrap();
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let sessions = GraphSessions::default();
        sessions.replace(worker.clone()).await.unwrap();
        let calls = fixture.calls().len();
        for _ in 0..20 {
            let receipt = sessions
                .pim_evidence(&review.binding.requirements_digest)
                .unwrap()
                .unwrap();
            assert!(receipt.active);
            assert_eq!(receipt.context.verification_reads, 1);
            assert!(receipt.context.scopes.contains(&"User.Read".into()));
            assert!(!review.binding.scopes.contains(&"User.Read".into()));
            assert_eq!(
                receipt
                    .context
                    .principal_fingerprint
                    .as_ref()
                    .unwrap()
                    .len(),
                64
            );
        }
        assert_eq!(fixture.calls().len(), calls);
        std::fs::write(&control, json!({"account":"operator@example.test","mode":"pim","delayMs":0,"extraGrants":true,"responseStatus":403}).to_string()).unwrap();
        let error = sessions.pim_plan(&review).await.unwrap_err().to_string();
        assert!(error.contains("Graph read denied"), "{error}");
        let receipt = sessions
            .pim_evidence(&review.binding.requirements_digest)
            .unwrap()
            .unwrap();
        assert!(!receipt.active);
        assert_eq!(receipt.context.pim_reads_attempted, 1);
        assert_eq!(receipt.context.pim_reads_completed, 0);
        assert!(sessions.pim_plan(&review).await.is_err());
        assert_eq!(
            fixture
                .calls()
                .iter()
                .filter(|v| v["kind"] == "protected-read-start")
                .count(),
            2
        );
        sessions
            .dispose_pim_with_receipt(&review.binding.requirements_digest)
            .await
            .unwrap();
        assert!(sessions
            .pim_evidence(&review.binding.requirements_digest)
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM evidence; substitutes MSAL and HTTP"]
    async fn pim_purpose_allows_only_one_verification_and_rejects_foreign_progress() {
        let fixture = Fixture::new();
        let review = pim_review();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        assert!(worker
            .probe()
            .await
            .unwrap_err()
            .to_string()
            .contains("PIM read budget"));
        assert_eq!(
            fixture
                .calls()
                .iter()
                .filter(|v| v["kind"] == "protected-read-start")
                .count(),
            1
        );

        let fixture = Fixture::new();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        std::fs::write(fixture.root.path().join("control.json"), json!({"account":"operator@example.test","mode":"pim","delayMs":0,"spoofPimProgress":true}).to_string()).unwrap();
        assert!(worker.pim_plan(&review.configuration).await.is_err());
        assert!(!worker.process_evidence().unwrap().active);
        assert!(worker.pim_plan(&review.configuration).await.is_err());
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM diagnostics; substitutes MSAL and HTTP"]
    async fn silent_pim_refresh_failure_is_distinguished_without_interactive_fallback_or_dispatch()
    {
        let fixture = Fixture::new();
        let review = pim_review();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let sessions = GraphSessions::default();
        sessions.replace(worker).await.unwrap();
        fixture.control("silentRequired", 0);
        let error = sessions.pim_plan(&review).await.unwrap_err().to_string();
        assert!(error.contains("Silent Graph refresh"), "{error}");
        let receipt = sessions
            .pim_evidence(&review.binding.requirements_digest)
            .unwrap()
            .unwrap();
        assert!(!receipt.active);
        assert_eq!(receipt.context.pim_reads_attempted, 0);
        assert_eq!(
            fixture
                .calls()
                .iter()
                .filter(|v| v["kind"] == "connect")
                .count(),
            1
        );
        assert_eq!(
            fixture
                .calls()
                .iter()
                .filter(|v| v["kind"] == "protected-read-start")
                .count(),
            1
        );
        sessions.dispose().await;
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM evidence; substitutes MSAL and HTTP"]
    async fn aborted_pim_read_revokes_cached_availability_and_global_disposal_clears_failure_receipt(
    ) {
        let fixture = Fixture::new();
        let review = pim_review();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let sessions = GraphSessions::default();
        sessions.replace(worker.clone()).await.unwrap();
        fixture.control("pim", 10000);
        let task_worker = worker.clone();
        let configuration = review.configuration.clone();
        let task = tokio::spawn(async move { task_worker.pim_plan(&configuration).await });
        tokio::time::timeout(Duration::from_secs(8), async {
            while worker
                .process_evidence()
                .unwrap()
                .context
                .pim_reads_attempted
                < 1
            {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        task.abort();
        assert!(task.await.is_err());
        assert_eq!(
            worker.request_state.load(Ordering::Acquire),
            REQUESTS_REVOKED
        );
        assert!(PimRequestGuard::begin(&worker.request_state).is_err());
        assert!(
            !sessions
                .pim_evidence(&review.binding.requirements_digest)
                .unwrap()
                .unwrap()
                .active
        );
        assert!(worker.pim_plan(&review.configuration).await.is_err());
        sessions.retain_pim_failure(&worker);
        sessions.invalidate_worker(&worker);
        assert!(sessions
            .pim_evidence(&review.binding.requirements_digest)
            .unwrap()
            .is_some());
        sessions.dispose().await;
        assert!(sessions
            .pim_evidence(&review.binding.requirements_digest)
            .unwrap()
            .is_none());
        sessions.retain_pim_failure(&worker);
        assert!(sessions
            .pim_evidence(&review.binding.requirements_digest)
            .unwrap()
            .is_none());
    }

    impl Fixture {
        async fn pim_worker(&self, review: &crate::pim_plan::Review) -> Arc<GraphWorker> {
            self.control("pim", 0);
            std::fs::write(
                self.root.path().join("responses.json"),
                include_str!("../graph-adapter-tests/pim-responses.json"),
            )
            .unwrap();
            GraphWorker::spawn_with_module(
                review.binding.clone(),
                Some(&self.root.path().join("Fake.Graph.psm1")),
            )
            .await
            .unwrap()
        }
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell cancellation snapshots; substitutes MSAL and HTTP"]
    async fn cancellation_receipt_snapshots_native_pim_request_state_and_digest() {
        // Delayed planner: record the native request state, revoke, and discard
        // every late result. No UI timing or transport-lock heuristic is used.
        let fixture = Fixture::new();
        let review = pim_review();
        let digest = review.binding.requirements_digest.clone();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let sessions = Arc::new(GraphSessions::default());
        sessions.replace(worker.clone()).await.unwrap();
        fixture.control("pim", 10000);
        let planning = sessions.clone();
        let task = tokio::spawn(async move { planning.pim_plan(&review).await });
        tokio::time::timeout(Duration::from_secs(8), async {
            while worker
                .process_evidence()
                .unwrap()
                .context
                .pim_reads_attempted
                < 1
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        assert!(sessions
            .dispose_pim_with_receipt(&"f".repeat(64))
            .await
            .unwrap()
            .is_none());
        assert_eq!(
            worker.request_state.load(Ordering::Acquire),
            PIM_REQUEST_IN_FLIGHT
        );
        let receipt = sessions
            .dispose_pim_with_receipt(&digest)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(receipt.requirements_digest, digest);
        assert!(matches!(
            receipt.snapshot_source,
            CancellationSnapshotSource::NativeRequestRevocationV1
        ));
        assert_eq!(receipt.pim_plan_request_in_flight_at_revocation, Some(true));
        assert!(!receipt.process_evidence.active);
        assert_eq!(receipt.process_evidence.session_id, worker.session_id);
        assert!(task.await.unwrap().is_err());
        assert_eq!(
            worker.request_state.load(Ordering::Acquire),
            REQUESTS_REVOKED
        );
        assert!(sessions.pim_evidence(&digest).unwrap().is_none());
        assert!(worker.pim_plan(&pim_review().configuration).await.is_err());

        // Completed planner plus artificial mutex contention is NOT in flight.
        let fixture = Fixture::new();
        let review = pim_review();
        let digest = review.binding.requirements_digest.clone();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let sessions = Arc::new(GraphSessions::default());
        sessions.replace(worker.clone()).await.unwrap();
        sessions.pim_plan(&review).await.unwrap();
        assert_eq!(worker.request_state.load(Ordering::Acquire), 0);
        let held_transport = worker.transport.lock().await;
        let queued = worker.pim_plan(&review.configuration);
        tokio::pin!(queued);
        tokio::select! {
            _ = &mut queued => panic!("queued request unexpectedly acquired held transport"),
            _ = tokio::time::sleep(Duration::from_millis(25)) => {}
        }
        assert_eq!(worker.request_state.load(Ordering::Acquire), 0);
        let calls_before = fixture.calls().len();
        let cancelling = sessions.clone();
        let expected_digest = digest.clone();
        let cancel =
            tokio::spawn(
                async move { cancelling.dispose_pim_with_receipt(&expected_digest).await },
            );
        tokio::time::timeout(Duration::from_secs(8), async {
            while worker.request_state.load(Ordering::Acquire) & REQUESTS_REVOKED == 0 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        drop(held_transport);
        assert!(queued.await.is_err());
        let receipt = cancel.await.unwrap().unwrap().unwrap();
        assert_eq!(receipt.requirements_digest, digest);
        assert_eq!(
            receipt.pim_plan_request_in_flight_at_revocation,
            Some(false)
        );
        assert_eq!(receipt.process_evidence.context.pim_reads_completed, 7);
        assert!(matches!(
            receipt.snapshot_source,
            CancellationSnapshotSource::NativeRequestRevocationV1
        ));
        assert_eq!(fixture.calls().len(), calls_before);

        // A live probe is a different action and must not count as a PIM RPC.
        let fixture = Fixture::new();
        let review = pim_review();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        let sessions = GraphSessions::default();
        sessions.replace(worker.clone()).await.unwrap();
        fixture.control("pim", 10000);
        let probing = worker.clone();
        let probe = tokio::spawn(async move { probing.probe().await });
        fixture.wait_for_read().await;
        let receipt = sessions
            .dispose_pim_with_receipt(&review.binding.requirements_digest)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            receipt.pim_plan_request_in_flight_at_revocation,
            Some(false)
        );
        assert!(probe.await.unwrap().is_err());
        assert_eq!(
            worker.request_state.load(Ordering::Acquire),
            REQUESTS_REVOKED
        );

        // An earlier failed/revoked request supplies historical metadata only.
        let fixture = Fixture::new();
        let review = pim_review();
        let digest = review.binding.requirements_digest.clone();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let sessions = GraphSessions::default();
        sessions.replace(worker.clone()).await.unwrap();
        std::fs::write(fixture.root.path().join("control.json"), json!({"account":"operator@example.test","mode":"pim","delayMs":0,"responseStatus":403}).to_string()).unwrap();
        assert!(sessions.pim_plan(&review).await.is_err());
        assert_eq!(
            worker.request_state.load(Ordering::Acquire),
            REQUESTS_REVOKED
        );
        let receipt = sessions
            .dispose_pim_with_receipt(&digest)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(receipt.requirements_digest, digest);
        assert_eq!(receipt.pim_plan_request_in_flight_at_revocation, None);
        assert!(matches!(
            receipt.snapshot_source,
            CancellationSnapshotSource::HistoricalProcessEvidenceV1
        ));
        assert!(!receipt.process_evidence.active);
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM cancellation; substitutes MSAL and HTTP"]
    async fn scoped_pim_cancellation_without_evidence_revokes_pending_and_inflight_authentication()
    {
        let fixture = Fixture::new();
        let review = pim_review();
        let sessions = GraphSessions::default();
        let ticket = sessions.begin(&review.binding).unwrap();
        assert!(sessions
            .dispose_pim_with_receipt(&review.binding.requirements_digest)
            .await
            .unwrap()
            .is_none());
        let worker = fixture.pim_worker(&review).await;
        assert!(sessions.install(ticket, worker.clone()).await.is_err());
        assert!(worker.authenticate().await.is_err());
        assert!(fixture.calls().is_empty());
        worker.close().await;

        let fixture = Fixture::new();
        let worker = fixture.pim_worker(&review).await;
        std::fs::write(
            fixture.root.path().join("control.json"),
            json!({
                "account":"operator@example.test", "mode":"pim", "delayMs":0, "authDelayMs":10000
            })
            .to_string(),
        )
        .unwrap();
        let sessions = GraphSessions::default();
        sessions.replace(worker.clone()).await.unwrap();
        let authenticating = worker.clone();
        let task = tokio::spawn(async move { authenticating.authenticate().await });
        tokio::time::timeout(Duration::from_secs(8), async {
            while !fixture
                .calls()
                .iter()
                .any(|v| v["kind"] == "authenticate-start")
            {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        assert!(sessions
            .dispose_pim_with_receipt(&review.binding.requirements_digest)
            .await
            .unwrap()
            .is_none());
        assert!(task.await.unwrap().is_err());
        assert!(!fixture
            .calls()
            .iter()
            .any(|v| v["kind"] == "connect" || v["kind"] == "protected-read-start"));
        assert!(sessions
            .pim_evidence(&review.binding.requirements_digest)
            .unwrap()
            .is_none());
        assert!(worker.probe().await.is_err());
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM planner; substitutes MSAL and HTTP"]
    async fn pinned_pim_planner_returns_real_artifact_from_owned_reads() {
        let fixture = Fixture::new();
        let review = pim_review();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let sessions = GraphSessions::default();
        sessions.replace(worker.clone()).await.unwrap();
        let artifact = sessions.pim_plan(&review).await.unwrap();
        assert_eq!(
            artifact["requirementsDigest"],
            review.binding.requirements_digest
        );
        assert_eq!(artifact["sourceCommit"], crate::pim_plan::SOURCE);
        assert_eq!(artifact["executionEvidence"]["processId"], worker.pid);
        assert_eq!(
            artifact["executionEvidence"]["context"]["verificationReads"],
            1
        );
        assert_eq!(
            artifact["executionEvidence"]["context"]["pimReadsAttempted"],
            7
        );
        assert_eq!(
            artifact["executionEvidence"]["context"]["pimReadsCompleted"],
            7
        );
        assert_eq!(
            artifact["plan"]["tiers"]["privileged"]["context"]["action"],
            "create"
        );
        assert_eq!(
            artifact["plan"]["tiers"]["privileged"]["roles"][0]["displayName"],
            "Offline privileged role"
        );
        assert!(!artifact.to_string().contains("offline-only-token"));
        let calls = fixture.calls();
        assert_eq!(
            calls
                .iter()
                .filter(|v| v["kind"] == "protected-read-start")
                .count(),
            8
        );
        assert!(calls.iter().all(|v| v["pid"] == worker.pid));
        assert_eq!(calls[0]["scopes"], json!(crate::pim_plan::SCOPES));
        sessions.dispose().await;
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM planner; substitutes MSAL and HTTP"]
    async fn phishing_resistant_plan_reuses_strength_reader_without_extra_permissions() {
        let fixture = Fixture::new();
        let mut review = pim_review();
        review.configuration.privileged_authentication_profile =
            crate::pim_plan::AuthenticationProfile::PhishingResistant;
        review.configuration.privileged_device_requirement =
            crate::pim_plan::DeviceRequirement::CompliantOrHybrid;
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let plan = worker.pim_plan(&review.configuration).await.unwrap();
        assert_eq!(
            plan["tiers"]["privileged"]["authenticationStrength"]["policyType"],
            "builtIn"
        );
        assert_eq!(
            plan["tiers"]["privileged"]["conditionalAccessPolicies"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(fixture.calls().iter().any(|v| v["uri"]
            == "https://graph.microsoft.com/v1.0/policies/authenticationStrengthPolicies"));
        assert_eq!(fixture.calls()[0]["scopes"], json!(crate::pim_plan::SCOPES));
        worker.close().await;
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM preview; substitutes MSAL and HTTP"]
    async fn existing_object_preview_is_explicit_bound_and_cannot_apply_or_write_state() {
        const CONTEXTS: &str = "https://graph.microsoft.com/v1.0/identity/conditionalAccess/authenticationContextClassReferences";
        const POLICIES: &str =
            "https://graph.microsoft.com/beta/identity/conditionalAccess/policies?$top=999";
        const ROLE_POLICIES: &str = "https://graph.microsoft.com/v1.0/policies/roleManagementPolicies?$filter=scopeId%20eq%20%27%2F%27%20and%20scopeType%20eq%20%27DirectoryRole%27&$expand=rules&$top=999";
        for preview in [false, true] {
            let fixture = Fixture::new();
            let review = pim_review_with_preview(preview);
            let worker = fixture.pim_worker(&review).await;
            let mut responses: Value =
                serde_json::from_str(include_str!("../graph-adapter-tests/pim-responses.json"))
                    .unwrap();
            responses[CONTEXTS]["value"] = json!([{"id":"c1","displayName":"PIM Privileged Roles","description":"Existing unmanaged description","isAvailable":false}]);
            responses[POLICIES]["value"] = json!([{"id":"existing-ca-policy","displayName":"PIM - Privileged Roles - Require reauthentication","state":"disabled","conditions":{"applications":{"includeAuthenticationContextClassReferences":["c1"]}},"grantControls":{"builtInControls":["mfa"]}}]);
            responses[ROLE_POLICIES]["value"][0]["rules"][0]["isEnabled"] = json!(true);
            responses[ROLE_POLICIES]["value"][0]["rules"][0]["claimValue"] = json!("c2");
            std::fs::write(
                fixture.root.path().join("responses.json"),
                responses.to_string(),
            )
            .unwrap();
            worker.authenticate().await.unwrap();
            worker.probe().await.unwrap();
            let worker_directory = worker
                .transport
                .lock()
                .await
                .as_ref()
                .unwrap()
                ._files
                .path()
                .to_path_buf();
            let files_before: std::collections::BTreeSet<_> = std::fs::read_dir(&worker_directory)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            let sessions = GraphSessions::default();
            sessions.replace(worker.clone()).await.unwrap();
            if !preview {
                let error = sessions.pim_plan(&review).await.unwrap_err().to_string();
                assert!(error
                    .contains("An authentication context with the planned name already exists"));
                assert!(*worker.cancel.borrow());
                continue;
            }
            let artifact = sessions.pim_plan(&review).await.unwrap();
            assert_eq!(artifact["configuration"]["previewExistingObjects"], true);
            assert_eq!(artifact["previewExistingObjects"], true);
            assert_eq!(artifact["ownershipReviewRequired"], true);
            assert_eq!(artifact["ownershipEstablished"], false);
            assert_eq!(artifact["executionAuthorized"], false);
            assert_eq!(artifact["plan"]["mode"], "plan");
            assert_eq!(artifact["plan"]["configuration"]["Mode"], "plan");
            assert_eq!(artifact["plan"]["configuration"]["AdoptExisting"], true);
            assert_eq!(artifact["plan"]["configuration"]["AdoptRoleContexts"], true);
            let tier = &artifact["plan"]["tiers"]["privileged"];
            assert_eq!(tier["context"]["action"], "adoptAndUpdate");
            assert_eq!(
                tier["context"]["existing"]["description"],
                "Existing unmanaged description"
            );
            assert_eq!(
                tier["conditionalAccessPolicies"][0]["action"],
                "adoptAndUpdate"
            );
            assert_eq!(
                tier["conditionalAccessPolicies"][0]["existing"]["state"],
                "disabled"
            );
            assert!(tier["conditionalAccessPolicies"][0]["body"].is_object());
            assert_eq!(tier["roleRules"][0]["existing"]["claimValue"], "c2");
            assert_eq!(tier["roleRules"][0]["desiredContextId"], "c1");
            assert_eq!(
                fixture
                    .calls()
                    .iter()
                    .filter(|call| call["kind"] == "protected-read-start")
                    .count(),
                8
            );
            assert_eq!(fixture.calls()[0]["scopes"], json!(crate::pim_plan::SCOPES));
            let files_after: std::collections::BTreeSet<_> = std::fs::read_dir(&worker_directory)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert_eq!(
                files_before, files_after,
                "read-only preview wrote worker state"
            );

            // Invoke the actual pinned apply entry with this real preview plan.
            // Both Graph and persistence tripwires prevent any fallback/network
            // or durable write even if its enforced-mode guard regresses.
            let apply_check = fixture.root.path().join("reject-preview-apply.ps1");
            let plan_path = fixture.root.path().join("preview-plan.json");
            std::fs::write(&plan_path, artifact["plan"].to_string()).unwrap();
            std::fs::write(&apply_check, r#"param([string]$ModulePath,[string]$PlanPath)
$ErrorActionPreference='Stop'
Import-Module $ModulePath -Force
$plan=Get-Content -LiteralPath $PlanPath -Raw | ConvertFrom-Json -Depth 100
& (Get-Module AzdPim.Graph) {
    param($Plan)
    $script:tripwire=$false
    function script:Invoke-AzdPimGraphRequest { $script:tripwire=$true; throw 'OFFLINE_GRAPH_WRITE_TRIPWIRE' }
    try { Invoke-AzdPimApply -Plan $Plan -StateChanged { $script:tripwire=$true; throw 'OFFLINE_STATE_WRITE_TRIPWIRE' }; throw 'Preview was accepted for enforcement.' }
    catch { if ($_.Exception.Message -cne 'Invoke-AzdPimApply requires an enforced plan.') { throw } }
    if ($script:tripwire) { throw 'Preview attempted a protected action.' }
} $plan
[Console]::Out.WriteLine('PREVIEW_APPLY_REJECTED_BEFORE_GRAPH_OR_STATE')
"#).unwrap();
            let mut command = Command::new(resolve_system_executable("pwsh").unwrap());
            command
                .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
                .arg(&apply_check)
                .arg(worker_directory.join("AzdPim.Graph.psm1"))
                .arg(&plan_path);
            #[cfg(windows)]
            command.creation_flags(0x0800_0000);
            let output = command.output().await.unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout)
                .contains("PREVIEW_APPLY_REJECTED_BEFORE_GRAPH_OR_STATE"));
            sessions.dispose().await;
        }
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM planner; substitutes MSAL and HTTP"]
    async fn late_pim_disposal_cannot_revoke_a_new_review_session() {
        let fixture = Fixture::new();
        let old = pim_review();
        let mut new = pim_review();
        new.binding.requirements_digest = "a".repeat(64);
        let worker = fixture.pim_worker(&new).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let sessions = GraphSessions::default();
        sessions.replace(worker).await.unwrap();
        sessions
            .dispose_pim_with_receipt(&old.binding.requirements_digest)
            .await
            .unwrap();
        assert!(sessions.pim_plan(&new).await.is_ok());
        sessions
            .dispose_pim_with_receipt(&new.binding.requirements_digest)
            .await
            .unwrap();
        assert!(sessions.pim_plan(&new).await.is_err());
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM planner; substitutes MSAL and HTTP"]
    async fn cancelling_pim_plan_discards_late_artifact_and_revokes_worker() {
        let fixture = Fixture::new();
        let review = pim_review();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        fixture.control("pim", 10000);
        let task_worker = worker.clone();
        let configuration = review.configuration.clone();
        let task = tokio::spawn(async move { task_worker.pim_plan(&configuration).await });
        tokio::time::timeout(Duration::from_secs(8), async {
            while fixture
                .calls()
                .iter()
                .filter(|v| v["kind"] == "protected-read-start")
                .count()
                < 2
                || worker
                    .process_evidence()
                    .unwrap()
                    .context
                    .pim_reads_attempted
                    < 1
            {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            worker
                .process_evidence()
                .unwrap()
                .context
                .pim_reads_attempted,
            1
        );
        worker.cancel();
        assert!(task.await.unwrap().is_err());
        assert!(worker.pim_plan(&review.configuration).await.is_err());
        assert_eq!(
            fixture
                .calls()
                .iter()
                .filter(|v| v["kind"] == "protected-read-end")
                .count(),
            1
        );
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM planner; substitutes MSAL and HTTP"]
    async fn changed_pim_configuration_revokes_existing_session_before_dispatch() {
        let fixture = Fixture::new();
        let review = pim_review();
        let worker = fixture.pim_worker(&review).await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let sessions = GraphSessions::default();
        sessions.replace(worker.clone()).await.unwrap();
        let changed = pim_review_with_preview(true);
        assert!(sessions.pim_plan(&changed).await.is_err());
        assert!(sessions.pim_plan(&review).await.is_err());
        assert_eq!(fixture.calls().len(), 3);
        worker.close().await;
    }

    #[tokio::test]
    #[ignore = "offline real PowerShell PIM planner; substitutes MSAL and HTTP"]
    async fn pim_pagination_cannot_change_host_collection_or_query_contract() {
        const INITIAL: &str = "https://graph.microsoft.com/beta/roleManagement/directory/roleDefinitions?$filter=isPrivileged%20eq%20true";
        for next in [
            "https://example.invalid/beta/roleManagement/directory/roleDefinitions?$skiptoken=x",
            "https://graph.microsoft.com/v1.0/users?$skiptoken=x",
            "https://graph.microsoft.com/beta/roleManagement/directory/roleDefinitions?$filter=isPrivileged%20eq%20false&$skiptoken=x",
            "https://graph.microsoft.com/beta/roleManagement/directory/roleDefinitions?$filter=isPrivileged%20eq%20true&$expand=roleAssignments&$skiptoken=x",
        ] {
            let fixture = Fixture::new();
            let review = pim_review();
            let worker = fixture.pim_worker(&review).await;
            let mut responses: Value = serde_json::from_str(include_str!("../graph-adapter-tests/pim-responses.json")).unwrap();
            responses[INITIAL]["@odata.nextLink"] = json!(next);
            std::fs::write(fixture.root.path().join("responses.json"), responses.to_string()).unwrap();
            worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
            assert!(worker.pim_plan(&review.configuration).await.is_err(), "{next}");
            assert_eq!(fixture.calls().iter().filter(|v| v["kind"] == "protected-read-start").count(), 2);
            assert!(worker.probe().await.is_err());
        }
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn actual_adapter_keeps_authentication_and_protected_read_in_same_process() {
        let fixture = Fixture::new();
        let worker = fixture.worker().await;
        worker.authenticate().await.unwrap();
        worker.probe().await.unwrap();
        let calls = fixture.calls();
        assert_eq!(calls.len(), 3);
        assert!(calls.iter().all(|call| call["pid"] == worker.pid));
        assert!(calls.iter().all(|call| call["owner"] == calls[0]["owner"]));
        assert_eq!(calls[0]["scopes"], json!(["Directory.Read.All"]));
        assert_eq!(
            calls[0]["requestedScopes"],
            json!(["https://graph.microsoft.com/Directory.Read.All"])
        );
        assert_eq!(calls[1]["uri"], binding().probe_uri);
        let separate = Fixture::new();
        let other = separate.worker().await;
        assert_ne!(worker.pid, other.pid);
        assert!(other.probe().await.is_err());
        assert!(separate.calls().is_empty());
        worker.close().await;
        assert!(worker.probe().await.is_err());
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn actual_grants_are_reported_and_any_later_addition_or_reduction_revokes() {
        let fixture = Fixture::new();
        fixture.control("initialExtra", 0);
        let worker = fixture.worker().await;
        worker.authenticate().await.unwrap();
        let evidence = worker.probe().await.unwrap();
        assert_eq!(evidence.scopes, ["Directory.Read.All", "Policy.Read.All"]);
        // Reduction still covers the required permission, but changes approved identity evidence.
        fixture.control("good", 0);
        assert!(worker.probe().await.is_err());
        assert_eq!(fixture.calls().len(), 3);
        fixture.control("initialExtra", 0);
        assert!(worker.probe().await.is_err());
        // Addition is covered independently by the mismatch table's extraScopes case.
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn independent_session_and_foreign_record_cannot_replace_retained_credential() {
        let fixture = Fixture::new();
        let worker = fixture.worker().await;
        worker.authenticate().await.unwrap();
        // A foreign record is deliberately confined to the fixture. The adapter has no
        // shared-record reader or cache registration; a second owned process is separate.
        let foreign = fixture.root.path().join("mg.authrecord.json");
        std::fs::write(
            &foreign,
            r#"{"username":"other@example.test","tenantId":"foreign"}"#,
        )
        .unwrap();
        let separate = Fixture::new();
        let other = separate.worker().await;
        other.authenticate().await.unwrap();
        std::fs::write(
            &foreign,
            "replaced between authentication and first request",
        )
        .unwrap();
        let reply = worker.request("probe", false).await.unwrap();
        assert!(reply.application_read.is_none() && reply.pim_plan.is_none());
        let frame = serde_json::to_string(&reply.evidence.unwrap()).unwrap();
        assert!(!frame.contains("offline-only-token"));
        assert!(!frame.contains("accessToken"));
        worker.probe().await.unwrap(); // Fake rotates its token; HTTP must use each latest result.
        let calls = fixture.calls();
        let owner = &calls[0]["owner"];
        assert!(calls.iter().all(|call| &call["owner"] == owner));
        assert_ne!(owner, &separate.calls()[0]["owner"]);
        assert_eq!(
            std::fs::read_to_string(foreign).unwrap(),
            "replaced between authentication and first request"
        );
        worker.close().await;
        other.close().await;
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn cancellation_during_authentication_never_installs_evidence_or_replays() {
        let fixture = Fixture::new();
        let worker = fixture.worker().await;
        std::fs::write(
            fixture.root.path().join("control.json"),
            json!({
                "account":"operator@example.test", "mode":"good", "delayMs":0, "authDelayMs":10000
            })
            .to_string(),
        )
        .unwrap();
        let owned = worker.clone();
        let task = tokio::spawn(async move { owned.authenticate().await });
        tokio::time::timeout(Duration::from_secs(8), async {
            while !fixture
                .calls()
                .iter()
                .any(|call| call["kind"] == "authenticate-start")
            {
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        })
        .await
        .unwrap();
        worker.cancel();
        assert!(task.await.unwrap().is_err());
        worker.close().await;
        assert!(worker.authenticate().await.is_err());
        assert!(worker.probe().await.is_err());
        assert_eq!(fixture.calls().len(), 1);
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn foreign_protocol_requests_are_rejected_before_authentication() {
        for field in [
            "sequence",
            "sessionId",
            "requirementsDigest",
            "allowInteractive",
            "action",
        ] {
            let fixture = Fixture::new();
            let worker = fixture.worker().await;
            let mut request = json!({"sequence":2,"sessionId":worker.session_id,
                "requirementsDigest":worker.binding.requirements_digest,
                "action":"authenticate","allowInteractive":true});
            request[field] = match field {
                "sequence" => json!(1),
                "allowInteractive" => json!(false),
                _ => json!("foreign"),
            };
            let mut guard = worker.transport.lock().await;
            let transport = guard.as_mut().unwrap();
            let mut bytes = serde_json::to_vec(&request).unwrap();
            bytes.push(b'\n');
            transport.input.write_all(&bytes).await.unwrap();
            transport.input.flush().await.unwrap();
            let mut line = String::new();
            tokio::time::timeout(
                Duration::from_secs(8),
                transport.output.read_line(&mut line),
            )
            .await
            .unwrap()
            .unwrap();
            let reply: Value =
                serde_json::from_str(line.strip_prefix("AZD_GRAPH_RPC:").unwrap()).unwrap();
            assert_eq!(reply["ok"], false, "{field}");
            assert!(fixture.calls().is_empty(), "{field}");
            drop(guard);
            worker.close().await;
        }
    }

    #[tokio::test]
    #[ignore = "offline production dependency initialization only; no authentication or network request"]
    async fn embedded_production_dependencies_initialize_without_authentication() {
        let worker = GraphWorker::spawn(binding()).await.unwrap();
        // Probe refuses before calling MSAL refresh or HTTP without an explicitly authenticated account.
        assert!(worker.probe().await.is_err());
        assert!(worker.authenticate().await.is_err()); // Failure closed the process; cannot trigger sign-in.
        worker.close().await;
        for (uri, scopes) in [
            (
                "https://other.example.test/",
                vec!["Directory.Read.All".into()],
            ),
            (
                "https://graph.microsoft.com/v1.0/organization?$select=id",
                vec!["User.Read".into()],
            ),
        ] {
            let mut invalid = binding();
            invalid.probe_uri = uri.into();
            invalid.scopes = scopes;
            assert!(GraphWorker::spawn(invalid).await.is_err());
        }
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn actual_adapter_blocks_missing_stale_wrong_identity_resource_and_scopes_before_operation(
    ) {
        for mode in [
            "missing",
            "account",
            "principal",
            "object",
            "authority",
            "silentRequired",
            "tenant",
            "client",
            "resource",
            "scopes",
            "extraScopes",
            "appOnly",
            "cached",
        ] {
            let fixture = Fixture::new();
            let worker = fixture.worker().await;
            worker.authenticate().await.unwrap();
            fixture.control(mode, 0);
            assert!(worker.probe().await.is_err(), "{mode}");
            assert_eq!(
                fixture.calls().len(),
                1,
                "{mode} must not execute protected read"
            );
            fixture.control("good", 0);
            assert!(
                worker.probe().await.is_err(),
                "failed session must stay revoked"
            );
        }
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn actual_adapter_rejects_mid_operation_identity_change_and_foreign_protocol_reply() {
        for mode in [
            "changeDuringRead",
            "spoof",
            "oversized",
            "malformed",
            "denied",
            "redirect",
        ] {
            let fixture = Fixture::new();
            let worker = fixture.worker().await;
            worker.authenticate().await.unwrap();
            fixture.control(mode, 0);
            assert!(worker.probe().await.is_err(), "{mode}");
            assert!(worker.probe().await.is_err());
        }
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn actual_adapter_cancel_and_dropped_caller_dispose_worker_without_replay() {
        for abort in [false, true] {
            let fixture = Fixture::new();
            let worker = fixture.worker().await;
            worker.authenticate().await.unwrap();
            fixture.control("good", 10_000);
            let owned = worker.clone();
            let task = tokio::spawn(async move { owned.probe().await });
            fixture.wait_for_read().await;
            if abort {
                task.abort();
                assert!(task.await.unwrap_err().is_cancelled());
            } else {
                worker.cancel();
                assert!(task.await.unwrap().is_err());
            }
            worker.close().await;
            assert!(worker.probe().await.is_err());
            assert_eq!(
                fixture
                    .calls()
                    .iter()
                    .filter(|v| v["kind"] == "protected-read-start")
                    .count(),
                1
            );
            assert!(!fixture
                .calls()
                .iter()
                .any(|v| v["kind"] == "protected-read-end"));
        }
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn actual_adapter_invalidates_expansion_reduction_and_late_session_responses() {
        let manager = Arc::new(GraphSessions::default());
        let fixture = Fixture::new();
        let worker = fixture.worker().await;
        worker.authenticate().await.unwrap();
        manager.replace(worker).await.unwrap();
        let mut changed = binding();
        changed.requirements_digest = "b".repeat(64);
        assert!(manager.probe(&changed).await.is_err());
        assert!(manager.probe(&binding()).await.is_err()); // A -> B -> A never revives session.
        let worker = fixture.worker().await;
        worker.authenticate().await.unwrap();
        manager.replace(worker).await.unwrap();
        fixture.control("good", 10_000);
        let sessions = manager.clone();
        let task = tokio::spawn(async move { sessions.probe(&binding()).await });
        fixture.wait_for_read().await;
        let replacement = Fixture::new();
        manager.replace(replacement.worker().await).await.unwrap();
        assert!(task.await.unwrap().is_err());
        assert!(manager.probe(&binding()).await.is_err()); // replacement has never signed in.
        manager.invalidate();
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn actual_adapter_cancellation_before_install_and_concurrent_opens_cannot_start_sign_in()
    {
        let manager = GraphSessions::default();
        let first = manager.begin(&binding()).unwrap();
        manager.dispose().await; // Cancel while native approval/startup is pending.
        let fixture = Fixture::new();
        let worker = fixture.worker().await;
        assert!(manager.install(first, worker.clone()).await.is_err());
        assert!(worker.authenticate().await.is_err());
        assert!(fixture.calls().is_empty());
        let old = manager.begin(&binding()).unwrap();
        let newest = manager.begin(&binding()).unwrap();
        let fixture = Fixture::new();
        let worker = fixture.worker().await;
        assert!(manager.install(old, worker.clone()).await.is_err());
        assert!(worker.authenticate().await.is_err());
        assert!(fixture.calls().is_empty());
        let current = Fixture::new();
        let worker = current.worker().await;
        manager.install(newest, worker.clone()).await.unwrap();
        manager.ensure_current(newest, &worker).unwrap();
        worker.authenticate().await.unwrap();
        manager.probe(&binding()).await.unwrap();
        manager.dispose().await;
        let pending = manager.begin(&binding()).unwrap();
        manager.requirements_changed(&"b".repeat(64));
        let cancelled = Fixture::new();
        let worker = cancelled.worker().await;
        assert!(manager.install(pending, worker.clone()).await.is_err());
        assert!(worker.authenticate().await.is_err());
        assert!(cancelled.calls().is_empty());
    }

    #[tokio::test]
    #[ignore = "offline integration requires installed pwsh; substitutes MSAL/network and never authenticates"]
    async fn actual_adapter_timeout_expiry_and_eof_revoke_without_replay() {
        let fixture = Fixture::new();
        let worker = fixture.worker().await;
        worker.authenticate().await.unwrap();
        fixture.control("good", 10_000);
        assert!(worker
            .request_with_timeout("probe", false, Duration::from_millis(250))
            .await
            .is_err());
        assert!(worker.probe().await.is_err());
        assert!(!fixture
            .calls()
            .iter()
            .any(|call| call["kind"] == "protected-read-end"));
        let fixture = Fixture::new();
        let mut worker = fixture.worker().await;
        worker.authenticate().await.unwrap();
        Arc::get_mut(&mut worker).unwrap().created = Instant::now() - SESSION_LIFETIME;
        assert!(!worker.process_evidence().unwrap().active);
        assert!(worker.probe().await.is_err());
        assert_eq!(fixture.calls().len(), 1);
        let fixture = Fixture::new();
        let worker = fixture.worker().await;
        worker.authenticate().await.unwrap();
        {
            let mut guard = worker.transport.lock().await;
            let transport = guard.as_mut().unwrap();
            transport.child.kill().await.unwrap();
            transport.child.wait().await.unwrap();
        }
        assert!(!worker.process_evidence().unwrap().active);
        assert!(worker.probe().await.is_err());
        assert_eq!(fixture.calls().len(), 1);
    }

    // Selected-role pilot acceptance uses the real native RPC transport,
    // embedded PowerShell worker, managed credential checks and pinned engine.
    // Only MSAL and HTTP are synthetic. The mutable HTTP tenant outlives each
    // worker, so restart/reconciliation cannot pass by replaying a static plan.
    const PILOT_CONTEXTS: &str = "https://graph.microsoft.com/v1.0/identity/conditionalAccess/authenticationContextClassReferences";
    const PILOT_CA: &str =
        "https://graph.microsoft.com/beta/identity/conditionalAccess/policies?$top=999";
    const PILOT_RULES: &str = "https://graph.microsoft.com/v1.0/policies/roleManagementPolicies?$filter=scopeId%20eq%20%27%2F%27%20and%20scopeType%20eq%20%27DirectoryRole%27&$expand=rules&$top=999";

    fn pilot_fixture() -> Fixture {
        let fixture = Fixture::new();
        let mut responses: Value =
            serde_json::from_str(include_str!("../graph-adapter-tests/pim-responses.json"))
                .unwrap();
        responses["https://graph.microsoft.com/v1.0/roleManagement/directory/roleDefinitions"] = json!({"value":[{
            "id":"33333333-3333-4333-8333-333333333333", "displayName":"Offline privileged role",
            "isEnabled":true, "isBuiltIn":true
        }]});
        for rule in responses[PILOT_RULES]["value"][0]["rules"]
            .as_array_mut()
            .unwrap()
        {
            rule["target"] = json!({"caller":"EndUser","operations":["All"],"level":"Assignment","inheritableSettings":[],"enforcedSettings":[]});
        }
        pilot_write_responses(&fixture, &responses);
        fixture
    }

    fn pilot_read_responses(fixture: &Fixture) -> Value {
        serde_json::from_slice(&std::fs::read(fixture.root.path().join("responses.json")).unwrap())
            .unwrap()
    }

    fn pilot_write_responses(fixture: &Fixture, responses: &Value) {
        std::fs::write(
            fixture.root.path().join("responses.json"),
            serde_json::to_vec(responses).unwrap(),
        )
        .unwrap();
    }

    fn pilot_parameters(fixture: &Fixture, preview: bool) -> Value {
        json!({"directory":fixture.root.path().join("project").join(".azure").join("pilot"),
            "configuration":pim_review_with_preview(preview).configuration})
    }

    fn pilot_saved(fixture: &Fixture, file: &str) -> Value {
        serde_json::from_slice(
            &std::fs::read(
                fixture
                    .root
                    .path()
                    .join("project")
                    .join(".azure")
                    .join("pilot")
                    .join(file),
            )
            .unwrap(),
        )
        .unwrap()
    }

    fn pilot_writes(fixture: &Fixture) -> Vec<Value> {
        fixture
            .calls()
            .into_iter()
            .filter(|call| call["kind"] == "protected-write-start")
            .collect()
    }

    impl Fixture {
        async fn pilot_worker(&self) -> Arc<GraphWorker> {
            self.control("pilot", 0);
            let mut binding = pim_review().binding;
            binding.purpose = Some("pimPilot".into());
            binding.scopes.retain(|scope| {
                !matches!(
                    scope.as_str(),
                    "AuthenticationContext.Read.All" | "RoleManagementPolicy.Read.Directory"
                )
            });
            binding
                .scopes
                .push("AuthenticationContext.ReadWrite.All".into());
            binding.scopes.extend([
                "Policy.ReadWrite.ConditionalAccess".into(),
                "RoleManagementPolicy.ReadWrite.Directory".into(),
            ]);
            binding.scopes.sort();
            let worker = GraphWorker::spawn_with_module(
                binding,
                Some(&self.root.path().join("Fake.Graph.psm1")),
            )
            .await
            .unwrap();
            worker.authenticate().await.unwrap();
            worker.probe().await.unwrap();
            worker
        }

        fn pilot_control(&self, additions: Value) {
            let mut control = json!({"account":"operator@example.test","mode":"pilot","delayMs":0});
            control
                .as_object_mut()
                .unwrap()
                .extend(additions.as_object().unwrap().clone());
            std::fs::write(self.root.path().join("control.json"), control.to_string()).unwrap();
        }

        async fn wait_for_pilot_commit(&self, method: &str) {
            tokio::time::timeout(Duration::from_secs(15), async {
                while !self.calls().iter().any(|call| {
                    call["kind"] == "protected-write-committed" && call["method"] == method
                }) {
                    tokio::time::sleep(Duration::from_millis(30)).await;
                }
            })
            .await
            .expect("synthetic pilot write did not commit");
        }
    }

    #[tokio::test]
    #[ignore = "offline selected-role pilot through real worker; requires managed test adapter and pwsh"]
    async fn pilot_worker_applies_core_controls_and_rechecks_without_writes() {
        let fixture = pilot_fixture();
        let worker = fixture.pilot_worker().await;
        let parameters = pilot_parameters(&fixture, false);
        let reviewed = worker.pilot(false, parameters.clone()).await.unwrap();
        assert!(pilot_writes(&fixture).is_empty());
        assert!(reviewed["state"].is_null());
        assert_eq!(
            reviewed["plan"]["tiers"]["privileged"]["roleRules"][0]["activationMfa"]
                ["desiredEnabledRules"],
            json!(["Justification"])
        );
        let mut approved = parameters.clone();
        approved["approvedDigest"] = reviewed["digest"].clone();
        let applied = worker.pilot(true, approved.clone()).await.unwrap();
        assert_eq!(applied["status"], "appliedNeedsVerification", "{applied}");
        assert_eq!(applied["receipt"]["completed"], true);
        let write_results = applied["receipt"]["writeResults"].as_array().unwrap();
        assert_eq!(
            write_results
                .iter()
                .map(|write| write["outcome"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["confirmed", "confirmed", "confirmed", "confirmed"]
        );
        assert!(
            write_results
                .iter()
                .all(|write| write.as_object().unwrap().len() == 3),
            "write evidence is restricted to method, URI and outcome"
        );
        let attempt_review = pilot_saved(
            &fixture,
            &format!(
                "azd-pim-gui-{}-review.json",
                applied["receipt"]["attemptId"].as_str().unwrap()
            ),
        );
        assert_eq!(attempt_review["digest"], reviewed["digest"]);
        assert_eq!(
            attempt_review["plan"]["mode"], "plan",
            "the retained snapshot must be the exact pre-apply review"
        );
        let writes = pilot_writes(&fixture);
        assert_eq!(
            writes.len(),
            4,
            "context, CA, legacy MFA, role-context writes: {writes:?}"
        );
        assert_eq!(
            writes
                .iter()
                .filter(|call| call["method"] == "POST")
                .count(),
            1
        );
        let state = pilot_saved(&fixture, "azd-pim-state.json");
        assert_eq!(state["pendingRoleRules"], json!({}));
        assert_eq!(
            state["appliedRoleRules"]["33333333-3333-4333-8333-333333333333"]
                ["removedLegacyActivationMfa"],
            true
        );
        let responses = pilot_read_responses(&fixture);
        assert_eq!(
            responses[PILOT_RULES]["value"][0]["rules"][1]["enabledRules"],
            json!(["Justification"])
        );
        assert_eq!(
            responses[PILOT_RULES]["value"][0]["rules"][0]["claimValue"],
            "c1"
        );
        let fresh = worker.pilot(false, parameters).await.unwrap();
        assert_eq!(
            fresh["plan"]["tiers"]["privileged"]["context"]["action"],
            "none"
        );
        assert_eq!(
            fresh["plan"]["tiers"]["privileged"]["conditionalAccessPolicies"][0]["action"],
            "none"
        );
        assert_eq!(
            fresh["plan"]["tiers"]["privileged"]["roleRules"][0]["action"],
            "none"
        );
        assert_eq!(pilot_writes(&fixture).len(), 4);
        worker.close().await;
        let restarted = fixture.pilot_worker().await;
        assert!(
            restarted.pilot(true, approved).await.is_err(),
            "saved report must not restore approval"
        );
        assert_eq!(pilot_writes(&fixture).len(), 4);
        restarted.close().await;
    }

    #[tokio::test]
    #[ignore = "offline selected-role pilot through real worker; requires managed test adapter and pwsh"]
    async fn pilot_worker_conflicts_require_exact_existing_object_review_and_stale_ids_reject() {
        let fixture = pilot_fixture();
        let worker = fixture.pilot_worker().await;
        let initial = worker
            .pilot(false, pilot_parameters(&fixture, false))
            .await
            .unwrap();
        worker.close().await;
        let mut responses = pilot_read_responses(&fixture);
        responses[PILOT_CONTEXTS] = json!({"value":[{"id":"c7","displayName":"PIM Privileged Roles","description":"Pre-existing operator description","isAvailable":false}]});
        let mut policy =
            initial["plan"]["tiers"]["privileged"]["conditionalAccessPolicies"][0]["body"].clone();
        policy["id"] = json!("77777777-7777-4777-8777-777777777777");
        policy["state"] = json!("disabled");
        responses[PILOT_CA] = json!({"value":[policy]});
        responses[PILOT_RULES]["value"][0]["rules"][0]["isEnabled"] = json!(true);
        responses[PILOT_RULES]["value"][0]["rules"][0]["claimValue"] = json!("c9");
        pilot_write_responses(&fixture, &responses);
        let blocked = fixture.pilot_worker().await;
        assert!(blocked
            .pilot(false, pilot_parameters(&fixture, false))
            .await
            .is_err());
        assert!(pilot_writes(&fixture).is_empty());
        blocked.close().await;
        let preview = fixture.pilot_worker().await;
        let parameters = pilot_parameters(&fixture, true);
        let reviewed = preview.pilot(false, parameters.clone()).await.unwrap();
        assert_eq!(
            reviewed["plan"]["tiers"]["privileged"]["context"]["id"],
            "c7"
        );
        assert_eq!(
            reviewed["plan"]["tiers"]["privileged"]["context"]["action"],
            "adoptAndUpdate"
        );
        assert_eq!(
            reviewed["plan"]["tiers"]["privileged"]["conditionalAccessPolicies"][0]["id"],
            "77777777-7777-4777-8777-777777777777"
        );
        assert_eq!(
            reviewed["plan"]["tiers"]["privileged"]["roleRules"][0]["existing"]["claimValue"],
            "c9"
        );
        assert!(pilot_writes(&fixture).is_empty(), "preview cannot adopt");
        responses[PILOT_CA]["value"][0]["id"] = json!("88888888-8888-4888-8888-888888888888");
        pilot_write_responses(&fixture, &responses);
        let mut stale = parameters.clone();
        stale["approvedDigest"] = reviewed["digest"].clone();
        assert!(
            preview.pilot(true, stale).await.is_err(),
            "same display name with a different ID must invalidate approval"
        );
        assert!(pilot_writes(&fixture).is_empty());
        preview.close().await;
        let approved_worker = fixture.pilot_worker().await;
        let reviewed = approved_worker
            .pilot(false, parameters.clone())
            .await
            .unwrap();
        let mut approved = parameters;
        approved["approvedDigest"] = reviewed["digest"].clone();
        let result = approved_worker.pilot(true, approved).await.unwrap();
        assert_eq!(result["status"], "appliedNeedsVerification", "{result}");
        assert_eq!(
            result["state"]["conditionalAccessPolicies"]["privileged"]["id"],
            "88888888-8888-4888-8888-888888888888"
        );
        assert_eq!(
            result["state"]["conditionalAccessPolicies"]["privileged"]["adopted"],
            true
        );
        approved_worker.close().await;
    }

    #[tokio::test]
    #[ignore = "offline selected-role pilot through real worker; requires managed test adapter and pwsh"]
    async fn pilot_worker_stale_configuration_live_rules_and_principal_never_write() {
        for change in ["configuration", "live", "identity"] {
            let fixture = pilot_fixture();
            let worker = fixture.pilot_worker().await;
            let mut parameters = pilot_parameters(&fixture, false);
            let reviewed = worker.pilot(false, parameters.clone()).await.unwrap();
            parameters["approvedDigest"] = reviewed["digest"].clone();
            match change {
                "configuration" => {
                    parameters["configuration"]["privilegedDeviceRequirement"] = json!("compliant")
                }
                "live" => {
                    let mut responses = pilot_read_responses(&fixture);
                    responses[PILOT_RULES]["value"][0]["rules"][1]["enabledRules"] =
                        json!(["MultiFactorAuthentication", "Justification", "Ticketing"]);
                    pilot_write_responses(&fixture, &responses);
                }
                _ => fixture.pilot_control(json!({"mode":"principal"})),
            }
            assert!(worker.pilot(true, parameters).await.is_err(), "{change}");
            assert!(pilot_writes(&fixture).is_empty(), "{change}");
            worker.close().await;
        }
    }

    #[tokio::test]
    #[ignore = "offline selected-role pilot through real worker; requires managed test adapter and pwsh"]
    async fn pilot_worker_uncertain_committed_post_reconciles_after_restart_without_duplicate() {
        let fixture = pilot_fixture();
        let worker = fixture.pilot_worker().await;
        let parameters = pilot_parameters(&fixture, false);
        let reviewed = worker.pilot(false, parameters.clone()).await.unwrap();
        let mut approved = parameters.clone();
        approved["approvedDigest"] = reviewed["digest"].clone();
        fixture.pilot_control(json!({"losePostResponse":true}));
        let _ = worker.pilot(true, approved).await;
        worker.close().await;
        let receipt = pilot_saved(&fixture, "azd-pim-gui-receipt.json");
        assert_eq!(receipt["status"], "partialOrUncertain");
        assert_eq!(
            receipt["writeResults"]
                .as_array()
                .unwrap()
                .iter()
                .map(|write| write["outcome"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["confirmed", "uncertain"]
        );
        assert_eq!(receipt["writeResults"][1]["method"], "POST");
        assert!(!receipt.to_string().contains("offline-only-token"));
        assert!(
            !receipt.to_string().contains("Synthetic response lost"),
            "raw provider exceptions must not enter receipts"
        );
        let before = pilot_saved(&fixture, "azd-pim-state.json");
        assert!(before["conditionalAccessPolicies"]["privileged"]["pendingCreate"].is_object());
        assert_eq!(
            pilot_read_responses(&fixture)[PILOT_CA]["value"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        // A committed POST can be temporarily absent from Graph's list result.
        // Neither a read-only review nor stale approval may authorize a replay.
        let visible = pilot_read_responses(&fixture);
        let mut hidden = visible.clone();
        hidden[PILOT_CA] = json!({"value":[]});
        pilot_write_responses(&fixture, &hidden);
        let delayed = fixture.pilot_worker().await;
        let missing = delayed.pilot(false, parameters.clone()).await.unwrap_err();
        assert!(missing.to_string().contains("Do not retry the create"));
        let mut stale = parameters.clone();
        stale["approvedDigest"] = reviewed["digest"].clone();
        assert!(delayed.pilot(true, stale).await.is_err());
        assert_eq!(pilot_saved(&fixture, "azd-pim-state.json"), before);
        assert_eq!(pilot_writes(&fixture).len(), 2);
        delayed.close().await;
        pilot_write_responses(&fixture, &visible);
        let restarted = fixture.pilot_worker().await;
        let recovered = restarted.pilot(false, parameters.clone()).await.unwrap();
        assert_eq!(
            recovered["plan"]["tiers"]["privileged"]["conditionalAccessPolicies"][0]["action"],
            "none"
        );
        assert_eq!(
            pilot_saved(&fixture, "azd-pim-state.json"),
            before,
            "read-only reconciliation must not claim ownership"
        );
        let mut resumed = parameters;
        resumed["approvedDigest"] = recovered["digest"].clone();
        let applied = restarted.pilot(true, resumed).await.unwrap();
        assert_eq!(applied["status"], "appliedNeedsVerification", "{applied}");
        assert!(
            applied["state"]["conditionalAccessPolicies"]["privileged"]["pendingCreate"].is_null()
        );
        assert_eq!(
            pilot_writes(&fixture)
                .iter()
                .filter(|call| call["method"] == "POST")
                .count(),
            1,
            "uncertain POST cannot be replayed"
        );
        assert_eq!(
            pilot_saved(
                &fixture,
                &format!(
                    "azd-pim-gui-{}.json",
                    receipt["attemptId"].as_str().unwrap()
                )
            )["status"],
            "partialOrUncertain",
            "old receipt must survive new attempt"
        );
        restarted.close().await;
    }

    #[tokio::test]
    #[ignore = "offline selected-role pilot through real worker; requires managed test adapter and pwsh"]
    async fn pilot_worker_rejected_post_preserves_intent_until_manual_resolution() {
        let fixture = pilot_fixture();
        let worker = fixture.pilot_worker().await;
        let parameters = pilot_parameters(&fixture, false);
        let reviewed = worker.pilot(false, parameters.clone()).await.unwrap();
        let mut approved = parameters.clone();
        approved["approvedDigest"] = reviewed["digest"].clone();
        fixture.pilot_control(
            json!({"failWriteSuffix":"/conditionalAccess/policies","failWriteStatus":400}),
        );
        let partial = worker.pilot(true, approved).await.unwrap();
        assert_eq!(partial["status"], "partialOrUncertain");
        assert_eq!(partial["receipt"]["writeResults"][1]["outcome"], "rejected");
        worker.close().await;
        let before = pilot_saved(&fixture, "azd-pim-state.json");
        assert!(before["conditionalAccessPolicies"]["privileged"]["pendingCreate"].is_object());
        let writes = pilot_writes(&fixture).len();
        fixture.pilot_control(json!({}));
        let restarted = fixture.pilot_worker().await;
        assert!(restarted.pilot(false, parameters).await.is_err());
        assert_eq!(pilot_saved(&fixture, "azd-pim-state.json"), before);
        assert_eq!(pilot_writes(&fixture).len(), writes);
        restarted.close().await;

        // Model an operator reconciling only the rejected intent after checking
        // the receipt/audit evidence. This is deliberately not a GUI retry path.
        let mut reconciled = before;
        reconciled["conditionalAccessPolicies"]
            .as_object_mut()
            .unwrap()
            .remove("privileged");
        std::fs::write(
            fixture
                .root
                .path()
                .join("project/.azure/pilot/azd-pim-state.json"),
            serde_json::to_vec(&reconciled).unwrap(),
        )
        .unwrap();
        let resolved = fixture.pilot_worker().await;
        let parameters = pilot_parameters(&fixture, false);
        let reviewed = resolved.pilot(false, parameters.clone()).await.unwrap();
        let mut approved = parameters;
        approved["approvedDigest"] = reviewed["digest"].clone();
        let applied = resolved.pilot(true, approved).await.unwrap();
        assert_eq!(applied["status"], "appliedNeedsVerification");
        assert_eq!(
            pilot_writes(&fixture)
                .iter()
                .filter(|call| call["method"] == "POST")
                .count(),
            2
        );
        resolved.close().await;
    }

    #[tokio::test]
    #[ignore = "offline selected-role pilot through real worker; requires managed test adapter and pwsh"]
    async fn pilot_worker_cancellation_after_context_commit_restarts_with_exact_reconciliation() {
        let fixture = pilot_fixture();
        let worker = fixture.pilot_worker().await;
        let parameters = pilot_parameters(&fixture, false);
        let reviewed = worker.pilot(false, parameters.clone()).await.unwrap();
        let mut approved = parameters.clone();
        approved["approvedDigest"] = reviewed["digest"].clone();
        fixture.pilot_control(json!({"writeDelayMs":30000}));
        let applying = worker.clone();
        let task = tokio::spawn(async move { applying.pilot(true, approved).await });
        fixture.wait_for_pilot_commit("PATCH").await;
        worker.cancel();
        assert!(task.await.unwrap().is_err());
        worker.close().await;
        let state = pilot_saved(&fixture, "azd-pim-state.json");
        assert_eq!(
            state["contexts"]["privileged"]["pendingIntent"]["action"],
            "create"
        );
        let receipt = pilot_saved(&fixture, "azd-pim-gui-receipt.json");
        assert_eq!(receipt["completed"], false);
        let restarted = fixture.pilot_worker().await;
        let reviewed = restarted.pilot(false, parameters.clone()).await.unwrap();
        assert_eq!(
            reviewed["plan"]["tiers"]["privileged"]["context"]["action"],
            "none"
        );
        let mut resumed = parameters;
        resumed["approvedDigest"] = reviewed["digest"].clone();
        let applied = restarted.pilot(true, resumed).await.unwrap();
        assert_eq!(applied["status"], "appliedNeedsVerification", "{applied}");
        assert_eq!(
            pilot_writes(&fixture)
                .iter()
                .filter(|call| call["uri"]
                    .as_str()
                    .unwrap()
                    .contains("authenticationContextClassReferences/"))
                .count(),
            1,
            "committed context PATCH cannot be replayed"
        );
        restarted.close().await;
    }

    #[tokio::test]
    #[ignore = "offline selected-role pilot through real worker; requires managed test adapter and pwsh"]
    async fn pilot_worker_partial_rejection_restores_legacy_mfa_and_fresh_resume_completes() {
        let fixture = pilot_fixture();
        let worker = fixture.pilot_worker().await;
        let parameters = pilot_parameters(&fixture, false);
        let reviewed = worker.pilot(false, parameters.clone()).await.unwrap();
        let mut approved = parameters.clone();
        approved["approvedDigest"] = reviewed["digest"].clone();
        fixture
            .pilot_control(json!({"failWriteSuffix":"/AuthenticationContext_EndUser_Assignment"}));
        let partial = worker.pilot(true, approved.clone()).await.unwrap();
        assert_eq!(partial["status"], "partialOrUncertain");
        let write_results = partial["receipt"]["writeResults"].as_array().unwrap();
        assert_eq!(
            write_results
                .iter()
                .map(|write| write["outcome"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "confirmed",
                "confirmed",
                "confirmed",
                "rejected",
                "confirmed"
            ]
        );
        assert!(write_results[3]["uri"]
            .as_str()
            .unwrap()
            .ends_with("/AuthenticationContext_EndUser_Assignment"));
        assert!(
            write_results[4]["uri"]
                .as_str()
                .unwrap()
                .ends_with("/Enablement_EndUser_Assignment"),
            "the confirmed write after rejection is the engine's MFA restoration"
        );
        let calls = fixture.calls();
        let recovery_reads = calls
            .iter()
            .filter(|call| call["kind"] == "protected-read-start")
            .filter_map(|call| call["uri"].as_str())
            .filter(|uri| uri.contains("/rules/"))
            .collect::<Vec<_>>();
        assert_eq!(
            recovery_reads,
            [
                "https://graph.microsoft.com/v1.0/policies/roleManagementPolicies/fixture-policy/rules/AuthenticationContext_EndUser_Assignment",
                "https://graph.microsoft.com/v1.0/policies/roleManagementPolicies/fixture-policy/rules/Enablement_EndUser_Assignment"
            ],
            "compensation must reread both current rules on the same policy"
        );
        let restored_rules = json!(["Justification", "MultiFactorAuthentication"]);
        let restore_write = pilot_writes(&fixture).pop().unwrap();
        assert_eq!(restore_write["body"]["enabledRules"], restored_rules);
        let responses = pilot_read_responses(&fixture);
        assert_eq!(
            responses[PILOT_RULES]["value"][0]["rules"][1]["enabledRules"], restored_rules,
            "restoration must preserve the existing Justification rule and restore MFA"
        );
        assert_eq!(
            partial["state"]["pendingRoleRules"]["33333333-3333-4333-8333-333333333333"]
                ["legacyActivationMfaRemoved"],
            false
        );
        let count = pilot_writes(&fixture).len();
        assert!(
            worker.pilot(true, approved).await.is_err(),
            "consumed approval cannot retry a partial apply"
        );
        assert_eq!(pilot_writes(&fixture).len(), count);
        worker.close().await;
        let restarted = fixture.pilot_worker().await;
        let fresh = restarted.pilot(false, parameters.clone()).await.unwrap();
        let mut resumed = parameters;
        resumed["approvedDigest"] = fresh["digest"].clone();
        let applied = restarted.pilot(true, resumed).await.unwrap();
        assert_eq!(applied["status"], "appliedNeedsVerification", "{applied}");
        assert_eq!(applied["state"]["pendingRoleRules"], json!({}));
        assert_eq!(
            pilot_writes(&fixture)
                .iter()
                .filter(|call| call["method"] == "POST")
                .count(),
            1
        );
        restarted.close().await;
    }

    #[tokio::test]
    #[ignore = "offline selected-role pilot through real worker; requires managed test adapter and pwsh"]
    async fn pilot_worker_omitted_pending_role_blocks_new_scope_without_writes_or_checkpoint_changes(
    ) {
        let fixture = pilot_fixture();
        let mut responses = pilot_read_responses(&fixture);
        let additional_id = "44444444-4444-4444-8444-444444444444";
        responses["https://graph.microsoft.com/v1.0/roleManagement/directory/roleDefinitions"]["value"].as_array_mut().unwrap().push(json!({
            "id":additional_id,"displayName":"Second privileged role","isEnabled":true,"isBuiltIn":false
        }));
        responses["https://graph.microsoft.com/beta/roleManagement/directory/roleDefinitions?$filter=isPrivileged%20eq%20true&$skiptoken=offline-fixture"]["value"].as_array_mut().unwrap().push(json!({
            "id":additional_id,"displayName":"Second privileged role","description":"","isEnabled":true,"isBuiltIn":false,"isPrivileged":true
        }));
        responses["https://graph.microsoft.com/v1.0/policies/roleManagementPolicyAssignments?$filter=scopeId%20eq%20%27%2F%27%20and%20scopeType%20eq%20%27DirectoryRole%27&$top=999"]["value"].as_array_mut().unwrap().push(json!({
            "roleDefinitionId":additional_id,"policyId":"second-fixture-policy"
        }));
        let mut second_policy = responses[PILOT_RULES]["value"][0].clone();
        second_policy["id"] = json!("second-fixture-policy");
        responses[PILOT_RULES]["value"]
            .as_array_mut()
            .unwrap()
            .push(second_policy);
        pilot_write_responses(&fixture, &responses);

        // Produce the pending intent through a real, partially applied attempt.
        let worker = fixture.pilot_worker().await;
        let mut original = pilot_parameters(&fixture, false);
        let reviewed = worker.pilot(false, original.clone()).await.unwrap();
        original["approvedDigest"] = reviewed["digest"].clone();
        fixture
            .pilot_control(json!({"failWriteSuffix":"/AuthenticationContext_EndUser_Assignment"}));
        let partial = worker.pilot(true, original).await.unwrap();
        assert_eq!(partial["status"], "partialOrUncertain");
        worker.close().await;
        let before = pilot_saved(&fixture, "azd-pim-state.json");
        let writes = pilot_writes(&fixture).len();
        assert!(before["pendingRoleRules"]["33333333-3333-4333-8333-333333333333"].is_object());

        let restarted = fixture.pilot_worker().await;
        let mut narrowed = pilot_parameters(&fixture, false);
        narrowed["configuration"]["privilegedRoleIds"] = json!([additional_id]);
        let reviewed = restarted.pilot(false, narrowed.clone()).await.unwrap();
        assert!(
            reviewed["recoveryBlockers"]
                .as_array()
                .unwrap()
                .iter()
                .any(|message| message
                    .as_str()
                    .unwrap()
                    .contains("33333333-3333-4333-8333-333333333333")),
            "{reviewed}"
        );
        assert_eq!(
            pilot_saved(&fixture, "azd-pim-state.json"),
            before,
            "read-only recheck must preserve omitted pending intent"
        );
        narrowed["approvedDigest"] = reviewed["digest"].clone();
        assert!(
            restarted.pilot(true, narrowed).await.is_err(),
            "approval cannot bypass recovery blockers"
        );
        assert_eq!(pilot_writes(&fixture).len(), writes);
        assert_eq!(pilot_saved(&fixture, "azd-pim-state.json"), before);
        restarted.close().await;
    }

    #[tokio::test]
    #[ignore = "offline selected-role pilot through real worker; requires managed test adapter and pwsh"]
    async fn pilot_worker_environment_lock_excludes_second_process_until_owner_closes() {
        let fixture = pilot_fixture();
        let parameters = pilot_parameters(&fixture, false);
        let owner = fixture.pilot_worker().await;
        owner.pilot(false, parameters.clone()).await.unwrap();
        let competing = fixture.pilot_worker().await;
        assert_ne!(owner.pid, competing.pid);
        assert!(
            competing.pilot(false, parameters.clone()).await.is_err(),
            "same environment must have one owner across actual worker processes"
        );
        assert!(pilot_writes(&fixture).is_empty());
        competing.close().await;
        assert!(
            owner.pilot(false, parameters.clone()).await.is_ok(),
            "failed competing worker must not revoke lock owner"
        );
        owner.close().await;
        let replacement = fixture.pilot_worker().await;
        let recovered = replacement.pilot(false, parameters).await.unwrap();
        assert_eq!(recovered["status"], "reviewRequired");
        assert!(pilot_writes(&fixture).is_empty());
        replacement.close().await;
    }
}
