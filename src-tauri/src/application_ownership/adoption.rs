//! Private pre-lifecycle transaction. No renderer command, environment import
//! or lifecycle launch. The unregistered worker is owned by this transaction.
use super::*;
use crate::{
    component_provenance::{ReadError, Root},
    graph_session::GraphSessions,
};
use std::{io::Read, os::unix::fs::MetadataExt, time::SystemTime};

mod checkpoint;
pub(crate) mod legacy;
mod process;
mod protocol;
pub(crate) use process::Provision;

const STATE: &str = "azd-pim-state.json";
// Inclusive serialized UTF-8 limit shared with the pinned native PIM entrypoint.
const MAX_STATE: u64 = 1024 * 1024;
// Recovery only. The previous producer could escape one ASCII byte (e.g. <)
// as six bytes. Unicode scalars need at most two six-byte UTF-16 escapes.
// Allow another 4 KiB for the fixed application fields, IDs, DNS host (<=253
// ASCII bytes), timestamps and containers. Never use this for normal adoption.
const MAX_RECOVERY_STATE: u64 = 6 * MAX_STATE + 4096;

// azd-pim 681073e4ac4204c43bd6de2ef662fd2c6328ce9d. Script, both imported
// modules and compiled helper, in that order.
// Pin raw bytes, never a path supplied by the project or the renderer.
const ASSETS: [(&str, usize, &str); 4] = [
    (
        "Adopt-Application.Native.ps1",
        8600,
        "ce9b7f75f00f5875d856f3913215f800bab72b196ad9228956f3a93ad46ee03f",
    ),
    (
        "AzdPim.Common.psm1",
        27441,
        "797f24b1f9a621bd135bb318af7373d9e1ea06b8771165896510f51ad9edddd6",
    ),
    (
        "AzdPim.Optional.psm1",
        39529,
        "6ddc0c9bcdce61ab912e0055aab3ba53f6a5a75d33ecc98ec561d3d6052b034a",
    ),
    (
        "AzdPim.Checkpoint.cs",
        9842,
        "1ca6aefe10dc8dffdf976bb65bfa8474249aa323a4a7f71653b0e5ce9278fae9",
    ),
];

fn hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub(crate) struct Producer([Vec<u8>; 4]);

impl Producer {
    pub(crate) fn files(&self) -> impl Iterator<Item = (&'static str, &[u8])> {
        ASSETS
            .iter()
            .zip(&self.0)
            .map(|((name, _, _), bytes)| (*name, bytes.as_slice()))
    }

    fn pinned(bytes: [Vec<u8>; 4]) -> Option<Self> {
        bytes
            .iter()
            .zip(ASSETS)
            .all(|(raw, (_, length, expected))| raw.len() == length && hash(raw) == expected)
            .then_some(Self(bytes))
    }
}

// Cross-process GUI exclusion uses the existing .azure directory. The
// producer takes its own root flock. Neither requires a lock file.
struct Project {
    directories: [Root; 3],
}

