use super::*;
use crate::graph_session::GraphBinding;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const ENABLED: &str = "AZD_GUI_PIM_REVIEW_ENABLED=true\n";

fn setup() -> (Wizard, PathBuf, String) {
    let mut w = Wizard::new();
    w.replies = admission::Replies::admitted();
    let root = Path::new(&w.fixture.project);
    for part in [".azure", ".azure/dev"] {
        fs::set_permissions(root.join(part), fs::Permissions::from_mode(0o700)).unwrap();
    }
    let file = root.join(".azure/dev/.env");
    let source = review_profile::fixture();
    let db = &w.fixture.state.database;
    let mut project = db.project_by_path(&w.fixture.project).unwrap().unwrap();
    project.template_id = Some(source.entry.id.clone());
    project.revision = Some(source.entry.commit.clone());
    db.upsert_project(&project).unwrap();
    db.save_project_template(&project, &source).unwrap();
    let env = fs::read_to_string(&file).unwrap().replace(
        "AZD_PIM_REVOCATION_APPLICATION_",
        "AZD_GUI_PIM_REVIEW_APPLICATION_",
    ) + ENABLED;
    assert!(!env.contains("AZD_GUI_APPROVED_") && !env.contains("AZD_PIM_REVOCATION_APPLICATION_"));
    fs::write(&file, &env).unwrap();
    (w, file, env)
}

fn requirements(w: &Wizard) -> AppResult<crate::requirements::RequirementSnapshot> {
    crate::resolve_effective_requirements(
        &w.fixture.state,
        None,
        Some(w.fixture.project.clone()),
        "dev".into(),
        None,
        None,
    )
}

fn binding(w: &Wizard) -> AppResult<GraphBinding> {
    GraphBinding::from_requirements(
        &requirements(w)?,
        "operator@example.test".into(),
        SUBSCRIPTION.into(),
    )
}

pub(crate) fn probe_inputs() -> (GraphBinding, crate::requirements::RequirementSnapshot) {
    let (w, _, _) = setup();
    (binding(&w).unwrap(), requirements(&w).unwrap())
}

#[test]
fn typed_profile_and_independent_catalog_are_both_required() {
    let raw: Value = serde_json::from_str(include_str!(
        "../../../../tests/fixtures/pim-review.fixture.json"
    ))
    .unwrap();
    let parsed = |v: Value| -> AppResult<ProjectTemplateSnapshot> {
        ProjectTemplateSnapshot::new(serde_json::from_value(v)?)
    };
    assert!(review_profile::catalog(&parsed(raw.clone()).unwrap()).is_err());
    for (path, value) in [
        ("/applicationOwnership/enabledBy", json!("other")),
        ("/applicationOwnership/enabledBy", Value::Null),
        (
            "/applicationOwnership/applicationIdField",
            json!("reviewApplicationObjectId"),
        ),
        ("/configuration/groups/0/fields/0/default", json!(true)),
        (
            "/configuration/groups/0/fields/1/environmentVariable",
            json!("AZD_PIM_REVOCATION_APPLICATION_OBJECT_ID"),
        ),
        (
            "/configuration/groups/0/fields/2/environmentVariable",
            json!("AZD_GUI_APPROVED_APPLICATION_CLIENT_ID"),
        ),
        ("/connections/0/scopes", json!(["User.Read"])),
        (
            "/connections/0/scopes",
            json!(["Application.Read.All", "Directory.Read.All"]),
        ),
        ("/connections/0/condition/equals", json!(false)),
    ] {
        let mut v = raw.clone();
        *v["manifest"].pointer_mut(path).unwrap() = value;
        assert!(parsed(v).is_err(), "{path}");
    }
    let (w, _, _) = setup();
    let state = &w.fixture.state;
    let project = state
        .database
        .project_by_path(&w.fixture.project)
        .unwrap()
        .unwrap();
    let source = review_profile::fixture();
    state
        .reviewed_contracts
        .lock()
        .unwrap()
        .insert(source.digest.clone(), source.clone());
    assert!(crate::resolve_effective_requirements(
        state,
        Some(source.digest.clone()),
        None,
        "dev".into(),
        Some([(review_profile::SWITCH.into(), "true".into())].into()),
        None
    )
    .is_err());
    for field in ["repository", "reason", "trusted"] {
        let mut entry = source.entry.clone();
        match field {
            "repository" => entry.repository = "https://github.com/example/non-pim".into(),
            "reason" => entry.manifest.as_mut().unwrap().connections[0]
                .reason
                .push('!'),
            _ => entry.trusted = false,
        }
        let changed = ProjectTemplateSnapshot::new(entry).unwrap();
        state
            .database
            .save_project_template(&project, &changed)
            .unwrap();
        assert!(requirements(&w).is_err());
        assert!(registered_target(&state.database, &project.path, "dev").is_err());
    }
    let mut downgrade = selector_contract().entry;
    downgrade.commit = source.entry.commit.clone();
    assert!(review_profile::catalog(&ProjectTemplateSnapshot::new(downgrade).unwrap()).is_err());
    // Existing non-typed contracts still use their original requirements.
    let legacy = selector_contract();
    assert!(!review_profile::applies(&legacy));
    assert!(review_profile::catalog(&legacy).is_ok());
}

