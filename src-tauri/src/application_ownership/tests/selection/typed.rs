use super::*;
use crate::graph_session::GraphBinding;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const ENABLED: &str = "AZD_GUI_PIM_REVIEW_ENABLED=true\n";

fn setup() -> (Wizard, PathBuf, String) {
    let w = Wizard::new();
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
    start: impl AsyncFn(GraphBinding) -> GraphSessions,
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
    w.fixture.state.graph_sessions = start(initial.clone()).await;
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
    w.fixture.state.graph_sessions = start(binding(&w).unwrap()).await;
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
    fs::remove_file(checkpoint).unwrap();
    eprintln!("Verified worker refused disabled, malformed, conflicting and stale targets before ARM or application reads. Rebound worker rejected mismatched appId.");
    w.fixture.state.graph_sessions.invalidate();
    w.fixture.state.graph_sessions = start(binding(&w).unwrap()).await;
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
    for mode in ["pending", "held", "recovery", "success"] {
        fs::write(&file, &env).unwrap();
        w.fixture.state.graph_sessions = start(binding(&w).unwrap()).await;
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
            adoption::tests::host_recovery(state, path, op, || assert_eq!(w.durable(), pending));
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
                } else {
                    w.queue("ok");
                    adoption::tests::host_action(
                        state,
                        &request,
                        digest,
                        &w.fixture._root.path().join("test.sqlite"),
                        true,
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
