use super::*;
use std::{cell::Cell, fs, io::Write, os::unix::fs::OpenOptionsExt};

pub(in crate::application_ownership) const SCENARIOS: [&str; 13] = [
    "busy",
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
    "success",
];
// One verification each, then zero, one or two fresh reads around the dialog.
pub(crate) const GRAPH_READS: usize = SCENARIOS.len() + 3 + 2 * (SCENARIOS.len() - 5);

struct Offline<'a> {
    scenario: &'a str,
    calls: Cell<usize>,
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
        if self.scenario == "success" && std::env::var_os("AZD_GUI_TEST_ADOPTION_PWSH").is_some() {
            return process::tests::real(producer, decision, operation, read, recheck);
        }
        // The producer owns the other lock. GUI must not take it recursively.
        let root = Path::new(&decision.project_root);
        let producer_lock = fs::File::open(root).unwrap();
        producer_lock.try_lock().unwrap();
        let path = root.join(".azure/dev").join(STATE);
        assert!(!path.exists());
        assert_eq!(decision.expected_state_sha256, "absent");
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
        assert!(!path.exists());
        match self.scenario {
            "failed-before" => return Some(Response::FailedBeforeCommit {}),
            "uncertain" => return Some(Response::CommitUncertain {}),
            "replay" => {
                assert!(!recheck(decision));
                return None;
            }
            "false-success" | "wrong-hash" | "success" => {}
            _ => panic!("unexpected producer entry"),
        }
        let bytes = serde_json::to_vec(&json!({
            "schemaVersion":"1.1","tenantId":decision.tenant_id,
            "contexts":{},"conditionalAccessPolicies":{},"appliedRoleRules":{},"pendingRoleRules":{},
            "optionalResources":{"sessionRevocation":{"application":{
                "objectId":decision.object_id, "clientId":decision.client_id,
                "configurationState":"configured","ownershipSource":"explicitAdoption",
                "identifierUri":format!("api://{}/{}",decision.hostname,decision.client_id)
            }}}
        })).unwrap();
        if self.scenario != "false-success" {
            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&path)
                .unwrap();
            file.write_all(&bytes).unwrap();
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

pub(in crate::application_ownership) async fn exercise(
    scenario: &str,
    state: &crate::AppState,
    sessions: &GraphSessions,
    mut receipt: ReviewReceipt,
    before_prompt: impl FnOnce(),
) {
    let prior = receipt.prior.clone().unwrap();
    let root = prior.project();
    let path = Path::new(root).join(".azure/dev").join(STATE);
    let busy = (scenario == "busy").then(|| Project::acquire(root, "dev").unwrap());
    if scenario == "expired" {
        receipt.issued = Instant::now() - REVIEW_LIFETIME;
    }
    let transport = Offline {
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
            assert!(!path.exists());
            for value in [
                root,
                prior.workflow().0,
                prior.deployment(),
                "operator@example.test",
                "example.logic.azure.com",
                "absent",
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
    assert!(state.operations.is_idle().await);
    assert!(state.environment_writes.try_lock().is_ok());
    assert_eq!(prompted, !matches!(scenario, "busy" | "expired"));
    let entered = !matches!(
        scenario,
        "busy" | "expired" | "decline" | "state-drift" | "arm-drift" | "graph-drift"
    );
    assert_eq!(transport.calls.get(), usize::from(entered));
    match (scenario, outcome) {
        ("decline" | "wrong-decision", Outcome::Declined)
        | (
            "busy" | "expired" | "state-drift" | "arm-drift" | "graph-drift" | "failed-before",
            Outcome::FailedBeforeCommit,
        )
        | ("uncertain" | "replay" | "false-success" | "wrong-hash", Outcome::CommitUncertain) => {}
        ("success", Outcome::OwnershipRecorded { receipt }) => {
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
    if path.exists() {
        assert!(matches!(scenario, "state-drift" | "wrong-hash" | "success"));
        fs::remove_file(path).unwrap();
    }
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