impl Project {
    fn open(root: &str, environment: &str) -> Option<[Root; 3]> {
        let path = Path::new(root);
        if path.canonicalize().ok()?.as_os_str() != path.as_os_str()
            || root.chars().any(char::is_control)
            || environment.len() > 64
            || !environment.as_bytes().first()?.is_ascii_alphanumeric()
            || !environment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return None;
        }
        // SAFETY: geteuid takes no arguments and has no preconditions.
        let uid = unsafe { libc::geteuid() };
        for ancestor in path.ancestors().skip(1) {
            let m = ancestor.symlink_metadata().ok()?;
            if !m.is_dir() || (m.uid() != 0 && m.uid() != uid) || m.mode() & 0o022 != 0 {
                return None;
            }
        }
        let azure = path.join(".azure");
        let dirs = [
            Root::open(path).ok()?,
            Root::open(&azure).ok()?,
            Root::open(&azure.join(environment)).ok()?,
        ];
        for (i, dir) in dirs.iter().enumerate() {
            let m = dir.directory().metadata().ok()?;
            let safe_mode = if i == 0 {
                m.mode() & 0o022 == 0
            } else {
                m.mode() & 0o777 == 0o700
            };
            if m.uid() != uid || !safe_mode {
                return None;
            }
        }
        Some(dirs)
    }

    fn acquire(root: &str, environment: &str) -> Option<Self> {
        let directories = Self::open(root, environment)?;
        directories[1].directory().try_lock().ok()?;
        Some(Self { directories })
    }

    fn snapshot(&self, root: &str, environment: &str) -> Option<Vec<u8>> {
        self.snapshot_bounded(root, environment, MAX_STATE)
    }

    fn snapshot_bounded(&self, root: &str, environment: &str, limit: u64) -> Option<Vec<u8>> {
        let current = Self::open(root, environment)?;
        for (a, b) in self.directories.iter().zip(current) {
            let a = a.directory().metadata().ok()?;
            let b = b.directory().metadata().ok()?;
            if (a.dev(), a.ino()) != (b.dev(), b.ino()) {
                return None;
            }
        }
        let file = match self.directories[2].file(STATE) {
            Ok(file) => file,
            Err(ReadError::Missing) => return Some(Vec::new()),
            Err(_) => return None,
        };
        let m = file.metadata().ok()?;
        // SAFETY: geteuid has no preconditions.
        if m.uid() != unsafe { libc::geteuid() }
            || m.nlink() != 1
            || m.mode() & 0o7777 != 0o600
            || !(1..=limit).contains(&m.len())
        {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes).ok()?;
        (bytes.len() as u64 == m.len()).then_some(bytes)
    }
}

// Exact private dictionary. There is deliberately no Deserialize or IPC command.
#[cfg_attr(test, derive(Clone))]
#[derive(PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Decision {
    project_root: String,
    environment: String,
    tenant_id: Uuid,
    subscription_id: Uuid,
    operator_account: String,
    workflow_resource_id: String,
    workflow_principal_id: Uuid,
    hostname: String,
    object_id: Uuid,
    client_id: Uuid,
    expected_state_sha256: String,
    expires_at: String,
    approved: bool,
    #[serde(flatten)]
    migration: Option<legacy::Revisions>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Recorded {
    application_object_id: String,
    application_client_id: String,
    ownership_source: String,
    state_sha256: String,
}

#[derive(Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Response {
    Declined {},
    FailedBeforeCommit {},
    CommitUncertain {},
    OwnershipRecorded { receipt: Recorded },
}

#[derive(Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub(crate) enum Outcome {
    Declined,
    FailedBeforeCommit,
    CommitUncertain,
    OwnershipRecorded {
        receipt: OwnershipReceipt,
        #[serde(rename = "historicalReceipt")]
        historical_receipt: Box<HistoricalOwnershipReceipt>,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OwnershipReceipt {
    operation_id: Uuid,
    scope_digest: String,
    application_object_id: Uuid,
    application_client_id: Uuid,
    ownership_source: &'static str,
    state_sha256: String,
}

// Neither callback may escape this synchronous call.
pub(crate) trait Checkpoint {
    fn apply(
        &self,
        producer: &Producer,
        decision: &Decision,
        operation: Uuid,
        read_evidence: &mut dyn FnMut(&Decision) -> Option<Value>,
        recheck: &mut dyn FnMut(&Decision) -> bool,
    ) -> Option<Response>;
}

struct Transaction<'a> {
    reviews: &'a Reviews,
    database: &'a Database,
    sessions: &'a GraphSessions,
    review: &'a ReviewReceipt,
    prior: &'a Arc<PriorDeployment>,
    project: Project,
    initial: Vec<u8>,
    projected: String,
    selected_target: Target,
}

