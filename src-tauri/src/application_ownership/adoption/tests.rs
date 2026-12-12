use super::*;
use std::{cell::Cell, fs, io::Write, os::unix::fs::OpenOptionsExt};

pub(in crate::application_ownership) const SCENARIOS: &[&str] = &[
    "busy",
    "pending",
    "resolved",
    "mark-failed",
    "clear-failed",
    "expired",
    "decline",
    "state-drift",
    "arm-drift",
    "graph-drift",
    "wrong-decision",
    "failed-before",
    "uncertain",
    "replay",
    "false-success",
    "wrong-hash",
    "lost-before-read",
    "lost-after-write",
    "updated-collision",
    "exact-duplicate",
    "nested-collision",
    "missing-contexts",
    "wrong-section",
    "wrong-date",
    "extra-field",
    "lost-extension",
    "existing",
    "success",
];
// One verification each, then zero, one or two fresh reads around the dialog.
pub(crate) const GRAPH_READS: usize = SCENARIOS.len() + 3 + 2 * (SCENARIOS.len() - 7);

struct Offline<'a> {
    scenario: &'a str,
    calls: Cell<usize>,
    prior: &'a PriorDeployment,
    database_path: &'a Path,
    initial: Vec<u8>,
}

impl Checkpoint for Offline<'_> {
    fn apply(
        &self,
        producer: &Producer,
        decision: &Decision,
        operation: Uuid,
        read: &mut dyn FnMut(&Decision) -> Option<Value>,
        recheck: &mut dyn FnMut(&Decision) -> bool,
    ) -> Option<Response> {
        self.calls.set(self.calls.get() + 1);
        assert!(Project::acquire(&decision.project_root, "dev").is_none());
        let root = Path::new(&decision.project_root);
        let path = root.join(".azure/dev").join(STATE);
        assert_eq!(fs::read(&path).unwrap_or_default(), self.initial);
        assert_eq!(decision.expected_state_sha256, state_hash(&self.initial));
        // A second GUI connection can see the marker before the very first
        // callback, but cannot resolve while this transaction owns .azure.
        let db = Database::open(self.database_path).unwrap();
        let target = registered_target(&db, &decision.project_root, "dev").unwrap();
        let marker = target.adoption.as_ref().unwrap();
        assert_eq!(operation, uuid(&marker.operation).unwrap());
        assert_eq!(
            marker.before.as_ref(),
            Some(&decision.expected_state_sha256)
        );
        assert!(reconcile_checkpoint(&db, self.prior, operation).is_none());
        assert!(target.reviewable().is_err());
        if matches!(self.scenario, "success" | "existing")
            && std::env::var_os("AZD_GUI_TEST_ADOPTION_PWSH").is_some()
        {
            eprintln!("real adoption with pending marker: {}", self.scenario);
            return process::tests::real(producer, decision, operation, read, recheck);
        }
        // Only the synthetic producer needs to simulate the root lock.
        let producer_lock = fs::File::open(root).unwrap();
        producer_lock.try_lock().unwrap();
        if self.scenario == "lost-before-read" {
            return None;
        }
        assert_eq!(decision.operator_account, "operator@example.test");
        assert!(decision.approved);
        let evidence = read(decision).unwrap();
        assert_eq!(
            evidence["application"]["id"],
            decision.object_id.to_string()
        );
        assert_eq!(
            evidence["application"]["appId"],
            decision.client_id.to_string()
        );
        assert_eq!(
            evidence["workflow"]["identity"]["principalId"],
            decision.workflow_principal_id.to_string()
        );
        assert_eq!(evidence["workflow"]["id"], decision.workflow_resource_id);
        if self.scenario == "wrong-decision" {
            let mut other = decision.clone();
            other.environment = "other".into();
            assert!(!recheck(&other));
            assert!(!recheck(decision));
            return Some(Response::Declined {});
        }
        assert!(recheck(decision));
        assert_eq!(fs::read(&path).unwrap_or_default(), self.initial);
        match self.scenario {
            "failed-before" => return Some(Response::FailedBeforeCommit {}),
            "uncertain" => return Some(Response::CommitUncertain {}),
            "replay" => {
                assert!(!recheck(decision));
                return None;
            }
            _ => {}
        }
        let now = "2026-12-01T10:11:12.1234567+00:00";
        let mut result = json!({
            "schemaVersion":"1.1","tenantId":decision.tenant_id,"updatedAt":now,
            "contexts":{},"conditionalAccessPolicies":{},"appliedRoleRules":{},"pendingRoleRules":{},
            "optionalResources":{"sessionRevocation":{"application":{
                "objectId":decision.object_id, "clientId":decision.client_id,
                "configurationState":"configured","ownershipSource":"explicitAdoption","recordedAt":now,
                "identifierUri":format!("api://{}/{}",decision.hostname,decision.client_id)
            }}}
        });
        match self.scenario {
            "missing-contexts" => {
                result.as_object_mut().unwrap().remove("contexts");
            }
            "wrong-section" => result["appliedRoleRules"] = json!([]),
            "wrong-date" => result["updatedAt"] = json!("2026-12-01T10:11:12.1234568+00:00"),
            "extra-field" => {
                result["optionalResources"]["sessionRevocation"]["application"]["extra"] =
                    json!(true)
            }
            "existing" | "lost-extension" => {
                let old: Value = serde_json::from_slice(&self.initial).unwrap();
                result["contexts"] = old["contexts"].clone();
                if self.scenario == "existing" {
                    result["optionalResources"]["sessionRevocation"]["customExtensions"] =
                        old["optionalResources"]["sessionRevocation"]["customExtensions"].clone();
                }
            }
            _ => {}
        }
        let mut json = result.to_string();
        match self.scenario {
            "updated-collision" => json.insert_str(1, r#""UpdatedAt":null,"#),
            "exact-duplicate" => json.insert_str(1, r#""contexts":null,"#),
            "nested-collision" => {
                json = json.replace(
                    r#""contexts":{}"#,
                    r#""contexts":{"x":[{"A":0,"\u0061":1}]}"#,
                )
            }
            _ => {}
        }
        let bytes = json.into_bytes();
        if self.scenario != "false-success" {
            write_checkpoint(&path, &bytes);
        }
        if self.scenario == "lost-after-write" {
            return None;
        }
        Some(Response::OwnershipRecorded {
            receipt: Recorded {
                application_object_id: decision.object_id.to_string(),
                application_client_id: decision.client_id.to_string(),
                ownership_source: "explicitAdoption".into(),
                state_sha256: if self.scenario == "wrong-hash" {
                    "a".repeat(64)
                } else {
                    hash(&bytes)
                },
            },
        })
    }
}

fn write_checkpoint(path: &Path, bytes: &[u8]) {
    fs::OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .unwrap()
        .write_all(bytes)
        .unwrap();
}

pub(in crate::application_ownership) fn setup(
    scenario: &str,
    database_path: &Path,
    root: &Path,
    tenant: &str,
) -> Vec<u8> {
    let path = root.join(".azure/dev").join(STATE);
    // Fail the marker transaction or its resolution independently.
    if matches!(scenario, "mark-failed" | "clear-failed") {
        let condition = if scenario == "mark-failed" {
            "IS NOT NULL"
        } else {
            "IS NULL"
        };
        rusqlite::Connection::open(database_path)
            .unwrap()
            .execute_batch(&format!(
                "CREATE TRIGGER fail_insert BEFORE INSERT ON application_adoptions
                     WHEN NEW.before_sha256 {condition} BEGIN SELECT RAISE(ABORT, 'test'); END;
                     CREATE TRIGGER fail_marker BEFORE UPDATE ON application_adoptions
                     WHEN NEW.before_sha256 {condition} BEGIN SELECT RAISE(ABORT, 'test'); END;"
            ))
            .unwrap();
    }
    if matches!(scenario, "existing" | "lost-extension") {
        let bytes = serde_json::to_vec_pretty(&json!({
            "schemaVersion":"1.1","tenantId":tenant,"UpdatedAt":"old",
            "contexts":{"key":[123,null,"2024-03-02T00:00:00Z"]},
            "conditionalAccessPolicies":{},"appliedRoleRules":{},"pendingRoleRules":{},
            "optionalResources":{"sessionRevocation":{"customExtensions":{"old":true}}}
        }))
        .unwrap();
        write_checkpoint(&path, &bytes);
        bytes
    } else {
        Vec::new()
    }
}

pub(in crate::application_ownership) async fn exercise(
    scenario: &str,
    state: &crate::AppState,
    sessions: &GraphSessions,
    mut receipt: ReviewReceipt,
    request: &ReviewRequest,
    database_path: &Path,
    before_prompt: impl FnOnce(),
) -> bool {
    let prior = receipt.prior.clone().unwrap();
    let root = prior.project();
    let path = Path::new(root).join(".azure/dev").join(STATE);
    let busy = (scenario == "busy").then(|| Project::acquire(root, "dev").unwrap());
    if scenario == "expired" {
        receipt.issued = Instant::now() - REVIEW_LIFETIME;
    }
    let initial = fs::read(&path).unwrap_or_default();
    let transport = Offline {
        prior: &prior,
        database_path,
        initial,
        scenario,
        calls: Cell::new(0),
    };
    // The real worker also rechecks these pins before staging.
    let producer = match std::env::var_os("AZD_GUI_TEST_ADOPTION_PIN_DIR") {
        Some(dir) => {
            Producer::pinned(fixture_assets(Path::new(&dir))).expect("unexpected producer bytes")
        }
        None => Producer(std::array::from_fn(|_| Vec::new())),
    };
    let db: &Database = &state.database;
    let binding = receipt.binding.target.adoption_binding(root);
    let other = Uuid::new_v4();
    if matches!(scenario, "pending" | "resolved") {
        let competing = Database::open(database_path).unwrap();
        let previous = receipt
            .binding
            .target
            .adoption
            .as_ref()
            .map(|s| s.operation.as_str());
        assert!(competing
            .begin_adoption(
                &binding,
                previous,
                &other.to_string(),
                "absent",
                "projected"
            )
            .unwrap());
        if scenario == "resolved" {
            assert_eq!(
                reconcile_checkpoint(&competing, &prior, other),
                Some(Reconciliation::Unchanged)
            );
        }
    }
    let mut prompted = false;
    let outcome = transact(
        state,
        sessions,
        &receipt,
        &producer,
        &transport,
        |message| {
            prompted = true;
            before_prompt();
            assert!(state.operations.begin_preparation().is_err());
            assert!(state.environment_writes.try_lock().is_err());
            assert!(Project::acquire(root, "dev").is_none());
            assert_eq!(fs::read(&path).unwrap_or_default(), transport.initial);
            for value in [
                root,
                prior.workflow().0,
                prior.deployment(),
                "operator@example.test",
                "example.logic.azure.com",
                &state_hash(&transport.initial),
            ] {
                assert!(message.contains(value));
            }
            if scenario == "state-drift" {
                fs::OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .mode(0o600)
                    .open(&path)
                    .unwrap()
                    .write_all(b"changed")
                    .unwrap();
            }
            if scenario == "arm-drift" {
                prior.responses.lock().unwrap()[2] = b"{}".to_vec();
            }
            scenario != "decline"
        },
    )
    .await;
    drop(busy);
    if matches!(scenario, "mark-failed" | "clear-failed") {
        rusqlite::Connection::open(database_path)
            .unwrap()
            .execute_batch("DROP TRIGGER fail_marker; DROP TRIGGER fail_insert;")
            .unwrap();
    }
    if scenario == "pending" {
        assert_eq!(
            reconcile(state, &prior, other),
            Some(Reconciliation::Unchanged)
        );
    }
    assert!(state.operations.is_idle().await);
    assert!(state.environment_writes.try_lock().is_ok());
    assert_eq!(
        prompted,
        !matches!(scenario, "busy" | "expired" | "pending" | "resolved")
    );
    let entered = !matches!(
        scenario,
        "busy"
            | "expired"
            | "pending"
            | "resolved"
            | "mark-failed"
            | "decline"
            | "state-drift"
            | "arm-drift"
            | "graph-drift"
    );
    assert_eq!(transport.calls.get(), usize::from(entered));
    let uncertain = matches!(outcome, Outcome::CommitUncertain);
    match (scenario, outcome) {
        ("decline" | "wrong-decision", Outcome::Declined)
        | (
            "busy" | "expired" | "pending" | "resolved" | "mark-failed" | "state-drift"
            | "arm-drift" | "graph-drift" | "failed-before",
            Outcome::FailedBeforeCommit,
        )
        | (
            "uncertain" | "clear-failed" | "replay" | "false-success" | "wrong-hash"
            | "lost-before-read" | "lost-after-write" | "updated-collision" | "exact-duplicate"
            | "nested-collision" | "missing-contexts" | "wrong-section" | "wrong-date"
            | "extra-field" | "lost-extension",
            Outcome::CommitUncertain,
        ) => {}
        ("success" | "existing", Outcome::OwnershipRecorded { receipt }) => {
            assert_eq!(receipt.state_sha256, hash(&fs::read(&path).unwrap()));
            assert_eq!(receipt.ownership_source, "explicitAdoption");
            assert_eq!(receipt.scope_digest.len(), 64);
            if std::env::var_os("AZD_GUI_TEST_ADOPTION_PWSH").is_some() {
                eprintln!("verified independent ownership receipt and state digest");
            }
            assert!(!serde_json::to_string(&receipt).unwrap().contains(root));
        }
        _ => panic!("unexpected outcome for {scenario}"),
    }
    assert!(matches!(
        transact(
            state,
            sessions,
            &receipt,
            &producer,
            &transport,
            |_| panic!("replayed review")
        )
        .await,
        Outcome::FailedBeforeCommit
    ));
    assert_eq!(transport.calls.get(), usize::from(entered));
    let marker = db.adoption_status(&binding).unwrap();
    assert_eq!(
        marker.as_ref().is_some_and(|s| s.before.is_some()),
        uncertain
    );
    if uncertain {
        let operation = uuid(&marker.unwrap().operation).unwrap();
        let reopened = Database::open(database_path).unwrap();
        assert_eq!(pending_operation(&reopened, &prior), Some(operation));
        let restarted = Reviews::default();
        restarted.admit_prior(prior.clone()).unwrap();
        let replies = prior.responses.lock().unwrap().len();
        for (reviews, database) in [(&state.application_reviews, db), (&restarted, &reopened)] {
            assert!(reviews.context(database, root, "dev").is_err());
            assert!(verify_saved_project(reviews, database, sessions, request)
                .await
                .is_err());
        }
        assert_eq!(prior.responses.lock().unwrap().len(), replies);
        assert!(reconcile(state, &prior, Uuid::new_v4()).is_none());
        let checkpoint = fs::read(&path).ok();
        let lock = fs::File::open(root).unwrap();
        lock.try_lock().unwrap();
        assert!(reconcile(state, &prior, operation).is_none());
        drop(lock);
        let expected = match scenario {
            "wrong-hash" | "clear-failed" | "lost-after-write" => Reconciliation::MatchesProjection,
            _ => Reconciliation::Unchanged,
        };
        if checkpoint.is_some() && expected == Reconciliation::Unchanged {
            assert!(reconcile(state, &prior, operation).is_none());
            assert_eq!(fs::read(&path).ok(), checkpoint);
            assert!(restarted.context(&reopened, root, "dev").is_err());
            // Explicit fixture repair. Recovery itself never edits state.
            if transport.initial.is_empty() {
                fs::remove_file(&path).unwrap();
            } else {
                write_checkpoint(&path, &transport.initial);
            }
        }
        let before = fs::read(&path).ok();
        assert_eq!(reconcile(state, &prior, operation), Some(expected));
        assert_eq!(fs::read(&path).ok(), before);
        assert!(reconcile_checkpoint(&reopened, &prior, operation).is_none());
        assert!(restarted.context(&reopened, root, "dev").is_ok());
        assert!(
            verify_saved_project(&state.application_reviews, db, sessions, request)
                .await
                .is_err()
        );
        assert_eq!(prior.responses.lock().unwrap().len(), replies);
    }
    assert_eq!(transport.calls.get(), usize::from(entered));
    if path.exists() {
        fs::remove_file(path).unwrap();
    }
    assert!(pending_operation(db, &prior).is_none());
    entered || matches!(scenario, "pending" | "resolved" | "mark-failed")
}

#[test]
fn reject_unpinned_or_ambiguous_checkpoint_data() {
    assert!(Producer::pinned(std::array::from_fn(|_| b"untrusted".to_vec())).is_none());
    for invalid in [
        r#"{"outcome":"unknown"}"#,
        r#"{"outcome":"declined","receipt":{}}"#,
        r#"{"outcome":"ownershipRecorded"}"#,
    ] {
        assert!(serde_json::from_str::<Response>(invalid).is_err());
    }
}

fn fixture_assets(dir: &Path) -> [Vec<u8>; 4] {
    ASSETS.map(|(name, _, _)| fs::read(dir.join(name)).unwrap())
}

#[test]
#[ignore = "requires the four raw files from the pinned offline PIM source"]
fn exact_producer_rejects_any_changed_asset() {
    let dir = std::env::var_os("AZD_GUI_TEST_ADOPTION_PIN_DIR").unwrap();
    let producer = Producer::pinned(fixture_assets(Path::new(&dir))).unwrap();
    for index in 0..ASSETS.len() {
        let mut altered = producer.0.clone();
        altered[index][0] ^= 1;
        assert!(Producer::pinned(altered).is_none());
    }
}

#[test]
fn migration_restart_and_independent_bindings_fence_concurrent_attempts() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("journal.sqlite");
    let db = Database::open(&file).unwrap();
    drop(db);
    rusqlite::Connection::open(&file)
        .unwrap()
        .execute_batch("DROP TABLE application_adoptions; PRAGMA user_version = 6;")
        .unwrap();
    let db = Database::open(&file).unwrap();
    let tenant = Uuid::new_v4();
    let object = Uuid::new_v4();
    let client = Some(Uuid::new_v4());
    let bindings = [
        adoption_binding("/a", "dev", tenant, object, client),
        adoption_binding("/b", "dev", tenant, object, client),
        adoption_binding("/a", "prod", tenant, object, client),
        adoption_binding("/a", "dev", tenant, Uuid::new_v4(), Some(Uuid::new_v4())),
        adoption_binding("/a", "dev", Uuid::new_v4(), object, client),
    ];
    for (i, binding) in bindings.iter().enumerate() {
        assert!(db
            .begin_adoption(binding, None, &i.to_string(), "absent", "expected")
            .unwrap());
    }
    drop(db);
    let db = Database::open(&file).unwrap();
    for (i, binding) in bindings.iter().enumerate() {
        let marker = db.adoption_status(binding).unwrap().unwrap();
        assert_eq!(marker.operation, i.to_string());
        assert_eq!(marker.before.as_deref(), Some("absent"));
        assert!(!db
            .begin_adoption(
                binding,
                Some(&marker.operation),
                "replay",
                "absent",
                "expected"
            )
            .unwrap());
    }
    let first = &bindings[0];
    assert!(db.resolve_adoption(first, "0").unwrap());
    let second = Database::open(&file).unwrap();
    let barrier = std::sync::Barrier::new(2);
    let start = |db: &Database, nonce| {
        barrier.wait();
        db.begin_adoption(first, Some("0"), nonce, "absent", "expected")
            .unwrap()
    };
    std::thread::scope(|scope| {
        let a = scope.spawn(|| start(&db, "a"));
        let b = scope.spawn(|| start(&second, "b"));
        assert_ne!(a.join().unwrap(), b.join().unwrap());
    });
    assert!(!second.resolve_adoption(first, "0").unwrap());
    for binding in &bindings {
        assert!(db
            .adoption_status(binding)
            .unwrap()
            .unwrap()
            .before
            .is_some());
    }
}

