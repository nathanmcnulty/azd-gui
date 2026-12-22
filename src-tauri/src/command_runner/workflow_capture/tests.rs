use super::*;
use crate::{
    command_runner::{spawn_native_operation, OperationEvents, OperationLaunch, OperationManager},
    models::{CatalogEntry, ExecutionTarget, ProjectSummary, ProjectTemplateSnapshot},
};
use serde_json::{json, Value};
use std::{fs, path::PathBuf, sync::Mutex, time::Duration};

const REVISION: &str = "97054a7c8bb67c4a4de52caccb68442c1e1ce769";
const SAVED_TARGET: &str = "AZD_GUI_AZURE_CLOUD=AzureCloud\nAZURE_TENANT_ID=11111111-1111-4111-8111-111111111111\nAZURE_SUBSCRIPTION_ID=22222222-2222-4222-8222-222222222222\nAZURE_RESOURCE_GROUP=rg-fixture\n";
const OUTPUT: &str = include_str!("../../../tests/fixtures/azd-pim-workflow-host-observation.json");
const WORKFLOW: &str = "/subscriptions/22222222-2222-4222-8222-222222222222/resourceGroups/rg-fixture/providers/Microsoft.Logic/workflows/pim-revoke-sessions-example";
const DEPLOYMENT: &str = "/subscriptions/22222222-2222-4222-8222-222222222222/resourceGroups/rg-fixture/providers/Microsoft.Resources/deployments/dev-fixture-01";
const PRINCIPAL: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
const APP_OBJECT: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
const APP_CLIENT: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";

fn saved_outputs() -> String {
    format!("{WORKFLOW_ID}={WORKFLOW}\n{WORKFLOW_PRINCIPAL}={PRINCIPAL}\n{APPLICATION_OBJECT_ID}={APP_OBJECT}\n{APPLICATION_CLIENT_ID}={APP_CLIENT}\n")
}
const EMIT: &str = concat!(
    "[Console]::Out.WriteLine('",
    include_str!("../../../tests/fixtures/azd-pim-workflow-host-observation.json"),
    "'); [Console]::Error.WriteLine('private fixture diagnostics'); exit 0"
);
const PARTIAL: &str = concat!(
    "[Console]::Out.WriteLine('",
    include_str!("../../../tests/fixtures/azd-pim-workflow-host-observation.json"),
    "'); [Console]::Error.WriteLine('synthetic failure after role linking'); exit 9"
);

struct Fixture {
    _root: tempfile::TempDir,
    database: Arc<Database>,
    project: ProjectSummary,
    snapshot: ProjectTemplateSnapshot,
    operations: OperationManager,
}

impl Fixture {
    fn new() -> Self {
        Self::with_revision(REVISION)
    }

    fn with_revision(revision: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let database = Arc::new(Database::open(&root.path().join("state.sqlite")).unwrap());
        let project_path = root.path().join("project");
        let saved = project_path.join(".azure/dev");
        fs::create_dir_all(&saved).unwrap();
        fs::create_dir_all(project_path.join(".azure/other")).unwrap();
        fs::write(
            saved.join(".env"),
            format!("{SAVED_TARGET}{}", saved_outputs()),
        )
        .unwrap();
        let path = fs::canonicalize(project_path)
            .unwrap()
            .display()
            .to_string();
        let project = ProjectSummary {
            id: "project-fixture".into(),
            name: "Fixture".into(),
            path,
            environment: Some("dev".into()),
            template_id: Some("pim-fixture".into()),
            revision: Some(revision.into()),
            last_operation: None,
            state: "ready".into(),
        };
        let entry: CatalogEntry = serde_json::from_value(json!({
            "id":"pim-fixture","title":"Fixture","description":"","summary":"","repository":REPOSITORY,
            "commit":revision,"tags":[],"platforms":["windows"],"trusted":true,
            "manifest":{
                "schemaVersion":"1.0","prerequisites":[],"connections":[],
                "applicationOwnership":{"kind":"verifier","provider":"entra-application-registration","objectIdField":"object"},
                "configuration":{"groups":[{"id":"ownership","title":"Ownership","fields":[
                    {"id":"object","environmentVariable":"AZD_PIM_REVOCATION_APPLICATION_OBJECT_ID","type":"entraObject","label":"Application object ID"}
                ]}]}
            }
        })).unwrap();
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        database.upsert_project(&project).unwrap();
        database.save_project_template(&project, &snapshot).unwrap();
        Self {
            _root: root,
            database,
            project,
            snapshot,
            operations: OperationManager::default(),
        }
    }

    fn saved(&self) -> PathBuf {
        Path::new(&self.project.path).join(".azure/dev/.env")
    }

    fn app_state(&self) -> crate::AppState {
        crate::AppState {
            database: self.database.clone(),
            operations: self.operations.clone(),
            environment_writes: Default::default(),
            application_reviews: Default::default(),
            template_cache: self._root.path().join("cache"),
            inspected_manifests: Default::default(),
            reviewed_contracts: Default::default(),
            catalog_reviews: Default::default(),
            execution_approvals: Default::default(),
            tool_install_approvals: Default::default(),
            graph_sessions: Default::default(),
            option_views: Default::default(),
        }
    }

    fn persistence(&self) -> OperationPersistence {
        OperationPersistence::with_context(
            self.database.clone(),
            self.project.path.clone(),
            crate::operation_evidence_context(&self.project, &self.snapshot, "dev"),
        )
    }

    fn launch(&self, capture: Capture, events: OperationEvents) -> AppResult<String> {
        spawn_native_operation(
            events,
            self.operations.clone(),
            "up".into(),
            OperationLaunch::ReviewedWorkflow(Box::new(capture)),
            Some(self.persistence()),
        )
    }

    fn assert_operation(&self, id: &str, state: &str) {
        let history = self.database.operation_history(&self.project.path).unwrap();
        assert!(history
            .iter()
            .any(|entry| entry.operation_id == id && entry.state == state));
    }
}

const PROVISION_VALUES: &str = concat!(
    "AZURE_LOCATION=westus2\n",
    "AZD_PIM_MODE=enforced\n",
    "AZD_PIM_ENABLE_SESSION_REVOCATION=true\n",
    "AZD_PIM_NOTIFICATION_MODE=none\n",
    "AZD_PIM_REVOCATION_FAILURE_BEHAVIOR=approve\n",
);

fn approved_provision_target() -> ExecutionTarget {
    ExecutionTarget {
        tenant_id: Some("11111111-1111-4111-8111-111111111111".into()),
        subscription_id: Some("22222222-2222-4222-8222-222222222222".into()),
        resource_group: Some("rg-fixture".into()),
        location: Some("westus2".into()),
    }
}

fn capture_provision_inputs(
    fixture: &Fixture,
    target: &ExecutionTarget,
) -> AppResult<provision_inputs::SavedProvisionInputs> {
    let persistence = fixture.persistence();
    provision_inputs::SavedProvisionInputs::capture(
        &fixture.database,
        &fixture.project.path,
        persistence.context.as_ref().unwrap(),
        target,
    )
}

