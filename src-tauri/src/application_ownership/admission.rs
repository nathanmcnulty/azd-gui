//! Native-only selection of one existing deployment for read-only review.
//! The picker supplies an untrusted resource ID. No IPC or lifecycle input.
use super::*;
use crate::{
    command_runner::PriorTarget,
    graph_session::{AdoptionSession, ApplicationWorker, GraphSessions},
};

#[path = "admission/modal.rs"]
pub(super) mod modal;

fn changed() -> AppError {
    invalid("The saved project, deployment or verified Graph session changed. Select again.")
}

// Only this module can construct the installed capability. Keep the lease
// from the application response, never a subsequent registry lookup.
pub(crate) struct PriorDeployment {
    target: PriorTarget,
    id: String,
    hostname: String,
    session: AdoptionSession,
    pub(super) worker: ApplicationWorker,
    #[cfg(test)]
    pub(super) responses: Replies,
}

impl PriorDeployment {
    #[cfg(target_os = "linux")]
    pub(super) fn project(&self) -> &str {
        self.target.project()
    }
    #[cfg(target_os = "linux")]
    pub(super) fn deployment(&self) -> &str {
        &self.id
    }
    #[cfg(target_os = "linux")]
    pub(super) fn workflow(&self) -> (&str, Uuid) {
        self.target.workflow()
    }
    #[cfg(target_os = "linux")]
    pub(super) fn scope(&self) -> (&crate::evidence::OperationEvidenceContext, i64) {
        self.target.scope()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn while_arm_current<T>(&self, action: impl FnOnce() -> T) -> Option<T> {
        self.target.while_authorized(action)
    }

    pub(super) fn review_profile(&self) -> bool {
        self.target.review_profile()
    }
    pub(super) fn matches(&self, read: &ApplicationRead) -> bool {
        matches!(&read.authority, AdoptionAuthority::OwnedGraph(session) if self.session.same_worker(session))
    }

    pub(super) fn current(
        &self,
        database: &Database,
        path: &str,
        environment: &str,
        object: Uuid,
        client: Option<Uuid>,
    ) -> bool {
        let Some(tenant) = self.target.scope().0.tenant_id.as_deref().and_then(uuid) else {
            return false;
        };
        if self.review_profile() {
            let Ok(_target) = registered_target(database, path, environment) else {
                return false;
            };
            #[cfg(target_os = "linux")]
            if adoption::compatible(path, &_target, Some(&self.hostname)).is_none() {
                return false;
            }
        }
        self.target
            .current(database, path, environment, object, client)
            && self
                .session
                .while_current(tenant, &self.worker.operator, || ())
                .is_some()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn recovery_current(
        &self,
        database: &Database,
        path: &str,
        env: &str,
        object: Uuid,
        client: Option<Uuid>,
    ) -> bool {
        let Some(tenant) = self.target.scope().0.tenant_id.as_deref().and_then(uuid) else {
            return false;
        };
        self.target
            .recovery_current(database, path, env, object, client)
            && self
                .session
                .while_current(tenant, &self.worker.operator, || ())
                .is_some()
    }
    pub(super) async fn read(
        &self,
        database: &Database,
        current: impl Fn() -> bool,
    ) -> AppResult<String> {
        let actual = self.target.read(database, &self.id, current).await?;
        if actual != self.hostname {
            return Err(changed());
        }
        Ok(actual)
    }
}

// Reserve before opening the picker. A cancelled future also spends the
// selection. Supersession can never install an older pending result.
struct Ticket<'a> {
    reviews: &'a Reviews,
    displayed_revision: u64,
    nonce: Uuid,
    issued: Instant,
}

impl<'a> Ticket<'a> {
    fn begin(reviews: &'a Reviews) -> AppResult<Self> {
        let mut state = reviews.0.lock().map_err(|_| changed())?;
        let displayed_revision = state.revision;
        state.invalidate();
        let nonce = Uuid::new_v4();
        state.selecting = Some(nonce);
        Ok(Self {
            reviews,
            displayed_revision,
            nonce,
            issued: Instant::now(),
        })
    }

    fn current(&self) -> bool {
        self.issued.elapsed() < REVIEW_LIFETIME
            && self
                .reviews
                .0
                .lock()
                .is_ok_and(|s| s.selecting == Some(self.nonce))
    }

    fn consume(&self, state: &mut ReviewState) -> AppResult<()> {
        if state.selecting != Some(self.nonce) {
            return Err(changed());
        }
        state.selecting = None;
        if self.issued.elapsed() >= REVIEW_LIFETIME {
            return Err(changed());
        }
        Ok(())
    }