impl Transaction<'_> {
    fn selected(&self) -> bool {
        let target = &self.selected_target;
        let path = self.prior.project();
        self.prior.current(
            self.database,
            path,
            &target.environment,
            target.object_id,
            Some(self.review.application_id),
        ) && registered_target(self.database, path, &target.environment)
            .as_ref()
            .ok()
            == Some(target)
    }

    fn current(&self) -> bool {
        self.selected()
            && self
                .project
                .snapshot(
                    self.prior.project(),
                    &self.review.binding.target.environment,
                )
                .as_ref()
                == Some(&self.initial)
            && self.reviews.0.lock().is_ok_and(|state| {
                state
                    .prior
                    .as_ref()
                    .is_some_and(|prior| Arc::ptr_eq(prior, self.prior))
            })
            && self.review.is_current()
    }

    async fn evidence(&self) -> Option<Value> {
        if !self.current()
            || self
                .prior
                .read(self.database, || self.current())
                .await
                .ok()?
                != self.review.endpoint_host
            || !self.current()
        {
            return None;
        }
        let target = &self.review.binding.target;
        let response = self
            .sessions
            .read_selected_application(&self.prior.worker, target.object_id, || self.current())
            .await
            .ok()?;
        let session = match (&self.review.authority, &response.authority) {
            (AdoptionAuthority::OwnedGraph(original), AdoptionAuthority::OwnedGraph(fresh))
                if original.same_worker(fresh) =>
            {
                fresh
            }
            _ => return None,
        };
        let app = response.application().ok()?;
        if app.id != target.object_id
            || app.app_id != self.review.application_id
            || !app.matches_properties(&self.review.endpoint_host)
            || !self.current()
        {
            return None;
        }
        let (workflow, principal) = self.prior.workflow();
        Some(json!({
            "tenantId":target.tenant_id, "subscriptionId":target.subscription_id,
            "operatorAccount":session.account(), "hostname":self.review.endpoint_host,
            "workflow":{"id":workflow,"identity":{"principalId":principal}},
            "application":{"id":app.id,"appId":app.app_id,"signInAudience":app.sign_in_audience,
                "identifierUris":app.identifier_uris,"api":{"requestedAccessTokenVersion":app.api.requested_access_token_version}}
        }))
    }

    fn consume(&self, spend: impl FnOnce()) -> bool {
        if !self.current() {
            return false;
        }
        let Ok(state) = self.reviews.0.lock() else {
            return false;
        };
        if !state
            .prior
            .as_ref()
            .is_some_and(|prior| Arc::ptr_eq(prior, self.prior))
            || state.in_flight.is_some()
            || state.pending.is_some()
            || state.reviewed.is_some()
        {
            return false;
        }
        // Deadline and worker generation are checked inside the registry lock.
        self.review
            .while_current(|| self.prior.while_arm_current(spend))
            .flatten()
            .is_some()
    }

    fn commit(
        mut self,
        producer: &Producer,
        transport: &impl Checkpoint,
        decision: &Decision,
        evidence: Value,
        nonce: Uuid,
    ) -> Outcome {
        use std::cell::Cell;
        #[derive(PartialEq, Clone, Copy)]
        enum Phase {
            Ready,
            Read,
            Consumed,
            Rejected,
        }
        // The native decision and both evidence reads have completed. A
        // crash from this commit through resolution leaves a durable fence.
        let binding = self.selected_target.adoption_binding(self.prior.project());
        let previous = self
            .selected_target
            .adoption
            .as_ref()
            .map(|s| s.operation.as_str());
        let operation = nonce.to_string();
        if !matches!(
            self.prior
                .while_arm_current(|| self.database.begin_adoption(
                    &binding,
                    previous,
                    &operation,
                    &decision.expected_state_sha256,
                    &self.projected,
                )),
            Some(Ok(true))
        ) {
            return Outcome::FailedBeforeCommit;
        }
        self.selected_target.adoption = Some(crate::persistence::AdoptionStatus {
            operation: operation.clone(),
            before: Some(decision.expected_state_sha256.clone()),
            projected: Some(self.projected.clone()),
        });
        let phase = Cell::new(Phase::Ready);
        let result = transport.apply(
            producer,
            decision,
            nonce,
            &mut |provided| {
                if phase.replace(Phase::Rejected) != Phase::Ready
                    || provided != decision
                    || !self.current()
                {
                    return None;
                }
                phase.set(Phase::Read);
                Some(evidence.clone())
            },
            &mut |provided| {
                phase.replace(Phase::Rejected) == Phase::Read
                    && provided == decision
                    && self.consume(|| phase.set(Phase::Consumed))
            },
        );
        // The synchronous producer has returned and released its root lock.
        // Exclude independent PIM writers while validating and resolving.
        if self.project.directories[0].directory().try_lock().is_err() {
            return Outcome::CommitUncertain;
        }
        let Some(bytes) = self
            .project
            .snapshot(&decision.project_root, &decision.environment)
        else {
            return Outcome::CommitUncertain;
        };
        let outcome = match result {
            Some(Response::Declined {}) if bytes == self.initial => Outcome::Declined,
            Some(Response::FailedBeforeCommit {}) if bytes == self.initial => {
                Outcome::FailedBeforeCommit
            }
            Some(Response::OwnershipRecorded { receipt })
                if phase.get() == Phase::Consumed
                    && self.selected()
                    && bytes != self.initial
                    && receipt.matches(decision, &bytes, &self.projected) =>
            {
                let scope_digest = digest(json!([
                    nonce,
                    ASSETS,
                    self.review.receipt_digest,
                    self.prior.scope(),
                    self.prior.deployment(),
                    decision,
                    receipt.state_sha256
                ]));
                let Some(recorded_at) = crate::timestamp::from_system_time(SystemTime::now())
                else {
                    return Outcome::CommitUncertain;
                };
                let Ok(historical) =
                    HistoricalOwnershipReceipt::from_adoption(self.review, recorded_at)
                else {
                    return Outcome::CommitUncertain;
                };
                let Ok(document) = serde_json::to_string(&historical) else {
                    return Outcome::CommitUncertain;
                };
                if !matches!(
                    self.database
                        .complete_adoption(&binding, &operation, &document),
                    Ok(true)
                ) {
                    return Outcome::CommitUncertain;
                }
                return Outcome::OwnershipRecorded {
                    receipt: OwnershipReceipt {
                        operation_id: nonce,
                        scope_digest,
                        application_object_id: decision.object_id,
                        application_client_id: decision.client_id,
                        ownership_source: "explicitAdoption",
                        state_sha256: receipt.state_sha256,
                    },
                    historical_receipt: Box::new(historical),
                };
            }
            _ => return Outcome::CommitUncertain,
        };
        if matches!(
            self.database.resolve_adoption(&binding, &operation),
            Ok(true)
        ) {
            outcome
        } else {
            Outcome::CommitUncertain
        }
    }
}

