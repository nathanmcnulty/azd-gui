//! Native-only selection of one existing deployment for read-only review.
//! The picker supplies an untrusted resource ID. No IPC or lifecycle input.
use super::*;
use crate::{
    command_runner::PriorTarget,
    graph_session::{AdoptionSession, ApplicationWorker, GraphSessions},
};

#[path = "admission/modal.rs"]
pub(super) mod modal;

#[cfg(target_os = "linux")]
pub(super) mod legacy;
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
    invalidated: tokio::sync::oneshot::Receiver<()>,
    nonce: Uuid,
    issued: Instant,
}

impl<'a> Ticket<'a> {
    fn begin(
        reviews: &'a Reviews,
        state: &mut ReviewState,
        revision: u64,
        issued: Instant,
    ) -> AppResult<Self> {
        if state.revision != revision || issued.elapsed() >= REVIEW_LIFETIME {
            return Err(changed());
        }
        state.invalidate();
        let nonce = Uuid::new_v4();
        let (notify, invalidated) = tokio::sync::oneshot::channel();
        state.selecting = Some((nonce, notify));
        Ok(Self {
            reviews,
            invalidated,
            nonce,
            issued,
        })
    }

    fn owns(&self, state: &ReviewState) -> bool {
        state
            .selecting
            .as_ref()
            .is_some_and(|(id, _)| *id == self.nonce)
    }

    fn current(&self) -> bool {
        self.issued.elapsed() < REVIEW_LIFETIME
            && self.reviews.0.lock().is_ok_and(|s| self.owns(&s))
    }

    fn consume(&self, state: &mut ReviewState) -> AppResult<()> {
        if !self.owns(state) {
            return Err(changed());
        }
        state.selecting = None;
        if self.issued.elapsed() >= REVIEW_LIFETIME {
            return Err(changed());
        }
        Ok(())
    }

    fn install(self, prior: Arc<PriorDeployment>, target: Target) -> AppResult<SelectionResult> {
        let mut state = self.reviews.0.lock().map_err(|_| changed())?;
        self.consume(&mut state)?;
        prior
            .session
            .while_current(prior.session.identity().0, &prior.worker.operator, || {
                // Same order as adoption: review state, Graph registry, ARM.
                // Consumption cleared the only selection slot. Never displace
                // another lease (its destructor may lock the provider) here.
                prior.target.while_authorized(|| {
                    if state.prior.is_some() || self.issued.elapsed() >= REVIEW_LIFETIME {
                        return Err(changed());
                    }
                    state.invalidate();
                    state.prior = Some(prior.clone());
                    #[cfg(all(test, target_os = "linux"))]
                    prior.responses.assert_provider_locked_during_install();
                    Ok(match target.reviewable() {
                        Ok(target) => SelectionResult::Review {
                            context: Box::new(ReviewContext::new(target, state.revision)),
                        },
                        Err(_) => SelectionResult::RecoveryRequired,
                    })
                })
            })
            .flatten()
            .ok_or_else(changed)?
    }
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.reviews.0.lock() {
            if self.owns(&state) {
                state.selecting = None;
            }
        }
    }
}

#[cfg(test)]
pub(super) type Replies = crate::command_runner::ArmReplies;

pub(super) fn legacy_digest(path: &str, context: &str, generation: Option<Uuid>) -> String {
    digest(json!([
        "legacy-application-migration",
        path,
        context,
        generation
    ]))
}

struct Selection<'a> {
    database: &'a Database,
    sessions: &'a GraphSessions,
    worker: ApplicationWorker,
    target: Target,
    saved: PriorTarget,
    legacy: bool,
}