    fn install(self, prior: PriorDeployment, target: Target) -> AppResult<SelectionResult> {
        let mut state = self.reviews.0.lock().map_err(|_| changed())?;
        self.consume(&mut state)?;
        let prior = Arc::new(prior);
        prior
            .session
            .while_current(prior.session.identity().0, &prior.worker.operator, || {
                if self.issued.elapsed() >= REVIEW_LIFETIME
                    || prior.target.while_authorized(|| ()).is_none()
                {
                    return Err(changed());
                }
                state.invalidate();
                state.prior = Some(prior.clone());
                // Bind the refreshed context to this installation under both locks.
                Ok(match target.reviewable() {
                    Ok(target) => SelectionResult::Review {
                        context: Box::new(ReviewContext::new(target, state.revision)),
                    },
                    Err(_) => SelectionResult::RecoveryRequired,
                })
            })
            .ok_or_else(changed)?
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.reviews.0.lock() {
            if state.selecting == Some(self.nonce) {
                state.selecting = None;
            }
        }
    }
}

#[cfg(test)]
pub(super) type Replies = crate::command_runner::ArmReplies;

struct Selection<'a> {
    database: &'a Database,
    sessions: &'a GraphSessions,
    worker: ApplicationWorker,
    target: Target,
    saved: PriorTarget,
}

impl<'a> Selection<'a> {
    fn capture(
        database: &'a Database,
        sessions: &'a GraphSessions,
        path: &str,
        environment: &str,
        displayed: Option<(&str, u64)>,
        #[cfg(test)] replies: Replies,
    ) -> AppResult<Self> {
        // Exact registration precedes every filesystem lookup. The independent
        // native catalog anchors both the immutable revision and the manifest.
        let project = database
            .projects()?
            .into_iter()
            .find(|p| p.path == path && p.environment.as_deref() == Some(environment))
            .ok_or_else(changed)?;
        crate::deployment::validate_environment_name(environment)?;
        let revision = database
            .project_selection_revision(path)?
            .ok_or_else(changed)?;
        let source = database.project_template_exact(path)?.ok_or_else(changed)?;
        review_profile::catalog(&source)?;
        if revision < 0
            || project.id.is_empty()
            || path.chars().any(char::is_control)
            || source.entry.commit.len() != 40
            || !source.entry.commit.bytes().all(|c| c.is_ascii_hexdigit())
            || Path::new(path).canonicalize()?.as_os_str() != Path::new(path).as_os_str()
        {
            return Err(changed());
        }
        let target = registered_target(database, path, environment)?;
        let manifest = source.entry.manifest.as_ref().ok_or_else(changed)?;
        let declaration = manifest
            .application_ownership
            .as_ref()
            .ok_or_else(changed)?;
        if !review_profile::typed(manifest)
            && (lookup(manifest, &declaration.object_id_field)?.environment_variable
                != "AZD_PIM_REVOCATION_APPLICATION_OBJECT_ID"
                || lookup(
                    manifest,
                    declaration
                        .application_id_field
                        .as_deref()
                        .ok_or_else(changed)?,
                )?
                .environment_variable
                    != "AZD_PIM_REVOCATION_APPLICATION_CLIENT_ID")
        {
            return Err(changed());
        }
        let context = crate::operation_evidence_context(&project, &source, environment);
        if context.tenant_id.as_deref().and_then(uuid) != Some(target.tenant_id)
            || context.subscription_id.as_deref().and_then(uuid) != Some(target.subscription_id)
            || context.resource_group.as_ref() != Some(&target.resource_group)
        {
            return Err(changed());
        }
        let (controllers, scope) =
            crate::requirements::saved_context(Some(manifest), Path::new(path), environment)?;
        if scope.tenant_id.as_deref().and_then(uuid) != Some(target.tenant_id)
            || scope.subscription_id.as_deref().and_then(uuid) != Some(target.subscription_id)
            || scope.resource_group.as_ref() != Some(&target.resource_group)
            || target.source_contract_digest != source.digest
        {
            return Err(changed());
        }
        let requirements = if review_profile::typed(manifest) {
            review_profile::resolve(database, path, environment, &source)?
        } else {
            crate::requirements::resolve(&source, &controllers, environment, scope)?
        };
        let worker = if let Some((digest, revision)) = displayed {
            if !review_profile::typed(manifest)
                || target.clone().reviewable()?.context_digest(revision) != digest
            {
                return Err(changed());
            }
            sessions.completed_review_worker(&requirements)?
        } else {
            sessions.application_worker(&requirements)?
        };
        let saved = PriorTarget::capture(
            database,
            path,
            context,
            &worker,
            #[cfg(test)]
            replies,
        )?;
        if saved.scope().1 != revision {
            return Err(changed());
        }
        let selection = Self {
            database,
            sessions,
            worker,
            target,
            saved,
        };
        selection.check()?;
        Ok(selection)
    }

