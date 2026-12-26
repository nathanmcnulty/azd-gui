//! Application-only migration. The GUI owns the review and recovery journal.
//! Only the isolated PIM entry point may create the checkpoint.
use super::*;
pub(crate) mod writer;
use review_profile::{LEGACY_CLIENT, LEGACY_OBJECT};

// Deliberately no production enrollment. These bytes are qualified only in
// the offline transport fixture, never by the existing adoption installer.
#[cfg(test)]
pub(crate) fn attempts(path: &str) -> usize {
    process::tests::spawn_attempts(path)
}

pub(crate) fn available() -> bool {
    false
}

#[cfg(test)]
pub(super) const FIXTURE: [(&str, usize, &str); 4] = [
    (
        "Adopt-Application.Native.ps1",
        11308,
        "d9db13e37a44f03f3a3efa6027ad1cdc56313cb3cd5650b71503f61ba6b8bd6a",
    ),
    (
        "AzdPim.Common.psm1",
        27916,
        "805af2c8d674dbc1f74184496f200655c0f85b9cefce2984a336b75271896471",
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

pub(super) fn assets() -> Option<[(&'static str, usize, &'static str); 4]> {
    #[cfg(test)]
    {
        Some(FIXTURE)
    }
    #[cfg(not(test))]
    {
        None
    }
}

pub(crate) fn unique(bytes: &[u8]) -> bool {
    checkpoint::unique(bytes)
}

// A different legacy pair must not escape uncertainty at the same file.
pub(in crate::application_ownership) fn journal(path: &str, env: &str) -> String {
    digest(json!(["legacy-application-checkpoint", path, env]))
}

pub(crate) fn pending(db: &Database, path: &str, env: &str) -> AppResult<bool> {
    Ok(db
        .adoption_status(&journal(path, env))?
        .is_some_and(|s| s.before.is_some() || s.projected.is_some()))
}

// Private wrapper stored in the existing atomic completion transaction.
// Old bare receipts lack byte-level evidence and cannot be upgraded by observation.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Completion {
    operation: Uuid,
    journal: String,
    checkpoint_sha256: String,
    projection: String,
    receipt: String,
}

fn completed(
    db: &Database,
    key: &str,
    target: &Target,
    bytes: &[u8],
) -> Option<HistoricalOwnershipReceipt> {
    let (operation, document) = db.migration_completion(key).ok()??;
    let saved: Completion = serde_json::from_str(&document).ok()?;
    if saved.operation.is_nil()
        || saved.operation.to_string() != operation
        || saved.journal != key
        || saved.checkpoint_sha256 != hash(bytes)
        || checkpoint::readback(bytes)? != saved.projection
        || !checkpoint::has_application(bytes, target, "legacyEnvironmentValidated")
    {
        return None;
    }
    let history = HistoricalOwnershipReceipt::inspect(&saved.receipt, target).ok()?;
    matches!(
        history.ownership_source,
        OwnershipSource::VerifiedLegacyMigration
    )
    .then_some(history)
}

pub(crate) fn context(state: &crate::AppState, path: &str, env: &str) -> AppResult<Value> {
    let db = &state.database;
    let source = db
        .project_template_exact(path)?
        .filter(review_profile::applies)
        .ok_or_else(|| invalid("No registered review profile."))?;
    review_profile::catalog(&source)?;
    let selected = db
        .project_by_path(path)?
        .filter(|p| p.path == path && p.environment.as_deref() == Some(env))
        .ok_or_else(|| invalid("Select a registered environment."))?;
    source.validate_binding(
        selected.template_id.as_deref(),
        selected.revision.as_deref(),
    )?;
    crate::deployment::validate_environment_name(env)?;

    if pending(db, path, env)? {
        return Ok(json!({"state":"pending"}));
    }
    // A migration fence always wins. Otherwise look up the exact ordinary
    // recovery binding before imposing *any* migration-only prerequisites.
    if read_target(db, path, env, true).is_ok() {
        return Ok(Value::Null);
    }
    let key = journal(path, env);
    let has_history = db.adoption_status(&key)?.is_some()
        || db.latest_application_ownership_receipt(&key)?.is_some();
    let ineligible = |reason: &str| {
        if !has_history
            && registered_target(db, path, env)
                .and_then(Target::reviewable)
                .is_ok()
        {
            Value::Null
        } else {
            json!({"state":reason})
        }
    };
    // An unconfigured project has nothing to migrate. Do not follow a
    // replaced registered directory to inspect an unrelated environment.
    let Ok(root) = Root::open(Path::new(path)) else {
        return Ok(ineligible("blocked"));
    };
    if matches!(
        root.file(&format!(".azure/{env}/.env")),
        Err(ReadError::Missing)
    ) {
        return Ok(Value::Null);
    }
    let Some(saved) = crate::evidence::read_complete_environment_snapshot(Path::new(path), env)
    else {
        return Ok(ineligible("blocked"));
    };
    let values = &saved.values;
    let present = |name: &str| values.keys().any(|k| k.eq_ignore_ascii_case(name));
    match (present(LEGACY_OBJECT), present(LEGACY_CLIENT)) {
        (false, false) => return Ok(Value::Null),
        (true, true) => {}
        _ => return Ok(ineligible("incomplete")),
    }
    let Ok(target) = read_bound_target(db, path, env, false, true) else {
        return Ok(ineligible("blocked"));
    };
    let Some(project) = Project::acquire(path, env) else {
        return Ok(ineligible("blocked"));
    };
    let Some(bytes) = project.snapshot(path, env) else {
        return Ok(ineligible("blocked"));
    };
    if has_history {
        // Never use an imported receipt or a file alone to establish completion.
        // Hold both exclusions and recheck the target and bytes before disclosure.
        let unproven = json!({"state":"unproven"});
        if target.adoption.is_some()
            || bytes.is_empty()
            || project.directories[0].directory().try_lock().is_err()
        {
            return Ok(unproven);
        }
        let Some(history) = completed(db, &key, &target, &bytes) else {
            return Ok(unproven);
        };
        if read_bound_target(db, path, env, false, true)? != target
            || project.snapshot(path, env).as_ref() != Some(&bytes)
        {
            return Ok(unproven);
        }
        return Ok(json!({"state":"complete","target":target,"historicalReceipt":history}));
    }
    if !bytes.is_empty() {
        return Ok(ineligible("unproven"));
    }
    if target.adoption.is_some()
        || db
            .latest_application_ownership_receipt(&target.adoption_binding(path))?
            .is_some()
    {
        return Ok(ineligible("blocked"));
    }
    if writer::verified(path).is_none() {
        return Ok(ineligible("unsupported"));
    }
    let revision = state
        .application_reviews
        .0
        .lock()
        .map_err(|_| invalid("Review unavailable."))?
        .revision;
    let mut context = ReviewContext::new(target, revision);
    let enabled = review_profile::enabled(values) == Some(true);
    let generation = enabled
        .then(|| {
            review_profile::resolve(db, path, env, &source)
                .ok()
                .and_then(|r| state.graph_sessions.completed_review_worker(&r).ok())
                .map(|worker| worker.generation())
        })
        .flatten();
    context.context_digest = admission::legacy_digest(path, &context.context_digest, generation);
    context.review_sign_in_verified = Some(generation.is_some());
    if read_bound_target(db, path, env, false, true)? != context.target {
        return Ok(ineligible("blocked"));
    }
    Ok(
        json!({"state":"eligible","target":context,"enabled":enabled,"available":available(),"explicitReview":enabled && review_profile::ids(values).is_some()}),
    )
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Revisions {
    resource_group: String,
    reviewed_revision: String,
    source_revision: String,
    input_revision: String,
    selection_revision: String,
    deployment_sha256: String,
    provider_revision: String,
}

pub(in crate::application_ownership) struct Review<'a> {
    pub target: &'a Target,
    pub path: &'a str,
    pub app: GraphApplication,
    pub host: String,
    pub workflow: &'a str,
    pub principal: Uuid,
    pub deployment: &'a str,
    pub revision: &'a str,
    pub sequence: i64,
    pub account: &'a str,
    pub operator: &'a str,
    pub generation: Uuid,
    pub expires: String,
    pub nonce: Uuid,
}

impl Review<'_> {
    fn confirmed(&self) -> Option<(Decision, Value)> {
        let t = self.target;
        let app = &self.app;
        let (writer_revision, manifest) = writer::verified(self.path)?;
        let revisions = Revisions {
            resource_group: t.resource_group.to_ascii_lowercase(),
            reviewed_revision: writer_revision.into(),
            source_revision: digest(json!([
                t.source_contract_digest,
                self.revision,
                writer_revision,
                manifest,
                assets()?
            ])),
            input_revision: digest(json!([
                t.inputs_digest,
                t.environment_modified.to_string(),
                t
            ])),
            selection_revision: digest(json!([
                self.path,
                self.sequence,
                self.generation,
                self.operator,
                self.nonce
            ])),
            deployment_sha256: digest(json!([
                t.tenant_id,
                t.subscription_id,
                self.deployment,
                self.workflow,
                self.principal,
                self.host
            ])),
            provider_revision: digest(json!([
                "entra-application-registration/legacy/v1",
                PROVIDER,
                app.id,
                app.app_id,
                app.sign_in_audience,
                app.identifier_uris,
                app.api.requested_access_token_version
            ])),
        };
        let decision = Decision {
            project_root: self.path.into(),
            environment: t.environment.clone(),
            tenant_id: t.tenant_id,
            subscription_id: t.subscription_id,
            operator_account: self.account.into(),
            workflow_resource_id: self.workflow.into(),
            workflow_principal_id: self.principal,
            hostname: self.host.clone(),
            object_id: t.object_id,
            client_id: t.expected_application_id?,
            expected_state_sha256: "absent".into(),
            expires_at: self.expires.clone(),
            approved: true,
            migration: Some(revisions.clone()),
        };
        let mut evidence = json!({
            "tenantId":t.tenant_id,"subscriptionId":t.subscription_id,"operatorAccount":self.account,
            "hostname":self.host,"environment":t.environment,"expectedStateSha256":"absent",
            "workflow":{"id":self.workflow,"identity":{"principalId":self.principal}},
            "application":{"id":app.id,"appId":app.app_id,"signInAudience":app.sign_in_audience,
                "identifierUris":app.identifier_uris,"api":{"requestedAccessTokenVersion":app.api.requested_access_token_version}},
            "legacy":{(LEGACY_OBJECT):t.object_id,(LEGACY_CLIENT):decision.client_id}
        });
        evidence
            .as_object_mut()?
            .extend(serde_json::to_value(revisions).ok()?.as_object()?.clone());
        Some((decision, evidence))
    }
}