pub(crate) async fn exercise_typed(
    start: impl AsyncFn(GraphBinding, crate::requirements::RequirementSnapshot) -> GraphSessions,
    reads: impl Fn() -> usize,
) {
    let (mut w, file, env) = setup();
    let initial = binding(&w).unwrap();
    assert_eq!(initial.scopes, ["Application.Read.All", "User.Read"]);
    assert_eq!(initial.purpose, None);
    assert_eq!(
        initial.probe_uri,
        "https://graph.microsoft.com/v1.0/me?$select=id"
    );
    w.fixture.state.graph_sessions = start(initial.clone(), requirements(&w).unwrap()).await;
    let off = env.replace(ENABLED, "AZD_GUI_PIM_REVIEW_ENABLED=false\n");
    let base_reads = reads();
    let select = async |w: &Wizard| {
        w.select(
            &w.fixture.state.graph_sessions,
            Some(w.id.clone()),
            unexpected,
        )
        .await
    };
    for bad in [
        env.replace(ENABLED, ""),
        off.clone(),
        env.replace("=true", "=TRUE"),
        env.replace("=true", "=1"),
        format!("{env}{ENABLED}"),
        env.replace(OBJECT, ""),
        env.replace(APPLICATION, ""),
        env.replace(OBJECT, "bad"),
        env.replace(APPLICATION, &Uuid::nil().to_string()),
        env.replace(APPLICATION, OBJECT),
        format!("{env}AZD_PIM_REVOCATION_APPLICATION_CLIENT_ID={OTHER}\n"),
        format!("{env}AZD_PIM_REVOCATION_APPLICATION_OBJECT_ID={OTHER}\n"),
    ] {
        fs::write(&file, &bad).unwrap();
        assert!(binding(&w).is_err());
        let state = &w.fixture.state;
        assert!(state
            .application_reviews
            .context(&state.database, &w.fixture.project, "dev")
            .is_err());
        w.queue("ok");
        assert!(select(&w).await.is_err());
        assert_eq!(w.replies.lock().unwrap().len(), 4);
        assert_eq!(reads(), base_reads);
    }
    fs::write(&file, env.replace(APPLICATION, OTHER)).unwrap();
    assert_ne!(binding(&w).unwrap(), initial);
    assert!(select(&w).await.is_err());
    assert_eq!(w.replies.lock().unwrap().len(), 4);
    assert_eq!(reads(), base_reads);
    // A correctly rebound session must still reject a Graph object whose
    // returned appId differs from the independently saved client ID.
    w.fixture.state.graph_sessions.invalidate();
    w.fixture.state.graph_sessions = start(binding(&w).unwrap(), requirements(&w).unwrap()).await;
    w.queue("ok");
    assert!(select(&w).await.is_err());
    assert_eq!(reads(), base_reads + 1);
    w.empty();
    let base_reads = reads();
    let checkpoint = file.with_file_name("azd-pim-state.json");
    fs::write(&file, &env).unwrap();
    let conflicting = json!({"schemaVersion":"1.1","tenantId":TENANT,"optionalResources":{"sessionRevocation":{"application":{"objectId":OTHER,"clientId":APPLICATION,"ownershipSource":"explicitAdoption","configurationState":"configured","identifierUri":format!("api://{WORKFLOW_HOST}/{APPLICATION}")}}}});
    fs::write(&checkpoint, conflicting.to_string()).unwrap();
    fs::set_permissions(&checkpoint, fs::Permissions::from_mode(0o600)).unwrap();
    w.queue("ok");
    assert!(binding(&w).is_err());
    assert!(select(&w).await.is_err());
    assert_eq!(w.replies.lock().unwrap().len(), 4);
    assert_eq!(reads(), base_reads);
    fs::remove_file(&checkpoint).unwrap();
    eprintln!("Verified worker refused disabled, malformed, conflicting and stale targets before ARM or application reads. Rebound worker rejected mismatched appId.");
    w.fixture.state.graph_sessions.invalidate();
    w.fixture.state.graph_sessions = start(binding(&w).unwrap(), requirements(&w).unwrap()).await;
    let sessions = &w.fixture.state.graph_sessions;
    w.queue("principal");
    assert!(select(&w).await.is_err());
    assert_eq!(reads(), base_reads);
    w.queue("ok");
    assert!(w
        .select(sessions, Some(w.id.clone()), |_| {
            fs::write(&file, &off).unwrap();
            w.queue("ok");
            true
        })
        .await
        .is_err());
    assert_eq!(reads(), base_reads + 1);
    assert_eq!(w.replies.lock().unwrap().len(), 4);
    w.empty();
    sessions.invalidate();
    for mode in ["pending", "held", "recovery", "arm-final", "success"] {
        // Independent host sessions get independent exclusive configurations.
        // An earlier prior may still be held for journal inspection.
        w.replies = admission::Replies::admitted();
        fs::write(&file, &env).unwrap();
        w.fixture.state.graph_sessions =
            start(binding(&w).unwrap(), requirements(&w).unwrap()).await;
        let state = &w.fixture.state;
        let path = &w.fixture.project;
        w.queue("ok");
        assert!(w
            .select(&state.graph_sessions, Some(w.id.clone()), |_| {
                w.queue("ok");
                true
            })
            .await
            .unwrap());
        let request = w.fixture.request();
        if mode == "recovery" {
            let target = registered_target(&state.database, path, "dev").unwrap();
            let op = Uuid::new_v4();
            assert!(state
                .database
                .begin_adoption(
                    &target.adoption_binding(path),
                    None,
                    &op.to_string(),
                    "absent",
                    &"a".repeat(64)
                )
                .unwrap());
            fs::write(&file, &off).unwrap();
            assert!(state
                .application_reviews
                .context(&state.database, path, "dev")
                .is_err());
            let before = reads();
            for changed in [
                off.replace(PRINCIPAL, OTHER),
                off.replace(APPLICATION, OTHER),
                off.replace("rg-fixture", "rg-new"),
                off.replace("dev-prior", "dev-new") + "UNRELATED=changed\n",
            ] {
                fs::write(&file, changed).unwrap();
                assert!(adoption::inspect_pending_application(state, path).is_none());
            }
            fs::write(&file, &off).unwrap();
            let pending = w.durable();
            adoption::tests::host_recovery(state, path, op, || assert_eq!(w.durable(), pending))
                .await;
            assert_eq!(reads(), before);
            assert!(binding(&w).is_err());
            w.empty();
        } else {
            w.queue("ok");
            let Verification::Verified {
                verification_digest,
                ..
            } = verify_registered(state, &request).await.unwrap()
            else {
                panic!("expected verification")
            };
            if mode == "pending" {
                let before = reads();
                fs::write(&file, env.replace(APPLICATION, OTHER)).unwrap();
                assert!(confirm_and_hold(state, &request, &verification_digest)
                    .await
                    .is_err());
                assert_eq!(reads(), before);
                assert!(state
                    .application_reviews
                    .0
                    .lock()
                    .unwrap()
                    .pending
                    .is_none());
            } else {
                w.queue("ok");
                let receipt = confirm_and_hold(state, &request, &verification_digest)
                    .await
                    .unwrap();
                let digest = receipt["receiptDigest"].as_str().unwrap();
                if mode == "held" {
                    fs::write(&file, &off).unwrap();
                    assert!(state
                        .application_reviews
                        .context(&state.database, path, "dev")
                        .is_err());
                    assert!(state.application_reviews.0.lock().unwrap().held.is_none());
                    fs::write(&file, &env).unwrap();
                    assert!(verify_registered(state, &request).await.is_err());
                    w.empty();
                } else if mode == "arm-final" {
                    let held = state
                        .application_reviews
                        .0
                        .lock()
                        .unwrap()
                        .held
                        .take()
                        .unwrap();
                    w.queue("ok");
                    assert!(
                        adoption::tests::exercise(
                            mode,
                            state,
                            &state.graph_sessions,
                            held,
                            &request,
                            &w.fixture._root.path().join("test.sqlite"),
                            || w.queue("ok")
                        )
                        .await
                    );
                    assert!(!checkpoint.exists());
                } else {
                    w.queue("ok");
                    adoption::tests::host_action(
                        state,
                        &request,
                        digest,
                        &w.fixture._root.path().join("test.sqlite"),
                        Some(true),
                        || w.queue("ok"),
                    )
                    .await;
                    assert_eq!(fs::read_to_string(&file).unwrap(), env);
                }
            }
        }
        state.graph_sessions.invalidate();
        eprintln!("typed review {mode} passed");
    }
}