impl Recorded {
    fn matches(&self, decision: &Decision, bytes: &[u8], projected: &str) -> bool {
        self.application_object_id == decision.object_id.to_string()
            && self.application_client_id == decision.client_id.to_string()
            && self.ownership_source == "explicitAdoption"
            && self.state_sha256 == hash(bytes)
            && checkpoint::readback(bytes).as_deref() == Some(projected)
    }
}

fn state_hash(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        "absent".into()
    } else {
        hash(bytes)
    }
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Reconciliation {
    Unchanged,
    MatchesProjection,
}

// Native recovery after restart obtains the pending nonce from the database,
// never from a renderer, project file, or producer response.
pub(crate) fn pending_operation(database: &Database, prior: &PriorDeployment) -> Option<Uuid> {
    let root = prior.project();
    let env = &prior.scope().0.environment;
    let target = read_target(database, root, env, true).ok()?;
    if !prior.recovery_current(
        database,
        root,
        env,
        target.object_id,
        target.expected_application_id,
    ) {
        return None;
    }
    let pending = target.adoption?;
    pending.before?;
    pending.projected?;
    uuid(&pending.operation)
}

// Low-level recovery probes for the pre-existing restart and migration tests.
// The host goes through inspection and a separate native decision below.
#[cfg(test)]
pub(crate) fn reconcile(
    state: &crate::AppState,
    prior: &PriorDeployment,
    operation: Uuid,
) -> Option<Reconciliation> {
    let _writes = state.environment_writes.try_lock().ok()?;
    let _exclusive = state.operations.begin_preparation().ok()?;
    reconcile_checkpoint(&state.database, prior, operation)
}

