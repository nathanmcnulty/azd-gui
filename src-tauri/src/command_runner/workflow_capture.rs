//! Native-only evidence for the registered azd-pim workflow producer.
//! Generic azd output and saved artifacts never enter this channel.
use super::{capture_raw, read_bounded_output, CommandSpec, Executable, OperationPersistence};
use crate::{
    application_ownership::{valid_endpoint_host, AdoptionApproval, AdoptionTarget},
    error::{AppError, AppResult},
    evidence::{read_complete_environment_snapshot, OperationEvidenceContext},
    models::OperationEvent,
    persistence::Database,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    future::Future,
    io::{Read, Seek, SeekFrom},
    path::Path,
    sync::Arc,
    time::{Duration, SystemTime},
};
use tokio::{io::AsyncRead, sync::oneshot};
use uuid::Uuid;

#[cfg(windows)]
#[cfg_attr(not(test), allow(dead_code))]
mod windows_locator;

const REPOSITORY: &str = "https://github.com/nathanmcnulty/azd-pim";

const LIMIT: usize = 1024;
#[cfg_attr(not(all(test, windows)), allow(dead_code))]
const AZD_DEPLOYMENT_ID_FILE: &str = "AZD_DEPLOYMENT_ID_FILE";
const ARM_READBACK_LIMIT: usize = 64 * 1024;
const ARM_READBACK_TIMEOUT: Duration = Duration::from_secs(15);
const WORKFLOW_ID: &str = "AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID";
const WORKFLOW_PRINCIPAL: &str = "AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID";
const APPLICATION_OBJECT_ID: &str = "AZD_PIM_REVOCATION_APPLICATION_OBJECT_ID";
const APPLICATION_CLIENT_ID: &str = "AZD_PIM_REVOCATION_APPLICATION_CLIENT_ID";
// Outputs of the reviewed PIM ARM deployment and post-provision producer.
// Keep AZD_PIM_NOTIFICATION_MODE bound because it is also an input.
const OUTPUTS: &[&str] = &[
    "AZD_PIM_POLLING_FUNCTION_NAME",
    "AZD_PIM_POLLING_FUNCTION_RESOURCE_ID",
    "AZD_PIM_POLLING_FUNCTION_PRINCIPAL_ID",
    "AZD_PIM_SENTINEL_NOTIFICATION_LOGIC_APP_RESOURCE_ID",
    "AZD_PIM_SENTINEL_NOTIFICATION_ALERT_RESOURCE_ID",
    "AZD_PIM_SENTINEL_NOTIFICATION_ACTION_GROUP_RESOURCE_ID",
    "AZD_PIM_REVOCATION_LOGIC_APP_NAME",
    WORKFLOW_ID,
    WORKFLOW_PRINCIPAL,
    "AZD_PIM_REVOCATION_ALERT_RESOURCE_ID",
    "AZD_PIM_REVOCATION_CUSTOM_EXTENSION_ID",
    "AZD_PIM_REVOCATION_PRE_APPROVAL_CUSTOM_EXTENSION_ID",
    "AZD_PIM_REVOCATION_POST_APPROVAL_CUSTOM_EXTENSION_ID",
];

#[derive(PartialEq, Eq, Serialize)]
pub(super) struct CaptureInputs {
    selection_revision: i64,
    digest: [u8; 32],
    #[serde(skip)]
    application_object_id: Option<Uuid>,
    #[serde(skip)]
    application_client_id: Option<Uuid>,
}

impl CaptureInputs {
    fn matches_final(&self, final_inputs: &Self) -> bool {
        // Both IDs are written by the successful hook, but a nonempty
        // admitted value was also a legacy selector and must survive.
        let preserves = |admitted: Option<Uuid>, actual: Option<Uuid>| {
            actual.is_some() && (admitted.is_none() || admitted == actual)
        };
        self.selection_revision == final_inputs.selection_revision
            && self.digest == final_inputs.digest
            && preserves(
                self.application_object_id,
                final_inputs.application_object_id,
            )
            && preserves(
                self.application_client_id,
                final_inputs.application_client_id,
            )
    }
}

#[derive(PartialEq, Eq, Serialize)]
struct SavedEnvironment {
    inputs: CaptureInputs,
    modified: SystemTime,
    digest: [u8; 32],
    workflow_resource_id: Option<String>,
    #[serde(skip)]
    workflow_principal_id: Option<Uuid>,
}

enum HookAdmission {
    #[cfg(all(test, windows))]
    OfflineFixture,
    #[cfg_attr(not(all(test, windows)), allow(dead_code))]
    ApprovedAdoption {
        #[cfg(all(test, windows))]
        identity_response: Vec<u8>,
        target: oneshot::Sender<AdoptionTarget>,
        decision: oneshot::Receiver<AdoptionApproval>,
    },
}

