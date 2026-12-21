use super::*;
use crate::graph_session::GraphSessions;

const PRINCIPAL: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";

struct Wizard {
    fixture: Fixture,
    replies: admission::Replies,
    id: String,
    workflow: String,
}

impl Wizard {
    fn new() -> Self {
        let fixture = Fixture::new();
        let workflow = format!("/subscriptions/{SUBSCRIPTION}/resourcegroups/rg-fixture/providers/microsoft.logic/workflows/example");
        let env = Path::new(&fixture.project).join(".azure/dev/.env");
        let mut saved = fs::read_to_string(&env).unwrap();
        saved.push_str(&format!("AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID={workflow}\nAZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID={PRINCIPAL}\n"));
        // A plausible saved locator never grants selection.
        saved.push_str("AZD_DEPLOYMENT_ID_FILE=untrusted\n");
        fs::write(&env, saved).unwrap();
        Self {
            fixture,
            workflow,
            replies: Default::default(),
            id: format!("/subscriptions/{SUBSCRIPTION}/resourceGroups/rg-fixture/providers/Microsoft.Resources/deployments/dev-prior"),
        }
    }

    fn queue(&self, case: &str) {
        let mut replies = [
            json!({"subscriptionId":SUBSCRIPTION,"tenantId":TENANT,"state":"Enabled"}),
            json!({"id":self.id,"properties":{"provisioningState":"Succeeded","outputs":{
                "AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID":{"type":"String","value":self.workflow},
                "AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID":{"type":"String","value":PRINCIPAL.to_uppercase()}}}}),
            json!({"id":self.workflow,"principalId":PRINCIPAL}),
            json!({"basePath":format!("https://{WORKFLOW_HOST}/workflows/fixture/triggers/manual/paths/invoke")}),
        ];
        let output =
            &mut replies[1]["properties"]["outputs"]["AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID"];
        match case {
            "archived-principal" => {
                replies[1]["properties"]["outputs"]["AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID"]
                    ["value"] = json!(OTHER)
            }
            "no-archived-principal" => {
                replies[1]["properties"]["outputs"]
                    .as_object_mut()
                    .unwrap()
                    .remove("AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID");
            }
            "nil-archived-principal" => {
                replies[1]["properties"]["outputs"]["AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID"]
                    ["value"] = json!(Uuid::nil())
            }
            "array-archived-principal" => {
                replies[1]["properties"]["outputs"]["AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID"]
                    ["value"] = json!([PRINCIPAL])
            }
            "wrong-archived-output-type" => {
                replies[1]["properties"]["outputs"]["AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID"]
                    ["type"] = json!("SecureString")
            }
            "workflow" => output["value"] = json!(format!("{}-other", self.workflow)),
            "missing" => *output = Value::Null,
            "tenant" => replies[0]["tenantId"] = json!(OTHER),
            "subscription" => replies[0]["subscriptionId"] = json!(OTHER),
            "disabled" => replies[0]["state"] = json!("Disabled"),
            "other-deployment" => replies[1]["id"] = json!(format!("{}-other", self.id)),
            "failed" => replies[1]["properties"]["provisioningState"] = json!("Failed"),
            "principal" => replies[2]["principalId"] = json!(OTHER),
            "empty-principal" => replies[2]["principalId"] = Value::Null,
            "wrong-resource" => replies[2]["id"] = json!(format!("{}-other", self.workflow)),
            "signed" => {
                replies[3]["basePath"] =
                    json!("https://example.logic.azure.com/workflows/a/paths/invoke?sig=discard")
            }
            "changed-host" => {
                replies[3]["basePath"] =
                    json!("https://other.logic.azure.com/workflows/a/paths/invoke")
            }
            "ok" => (),
            _ => panic!("unexpected fixture"),
        }
        *self.replies.lock().unwrap() = replies.map(|v| v.to_string().into_bytes()).into();
    }