impl<'a> Selection<'a> {
    fn capture(
        database: &'a Database,
        sessions: &'a GraphSessions,
        path: &str,
        environment: &str,
        displayed: Option<(&str, u64)>,
        (recovery, legacy): (bool, bool),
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
        let target = read_bound_target(database, path, environment, false, legacy)?;
        if recovery && target.clone().reviewable().is_ok() {
            return Err(changed());
        }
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
        let worker = if recovery || displayed.is_some() {
            if !review_profile::typed(manifest) {
                return Err(changed());
            }
            let worker = sessions.completed_review_worker(&requirements)?;
            if let Some((digest, revision)) = displayed {
                let expected = target.clone().reviewable()?.context_digest(revision);
                let expected = if legacy {
                    legacy_digest(path, &expected, Some(worker.generation()))
                } else {
                    expected
                };
                if expected != digest {
                    return Err(changed());
                }
            }
            worker
        } else {
            sessions.application_worker(&requirements)?
        };
        let saved = PriorTarget::capture_for(
            database,
            path,
            context,
            &worker,
            legacy,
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
            legacy,
        };
        selection.check()?;
        Ok(selection)
    }

    fn check(&self) -> AppResult<()> {
        let path = self.saved.project();
        let target = &self.target;
        #[cfg(target_os = "linux")]
        if self.legacy && !adoption::legacy::writer_current(path) {
            return Err(changed());
        }
        if !self.worker.current(self.sessions)
            || !self.saved.current(
                self.database,
                path,
                &target.environment,
                target.object_id,
                target.expected_application_id,
            )
            || read_bound_target(self.database, path, &target.environment, false, self.legacy)?
                != *target
        {
            return Err(changed());
        }
        Ok(())
    }