pub(super) struct Capture {
    // These values belong to a native registration, not template metadata or IPC.
    producer_revision: &'static str,
    producer_sha256: String,
    script: String,
    readback: DeploymentReadback,
    admission: Option<HookAdmission>,
    completion: oneshot::Sender<Receipt>,
    #[cfg(all(test, windows))]
    offline_powershell: Option<std::path::PathBuf>,
}

// The native coordinator owns the locator file before it starts azd and holds
// its original handle. The locator is never accepted through IPC or from a
// saved project artifact.
struct DeploymentReadback {
    context: OperationEvidenceContext,
    locator: Option<File>,
    _directory: tempfile::TempDir,
    #[cfg(all(test, windows))]
    fixture: Option<ReadbackFixture>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AzdDeploymentLocator {
    deployment_id: String,
    layer: String,
}

#[derive(Deserialize)]
struct ArmDeployment {
    id: String,
    properties: ArmDeploymentProperties,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArmDeploymentProperties {
    provisioning_state: String,
    outputs: ArmDeploymentOutputs,
}

#[derive(Deserialize)]
struct ArmDeploymentOutputs {
    #[serde(rename = "AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID")]
    workflow: ArmStringOutput,
}

#[derive(Deserialize)]
struct ArmStringOutput {
    #[serde(rename = "type")]
    kind: String,
    value: String,
}

#[cfg(all(test, windows))]
struct ReadbackFixture {
    responses: [Vec<u8>; 3],
}

pub(super) struct PreparedCapture {
    admitted: SavedEnvironment,
    deployment_id: String,
    context: OperationEvidenceContext,
    #[cfg(all(test, windows))]
    fixture: Option<ReadbackFixture>,
}

pub(super) struct VerifiedCapture {
    saved: SavedEnvironment,
    deployment_id: String,
    workflow: Observation,
    approved_application: Option<(Uuid, Uuid)>,
    approval: Option<AdoptionApproval>,
}

// Validate before constructing an ARM request. This is a resource ID path,
// never a URL or an arbitrary endpoint supplied by a template.
fn deployment_id(locator: &[u8], context: &OperationEvidenceContext) -> AppResult<String> {
    if context.azure_cloud.as_deref() != Some("AzureCloud") || locator.len() > LIMIT {
        return Err(invalid());
    }
    let line = locator.strip_suffix(b"\n").ok_or_else(invalid)?;
    if line.contains(&b'\n') {
        return Err(invalid());
    }
    let locator: AzdDeploymentLocator = serde_json::from_slice(line).map_err(|_| invalid())?;
    if !locator.layer.is_empty() {
        return Err(invalid());
    }
    scoped_deployment_id(&locator.deployment_id, context)
}

fn scoped_deployment_id(id: &str, context: &OperationEvidenceContext) -> AppResult<String> {
    let deployment_id = id.to_ascii_lowercase();
    let subscription = context
        .subscription_id
        .as_deref()
        .and_then(|value| Uuid::parse_str(value).ok())
        .filter(|id| !id.is_nil())
        .ok_or_else(invalid)?;
    let group = context.resource_group.as_deref().ok_or_else(invalid)?;
    if group.is_empty()
        || group.len() > 90
        || group.ends_with('.')
        || !group
            .bytes()
            .all(|character| character.is_ascii_alphanumeric() || b"-_.()".contains(&character))
    {
        return Err(invalid());
    }
    let group = group.to_ascii_lowercase();
    let prefix = format!("/subscriptions/{subscription}/resourcegroups/{group}/providers/microsoft.resources/deployments/");
    let name = deployment_id.strip_prefix(&prefix).ok_or_else(invalid)?;
    if matches!(name, "" | "." | "..")
        || name.len() > 64
        || !name
            .bytes()
            .all(|character| character.is_ascii_alphanumeric() || b"-_.()".contains(&character))
    {
        return Err(invalid());
    }
    Ok(deployment_id)
}

impl DeploymentReadback {
    // The producer must receive this spec from the same native operation that
    // consumes the result. An empty file never authorizes readback.
    #[cfg_attr(not(all(test, windows)), allow(dead_code))]
    fn attach_to_azd(spec: &mut CommandSpec, context: OperationEvidenceContext) -> AppResult<Self> {
        if !matches!(spec.executable, Executable::Azd) {
            return Err(invalid());
        }

        let mut builder = tempfile::Builder::new();
        builder.prefix("azd-gui-deployment-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let directory = builder.tempdir().map_err(|_| invalid())?;
        let path = directory.path().join("deployment.ndjson");
        let value = path.to_str().ok_or_else(invalid)?;
        #[cfg(windows)]
        let locator = windows_locator::create(&path).map_err(|_| invalid())?;
        #[cfg(not(windows))]
        let locator = std::fs::OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(|_| invalid())?;

        spec.environment
            .retain(|(key, _)| !key.eq_ignore_ascii_case(AZD_DEPLOYMENT_ID_FILE));
        spec.environment
            .push((AZD_DEPLOYMENT_ID_FILE.into(), value.into()));
        Ok(Self {
            context,
            locator: Some(locator),
            _directory: directory,
            #[cfg(all(test, windows))]
            fixture: None,
        })
    }

    fn take_locator(&mut self, context: &OperationEvidenceContext) -> AppResult<String> {
        let mut file = self.locator.take().ok_or_else(invalid)?;
        if &self.context != context || !file.metadata().map_err(|_| invalid())?.is_file() {
            return Err(invalid());
        }
        file.seek(SeekFrom::Start(0)).map_err(|_| invalid())?;
        let mut locator = Vec::new();
        file.take((LIMIT + 1) as u64)
            .read_to_end(&mut locator)
            .map_err(|_| invalid())?;
        deployment_id(&locator, context)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArmSubscription {
    subscription_id: Uuid,
    tenant_id: Uuid,
    state: String,
}

async fn read_arm_workflow<F, T>(
    context: &OperationEvidenceContext,
    deployment_id: &str,
    mut query: F,
) -> AppResult<String>
where
    F: FnMut(CommandSpec) -> T,
    T: Future<Output = AppResult<Vec<u8>>>,
{
    let required_id = |value: Option<&str>| {
        value
            .and_then(|id| Uuid::parse_str(id).ok())
            .filter(|id| !id.is_nil())
            .ok_or_else(invalid)
    };
    let subscription = required_id(context.subscription_id.as_deref())?;
    let tenant = required_id(context.tenant_id.as_deref())?;
    let subscription_arg = subscription.to_string();
    let deployment_url =
        format!("https://management.azure.com{deployment_id}?api-version=2025-04-01");
    let deployment_projection = format!(
        "{{id:id,properties:{{provisioningState:properties.provisioningState,outputs:{{{WORKFLOW_ID}:properties.outputs.{WORKFLOW_ID}}}}}}}"
    );
    let deployment = arm_get(&subscription_arg, &deployment_url, &deployment_projection);
    deployment.validate().map_err(|_| {
        AppError::Invalid(
            "The installed Azure CLI cannot safely pass this deployment identifier.".into(),
        )
    })?;

    let subscription_url =
        format!("https://management.azure.com/subscriptions/{subscription}?api-version=2022-12-01");
    let subscription_response = query(arm_get(
        &subscription_arg,
        &subscription_url,
        "{subscriptionId:subscriptionId,tenantId:tenantId,state:state}",
    ))
    .await?;
    if subscription_response.len() > ARM_READBACK_LIMIT {
        return Err(invalid());
    }
    let subscription_readback: ArmSubscription =
        serde_json::from_slice(&subscription_response).map_err(|_| invalid())?;
    if subscription_readback.subscription_id != subscription
        || subscription_readback.tenant_id != tenant
        || subscription_readback.state != "Enabled"
    {
        return Err(invalid());
    }

    let response = query(deployment).await?;
    if response.len() > ARM_READBACK_LIMIT {
        return Err(invalid());
    }
    let deployment: ArmDeployment = serde_json::from_slice(&response).map_err(|_| invalid())?;
    let workflow = deployment.properties.outputs.workflow;
    let workflow_resource_id = workflow.value.to_ascii_lowercase();
    if !deployment.id.eq_ignore_ascii_case(deployment_id)
        || deployment.properties.provisioning_state != "Succeeded"
        || !workflow.kind.eq_ignore_ascii_case("string")
        || !scoped_workflow_id(&workflow_resource_id, context)
    {
        return Err(invalid());
    }
    Ok(workflow_resource_id)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CallbackBasePath {
    base_path: String,
}

fn callback_hostname(response: &[u8]) -> AppResult<String> {
    if response.len() > ARM_READBACK_LIMIT {
        return Err(invalid());
    }
    let path: CallbackBasePath = serde_json::from_slice(response).map_err(|_| invalid())?;
    let authority = path
        .base_path
        .strip_prefix("https://")
        .and_then(|suffix| suffix.split_once('/'))
        .map(|(authority, _)| authority)
        .ok_or_else(invalid)?;
    let url = reqwest::Url::parse(&path.base_path).map_err(|_| invalid())?;
    let hostname = url.domain().ok_or_else(invalid)?;
    if !authority
        .strip_suffix(":443")
        .unwrap_or(authority)
        .eq_ignore_ascii_case(hostname)
        || !valid_endpoint_host(hostname)
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.path().starts_with("/workflows/")
        || !url.path().ends_with("/paths/invoke")
        || path
            .base_path
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control() || byte == b'\\')
    {
        return Err(invalid());
    }
    Ok(hostname.to_owned())
}

async fn read_pre_hook_workflow<F, T>(
    context: &OperationEvidenceContext,
    deployment_id: &str,
    mut query: F,
) -> AppResult<Observation>
where
    F: FnMut(CommandSpec) -> T,
    T: Future<Output = AppResult<Vec<u8>>>,
{
    let workflow_resource_id = read_arm_workflow(context, deployment_id, &mut query).await?;
    read_callback(context, workflow_resource_id, query).await
}

async fn read_callback<F, T>(
    context: &OperationEvidenceContext,
    workflow_resource_id: String,
    mut query: F,
) -> AppResult<Observation>
where
    F: FnMut(CommandSpec) -> T,
    T: Future<Output = AppResult<Vec<u8>>>,
{
    let subscription = context
        .subscription_id
        .as_deref()
        .and_then(|id| Uuid::parse_str(id).ok())
        .ok_or_else(invalid)?
        .to_string();
    let url = format!(
        "https://management.azure.com{workflow_resource_id}/triggers/manual/listCallbackUrl?api-version=2019-05-01"
    );
    // The ARM action reads the existing trigger metadata. Project the unsigned
    // base path so the GUI never receives the signed URL or its SAS queries.
    // Azure CLI applies the projection after it receives the HTTP body.
    // Override file logging for this child even when the user's config enables it.
    let read = arm_read("POST", &subscription, &url, "{basePath:basePath}")
        .env("AZURE_LOGGING_ENABLE_LOG_FILE", "false");
    read.validate().map_err(|_| invalid())?;
    let hostname = callback_hostname(&query(read).await?)?;
    Ok(Observation {
        workflow_resource_id,
        hostname,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WorkflowIdentity {
    id: String,
    principal_id: Uuid,
}

async fn read_workflow_principal(
    context: &OperationEvidenceContext,
    workflow: &str,
    query: impl AsyncFnOnce(CommandSpec) -> AppResult<Vec<u8>>,
) -> AppResult<Uuid> {
    if context.azure_cloud.as_deref() != Some("AzureCloud")
        || !scoped_workflow_id(workflow, context)
    {
        return Err(invalid());
    }
    let subscription = context
        .subscription_id
        .as_deref()
        .and_then(|id| Uuid::parse_str(id).ok())
        .filter(|id| !id.is_nil())
        .ok_or_else(invalid)?;
    let url = format!("https://management.azure.com{workflow}?api-version=2019-05-01");
    let read = arm_get(
        &subscription.to_string(),
        &url,
        "{id:id,principalId:identity.principalId}",
    )
    .env("AZURE_LOGGING_ENABLE_LOG_FILE", "false");
    read.validate().map_err(|_| invalid())?;
    let response = query(read).await?;
    if response.len() > ARM_READBACK_LIMIT {
        return Err(invalid());
    }
    let identity: WorkflowIdentity = serde_json::from_slice(&response).map_err(|_| invalid())?;
    if !identity.id.eq_ignore_ascii_case(workflow) || identity.principal_id.is_nil() {
        return Err(invalid());
    }
    Ok(identity.principal_id)
}

fn arm_get(subscription: &str, url: &str, projection: &str) -> CommandSpec {
    arm_read("GET", subscription, url, projection)
}

fn arm_read(method: &str, subscription: &str, url: &str, projection: &str) -> CommandSpec {
    CommandSpec::new(
        Executable::AzureCli,
        [
            "rest",
            "--method",
            method,
            "--url",
            url,
            "--subscription",
            subscription,
            "--output",
            "json",
            "--only-show-errors",
            "--query",
            projection,
        ],
    )
}

async fn capture_arm(spec: CommandSpec) -> AppResult<Vec<u8>> {
    let output = capture_raw(spec, ARM_READBACK_TIMEOUT, ARM_READBACK_LIMIT + 1)
        .await
        .map_err(|_| invalid())?;
    if !output.success {
        return Err(invalid());
    }
    Ok(output.stdout)
}

/// Independent native admission for an already deployed workflow. No IPC
/// deserializer, project-file importer or azd locator can create one. Only
/// the offline fixture supplies this capability until a selector is qualified.
pub(crate) struct PriorDeployment {
    path: String,
    context: OperationEvidenceContext,
    deployment_id: String,
    workflow_id: String,
    principal: Uuid,
    application: (Uuid, Uuid),
    saved: SavedEnvironment,
    pub(crate) binding: crate::graph_session::GraphBinding,
    pub(crate) operator: String,
    #[cfg(test)]
    pub(crate) responses: std::sync::Mutex<std::collections::VecDeque<Vec<u8>>>,
}

impl PriorDeployment {
    pub(crate) fn matches(&self, target: &AdoptionTarget) -> bool {
        self.workflow_id == target.workflow_resource_id
            && self.principal == target.workflow_principal_id
    }

    pub(crate) fn current(
        &self,
        database: &Database,
        path: &str,
        environment: &str,
        object: Uuid,
        client: Option<Uuid>,
    ) -> bool {
        self.path == path
            && self.context.environment == environment
            && self.application.0 == object
            && Some(self.application.1) == client
            && !self.principal.is_nil()
            && self.context.azure_cloud.as_deref() == Some("AzureCloud")
            && self
                .context
                .tenant_id
                .as_ref()
                .is_some_and(|id| id.eq_ignore_ascii_case(&self.binding.tenant_id))
            && self.saved.workflow_resource_id.as_ref() == Some(&self.workflow_id)
            && self.saved.workflow_principal_id == Some(self.principal)
            && self.saved.inputs.application_object_id == Some(object)
            && self.saved.inputs.application_client_id == client
            && saved_environment(database, path, &self.context).as_ref() == Some(&self.saved)
    }

    async fn query(&self, spec: CommandSpec) -> AppResult<Vec<u8>> {
        #[cfg(test)]
        {
            assert!(matches!(spec.executable, Executable::AzureCli));
            assert_eq!(spec.args[0], "rest");
            let mut replies = self.responses.lock().unwrap();
            let subscription = self.context.subscription_id.as_deref().unwrap();
            assert_eq!(spec.args[6], subscription);
            let (method, path) = match replies.len() {
                4 => (
                    "GET",
                    format!("/subscriptions/{subscription}?api-version=2022-12-01"),
                ),
                3 => (
                    "GET",
                    format!(
                        "{}?api-version=2025-04-01",
                        self.deployment_id.to_ascii_lowercase()
                    ),
                ),
                2 => (
                    "GET",
                    format!("{}?api-version=2019-05-01", self.workflow_id),
                ),
                1 => (
                    "POST",
                    format!(
                        "{}/triggers/manual/listCallbackUrl?api-version=2019-05-01",
                        self.workflow_id
                    ),
                ),
                _ => panic!("unexpected prior deployment request"),
            };
            assert_eq!(spec.args[2], method);
            assert_eq!(spec.args[4], format!("https://management.azure.com{path}"));
            replies.pop_front().ok_or_else(invalid)
        }
        #[cfg(not(test))]
        capture_arm(spec).await
    }

    pub(crate) async fn read(&self) -> AppResult<String> {
        let id = scoped_deployment_id(&self.deployment_id, &self.context)?;
        let workflow = read_arm_workflow(&self.context, &id, |spec| self.query(spec)).await?;
        if workflow != self.workflow_id {
            return Err(invalid());
        }
        let principal = read_workflow_principal(&self.context, &workflow, async |spec| {
            self.query(spec).await
        })
        .await?;
        if principal != self.principal {
            return Err(invalid());
        }
        Ok(
            read_callback(&self.context, workflow, |spec| self.query(spec))
                .await?
                .hostname,
        )
    }

    #[cfg(test)]
    pub(crate) fn fixture(
        database: &Database,
        path: &str,
        context: OperationEvidenceContext,
        binding: crate::graph_session::GraphBinding,
        operator: String,
    ) -> Self {
        let saved = saved_environment(database, path, &context).unwrap();
        Self {
            path: path.into(),
            context,
            saved,
            binding,
            operator,
            deployment_id: "/subscriptions/22222222-2222-4222-8222-222222222222/resourceGroups/rg-fixture/providers/Microsoft.Resources/deployments/dev-prior".into(),
            workflow_id: "/subscriptions/22222222-2222-4222-8222-222222222222/resourcegroups/rg-fixture/providers/microsoft.logic/workflows/example".into(),
            principal: Uuid::parse_str("cccccccc-cccc-4ccc-8ccc-cccccccccccc").unwrap(),
            application: (
                Uuid::parse_str("33333333-3333-4333-8333-333333333333").unwrap(),
                Uuid::parse_str("44444444-4444-4444-8444-444444444444").unwrap(),
            ),
            responses: Default::default(),
        }
    }
}

impl PreparedCapture {
    pub(super) async fn verify(
        self,
        persistence: &OperationPersistence,
    ) -> AppResult<VerifiedCapture> {
        #[cfg(all(test, windows))]
        let workflow = if let Some(fixture) = self.fixture {
            let mut responses = fixture.responses.into_iter();
            read_pre_hook_workflow(&self.context, &self.deployment_id, |_| {
                std::future::ready(responses.next().ok_or_else(invalid))
            })
            .await?
        } else {
            read_pre_hook_workflow(&self.context, &self.deployment_id, capture_arm).await?
        };
        #[cfg(not(all(test, windows)))]
        let workflow =
            read_pre_hook_workflow(&self.context, &self.deployment_id, capture_arm).await?;

        if saved_environment(
            &persistence.database,
            &persistence.project_path,
            &self.context,
        )
        .as_ref()
            != Some(&self.admitted)
        {
            return Err(invalid());
        }
        Ok(VerifiedCapture {
            saved: self.admitted,
            deployment_id: self.deployment_id,
            workflow,
            approved_application: None,
            approval: None,
        })
    }
}

impl VerifiedCapture {
    pub(super) fn while_approved<T>(&self, launch: impl FnOnce() -> T) -> AppResult<T> {
        if let Some(approval) = &self.approval {
            return approval.while_current(launch).ok_or_else(|| {
                AppError::Invalid("The approved application operator session changed.".into())
            });
        }
        #[cfg(all(test, windows))]
        {
            return Ok(launch());
        }
        #[cfg(not(all(test, windows)))]
        Err(invalid())
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Observation {
    workflow_resource_id: String,
    hostname: String,
}

#[derive(Serialize)]
pub(super) struct Receipt {
    operation_id: String,
    project_path: String,
    context: OperationEvidenceContext,
    producer_sha256: String,
    deployment_id: String,
    saved_environment: SavedEnvironment,
    observation: Observation,
    #[serde(skip)]
    valid: bool,
}

fn invalid() -> AppError {
    AppError::Invalid("The reviewed workflow capture does not match this deployment.".into())
}

fn scoped_workflow_id(resource_id: &str, context: &OperationEvidenceContext) -> bool {
    let (Some(subscription), Some(group)) = (&context.subscription_id, &context.resource_group)
    else {
        return false;
    };
    let prefix = format!(
        "/subscriptions/{}/resourcegroups/{}/providers/microsoft.logic/workflows/",
        subscription.to_ascii_lowercase(),
        group.to_ascii_lowercase()
    );
    resource_id.strip_prefix(&prefix).is_some_and(|name| {
        name.len() <= 80
            && name
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            && name.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte)
            })
    })
}

fn saved_environment(
    database: &Database,
    path: &str,
    expected: &OperationEvidenceContext,
) -> Option<SavedEnvironment> {
    let selection_revision = database.project_selection_revision(path).ok()??;
    let project = database
        .projects()
        .ok()?
        .into_iter()
        .find(|p| p.path == path)?;
    if project.id != expected.project_id || project.environment.as_deref()? != expected.environment
    {
        return None;
    }
    let snapshot = database.project_template_exact(path).ok()??;
    if snapshot.entry.repository != REPOSITORY
        || snapshot.entry.id != expected.template_id
        || Some(snapshot.entry.commit.as_str()) != expected.revision.as_deref()
        || Some(snapshot.digest.as_str()) != expected.contract_digest.as_deref()
        || snapshot
            .entry
            .manifest
            .as_ref()?
            .application_ownership
            .is_none()
    {
        return None;
    }
    let saved = read_complete_environment_snapshot(Path::new(path), &expected.environment)?;
    let saved_value = |name: &str| saved.values.get(name).map(String::as_str);
    let group = saved_value("AZURE_RESOURCE_GROUP")?;
    let valid_uuid = |id: Option<&str>| {
        id.and_then(|value| Uuid::parse_str(value).ok())
            .is_some_and(|value| !value.is_nil())
    };
    if saved_value("AZD_GUI_AZURE_CLOUD") != Some("AzureCloud")
        || saved_value("AZD_GUI_AZURE_CLOUD") != expected.azure_cloud.as_deref()
        || saved_value("AZURE_TENANT_ID") != expected.tenant_id.as_deref()
        || saved_value("AZURE_SUBSCRIPTION_ID") != expected.subscription_id.as_deref()
        || Some(group) != expected.resource_group.as_deref()
        || !valid_uuid(expected.tenant_id.as_deref())
        || !valid_uuid(expected.subscription_id.as_deref())
        || crate::deployment::validate_resource_group(Some(group)).is_err()
        || group.is_empty()
        || database.project_selection_revision(path).ok()?? != selection_revision
    {
        return None;
    }

    let entries: BTreeMap<_, _> = saved.values.iter().collect();
    let inputs: BTreeMap<_, _> = entries
        .iter()
        .filter(|(key, _)| {
            !OUTPUTS.contains(&key.as_str())
                && !matches!(key.as_str(), APPLICATION_OBJECT_ID | APPLICATION_CLIENT_ID)
        })
        .collect();
    let application_id = |name| {
        let value = saved_value(name)
            .map(str::trim)
            .filter(|value| !value.is_empty());
        match value {
            Some(value) => {
                let id = Uuid::parse_str(value).ok().filter(|id| !id.is_nil())?;
                Some(Some(id))
            }
            None => Some(None),
        }
    };
    Some(SavedEnvironment {
        inputs: CaptureInputs {
            selection_revision,
            digest: Sha256::digest(serde_json::to_vec(&inputs).ok()?).into(),
            application_object_id: application_id(APPLICATION_OBJECT_ID)?,
            application_client_id: application_id(APPLICATION_CLIENT_ID)?,
        },
        modified: saved.modified?,
        digest: Sha256::digest(serde_json::to_vec(&entries).ok()?).into(),
        workflow_resource_id: saved_value(WORKFLOW_ID).map(str::to_ascii_lowercase),
        workflow_principal_id: saved_value(WORKFLOW_PRINCIPAL)
            .and_then(|id| Uuid::parse_str(id).ok())
            .filter(|id| !id.is_nil()),
    })
}

impl Capture {
    pub(super) fn prepare(
        &mut self,
        kind: &str,
        persistence: Option<&OperationPersistence>,
    ) -> AppResult<(CommandSpec, PreparedCapture)> {
        let persistence = persistence.ok_or_else(invalid)?;
        let context = persistence.context.as_ref().ok_or_else(invalid)?;
        if !matches!(kind, "up" | "provision")
            || self.producer_revision.len() != 40
            || !self
                .producer_revision
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
            || context.revision.as_deref() != Some(self.producer_revision)
            || hex::encode(Sha256::digest(self.script.as_bytes())) != self.producer_sha256
        {
            return Err(invalid());
        }
        let deployment_id = self.readback.take_locator(context)?;
        let saved = saved_environment(&persistence.database, &persistence.project_path, context)
            .ok_or_else(invalid)?;
        // Execute the verified bytes passed by the host, away from project files.
        let assets = Arc::new(tempfile::tempdir()?);
        let mut spec = CommandSpec::new(
            Executable::PowerShell,
            [
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                self.script.as_str(),
            ],
        )
        .cwd(assets.path());
        spec.assets = Some(assets);
        #[cfg(all(test, windows))]
        {
            spec.offline_workflow_powershell = self.offline_powershell.clone();
        }
        Ok((
            spec,
            PreparedCapture {
                admitted: saved,
                deployment_id,
                context: context.clone(),
                #[cfg(all(test, windows))]
                fixture: self.readback.fixture.take(),
            },
        ))
    }

    pub(super) async fn authorize(
        &mut self,
        verified: &mut VerifiedCapture,
        spec: &mut CommandSpec,
        operation_id: &str,
        persistence: &OperationPersistence,
    ) -> AppResult<()> {
        let (target, decision, principal) = match self.admission.take().ok_or_else(invalid)? {
            #[cfg(all(test, windows))]
            HookAdmission::OfflineFixture => return Ok(()),
            HookAdmission::ApprovedAdoption {
                target,
                decision,
                #[cfg(all(test, windows))]
                identity_response,
            } => {
                let context = persistence.context.as_ref().ok_or_else(invalid)?;
                let workflow = &verified.workflow.workflow_resource_id;
                if verified.saved.workflow_resource_id.as_ref() != Some(workflow) {
                    return Err(invalid());
                }
                #[cfg(all(test, windows))]
                let query = async move |_| Ok(identity_response);
                #[cfg(not(all(test, windows)))]
                let query = capture_arm;
                let principal = read_workflow_principal(context, workflow, query).await?;
                if verified.saved.workflow_principal_id != Some(principal) {
                    return Err(invalid());
                }
                (target, decision, principal)
            }
        };
        let challenge = AdoptionTarget {
            operation_id: operation_id.into(),
            workflow_resource_id: verified.workflow.workflow_resource_id.clone(),
            hostname: verified.workflow.hostname.clone(),
            workflow_principal_id: principal,
        };
        let denied = || AppError::Invalid("Application adoption was not approved.".into());
        target.send(challenge.clone()).map_err(|_| denied())?;
        let approval = tokio::time::timeout(Duration::from_secs(300), decision)
            .await
            .map_err(|_| denied())?
            .map_err(|_| denied())?;
        let context = persistence.context.as_ref().ok_or_else(invalid)?;
        let selectors = approval.admit(
            &challenge,
            &persistence.database,
            &persistence.project_path,
            &context.environment,
        )?;
        let approved = selectors.application;
        let scope_id = |value: Option<&str>| value.and_then(|id| Uuid::parse_str(id).ok());
        if scope_id(context.tenant_id.as_deref()) != Some(selectors.tenant)
            || scope_id(context.subscription_id.as_deref()) != Some(selectors.subscription)
            || verified.saved.inputs.application_object_id != Some(approved.0)
            || verified
                .saved
                .inputs
                .application_client_id
                .is_some_and(|client| client != approved.1)
            || saved_environment(&persistence.database, &persistence.project_path, context).as_ref()
                != Some(&verified.saved)
        {
            return Err(invalid());
        }
        for (key, value) in [
            (WORKFLOW_ID, verified.workflow.workflow_resource_id.clone()),
            (WORKFLOW_PRINCIPAL, principal.to_string()),
            (
                "AZD_GUI_APPROVED_WORKFLOW_PRINCIPAL_ID",
                principal.to_string(),
            ),
            ("AZD_GUI_APPROVED_TENANT_ID", selectors.tenant.to_string()),
            (
                "AZD_GUI_APPROVED_SUBSCRIPTION_ID",
                selectors.subscription.to_string(),
            ),
            ("AZD_GUI_APPROVED_OPERATOR_ACCOUNT", selectors.account),
            (
                "AZD_GUI_APPROVED_WORKFLOW_RESOURCE_ID",
                verified.workflow.workflow_resource_id.clone(),
            ),
            (
                "AZD_GUI_APPROVED_WORKFLOW_HOSTNAME",
                verified.workflow.hostname.clone(),
            ),
            (
                "AZD_GUI_APPROVED_APPLICATION_OBJECT_ID",
                approved.0.to_string(),
            ),
            (
                "AZD_GUI_APPROVED_APPLICATION_CLIENT_ID",
                approved.1.to_string(),
            ),
            (APPLICATION_OBJECT_ID, approved.0.to_string()),
            (APPLICATION_CLIENT_ID, approved.1.to_string()),
            ("AZURE_TENANT_ID", selectors.tenant.to_string()),
            ("AZURE_SUBSCRIPTION_ID", selectors.subscription.to_string()),
            (
                "AZURE_RESOURCE_GROUP",
                context.resource_group.clone().ok_or_else(invalid)?,
            ),
            ("AZURE_ENV_NAME", context.environment.clone()),
        ] {
            spec.environment
                .retain(|(existing, _)| !existing.eq_ignore_ascii_case(key));
            spec.environment.push((key.into(), value));
        }
        verified.approved_application = Some(approved);
        verified.approval = Some(approval);
        Ok(())
    }

    pub(super) fn complete(
        self,
        event: &OperationEvent,
        persistence: &OperationPersistence,
        prepared: VerifiedCapture,
        observation: Option<Observation>,
    ) {
        let Some(observation) = observation else {
            return;
        };
        if event.state != "succeeded"
            || observation.workflow_resource_id != prepared.workflow.workflow_resource_id
            || observation.hostname != prepared.workflow.hostname
        {
            return;
        }
        let Some(context) = persistence.context.clone() else {
            return;
        };
        let Some(saved_environment) =
            saved_environment(&persistence.database, &persistence.project_path, &context)
        else {
            return;
        };
        // Saved output is only a consistency check against the independently
        // supplied ID and the reviewed child's observation.
        if !prepared
            .saved
            .inputs
            .matches_final(&saved_environment.inputs)
            || prepared
                .approved_application
                .is_some_and(|(object, client)| {
                    saved_environment.workflow_principal_id != prepared.saved.workflow_principal_id
                        || saved_environment.inputs.application_object_id != Some(object)
                        || saved_environment.inputs.application_client_id != Some(client)
                })
            || saved_environment.workflow_resource_id.as_deref()
                != Some(prepared.workflow.workflow_resource_id.as_str())
        {
            return;
        }
        let mut receipt = Receipt {
            operation_id: event.operation_id.clone(),
            project_path: persistence.project_path.clone(),
            context,
            producer_sha256: self.producer_sha256,
            deployment_id: prepared.deployment_id,
            saved_environment,
            observation,
            valid: true,
        };
        if receipt.current_hostname(&persistence.database).is_some() {
            let _ = self.completion.send(receipt);
        }
    }
}

impl Receipt {
    // Recheck before a native consumer uses the hostname. No I/O to the cloud.
    pub(super) fn current_hostname(&mut self, database: &Database) -> Option<&str> {
        self.valid = self.valid
            && saved_environment(database, &self.project_path, &self.context).as_ref()
                == Some(&self.saved_environment)
            && matches!(
                database.is_current_workflow_operation(&self.project_path, &self.operation_id),
                Ok(true)
            );
        self.valid.then_some(&self.observation.hostname)
    }
}

pub(super) async fn read_observation(reader: impl AsyncRead + Unpin) -> Option<Observation> {
    // Drain the pipe even after overflow, then reject the entire result.
    let bytes = read_bounded_output(reader, LIMIT + 1).await.ok()?;
    if bytes.len() > LIMIT {
        return None;
    }
    let observation: Observation = serde_json::from_slice(&bytes).ok()?;
    valid_endpoint_host(&observation.hostname).then_some(observation)
}

#[cfg(all(test, windows))]
mod tests;
