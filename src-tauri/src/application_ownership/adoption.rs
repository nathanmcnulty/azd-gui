//! Private pre-lifecycle transaction. No command, shell, environment import or
//! lifecycle launch. Only an in-process trusted host may implement Checkpoint.
use super::*;
use crate::{
    component_provenance::{ReadError, Root},
    graph_session::GraphSessions,
};
use std::{io::Read, os::unix::fs::MetadataExt, time::SystemTime};

mod checkpoint;

const STATE: &str = "azd-pim-state.json";
const MAX_STATE: u64 = 1024 * 1024;

// azd-pim f34ce3ea0c10b6c4efa3bdd007243088810f6eb4. Script, both imported
// modules and compiled helper, in that order.
// Pin raw bytes, never a path supplied by the project or the renderer.
const ASSETS: [(&str, usize, &str); 4] = [
    (
        "Adopt-Application.Native.ps1",
        7916,
        "ec92ad871582051509090fb7dad6e74c64c61769d10293f31ac01d4c8b156359",
    ),
    (
        "AzdPim.Common.psm1",
        22893,
        "23048c3fc1ec8329663d7db56640ee19ec5c68946ea3438459233bda619f6cb2",
    ),
    (
        "AzdPim.Optional.psm1",
        46790,
        "68224ff07cd322b0d8eb5fd7eefeebc03d3feaf1bbcadcb22530ca25fb2cdd21",
    ),
    (
        "AzdPim.Checkpoint.cs",
        7981,
        "b5e97f4407d68e30a5630d15dc46b7fd474b16201a17027cc16f6a32f6def622",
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
            || !(1..=MAX_STATE).contains(&m.len())
        {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(MAX_STATE + 1).read_to_end(&mut bytes).ok()?;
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
    OwnershipRecorded { receipt: OwnershipReceipt },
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

// The only implementation today is the offline fixture. Neither callback
// may escape the synchronous call. No process or IPC fallback.
pub(crate) trait Checkpoint {
    fn apply(
        &self,
        producer: &Producer,
        decision: &Decision,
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
            || self.prior.read().await.ok()? != self.review.endpoint_host
            || !self.current()
        {
            return None;
        }
        let target = &self.review.binding.target;
        let response = self
            .sessions
            .read_existing_application(&self.prior.binding, &self.prior.operator, target.object_id)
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
        self.review.while_current(spend).is_some()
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
            self.database.begin_adoption(
                &binding,
                previous,
                &operation,
                &decision.expected_state_sha256,
                &self.projected,
            ),
            Ok(true)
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
                Outcome::OwnershipRecorded {
                    receipt: OwnershipReceipt {
                        operation_id: nonce,
                        scope_digest,
                        application_object_id: decision.object_id,
                        application_client_id: decision.client_id,
                        ownership_source: "explicitAdoption",
                        state_sha256: receipt.state_sha256,
                    },
                }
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

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reconciliation {
    Unchanged,
    MatchesProjection,
}

// Native recovery after restart obtains the pending nonce from the database,
// never from a renderer, project file, or producer response.
pub(crate) fn pending_operation(database: &Database, prior: &PriorDeployment) -> Option<Uuid> {
    let root = prior.project();
    let env = &prior.scope().0.environment;
    let target = registered_target(database, root, env).ok()?;
    if !prior.current(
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

// Explicit native recovery only. Never invoke the producer, mint a receipt,
// or retry a decision. The GUI journal is the only writable resource here.
pub(crate) fn reconcile(
    state: &crate::AppState,
    prior: &PriorDeployment,
    operation: Uuid,
) -> Option<Reconciliation> {
    let _writes = state.environment_writes.try_lock().ok()?;
    let _exclusive = state.operations.begin_preparation().ok()?;
    reconcile_checkpoint(&state.database, prior, operation)
}

fn reconcile_checkpoint(
    database: &Database,
    prior: &PriorDeployment,
    operation: Uuid,
) -> Option<Reconciliation> {
    let root = prior.project();
    let env = &prior.scope().0.environment;
    let project = Project::acquire(root, env)?;
    project.directories[0].directory().try_lock().ok()?;
    let target = registered_target(database, root, env).ok()?;
    let pending = target.adoption.as_ref()?;
    if pending.operation != operation.to_string()
        || !prior.current(
            database,
            root,
            env,
            target.object_id,
            target.expected_application_id,
        )
    {
        return None;
    }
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
    if registered_target(database, root, env).ok()? != target
        || project.snapshot(root, env)? != bytes
        || !database
            .resolve_adoption(&target.adoption_binding(root), &pending.operation)
            .ok()?
    {
        return None;
    }
    Some(result)
}

async fn transact(
    state: &crate::AppState,
    sessions: &GraphSessions,
    review: &ReviewReceipt,
    producer: &Producer,
    transport: &impl Checkpoint,
    confirm: impl FnOnce(String) -> bool,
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
        "Record explicit ownership of this existing application in local PIM state?\n\nProject: {root:?} ({:?})\nEnvironment: {}\nSource: {:?} @ {:?}\nContract: {}\nSelection: {revision}\nOperator: {account}\nTenant: {}\nSubscription: {}\nResource group: {}\nDeployment: {}\nWorkflow: {workflow}\nManaged identity: {principal}\nHost: {}\nApplication object ID: {}\nClient ID: {}\nCurrent checkpoint SHA-256: {expected}\nExpires: {expires_at}\nOperation: {nonce}\n\nThis records ownership only. No deployment or permission changes.",
        context.project_id, target.environment, context.template_id, context.revision.as_deref().unwrap_or_default(),
        target.source_contract_digest, target.tenant_id, target.subscription_id, target.resource_group,
        prior.deployment(),review.endpoint_host,target.object_id,review.application_id
    );
    if !confirm(message) {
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
    };
    tx.commit(producer, transport, &decision, evidence, nonce)
}

// Deliberately unregistered. Never take a renderer decision, handle or transport.
pub(crate) async fn adopt_existing_application(
    app: &tauri::AppHandle,
    state: &crate::AppState,
    review: ReviewReceipt,
    assets: [Vec<u8>; 4],
    transport: &impl Checkpoint,
) -> Outcome {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    if !cfg!(target_arch = "x86_64") {
        return Outcome::FailedBeforeCommit;
    }
    let Some(producer) = Producer::pinned(assets) else {
        return Outcome::FailedBeforeCommit;
    };
    transact(
        state,
        &state.graph_sessions,
        &review,
        &producer,
        transport,
        |message| {
            app.dialog()
                .message(message)
                .title("Confirm local application adoption")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Record explicit ownership".into(),
                    "Cancel".into(),
                ))
                .blocking_show()
        },
    )
    .await
}

#[cfg(test)]
pub(crate) mod tests;