#[test]
fn saved_provision_projection_fences_target_mode_scope_and_generation() {
    let fixture = Fixture::with_revision(super::super::workflow_producer::REVISION);
    let target = approved_provision_target();
    let original = format!("{SAVED_TARGET}{PROVISION_VALUES}{}", saved_outputs());
    let inputs = [
        (PROVISION_VALUES.replace("westus2", "eastus2"), "location"),
        (PROVISION_VALUES.replace("enforced", "plan"), "plan mode"),
        (
            PROVISION_VALUES.replace("=true", "=false"),
            "disabled revocation",
        ),
        (
            PROVISION_VALUES.replace("=none", "=polling"),
            "unapproved notification channel",
        ),
        (
            PROVISION_VALUES.replace("=approve", "=allow"),
            "invalid failure behavior",
        ),
        (
            format!("{PROVISION_VALUES}AZURE_ENV_NAME=other\n"),
            "different environment",
        ),
        (
            format!(
                "{PROVISION_VALUES}AZD_PIM_REVOCATION_ALERT_ACTION_GROUP_RESOURCE_ID=foreign\n"
            ),
            "unapproved action group",
        ),
        (
            format!("{PROVISION_VALUES}AZURE_LOCATION=westus2\n"),
            "duplicate location",
        ),
    ];
    for (values, case) in inputs {
        fs::write(fixture.saved(), format!("{SAVED_TARGET}{values}")).unwrap();
        assert!(
            capture_provision_inputs(&fixture, &target).is_err(),
            "{case}"
        );
    }
    for (field, value) in [
        ("tenant", "33333333-3333-4333-8333-333333333333"),
        ("subscription", "33333333-3333-4333-8333-333333333333"),
        ("resource group", "rg-other"),
    ] {
        fs::write(fixture.saved(), &original).unwrap();
        let mut foreign = target.clone();
        match field {
            "tenant" => foreign.tenant_id = Some(value.into()),
            "subscription" => foreign.subscription_id = Some(value.into()),
            "resource group" => foreign.resource_group = Some(value.into()),
            _ => unreachable!(),
        }
        assert!(
            capture_provision_inputs(&fixture, &foreign).is_err(),
            "{field}"
        );
    }

    // Evidence retains the saved spelling while review normalizes the UUIDs
    // and region. Both identify the same approved Azure target.
    let canonical = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    let upper = canonical.to_uppercase();
    fs::write(
        fixture.saved(),
        original
            .replace("11111111-1111-4111-8111-111111111111", &upper)
            .replace("westus2", "WESTUS2"),
    )
    .unwrap();
    let mut context = fixture.persistence().context.unwrap();
    context.tenant_id = Some(upper);
    let mut differently_cased = target.clone();
    differently_cased.tenant_id = Some(canonical.into());
    assert!(provision_inputs::SavedProvisionInputs::capture(
        &fixture.database,
        &fixture.project.path,
        &context,
        &differently_cased,
    )
    .is_ok());

    fs::write(fixture.saved(), &original).unwrap();
    let approved = capture_provision_inputs(&fixture, &target).unwrap();
    approved.recheck(&fixture.persistence()).unwrap();
    fs::write(fixture.saved(), original.replace("=approve", "=deny")).unwrap();
    assert!(approved.recheck(&fixture.persistence()).is_err());
    fs::write(fixture.saved(), original).unwrap();
    let approved = capture_provision_inputs(&fixture, &target).unwrap();
    fixture
        .database
        .note_project_environment_edit(&fixture.project.path)
        .unwrap();
    assert!(approved.recheck(&fixture.persistence()).is_err());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires the staged pinned PIM installer resources and stock azd"]
fn stage_provision_inputs_read_back_in_stock_azd_without_importing_secrets_or_outputs() {
    use crate::command_runner::workflow_producer::{ProvisionProject, REVISION};
    use std::process::Command;

    let fixture = Fixture::with_revision(REVISION);
    let original = format!(
        "{SAVED_TARGET}{PROVISION_VALUES}{}AZURE_CLIENT_SECRET=fixture-secret\nAZD_PIM_TEAMS_WEBHOOK_URL=https://fixture.invalid/private\nAZD_PIM_CONFIRM_ENFORCED=true\n",
        saved_outputs()
    );
    fs::write(fixture.saved(), &original).unwrap();
    let inputs = capture_provision_inputs(&fixture, &approved_provision_target()).unwrap();
    let resources = PathBuf::from(std::env::var_os("AZD_GUI_WORKFLOW_RESOURCE_FIXTURE").unwrap());
    let project = ProvisionProject::from_installed_resources(&resources)
        .unwrap()
        .with_saved_inputs(inputs)
        .unwrap();
    project.verify_before_spawn(&fixture.persistence()).unwrap();
    let isolated = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::var_os("AZD_GUI_WORKFLOW_TEST_AZD").unwrap())
        .env_clear()
        .env("HOME", isolated.path())
        .env("AZD_CONFIG_DIR", isolated.path())
        .env("AZURE_DEV_COLLECT_TELEMETRY", "no")
        .current_dir(project.path())
        .args(["env", "get-values", "--no-prompt", "--output", "json"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stock azd rejected projected values: {output:?}"
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout).unwrap(),
        json!({
            "AZURE_ENV_NAME": "dev",
            "AZURE_TENANT_ID": "11111111-1111-4111-8111-111111111111",
            "AZURE_SUBSCRIPTION_ID": "22222222-2222-4222-8222-222222222222",
            "AZURE_RESOURCE_GROUP": "rg-fixture",
            "AZURE_LOCATION": "westus2",
            "AZD_PIM_MODE": "enforced",
            "AZD_PIM_ENABLE_SESSION_REVOCATION": "true",
            "AZD_PIM_NOTIFICATION_MODE": "none",
            "AZD_PIM_REVOCATION_FAILURE_BEHAVIOR": "approve"
        })
    );
    assert_eq!(fs::read_to_string(fixture.saved()).unwrap(), original);
    let staged = project.path().to_owned();
    let unexpected = staged.join(".azure/dev/extra.json");
    fs::write(&unexpected, "{}").unwrap();
    assert!(project.verify_before_spawn(&fixture.persistence()).is_err());
    fs::remove_file(unexpected).unwrap();
    fs::write(
        staged.join(".azure/config.json"),
        "{\"defaultEnvironment\":\"foreign\"}",
    )
    .unwrap();
    assert!(project.verify_before_spawn(&fixture.persistence()).is_err());
    drop(project);
    assert!(!staged.exists());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::test]