pub(in crate::application_ownership) struct Vacant<'a> {
    project: Project,
    db: &'a Database,
    path: &'a str,
    env: &'a str,
    key: String,
}
impl<'a> Vacant<'a> {
    pub fn acquire(db: &'a Database, path: &'a str, target: &'a Target) -> Option<Self> {
        let env = &target.environment;
        let key = journal(path, env);
        if target.adoption.is_some()
            || db.adoption_status(&key).ok()?.is_some()
            || db
                .latest_application_ownership_receipt(&target.adoption_binding(path))
                .ok()?
                .is_some()
            || db
                .latest_application_ownership_receipt(&key)
                .ok()?
                .is_some()
        {
            return None;
        }
        let this = Self {
            project: Project::acquire(path, env)?,
            db,
            path,
            env,
            key,
        };
        this.vacant().then_some(this)
    }
    pub fn vacant(&self) -> bool {
        writer::verified(self.path).is_some()
            && self
                .project
                .snapshot(self.path, self.env)
                .is_some_and(|b| b.is_empty())
    }

    pub fn commit(
        &self,
        review: Review<'_>,
        producer: &Producer,
        worker: &impl Checkpoint,
        selected: impl Fn() -> bool,
        live: impl Fn() -> bool,
        consume: impl FnOnce() -> bool,
    ) -> Value {
        use std::cell::Cell;
        let failed = json!({"outcome":"failedBeforeCommit"});
        let uncertain = json!({"outcome":"commitUncertain"});
        let Some((decision, evidence)) = review.confirmed() else {
            return failed;
        };
        let Some(projected) =
            checkpoint::legacy_projection(review.target, decision.client_id, &review.host)
        else {
            return failed;
        };
        let Some(verified) = crate::timestamp::from_system_time(SystemTime::now()) else {
            return failed;
        };
        let op = review.nonce.to_string();
        if !live()
            || !selected()
            || !self.vacant()
            || !matches!(
                self.db
                    .begin_adoption(&self.key, None, &op, "absent", &projected),
                Ok(true)
            )
        {
            return failed;
        }
        let fenced = || {
            self.db.adoption_status(&self.key).is_ok_and(|s| {
                s.is_some_and(|s| {
                    s.operation == op
                        && s.before.as_deref() == Some("absent")
                        && s.projected.as_ref() == Some(&projected)
                })
            })
        };
        let current = || live() && selected() && self.vacant() && fenced();
        #[derive(Clone, Copy, PartialEq)]
        enum Phase {
            Ready,
            Read,
            Consumed,
            Rejected,
        }
        let phase = Cell::new(Phase::Ready);
        let mut authority = Some(consume);
        let response = worker.apply(
            producer,
            &decision,
            review.nonce,
            &mut |d| {
                if phase.replace(Phase::Rejected) != Phase::Ready || d != &decision || !current() {
                    return None;
                }
                phase.set(Phase::Read);
                Some(evidence.clone())
            },
            &mut |d| {
                if phase.replace(Phase::Rejected) != Phase::Read
                    || d != &decision
                    || !current()
                    || !authority.take().is_some_and(|spend| spend())
                {
                    return false;
                }
                phase.set(Phase::Consumed);
                true
            },
        );
        // Keep the fence on every ambiguous or interrupted result. No retry.
        if self.project.directories[0].directory().try_lock().is_err() {
            return uncertain;
        }
        let Some(bytes) = self.project.snapshot(self.path, self.env) else {
            return uncertain;
        };
        let Some(Response::OwnershipRecorded { receipt }) = response else {
            return uncertain;
        };
        if phase.get() != Phase::Consumed
            || !selected()
            || !fenced()
            || receipt.application_object_id != decision.object_id.to_string()
            || receipt.application_client_id != decision.client_id.to_string()
            || receipt.ownership_source != "legacyEnvironmentValidated"
            || receipt.state_sha256 != hash(&bytes)
            || checkpoint::readback(&bytes).as_ref() != Some(&projected)
        {
            return uncertain;
        }
        let binding = Binding::new(
            review.target.clone(),
            &Identity {
                tenant: decision.tenant_id,
                operator: review.operator.into(),
            },
        );
        let proof = Properties::verified(decision.object_id, decision.client_id)
            .verification_digest(review.target, review.operator, &verified);
        let Some(now) = crate::timestamp::from_system_time(SystemTime::now()) else {
            return uncertain;
        };
        let Ok(history) = HistoricalOwnershipReceipt::recorded(
            &binding,
            decision.client_id,
            &verified,
            &proof,
            now,
            OwnershipSource::VerifiedLegacyMigration,
        ) else {
            return uncertain;
        };
        let Ok(receipt_document) = serde_json::to_string(&history) else {
            return uncertain;
        };
        let Ok(document) = serde_json::to_string(&Completion {
            operation: review.nonce,
            journal: self.key.clone(),
            checkpoint_sha256: receipt.state_sha256,
            projection: projected,
            receipt: receipt_document,
        }) else {
            return uncertain;
        };
        if writer::verified(self.path).is_none()
            || !selected()
            || self.project.snapshot(self.path, self.env).as_ref() != Some(&bytes)
            || !matches!(
                self.db.complete_adoption(&self.key, &op, &document),
                Ok(true)
            )
        {
            return uncertain;
        }
        json!({"outcome":"ownershipRecorded","historicalReceipt":history})
    }
}

#[cfg(not(test))]
pub(crate) fn enroll(_: &tauri::AppHandle) -> Option<Provision> {
    None
}

pub(crate) fn writer_current(path: &str) -> bool {
    writer::verified(path).is_some()
}

#[cfg(test)]
mod tests;