    fn durable(&self) -> [Option<Vec<u8>>; 3] {
        let root = self.fixture._root.path();
        let project = Path::new(&self.fixture.project);
        assert!(self
            .fixture
            .state
            .database
            .operation_history(&self.fixture.project)
            .unwrap()
            .is_empty());
        assert_eq!(fs::read_dir(project.join(".azure/dev")).unwrap().count(), 1);
        assert!(!project.join("reports").exists());
        [
            root.join("test.sqlite"),
            root.join("test.sqlite-wal"),
            project.join(".azure/dev/.env"),
        ]
        .map(|p| fs::read(p).ok())
    }

    fn empty(&self) {
        let state = self.fixture.state.application_reviews.0.lock().unwrap();
        assert!(
            state.selecting.is_none()
                && state.prior.is_none()
                && state.pending.is_none()
                && state.reviewed.is_none()
        );
    }

    async fn select(
        &self,
        sessions: &GraphSessions,
        id: Option<String>,
        confirm: impl FnOnce(String) -> bool,
    ) -> AppResult<bool> {
        admission::select(
            &self.fixture.state,
            sessions,
            &self.fixture.project,
            "dev",
            || id,
            confirm,
            self.replies.clone(),
        )
        .await
    }
}

fn unexpected(_: String) -> bool {
    panic!("unverified selection reached confirmation")
}

pub(crate) async fn blocked(sessions: &GraphSessions, remaining: usize) {
    let wizard = Wizard::new();
    wizard.queue("ok");
    let original = wizard.durable();
    assert!(wizard
        .select(sessions, Some(wizard.id.clone()), unexpected)
        .await
        .is_err());
    wizard.empty();
    assert_eq!(wizard.replies.lock().unwrap().len(), remaining);
    assert_eq!(wizard.durable(), original);
}

pub(crate) async fn archived_principal_required(sessions: &GraphSessions) {
    let wizard = Wizard::new();
    let original = wizard.durable();
    for case in [
        "archived-principal",
        "no-archived-principal",
        "nil-archived-principal",
        "array-archived-principal",
        "wrong-archived-output-type",
    ] {
        wizard.queue(case);
        assert!(
            wizard
                .select(sessions, Some(wizard.id.clone()), unexpected)
                .await
                .is_err(),
            "{case}"
        );
        // The archived deployment must agree before reading the live
        // workflow or requesting callback metadata.
        assert_eq!(wizard.replies.lock().unwrap().len(), 2, "{case}");
        wizard.empty();
        assert_eq!(wizard.durable(), original);
    }
    wizard.queue("ok");
    assert!(!wizard
        .select(sessions, Some(wizard.id.clone()), |_| false)
        .await
        .unwrap());
    assert!(wizard.replies.lock().unwrap().is_empty());
    wizard.empty();
    assert_eq!(wizard.durable(), original);
}