// Both paths retain the GUI directory and native producer locks while
// reading, checking the current target and (if requested) resolving intent.
fn locked_pending(
    database: &Database,
    prior: &PriorDeployment,
    operation: Uuid,
) -> Option<(Project, Target)> {
    let root = prior.project();
    let env = &prior.scope().0.environment;
    let project = Project::acquire(root, env)?;
    project.directories[0].directory().try_lock().ok()?;
    let target = read_target(database, root, env, true).ok()?;
    let pending = target.adoption.as_ref()?;
    if pending.operation != operation.to_string()
        || !prior.recovery_current(
            database,
            root,
            env,
            target.object_id,
            target.expected_application_id,
        )
    {
        return None;
    }
    Some((project, target))
}

#[cfg(test)]
fn reconcile_checkpoint(
    database: &Database,
    prior: &PriorDeployment,
    operation: Uuid,
) -> Option<Reconciliation> {
    let root = prior.project();
    let env = &prior.scope().0.environment;
    let (project, target) = locked_pending(database, prior, operation)?;
    let pending = target.adoption.as_ref()?;
    let before = pending.before.as_ref()?;
    let projected = pending.projected.as_ref()?;
    let bytes = project.snapshot(root, env)?;
    let result = if &state_hash(&bytes) == before {
        Reconciliation::Unchanged
    } else if checkpoint::readback(&bytes).as_ref() == Some(projected) {
        Reconciliation::MatchesProjection
    } else {
        return None;
    };
    if read_target(database, root, env, true).ok()? != target
        || project.snapshot(root, env)? != bytes
        || !database
            .resolve_adoption(&target.adoption_binding(root), &pending.operation)
            .ok()?
    {
        return None;
    }
    Some(result)
}

// Private evidence of a pending checkpoint, never an ownership
// receipt. A projection alone cannot bind the exact bytes seen at inspection.
#[derive(PartialEq, Eq)]
pub(crate) struct Inspection {
    context: String,
    result: Reconciliation,
    operation: Uuid,
    binding: String,
    before: String,
    projected: String,
    pub(crate) bytes: u64,
    pub(crate) sha256: String,
}

#[cfg(test)]
pub(crate) fn inspect_oversized(
    state: &crate::AppState,
    prior: &PriorDeployment,
    operation: Uuid,
) -> Option<Inspection> {
    with_inspection(state, prior, operation, Some).filter(|p| p.bytes > MAX_STATE)
}

// Explicit second action only. Reacquire exclusion and repeat the complete
// inspection. No replacement, receipt, implicit repair or producer retry.
#[cfg(test)]
pub(crate) fn resolve_oversized(
    state: &crate::AppState,
    prior: &PriorDeployment,
    inspected: &Inspection,
) -> Option<Reconciliation> {
    with_inspection(state, prior, inspected.operation, |current| {
        if current.bytes <= MAX_STATE || current != *inspected {
            return None;
        }
        current.clear(&state.database)
    })
}