#[test]
fn checkpoint_rejects_ambiguous_and_ineligible_input() {
    let tenant_id = Uuid::new_v4();
    let app = Uuid::new_v4();
    let target = Target {
        tenant_id,
        subscription_id: Uuid::new_v4(),
        environment: "dev".into(),
        target_resource_digest: String::new(),
        source_contract_digest: String::new(),
        inputs_digest: String::new(),
        resource_group: String::new(),
        environment_modified: 0,
        adoption: None,
        object_id: Uuid::new_v4(),
        expected_application_id: Some(app),
    };
    let base = json!({"schemaVersion":"1.1","tenantId":tenant_id,
        "contexts":{},"conditionalAccessPolicies":{},"appliedRoleRules":{},"pendingRoleRules":{}});
    let project = |raw: &[u8]| checkpoint::projected(raw, &target, app, "example.logic.azure.com");
    let serialized = base.to_string();
    assert_eq!(project(&[]), project(serialized.as_bytes()));
    assert!(project(&[]).is_some());
    for extra in [
        r#""schemaVersion":"1.1""#,
        r#""ContextS":{}"#,
        r#""a":[{"é":0,"É":1}]"#,
        r#""a":[{"x":1,"\u0078":2}]"#,
        r#""optionalresources":{}"#,
        r#""optionalResources":null"#,
        r#""optionalResources":{"SessionRevocation":{}}"#,
        r#""optionalResources":{"sessionRevocation":[]}"#,
        r#""optionalResources":{"sessionRevocation":{"application":null}}"#,
        r#""optionalResources":{"sessionRevocation":{"Application":{}}}"#,
        r#""UpdatedAt":"old","updatedAt":"other""#,
    ] {
        let mut json = serialized.clone();
        json.insert_str(1, &format!("{extra},"));
        assert!(project(json.as_bytes()).is_none(), "{extra}");
    }
    for key in [
        "schemaVersion",
        "tenantId",
        "contexts",
        "conditionalAccessPolicies",
        "appliedRoleRules",
        "pendingRoleRules",
    ] {
        let mut value = base.clone();
        value.as_object_mut().unwrap().remove(key);
        assert!(project(value.to_string().as_bytes()).is_none());
        value[key] = json!([]);
        assert!(project(value.to_string().as_bytes()).is_none());
    }
    let large = |n: &str| {
        let mut json = serialized.clone();
        json.insert_str(1, &format!(r#""unrelated":[{n},{{"ß":true,"ss":false}}],"#));
        project(json.as_bytes()).unwrap()
    };
    assert_ne!(
        large("12345678901234567890123456"),
        large("12345678901234567890123457")
    );
}
