//! Native-only evidence for the registered azd-pim workflow producer.
//! Generic azd output and saved artifacts never enter this channel.
use super::workflow_producer::ProvisionProject;
use super::{read_bounded_output, CommandSpec, Executable, OperationPersistence};
use crate::{
    application_ownership::valid_endpoint_host,
    error::{AppError, AppResult},
    evidence::{read_complete_environment_snapshot, EnvironmentSnapshot, OperationEvidenceContext},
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
    time::SystemTime,
};
use tokio::{io::AsyncRead, sync::oneshot};
use uuid::Uuid;

#[cfg(windows)]
#[cfg_attr(not(test), allow(dead_code))]
mod windows_locator;

pub(super) mod provision_inputs;

const REPOSITORY: &str = "https://github.com/nathanmcnulty/azd-pim";

const LIMIT: usize = 1024;
#[cfg_attr(not(all(test, windows)), allow(dead_code))]
const AZD_DEPLOYMENT_ID_FILE: &str = "AZD_DEPLOYMENT_ID_FILE";
const ARM_READBACK_LIMIT: usize = 64 * 1024;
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

#[derive(Clone, Copy, PartialEq, Eq)]
struct ReviewBinding {
    ids: (Uuid, Uuid),
    enabled: bool,
    // Only matching-marker recovery may compare across switch-off.
    except_switch: [u8; 32],
}

#[derive(PartialEq, Eq, Serialize)]
pub(super) struct SavedEnvironment {
    // GUI-only selectors. Never flow into lifecycle CaptureInputs.
    #[serde(skip)]
    review: Option<ReviewBinding>,
    inputs: CaptureInputs,
    modified: SystemTime,
    digest: [u8; 32],
    workflow_resource_id: Option<String>,
    #[serde(skip)]
    workflow_principal_id: Option<Uuid>,
}

pub(super) struct Capture {
    // These values belong to a native registration, not template metadata or IPC.
    producer_revision: &'static str,
    producer_sha256: String,
    script: String,
    // Own the isolated deployment source through process completion. The
    // registered project remains the authority for saved inputs and history.
    provision_project: Option<ProvisionProject>,
    readback: DeploymentReadback,
    #[cfg(not(test))]
    arm: Option<arm::Lease>,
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
    #[cfg(test)]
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
    #[serde(rename = "AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID")]
    principal: ArmStringOutput,
}

#[derive(Deserialize)]
struct ArmStringOutput {
    #[serde(rename = "type")]
    kind: String,
    value: String,
}

#[cfg(test)]
struct ReadbackFixture {
    responses: [Vec<u8>; 4],
}

pub(super) struct PreparedCapture {
    admitted: SavedEnvironment,
    deployment_id: String,
    context: OperationEvidenceContext,
    #[cfg(not(test))]
    arm: arm::Lease,
    #[cfg(test)]
    fixture: Option<ReadbackFixture>,
}