pub(crate) async fn exercise(sessions: &GraphSessions, graph: &Path, replace: impl AsyncFnOnce()) {
    let wizard = Wizard::new();
    let state = &wizard.fixture.state;
    let path = &wizard.fixture.project;
    let env = Path::new(path).join(".azure/dev/.env");
    let id = || Some(wizard.id.clone());
    let original = wizard.durable();
    assert!(!wizard.select(sessions, None, unexpected).await.unwrap());
    wizard.empty();
    for (project, environment) in [
        (format!("{path}/other"), "dev"),
        (path.clone(), "other"),
        (path.clone(), ".."),
    ] {
        assert!(admission::select(
            state,
            sessions,
            &project,
            environment,
            || panic!("invalid project reached picker"),
            unexpected,
            wizard.replies.clone()
        )
        .await
        .is_err());
        wizard.empty();
    }
    for locator in [
        String::new(),
        "latest".into(),
        "dev-prior".into(),
        format!("https://management.azure.com{}", wizard.id),
        wizard.id.replace(SUBSCRIPTION, OTHER),
        wizard.id.replace("rg-fixture", "rg-other"),
        format!("{}?api-version=x", wizard.id),
        format!("{}#fragment", wizard.id),
        format!("{}/../other", wizard.id),
        format!("{}%2fnext", wizard.id),
        format!("{}\n", wizard.id),
        "x".repeat(1025),
    ] {
        assert!(wizard
            .select(sessions, Some(locator), unexpected)
            .await
            .is_err());
        wizard.empty();
    }
    assert!(wizard.replies.lock().unwrap().is_empty());
    for case in [
        "tenant",
        "subscription",
        "disabled",
        "other-deployment",
        "failed",
        "workflow",
        "missing",
        "principal",
        "empty-principal",
        "wrong-resource",
        "signed",
        "changed-host",
    ] {
        wizard.queue(case);
        assert!(
            wizard.select(sessions, id(), unexpected).await.is_err(),
            "{case}"
        );
        wizard.empty();
    }
    wizard.queue("ok");
    assert!(!wizard.select(sessions, id(), |_| false).await.unwrap());
    wizard.empty();
    assert!(wizard.replies.lock().unwrap().is_empty());
    assert_eq!(wizard.durable(), original);

    // Even a second selector using the same verified identity cannot race
    // the in-progress dialog. Invalidation during the dialog wins.
    wizard.queue("ok");
    assert!(wizard
        .select(sessions, id(), |_| {
            use std::future::Future;
            let mut concurrent = std::pin::pin!(wizard.select(sessions, id(), unexpected));
            let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(matches!(
                concurrent.as_mut().poll(&mut cx),
                std::task::Poll::Ready(Err(_))
            ));
            state.application_reviews.invalidate();
            true
        })
        .await
        .is_err());
    wizard.empty();
    for case in ["principal", "workflow", "missing", "changed-host"] {
        wizard.queue("ok");
        assert!(wizard
            .select(sessions, id(), |_| {
                wizard.queue(case);
                true
            })
            .await
            .is_err());
        wizard.empty();
    }
    let graph_app = graph.join("application.json");
    wizard.queue("ok");
    assert!(wizard
        .select(sessions, id(), |_| {
            let mut changed = application_body();
            changed["appId"] = json!(OTHER);
            fs::write(&graph_app, changed.to_string()).unwrap();
            wizard.queue("ok");
            true
        })
        .await
        .is_err());
    wizard.empty();
    fs::write(&graph_app, application_body().to_string()).unwrap();
    assert_eq!(wizard.durable(), original);

    let saved = fs::read_to_string(&env).unwrap();
    for old in [
        TENANT,
        SUBSCRIPTION,
        OBJECT,
        APPLICATION,
        PRINCIPAL,
        "rg-fixture",
        "workflows/example",
        "AzureCloud",
    ] {
        wizard.queue("ok");
        assert!(
            wizard
                .select(sessions, id(), |_| {
                    fs::write(&env, saved.replace(old, OTHER)).unwrap();
                    true
                })
                .await
                .is_err(),
            "{old}"
        );
        wizard.empty();
        fs::write(&env, &saved).unwrap();
    }
    for key in [
        "AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID",
        "AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID",
        "AZD_PIM_REVOCATION_APPLICATION_CLIENT_ID",
        "AZD_PIM_REVOCATION_APPLICATION_OBJECT_ID",
    ] {
        fs::write(&env, saved.replace(key, "OMITTED")).unwrap();
        assert!(
            admission::select(
                state,
                sessions,
                path,
                "dev",
                || panic!("missing saved identity reached picker"),
                unexpected,
                wizard.replies.clone()
            )
            .await
            .is_err(),
            "{key}"
        );
        wizard.empty();
    }
    fs::write(&env, &saved).unwrap();
    let project = state.database.project_by_path(path).unwrap().unwrap();
    let mut changed = selector_contract().entry;
    changed.manifest.as_mut().unwrap().connections[0]
        .reason
        .push_str(" changed");
    let changed = crate::models::ProjectTemplateSnapshot::new(changed).unwrap();
    wizard.queue("ok");
    assert!(wizard
        .select(sessions, id(), |_| {
            state
                .database
                .save_project_template(&project, &changed)
                .unwrap();
            true
        })
        .await
        .is_err());
    wizard.empty();
    // A self-consistent replacement snapshot still lacks catalog approval.
    assert!(wizard.select(sessions, id(), unexpected).await.is_err());
    state
        .database
        .save_project_template(&project, &selector_contract())
        .unwrap();
    wizard.queue("ok");
    assert!(wizard
        .select(sessions, id(), |_| {
            state
                .database
                .set_project_environment(path, "other")
                .unwrap();
            state.database.set_project_environment(path, "dev").unwrap();
            true
        })
        .await
        .is_err());
    wizard.empty();
    let before = wizard.durable();
    wizard.queue("ok");
    assert!(wizard
        .select(sessions, id(), |_| {
            wizard.queue("ok");
            true
        })
        .await
        .unwrap());
    let request = wizard.fixture.request();
    replace().await;
    // A replacement with identical Graph binding and principal cannot use
    // the old admission, even if the renderer still has its context digest.
    assert!(matches!(
        verify_saved_project(
            &state.application_reviews,
            &state.database,
            sessions,
            &request
        )
        .await
        .unwrap(),
        Verification::Unknown {
            reason: Unknown::ProviderUnavailable
        }
    ));
    assert!(wizard.replies.lock().unwrap().is_empty());
    assert!(!wizard.select(sessions, None, unexpected).await.unwrap());
    wizard.empty();
    assert_eq!(wizard.durable(), before);
}