    fn check(&self) -> AppResult<()> {
        let path = self.saved.project();
        let target = &self.target;
        if !self.worker.current(self.sessions)
            || !self.saved.current(
                self.database,
                path,
                &target.environment,
                target.object_id,
                target.expected_application_id,
            )
            || registered_target(self.database, path, &target.environment)? != *target
        {
            return Err(changed());
        }
        Ok(())
    }

    async fn verify(&self, ticket: &Ticket<'_>, id: &str) -> AppResult<(String, AdoptionSession)> {
        if !ticket.current() {
            return Err(changed());
        }
        self.check()?;
        let current = || ticket.current() && self.check().is_ok() && ticket.current();
        let host = self.saved.read(self.database, id, current).await?;
        self.check()?;
        if !ticket.current() {
            return Err(changed());
        }
        #[cfg(target_os = "linux")]
        if self.saved.review_profile() {
            adoption::compatible(self.saved.project(), &self.target, Some(&host))
                .ok_or_else(changed)?;
        }
        let read = self
            .sessions
            .read_selected_application(&self.worker, self.target.object_id, || {
                #[cfg(target_os = "linux")]
                if self.saved.review_profile()
                    && adoption::compatible(self.saved.project(), &self.target, Some(&host))
                        .is_none()
                {
                    return false;
                }
                current()
            })
            .await?;
        let app = read.application().map_err(|_| changed())?;
        if app.id != self.target.object_id
            || Some(app.app_id) != self.target.expected_application_id
            || !app.matches_properties(&host)
            || !ticket.current()
        {
            return Err(changed());
        }
        let expected = (self.target.tenant_id, self.worker.operator.as_str());
        let session = match read.authority {
            AdoptionAuthority::OwnedGraph(session) if session.identity() == expected => session,
            _ => return Err(changed()),
        };
        self.check()?;
        Ok((host, session))
    }
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub(crate) enum SelectionResult {
    Cancelled,
    Review { context: Box<ReviewContext> },
    RecoveryRequired,
}

#[cfg(test)]
pub(super) async fn select(
    state: &crate::AppState,
    sessions: &GraphSessions,
    path: &str,
    environment: &str,
    choose: impl FnOnce() -> Option<String>,
    confirm: impl FnOnce(String) -> bool,
    replies: Replies,
) -> AppResult<bool> {
    Ok(matches!(
        select_for_review(
            state,
            sessions,
            (path, environment, None),
            async || choose(),
            async |message| confirm(message),
            replies
        )
        .await?,
        SelectionResult::Review { .. }
    ))
}

// Both UI actions live within one operation guard.
async fn select_for_review(
    state: &crate::AppState,
    sessions: &GraphSessions,
    (path, environment, digest): (&str, &str, Option<&str>),
    choose: impl AsyncFnOnce() -> Option<String>,
    confirm: impl AsyncFnOnce(String) -> bool,
    #[cfg(test)] replies: Replies,
) -> AppResult<SelectionResult> {
    let _writes = state.environment_writes.try_lock().map_err(|_| changed())?;
    let _exclusive = state.operations.begin_preparation()?;
    let ticket = Ticket::begin(&state.application_reviews)?;
    let selection = Selection::capture(
        &state.database,
        sessions,
        path,
        environment,
        digest.map(|value| (value, ticket.displayed_revision)),
        #[cfg(test)]
        replies,
    )?;
    let Some(Some(input)) = modal::before_expiry(ticket.issued, choose()).await else {
        return Ok(SelectionResult::Cancelled);
    };
    let id = selection.saved.deployment_id(&input)?;
    let (host, original) = selection.verify(&ticket, &id).await?;
    let (context, revision) = selection.saved.scope();
    let (workflow, principal) = selection.saved.workflow();
    let target = &selection.target;
    let client = target.expected_application_id.ok_or_else(changed)?;
    let message = format!(
        "Use this existing deployment for read-only application review?\n\nProject: {path:?} ({:?})\nEnvironment: {environment}\nSelection revision: {revision}\nSource: {:?} @ {:?}\nContract: {}\nGraph requirements: {}\nGraph client: {}\nGraph operator: {:?}\nTenant: {}\nSubscription: {}\nResource group: {}\nDeployment: {id}\nWorkflow: {workflow}\nManaged identity: {principal}\nHost: {host}\nApplication object ID: {}\nClient ID: {client}\n\nThis does not record ownership, deploy or grant permissions.",
        context.project_id,
        context.template_id,
        context.revision.as_deref().unwrap_or_default(),
        target.source_contract_digest,
        selection.worker.binding.requirements_digest,
        selection.worker.binding.client_id,
        original.account(),
        target.tenant_id,
        target.subscription_id,
        target.resource_group,
        target.object_id,
    );
    if modal::before_expiry(ticket.issued, confirm(message)).await != Some(true) {
        return Ok(SelectionResult::Cancelled);
    }
    let (fresh, session) = selection.verify(&ticket, &id).await?;
    if fresh != host || !session.same_worker(&original) {
        return Err(changed());
    }
    ticket.install(
        PriorDeployment {
            #[cfg(test)]
            responses: selection.saved.responses.clone(),
            target: selection.saved,
            id,
            hostname: host,
            session,
            worker: selection.worker,
        },
        selection.target,
    )
}

#[cfg(test)]
// Path is only a lookup key. Require exact registration and derive the
// selected environment before entering the fully guarded selection.
pub(super) async fn choose_registered(
    state: &crate::AppState,
    path: &str,
    choose: impl AsyncFnOnce() -> Option<String>,
    confirm: impl AsyncFnOnce(String) -> bool,
    #[cfg(test)] replies: Replies,
) -> AppResult<SelectionResult> {
    let project = state
        .database
        .projects()?
        .into_iter()
        .find(|p| p.path == path)
        .ok_or_else(changed)?;
    select_for_review(
        state,
        &state.graph_sessions,
        (
            &project.path,
            project.environment.as_deref().ok_or_else(changed)?,
            None,
        ),
        choose,
        confirm,
        #[cfg(test)]
        replies,
    )
    .await
}

#[cfg(all(target_os = "linux", not(test)))]
#[path = "admission/picker.rs"]
pub(super) mod picker;

// Only the new revision crosses IPC. The deployment and both leases stay native.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) async fn select_pilot(
    state: &crate::AppState,
    request: &ReviewRequest,
    choose: impl AsyncFnOnce() -> Option<String>,
    confirm: impl AsyncFnOnce(String) -> bool,
    #[cfg(test)] issuer: Replies,
) -> AppResult<Value> {
    match select_for_review(
        state,
        &state.graph_sessions,
        (
            &request.project_path,
            &request.environment,
            Some(&request.context_digest),
        ),
        choose,
        confirm,
        #[cfg(test)]
        issuer,
    )
    .await?
    {
        SelectionResult::Review { context } => {
            Ok(json!({"state":"selected","contextDigest":context.context_digest}))
        }
        SelectionResult::Cancelled => Ok(json!({"state":"cancelled"})),
        SelectionResult::RecoveryRequired => Err(changed()),
    }
}

#[test]
fn native_tickets_reject_forgery_expiry_supersession_and_replay() {
    let reviews = Reviews::default();
    let first = Ticket::begin(&reviews).unwrap();
    let next = Ticket::begin(&reviews).unwrap();
    assert!(!first.current());
    assert!(first.consume(&mut reviews.0.lock().unwrap()).is_err());
    drop(first);
    let forged = Ticket {
        displayed_revision: 0,
        nonce: Uuid::new_v4(),
        reviews: &reviews,
        issued: Instant::now(),
    };
    assert!(forged.consume(&mut reviews.0.lock().unwrap()).is_err());
    assert!(next.current());
    next.consume(&mut reviews.0.lock().unwrap()).unwrap();
    assert!(next.consume(&mut reviews.0.lock().unwrap()).is_err());
    let mut expired = Ticket::begin(&reviews).unwrap();
    expired.issued = Instant::now() - REVIEW_LIFETIME;
    assert!(expired.consume(&mut reviews.0.lock().unwrap()).is_err());
    assert!(reviews.0.lock().unwrap().selecting.is_none());
    drop(Ticket::begin(&reviews).unwrap());
    assert!(reviews.0.lock().unwrap().selecting.is_none());
}
