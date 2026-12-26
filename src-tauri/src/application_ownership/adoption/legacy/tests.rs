//! Faults at the GUI boundary. The measured PIM process is the only writer.
use super::*;
use std::{cell::Cell, fs};

struct Fault<'a, W> {
    inner: &'a W,
    case: &'static str,
    database: &'a Database,
    consumed: Cell<bool>,
}
impl<W: Checkpoint> Checkpoint for Fault<'_, W> {
    fn apply(
        &self,
        producer: &Producer,
        d: &Decision,
        nonce: Uuid,
        read: &mut dyn FnMut(&Decision) -> Option<Value>,
        guard: &mut dyn FnMut(&Decision) -> bool,
    ) -> Option<Response> {
        assert_eq!(
            serde_json::to_value(d).unwrap().as_object().unwrap().len(),
            20
        );
        assert_eq!(d.expected_state_sha256, "absent");
        assert!(d.approved);
        if self.case == "reordered" {
            assert!(!guard(d));
            assert!(read(d).is_none());
            return None;
        }
        let mut result = self.inner.apply(
            producer,
            d,
            nonce,
            &mut |snapshot| {
                let mut evidence = read(snapshot)?;
                assert_eq!(evidence.as_object().unwrap().len(), 16);
                assert_eq!(evidence["legacy"][LEGACY_OBJECT], d.object_id.to_string());
                assert_eq!(evidence["legacy"][LEGACY_CLIENT], d.client_id.to_string());
                if self.case == "duplicate" {
                    evidence["application"]["API"] = evidence["application"]["api"].clone();
                }
                if self.case == "extra" {
                    evidence["application"]["api"]["unexpected"] = json!(true);
                }
                if self.case == "changed" {
                    evidence["workflow"]["identity"]["principalId"] = json!(Uuid::new_v4());
                }
                Some(evidence)
            },
            &mut |snapshot| {
                assert!(pending(self.database, &d.project_root, &d.environment).unwrap());
                assert!(guard(snapshot));
                self.consumed.set(true);
                true
            },
        );
        if self.case == "lost" {
            assert!(matches!(result, Some(Response::OwnershipRecorded { .. })));
            return None;
        }
        if self.case == "receipt" {
            let Some(Response::OwnershipRecorded { receipt }) = &mut result else {
                panic!()
            };
            receipt.ownership_source = "explicitAdoption".into();
        }
        result
    }
}

#[test]
fn duplicate_provider_fields_and_renderer_authority_are_rejected() {
    for raw in [r#"{"api":{"x":1,"X":2}}"#, r#"{"id":"a","\u0069d":"b"}"#] {
        assert!(!unique(raw.as_bytes()));
    }
    for key in [
        "approved",
        "legacy",
        "operatorAccount",
        "reviewedRevision",
        "projectRoot",
        "previewHandle",
    ] {
        assert!(serde_json::from_value::<ReviewRequest>(json!({
            "projectPath":"/test","environment":"dev","contextDigest":"a".repeat(64),(key):true
        }))
        .is_err());
    }
    assert!(!available());
}

#[test]
#[ignore = "requires offline measured PIM migration fixture and PowerShell"]
fn legacy_pipe_faults_fence_restart_and_changed_ids() {
    for case in [
        "reordered",
        "extra",
        "duplicate",
        "changed",
        "lost",
        "receipt",
    ] {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let path = project.to_str().unwrap();
        fs::create_dir_all(project.join(".azure/dev")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        for name in [".azure", ".azure/dev"] {
            fs::set_permissions(project.join(name), fs::Permissions::from_mode(0o700)).unwrap();
        }
        writer::fixture(path);
        let db_file = root.path().join("test.sqlite");
        let db = Database::open(&db_file).unwrap();
        let app: GraphApplication =
            serde_json::from_value(crate::application_ownership::tests::application_body())
                .unwrap();
        let subscription_id = Uuid::new_v4();
        let workflow=format!("/subscriptions/{subscription_id}/resourcegroups/rg-fixture/providers/microsoft.logic/workflows/example");
        let mut target = Target {
            adoption: None,
            tenant_id: Uuid::new_v4(),
            subscription_id,
            object_id: app.id,
            expected_application_id: Some(app.app_id),
            resource_group: "rg-fixture".into(),
            source_contract_digest: "a".repeat(64),
            inputs_digest: "b".repeat(64),
            target_resource_digest: "c".repeat(64),
            environment: "dev".into(),
            environment_modified: 1,
        };
        let (producer, worker) = Provision::migration_fixture().issue().unwrap();
        let proxy = Fault {
            case,
            inner: &worker,
            database: &db,
            consumed: Cell::new(false),
        };
        let op = Uuid::new_v4();
        let deadline =
            crate::timestamp::from_system_time(SystemTime::now() + REVIEW_LIFETIME).unwrap();
        let review = Review {
            path,
            target: &target,
            app,
            host: "example.logic.azure.com".into(),
            workflow: &workflow,
            principal: Uuid::new_v4(),
            deployment: "dev-prior",
            revision: &"a".repeat(40),
            sequence: 1,
            account: "operator@example.test",
            operator: &"d".repeat(64),
            generation: Uuid::new_v4(),
            expires: format!("{}Z", &deadline[..19]),
            nonce: op,
        };
        let vacancy = Vacant::acquire(&db, path, &target).unwrap();
        let result = vacancy.commit(review, &producer, &proxy, || true, || true, || true);
        assert_eq!(result, json!({"outcome":"commitUncertain"}));
        let written = matches!(case, "lost" | "receipt");
        assert_eq!(proxy.consumed.get(), written);
        assert_eq!(
            project.join(".azure/dev/azd-pim-state.json").exists(),
            written
        );
        assert_eq!(attempts(path), usize::from(case != "reordered"));
        drop(vacancy);
        drop(db);
        let reopened = Database::open(&db_file).unwrap();
        assert!(pending(&reopened, path, "dev").unwrap());
        assert!(reopened
            .latest_application_ownership_receipt(&journal(path, "dev"))
            .unwrap()
            .is_none());
        target.object_id = Uuid::new_v4();
        assert!(Vacant::acquire(&reopened, path, &target).is_none());
        eprintln!(
            "fault {case}: authority granted = {written}, no receipt, persistent fence, no retry"
        );
    }
}
