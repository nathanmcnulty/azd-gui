use super::*;
use std::{cell::Cell, fs, io::Write, os::unix::fs::OpenOptionsExt};

const SCENARIOS: &[&str] = &[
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
pub(in crate::application_ownership) fn scenarios() -> impl Iterator<Item = &'static str> {
    let real = std::env::var_os("AZD_GUI_TEST_ADOPTION_PWSH").is_some();
    SCENARIOS
        .iter()
        .copied()
        .chain(
            ["size-unicode", "size-below", "size-limit", "size-over"]
                .into_iter()
                .filter(move |_| real),
        )
        .chain(std::env::var_os("AZD_GUI_TEST_LEGACY_CHECKPOINT").map(|_| "legacy-size"))
}

// One verification each, then zero, one or two fresh reads around the dialog.
pub(crate) fn graph_reads() -> usize {
    let count = scenarios().count();
    count + 3 + 2 * (count - 7)
}

// The fixture includes a preserved large integer and 680 bytes of serialized
// structure, IDs and timestamps, measured with the exact prior PIM producer.
// Each é occupies two UTF-8 input bytes and six escaped output bytes.
fn candidate_size(scenario: &str) -> Option<usize> {
    let max = MAX_STATE as usize;
    match scenario {
        "size-unicode" | "legacy-size" => Some(1_080_680),
        "size-below" => Some(max - 1),
        "size-limit" => Some(max),
        "size-over" => Some(max + 1),
        _ => None,
    }
}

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
        if (matches!(self.scenario, "success" | "existing") || self.scenario.starts_with("size-"))
            && std::env::var_os("AZD_GUI_TEST_ADOPTION_PWSH").is_some()
        {
            eprintln!("real adoption with pending marker: {}", self.scenario);
            let refused = matches!(self.scenario, "size-unicode" | "size-over");
            let result =
                process::tests::real(producer, decision, operation, refused, read, recheck);
            if let Some(size) = candidate_size(self.scenario) {
                let actual = fs::read(&path).unwrap();
                if refused {
                    assert_eq!(hash(&actual), decision.expected_state_sha256);
                    assert!(actual == self.initial);
                } else {
                    assert_eq!(actual.len(), size);
                }
                eprintln!(
                    "{} input={} intended={} final={} unchanged={}",
                    self.scenario,
                    self.initial.len(),
                    size,
                    actual.len(),
                    actual == self.initial
                );
            }
            return result;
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
        if self.scenario == "arm-final" {
            self.prior.responses.change("config");
            assert!(!recheck(decision));
            assert!(!recheck(decision));
            assert!(!path.exists());
            return Some(Response::FailedBeforeCommit {});
        }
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
            "legacy-size" => {
                // Replay only the historical bytes, captured offline with PIM
                // 3ceb57d. Simulate response loss, never load the old code.
                let file = std::env::var_os("AZD_GUI_TEST_LEGACY_CHECKPOINT").unwrap();
                let bytes = fs::read(file).unwrap();
                assert_eq!(Some(bytes.len()), candidate_size(self.scenario));
                write_checkpoint(&path, &bytes);
                return None;
            }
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
    if let Some(size) = candidate_size(scenario) {
        let payload = size - 680;
        let text = "é".repeat(payload / 6) + &"x".repeat(payload % 6);
        let bytes = serde_json::to_vec_pretty(&json!({
            "schemaVersion":"1.1","tenantId":tenant,"UpdatedAt":"old",
            "contexts":{"key":[123,null,"2024-03-02T00:00:00Z",text,12345678901234567890u64]},
            "conditionalAccessPolicies":{},"appliedRoleRules":{},"pendingRoleRules":{},
            "optionalResources":{"sessionRevocation":{"customExtensions":{"old":true}}}
        }))
        .unwrap();
        assert!(bytes.len() < MAX_STATE as usize);
        write_checkpoint(&path, &bytes);
        return bytes;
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
        async |message| {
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
        !matches!(
            scenario,
            "dispatch-swap" | "busy" | "expired" | "pending" | "resolved"
        )
    );
    let entered = !matches!(
        scenario,
        "dispatch-swap"
            | "busy"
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
            "dispatch-swap" | "busy" | "expired" | "pending" | "resolved" | "mark-failed"
            | "state-drift" | "arm-drift" | "graph-drift" | "arm-final" | "failed-before"
            | "size-over" | "size-unicode",
            Outcome::FailedBeforeCommit,
        )
        | (
            "uncertain" | "clear-failed" | "replay" | "false-success" | "wrong-hash"
            | "lost-before-read" | "lost-after-write" | "updated-collision" | "exact-duplicate"
            | "nested-collision" | "missing-contexts" | "wrong-section" | "wrong-date"
            | "extra-field" | "lost-extension" | "legacy-size",
            Outcome::CommitUncertain,
        ) => {}
        (
            "success" | "existing" | "size-below" | "size-limit",
            Outcome::OwnershipRecorded { receipt, .. },
        ) => {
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
            async |_| panic!("replayed review")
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
        assert!(inspect_oversized(state, &prior, operation).is_none());
        drop(lock);
        if scenario == "legacy-size" {
            exercise_oversized(
                state,
                &prior,
                operation,
                &path,
                checkpoint.as_deref().unwrap(),
            )
            .await;
        } else {
            assert!(inspect_oversized(state, &prior, operation).is_none());
            let expected = match scenario {
                "wrong-hash" | "clear-failed" | "lost-after-write" => {
                    Reconciliation::MatchesProjection
                }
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
        }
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

async fn exercise_oversized(
    state: &crate::AppState,
    prior: &PriorDeployment,
    operation: Uuid,
    path: &Path,
    original: &[u8],
) {
    // The normal path stays bounded. Inspection alone must not resolve intent.
    let pending = || assert_eq!(pending_operation(&state.database, prior), Some(operation));
    assert!(reconcile(state, prior, operation).is_none());
    assert!(inspect_oversized(state, prior, Uuid::new_v4()).is_none());
    let proof = inspect_oversized(state, prior, operation).unwrap();
    assert_eq!(proof.bytes, original.len() as u64);
    assert_eq!(proof.sha256, hash(original));
    assert!(fs::read(path).unwrap() == original);
    pending();

    // Only the fixture changes the destination. Corrupt shape and a valid
    // application for a different target must both retain the exact marker.
    let text = std::str::from_utf8(original).unwrap();
    for changed in [
        text.replacen("\"contexts\":", "\"missing\":", 1),
        text.replacen(
            "33333333-3333-4333-8333-333333333333",
            "99999999-9999-4999-8999-999999999999",
            1,
        ),
        text.replacen("\"application\":", "\"Application\":{},\"application\":", 1),
    ] {
        assert_ne!(hash(changed.as_bytes()), proof.sha256);
        write_checkpoint(path, changed.as_bytes());
        assert!(inspect_oversized(state, prior, operation).is_none());
        assert!(resolve_oversized(state, prior, &proof).is_none());
        assert!(fs::read(path).unwrap() == changed.as_bytes());
        pending();
    }

    // Same projection and length, different digest (hex escapes are case-insensitive).
    let changed = text.replacen("\\u00E9", "\\u00e9", 1);
    write_checkpoint(path, changed.as_bytes());
    let other = inspect_oversized(state, prior, operation).unwrap();
    assert_ne!(proof.sha256, other.sha256);
    assert_eq!(proof.bytes, other.bytes);
    assert!(resolve_oversized(state, prior, &proof).is_none());
    pending();

    // Valid JSON with the exact original projection, at and beyond recovery's cap.
    let mut padded = original.to_vec();
    padded.resize(MAX_RECOVERY_STATE as usize, b' ');
    write_checkpoint(path, &padded);
    let at_limit = inspect_oversized(state, prior, operation).unwrap();
    assert_eq!(at_limit.bytes, MAX_RECOVERY_STATE);
    padded.push(b' ');
    write_checkpoint(path, &padded);
    assert!(inspect_oversized(state, prior, operation).is_none());
    assert!(resolve_oversized(state, prior, &at_limit).is_none());
    assert!(fs::read(path).unwrap() == padded);
    pending();

    write_checkpoint(path, original);
    assert_eq!(
        inspect_pending_application(state, prior.project())
            .unwrap()
            .resolve(state, async |message| {
                assert!(message.contains(&proof.sha256));
                true
            })
            .await,
        Some(Reconciliation::MatchesProjection)
    );
    assert!(resolve_oversized(state, prior, &proof).is_none());
    assert!(fs::read(path).unwrap() == original);
    eprintln!("legacy projection matched {} bytes sha256={} (read-only inspection, explicit marker resolution, no receipt)", proof.bytes, proof.sha256);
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
    let script = std::str::from_utf8(&producer.0[0]).unwrap();
    assert!(script
        .lines()
        .any(|line| line.trim() == format!("$maximumAdoptionBytes = {MAX_STATE}")));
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
    for (op, before, projected) in [
        ("stale", "absent", "expected"),
        ("0", "other", "expected"),
        ("0", "absent", "other"),
    ] {
        assert!(!db
            .resolve_inspected_adoption(first, op, before, projected)
            .unwrap());
    }
    assert!(db
        .resolve_inspected_adoption(first, "0", "absent", "expected")
        .unwrap());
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

pub(in crate::application_ownership) async fn host_recovery(
    state: &crate::AppState,
    project: &str,
    operation: Uuid,
    unchanged: impl Fn(),
) {
    assert!(inspect_pending_application(state, "foreign").is_none());
    let inspect = || inspect_pending_application(state, project).unwrap();
    assert!(inspect()
        .resolve(state, async |message| {
            assert!(message.contains(&operation.to_string()));
            unchanged();
            false
        })
        .await
        .is_none());
    let (late, response) = tokio::sync::oneshot::channel();
    let mut abandoned =
        Box::pin(inspect().resolve(state, async |_| response.await.unwrap_or(false)));
    tokio::select! {
        biased;
        _ = &mut abandoned => panic!("resolved before confirmation"),
        _ = tokio::task::yield_now() => {}
    }
    drop(abandoned);
    assert!(late.send(true).is_err());
    unchanged();
    let stale = inspect();
    let expired = PendingInspection {
        issued: Instant::now() - REVIEW_LIFETIME,
        ..inspect()
    };
    assert!(expired
        .resolve(state, async |_| panic!("expired"))
        .await
        .is_none());
    unchanged();
    assert_eq!(
        inspect()
            .resolve(state, async |_| {
                unchanged();
                true
            })
            .await,
        Some(Reconciliation::Unchanged)
    );
    assert!(stale
        .resolve(state, async |_| panic!("stale"))
        .await
        .is_none());
    assert!(inspect_pending_application(state, project).is_none());
}

pub(in crate::application_ownership) async fn missing_provision(
    state: &crate::AppState,
    request: &ReviewRequest,
    digest: &str,
    database_path: &Path,
    initial: &[u8],
) {
    let root = &request.project_path;
    let env = &request.environment;
    let target = registered_target(&state.database, root, env).unwrap();
    let binding = target.adoption_binding(root);
    assert!(target.adoption.is_none());
    let path = Path::new(root).join(".azure").join(env).join(STATE);
    let stamp = || {
        let meta = path.metadata().unwrap();
        (
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec(),
            fs::read(&path).unwrap(),
        )
    };
    let checkpoint = stamp();
    assert_eq!(checkpoint.3, initial);
    let database_files = || {
        [
            Some(fs::read(database_path).unwrap()),
            fs::read(database_path.with_extension("sqlite-wal")).ok(),
        ]
    };
    let before = database_files();
    {
        let active = state.application_reviews.0.lock().unwrap();
        let held = active.held.as_ref().unwrap();
        assert_eq!(active.reviewed, Some(held.handle));
        assert_eq!(held.receipt_digest, digest);
        assert_eq!(held.binding.target, target);
        assert!(held.is_current());
        assert!(
            checkpoint::projected(initial, &target, held.application_id, &held.endpoint_host)
                .is_some()
        );
    }
    let unchanged = || {
        assert!(state.application_reviews.0.lock().unwrap().held.is_none());
        assert_eq!(process::tests::spawn_attempts(root), 0);
        assert!(state.database.adoption_status(&binding).unwrap().is_none());
        assert_eq!(database_files(), before);
        assert_eq!(stamp(), checkpoint);
        assert!(state.environment_writes.try_lock().is_ok());
        assert!(state.operations.begin_preparation().is_ok());
        assert!(Project::acquire(root, env).is_some());
    };
    assert!(matches!(
        adopt_held(state, request, digest, None, async |_| panic!(
            "unexpected confirmation"
        ))
        .await,
        Outcome::FailedBeforeCommit
    ));
    unchanged();
    // Even a genuine provision cannot replay the consumed review.
    let provision = process::tests::provision();
    assert!(matches!(
        adopt_held(state, request, digest, Some(provision), async |_| panic!(
            "replayed review"
        ))
        .await,
        Outcome::FailedBeforeCommit
    ));
    unchanged();
    eprintln!("missing provision and provisioned replay: failedBeforeCommit, no confirmation, marker or worker spawn, unchanged checkpoint and journal");
}

pub(in crate::application_ownership) async fn host_action(
    state: &crate::AppState,
    request: &ReviewRequest,
    digest: &str,
    database_path: &Path,
    approve: Option<bool>,
    prompt: impl FnOnce(),
) {
    let enroll = || async { Some(process::tests::provision()) };
    let root = &request.project_path;
    let env = &request.environment;
    let target = registered_target(&state.database, root, env).unwrap();
    let path = Path::new(root).join(".azure").join(env).join(STATE);
    let db = Database::open(database_path).unwrap();
    assert!(matches!(
        adopt_existing_application(state, request, "forged", enroll(), async |_| panic!(
            "forged"
        ))
        .await,
        Ok(Outcome::FailedBeforeCommit)
    ));
    assert!(
        adopt_existing_application(state, request, digest, async { None }, async |_| {
            panic!("missing runtime reached the dialog")
        })
        .await
        .is_err()
    );
    assert_eq!(process::tests::spawn_attempts(root), 0);
    let (opened, ready) = tokio::sync::oneshot::channel();
    let (late, response) = tokio::sync::oneshot::channel();
    let mut action = Box::pin(adopt_existing_application(
        state,
        request,
        digest,
        enroll(),
        async |message| {
            assert!(message.contains("Graph operator:"));
            prompt();
            opened.send(()).unwrap();
            response.await.unwrap_or(false)
        },
    ));
    tokio::select! {
        biased;
        _ = &mut action => panic!("adoption terminated before the decision"),
        result = ready => result.unwrap(),
    }
    assert!(state.environment_writes.try_lock().is_err());
    assert!(state.operations.begin_preparation().is_err());
    assert!(Project::acquire(root, env).is_none());
    let outcome = if let Some(decision) = approve {
        late.send(decision).unwrap();
        Some(action.await.unwrap())
    } else {
        drop(action);
        assert!(late.send(true).is_err());
        None
    };
    assert!(state.environment_writes.try_lock().is_ok());
    assert!(state.operations.begin_preparation().is_ok());
    assert!(Project::acquire(root, env).is_some());
    let current = registered_target(&db, root, env).unwrap();
    let journal = current.adoption.as_ref().unwrap();
    assert!(journal.before.is_none() && journal.projected.is_none());
    match (approve, outcome) {
        (None, None) | (Some(false), Some(Outcome::Declined)) => {
            assert_eq!(current, target);
            assert!(!path.exists());
        }
        (
            Some(true),
            Some(Outcome::OwnershipRecorded {
                receipt,
                historical_receipt,
            }),
        ) => {
            assert_eq!(target.object_id, receipt.application_object_id);
            assert_eq!(
                target.expected_application_id,
                Some(receipt.application_client_id)
            );
            assert_eq!(uuid(&journal.operation), Some(receipt.operation_id));
            assert_ne!(target.adoption, current.adoption);
            assert_eq!(hash(&fs::read(&path).unwrap()), receipt.state_sha256);
            assert_eq!(receipt.ownership_source, "explicitAdoption");
            let stored = state
                .database
                .latest_application_ownership_receipt(&current.adoption_binding(root))
                .unwrap()
                .unwrap();
            HistoricalOwnershipReceipt::inspect(&stored, &current).unwrap();
            assert_eq!(
                serde_json::from_str::<Value>(&stored).unwrap(),
                serde_json::to_value(historical_receipt).unwrap()
            );
            eprintln!("host issued one provisioned worker, verified checkpoint digest and resolved matching journal marker");
        }
        _ => panic!("unexpected host outcome"),
    }
    assert!(matches!(
        adopt_existing_application(state, request, digest, enroll(), async |_| panic!("replay"))
            .await,
        Ok(Outcome::FailedBeforeCommit)
    ));
    assert_eq!(
        process::tests::spawn_attempts(root),
        usize::from(approve == Some(true))
    );
    assert!(state.application_reviews.0.lock().unwrap().held.is_none());
}

#[test]
fn adoption_receipt_completion_is_atomic_and_survives_reopen() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("adoption-receipts.sqlite");
    let db = Database::open(&path).unwrap();
    assert!(db
        .begin_adoption("target", None, "nonce", "absent", "projection")
        .unwrap());
    assert!(!db
        .complete_adoption("target", "foreign", "receipt")
        .unwrap());
    assert!(db
        .latest_application_ownership_receipt("target")
        .unwrap()
        .is_none());
    assert!(db.complete_adoption("target", "nonce", "receipt").unwrap());
    assert!(db
        .begin_adoption("foreign", None, "nonce", "absent", "projection")
        .unwrap());
    assert!(db
        .complete_adoption("foreign", "nonce", "replacement")
        .is_err());
    drop(db);

    let db = Database::open(&path).unwrap();
    assert_eq!(
        db.latest_application_ownership_receipt("target")
            .unwrap()
            .as_deref(),
        Some("receipt")
    );
    assert!(db
        .adoption_status("target")
        .unwrap()
        .unwrap()
        .before
        .is_none());
    assert!(db
        .latest_application_ownership_receipt("foreign")
        .unwrap()
        .is_none());
    assert_eq!(
        db.adoption_status("foreign")
            .unwrap()
            .unwrap()
            .before
            .as_deref(),
        Some("absent")
    );
}