fn with_inspection<T>(
    state: &crate::AppState,
    prior: &PriorDeployment,
    operation: Uuid,
    finish: impl FnOnce(Inspection) -> Option<T>,
) -> Option<T> {
    let _writes = state.environment_writes.try_lock().ok()?;
    let _exclusive = state.operations.begin_preparation().ok()?;
    let database = &state.database;
    let root = prior.project();
    let env = &prior.scope().0.environment;
    let (project, target) = locked_pending(database, prior, operation)?;
    let pending = target.adoption.as_ref()?;
    let before = pending.before.as_ref()?;
    let projected = pending.projected.as_ref()?;
    let bytes = project.snapshot_bounded(root, env, MAX_RECOVERY_STATE)?;
    let sha256 = state_hash(&bytes);
    let result = if &sha256 == before {
        if bytes.len() as u64 > MAX_STATE {
            return None;
        }
        Reconciliation::Unchanged
    } else if checkpoint::readback(&bytes).as_ref() == Some(projected) {
        Reconciliation::MatchesProjection
    } else {
        return None;
    };
    if project.snapshot_bounded(root, env, MAX_RECOVERY_STATE)? != bytes
        || read_target(database, root, env, true).ok()? != target
        || !prior.recovery_current(
            database,
            root,
            env,
            target.object_id,
            target.expected_application_id,
        )
    {
        return None;
    }
    let active = state.application_reviews.0.lock().ok()?;
    if !std::ptr::eq(active.inspection_prior()?.as_ref(), prior) {
        return None;
    }
    finish(Inspection {
        context: target.context_digest(active.revision),
        result,
        operation,
        binding: target.adoption_binding(root),
        before: before.clone(),
        projected: projected.clone(),
        bytes: bytes.len() as u64,
        sha256,
    })
}

// A native inspection is host memory only. No operation, prior, proof or
// resolution decision can be supplied in renderer JSON.
pub(crate) struct PendingInspection {
    prior: Arc<PriorDeployment>,
    proof: Inspection,
    issued: Instant,
}

pub(crate) fn inspect_pending_application(
    state: &crate::AppState,
    project_path: &str,
) -> Option<PendingInspection> {
    let prior = state
        .application_reviews
        .0
        .lock()
        .ok()?
        .inspection_prior()?
        .clone();
    if prior.project() != project_path {
        return None;
    }
    let operation = pending_operation(&state.database, &prior)?;
    let proof = with_inspection(state, &prior, operation, Some)?;
    Some(PendingInspection {
        prior,
        proof,
        issued: Instant::now(),
    })
}

impl PendingInspection {
    #[cfg(not(test))]
    pub(super) fn matches(&self, project_path: &str, environment: &str) -> bool {
        self.prior.project() == project_path && self.prior.scope().0.environment == environment
    }

    #[cfg(not(test))]
    pub(super) fn summary(&self) -> Value {
        json!({"result": self.proof.result, "bytes": self.proof.bytes, "checkpointSha256": self.proof.sha256})
    }

    async fn resolve(
        self,
        state: &crate::AppState,
        confirm: impl AsyncFnOnce(String) -> bool,
    ) -> Option<Reconciliation> {
        let prior = &self.prior;
        let proof = &self.proof;
        let (scope, _) = prior.scope();
        let target =
            read_target(&state.database, prior.project(), &scope.environment, true).ok()?;
        if self.issued.elapsed() >= REVIEW_LIFETIME
            || !state
                .application_reviews
                .0
                .lock()
                .ok()?
                .inspection_prior()
                .is_some_and(|p| Arc::ptr_eq(p, prior))
            || pending_operation(&state.database, prior)? != proof.operation
        {
            return None;
        }
        let message = format!(
                "Resolve this pending application checkpoint?\n\nProject: {:?}\nEnvironment: {}\nTenant: {}\nApplication object: {}\nClient: {}\nOperation: {}\nResult: {}\nBytes: {}\nCheckpoint: {}\n\nOnly the GUI pending marker will be cleared. No checkpoint write, receipt or retry.",
                prior.project(), scope.environment, target.tenant_id, target.object_id, target.expected_application_id?,
                proof.operation, match proof.result {
                    Reconciliation::Unchanged => "Original state unchanged",
                    Reconciliation::MatchesProjection => "Matches the expected adoption update",
                }, proof.bytes, proof.sha256,
        );
        if admission::modal::before_expiry(self.issued, confirm(message)).await != Some(true) {
            return None;
        }
        with_inspection(state, prior, proof.operation, |current| {
            if self.issued.elapsed() >= REVIEW_LIFETIME || &current != proof {
                return None;
            }
            current.clear(&state.database)
        })
    }
}