#[cfg(target_os = "linux")]
pub(crate) async fn dispatch(sessions: &GraphSessions, adoption: bool, arm_swap: impl FnOnce()) {
    use std::os::unix::fs::PermissionsExt;
    let wizard = Wizard::new();
    let state = &wizard.fixture.state;
    let root = Path::new(&wizard.fixture.project);
    for dir in [root.join(".azure"), root.join(".azure/dev")] {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let before = wizard.durable();
    wizard.queue("ok");
    assert!(wizard
        .select(sessions, Some(wizard.id.clone()), |_| {
            wizard.queue("ok");
            true
        })
        .await
        .unwrap());
    let request = wizard.fixture.request();
    let reviews = &state.application_reviews;
    let verify = || verify_saved_project(reviews, &state.database, sessions, &request);
    wizard.queue("ok");
    if adoption {
        let Verification::Verified {
            verification_digest,
            ..
        } = verify().await.unwrap()
        else {
            panic!("missing verified application")
        };
        wizard.queue("ok");
        let receipt =
            confirm_prior_review(reviews, &state.database, &request, &verification_digest)
                .await
                .unwrap();
        wizard.queue("ok");
        arm_swap();
        assert!(
            !adoption::tests::exercise(
                "dispatch-swap",
                state,
                sessions,
                receipt,
                &request,
                &wizard.fixture._root.path().join("test.sqlite"),
                || panic!("replaced worker reached dialog")
            )
            .await
        );
    } else {
        arm_swap();
        assert!(matches!(
            verify().await.unwrap(),
            Verification::Unknown {
                reason: Unknown::Cancelled
            }
        ));
    }
    assert!(wizard.replies.lock().unwrap().is_empty());
    assert_eq!(before, wizard.durable());
}

#[cfg(target_os = "linux")]
pub(crate) async fn host_flow(sessions: GraphSessions) {
    use admission::SelectionResult;
    use std::os::unix::fs::PermissionsExt;
    let mut w = Wizard::new();
    w.fixture.state.graph_sessions = sessions;
    let state = &w.fixture.state;
    let project = w.fixture.project.as_str();
    for dir in [".azure", ".azure/dev"] {
        fs::set_permissions(
            Path::new(project).join(dir),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
    }
    let before = w.durable();
    let stale = w.fixture.request();
    let choose = || {
        admission::choose_registered(
            state,
            project,
            async || Some(w.id.clone()),
            async |message| {
                assert!(message.contains("Graph operator:"));
                w.queue("ok");
                true
            },
            w.replies.clone(),
        )
    };
    assert!(matches!(
        admission::choose_registered(
            state,
            project,
            async || None,
            async |m| unexpected(m),
            w.replies.clone()
        )
        .await
        .unwrap(),
        SelectionResult::Cancelled
    ));
    assert!(admission::choose_registered(
        state,
        "unregistered",
        async || panic!("unregistered picker"),
        async |m| unexpected(m),
        w.replies.clone()
    )
    .await
    .is_err());
    w.queue("ok");
    let result = choose().await.unwrap();
    let public = serde_json::to_string(&result).unwrap();
    for private in [
        "dev-prior",
        project,
        "operator@example.test",
        PRINCIPAL,
        WORKFLOW_HOST,
        "handle",
        "authority",
    ] {
        assert!(!public.contains(private));
    }
    let SelectionResult::Review { context } = result else {
        panic!("fresh context required")
    };
    assert_ne!(stale.context_digest, context.context_digest);
    assert!(verify_registered(state, &stale).await.is_err());
    let request = w.fixture.request();
    assert_eq!(request.context_digest, context.context_digest);
    assert_eq!(w.durable(), before);
    // Simulate a restart with an unresolved operation and only the original file.
    let target = registered_target(&state.database, project, "dev").unwrap();
    let operation = Uuid::new_v4();
    assert!(state
        .database
        .begin_adoption(
            &target.adoption_binding(project),
            None,
            &operation.to_string(),
            "absent",
            &"a".repeat(64)
        )
        .unwrap());
    let pending = w.durable();
    w.queue("ok");
    assert!(matches!(
        choose().await.unwrap(),
        SelectionResult::RecoveryRequired
    ));
    assert!(verify_registered(state, &request).await.is_err());
    adoption::tests::host_recovery(state, project, operation, || {
        assert_eq!(w.durable(), pending)
    })
    .await;
    assert!(verify_registered(state, &request).await.is_err());
    let request = w.fixture.request();
    let initial = w.durable();
    // Drop the native decision future, then decline, then approve fresh reviews.
    for approve in [None, Some(false), Some(true)] {
        w.queue("ok");
        let Verification::Verified {
            verification_digest,
            ..
        } = verify_registered(state, &request).await.unwrap()
        else {
            panic!("verification required")
        };
        w.queue("ok");
        let public = confirm_and_hold(state, &request, &verification_digest)
            .await
            .unwrap();
        let text = public.to_string();
        for private in [
            "handle",
            "authority",
            "prior",
            "endpointHost",
            project,
            "dev-prior",
            "operator@example.test",
            PRINCIPAL,
        ] {
            assert!(!text.contains(private));
        }
        assert_eq!(public["kind"], "ownershipReviewDecision");
        assert!(serde_json::from_value::<ReviewRequest>(public.clone()).is_err());
        let forged = json!({"projectPath":project,"environment":"dev","contextDigest":request.context_digest,"handle":Uuid::new_v4()});
        assert!(serde_json::from_value::<ReviewRequest>(forged).is_err());
        assert_eq!(w.durable(), initial);
        w.queue("ok");
        adoption::tests::host_action(
            state,
            &request,
            public["receiptDigest"].as_str().unwrap(),
            &w.fixture._root.path().join("test.sqlite"),
            approve,
            || {
                assert_eq!(w.durable(), initial);
                if approve == Some(true) {
                    w.queue("ok");
                }
            },
        )
        .await;
        assert!(w.replies.lock().unwrap().is_empty());
        if approve != Some(true) {
            assert_eq!(w.durable(), initial);
        }
    }
    assert!(state
        .database
        .operation_history(project)
        .unwrap()
        .is_empty());
    assert!(!Path::new(project).join("reports").exists());
    state.graph_sessions.invalidate();
}

#[cfg(target_os = "linux")]
pub(crate) async fn missing_provision(sessions: GraphSessions) {
    use std::os::unix::fs::PermissionsExt;
    let mut w = Wizard::new();
    w.fixture.state.graph_sessions = sessions;
    let state = &w.fixture.state;
    let project = Path::new(&w.fixture.project);
    let db = w.fixture._root.path().join("test.sqlite");
    for dir in [".azure", ".azure/dev"] {
        fs::set_permissions(project.join(dir), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let initial = adoption::tests::setup("existing", &db, project, TENANT);
    w.queue("ok");
    assert!(matches!(
        admission::choose_registered(
            state,
            &w.fixture.project,
            async || Some(w.id.clone()),
            async |_| {
                w.queue("ok");
                true
            },
            w.replies.clone(),
        )
        .await
        .unwrap(),
        admission::SelectionResult::Review { .. }
    ));
    let request = w.fixture.request();
    w.queue("ok");
    let Verification::Verified {
        verification_digest,
        ..
    } = verify_registered(state, &request).await.unwrap()
    else {
        panic!("expected a verified application")
    };
    w.queue("ok");
    let public = confirm_and_hold(state, &request, &verification_digest)
        .await
        .unwrap();

    // Supply valid ARM replies so missing evidence cannot mask an unintended transaction.
    w.queue("ok");
    let replies = w.replies.lock().unwrap().clone();
    adoption::tests::missing_provision(
        state,
        &request,
        public["receiptDigest"].as_str().unwrap(),
        &db,
        &initial,
    )
    .await;
    assert_eq!(*w.replies.lock().unwrap(), replies);
    assert!(state
        .database
        .operation_history(&w.fixture.project)
        .unwrap()
        .is_empty());
    assert!(!project.join("reports").exists());
    state.graph_sessions.invalidate();
}

#[cfg(target_os = "linux")]
pub(crate) async fn selection_lifetime(sessions: GraphSessions) {
    use tokio::sync::oneshot;
    let mut wizard = Wizard::new();
    wizard.fixture.state.graph_sessions = sessions;
    let state = &wizard.fixture.state;
    let before = wizard.durable();
    for (confirming, expire) in [(false, false), (true, false), (false, true)] {
        wizard.queue("ok");
        let (input, picker) = oneshot::channel();
        let (accept, answer) = oneshot::channel();
        let (opened, ready) = oneshot::channel();
        let opened = std::cell::Cell::new(Some(opened));
        let mut command = Box::pin(admission::choose_registered(
            state,
            &wizard.fixture.project,
            async || {
                if confirming {
                    return Some(wizard.id.clone());
                }
                opened.take().unwrap().send(()).unwrap();
                picker.await.ok()
            },
            async |_| {
                assert!(confirming);
                opened.take().unwrap().send(()).unwrap();
                answer.await.unwrap_or(false)
            },
            wizard.replies.clone(),
        ));
        tokio::select! {
            biased;
            _ = &mut command => panic!("selection did not wait for input"),
            result = ready => result.unwrap(),
        }
        assert!(state.environment_writes.try_lock().is_err());
        assert!(state.operations.begin_preparation().is_err());
        assert!(state
            .application_reviews
            .0
            .lock()
            .unwrap()
            .selecting
            .is_some());
        if expire {
            // The actual worker has already been verified. Advance only the
            // idle native input timer, with no outstanding cloud adapter call.
            tokio::time::pause();
            tokio::time::advance(REVIEW_LIFETIME + Duration::from_secs(1)).await;
            assert!(matches!(
                command.await.unwrap(),
                admission::SelectionResult::Cancelled
            ));
        } else {
            drop(command);
        }
        assert!(state.environment_writes.try_lock().is_ok());
        assert!(state.operations.begin_preparation().is_ok());
        assert!(input.send(wizard.id.clone()).is_err());
        assert!(accept.send(true).is_err());
        assert_eq!(
            wizard.replies.lock().unwrap().len(),
            if confirming { 0 } else { 4 }
        );
        wizard.empty();
        assert_eq!(wizard.durable(), before);
    }
    state.graph_sessions.invalidate();
}

#[cfg(target_os = "linux")]
#[path = "selection/typed.rs"]
pub(crate) mod typed;
