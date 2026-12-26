//! The ticket never becomes an explicit-adoption capability. Dropping the
//! future discards it, even if the native question is still on screen.
use super::*;
use adoption::legacy::{self as migration, Review};

pub(in crate::application_ownership) async fn run(
    state: &crate::AppState,
    request: &ReviewRequest,
    choose: impl AsyncFnOnce() -> Option<String>,
    confirm: impl AsyncFnOnce(String) -> bool,
    provision: adoption::Provision,
    #[cfg(test)] replies: Replies,
) -> AppResult<Value> {
    let _writes = state.environment_writes.try_lock().map_err(|_| changed())?;
    let _exclusive = state.operations.begin_preparation()?;
    let path = &request.project_path;
    let env = &request.environment;
    let reviews = &state.application_reviews;
    let revision = reviews.0.lock().map_err(|_| changed())?.revision;
    let issued = Instant::now();
    let selection = Selection::capture(
        &state.database,
        &state.graph_sessions,
        path,
        env,
        Some((&request.context_digest, revision)),
        (false, true),
        #[cfg(test)]
        replies,
    )?;
    let target = &selection.target;
    let project = migration::Vacant::acquire(&state.database, path, target).ok_or_else(changed)?;
    let (producer, worker) = provision.issue().ok_or_else(changed)?;
    let mut ticket = selection.reserve(reviews, revision, issued)?;
    let declined = json!({"outcome":"declined"});
    let Some(Some(input)) = selection.interact(&mut ticket, choose()).await? else {
        return Ok(declined);
    };
    let id = selection.saved.deployment_id(&input)?;
    let (host, original, app) = selection.verify(&ticket, &id).await?;
    let (workflow, principal) = selection.saved.workflow();
    let (scope, sequence) = selection.saved.scope();
    let revision = scope.revision.as_deref().ok_or_else(changed)?;
    let remaining = REVIEW_LIFETIME
        .checked_sub(issued.elapsed())
        .ok_or_else(changed)?;
    let deadline = crate::timestamp::from_system_time(std::time::SystemTime::now() + remaining)
        .ok_or_else(changed)?;
    let expires = format!("{}Z", &deadline[..19]);
    let message=format!(
        "Application verified. Save ownership in the local PIM checkpoint?\n\nProject: {path:?}\nEnvironment: {env}\nRevision: {revision}\nTenant: {}\nSubscription: {}\nResource group: {}\nOperator: {}\nDeployment: {id}\nWorkflow: {workflow}\nManaged identity: {principal}\nObject ID: {}\nClient ID: {}\nSingle tenant · token version 2\nIdentifier URI: {}\nExpires: {expires}\n\nPIM will create the missing local checkpoint. No deployment, provider changes or grants.",
        target.tenant_id,target.subscription_id,target.resource_group,original.account(),app.id,app.app_id,app.identifier_uris[0]);
    if !project.vacant() || !ticket.current() {
        return Err(changed());
    }
    if selection.interact(&mut ticket, confirm(message)).await? != Some(true) {
        return Ok(declined);
    }
    if !project.vacant() {
        return Err(changed());
    }
    let (fresh, session, app) = selection.verify(&ticket, &id).await?;
    // verify() fixes all five application fields to the exact pair and host.
    if fresh != host || !session.same_worker(&original) || !project.vacant() {
        return Err(changed());
    }
    let review = Review {
        target,
        path,
        app,
        host,
        workflow,
        principal,
        deployment: &id,
        revision,
        sequence,
        account: session.account(),
        operator: &selection.worker.operator,
        generation: selection.worker.generation(),
        expires,
        nonce: ticket.nonce,
    };
    let consume = || {
        let Ok(mut state) = reviews.0.lock() else {
            return false;
        };
        if !ticket.owns(&state) {
            return false;
        }
        session
            .while_current(target.tenant_id, &selection.worker.operator, || {
                selection
                    .saved
                    .while_authorized(|| ticket.consume(&mut state).is_ok())
            })
            .flatten()
            == Some(true)
    };
    Ok(project.commit(
        review,
        &producer,
        &worker,
        || selection.check().is_ok(),
        || ticket.current(),
        consume,
    ))
}