// The native action accepts only an inspection retained by the host.
#[cfg(not(test))]
pub(crate) async fn resolve_pending_application(
    app: &tauri::AppHandle,
    state: &crate::AppState,
    inspection: PendingInspection,
) -> Option<Reconciliation> {
    inspection
        .resolve(state, async |message| {
            admission::picker::confirm(
                app,
                "Resolve pending application checkpoint",
                "Clear pending marker",
                message,
            )
            .await
        })
        .await
}

impl Inspection {
    fn clear(self, database: &Database) -> Option<Reconciliation> {
        database
            .resolve_inspected_adoption(
                &self.binding,
                &self.operation.to_string(),
                &self.before,
                &self.projected,
            )
            .ok()?
            .then_some(self.result)
    }
}

async fn transact(
    state: &crate::AppState,
    sessions: &GraphSessions,
    review: &ReviewReceipt,
    producer: &Producer,
    transport: &impl Checkpoint,
    confirm: impl AsyncFnOnce(String) -> bool,
) -> Outcome {
    let reviews = &state.application_reviews;
    let database = &state.database;
    // Spend the native review handle on the first attempt, including refusal,
    // cancellation, lost response or lock contention. No serialized equivalent.
    {
        let Ok(mut state) = reviews.0.lock() else {
            return Outcome::FailedBeforeCommit;
        };
        if state.reviewed != Some(review.handle) {
            return Outcome::FailedBeforeCommit;
        }
        state.reviewed = None;
    }
    let Ok(_writes) = state.environment_writes.try_lock() else {
        return Outcome::FailedBeforeCommit;
    };
    let Ok(_exclusive) = state.operations.begin_preparation() else {
        return Outcome::FailedBeforeCommit;
    };
    let Some(prior) = review.prior.as_ref() else {
        return Outcome::FailedBeforeCommit;
    };
    let target = &review.binding.target;
    let root = prior.project();
    let Some(project) = Project::acquire(root, &target.environment) else {
        return Outcome::FailedBeforeCommit;
    };
    let Some(initial) = project.snapshot(root, &target.environment) else {
        return Outcome::FailedBeforeCommit;
    };
    let Some(projected) = checkpoint::projected(
        &initial,
        target,
        review.application_id,
        &review.endpoint_host,
    ) else {
        return Outcome::FailedBeforeCommit;
    };
    let expected = state_hash(&initial);
    let tx = Transaction {
        reviews,
        database,
        sessions,
        review,
        prior,
        project,
        initial,
        projected,
        selected_target: target.clone(),
    };
    if tx.evidence().await.is_none() {
        return Outcome::FailedBeforeCommit;
    }
    let account = match &review.authority {
        AdoptionAuthority::OwnedGraph(session) => session.account(),
        #[cfg(test)]
        AdoptionAuthority::ReviewOnly => return Outcome::FailedBeforeCommit,
    };
    let nonce = Uuid::new_v4();
    let (workflow, principal) = prior.workflow();
    let (context, revision) = prior.scope();
    let Some(remaining) = REVIEW_LIFETIME.checked_sub(review.issued.elapsed()) else {
        return Outcome::FailedBeforeCommit;
    };
    let Some(deadline) = crate::timestamp::from_system_time(SystemTime::now() + remaining) else {
        return Outcome::FailedBeforeCommit;
    };
    let expires_at = format!("{}Z", &deadline[..19]);
    let message = format!(
        "Record explicit ownership of this existing application in local PIM state?\n\nProject: {root:?} ({:?})\nEnvironment: {}\nSource: {:?} @ {:?}\nContract: {}\nSelection: {revision}\nGraph operator: {account}\nTenant: {}\nSubscription: {}\nResource group: {}\nDeployment: {}\nWorkflow: {workflow}\nManaged identity: {principal}\nHost: {}\nApplication object ID: {}\nClient ID: {}\nCurrent checkpoint SHA-256: {expected}\nExpires: {expires_at}\nOperation: {nonce}\n\nThis records ownership only. No deployment or permission changes.",
        context.project_id, target.environment, context.template_id, context.revision.as_deref().unwrap_or_default(),
        target.source_contract_digest, target.tenant_id, target.subscription_id, target.resource_group,
        prior.deployment(),review.endpoint_host,target.object_id,review.application_id
    );
    if admission::modal::before_expiry(review.issued, confirm(message)).await != Some(true) {
        return Outcome::Declined;
    }
    let Some(evidence) = tx.evidence().await else {
        return Outcome::FailedBeforeCommit;
    };
    let decision = Decision {
        project_root: root.into(),
        environment: target.environment.clone(),
        tenant_id: target.tenant_id,
        subscription_id: target.subscription_id,
        operator_account: account.into(),
        workflow_resource_id: workflow.into(),
        workflow_principal_id: principal,
        hostname: review.endpoint_host.clone(),
        object_id: target.object_id,
        client_id: review.application_id,
        expected_state_sha256: expected,
        expires_at,
        approved: true,
        migration: None,
    };
    tx.commit(producer, transport, &decision, evidence, nonce)
}