pub(super) struct VerifiedCapture {
    saved: SavedEnvironment,
    deployment_id: String,
    workflow: Observation,
    workflow_principal: Uuid,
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
            #[cfg(test)]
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
) -> AppResult<WorkflowIdentity>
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
        "{{id:id,properties:{{provisioningState:properties.provisioningState,outputs:{{{WORKFLOW_ID}:properties.outputs.{WORKFLOW_ID},{WORKFLOW_PRINCIPAL}:properties.outputs.{WORKFLOW_PRINCIPAL}}}}}}}"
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
    let principal = deployment.properties.outputs.principal;
    if !principal.kind.eq_ignore_ascii_case("string") {
        return Err(invalid());
    }
    Ok(WorkflowIdentity {
        id: workflow_resource_id,
        principal_id: required_id(Some(&principal.value))?,
    })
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
) -> AppResult<(Observation, Uuid)>
where
    F: FnMut(serde_json::Value) -> T,
    T: Future<Output = AppResult<Vec<u8>>>,
{
    let mut read = |workflow, spec| {
        let request = owned_arm_parameters(context, deployment_id, workflow, spec);
        let reply = request.map(&mut query);
        async move { reply?.await }
    };
    let workflow = read_arm_workflow(context, deployment_id, |spec| read(None, spec)).await?;
    let principal = read_workflow_principal(context, &workflow.id, async |spec| {
        read(Some(&workflow.id), spec).await
    })
    .await?;
    if principal != workflow.principal_id {
        return Err(invalid());
    }
    let observation = read_callback(context, workflow.id.clone(), |spec| {
        read(Some(&workflow.id), spec)
    })
    .await?;
    Ok((observation, principal))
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

// Only the worker's fixed projections cross its RPC. No CLI process is
// started, and initial reads do not require a guessed workflow name.
fn owned_arm_parameters(
    context: &OperationEvidenceContext,
    deployment: &str,
    workflow: Option<&str>,
    spec: CommandSpec,
) -> AppResult<serde_json::Value> {
    let sub = context
        .subscription_id
        .as_deref()
        .and_then(|value| Uuid::parse_str(value).ok())
        .filter(|id| !id.is_nil())
        .ok_or_else(invalid)?
        .to_string();
    let group = context.resource_group.as_deref().ok_or_else(invalid)?;
    let deployment = scoped_deployment_id(deployment, context)?;
    let deployment_name = deployment.rsplit('/').next().ok_or_else(invalid)?;
    if context.azure_cloud.as_deref() != Some("AzureCloud")
        || workflow.is_some_and(|id| !scoped_workflow_id(id, context))
        || !matches!(spec.executable, Executable::AzureCli)
        || spec
            .args
            .get(6)
            .is_none_or(|arg| !arg.eq_ignore_ascii_case(&sub))
    {
        return Err(invalid());
    }
    let prefix = "https://management.azure.com";
    let matches = |method: &str, url: String| {
        spec.args.get(2).is_some_and(|arg| arg == method) && spec.args.get(4) == Some(&url)
    };
    let (operation, workflow_name) = if matches(
        "GET",
        format!("{prefix}/subscriptions/{sub}?api-version=2022-12-01"),
    ) {
        ("subscription", "")
    } else if matches(
        "GET",
        format!("{prefix}{deployment}?api-version=2025-04-01"),
    ) {
        ("deployment", "")
    } else {
        let workflow = workflow.ok_or_else(invalid)?;
        let name = workflow.rsplit('/').next().ok_or_else(invalid)?;
        if matches("GET", format!("{prefix}{workflow}?api-version=2019-05-01")) {
            ("workflow", name)
        } else if matches(
            "POST",
            format!("{prefix}{workflow}/triggers/manual/listCallbackUrl?api-version=2019-05-01"),
        ) {
            ("callback", name)
        } else {
            return Err(invalid());
        }
    };
    Ok(serde_json::json!({
        "subscription": sub,
        "group": group,
        "deployment": deployment_name,
        "workflow": workflow_name,
        "operation": operation,
    }))
}

mod arm;
#[cfg(test)]
pub(crate) use arm::Replies as ArmReplies;

/// Bound prior-deployment reads only. This path does not consume an azd
/// lifecycle locator or authorize checkpoint changes.
pub(crate) struct PriorTarget {
    legacy: bool,
    arm: arm::Lease,
    path: String,
    context: OperationEvidenceContext,
    workflow_id: String,
    principal: Uuid,
    application: (Uuid, Uuid),
    saved: SavedEnvironment,
    #[cfg(test)]
    pub(crate) responses: ArmReplies,
}

impl PriorTarget {
    #[cfg(test)]
    pub(crate) fn capture(
        database: &Database,
        path: &str,
        context: OperationEvidenceContext,
        worker: &crate::graph_session::ApplicationWorker,
        #[cfg(test)] responses: ArmReplies,
    ) -> AppResult<Self> {
        Self::capture_for(
            database,
            path,
            context,
            worker,
            false,
            #[cfg(test)]
            responses,
        )
    }

    pub(crate) fn capture_for(
        database: &Database,
        path: &str,
        context: OperationEvidenceContext,
        worker: &crate::graph_session::ApplicationWorker,
        legacy: bool,
        #[cfg(test)] responses: ArmReplies,
    ) -> AppResult<Self> {
        let (saved, _) =
            verified_environment_for(database, path, &context, legacy).ok_or_else(invalid)?;
        if legacy && saved.review.is_none() {
            return Err(invalid());
        }
        let application = match saved.review {
            Some(binding) if binding.enabled => binding.ids,
            Some(_) => return Err(invalid()),
            None => (
                saved.inputs.application_object_id.ok_or_else(invalid)?,
                saved.inputs.application_client_id.ok_or_else(invalid)?,
            ),
        };
        let workflow_id = saved.workflow_resource_id.clone().ok_or_else(invalid)?;
        if !scoped_workflow_id(&workflow_id, &context) {
            return Err(invalid());
        }
        let arm = arm::Lease::issue(
            &context,
            worker,
            saved.review.is_some(),
            #[cfg(test)]
            &responses,
        )?;
        Ok(Self {
            legacy,
            arm,
            path: path.into(),
            context,
            workflow_id,
            principal: saved.workflow_principal_id.ok_or_else(invalid)?,
            application,
            saved,
            #[cfg(test)]
            responses,
        })
    }

    pub(crate) fn while_authorized<T>(&self, action: impl FnOnce() -> T) -> Option<T> {
        self.arm.guard(action)
    }

    pub(crate) fn deployment_id(&self, input: &str) -> AppResult<String> {
        if input.len() > LIMIT {
            return Err(invalid());
        }
        scoped_deployment_id(input, &self.context)
    }

    pub(crate) fn project(&self) -> &str {
        &self.path
    }

    pub(crate) fn scope(&self) -> (&OperationEvidenceContext, i64) {
        (&self.context, self.saved.inputs.selection_revision)
    }

    pub(crate) fn workflow(&self) -> (&str, Uuid) {
        (&self.workflow_id, self.principal)
    }

    pub(crate) fn review_profile(&self) -> bool {
        self.saved.review.is_some()
    }

    pub(crate) fn current(
        &self,
        database: &Database,
        path: &str,
        environment: &str,
        object: Uuid,
        client: Option<Uuid>,
    ) -> bool {
        self.while_authorized(|| ()).is_some()
            && self.path == path
            && self.context.environment == environment
            && self.application.0 == object
            && Some(self.application.1) == client
            && !self.principal.is_nil()
            && self.context.azure_cloud.as_deref() == Some("AzureCloud")
            && self.saved.workflow_resource_id.as_ref() == Some(&self.workflow_id)
            && self.saved.workflow_principal_id == Some(self.principal)
            && match self.saved.review {
                Some(binding) => binding.enabled && binding.ids == self.application,
                None => {
                    self.saved.inputs.application_object_id == Some(object)
                        && self.saved.inputs.application_client_id == client
                }
            }
            && verified_environment_for(database, path, &self.context, self.legacy)
                .is_some_and(|(s, _)| s == self.saved)
    }

    // A retained prior can only inspect the same pending operation after
    // disabling review. Compare every saved input except the switch itself.
    #[cfg(target_os = "linux")]
    pub(crate) fn recovery_current(
        &self,
        database: &Database,
        path: &str,
        environment: &str,
        object: Uuid,
        client: Option<Uuid>,
    ) -> bool {
        if self.current(database, path, environment, object, client) {
            return true;
        }
        let Some(binding) = self.saved.review else {
            return false;
        };
        let pair = binding.ids;
        let Some(now) = saved_environment(database, path, &self.context) else {
            return false;
        };
        self.while_authorized(|| ()).is_some()
            && self.path == path
            && self.context.environment == environment
            && self.application == pair
            && pair.0 == object
            && Some(pair.1) == client
            && !self.principal.is_nil()
            && self.context.azure_cloud.as_deref() == Some("AzureCloud")
            && now.inputs.selection_revision == self.saved.inputs.selection_revision
            && now.workflow_resource_id.as_ref() == Some(&self.workflow_id)
            && now.workflow_principal_id == Some(self.principal)
            && binding.enabled
            && now.review
                == Some(ReviewBinding {
                    enabled: false,
                    ..binding
                })
    }

    async fn query(
        &self,
        database: &Database,
        deployment: &str,
        spec: CommandSpec,
        current: &impl Fn() -> bool,
    ) -> AppResult<Vec<u8>> {
        let bytes = self
            .query_inner(database, deployment, spec, current)
            .await?;
        #[cfg(target_os = "linux")]
        if self.legacy && !crate::application_ownership::adoption::legacy::unique(&bytes) {
            return Err(invalid());
        }
        Ok(bytes)
    }

    async fn query_inner(
        &self,
        database: &Database,
        _deployment: &str,
        spec: CommandSpec,
        current: &impl Fn() -> bool,
    ) -> AppResult<Vec<u8>> {
        if self.review_profile()
            && !self.current(
                database,
                &self.path,
                &self.context.environment,
                self.application.0,
                Some(self.application.1),
            )
            || !current()
        {
            return Err(invalid());
        }
        #[cfg(test)]
        {
            assert!(matches!(spec.executable, Executable::AzureCli));
            assert_eq!(spec.args[0], "rest");
            let reply = self
                .arm
                .dispatch(|program| {
                    let mut replies = self.responses.try_lock().map_err(|_| invalid())?;
                    let subscription = self.context.subscription_id.as_deref().unwrap();
                    assert_eq!(spec.args[6], subscription);
                    let (method, path) = match replies.len() {
                        4 => (
                            "GET",
                            format!("/subscriptions/{subscription}?api-version=2022-12-01"),
                        ),
                        3 => ("GET", format!("{}?api-version=2025-04-01", _deployment)),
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
                    if let Some(program) = program {
                        // The pinned synthetic CLI accepts only the exact four
                        // methods and projections, with an explicit subscription.
                        let (verb, query) = program
                            .lines()
                            .nth(4 - replies.len())
                            .and_then(|line| line.split_once('\t'))
                            .ok_or_else(invalid)?;
                        let url = format!("https://management.azure.com{path}");
                        if spec.args
                            != [
                                "rest",
                                "--method",
                                verb,
                                "--url",
                                &url,
                                "--subscription",
                                subscription,
                                "--output",
                                "json",
                                "--only-show-errors",
                                "--query",
                                query,
                            ]
                        {
                            return Err(invalid());
                        }
                    }
                    replies.pop_front().ok_or_else(invalid)
                })
                .ok_or_else(invalid)??;
            // Let the offline caller suspend between actual request boundaries.
            tokio::task::yield_now().await;
            if !current() {
                return Err(invalid());
            }
            // Reacquire both authorities after suspension. Provider ownership
            // alone does not make a response current after Graph revocation.
            self.arm.dispatch(|_| reply).ok_or_else(invalid)
        }
        #[cfg(not(test))]
        {
            let parameters =
                owned_arm_parameters(&self.context, _deployment, Some(&self.workflow_id), spec)?;
            self.arm.read(&self.context, parameters, current).await
        }
    }

    pub(crate) async fn read(
        &self,
        database: &Database,
        deployment: &str,
        current: impl Fn() -> bool,
    ) -> AppResult<String> {
        let id = self.deployment_id(deployment)?;
        let workflow = read_arm_workflow(&self.context, &id, |spec| {
            self.query(database, &id, spec, &current)
        })
        .await?;
        if workflow.id != self.workflow_id || workflow.principal_id != self.principal {
            return Err(invalid());
        }
        let principal = read_workflow_principal(&self.context, &workflow.id, async |spec| {
            self.query(database, &id, spec, &current).await
        })
        .await?;
        if principal != self.principal {
            return Err(invalid());
        }
        Ok(read_callback(&self.context, workflow.id, |spec| {
            self.query(database, &id, spec, &current)
        })
        .await?
        .hostname)
    }
}

impl PreparedCapture {
    pub(super) async fn verify(
        self,
        persistence: &OperationPersistence,
    ) -> AppResult<VerifiedCapture> {
        let current = || {
            saved_environment(
                &persistence.database,
                &persistence.project_path,
                &self.context,
            )
            .as_ref()
                == Some(&self.admitted)
        };
        if !current() {
            return Err(invalid());
        }
        #[cfg(test)]
        let (workflow, workflow_principal) = {
            let mut responses = self.fixture.ok_or_else(invalid)?.responses.into_iter();
            read_pre_hook_workflow(&self.context, &self.deployment_id, |_| {
                std::future::ready(responses.next().ok_or_else(invalid))
            })
            .await?
        };
        #[cfg(not(test))]
        let (workflow, workflow_principal) =
            read_pre_hook_workflow(&self.context, &self.deployment_id, |parameters| {
                self.arm.read(&self.context, parameters, &current)
            })
            .await?;
        if !current() {
            return Err(invalid());
        }
        Ok(VerifiedCapture {
            saved: self.admitted,
            deployment_id: self.deployment_id,
            workflow,
            workflow_principal,
        })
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
    verified_saved_environment(database, path, expected).map(|(binding, _)| binding)
}

fn verified_saved_environment(
    database: &Database,
    path: &str,
    expected: &OperationEvidenceContext,
) -> Option<(SavedEnvironment, EnvironmentSnapshot)> {
    verified_environment_for(database, path, expected, false)
}

fn verified_environment_for(
    database: &Database,
    path: &str,
    expected: &OperationEvidenceContext,
    legacy: bool,
) -> Option<(SavedEnvironment, EnvironmentSnapshot)> {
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
    use crate::application_ownership::review_profile;
    let review = if review_profile::applies(&snapshot) {
        let stable: BTreeMap<_, _> = entries
            .iter()
            .filter(|(k, _)| k.as_str() != review_profile::SWITCH)
            .collect();
        Some(ReviewBinding {
            ids: if legacy {
                review_profile::legacy_ids(&saved.values)?
            } else {
                review_profile::ids(&saved.values)?
            },
            enabled: review_profile::enabled(&saved.values)?,
            except_switch: Sha256::digest(serde_json::to_vec(&stable).ok()?).into(),
        })
    } else {
        None
    };
    let binding = SavedEnvironment {
        review,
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
    };
    Some((binding, saved))
}

// Ordinary azd dispatches postprovision. The coordinator requires the exact
// private manifest with that project hook deferred before either stage.
#[cfg(test)]
const HOOK_FREE_FIXTURE: &[u8] = b"name: synthetic-workflow-capture\n";

#[cfg(test)]
fn require_deferred_fixture(project: &Path) -> AppResult<()> {
    use crate::component_provenance::{bounded_bytes, Root};
    let root = Root::open(project).map_err(|_| invalid())?;
    let file = root.file("azure.yaml").map_err(|_| invalid())?;
    use super::workflow_producer::manifest::{defer_postprovision, validation_fixture};
    let projected = defer_postprovision(&validation_fixture()).ok_or_else(invalid)?;
    let limit = HOOK_FREE_FIXTURE.len().max(projected.len()) as u64;
    let observed = bounded_bytes(file, limit).map_err(|_| invalid())?;
    if observed == HOOK_FREE_FIXTURE || observed == projected.as_bytes() {
        return Ok(());
    }
    Err(invalid())
}

// Source provenance alone cannot authorize an authentication mechanism. Both
// launch paths call this through admitted_context before owning a child or
// consuming a locator. Future pins must explicitly qualify both hooks.
fn require_owned_hook_authentication(revision: &str) -> AppResult<()> {
    let reason = match revision {
        super::workflow_producer::REVISION => {
            "The pinned PIM producer offers an owned same-user hook, but the GUI has no enrolled worker for it."
        }
        _ => "No owned same-user lifecycle hook is registered for this PIM producer.",
    };
    Err(AppError::Invalid(reason.into()))
}

#[cfg(test)]
#[test]
fn pinned_and_unknown_hook_revisions_require_reviewed_owned_authentication() {
    for revision in [
        super::workflow_producer::REVISION,
        "1111111111111111111111111111111111111111",
    ] {
        assert!(require_owned_hook_authentication(revision).is_err());
    }
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires the reviewed installed PIM source and PowerShell 7.6"]
fn exact_pinned_hooks_cannot_use_the_owned_read_planner_as_authentication() {
    use std::process::Command;

    let installed = std::env::var_os("AZD_GUI_WORKFLOW_RESOURCE_FIXTURE").unwrap();
    let pwsh = std::env::var_os("AZD_GUI_WORKFLOW_TEST_POWERSHELL").unwrap();
    let stage = ProvisionProject::from_installed_resources(Path::new(&installed)).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let script = scratch.path().join("Test-PinnedHookAuthentication.ps1");
    let responses = scratch.path().join("pim-responses.json");
    std::fs::write(
        &script,
        include_bytes!("../../tests/fixtures/graph/Test-PinnedHookAuthentication.ps1"),
    )
    .unwrap();
    std::fs::write(
        &responses,
        include_bytes!("../../graph-adapter-tests/pim-responses.json"),
    )
    .unwrap();
    let pwsh = std::fs::canonicalize(pwsh).unwrap();
    let run = |args: &[&str]| {
        Command::new(&pwsh)
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
            .arg(&script)
            .arg(stage.path())
            .arg(scratch.path())
            .arg(&responses)
            .args(args)
            .env_clear()
            .env("HOME", scratch.path())
            .env("PATH", scratch.path())
            .env("TMPDIR", scratch.path())
            .env("DOTNET_EnableDiagnostics", "0")
            .current_dir(scratch.path())
            .output()
            .unwrap()
    };
    let output = run(&[]);
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "Pinned hook authentication parity passed."
    );
    let wrapper = run(&["-NativeWrapperTrial"]);
    assert_eq!(wrapper.status.code(), Some(1));
    assert!(wrapper.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&wrapper.stderr).trim(),
        "The azd-pim post-provision stage failed."
    );
    assert_eq!(
        std::fs::read_to_string(scratch.path().join("wrapper-cli-attempt"))
            .unwrap()
            .trim(),
        "account show --output json"
    );
}

impl Capture {
    pub(super) fn checked_deployment_project<'a>(
        &'a self,
        _persistence: &'a OperationPersistence,
    ) -> AppResult<&'a Path> {
        match self.provision_project.as_ref() {
            Some(project) => {
                project.verify_before_spawn(_persistence)?;
                Ok(project.path())
            }
            #[cfg(test)]
            None => {
                let path = Path::new(&_persistence.project_path);
                require_deferred_fixture(path)?;
                Ok(path)
            }
            #[cfg(not(test))]
            None => Err(invalid()),
        }
    }

    fn admitted_context<'a>(
        &self,
        kind: &str,
        persistence: &'a OperationPersistence,
    ) -> AppResult<&'a OperationEvidenceContext> {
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
        #[cfg(not(test))]
        {
            require_owned_hook_authentication(self.producer_revision)?;
            if self
                .arm
                .as_ref()
                .is_none_or(|lease| !lease.matches_target(context))
            {
                return Err(invalid());
            }
        }
        #[cfg(test)]
        if self.readback.fixture.is_none() {
            require_owned_hook_authentication(self.producer_revision)?;
        }
        Ok(context)
    }

    pub(super) fn attach_deployment(
        &mut self,
        kind: &str,
        persistence: Option<&OperationPersistence>,
        azd: &mut CommandSpec,
    ) -> AppResult<SavedEnvironment> {
        let persistence = persistence.ok_or_else(invalid)?;
        let context = self.admitted_context(kind, persistence)?;
        let project = self.checked_deployment_project(persistence)?;
        if kind != "provision"
            || azd.args
                != [
                    "provision",
                    "--no-prompt",
                    "--environment",
                    context.environment.as_str(),
                ]
            || azd.cwd.as_deref() != Some(project)
        {
            return Err(invalid());
        }
        let admitted = saved_environment(&persistence.database, &persistence.project_path, context)
            .filter(|saved| saved.review.is_none())
            .ok_or_else(invalid)?;
        // Never consume a locator supplied by the caller, even if it has valid JSON.
        let fresh = DeploymentReadback::attach_to_azd(azd, context.clone())?;
        #[cfg(test)]
        let fresh = DeploymentReadback {
            fixture: self.readback.fixture.take(),
            ..fresh
        };
        self.readback = fresh;
        Ok(admitted)
    }

    pub(super) fn prepare_after_deployment(
        &mut self,
        kind: &str,
        persistence: &OperationPersistence,
        before: SavedEnvironment,
    ) -> AppResult<(CommandSpec, PreparedCapture)> {
        if let Some(project) = &self.provision_project {
            super::workflow_producer::verify_provision_project(project.path())?;
        } else {
            self.checked_deployment_project(persistence)?;
        }
        let (spec, prepared) = self.prepare(kind, Some(persistence))?;
        // The deployment may change registered ARM outputs. It must not
        // change application selectors, including an intentionally absent ID.
        if before.inputs != prepared.admitted.inputs {
            return Err(invalid());
        }
        Ok((spec, prepared))
    }

    pub(super) fn prepare(
        &mut self,
        kind: &str,
        persistence: Option<&OperationPersistence>,
    ) -> AppResult<(CommandSpec, PreparedCapture)> {
        let persistence = persistence.ok_or_else(invalid)?;
        let context = self.admitted_context(kind, persistence)?;
        #[cfg(not(test))]
        let arm = self.arm.take().ok_or_else(invalid)?;
        let deployment_id = self.readback.take_locator(context)?;
        let saved = saved_environment(&persistence.database, &persistence.project_path, context)
            .ok_or_else(invalid)?;
        if saved.review.is_some() {
            return Err(invalid());
        }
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
                #[cfg(not(test))]
                arm,
                #[cfg(test)]
                fixture: self.readback.fixture.take(),
            },
        ))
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
            || saved_environment.workflow_resource_id.as_deref()
                != Some(prepared.workflow.workflow_resource_id.as_str())
            || saved_environment.workflow_principal_id != Some(prepared.workflow_principal)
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

#[cfg(test)]
mod tests;