#[ignore = "requires the staged pinned PIM installer resources and PowerShell"]
async fn reviewed_deployment_uses_the_native_installer_stage_and_fences_source_drift() {
    use crate::command_runner::workflow_producer::{ProvisionProject, REVISION};
    use std::os::unix::fs::PermissionsExt;

    let resources = PathBuf::from(std::env::var_os("AZD_GUI_WORKFLOW_RESOURCE_FIXTURE").unwrap());
    for scenario in [
        "success",
        "drift",
        "foreign-dotenv",
        "registered-cwd",
        "seeded-success",
        "seeded-dotenv-drift",
        "saved-drift",
    ] {
        let mut stage = ProvisionProject::from_installed_resources(&resources).unwrap();
        let project = stage.path().to_path_buf();
        let fixture = Fixture::with_revision(REVISION);
        if matches!(
            scenario,
            "seeded-success" | "seeded-dotenv-drift" | "saved-drift"
        ) {
            fs::write(
                fixture.saved(),
                format!("{SAVED_TARGET}{PROVISION_VALUES}{}", saved_outputs()),
            )
            .unwrap();
            let inputs = capture_provision_inputs(&fixture, &approved_provision_target()).unwrap();
            stage = stage.with_saved_inputs(inputs).unwrap();
        }
        let marker = fixture._root.path().join("dispatched");
        let saved_before = fs::read(fixture.saved()).unwrap();
        let (mut candidate, receiver) = capture(&fixture, EMIT);
        candidate.producer_revision = REVISION;
        candidate.provision_project = Some(stage);

        let shim_dir = tempfile::tempdir().unwrap();
        let shim = shim_dir.path().join("azd");
        let locator = json!({"deploymentId": DEPLOYMENT, "layer": ""});
        fs::write(
            &shim,
            format!(
                "#!/bin/sh\nset -eu\n[ \"$1:$2:$3:$4\" = 'provision:--no-prompt:--environment:dev' ]\n\
                 [ -z \"${{HOME+x}}\" ]\n\
                 [ -z \"${{AZD_CONFIG_DIR+x}}\" ]\n\
                 test -f infra/main.bicep\n\
                 printf 'once' > \"$FIXTURE_MARKER\"\n\
                 printf '%s\\n' '{locator}' > \"$AZD_DEPLOYMENT_ID_FILE\"\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
        let input = project.join("infra/main.bicep");
        let foreign = project.join(".azure/dev/.env");
        let registered_env = fixture.saved();
        let original_registered = String::from_utf8(saved_before.clone()).unwrap();
        let (events, _) = record_events();
        let invocation = spawn_native_operation(
            Arc::new(move |event| {
                if event.state == "queued" {
                    match scenario {
                        "drift" => fs::write(&input, "source changed after reservation").unwrap(),
                        "foreign-dotenv" => {
                            fs::create_dir_all(foreign.parent().unwrap()).unwrap();
                            fs::write(&foreign, "AZURE_ENV_NAME=foreign\n").unwrap();
                        }
                        "seeded-dotenv-drift" => {
                            fs::write(&foreign, "AZURE_ENV_NAME=foreign\n").unwrap()
                        }
                        "saved-drift" => fs::write(
                            &registered_env,
                            original_registered.replace("=approve", "=deny"),
                        )
                        .unwrap(),
                        _ => {}
                    }
                }
                events(event);
            }),
            fixture.operations.clone(),
            "provision".into(),
            OperationLaunch::ReviewedDeployment {
                azd_executable: shim,
                azd: CommandSpec::new(
                    Executable::Azd,
                    ["provision", "--no-prompt", "--environment", "dev"],
                )
                .cwd(if scenario == "registered-cwd" {
                    Path::new(&fixture.project.path)
                } else {
                    &project
                })
                .env("FIXTURE_MARKER", marker.to_str().unwrap()),
                capture: Box::new(candidate),
            },
            Some(fixture.persistence()),
        );
        if scenario == "registered-cwd" {
            assert!(invocation.is_err());
            assert!(result(receiver).await.is_none());
            assert!(!project.exists());
            assert!(!marker.exists());
            assert!(fixture
                .database
                .operation_history(&fixture.project.path)
                .unwrap()
                .is_empty());
            continue;
        }
        let operation = invocation.unwrap();
        let receipt = result(receiver).await;
        tokio::time::timeout(Duration::from_secs(2), async {
            while project.exists() || !fixture.operations.is_idle().await {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        if scenario != "saved-drift" {
            assert_eq!(fs::read(fixture.saved()).unwrap(), saved_before);
        }
        assert!(!project.exists());
        if !matches!(scenario, "success" | "seeded-success") {
            assert!(receipt.is_none());
            assert!(!marker.exists());
            fixture.assert_operation(&operation, "failed");
        } else {
            assert_eq!(fs::read_to_string(marker).unwrap(), "once");
            let mut receipt =
                receipt.unwrap_or_else(|| panic!("{scenario} did not produce a receipt"));
            assert_eq!(receipt.deployment_id, DEPLOYMENT.to_ascii_lowercase());
            assert_eq!(
                receipt.current_hostname(&fixture.database),
                Some("example.logic.azure.com")
            );
            fixture.assert_operation(&operation, "succeeded");
        }
    }
}

#[test]
fn capture_rejects_ambient_authentication_before_either_child_preparation() {
    let revision = super::super::workflow_producer::REVISION;
    let fixture = Fixture::with_revision(revision);
    let persistence = fixture.persistence();
    let (mut candidate, _) = capture(&fixture, EMIT);
    candidate.producer_revision = revision;
    candidate.readback.fixture = None;
    let existing_locator = candidate.readback._directory.path().to_owned();

    let mut azd = CommandSpec::new(
        Executable::Azd,
        ["provision", "--no-prompt", "--environment", "dev"],
    );
    assert!(matches!(
        candidate.attach_deployment("provision", Some(&persistence), &mut azd),
        Err(AppError::Invalid(reason)) if reason.contains("owned same-user hook")
    ));
    assert!(azd.environment.is_empty());
    assert_eq!(candidate.readback._directory.path(), existing_locator);

    assert!(matches!(
        candidate.prepare("provision", Some(&persistence)),
        Err(AppError::Invalid(reason)) if reason.contains("owned same-user hook")
    ));
    assert!(candidate.readback.locator.is_some());
}

fn capture(fixture: &Fixture, script: impl Into<String>) -> (Capture, oneshot::Receiver<Receipt>) {
    let script = script.into();
    let output: Observation = serde_json::from_str(OUTPUT).unwrap();
    let (completion, receiver) = oneshot::channel();
    let mut readback = azd_readback(
        fixture.persistence().context.unwrap(),
        format!("{}\n", json!({"deploymentId": DEPLOYMENT,"layer": ""})).as_bytes(),
    );
    readback.fixture = Some(ReadbackFixture {
        responses: [
            subscription_result().to_string().into_bytes(),
            arm_result(&output.workflow_resource_id)
                .to_string()
                .into_bytes(),
            workflow_identity(WORKFLOW, PRINCIPAL),
            projected_callback(&output.hostname),
        ],
    });

    (
        Capture {
            producer_revision: REVISION,
            producer_sha256: hex::encode(Sha256::digest(script.as_bytes())),
            script,
            provision_project: None,
            readback,
            completion,
            #[cfg(windows)]
            offline_powershell: None,
        },
        receiver,
    )
}

fn azd_readback(context: OperationEvidenceContext, bytes: &[u8]) -> DeploymentReadback {
    let mut spec = CommandSpec::new(Executable::Azd, ["provision"])
        .env("azd_deployment_id_file", "untrusted-path");
    let readback = DeploymentReadback::attach_to_azd(&mut spec, context).unwrap();
    let [(key, path)] = spec.environment.as_slice() else {
        panic!("expected only the owned deployment locator");
    };
    assert_eq!(key, AZD_DEPLOYMENT_ID_FILE);
    assert_eq!(
        Path::new(path).parent().unwrap(),
        readback._directory.path()
    );
    // Match azd's truncate-and-write behavior through its child environment.
    fs::write(path, bytes).unwrap();
    readback
}

fn subscription_result() -> Value {
    json!({
        "subscriptionId": "22222222-2222-4222-8222-222222222222",
        "tenantId": "11111111-1111-4111-8111-111111111111",
        "state": "Enabled"
    })
}

fn projected_callback(host: &str) -> Vec<u8> {
    json!({
        "basePath": format!("https://{host}/workflows/synthetic/triggers/manual/paths/invoke")
    })
    .to_string()
    .into_bytes()
}

fn replace_arm_response(candidate: &mut Capture, workflow: &str) {
    let responses = &mut candidate.readback.fixture.as_mut().unwrap().responses;
    responses[1] = arm_result(workflow).to_string().into_bytes();
    responses[2] = workflow_identity(workflow, PRINCIPAL);
}

fn arm_result(workflow_id: &str) -> Value {
    json!({
        "id": DEPLOYMENT,
        "properties": {
            "provisioningState": "Succeeded",
            "outputs": {
                (WORKFLOW_ID): { "type": "String", "value": workflow_id },
                (WORKFLOW_PRINCIPAL): { "type": "String", "value": PRINCIPAL }
            }
        }
    })
}

fn workflow_identity(workflow: &str, principal: &str) -> Vec<u8> {
    json!({"id": workflow, "principalId": principal})
        .to_string()
        .into_bytes()
}

#[test]
fn only_azd_receives_a_fresh_locator_and_the_operation_cleans_it_up() {
    let fixture = Fixture::new();
    let context = fixture.persistence().context.unwrap();
    let mut other = CommandSpec::new(Executable::AzureCli, ["version"]);
    assert!(DeploymentReadback::attach_to_azd(&mut other, context.clone()).is_err());
    assert!(other.environment.is_empty());

    let mut command = CommandSpec::new(Executable::Azd, ["provision"]);
    let mut first = DeploymentReadback::attach_to_azd(&mut command, context.clone()).unwrap();
    let first_path = PathBuf::from(&command.environment[0].1);
    assert_eq!(fs::metadata(&first_path).unwrap().len(), 0);
    let second = DeploymentReadback::attach_to_azd(&mut command, context.clone()).unwrap();
    let second_path = PathBuf::from(&command.environment[0].1);
    assert_ne!(first_path, second_path);
    assert!(first.take_locator(&context).is_err());

    drop(first);
    assert!(!first_path.exists());
    assert!(second_path.is_file());
    drop(second);
    assert!(!second_path.exists());
}

#[cfg(windows)]
#[test]
fn windows_locator_has_a_protected_user_acl_and_blocks_path_replacement() {
    let fixture = Fixture::new();
    let context = fixture.persistence().context.unwrap();
    let mut command = CommandSpec::new(Executable::Azd, ["provision"]);
    let mut readback = DeploymentReadback::attach_to_azd(&mut command, context.clone()).unwrap();
    let path = PathBuf::from(&command.environment[0].1);
    let parent = path.parent().unwrap();
    let moved = parent.join("moved.ndjson");
    let replacement = parent.join("replacement.ndjson");
    fs::write(&replacement, b"replacement").unwrap();

    assert!(fs::rename(&path, &moved).is_err());
    assert!(fs::rename(&replacement, &path).is_err());
    assert!(fs::remove_file(&path).is_err());

    let pwsh = super::super::resolve_system_executable("pwsh").unwrap();
    let output = std::process::Command::new(pwsh)
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            r#"
                $ErrorActionPreference = 'Stop'
                $user = [Security.Principal.WindowsIdentity]::GetCurrent().User
                $acl = Get-Acl -LiteralPath $env:AZD_GUI_LOCATOR_FIXTURE
                $sidType = [Security.Principal.SecurityIdentifier]
                $rules = @($acl.GetAccessRules($true, $true, $sidType))
                if (-not $acl.AreAccessRulesProtected -or
                    $acl.GetOwner($sidType).Value -ne $user.Value -or
                    $rules.Count -ne 1 -or $rules[0].IsInherited -or
                    $rules[0].IdentityReference.Value -ne $user.Value -or
                    $rules[0].AccessControlType -ne 'Allow' -or
                    $rules[0].FileSystemRights -ne 'FullControl') {
                    throw 'Deployment locator ACL does not restrict access to the current user.'
                }
            "#,
        ])
        .env("AZD_GUI_LOCATOR_FIXTURE", &path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    // The intended same-user child can still truncate and write.
    fs::write(
        &path,
        format!("{}\n", json!({"deploymentId": DEPLOYMENT, "layer": ""})),
    )
    .unwrap();
    assert_eq!(
        readback.take_locator(&context).unwrap(),
        DEPLOYMENT.to_ascii_lowercase()
    );
}

#[test]
fn deployment_locator_rejects_foreign_and_ambiguous_records_and_is_single_use() {
    let fixture = Fixture::new();
    let context = fixture.persistence().context.unwrap();
    let readback = |locator: &str| azd_readback(context.clone(), locator.as_bytes());
    let locator = format!("{}\n", json!({"deploymentId": DEPLOYMENT,"layer": ""}));
    let mut single_use = readback(&locator);
    assert_eq!(
        single_use.take_locator(&context).unwrap(),
        DEPLOYMENT.to_ascii_lowercase()
    );
    assert!(single_use.take_locator(&context).is_err());

    for record in [
        String::new(),
        locator.trim_end().to_owned(),
        locator.repeat(2),
        format!("{}{}", " ".repeat(LIMIT), locator),
        locator.replace("\"layer\":\"\"", "\"layer\":\"hostile-layer\""),
        locator.replace("22222222", "66666666"),
        locator.replace("/resourceGroups/rg-fixture", ""),
        locator.replace("/resourceGroups/rg-fixture", "/resourceGroups/rg-foreign"),
        locator.replace("dev-fixture-01", ".."),
        locator.replace("dev-fixture-01", "dev-fixture-01?name=foreign"),
    ] {
        assert!(
            readback(&record).take_locator(&context).is_err(),
            "{record}"
        );
    }
    let mut foreign = context.clone();
    foreign.tenant_id = Some("44444444-4444-4444-8444-444444444444".into());
    assert!(readback(&locator).take_locator(&foreign).is_err());
}

#[tokio::test]
async fn adoption_identity_requires_the_exact_workflow_and_non_nil_principal() {
    let fixture = Fixture::new();
    let context = fixture.persistence().context.unwrap();
    let workflow = WORKFLOW.to_ascii_lowercase();
    let principal = read_workflow_principal(&context, &workflow, async |spec| {
        let url = format!("https://management.azure.com{workflow}?api-version=2019-05-01");
        assert_eq!(
            spec.args,
            [
                "rest",
                "--method",
                "GET",
                "--url",
                &url,
                "--subscription",
                context.subscription_id.as_deref().unwrap(),
                "--output",
                "json",
                "--only-show-errors",
                "--query",
                "{id:id,principalId:identity.principalId}"
            ]
        );
        assert_eq!(
            spec.environment,
            [("AZURE_LOGGING_ENABLE_LOG_FILE".into(), "false".into())]
        );
        Ok(
            json!({"id": WORKFLOW, "principalId": PRINCIPAL.to_uppercase()})
                .to_string()
                .into_bytes(),
        )
    })
    .await
    .unwrap();
    assert_eq!(principal.to_string(), PRINCIPAL);
    for bad in [
        json!({"id":WORKFLOW}),
        json!({"id":WORKFLOW,"principalId":null}),
        json!({"id":WORKFLOW,"principalId":"malformed"}),
        json!({"id":WORKFLOW,"principalId":Uuid::nil()}),
        json!({"id":format!("{WORKFLOW}-other"),"principalId":PRINCIPAL}),
    ] {
        assert!(
            read_workflow_principal(&context, &workflow, async |_| Ok(bad
                .to_string()
                .into_bytes()))
            .await
            .is_err()
        );
    }
    assert!(
        read_workflow_principal(&context, &workflow, async |_| Err(invalid()))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn pre_hook_host_uses_only_the_projected_callback_of_the_scoped_workflow() {
    let fixture = Fixture::new();
    let context = fixture.persistence().context.unwrap();
    let deployment = DEPLOYMENT.to_ascii_lowercase();
    let query = |deployment_result: Value, identity: Vec<u8>| {
        let context = &context;
        let deployment = &deployment;
        async move {
            let mut responses = [
                subscription_result().to_string().into_bytes(),
                deployment_result.to_string().into_bytes(),
                identity,
                projected_callback("example.logic.azure.com"),
            ]
            .into_iter();
            let mut specs = Vec::new();
            let result = read_pre_hook_workflow(context, deployment, |spec| {
                specs.push(spec);
                std::future::ready(responses.next().ok_or_else(invalid))
            })
            .await;
            (result, specs)
        }
    };
    let (result, commands) =
        query(arm_result(WORKFLOW), workflow_identity(WORKFLOW, PRINCIPAL)).await;
    let (proof, principal) = result.unwrap();
    assert_eq!(principal, Uuid::parse_str(PRINCIPAL).unwrap());
    assert_eq!(proof.workflow_resource_id, WORKFLOW.to_ascii_lowercase());
    assert_eq!(proof.hostname, "example.logic.azure.com");
    let [_, _, _, callback] = commands.as_slice() else {
        panic!("expected subscription, deployment and workflow reads before callback metadata");
    };
    let url = format!(
        "https://management.azure.com{}/triggers/manual/listCallbackUrl?api-version=2019-05-01",
        WORKFLOW.to_ascii_lowercase()
    );
    assert_eq!(
        callback.args,
        [
            "rest",
            "--method",
            "POST",
            "--url",
            &url,
            "--subscription",
            context.subscription_id.as_deref().unwrap(),
            "--output",
            "json",
            "--only-show-errors",
            "--query",
            "{basePath:basePath}"
        ]
    );

    assert_eq!(
        callback.environment,
        [("AZURE_LOGGING_ENABLE_LOG_FILE".into(), "false".into())]
    );

    let (result, calls) = query(
        arm_result(&WORKFLOW.replace("rg-fixture", "rg-foreign")),
        workflow_identity(WORKFLOW, PRINCIPAL),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(calls.len(), 2);
    let (result, calls) = query(
        arm_result(WORKFLOW),
        workflow_identity(WORKFLOW, APP_OBJECT),
    )
    .await;
    assert!(result.is_err());
    assert_eq!(calls.len(), 3);
}

#[test]
fn callback_hostname_rejects_signed_ambiguous_or_unbounded_output() {
    let valid = "https://example.logic.azure.com/workflows/synthetic/triggers/manual/paths/invoke";
    for url in [
        valid.replace("https://", "http://"),
        valid.replace("example.logic.azure.com", "localhost"),
        valid.replace("example.logic.azure.com", "192.0.2.8"),
        valid.replace("example.logic.azure.com", "user@example.logic.azure.com"),
        valid.replace("example.logic.azure.com", "example.logic.azure.com:8443"),
        valid.replace("/workflows/", "/elsewhere/"),
        format!("{valid}?sig=synthetic-only"),
        format!("{valid}#fragment"),
    ] {
        let payload = json!({ "basePath": url }).to_string();
        assert!(callback_hostname(payload.as_bytes()).is_err());
    }
    let default_port = valid.replace("example.logic.azure.com", "example.logic.azure.com:443");
    for url in [valid, default_port.as_str()] {
        let projected = json!({ "basePath": url }).to_string();
        assert_eq!(
            callback_hostname(projected.as_bytes()).unwrap(),
            "example.logic.azure.com"
        );
    }
    let unexpected = json!({ "basePath": valid, "value": "not admitted" }).to_string();
    assert!(callback_hostname(unexpected.as_bytes()).is_err());
    assert!(callback_hostname(&vec![b' '; ARM_READBACK_LIMIT + 1]).is_err());
}

#[tokio::test]
async fn deployment_requires_a_typed_nonempty_principal_output() {
    let fixture = Fixture::new();
    let context = fixture.persistence().context.unwrap();
    let context = &context;
    let read = |deployment: Value| async move {
        let mut replies = [subscription_result(), deployment].into_iter();
        read_arm_workflow(context, DEPLOYMENT, |spec| {
            if replies.len() == 1 {
                assert!(spec.args[11].contains(&format!(
                    "{WORKFLOW_PRINCIPAL}:properties.outputs.{WORKFLOW_PRINCIPAL}"
                )));
            }
            std::future::ready(
                replies
                    .next()
                    .map(|reply| reply.to_string().into_bytes())
                    .ok_or_else(invalid),
            )
        })
        .await
    };
    let mut deployment = arm_result(WORKFLOW);
    let output = deployment["properties"]["outputs"]
        .as_object_mut()
        .unwrap()
        .remove(WORKFLOW_PRINCIPAL)
        .unwrap();
    assert!(read(deployment.clone()).await.is_err());
    deployment["properties"]["outputs"][WORKFLOW_PRINCIPAL] = output;
    let workflow = read(deployment.clone()).await.unwrap();
    assert_eq!(workflow.id, WORKFLOW.to_ascii_lowercase());
    assert_eq!(workflow.principal_id, Uuid::parse_str(PRINCIPAL).unwrap());
    deployment["properties"]["outputs"][WORKFLOW_PRINCIPAL]["value"] = json!(Uuid::nil());
    assert!(read(deployment).await.is_err());
}

#[tokio::test]
async fn deployment_readback_scopes_the_two_reads_and_rejects_other_results() {
    let fixture = Fixture::new();
    let context = fixture.persistence().context.unwrap();
    let response = arm_result(WORKFLOW);
    let context = &context;
    let read = |account: Value, arm: Vec<u8>| async move {
        let mut replies = [account.to_string().into_bytes(), arm].into_iter();
        let mut specs = Vec::new();
        let output = read_arm_workflow(context, &DEPLOYMENT.to_ascii_lowercase(), |spec| {
            specs.push(spec);
            std::future::ready(replies.next().ok_or_else(invalid))
        })
        .await;
        (output, specs)
    };

    let (result, commands) = read(subscription_result(), response.to_string().into_bytes()).await;
    assert_eq!(result.unwrap().id, WORKFLOW.to_ascii_lowercase());
    let [subscription_read, arm] = commands.as_slice() else {
        panic!("Expected two bounded reads.");
    };
    let subscription = context.subscription_id.as_deref().unwrap();
    let subscription_url =
        format!("https://management.azure.com/subscriptions/{subscription}?api-version=2022-12-01");
    assert_eq!(
        subscription_read.args,
        [
            "rest",
            "--method",
            "GET",
            "--url",
            &subscription_url,
            "--subscription",
            subscription,
            "--output",
            "json",
            "--only-show-errors",
            "--query",
            "{subscriptionId:subscriptionId,tenantId:tenantId,state:state}"
        ]
    );
    let expected_url = format!(
        "https://management.azure.com{}?api-version=2025-04-01",
        DEPLOYMENT.to_ascii_lowercase()
    );
    assert_eq!(
        &arm.args[..11],
        [
            "rest",
            "--method",
            "GET",
            "--url",
            &expected_url,
            "--subscription",
            subscription,
            "--output",
            "json",
            "--only-show-errors",
            "--query"
        ]
    );
    assert_eq!(arm.args[11], "{id:id,properties:{provisioningState:properties.provisioningState,outputs:{AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID:properties.outputs.AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID,AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID:properties.outputs.AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID}}}");

    for (field, value) in [
        ("subscriptionId", "66666666-6666-4666-8666-666666666666"),
        ("tenantId", "55555555-5555-4555-8555-555555555555"),
        ("state", "Disabled"),
    ] {
        let mut account = subscription_result();
        account[field] = json!(value);
        let (result, commands) = read(account, response.to_string().into_bytes()).await;
        assert!(result.is_err(), "{field}");
        assert_eq!(commands.len(), 1, "{field}");
    }

    for (pointer, value) in [
        ("/id", json!(DEPLOYMENT.replace("-01", "-02"))),
        ("/properties/provisioningState", json!("Failed")),
        ("/properties/provisioningState", json!("Running")),
        (
            "/properties/outputs/AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID/type",
            json!("Object"),
        ),
        (
            "/properties/outputs/AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID/value",
            json!(WORKFLOW.replace("rg-fixture", "rg-foreign")),
        ),
        (
            "/properties/outputs/AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID/value",
            json!(""),
        ),
    ] {
        let mut candidate = response.clone();
        *candidate.pointer_mut(pointer).unwrap() = value;
        assert!(
            read(subscription_result(), candidate.to_string().into_bytes())
                .await
                .0
                .is_err(),
            "{pointer}"
        );
    }
    assert!(
        read(subscription_result(), vec![b' '; ARM_READBACK_LIMIT + 1])
            .await
            .0
            .is_err()
    );
}

#[cfg(windows)]
#[tokio::test]
async fn windows_cli_unsafe_name_is_rejected_before_starting_any_read() {
    let fixture = Fixture::new();
    let mut context = fixture.persistence().context.unwrap();
    context.resource_group = Some("rg(dev)".into());
    let locator = format!(
        "{}\n",
        json!({
            "deploymentId": DEPLOYMENT.replace("rg-fixture", "rg(dev)"),
            "layer": ""
        })
    );
    let id = deployment_id(locator.as_bytes(), &context).unwrap();
    let result = read_arm_workflow(
        &context,
        &id,
        |_| -> std::future::Ready<AppResult<Vec<u8>>> {
            panic!("an unsafe Windows CLI command reached the read boundary")
        },
    )
    .await;
    assert!(matches!(result, Err(AppError::Invalid(message))
        if message == "The installed Azure CLI cannot safely pass this deployment identifier."
    ));
}

async fn result(receiver: oneshot::Receiver<Receipt>) -> Option<Receipt> {
    tokio::time::timeout(Duration::from_secs(15), receiver)
        .await
        .expect("synthetic workflow operation did not finish")
        .ok()
}

fn record_events() -> (OperationEvents, Arc<Mutex<Vec<OperationEvent>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let recorded = events.clone();
    (
        Arc::new(move |event| recorded.lock().unwrap().push(event)),
        events,
    )
}

#[tokio::test]
async fn captures_only_after_the_exact_deployment_is_persisted() {
    let fixture = Fixture::new();
    let (capture, receiver) = capture(&fixture, EMIT);
    let producer_sha256 = capture.producer_sha256.clone();
    let (sink, events) = record_events();
    let id = fixture.launch(capture, sink).unwrap();
    let mut receipt = result(receiver).await.unwrap();
    fixture.assert_operation(&id, "succeeded");
    assert_eq!(receipt.operation_id, id);
    assert_eq!(receipt.project_path, fixture.project.path);
    assert_eq!(receipt.context, fixture.persistence().context.unwrap());
    assert_eq!(receipt.context.revision.as_deref(), Some(REVISION));
    assert_eq!(receipt.producer_sha256, producer_sha256);
    assert_eq!(receipt.deployment_id, DEPLOYMENT.to_ascii_lowercase());
    let fixture_output: Observation = serde_json::from_str(OUTPUT).unwrap();
    assert_eq!(
        receipt.observation.workflow_resource_id,
        fixture_output.workflow_resource_id
    );
    assert_eq!(
        receipt.current_hostname(&fixture.database),
        Some(fixture_output.hostname.as_str())
    );
    let emitted = serde_json::to_string(&*events.lock().unwrap()).unwrap();
    assert!(!emitted.contains(&fixture_output.hostname));
    assert!(!emitted.contains("private fixture diagnostics"));

    fixture
        .database
        .begin_operation(
            "99999999-9999-4999-8999-999999999999",
            "down",
            &fixture.project.path,
            None,
        )
        .unwrap();
    assert!(receipt.current_hostname(&fixture.database).is_none());
}

#[tokio::test]
async fn pair_observed_before_later_optional_failure_yields_no_receipt() {
    let fixture = Fixture::new();
    let reports = Path::new(&fixture.project.path).join("reports");
    fs::create_dir(&reports).unwrap();
    let partial = reports.join("azd-pim-applied.json");
    fs::write(&partial, br#"{"deploymentStatus":"partial","optionalFailurePhase":"sessionRevocation","coreTenantConfigurationApplied":true}"#).unwrap();
    let (capture, receiver) = capture(&fixture, PARTIAL);
    let (sink, events) = record_events();
    let id = fixture.launch(capture, sink).unwrap();
    assert!(result(receiver).await.is_none());
    fixture.assert_operation(&id, "failed");
    assert!(partial.exists());
    let emitted = serde_json::to_string(&*events.lock().unwrap()).unwrap();
    assert!(!emitted.contains("example.logic.azure.com"));
    assert!(!emitted.contains("synthetic failure after role linking"));
}

#[tokio::test]
async fn hook_hostname_must_match_the_pre_hook_arm_observation() {
    let fixture = Fixture::new();
    let script = EMIT.replace("example.logic.azure.com", "other.logic.azure.com");
    let (candidate, receiver) = capture(&fixture, script);
    let (sink, events) = record_events();
    let id = fixture.launch(candidate, sink).unwrap();
    assert!(result(receiver).await.is_none());
    fixture.assert_operation(&id, "succeeded");
    let emitted = serde_json::to_string(&*events.lock().unwrap()).unwrap();
    assert!(!emitted.contains("example.logic.azure.com"));
    assert!(!emitted.contains("other.logic.azure.com"));
}

#[tokio::test]
async fn rejects_another_resource_in_the_same_group_and_changed_environment() {
    let fixture = Fixture::new();
    let (mut candidate, receiver) = capture(&fixture, EMIT);
    replace_arm_response(&mut candidate, &WORKFLOW.replace("-example", "-other"));
    let id = fixture.launch(candidate, Arc::new(|_| {})).unwrap();
    assert!(result(receiver).await.is_none());
    fixture.assert_operation(&id, "succeeded");

    let (candidate, receiver) = capture(&fixture, EMIT);
    let saved = fixture.saved();
    let id = fixture
        .launch(
            candidate,
            Arc::new(move |event| {
                if event.state == "running" && event.stream == "system" {
                    let changed_target = SAVED_TARGET.replace("rg-fixture", "rg-drift");
                    fs::write(&saved, format!("{changed_target}{}", saved_outputs())).unwrap();
                }
            }),
        )
        .unwrap();
    assert!(result(receiver).await.is_none());
    fixture.assert_operation(&id, "succeeded");
}

fn writes_output(path: &Path, body: &str) -> String {
    let quote = |value: &str| value.replace('\'', "''");
    format!(
        "[IO.File]::WriteAllText('{}', '{}'); {EMIT}",
        quote(&path.display().to_string()),
        quote(body)
    )
}

#[tokio::test]
async fn reviewed_output_writes_are_allowed_and_unrelated_saved_edits_are_rejected() {
    let fixture = Fixture::new();
    let path = fixture.saved();
    fs::write(&path, SAVED_TARGET).unwrap();
    let final_body = format!(
        "{SAVED_TARGET}{}AZD_PIM_REVOCATION_LOGIC_APP_NAME=fixture\n",
        saved_outputs()
    );
    let (candidate, receiver) = capture(&fixture, writes_output(&path, &final_body));
    let id = fixture.launch(candidate, Arc::new(|_| {})).unwrap();
    let mut receipt = result(receiver).await.unwrap();
    fixture.assert_operation(&id, "succeeded");
    assert_eq!(
        receipt.current_hostname(&fixture.database),
        Some("example.logic.azure.com")
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), final_body);

    // Even a valid record and expected saved workflow ID cannot cover another input edit.
    fs::write(&path, SAVED_TARGET).unwrap();
    let (candidate, receiver) = capture(
        &fixture,
        writes_output(
            &path,
            &format!("{final_body}AZURE_LOCATION=unknown-drift\n"),
        ),
    );
    let id = fixture.launch(candidate, Arc::new(|_| {})).unwrap();
    assert!(result(receiver).await.is_none());
    fixture.assert_operation(&id, "succeeded");

    fs::write(&path, SAVED_TARGET).unwrap();
    let wrong_id = final_body.replace("pim-revoke-sessions-example", "pim-revoke-sessions-other");
    let (candidate, receiver) = capture(&fixture, writes_output(&path, &wrong_id));
    let id = fixture.launch(candidate, Arc::new(|_| {})).unwrap();
    assert!(result(receiver).await.is_none());
    fixture.assert_operation(&id, "succeeded");
}

#[tokio::test]
async fn existing_application_selectors_cannot_be_replaced_when_the_hook_writes_ids() {
    let fixture = Fixture::new();
    let path = fixture.saved();
    let complete = format!("{SAVED_TARGET}{}", saved_outputs());
    let replacement = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";

    for (key, id) in [
        (APPLICATION_OBJECT_ID, APP_OBJECT),
        (APPLICATION_CLIENT_ID, APP_CLIENT),
    ] {
        // The pinned producer supports either legacy selector on its own.
        // Filling the other ID is allowed only while preserving this selection.
        let admitted = format!("{SAVED_TARGET}{key}={id}\n");
        fs::write(&path, &admitted).unwrap();
        let (candidate, receiver) = capture(&fixture, writes_output(&path, &complete));
        let operation = fixture.launch(candidate, Arc::new(|_| {})).unwrap();
        assert!(result(receiver).await.is_some());
        fixture.assert_operation(&operation, "succeeded");

        fs::write(&path, &admitted).unwrap();
        let (candidate, receiver) = capture(
            &fixture,
            writes_output(&path, &complete.replace(id, replacement)),
        );
        let operation = fixture.launch(candidate, Arc::new(|_| {})).unwrap();
        assert!(result(receiver).await.is_none(), "{key} was replaced");
        fixture.assert_operation(&operation, "succeeded");
    }

    // A selected app is also bound when both selectors were preexisting.
    for id in [APP_OBJECT, APP_CLIENT] {
        fs::write(&path, &complete).unwrap();
        let (candidate, receiver) = capture(
            &fixture,
            writes_output(&path, &complete.replace(id, replacement)),
        );
        let operation = fixture.launch(candidate, Arc::new(|_| {})).unwrap();
        assert!(result(receiver).await.is_none());
        fixture.assert_operation(&operation, "succeeded");
    }
}

#[tokio::test]
async fn freshly_written_application_outputs_must_be_a_complete_pair_of_valid_ids() {
    let fixture = Fixture::new();
    let path = fixture.saved();
    for final_body in [
        format!("{SAVED_TARGET}{WORKFLOW_ID}={WORKFLOW}\n{WORKFLOW_PRINCIPAL}={PRINCIPAL}\n{APPLICATION_OBJECT_ID}={APP_OBJECT}\n"),
        format!(
            "{SAVED_TARGET}{}",
            saved_outputs().replace(APP_CLIENT, "not-an-app-id")
        ),
    ] {
        fs::write(&path, SAVED_TARGET).unwrap();
        let (candidate, receiver) = capture(&fixture, writes_output(&path, &final_body));
        let operation = fixture.launch(candidate, Arc::new(|_| {})).unwrap();
        assert!(result(receiver).await.is_none());
        fixture.assert_operation(&operation, "succeeded");
    }
}

#[tokio::test]
async fn real_pim_picker_is_excluded_during_capture_and_an_unobserved_round_trip_revokes() {
    let fixture = Fixture::new();
    let state = fixture.app_state();
    let select = |environment: &str| {
        crate::pim_pilot::select_saved_pim_environment(
            &state,
            fixture.project.path.clone(),
            environment.into(),
        )
    };
    let (candidate, receiver) = capture(&fixture, format!("Start-Sleep -Seconds 2; {EMIT}"));
    fixture.launch(candidate, Arc::new(|_| {})).unwrap();
    assert!(select("other")
        .await
        .unwrap_err()
        .to_string()
        .contains("active operation"));
    let mut receipt = result(receiver).await.unwrap();
    assert_eq!(
        receipt.current_hostname(&fixture.database),
        Some("example.logic.azure.com")
    );
    select("other").await.unwrap();
    select("dev").await.unwrap();
    assert!(receipt.current_hostname(&fixture.database).is_none());
}

#[tokio::test]
async fn saved_source_round_trip_revokes_even_before_any_mismatch_is_read() {
    let fixture = Fixture::new();
    let (candidate, receiver) = capture(&fixture, EMIT);
    fixture.launch(candidate, Arc::new(|_| {})).unwrap();
    let mut receipt = result(receiver).await.unwrap();
    let mut entry = fixture.snapshot.entry.clone();
    entry.summary = "Changed source contract".into();
    let changed = ProjectTemplateSnapshot::new(entry).unwrap();
    fixture
        .database
        .save_project_template(&fixture.project, &changed)
        .unwrap();
    fixture
        .database
        .save_project_template(&fixture.project, &fixture.snapshot)
        .unwrap();
    assert!(receipt.current_hostname(&fixture.database).is_none());
}

#[tokio::test]
async fn rejects_unpinned_or_foreign_target_before_launch_and_cancellation_drops_capture() {
    let fixture = Fixture::new();
    let (mut candidate, receiver) = capture(&fixture, EMIT);
    candidate.producer_sha256 = "f".repeat(64);
    assert!(fixture
        .launch(candidate, Arc::new(|_| panic!("unexpected launch")))
        .is_err());
    assert!(result(receiver).await.is_none());

    let (mut candidate, receiver) = capture(&fixture, EMIT);
    replace_arm_response(&mut candidate, &WORKFLOW.replace("rg-fixture", "other"));
    let (sink, events) = record_events();
    let id = fixture.launch(candidate, sink).unwrap();
    assert!(result(receiver).await.is_none());
    fixture.assert_operation(&id, "failed");
    assert!(!events
        .lock()
        .unwrap()
        .iter()
        .any(|event| event.state == "running"));

    let (candidate, receiver) = capture(&fixture, "Start-Sleep -Seconds 5; exit 0");
    let id = fixture.launch(candidate, Arc::new(|_| {})).unwrap();
    assert!(fixture
        .operations
        .reserve("another-operation", false)
        .is_err());
    assert!(fixture.operations.cancel(&id).await);
    assert!(result(receiver).await.is_none());
    fixture.assert_operation(&id, "cancelled");
}

#[tokio::test]
async fn edited_project_outputs_cannot_supply_a_missing_producer_observation() {
    let fixture = Fixture::new();
    let reports = Path::new(&fixture.project.path).join("reports");
    fs::create_dir(&reports).unwrap();
    fs::write(reports.join("azd-pim-applied.json"), OUTPUT).unwrap();
    let output: Observation = serde_json::from_str(OUTPUT).unwrap();
    fs::write(
        fixture.saved(),
        format!(
            "{SAVED_TARGET}{}AZD_PIM_REVOCATION_WORKFLOW_HOST={}\n",
            saved_outputs(),
            output.hostname
        ),
    )
    .unwrap();
    let (candidate, receiver) = capture(&fixture, "exit 0");
    let id = fixture.launch(candidate, Arc::new(|_| {})).unwrap();
    assert!(result(receiver).await.is_none());
    fixture.assert_operation(&id, "succeeded");
}

#[tokio::test]
async fn observation_requires_one_bounded_record_without_urls_or_bindings() {
    let good: Value = serde_json::from_str(OUTPUT).unwrap();
    assert!(read_observation(OUTPUT.as_bytes()).await.is_some());
    let mut extra = good.clone();
    extra["callbackUrl"] = json!("https://example.logic.azure.com/path?sig=fixture-only");
    let mut url = good;
    url["hostname"] = json!("https://example.logic.azure.com/path");
    for invalid in [
        extra.to_string(),
        url.to_string(),
        format!("{OUTPUT}{OUTPUT}"),
        format!("{OUTPUT}{}", " ".repeat(LIMIT)),
    ] {
        assert!(read_observation(invalid.as_bytes()).await.is_none());
    }
}

#[cfg(windows)]
#[tokio::test]
async fn offline_producer_pin_preserves_ordinary_azd_dispatch() {
    use crate::{
        bind_approval_requirements, command_runner::workflow_producer, lifecycle_execution_target,
        models::ExecutionApprovalRequest, start_azd_operation_with_probe,
    };

    for (scenario, revision, action, expected_error) in [
        ("explicit", workflow_producer::REVISION, "up", None),
        ("implicit", workflow_producer::REVISION, "provision", None),
        ("different-revision", REVISION, "up", None),
        (
            "missing",
            workflow_producer::REVISION,
            "up",
            Some("exact saved environment"),
        ),
        (
            "unreadable",
            workflow_producer::REVISION,
            "provision",
            Some("exact saved environment"),
        ),
        (
            "late-target-drift",
            workflow_producer::REVISION,
            "up",
            Some("saved execution context changed"),
        ),
    ] {
        let fixture = Fixture::with_revision(revision);
        let state = fixture.app_state();
        let path = &fixture.project.path;
        let root = Path::new(path);
        fs::write(root.join("azure.yaml"), "name: synthetic-target\n").unwrap();
        if scenario != "implicit" {
            fs::write(
                fixture.saved(),
                format!(
                    "{SAVED_TARGET}AZD_PIM_MODE=enforced\nAZD_PIM_ENABLE_SESSION_REVOCATION=true\n"
                ),
            )
            .unwrap();
        }
        let mut request = ExecutionApprovalRequest {
            requirements: None,
            action: action.into(),
            project_path: path.clone(),
            environment: "dev".into(),
            template_id: fixture.snapshot.entry.id.clone(),
            revision: Some(revision.into()),
            snapshot_digest: Some(fixture.snapshot.digest.clone()),
            source_binding: None,
            target: Some(lifecycle_execution_target(root, "dev").unwrap()),
            acknowledgement_proofs: Vec::new(),
            acknowledgement_values: Default::default(),
        };
        bind_approval_requirements(&state, &mut request).unwrap();
        let grant = state.execution_approvals.issue(request).unwrap();
        let saved = fixture.saved();
        if matches!(scenario, "missing" | "unreadable") {
            fs::remove_file(&saved).unwrap();
        }
        if scenario == "unreadable" {
            fs::create_dir(&saved).unwrap();
        }
        let dispatch = start_azd_operation_with_probe(
            &state,
            action.into(),
            path.clone(),
            Some("dev".into()),
            Some(grant.token),
            |_| async {
                assert!(!matches!(scenario, "missing" | "unreadable"));
                if scenario == "late-target-drift" {
                    fs::write(&saved, SAVED_TARGET.replace("rg-fixture", "rg-other")).unwrap();
                }
                Ok(())
            },
            |kind, spec, _| {
                assert!(expected_error.is_none(), "{scenario}");
                assert_eq!(kind, action);
                assert!(matches!(spec.executable, Executable::Azd));
                assert_eq!(spec.args, [action, "--no-prompt", "--environment", "dev"]);
                assert_eq!(spec.cwd.as_deref(), Some(root));
                assert!(spec.environment.is_empty() && spec.assets.is_none());
                Ok("ordinary-command".into())
            },
        )
        .await;
        if let Some(expected) = expected_error {
            let error = dispatch.unwrap_err().to_string();
            assert!(error.contains(expected), "{scenario}: {error}");
        } else {
            assert_eq!(dispatch.unwrap(), "ordinary-command", "{scenario}");
        }
    }
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires offline raw Git assets and a reviewed Windows PowerShell executable"]
async fn exact_pinned_wrapper_uses_the_native_capture_with_only_a_synthetic_nested_hook() {
    use crate::command_runner::{display_executable, resolve_system_executable, workflow_producer};

    assert_eq!(std::env::var("AZD_PIM_MODE").as_deref(), Ok("enforced"));
    assert_eq!(
        std::env::var("AZD_PIM_ENABLE_SESSION_REVOCATION").as_deref(),
        Ok("true")
    );
    let source = PathBuf::from(std::env::var_os("AZD_GUI_WORKFLOW_PIN_FIXTURE").unwrap());
    let package = workflow_producer::verify_source(&source).unwrap();
    let provision = tempfile::tempdir().unwrap();
    package.stage_provision_manifest(provision.path()).unwrap();
    let original = fs::read_to_string(source.join("azure.yaml")).unwrap();
    let deferred = fs::read_to_string(provision.path().join("azure.yaml")).unwrap();
    assert!(original.contains("run: ./scripts/Post-Provision.ps1"));
    assert!(!deferred.contains("run: ./scripts/Post-Provision.ps1"));
    assert!(deferred.contains("run: ./scripts/Pre-Provision.ps1"));
    let entry = package.entrypoint;
    let altered = tempfile::tempdir().unwrap();
    for &(path, _, _) in workflow_producer::ASSETS {
        let destination = altered.path().join(path);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::copy(source.join(path), destination).unwrap();
    }
    let vendored = altered
        .path()
        .join("scripts/vendor/Azd.GraphAuthentication/Azd.GraphAuthentication.psm1");
    let mut bytes = fs::read(&vendored).unwrap();
    bytes[0] ^= 1;
    fs::write(&vendored, bytes).unwrap();
    assert!(workflow_producer::verify_source(altered.path()).is_err());

    // Measure the exact file returned by the same resolver used at launch.
    let executable = resolve_system_executable("pwsh").unwrap();
    let approved =
        fs::canonicalize(std::env::var_os("AZD_GUI_WORKFLOW_TEST_PWSH").unwrap()).unwrap();
    let expected_digest = std::env::var("AZD_GUI_WORKFLOW_TEST_PWSH_SHA256").unwrap();
    assert_eq!(executable, approved);
    assert_eq!(
        executable
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_ascii_lowercase(),
        "pwsh.exe"
    );
    assert_eq!(
        hex::encode(Sha256::digest(fs::read(&executable).unwrap())),
        expected_digest
    );
    let module_hashes = std::env::var("AZD_GUI_WORKFLOW_TEST_PWSH_MODULES_SHA256").unwrap();
    let expected: Vec<_> = module_hashes.split(',').collect();
    let assemblies = [
        "System.Management.Automation.dll",
        "Microsoft.PowerShell.Commands.Utility.dll",
        "Microsoft.PowerShell.Commands.Management.dll",
    ];
    assert_eq!(expected.len(), assemblies.len());
    for (name, expected) in assemblies.into_iter().zip(expected) {
        let path = executable.with_file_name(name);
        assert_eq!(
            hex::encode(Sha256::digest(fs::read(path).unwrap())),
            expected
        );
    }
    let executable_path = display_executable(&executable);
    let quote = |value: &str| value.replace('\'', "''");

    for (scenario, expected_state, accepts) in [
        ("success", "succeeded", true),
        ("partial", "failed", false),
        ("source-drift", "succeeded", false),
        ("target-drift", "succeeded", false),
        ("foreign-workflow", "succeeded", false),
        ("callback-field", "succeeded", false),
    ] {
        let fixture = Fixture::with_revision(workflow_producer::REVISION);
        let approved_env = format!(
            "{SAVED_TARGET}{}AZD_PIM_MODE=enforced\nAZD_PIM_ENABLE_SESSION_REVOCATION=true\n",
            saved_outputs()
        );
        fs::write(fixture.saved(), &approved_env).unwrap();
        fs::write(
            Path::new(&fixture.project.path).join("azure.yaml"),
            "name: synthetic-target\n",
        )
        .unwrap();
        let stage = tempfile::tempdir().unwrap();
        let wrapper = stage.path().join(workflow_producer::ENTRYPOINT);
        let scripts = wrapper.parent().unwrap();
        fs::create_dir(scripts).unwrap();
        // The only upstream script executed is the exact native entry point.
        // None of its real deployment or authentication dependencies are staged.
        fs::write(&wrapper, &entry).unwrap();
        let tail = if scenario == "partial" {
            "throw 'synthetic optional failure'"
        } else {
            ""
        };
        let mut output: Value = serde_json::from_str(OUTPUT).unwrap();
        if scenario == "callback-field" {
            output["callbackUrl"] = json!("https://example.invalid/fixture?sig=synthetic-only");
        }
        let output = output.to_string();
        let revision = workflow_producer::REVISION;
        let native_hook = format!(
            r#"
param([ref] $NativeWorkflowHostObservation)
$ErrorActionPreference = 'Stop'
if ([Environment]::ProcessPath -ine '{}' -or
    -not [Environment]::Is64BitProcess -or $PSVersionTable.PSEdition -cne 'Core' -or
    $PSVersionTable.PSVersion -lt [version]'7.6' -or
    (Test-Path -LiteralPath 'azure.yaml') -or $env:PATH -or $env:AZURE_CONFIG_DIR -or
    $env:AZURE_TENANT_ID -or $env:AZD_GUI_WORKFLOW_TEST_AMBIENT -or
    $env:AZD_PIM_MODE -or $env:AZD_PIM_ENABLE_SESSION_REVOCATION -or
    (Get-Module Microsoft.Graph.Authentication) -or
    $env:PSModulePath -ine [IO.Path]::Combine($PSHOME, 'Modules') -or
    (Get-Command ConvertTo-Json).ImplementingType.Assembly.Location -ine [IO.Path]::Combine($PSHOME, 'Microsoft.PowerShell.Commands.Utility.dll') -or
    (Get-Command Join-Path).ImplementingType.Assembly.Location -ine [IO.Path]::Combine($PSHOME, 'Microsoft.PowerShell.Commands.Management.dll') -or
    [System.Management.Automation.PSObject].Assembly.Location -ine [IO.Path]::Combine($PSHOME, 'System.Management.Automation.dll') -or
    $env:AZD_GUI_PROJECT_ID -cne 'project-fixture' -or $env:AZD_GUI_ENVIRONMENT -cne 'dev' -or
    $env:AZD_GUI_OPERATION_KIND -cne 'up' -or $env:AZD_GUI_SOURCE_REVISION -cne '{revision}' -or
    $env:AZD_GUI_OPERATION_ID -notmatch '^[0-9a-f-]{{36}}$' -or
    $env:AZD_GUI_CONTRACT_DIGEST -cne '{}') {{ throw 'offline launch assumptions changed' }}
$NativeWorkflowHostObservation.Value = ConvertFrom-Json -InputObject '{}'
Write-Host 'synthetic ordinary output'
{tail}
"#,
            quote(&executable_path),
            fixture.snapshot.digest,
            quote(&output)
        );
        fs::write(scripts.join("Post-Provision.ps1"), native_hook).unwrap();

        // PowerShell can repopulate its default module path at startup. Reset
        // it before calling any script and load only the verified built-ins.
        let command = format!(
            r#"
$ErrorActionPreference = 'Stop'
$env:PATH = $null
$env:PSModulePath = [IO.Path]::Combine($PSHOME, 'Modules')
$PSModuleAutoLoadingPreference = 'None'
Import-Module ([IO.Path]::Combine($PSHOME, 'Microsoft.PowerShell.Commands.Utility.dll')) -ErrorAction Stop
Import-Module ([IO.Path]::Combine($PSHOME, 'Microsoft.PowerShell.Commands.Management.dll')) -ErrorAction Stop
& '{}'
"#,
            quote(&wrapper.display().to_string())
        );
        let (mut candidate, receiver) = capture(&fixture, command);
        candidate.producer_revision = revision;
        candidate.offline_powershell = Some(executable.clone());
        if scenario == "foreign-workflow" {
            replace_arm_response(&mut candidate, &WORKFLOW.replace("-example", "-other"));
        }
        let (sink, emitted) = record_events();
        let database = fixture.database.clone();
        let project = fixture.project.clone();
        let mut entry = fixture.snapshot.entry.clone();
        entry.summary = "Changed source during the native operation".into();
        let changed = ProjectTemplateSnapshot::new(entry).unwrap();
        let target = fixture.saved();
        let drifted_env = approved_env.replace("rg-fixture", "rg-other");
        let operation = fixture
            .launch(
                candidate,
                Arc::new(move |event| {
                    if scenario == "source-drift" && event.state == "running" {
                        database.save_project_template(&project, &changed).unwrap();
                    }
                    if scenario == "target-drift" && event.state == "running" {
                        fs::write(&target, &drifted_env).unwrap();
                    }
                    sink(event);
                }),
            )
            .unwrap();
        let receipt = result(receiver).await;
        assert_eq!(receipt.is_some(), accepts, "{scenario}");
        fixture.assert_operation(&operation, expected_state);
        if let Some(mut receipt) = receipt {
            assert_eq!(receipt.operation_id, operation);
            assert_eq!(
                receipt.current_hostname(&fixture.database),
                Some("example.logic.azure.com")
            );
        }
        let events = serde_json::to_string(&*emitted.lock().unwrap()).unwrap();
        assert!(!events.contains("synthetic ordinary output"));
        assert!(!events.contains("example.logic.azure.com"));
        assert!(!events.contains("synthetic-only"));
        assert!(!fs::read_to_string(fixture.saved())
            .unwrap()
            .contains("synthetic-only"));
        assert!(!Path::new(&fixture.project.path).join("reports").exists());
    }
}

#[cfg(unix)]
#[tokio::test]
async fn reviewed_deployment_captures_only_the_locator_from_its_own_azd_process() {
    use std::os::unix::fs::PermissionsExt;

    for scenario in [
        "success",
        "unassigned",
        "deferred",
        "no-locator",
        "recreated-workflow",
        "failed",
        "replaced",
        "cancelled",
        "input-drift",
        "registered-hook",
        "late-hook",
        "manifest-drift",
    ] {
        let fixture = Fixture::new();
        let project = Path::new(&fixture.project.path);
        let accepts = matches!(scenario, "success" | "unassigned" | "deferred");
        let azure_yaml = project.join("azure.yaml");
        let hook_yaml = "name: azd-pim\nhooks:\n  postprovision:\n    shell: pwsh\n    run: ./scripts/Post-Provision.ps1\n";
        use crate::command_runner::workflow_producer::manifest;
        let projected = manifest::defer_postprovision(&manifest::validation_fixture()).unwrap();
        let declaration = match scenario {
            "registered-hook" => hook_yaml.as_bytes(),
            "deferred" => projected.as_bytes(),
            _ => HOOK_FREE_FIXTURE,
        };
        fs::write(&azure_yaml, declaration).unwrap();
        let write_ids = if scenario == "unassigned" {
            fs::write(
                fixture.saved(),
                format!(
                    "{SAVED_TARGET}{WORKFLOW_ID}={WORKFLOW}\n{WORKFLOW_PRINCIPAL}={PRINCIPAL}\n"
                ),
            )
            .unwrap();
            format!(
                "[IO.File]::AppendAllText('{}', '{}'); ",
                fixture.saved().to_str().unwrap().replace('\'', "''"),
                format_args!(
                    "{APPLICATION_OBJECT_ID}={APP_OBJECT}\n{APPLICATION_CLIENT_ID}={APP_CLIENT}\n"
                )
            )
        } else {
            String::new()
        };
        let path = |name| project.join(name).to_str().unwrap().replace('\'', "''");
        let script = format!(
            "if ([IO.File]::ReadAllText('{}') -cne $env:AZD_GUI_OPERATION_ID) {{ exit 7 }}; \
             [IO.File]::AppendAllText('{}', 'once'); {write_ids}{EMIT}",
            path("deployment-operation"),
            path("hook-ran")
        );
        let (mut candidate, receiver) = capture(&fixture, script);
        if scenario == "recreated-workflow" {
            candidate.readback.fixture.as_mut().unwrap().responses[2] =
                workflow_identity(WORKFLOW, APP_OBJECT);
        }
        let child_path = project.join("locator-path");
        let shim_dir = tempfile::tempdir().unwrap();
        let shim = shim_dir.path().join("azd");
        let locator = json!({"deploymentId": DEPLOYMENT, "layer": ""});
        let write_locator = format!("printf '%s\\n' '{locator}' > \"$AZD_DEPLOYMENT_ID_FILE\"");
        let action = match scenario {
            "success" | "unassigned" | "deferred" | "registered-hook" | "late-hook"
            | "recreated-workflow" => write_locator,
            "no-locator" => ":".into(),
            "failed" => format!("{write_locator}; exit 9"),
            "replaced" => format!(
                "/bin/mv \"$AZD_DEPLOYMENT_ID_FILE\" \"$AZD_DEPLOYMENT_ID_FILE.old\"; {write_locator}"
            ),
            "input-drift" => format!(
                "{write_locator}; printf '%s\\n' 'AZD_PIM_MODE=report' >> .azure/dev/.env"
            ),
            "manifest-drift" => format!(
                "{write_locator}; printf '%s' '{hook_yaml}' > azure.yaml"
            ),
            "cancelled" => "while :; do /bin/sleep 0.05; done".into(),
            _ => unreachable!(),
        };
        fs::write(
            &shim,
            format!(
                "#!/bin/sh\nset -eu\n[ \"$1:$2:$3:$4\" = 'provision:--no-prompt:--environment:dev' ]\n\
                 [ \"$AZD_GUI_OPERATION_KIND\" = provision ]\n\
                 printf '%s' \"$AZD_GUI_OPERATION_ID\" > deployment-operation\n\
                 printf '%s\\n' \"$AZD_DEPLOYMENT_ID_FILE\" > locator-path\n\
                 printf '%s\\n' 'private deployment output'\n{action}\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o700)).unwrap();
        let spec = CommandSpec::new(
            Executable::Azd,
            ["provision", "--no-prompt", "--environment", "dev"],
        )
        .cwd(project)
        .env(
            "AZD_DEPLOYMENT_ID_FILE",
            project.join("unowned").to_str().unwrap(),
        );
        let (events, emitted) = record_events();
        let run = spawn_native_operation(
            Arc::new(move |event| {
                if scenario == "late-hook" && event.state == "queued" {
                    fs::write(&azure_yaml, hook_yaml).unwrap();
                }
                events(event);
            }),
            fixture.operations.clone(),
            "provision".into(),
            OperationLaunch::ReviewedDeployment {
                azd_executable: shim,
                azd: spec,
                capture: Box::new(candidate),
            },
            Some(fixture.persistence()),
        );
        if scenario == "registered-hook" {
            assert!(run.is_err());
            assert!(!child_path.exists());
            assert!(fixture
                .database
                .operation_history(&fixture.project.path)
                .unwrap()
                .is_empty());
            assert!(result(receiver).await.is_none());
            continue;
        }
        let id = run.unwrap();
        if scenario == "cancelled" {
            tokio::time::timeout(Duration::from_secs(10), async {
                while !fs::metadata(&child_path).is_ok_and(|metadata| metadata.len() > 0) {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert!(fixture.operations.cancel(&id).await);
        }
        let receipt = result(receiver).await;
        assert_eq!(receipt.is_some(), accepts, "{scenario}");
        let expected_state = match scenario {
            "success" | "unassigned" | "deferred" => "succeeded",
            "cancelled" => "cancelled",
            _ => "failed",
        };
        // On an early refusal the receipt sender can be dropped while
        // the runner is still persisting its terminal event.
        tokio::time::timeout(Duration::from_secs(2), async {
            while !fixture.operations.is_idle().await {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        fixture.assert_operation(&id, expected_state);
        if let Some(receipt) = receipt {
            assert_eq!(receipt.operation_id, id);
            assert_eq!(receipt.deployment_id, DEPLOYMENT.to_ascii_lowercase());
        }
        if scenario == "late-hook" {
            assert!(!child_path.exists());
            assert!(!project.join("hook-ran").exists());
            continue;
        }
        let locator = fs::read_to_string(child_path).unwrap();
        let directory = Path::new(locator.trim()).parent().unwrap();
        tokio::time::timeout(Duration::from_secs(2), async {
            while directory.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(
            fs::read_to_string(project.join("hook-ran")).ok().as_deref(),
            accepts.then_some("once")
        );
        assert!(!project.join("unowned").exists());
        let events = serde_json::to_string(&*emitted.lock().unwrap()).unwrap();
        assert!(!events.contains("private deployment output"));
        assert!(!events.contains("private fixture diagnostics"));
        assert!(!events.contains("example.logic.azure.com"));
    }
}