// Poll exactly once. The fake ARM response yields once and the worker
// transport can be held independently. No sleeps or scheduler races.
async fn suspended<F: std::future::Future>(mut f: std::pin::Pin<&mut F>) {
    std::future::poll_fn(|cx| {
        assert!(f.as_mut().poll(cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await
}

pub(crate) async fn dispatch_case(
    case: &str,
    start: impl AsyncFn(
        GraphBinding,
        crate::requirements::RequirementSnapshot,
    ) -> Arc<crate::graph_session::GraphWorker>,
    counts: impl Fn() -> (usize, usize),
) {
    let (mut w, file, env) = setup();
    let state = &w.fixture.state;
    let path = &w.fixture.project;
    let sessions = &state.graph_sessions;
    let env = if case.starts_with("legacy") {
        // Open a saved, registered review project. The original profile
        // revision remains distinct from the measured local writer.
        let db = &state.database;
        let source = ProjectTemplateSnapshot::new(
            crate::catalog::entry_by_id(review_profile::PRODUCTION_PROFILE).unwrap(),
        )
        .unwrap();
        let mut project = db.project_by_path(path).unwrap().unwrap();
        project.template_id = Some(source.entry.id.clone());
        project.revision = Some(source.entry.commit.clone());
        db.upsert_project(&project).unwrap();
        db.save_project_template(&project, &source).unwrap();
        let legacy = env.replace(
            "AZD_GUI_PIM_REVIEW_APPLICATION_",
            "AZD_PIM_REVOCATION_APPLICATION_",
        );
        fs::write(&file, &legacy).unwrap();
        assert_eq!(
            adoption::legacy::context(state, path, "dev").unwrap()["state"],
            "unsupported"
        );
        adoption::legacy::writer::fixture(path);
        let common = Path::new(path).join("scripts/AzdPim.Common.psm1");
        let guard = fs::read(&common).unwrap();
        fs::write(&common, b"old standalone writer").unwrap();
        assert_eq!(
            adoption::legacy::context(state, path, "dev").unwrap()["state"],
            "unsupported"
        );
        assert_eq!(adoption::legacy::attempts(path), 0);
        fs::write(common, guard).unwrap();
        let local = adoption::legacy::context(state, path, "dev").unwrap();
        assert_eq!(local["state"], "eligible");
        assert_eq!(local["available"], false);
        assert_eq!(local["target"]["reviewSignInVerified"], false);
        assert!(registered_target(&state.database, path, "dev").is_err());
        assert_eq!(counts(), (0, 0));
        legacy
    } else {
        env
    };
    let request = binding(&w).unwrap();
    let worker = start(request.clone(), requirements(&w).unwrap()).await;
    let ticket = sessions.begin(&request).unwrap();
    sessions.install(ticket, worker.clone()).await.unwrap();
    let drift = || fs::write(file.with_file_name("azd-pim-state.json"), b"{}").unwrap();
    let off = env.replace(ENABLED, "AZD_GUI_PIM_REVIEW_ENABLED=false\n");
    if case.starts_with("legacy") {
        let selection = crate::requirements::RequirementSelection {
            project_path: Some(path.clone()),
            environment: "dev".into(),
            reviewed_contract_digest: None,
            environment_values: None,
            target: None,
        };
        assert!(crate::complete_graph_sign_in(
            state,
            ticket,
            &worker,
            &selection,
            &request.requirements_digest
        )
        .await
        .unwrap()
        .is_none());
        let local = adoption::legacy::context(state, path, "dev").unwrap();
        assert_eq!(local["target"]["reviewSignInVerified"], true);
        let request = ReviewRequest {
            project_path: path.clone(),
            environment: "dev".into(),
            context_digest: local["target"]["contextDigest"].as_str().unwrap().into(),
        };
        let checkpoint = file.with_file_name("azd-pim-state.json");
        if case == "legacy-refusals" {
            for fault in [
                "missing",
                "principal",
                "decline",
                "concurrent",
                "writer",
                "stale",
                "override",
            ] {
                let local = adoption::legacy::context(state, path, "dev").unwrap();
                let input = ReviewRequest {
                    project_path: path.clone(),
                    environment: "dev".into(),
                    context_digest: local["target"]["contextDigest"].as_str().unwrap().into(),
                };
                w.queue(if matches!(fault, "missing" | "principal") {
                    fault
                } else {
                    "ok"
                });
                let result = admission::legacy::run(
                    state,
                    &input,
                    async || Some(w.id.clone()),
                    async |_| {
                        match fault {
                            "decline" => return false,
                            "concurrent" => {
                                fs::write(&checkpoint, b"competing checkpoint").unwrap()
                            }
                            "writer" => fs::write(
                                Path::new(path).join("scripts/AzdPim.Common.psm1"),
                                b"changed",
                            )
                            .unwrap(),
                            "stale" => state.application_reviews.invalidate(),
                            "override" => {
                                fs::write(&file, format!("{env}AZD_PIM_STATE_PATH=elsewhere\n"))
                                    .unwrap()
                            }
                            _ => panic!("unexpected confirmation"),
                        }
                        true
                    },
                    adoption::Provision::migration_fixture(),
                    w.replies.clone(),
                )
                .await;
                if fault == "decline" {
                    assert_eq!(result.unwrap(), json!({"outcome":"declined"}));
                } else {
                    assert!(result.is_err(), "{fault}");
                }
                if fault == "concurrent" {
                    assert_eq!(fs::read(&checkpoint).unwrap(), b"competing checkpoint");
                    fs::remove_file(&checkpoint).unwrap();
                }
                if fault == "writer" {
                    let src =
                        PathBuf::from(std::env::var_os("AZD_GUI_TEST_LEGACY_PIN_DIR").unwrap());
                    fs::copy(
                        src.join("AzdPim.Common.psm1"),
                        Path::new(path).join("scripts/AzdPim.Common.psm1"),
                    )
                    .unwrap();
                }
                assert!(!checkpoint.exists());
                assert_eq!(adoption::legacy::attempts(path), 0);
            }
            return;
        }
        let mut confirmations = 0;
        w.queue("ok");
        let result = admission::legacy::run(
            state,
            &request,
            async || Some(w.id.clone()),
            async |message: String| {
                assert!(
                    message.contains(OBJECT)
                        && message.contains(APPLICATION)
                        && message.contains(TENANT)
                        && message.contains(WORKFLOW_HOST)
                        && message.contains(PRINCIPAL)
                );
                assert_eq!(counts(), (1, 1));
                assert_eq!(adoption::legacy::attempts(path), 0);
                assert!(!checkpoint.exists());
                confirmations += 1;
                w.queue("ok");
                true
            },
            adoption::Provision::migration_fixture(),
            w.replies.clone(),
        )
        .await
        .unwrap();
        assert_eq!(confirmations, 1);
        assert_eq!(adoption::legacy::attempts(path), 1);
        assert_eq!(counts(), (1, 2));
        assert!(w.replies.lock().unwrap().is_empty());
        assert_eq!(result["outcome"], "ownershipRecorded");
        assert_eq!(
            result["historicalReceipt"]["ownershipSource"],
            "verifiedLegacyMigration"
        );
        assert_eq!(result["historicalReceipt"]["applicationId"], APPLICATION);
        for private in [
            "stateSha256",
            "operatorAccount",
            "projectRoot",
            "selectionRevision",
            "expectedStateSha256",
        ] {
            assert!(!result.to_string().contains(private));
        }
        let bytes = fs::read(&checkpoint).unwrap();
        let record: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(record["tenantId"], TENANT);
        assert_eq!(
            record["optionalResources"]["sessionRevocation"]["application"]["ownershipSource"],
            "legacyEnvironmentValidated"
        );
        assert_eq!(
            fs::metadata(&checkpoint).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), env);
        assert_eq!(
            adoption::legacy::context(state, path, "dev").unwrap()["state"],
            "complete"
        );
        assert!(admission::legacy::run(
            state,
            &request,
            async || panic!(),
            async |_| panic!(),
            adoption::Provision::migration_fixture(),
            w.replies.clone()
        )
        .await
        .is_err());
        assert_eq!(adoption::legacy::attempts(path), 1);
        assert_eq!(fs::read(&checkpoint).unwrap(), bytes);
        reopen_migration(&w, &env, &file, &checkpoint, &bytes, &result);
        assert_eq!(counts(), (1, 2));
        eprintln!("legacy PIM confirmed once, 2 exact Graph reads, 2 scoped ARM sequences, one isolated invocation, canonical 0600 checkpoint, replay refused");
        return;
    }
    if matches!(case, "status" | "pilot") {
        let legacy = Wizard::new();
        let ordinary = saved_review_context(&legacy.fixture.state, &legacy.fixture.project, "dev")
            .await
            .unwrap();
        assert!(serde_json::to_value(ordinary)
            .unwrap()
            .get("reviewSignInVerified")
            .is_none());
        let status = async || {
            saved_review_context(state, path, "dev")
                .await
                .map(|c| serde_json::to_value(c).unwrap())
        };
        let before = status().await.unwrap();
        assert_eq!(before["reviewSignInVerified"], false);
        assert_eq!(counts(), (0, 0));
        let selected = crate::requirements::RequirementSelection {
            project_path: Some(path.clone()),
            environment: "dev".into(),
            reviewed_contract_digest: None,
            environment_values: None,
            target: None,
        };
        // Run the production sign-in completion path with the offline adapter.
        let complete = async |ticket, worker: &Arc<crate::graph_session::GraphWorker>| {
            crate::complete_graph_sign_in(
                state,
                ticket,
                worker,
                &selected,
                &request.requirements_digest,
            )
            .await
        };
        assert!(complete(ticket, &worker).await.unwrap().is_none());
        assert_eq!(counts(), (1, 0));
        let mut expected = before.clone();
        expected["reviewSignInVerified"] = json!(true);
        assert_eq!(status().await.unwrap(), expected);
        #[cfg(target_arch = "x86_64")]
        if case == "pilot" {
            let before = w.durable();
            let blocked = async |input: ReviewRequest, issuer| {
                assert!(admission::select_pilot(
                    state,
                    &input,
                    async || panic!("inadmissible picker"),
                    async |_| panic!("inadmissible confirmation"),
                    issuer
                )
                .await
                .is_err());
            };
            let mut forged = json!({"projectPath":path,"environment":"dev","contextDigest":expected["contextDigest"]});
            forged["deploymentId"] = json!(w.id);
            assert!(serde_json::from_value::<ReviewRequest>(forged).is_err());
            let stale = w.fixture.request();
            blocked(w.fixture.request(), Default::default()).await;
            assert_eq!(w.fixture.request().context_digest, stale.context_digest);
            let cancelled = admission::select_pilot(
                state,
                &w.fixture.request(),
                async || None,
                async |_| panic!("cancelled"),
                w.replies.clone(),
            )
            .await
            .unwrap();
            assert_eq!(cancelled, json!({"state":"cancelled"}));
            blocked(stale, w.replies.clone()).await;
            assert_eq!(counts(), (1, 0));
            let pick = async |accept: bool| {
                let input = w.fixture.request();
                w.queue("ok");
                admission::select_pilot(
                    state,
                    &input,
                    async || Some(w.id.clone()),
                    async |message: String| {
                        assert!(
                            message.contains(&w.id.to_ascii_lowercase())
                                && message.contains(APPLICATION)
                        );
                        if accept {
                            w.queue("ok");
                        }
                        accept
                    },
                    w.replies.clone(),
                )
                .await
                .unwrap()
            };
            assert_eq!(pick(false).await, json!({"state":"cancelled"}));
            assert_eq!(counts(), (1, 1));
            w.empty();
            assert_eq!(before, w.durable());
            let old = w.fixture.request();
            let selected = pick(true).await;
            let fresh = status().await.unwrap();
            assert_eq!(fresh["reviewSignInVerified"], true);
            assert_ne!(fresh["contextDigest"], old.context_digest);
            assert_eq!(
                selected,
                json!({"state":"selected","contextDigest":fresh["contextDigest"]})
            );
            let input: ReviewRequest = serde_json::from_value(json!({
                "projectPath":path,"environment":"dev","contextDigest":selected["contextDigest"]
            }))
            .unwrap();
            w.queue("ok");
            let Verification::Verified {
                verification_digest,
                ..
            } = verify_registered(state, &input).await.unwrap()
            else {
                panic!("expected verified application")
            };
            w.queue("ok");
            let public = confirm_and_hold(state, &input, &verification_digest)
                .await
                .unwrap();
            assert_eq!(public["kind"], "ownershipReviewDecision");
            let prior = state
                .application_reviews
                .0
                .lock()
                .unwrap()
                .prior
                .clone()
                .unwrap();
            let mut unrelated = w.fixture.request();
            unrelated.project_path.push_str("/unregistered");
            let mut malformed = w.fixture.request();
            malformed.environment = "..".into();
            let mut bad_digest = w.fixture.request();
            bad_digest.context_digest.clear();
            for invalid in [unrelated, malformed, bad_digest, old] {
                blocked(invalid, admission::Replies::admitted()).await;
                assert_eq!(w.fixture.request().context_digest, input.context_digest);
                let reviews = state.application_reviews.0.try_lock().unwrap();
                assert!(reviews.held.is_some() && reviews.selecting.is_none());
                assert!(Arc::ptr_eq(reviews.prior.as_ref().unwrap(), &prior));
            }
            assert_eq!(counts(), (1, 4));
            assert!(w.replies.lock().unwrap().is_empty());
            assert_eq!(before, w.durable());
            let target = registered_target(&state.database, path, "dev").unwrap();
            admission::rejected_install(prior, target, || worker.cancel());
            assert_eq!(status().await.unwrap()["reviewSignInVerified"], false);
            assert!(!matches!(
                verify_registered(state, &input).await,
                Ok(Verification::Verified { .. })
            ));
            blocked(w.fixture.request(), admission::Replies::admitted()).await;
            assert_eq!(counts(), (1, 4));
            w.empty();
            assert_eq!(before, w.durable());
            let disabled = w.fixture.request();
            fs::write(&file, &off).unwrap();
            blocked(disabled, admission::Replies::admitted()).await;
            assert!(status().await.is_err());
            assert_eq!(counts(), (1, 4));
            worker.close().await;
            return;
        }
        let mut generic:crate::models::ConnectionStatus=serde_json::from_value(json!({
            "id":"graphPowerShell","name":"Graph","required":true,"reason":"generic","state":"disconnected"
        })).unwrap();
        let disconnected = serde_json::to_value(&generic).unwrap();
        crate::refresh_graph_connection(state, None, std::slice::from_mut(&mut generic))
            .await
            .unwrap();
        assert_eq!(serde_json::to_value(&generic).unwrap(), disconnected);
        assert!(sessions
            .verified_binding(None, || Ok(()))
            .await
            .unwrap()
            .is_none());
        assert_eq!(status().await.unwrap(), expected);
        assert!(saved_review_context(state, path, "other").await.is_err());
        let (other, _, _) = setup();
        assert!(!sessions.review_sign_in_verified(&requirements(&other).unwrap()));
        assert_eq!(counts(), (1, 0));
        worker.cancel();
        assert_eq!(status().await.unwrap(), before);
        let next = start(request.clone(), requirements(&w).unwrap()).await;
        let new_ticket = sessions.begin(&request).unwrap();
        assert_eq!(status().await.unwrap(), before);
        sessions.install(new_ticket, next.clone()).await.unwrap();
        assert!(sessions
            .finish_sign_in(ticket, &worker, &requirements(&w).unwrap())
            .is_err());
        assert_eq!(status().await.unwrap(), before);
        assert!(complete(new_ticket, &next).await.unwrap().is_none());
        assert_eq!(status().await.unwrap(), expected);
        state.database.note_project_environment_edit(path).unwrap();
        let changed = status().await.unwrap();
        assert_ne!(changed["contextDigest"], expected["contextDigest"]);
        assert_eq!(changed["reviewSignInVerified"], false);
        fs::write(&file, env.replace(APPLICATION, OTHER)).unwrap();
        assert_eq!(status().await.unwrap()["reviewSignInVerified"], false);
        fs::write(&file, &off).unwrap();
        assert!(status().await.is_err());
        fs::write(&file, &env).unwrap();
        drift();
        assert!(status().await.is_err());
        assert_eq!(counts(), (2, 0));
        eprintln!("Two scoped sign-ins, two initial probes, zero extra probes or application reads. Generic row unchanged.");
        w.empty();
        next.close().await;
        worker.close().await;
        return;
    }
    let baseline = counts();
    assert_eq!(baseline, (1, 0));
    match case {
        "modal-picker" | "modal-confirm" | "modal-picker-saved" | "modal-confirm-saved" => {
            use std::future::{poll_fn, Future};
            use std::sync::atomic::{AtomicBool, Ordering};
            use std::sync::Arc;
            use std::task::{Context, Wake, Waker};
            use tokio::sync::oneshot;

            struct SelectionWake {
                notified: Arc<AtomicBool>,
                executor: Waker,
            }

            impl Wake for SelectionWake {
                fn wake(self: Arc<Self>) {
                    self.notified.store(true, Ordering::Relaxed);
                    self.executor.wake_by_ref();
                }
            }

            let confirming = case.starts_with("modal-confirm");
            let binding = registered_target(&state.database, path, "dev")
                .unwrap()
                .adoption_binding(path);
            let faults = if case.ends_with("-saved") {
                &["saved"][..]
            } else {
                &["ticket", "worker"][..]
            };
            for (index, &fault) in faults.iter().enumerate() {
                let before = w.durable();
                w.queue("ok");
                let (input, picker) = oneshot::channel();
                let (accept, answer) = oneshot::channel();
                let (opened, ready) = oneshot::channel();
                let opened = std::cell::Cell::new(Some(opened));
                let mut command = Box::pin(admission::choose_registered(
                    state,
                    path,
                    async || {
                        if confirming {
                            return Some(w.id.clone());
                        }
                        opened.take().unwrap().send(()).unwrap();
                        picker.await.ok()
                    },
                    async |_| {
                        assert!(confirming);
                        opened.take().unwrap().send(()).unwrap();
                        answer.await.unwrap_or(false)
                    },
                    w.replies.clone(),
                ));
                let notified = Arc::new(AtomicBool::new(false));
                {
                    let command_with_wake_probe = poll_fn(|cx| {
                        let waker = Waker::from(Arc::new(SelectionWake {
                            notified: Arc::clone(&notified),
                            executor: cx.waker().clone(),
                        }));
                        command.as_mut().poll(&mut Context::from_waker(&waker))
                    });
                    tokio::pin!(command_with_wake_probe);
                    tokio::select! {
                        biased;
                        _ = &mut command_with_wake_probe => {
                            panic!("{case} {fault} did not wait for input")
                        }
                        result = ready => result.unwrap(),
                    }
                }
                assert!(state.environment_writes.try_lock().is_err());
                assert!(state.operations.begin_preparation().is_err());
                let reads = (1, if confirming { index + 1 } else { 0 });
                assert_eq!(counts(), reads);
                tokio::time::pause();
                notified.store(false, Ordering::Relaxed);
                match fault {
                    "ticket" => state.application_reviews.invalidate(),
                    "saved" => {
                        fs::write(&file, &off).unwrap();
                        tokio::time::advance(Duration::from_secs(2)).await;
                    }
                    _ => worker.cancel(),
                }
                if fault != "saved" {
                    // Check before polling again. A lost wake can still return
                    // an error if the test polls the revoked future directly.
                    assert!(
                        notified.load(Ordering::Relaxed),
                        "{case} {fault} did not wake the pending selector"
                    );
                }
                // No UI response or further clock advance. Receiver closure
                // requests dismissal on the GTK context.
                tokio::select! {
                    biased;
                    result = &mut command => assert!(result.is_err()),
                    _ = tokio::task::yield_now() => panic!("still waiting after {fault}"),
                }
                tokio::time::resume();
                assert!(input.send(w.id.clone()).is_err());
                assert!(accept.send(true).is_err());
                assert!(state.environment_writes.try_lock().is_ok());
                assert!(state.operations.begin_preparation().is_ok());
                assert_eq!(counts(), reads);
                assert_eq!(
                    w.replies.lock().unwrap().len(),
                    if confirming { 0 } else { 4 }
                );
                w.empty();
                if fault == "saved" {
                    fs::write(&file, &env).unwrap();
                }
                assert_eq!(before, w.durable());
                assert!(state.database.adoption_status(&binding).unwrap().is_none());
                assert!(!file.with_file_name("azd-pim-state.json").exists());
            }
        }
        "arm-lease" | "arm-foreign-worker" => {
            let before = w.durable();
            let faults = if case == "arm-foreign-worker" {
                &["wrong-user"][..]
            } else {
                &[
                    "missing",
                    "runtime",
                    "ambient",
                    "busy",
                    "expired",
                    "cloud",
                    "tenant",
                    "subscription",
                    "servicePrincipal",
                    "account",
                    "same-name",
                ][..]
            };
            for fault in faults {
                w.replies = admission::Replies::admitted();
                match *fault {
                    "missing" => w.replies = Default::default(),
                    "wrong-user" => (),
                    _ => w.replies.change(fault),
                }
                w.queue("ok");
                assert!(admission::select(
                    state,
                    sessions,
                    path,
                    "dev",
                    || panic!("unauthorized picker: {fault}"),
                    unexpected,
                    w.replies.clone()
                )
                .await
                .is_err());
                assert_eq!(w.replies.lock().unwrap().len(), 4);
                assert_eq!(counts(), baseline);
                assert_eq!(w.durable(), before);
                w.empty();
            }
            if case == "arm-lease" {
                for (sent, fault) in ["config", "runtime", "busy", "expired"]
                    .into_iter()
                    .enumerate()
                {
                    w.replies = admission::Replies::admitted();
                    w.queue("ok");
                    let mut select =
                        std::pin::pin!(w.select(sessions, Some(w.id.clone()), unexpected));
                    for _ in 0..=sent {
                        suspended(select.as_mut()).await;
                    }
                    w.replies.change(fault);
                    assert!(select.await.is_err());
                    assert_eq!(w.replies.lock().unwrap().len(), 3 - sent);
                    assert_eq!(counts(), baseline);
                    assert_eq!(w.durable(), before);
                    w.empty();
                }
                w.replies = admission::Replies::admitted();
                w.queue("ok");
                assert!(w
                    .select(sessions, Some(w.id.clone()), |_| {
                        w.queue("ok");
                        w.replies.change("same-name");
                        true
                    })
                    .await
                    .is_err());
                assert_eq!(counts(), (1, 1));
                assert_eq!(w.replies.lock().unwrap().len(), 4);
                assert_eq!(w.durable(), before);
                w.empty();

                // A retained prior still owns its private configuration.
                w.replies = admission::Replies::admitted();
                w.queue("ok");
                assert!(w
                    .select(sessions, Some(w.id.clone()), |_| {
                        w.queue("ok");
                        true
                    })
                    .await
                    .unwrap());
                let observed = counts();
                w.queue("ok");
                assert!(admission::select(
                    state,
                    sessions,
                    path,
                    "dev",
                    || panic!("configuration reused"),
                    unexpected,
                    w.replies.clone()
                )
                .await
                .is_err());
                assert_eq!(w.replies.lock().unwrap().len(), 4);
                let prior = state
                    .application_reviews
                    .0
                    .lock()
                    .unwrap()
                    .prior
                    .clone()
                    .unwrap();
                let target = registered_target(&state.database, path, "dev").unwrap();
                admission::rejected_install(prior, target, || w.replies.change("config"));
                assert_eq!(counts(), observed);
                assert_eq!(w.durable(), before);

                // Exercise the lease itself, independently of the wizard's
                // outer currentness check. Revoke after dispatching the last
                // request and before its response can cross the boundary.
                w.replies = admission::Replies::admitted();
                w.queue("ok");
                let project = state.database.project_by_path(path).unwrap().unwrap();
                let source = state
                    .database
                    .project_template_exact(path)
                    .unwrap()
                    .unwrap();
                let context = crate::operation_evidence_context(&project, &source, "dev");
                let worker = sessions
                    .application_worker(&requirements(&w).unwrap())
                    .unwrap();
                let prior = crate::command_runner::PriorTarget::capture(
                    &state.database,
                    path,
                    context,
                    &worker,
                    w.replies.clone(),
                )
                .unwrap();
                let mut read = std::pin::pin!(prior.read(&state.database, &w.id, || true));
                for remaining in (0..4).rev() {
                    suspended(read.as_mut()).await;
                    assert_eq!(w.replies.lock().unwrap().len(), remaining);
                }
                sessions.dispose().await;
                assert!(read.await.is_err());
                assert_eq!(counts(), observed);
                assert_eq!(w.durable(), before);
            }
        }
        "refresh" => {
            for bad in [
                env.clone(),
                off,
                env.replace(ENABLED, ""),
                env.replace("=true", "=invalid"),
                env.replace(APPLICATION, OTHER),
            ] {
                fs::write(&file, bad).unwrap();
                crate::refresh_graph_connection(state, None, &mut [])
                    .await
                    .unwrap();
                assert!(sessions.probe(&request).await.is_err());
                assert_eq!(
                    counts(),
                    baseline,
                    "generic refresh probed a saved-review worker"
                );
            }
        }
        "probe" => {
            let held = worker.block_transport().await;
            let selection = crate::requirements::RequirementSelection {
                project_path: Some(path.clone()),
                reviewed_contract_digest: None,
                environment: "dev".into(),
                environment_values: None,
                target: None,
            };
            let mut probe =
                std::pin::pin!(sessions.probe_selected(ticket, &worker, state, &selection));
            suspended(probe.as_mut()).await;
            fs::write(&file, &off).unwrap();
            drop(held);
            assert!(probe.await.is_err());
            assert_eq!(counts(), baseline);
        }
        "arm" | "checkpoint" | "replacement" => {
            let remaining = match case {
                "arm" => 3,
                "checkpoint" => 2,
                _ => 1,
            };
            w.queue("ok");
            let mut select = std::pin::pin!(w.select(sessions, Some(w.id.clone()), unexpected));
            for _ in remaining..4 {
                suspended(select.as_mut()).await;
            }
            assert_eq!(w.replies.lock().unwrap().len(), remaining);
            let mut replacement = None;
            match case {
                "arm" => state.application_reviews.invalidate(),
                "checkpoint" => drift(),
                _ => {
                    let next = start(request, requirements(&w).unwrap()).await;
                    sessions.replace(next.clone()).await.unwrap();
                    replacement = Some(next);
                }
            }
            let before = counts();
            assert_eq!(before, (if replacement.is_some() { 2 } else { 1 }, 0));
            assert!(select.await.is_err());
            assert_eq!(
                w.replies.lock().unwrap().len(),
                remaining,
                "ARM after {case}"
            );
            assert_eq!(counts(), before);
            if let Some(next) = replacement {
                next.close().await;
            }
        }
        "transport" | "queued-ticket" | "queued-checkpoint" => {
            let held = worker.block_transport().await;
            w.queue("ok");
            let mut select = std::pin::pin!(w.select(sessions, Some(w.id.clone()), unexpected));
            for remaining in (0..4).rev() {
                suspended(select.as_mut()).await;
                assert_eq!(w.replies.lock().unwrap().len(), remaining);
            }
            suspended(select.as_mut()).await;
            match case {
                "queued-ticket" => state.application_reviews.invalidate(),
                "queued-checkpoint" => drift(),
                _ => fs::write(&file, &off).unwrap(),
            }
            drop(held);
            assert!(select.await.is_err());
            assert_eq!(counts(), baseline, "application read after {case}");
        }
        "verify" | "confirm" => {
            w.queue("ok");
            assert!(w
                .select(sessions, Some(w.id.clone()), |_| {
                    w.queue("ok");
                    true
                })
                .await
                .unwrap());
            let request = w.fixture.request();
            let digest = if case == "confirm" {
                w.queue("ok");
                let Verification::Verified {
                    verification_digest,
                    ..
                } = verify_registered(state, &request).await.unwrap()
                else {
                    panic!("expected verification")
                };
                Some(verification_digest)
            } else {
                None
            };
            let before = counts();
            w.queue("ok");
            let mut read = std::pin::pin!(async {
                if let Some(digest) = digest {
                    assert!(confirm_and_hold(state, &request, &digest).await.is_err());
                } else {
                    assert!(matches!(
                        verify_registered(state, &request).await,
                        Ok(Verification::Unknown { .. }) | Err(_)
                    ));
                }
            });
            suspended(read.as_mut()).await;
            assert_eq!(w.replies.lock().unwrap().len(), 3);
            state.application_reviews.invalidate();
            read.await;
            assert_eq!(
                w.replies.lock().unwrap().len(),
                3,
                "ARM after {case} invalidation"
            );
            assert_eq!(counts(), before);
        }
        "save" => {
            assert!(sessions
                .finish_sign_in(ticket, &worker, &requirements(&w).unwrap())
                .unwrap()
                .is_none());
            assert_eq!(
                saved_review_context(state, path, "dev")
                    .await
                    .unwrap()
                    .review_sign_in_verified,
                Some(true)
            );
            fs::write(Path::new(path).join("azure.yaml"), "name: fixture\n").unwrap();
            w.queue("ok");
            assert!(w
                .select(sessions, Some(w.id.clone()), |_| {
                    w.queue("ok");
                    true
                })
                .await
                .unwrap());
            let before = counts();
            let request = w.fixture.request();
            let target = registered_target(&state.database, path, "dev").unwrap();
            let binding = target.adoption_binding(path);
            let op = Uuid::new_v4().to_string();
            assert!(state
                .database
                .begin_adoption(&binding, None, &op, "absent", &"a".repeat(64))
                .unwrap());
            let prior = state
                .application_reviews
                .0
                .lock()
                .unwrap()
                .prior
                .clone()
                .unwrap();
            assert!(adoption::inspect_pending_application(state, path).is_some());
            let revision = state
                .database
                .project_selection_revision(path)
                .unwrap()
                .unwrap();
            crate::save_environment(
                state,
                path.clone(),
                "dev".into(),
                vec![crate::models::ProjectEnvironmentValueInput {
                    name: review_profile::SWITCH.into(),
                    value: "false".into(),
                }],
                None,
                async |project: &Path, environment: &str, values: &[(String, String)]| {
                    assert_eq!(project, Path::new(path));
                    assert_eq!(environment, "dev");
                    assert_eq!(
                        values,
                        &[(review_profile::SWITCH.to_owned(), "false".to_owned())]
                    );
                    assert!(!prior.worker.current(sessions));
                    assert_eq!(
                        state.database.project_selection_revision(path)?.unwrap(),
                        revision + 1
                    );
                    w.empty();
                    fs::write(&file, &off)?;
                    Ok(())
                },
            )
            .await
            .unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), off);
            assert!(saved_review_context(state, path, "dev").await.is_err());
            assert!(verify_registered(state, &request).await.is_err());
            assert!(adoption::inspect_pending_application(state, path).is_none());
            let marker = state.database.adoption_status(&binding).unwrap().unwrap();
            assert_eq!(marker.operation, op);
            assert_eq!(marker.before.as_deref(), Some("absent"));
            assert!(!file.with_file_name("azd-pim-state.json").exists());
            assert_eq!(counts(), before);
            eprintln!("GUI switch-off revoked the session and advanced revision before the azd writer. Unresolved marker retained.");
        }
        _ => unreachable!(),
    }
    worker.close().await;
}

#[test]
fn legacy_private_input_admission_rejects_incomplete_ambiguous_and_existing_state() {
    let (w, file, env) = setup();
    let state = &w.fixture.state;
    let path = &w.fixture.project;
    let context = || adoption::legacy::context(state, path, "dev").unwrap();
    assert!(context().is_null());
    let env = env.replace(
        "AZD_GUI_PIM_REVIEW_APPLICATION_",
        "AZD_PIM_REVOCATION_APPLICATION_",
    );
    for key in [review_profile::LEGACY_CLIENT, review_profile::LEGACY_OBJECT] {
        fs::write(
            &file,
            env.lines()
                .filter(|line| !line.starts_with(key))
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .unwrap();
        assert_eq!(context()["state"], "incomplete");
    }
    for extra in [
        "AZD_PIM_STATE_PATH=other",
        "azd_pim_state_path=",
        "AZD_PIM_REVOCATION_APPLICATION_CLIENT_ID=another",
        "azd_pim_revocation_application_object_id=another",
        "AZD_GUI_PIM_REVIEW_APPLICATION_CLIENT_ID=wrong",
    ] {
        fs::write(&file, format!("{env}{extra}\n")).unwrap();
        assert_eq!(context()["state"], "blocked");
        assert!(read_bound_target(&state.database, path, "dev", false, true).is_err());
    }
    fs::write(&file, &env).unwrap();
    let checkpoint = file.with_file_name("azd-pim-state.json");
    for tenant in [TENANT, OTHER] {
        let bytes = json!({"tenantId":tenant,"schemaVersion":"1.1","contexts":{}}).to_string();
        fs::write(&checkpoint, &bytes).unwrap();
        fs::set_permissions(&checkpoint, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(context()["state"], "unproven");
        assert_eq!(fs::read_to_string(&checkpoint).unwrap(), bytes);
    }
    assert_eq!(adoption::legacy::attempts(path), 0);
    assert_eq!(fs::read_to_string(file).unwrap(), env);
}

#[test]
fn legacy_classification_preserves_matching_explicit_review_and_recovery() {
    let (w, file, env) = setup();
    let state = &w.fixture.state;
    let path = &w.fixture.project;
    let db = &state.database;
    let local = || adoption::legacy::context(state, path, "dev").unwrap();
    let explicit = || registered_target(db, path, "dev").and_then(Target::reviewable);
    let partial = format!("{env}{}={OBJECT}\n", review_profile::LEGACY_OBJECT);
    let both = format!("{partial}{}={APPLICATION}\n", review_profile::LEGACY_CLIENT);
    for saved in [
        &partial,
        &both,
        &format!("{both}AZD_PIM_STATE_PATH=other\n"),
    ] {
        fs::write(&file, saved).unwrap();
        assert!(explicit().is_ok());
        assert!(
            local().is_null(),
            "migration prerequisites hid ordinary review"
        );
    }
    fs::write(&file, &partial).unwrap();
    let target = explicit().unwrap();
    let binding = target.adoption_binding(path);
    let op = Uuid::new_v4().to_string();
    let projected = "a".repeat(64);
    assert!(db
        .begin_adoption(&binding, None, &op, "absent", &projected)
        .unwrap());
    for saved in [
        &partial,
        &partial.replace(ENABLED, ""),
        &format!("{env}{}={APPLICATION}\n", review_profile::LEGACY_CLIENT),
    ] {
        fs::write(&file, saved).unwrap();
        assert!(explicit().is_err());
        assert_eq!(
            read_target(db, path, "dev", true)
                .unwrap()
                .adoption
                .unwrap()
                .operation,
            op
        );
        assert!(local().is_null());
    }
    fs::write(
        &file,
        format!("{env}{}={OTHER}\n", review_profile::LEGACY_OBJECT),
    )
    .unwrap();
    assert!(read_target(db, path, "dev", true).is_err());
    assert_eq!(local()["state"], "incomplete");
    fs::write(
        &file,
        format!("{partial}{}={OTHER}\n", review_profile::LEGACY_OBJECT),
    )
    .unwrap();
    assert!(read_target(db, path, "dev", true).is_err());
    assert_eq!(local()["state"], "blocked");
    fs::write(&file, &partial).unwrap();
    let key = adoption::legacy::journal(path, "dev");
    assert!(db
        .begin_adoption(
            &key,
            None,
            &Uuid::new_v4().to_string(),
            "absent",
            &projected
        )
        .unwrap());
    assert_eq!(local()["state"], "pending");
    assert!(read_target(db, path, "dev", true).is_err());
    assert_eq!(db.adoption_status(&binding).unwrap().unwrap().operation, op);
    assert_eq!(adoption::legacy::attempts(path), 0);
}

// Start with the exact worker output, then use a new app state and a newly
// opened database connection. No sign-in, re-enrollment or issuer survives.
fn reopen_migration(
    w: &Wizard,
    env: &str,
    file: &Path,
    checkpoint: &Path,
    bytes: &[u8],
    result: &Value,
) {
    let db_file = w.fixture._root.path().join("test.sqlite");
    let path = &w.fixture.project;
    let mut restarted = Wizard::new();
    let state = &mut restarted.fixture.state;
    state.database = Arc::new(Database::open(&db_file).unwrap());
    let local = || adoption::legacy::context(state, path, "dev").unwrap();
    let loaded = local();
    assert_eq!(loaded["state"], "complete");
    assert_eq!(loaded["historicalReceipt"], result["historicalReceipt"]);
    assert_eq!(loaded["target"]["objectId"], OBJECT);
    for field in [
        "checkpoint_sha256",
        "projection",
        "journal",
        "operatorAccount",
        "projectRoot",
        "reviewSignInVerified",
        "contextDigest",
    ] {
        assert!(!loaded.to_string().contains(field));
    }
    let refused = || {
        let current = local();
        assert!(!matches!(
            current["state"].as_str(),
            Some("complete" | "eligible")
        ));
        assert!(current.get("historicalReceipt").is_none());
    };
    let mut whitespace = bytes.to_vec();
    whitespace.push(b'\n');
    fs::write(checkpoint, whitespace).unwrap();
    refused();
    let mut copy: Value = serde_json::from_slice(bytes).unwrap();
    copy["tenantId"] = json!(OTHER);
    fs::write(checkpoint, copy.to_string()).unwrap();
    refused();
    fs::remove_file(checkpoint).unwrap();
    refused();
    fs::write(checkpoint, bytes).unwrap();
    fs::set_permissions(checkpoint, fs::Permissions::from_mode(0o600)).unwrap();
    for saved in [
        env.replace(OBJECT, OTHER),
        env.replace("rg-fixture", "rg-other"),
        format!("{env}{}={APPLICATION}\n", review_profile::LEGACY_CLIENT),
    ] {
        fs::write(file, saved).unwrap();
        refused();
    }
    fs::write(file, env).unwrap();
    assert_eq!(local(), loaded);

    let key = adoption::legacy::journal(path, "dev");
    let (op, document) = state.database.migration_completion(&key).unwrap().unwrap();
    let sql = rusqlite::Connection::open(db_file).unwrap();
    let replace = |value: &str| {
        assert_eq!(
            sql.execute(
                "UPDATE application_ownership_receipts SET document=?1 WHERE binding=?2",
                [value, key.as_str()]
            )
            .unwrap(),
            1
        )
    };
    // A previously exported public receipt cannot establish exact bytes.
    replace(&result["historicalReceipt"].to_string());
    refused();
    let duplicate = format!(r#"{{"operation":"{op}",{}"#, &document[1..]);
    replace(&duplicate);
    refused();
    replace(&document);
    let other = Uuid::new_v4().to_string();
    sql.execute(
        "INSERT INTO application_ownership_receipts(operation,binding,document) VALUES(?1,?2,?3)",
        [&other, &key, &document],
    )
    .unwrap();
    refused();
    sql.execute(
        "DELETE FROM application_ownership_receipts WHERE operation=?1",
        [&other],
    )
    .unwrap();
    sql.execute(
        "UPDATE application_adoptions SET operation=?1 WHERE binding=?2",
        [&other, &key],
    )
    .unwrap();
    refused();
    sql.execute("DELETE FROM application_adoptions WHERE binding=?1", [&key])
        .unwrap();
    refused();
    sql.execute(
        "DELETE FROM application_ownership_receipts WHERE binding=?1",
        [&key],
    )
    .unwrap();
    refused();
    assert_eq!(fs::read(checkpoint).unwrap(), bytes);
    assert_eq!(adoption::legacy::attempts(path), 1);
    eprintln!("Reopened exact stored receipt. Byte drift, foreign or missing state, changed inputs, ambiguous history and copied state rejected without another invocation.");
}