    fn reserve<'r>(
        &self,
        reviews: &'r Reviews,
        revision: u64,
        issued: Instant,
    ) -> AppResult<Ticket<'r>> {
        // Recheck saved inputs under the review lock, then serialize against
        // worker replacement through reservation. Never await with these locks.
        let mut state = reviews.0.lock().map_err(|_| changed())?;
        self.check()?;
        self.worker
            .while_current(self.sessions, || {
                Ticket::begin(reviews, &mut state, revision, issued)
            })
            .ok_or_else(changed)?
    }

    async fn interact<T>(
        &self,
        ticket: &mut Ticket<'_>,
        interaction: impl std::future::Future<Output = T>,
    ) -> AppResult<Option<T>> {
        // Dropping the interaction closes the reply receiver. Only the GTK
        // main-context task touches the dialog, including on revocation.
        let answer = modal::before_expiry(ticket.issued, async {
            let revoked = self.worker.revoked();
            tokio::pin!(revoked, interaction);
            loop {
                tokio::select! {
                    biased;
                    _ = &mut ticket.invalidated => return Err(changed()),
                    _ = &mut revoked => return Err(changed()),
                    // Files changed outside the host have no invalidation signal.
                    _ = tokio::time::sleep(Duration::from_secs(1)) => self.check()?,
                    value = &mut interaction => return Ok(value),
                }
            }
        })
        .await
        .transpose()?;
        if answer.is_some() {
            self.check()?;
            if !ticket.current() {
                return Err(changed());
            }
        }
        Ok(answer)
    }

    async fn verify(
        &self,
        ticket: &Ticket<'_>,
        id: &str,
    ) -> AppResult<(String, AdoptionSession, GraphApplication)> {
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
        #[cfg(target_os = "linux")]
        if self.legacy && !adoption::legacy::unique(&read.body) {
            return Err(changed());
        }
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
        Ok((host, session, app))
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
            (path, environment, None, false),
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
    (path, environment, digest, recovery): (&str, &str, Option<&str>, bool),
    choose: impl AsyncFnOnce() -> Option<String>,
    confirm: impl AsyncFnOnce(String) -> bool,
    #[cfg(test)] replies: Replies,
) -> AppResult<SelectionResult> {
    let _writes = state.environment_writes.try_lock().map_err(|_| changed())?;
    let _exclusive = state.operations.begin_preparation()?;
    let issued = Instant::now();
    let reviews = &state.application_reviews;
    let revision = reviews.0.lock().map_err(|_| changed())?.revision;
    let selection = Selection::capture(
        &state.database,
        sessions,
        path,
        environment,
        digest.map(|value| (value, revision)),
        (recovery, false),
        #[cfg(test)]
        replies,
    )?;
    let mut ticket = selection.reserve(reviews, revision, issued)?;
    let Some(Some(input)) = selection.interact(&mut ticket, choose()).await? else {
        return Ok(SelectionResult::Cancelled);
    };
    let id = selection.saved.deployment_id(&input)?;
    let (host, original, _) = selection.verify(&ticket, &id).await?;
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
    if selection.interact(&mut ticket, confirm(message)).await? != Some(true) {
        return Ok(SelectionResult::Cancelled);
    }
    let (fresh, session, _) = selection.verify(&ticket, &id).await?;
    if fresh != host || !session.same_worker(&original) {
        return Err(changed());
    }
    ticket.install(
        Arc::new(PriorDeployment {
            #[cfg(test)]
            responses: selection.saved.responses.clone(),
            target: selection.saved,
            id,
            hostname: host,
            session,
            worker: selection.worker,
        }),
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
            false,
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
            false,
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

#[cfg(all(target_os = "linux", target_arch = "x86_64", not(test)))]
pub(super) async fn select_recovery(
    app: &tauri::AppHandle,
    state: &crate::AppState,
    path: &str,
    environment: &str,
) -> AppResult<bool> {
    Ok(matches!(
        select_for_review(
            state,
            &state.graph_sessions,
            (path, environment, None, true),
            async || picker::deployment_id(app).await,
            async |message| picker::confirm(
                app,
                "Select deployment for checkpoint inspection",
                "Use for inspection",
                message
            )
            .await,
        )
        .await?,
        SelectionResult::RecoveryRequired
    ))
}

#[cfg(test)]
fn test_ticket(reviews: &Reviews, revision: u64) -> AppResult<Ticket<'_>> {
    Ticket::begin(
        reviews,
        &mut reviews.0.lock().unwrap(),
        revision,
        Instant::now(),
    )
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn rejected_install(prior: Arc<PriorDeployment>, target: Target, revoke: impl FnOnce()) {
    let reviews = Reviews::default();
    let ticket = test_ticket(&reviews, 0).unwrap();
    assert!(prior.target.while_authorized(|| ()).is_some());
    revoke();
    assert!(ticket.install(prior, target).is_err());
    let state = reviews.0.try_lock().unwrap();
    assert!(state.selecting.is_none() && state.prior.is_none() && state.recovery.is_none());
    assert_eq!(state.revision, 1);
}

#[test]
fn native_tickets_reject_forgery_expiry_supersession_and_replay() {
    let reviews = Reviews::default();
    let first = test_ticket(&reviews, 0).unwrap();
    assert!(test_ticket(&reviews, 0).is_err());
    assert!(first.current());
    let next = test_ticket(&reviews, 1).unwrap();
    assert!(!first.current());
    assert!(first.consume(&mut reviews.0.lock().unwrap()).is_err());
    drop(first);
    let forged = Ticket {
        invalidated: tokio::sync::oneshot::channel().1,
        nonce: Uuid::new_v4(),
        reviews: &reviews,
        issued: Instant::now(),
    };
    assert!(forged.consume(&mut reviews.0.lock().unwrap()).is_err());
    assert!(next.current());
    next.consume(&mut reviews.0.lock().unwrap()).unwrap();
    assert!(next.consume(&mut reviews.0.lock().unwrap()).is_err());
    let mut expired = test_ticket(&reviews, 2).unwrap();
    expired.issued = Instant::now() - REVIEW_LIFETIME;
    assert!(expired.consume(&mut reviews.0.lock().unwrap()).is_err());
    assert!(reviews.0.lock().unwrap().selecting.is_none());
    drop(test_ticket(&reviews, 3).unwrap());
    assert!(reviews.0.lock().unwrap().selecting.is_none());
}