// Public digests only reject stale UI actions. A match can never create a
// receipt. Take the original once, including on denial or producer failure.
async fn adopt_held(
    state: &crate::AppState,
    request: &ReviewRequest,
    displayed_digest: &str,
    provision: Option<Provision>,
    confirm: impl AsyncFnOnce(String) -> bool,
) -> Outcome {
    let review = {
        let Ok(mut active) = state.application_reviews.0.lock() else {
            return Outcome::FailedBeforeCommit;
        };
        let Some(held) = active.held.as_ref() else {
            return Outcome::FailedBeforeCommit;
        };
        if active.reviewed != Some(held.handle)
            || held.receipt_digest != displayed_digest
            || held.binding.target.context_digest(active.revision) != request.context_digest
            || held.binding.target.environment != request.environment
            || held
                .prior
                .as_ref()
                .is_none_or(|prior| prior.project() != request.project_path)
        {
            return Outcome::FailedBeforeCommit;
        }
        let Some(review) = active.held.take() else {
            return Outcome::FailedBeforeCommit;
        };
        review
    };
    let Some((producer, transport)) = provision.and_then(Provision::issue) else {
        return Outcome::FailedBeforeCommit;
    };
    transact(
        state,
        &state.graph_sessions,
        &review,
        &producer,
        &transport,
        confirm,
    )
    .await
}

// The IPC wrapper supplies only the native installer enrollment and OS dialog.
#[cfg(any(test, all(target_os = "linux", target_arch = "x86_64")))]
pub(super) async fn adopt_existing_application(
    state: &crate::AppState,
    request: &ReviewRequest,
    displayed_digest: &str,
    enroll: impl std::future::Future<Output = Option<Provision>>,
    confirm: impl AsyncFnOnce(String) -> bool,
) -> AppResult<Outcome> {
    let provision = enroll
        .await
        .ok_or_else(|| invalid("The reviewed application adoption runtime is unavailable."))?;
    Ok(adopt_held(state, request, displayed_digest, Some(provision), confirm).await)
}

pub(super) fn compatible(root: &str, target: &Target, host: Option<&str>) -> Option<()> {
    let env = &target.environment;
    let project = Project {
        directories: Project::open(root, env)?,
    };
    let limit = if target.adoption.as_ref().is_some_and(|m| m.before.is_some()) {
        MAX_RECOVERY_STATE
    } else {
        MAX_STATE
    };
    checkpoint::compatible(&project.snapshot_bounded(root, env, limit)?, target, host)
}

#[cfg(test)]
pub(crate) mod tests;
