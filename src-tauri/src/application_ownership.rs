//! Local review boundary for the registered application verifier.
//! Adoption requires a separately enrolled runtime and an owned delegated session.
use crate::{
    error::{AppError, AppResult},
    models::{ConfigurationField, TemplateManifest},
    persistence::Database,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant, UNIX_EPOCH},
};
use uuid::Uuid;

#[cfg(target_os = "linux")]
#[allow(dead_code)]
pub(crate) mod adoption;

#[allow(dead_code)]
pub(crate) mod admission;
pub(crate) mod review_profile;
use admission::PriorDeployment;

const PROVIDER: &str = "entra-application-registration";
const REVIEW_LIFETIME: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Declaration {
    kind: String,
    provider: String,
    object_id_field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    application_id_field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    enabled_by: Option<String>,
}

fn invalid(message: &str) -> AppError {
    AppError::Invalid(message.into())
}

fn lookup<'a>(manifest: &'a TemplateManifest, id: &str) -> AppResult<&'a ConfigurationField> {
    manifest.configuration.groups.iter()
        .filter(|group| group.condition.is_none())
        .flat_map(|group| &group.fields)
        .find(|field| field.id == id && field.condition.is_none() && !field.sensitive
            && matches!(field.field_type.as_str(), "text" | "entraObject"))
        .ok_or_else(|| invalid("Ownership verifier fields must be declared, unconditional, non-sensitive ID inputs."))
}

impl Declaration {
    pub(crate) fn validate(&self, manifest: &TemplateManifest) -> AppResult<()> {
        if self.kind != "verifier"
            || self.provider != PROVIDER
            || self.application_id_field.as_ref() == Some(&self.object_id_field)
        {
            return Err(invalid(
                "Unsupported application ownership verifier declaration.",
            ));
        }
        for field in std::iter::once(&self.object_id_field).chain(self.application_id_field.iter())
        {
            if field.is_empty()
                || field.len() > 64
                || !field.as_bytes()[0].is_ascii_alphabetic()
                || !field
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            {
                return Err(invalid("Ownership verifier field ID has an invalid shape."));
            }
            lookup(manifest, field)?;
        }
        Ok(())
    }
}

fn uuid(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value.trim())
        .ok()
        .filter(|value| !value.is_nil())
}

fn digest(value: Value) -> String {
    hex::encode(Sha256::digest(value.to_string().as_bytes()))
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct Target {
    tenant_id: Uuid,
    subscription_id: Uuid,
    environment: String,
    target_resource_digest: String,
    source_contract_digest: String,
    inputs_digest: String,
    object_id: Uuid,
    #[serde(skip)]
    resource_group: String,
    #[serde(skip)]
    environment_modified: u128,
    #[serde(skip)]
    adoption: Option<crate::persistence::AdoptionStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    expected_application_id: Option<Uuid>,
}

fn registered_target(
    database: &Database,
    project_path: &str,
    environment: &str,
) -> AppResult<Target> {
    read_target(database, project_path, environment, false)
}

fn read_target(
    database: &Database,
    project_path: &str,
    environment: &str,
    recovery: bool,
) -> AppResult<Target> {
    read_bound_target(database, project_path, environment, recovery, false)
}

fn read_bound_target(
    database: &Database,
    project_path: &str,
    environment: &str,
    recovery: bool,
    legacy: bool,
) -> AppResult<Target> {
    let project = database
        .projects()?
        .into_iter()
        .find(|project| project.path == project_path)
        .ok_or_else(|| invalid("Select an exact registered project."))?;
    if project.environment.as_deref() != Some(environment) {
        return Err(invalid(
            "The project environment changed. Reopen the project.",
        ));
    }
    let snapshot = database
        .project_template_exact(&project.path)?
        .ok_or_else(|| invalid("Review the saved source contract first."))?;
    let manifest = snapshot
        .entry
        .manifest
        .as_ref()
        .ok_or_else(|| invalid("The saved manifest is unavailable."))?;
    let declaration = manifest.application_ownership.as_ref().ok_or_else(|| {
        invalid("The manifest does not declare an application ownership verifier.")
    })?;
    declaration.validate(manifest)?;
    let typed = review_profile::requires_review(&snapshot);
    if legacy && !review_profile::applies(&snapshot) {
        return Err(invalid(
            "Legacy verification requires the trusted saved PIM profile.",
        ));
    }
    if typed {
        review_profile::catalog(&snapshot)?;
        snapshot.validate_binding(project.template_id.as_deref(), project.revision.as_deref())?;
        if project.id.is_empty()
            || Path::new(project_path).canonicalize()?.as_os_str()
                != Path::new(project_path).as_os_str()
        {
            return Err(invalid("Invalid registered review path."));
        }
    }
    let path = Path::new(&project.path);
    let _local = crate::component_provenance::Root::open(path)
        .map_err(|_| invalid("The registered project is not a safe local folder."))?;
    let object = &lookup(manifest, &declaration.object_id_field)?.environment_variable;
    let client = declaration
        .application_id_field
        .as_deref()
        .map(|id| lookup(manifest, id))
        .transpose()?
        .map(|field| field.environment_variable.as_str());
    let mut keys = vec![
        "AZURE_TENANT_ID",
        "AZURE_SUBSCRIPTION_ID",
        "AZURE_RESOURCE_GROUP",
        "AZD_GUI_AZURE_CLOUD",
        object,
    ];
    keys.extend(client);
    let saved = if typed {
        crate::evidence::read_complete_environment_snapshot(path, environment)
    } else {
        crate::evidence::read_environment_snapshot(path, environment, &keys)
    }
    .ok_or_else(|| invalid("The saved environment is unavailable."))?;
    let environment_modified = saved
        .modified
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .ok_or_else(|| invalid("The saved environment's file revision is unavailable."))?
        .as_nanos();
    let saved = saved.values;
    let required_uuid = |key| {
        saved.get(key).and_then(|value| uuid(value)).ok_or_else(|| {
            invalid(
                "Save the exact tenant, subscription and application object ID before verifying.",
            )
        })
    };
    let tenant_id = required_uuid("AZURE_TENANT_ID")?;
    let subscription_id = required_uuid("AZURE_SUBSCRIPTION_ID")?;
    let (object_id, expected_application_id) = if legacy {
        let (object, client) = review_profile::legacy_ids(&saved)
            .ok_or_else(|| invalid("Both saved legacy IDs are required."))?;
        (object, Some(client))
    } else {
        let object_id = required_uuid(object.as_str())?;
        let expected_application_id = client
            .and_then(|field| saved.get(field))
            .filter(|value| !value.trim().is_empty())
            .map(|value| {
                uuid(value).ok_or_else(|| invalid("Save a valid application ID before verifying."))
            })
            .transpose()?;
        (object_id, expected_application_id)
    };
    let group = saved
        .get("AZURE_RESOURCE_GROUP")
        .filter(|value| !value.is_empty())
        .ok_or_else(|| invalid("Save the exact target resource group before verifying."))?;
    crate::deployment::validate_resource_group(Some(group))?;
    if saved.get("AZD_GUI_AZURE_CLOUD").map(String::as_str) != Some("AzureCloud") {
        return Err(invalid("Select public Azure for this verifier."));
    }
    let inputs_digest = if typed {
        let disabled = || invalid("Application review is disabled or the saved IDs changed.");
        let enabled = review_profile::enabled(&saved).ok_or_else(disabled)?;
        if !enabled && !recovery && !legacy {
            return Err(disabled());
        }
        let pair = if legacy {
            review_profile::legacy_ids(&saved)
        } else {
            review_profile::ids(&saved)
        }
        .ok_or_else(disabled)?;
        if pair.0 != object_id || Some(pair.1) != expected_application_id {
            return Err(disabled());
        }
        let revision = database
            .project_selection_revision(project_path)?
            .filter(|r| *r > 0)
            .ok_or_else(disabled)?;
        digest(json!([
            project.id,
            revision,
            saved.iter().collect::<std::collections::BTreeMap<_, _>>()
        ]))
    } else {
        digest(json!([project.id, object_id, expected_application_id]))
    };
    let adoption = database.adoption_status(&adoption_binding(
        project_path,
        environment,
        tenant_id,
        object_id,
        expected_application_id,
    ))?;
    let target = Target {
        adoption,
        tenant_id,
        subscription_id,
        environment: environment.into(),
        target_resource_digest: digest(json!([subscription_id, group.to_ascii_lowercase()])),
        resource_group: group.clone(),
        environment_modified,
        source_contract_digest: snapshot.digest,
        inputs_digest,
        object_id,
        expected_application_id,
    };
    if recovery
        && !target
            .adoption
            .as_ref()
            .is_some_and(|a| a.before.is_some() && a.projected.is_some())
    {
        return Err(invalid("No matching pending checkpoint."));
    }
    #[cfg(target_os = "linux")]
    if typed && !legacy && adoption::legacy::pending(database, project_path, environment)? {
        return Err(invalid(
            "Inspect the interrupted legacy checkpoint before continuing.",
        ));
    }
    if typed && !recovery && !legacy {
        #[cfg(target_os = "linux")]
        adoption::compatible(project_path, &target, None)
            .ok_or_else(|| invalid("Conflicting or unreadable application checkpoint."))?;
        #[cfg(not(target_os = "linux"))]
        return Err(invalid(
            "Application review is unavailable on this platform.",
        ));
    }
    Ok(target)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    tenant: Uuid,
    operator: String,
}

const MAX_APPLICATION_RESPONSE_BYTES: usize = 64 * 1024;
const APPLICATION_FIELDS: &str = "id,appId,signInAudience,identifierUris,api";

#[cfg_attr(test, derive(Clone))]
pub(crate) struct ApplicationRead {
    authority: AdoptionAuthority,
    // The owned transport attests its identity outside the Graph body.
    identity: Identity,
    status: reqwest::StatusCode,
    body: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphApplication {
    id: Uuid,
    app_id: Uuid,
    sign_in_audience: String,
    identifier_uris: Vec<String>,
    api: GraphApplicationApi,
    #[serde(rename = "@odata.type")]
    resource_type: Option<String>,
    #[serde(rename = "@odata.context")]
    context: Option<String>,
    #[serde(rename = "@odata.nextLink")]
    continuation: Option<serde::de::IgnoredAny>,
    value: Option<serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GraphApplicationApi {
    #[serde(default, deserialize_with = "present_token_version")]
    requested_access_token_version: Option<u8>,
}

fn present_token_version<'de, D: serde::Deserializer<'de>>(
    value: D,
) -> Result<Option<u8>, D::Error> {
    // Graph defines explicit null as version 1. A missing projection remains unknown.
    Option::<u8>::deserialize(value).map(|version| Some(version.unwrap_or(1)))
}

impl GraphApplication {
    fn matches_properties(&self, endpoint_host: &str) -> bool {
        let identifier_uri = format!("api://{endpoint_host}/{}", self.app_id);
        self.sign_in_audience == "AzureADMyOrg"
            && self.identifier_uris.as_slice() == [identifier_uri]
            && self.api.requested_access_token_version == Some(2)
    }

    fn is_application(&self) -> bool {
        let exact_type = "#microsoft.graph.application";
        if self
            .resource_type
            .as_deref()
            .is_some_and(|kind| kind != exact_type)
        {
            return false;
        }
        match self.context.as_deref() {
            Some(context) => context
                .strip_prefix("https://graph.microsoft.com/v1.0/$metadata#applications")
                .and_then(|context| context.strip_suffix("/$entity"))
                .is_some_and(|projection| {
                    projection.is_empty()
                        || projection
                            .strip_prefix('(')
                            .and_then(|projection| projection.strip_suffix(')'))
                            .is_some_and(|fields| {
                                fields.split(',').all(|field| {
                                    APPLICATION_FIELDS.split(',').any(|known| known == field)
                                })
                            })
                }),
            None => self.resource_type.as_deref() == Some(exact_type),
        }
    }
}

#[cfg(test)]
fn application_request(object_id: Uuid) -> AppResult<reqwest::Request> {
    let mut url = reqwest::Url::parse(&format!(
        "https://graph.microsoft.com/v1.0/applications/{object_id}"
    ))
    .map_err(|_| invalid("The registered application lookup is unavailable."))?;
    url.query_pairs_mut()
        .append_pair("$select", APPLICATION_FIELDS);
    Ok(reqwest::Request::new(reqwest::Method::GET, url))
}

impl ApplicationRead {
    pub(crate) fn from_worker(
        session: crate::graph_session::AdoptionSession,
        response: crate::graph_session::ApplicationReadReply,
    ) -> AppResult<Self> {
        let (tenant, operator) = session.identity();
        Ok(Self {
            identity: Identity {
                tenant,
                operator: operator.into(),
            },
            authority: AdoptionAuthority::OwnedGraph(session),
            status: reqwest::StatusCode::from_u16(response.status)
                .map_err(|_| invalid("Invalid Graph status."))?,
            body: response.body.unwrap_or_default().into_bytes(),
        })
    }

    fn application(&self) -> Result<GraphApplication, Unknown> {
        use reqwest::StatusCode;
        match self.status {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => return Err(Unknown::AccessDenied),
            status if status.is_redirection() || status.is_success() => {
                return Err(Unknown::Incomplete);
            }
            _ => return Err(Unknown::Unavailable),
        }
        if self.body.len() > MAX_APPLICATION_RESPONSE_BYTES {
            return Err(Unknown::Incomplete);
        }
        let application: GraphApplication =
            serde_json::from_slice(&self.body).map_err(|_| Unknown::Incomplete)?;
        if application.id.is_nil()
            || application.app_id.is_nil()
            || application.continuation.is_some()
            || application.value.is_some()
            || !application.is_application()
        {
            return Err(Unknown::Incomplete);
        }
        Ok(application)
    }
}

pub(crate) fn valid_endpoint_host(host: &str) -> bool {
    // The pinned producer uses the canonical DNS host of the workflow. It
    // never uses a path, query, port or the identifier URI from Graph as input.
    let Some((_, suffix)) = host.rsplit_once('.') else {
        return false;
    };
    host.len() <= 253
        && suffix.len() >= 2
        && suffix.bytes().all(|byte| byte.is_ascii_lowercase())
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Unknown {
    Unavailable,
    ProviderUnavailable,
    AccessDenied,
    Incomplete,
    Cancelled,
}

#[cfg(test)]
trait Transport {
    fn identity(&self) -> Result<Identity, Unknown>;

    // Native evidence for this exact saved target, independent of the application response.
    fn reviewed_endpoint_host(&self, target: &Target) -> Option<&str>;

    // One authorized read. A future transport must bound the body while
    // receiving it and reject redirects, retries and alternate endpoints.
    fn read(&self, tenant: Uuid, request: reqwest::Request) -> Result<ApplicationRead, Unknown>;
}

#[cfg(test)]
struct OfflineTransport;
#[cfg(test)]
impl Transport for OfflineTransport {
    fn identity(&self) -> Result<Identity, Unknown> {
        // Production has no no-refresh application credential or independently
        // verified workflow hostname for this target.
        Err(Unknown::ProviderUnavailable)
    }
    fn reviewed_endpoint_host(&self, _: &Target) -> Option<&str> {
        None
    }

    fn read(&self, _: Uuid, _: reqwest::Request) -> Result<ApplicationRead, Unknown> {
        Err(Unknown::Unavailable)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Properties {
    object_id: Uuid,
    application_id: Uuid,
    single_tenant: bool,
    identifier_uri_matches: bool,
    access_token_version: u8,
}

impl Properties {
    fn verified(object_id: Uuid, application_id: Uuid) -> Self {
        Self {
            object_id,
            application_id,
            single_tenant: true,
            identifier_uri_matches: true,
            access_token_version: 2,
        }
    }

    fn verification_digest(
        &self,
        target: &Target,
        operator_digest: &str,
        checked_at: &str,
    ) -> String {
        digest(json!([
            "application-registration-verification",
            binding_values(target, operator_digest),
            checked_at,
            [
                self.object_id,
                self.application_id,
                self.single_tenant,
                self.identifier_uri_matches,
                self.access_token_version
            ]
        ]))
    }
}

#[derive(Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Verification {
    Unknown {
        reason: Unknown,
    },
    Foreign {
        reason: &'static str,
    },
    Mismatch {
        reason: &'static str,
    },
    Verified {
        kind: &'static str,
        binding: Box<Binding>,
        properties: Properties,
        checked_at: String,
        verification_digest: String,
    },
}

struct Pending {
    prior: Option<Arc<PriorDeployment>>,
    authority: AdoptionAuthority,
    target: Target,
    identity: Identity,
    endpoint_host: String,
    properties: Properties,
    checked_at: String,
    digest: String,
    issued: Instant,
}

#[derive(Clone)]
struct VerificationAttempt {
    prior: Option<Arc<PriorDeployment>>,
    id: Uuid,
    target: Target,
}

struct AdmittedVerification {
    attempt: VerificationAttempt,
    identity: Identity,
    endpoint_host: String,
}

impl VerificationAttempt {
    fn admit(
        self,
        identity: Identity,
        endpoint_host: Option<&str>,
    ) -> Result<AdmittedVerification, Verification> {
        if identity.tenant != self.target.tenant_id {
            return Err(Verification::Foreign {
                reason: "differentTenant",
            });
        }
        if identity.operator.len() != 64
            || !identity
                .operator
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            return Err(Verification::Unknown {
                reason: Unknown::Incomplete,
            });
        }
        let Some(endpoint_host) = endpoint_host.filter(|host| valid_endpoint_host(host)) else {
            return Err(Verification::Unknown {
                reason: Unknown::Unavailable,
            });
        };
        Ok(AdmittedVerification {
            attempt: self,
            identity,
            endpoint_host: endpoint_host.into(),
        })
    }
}

#[derive(Default)]
struct ReviewState {
    // Never consulted by selection, verification, confirmation or adoption.
    recovery: Option<Arc<PriorDeployment>>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64", not(test)))]
    pending_inspection: Option<adoption::PendingInspection>,
    // Clearing or replacing this slot wakes the pending native dialog.
    selecting: Option<(Uuid, tokio::sync::oneshot::Sender<()>)>,
    reviewed: Option<Uuid>,
    held: Option<ReviewReceipt>,
    prior: Option<Arc<PriorDeployment>>,
    in_flight: Option<VerificationAttempt>,
    pending: Option<Pending>,
    revision: u64,
}

impl ReviewState {
    #[cfg(target_os = "linux")]
    fn inspection_prior(&self) -> Option<&Arc<PriorDeployment>> {
        self.prior.as_ref().or(self.recovery.as_ref())
    }
    fn invalidate(&mut self) {
        #[cfg(all(target_os = "linux", target_arch = "x86_64", not(test)))]
        {
            self.pending_inspection = None;
        }
        self.selecting = None;
        self.reviewed = None;
        self.held = None;
        if let Some(prior) = self.prior.take() {
            self.recovery = prior.review_profile().then_some(prior);
        }
        self.in_flight = None;
        self.pending = None;
        self.revision = self.revision.wrapping_add(1);
    }

    fn finish_attempt(&mut self, id: Uuid) -> bool {
        if self.in_flight.as_ref().map(|active| active.id) != Some(id) {
            return false;
        }
        self.in_flight = None;
        true
    }
}

#[derive(Default)]
pub(crate) struct Reviews(Mutex<ReviewState>);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewContext {
    // Point-in-time sign-in observation, never accepted as authority.
    #[serde(skip_serializing_if = "Option::is_none")]
    review_sign_in_verified: Option<bool>,
    #[serde(flatten)]
    target: Target,
    resource_group: String,
    context_digest: String,
}

impl ReviewContext {
    fn new(target: Target, revision: u64) -> Self {
        Self {
            review_sign_in_verified: None,
            context_digest: target.context_digest(revision),
            resource_group: target.resource_group.clone(),
            target,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReviewRequest {
    project_path: String,
    environment: String,
    context_digest: String,
}

impl ReviewRequest {
    fn resolve(&self, database: &Database, revision: u64) -> AppResult<Target> {
        let target =
            registered_target(database, &self.project_path, &self.environment)?.reviewable()?;
        if self.context_digest != target.context_digest(revision) {
            return Err(invalid(
                "The saved application target or source changed. Review it again.",
            ));
        }
        Ok(target)
    }
}

// Independent of worker, operator, selection revision and source refreshes.
fn adoption_binding(
    path: &str,
    environment: &str,
    tenant: Uuid,
    object: Uuid,
    client: Option<Uuid>,
) -> String {
    digest(json!([
        "application-adoption",
        path,
        environment,
        tenant,
        object,
        client
    ]))
}

impl Target {
    fn adoption_binding(&self, root: &str) -> String {
        adoption_binding(
            root,
            &self.environment,
            self.tenant_id,
            self.object_id,
            self.expected_application_id,
        )
    }

    fn reviewable(self) -> AppResult<Self> {
        if self
            .adoption
            .as_ref()
            .is_some_and(|status| status.before.is_some() || status.projected.is_some())
        {
            return Err(invalid(
                "Reconcile the previous application checkpoint before reviewing again.",
            ));
        }
        Ok(self)
    }

    fn context_digest(&self, revision: u64) -> String {
        digest(json!([
            "application-registration-review-context",
            self,
            self.environment_modified.to_string(),
            self.adoption.as_ref().map(|status| &status.operation),
            revision
        ]))
    }
}

fn binding_values(target: &Target, operator_digest: &str) -> Value {
    json!([
        PROVIDER,
        "AzureCloud",
        target.tenant_id,
        target.subscription_id,
        target.environment,
        operator_digest,
        target.target_resource_digest,
        target.source_contract_digest,
        target.inputs_digest,
        target.object_id,
        target.expected_application_id
    ])
}

impl Reviews {
    // Restore the already verified fixture only for the restart test.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn admit_prior(&self, prior: Arc<PriorDeployment>) -> AppResult<()> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| invalid("Application review is unavailable."))?;
        state.invalidate();
        state.prior = Some(prior);
        Ok(())
    }

    pub(crate) fn invalidate(&self) {
        if let Ok(mut state) = self.0.lock() {
            state.invalidate();
        }
    }

    fn context(
        &self,
        database: &Database,
        path: &str,
        environment: &str,
    ) -> AppResult<ReviewContext> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| invalid("Application review is unavailable."))?;
        let target = registered_target(database, path, environment).and_then(Target::reviewable);
        if (state.prior.as_ref().is_some_and(|prior| {
            prior.review_profile()
                && !target.as_ref().is_ok_and(|t| {
                    prior.current(
                        database,
                        path,
                        environment,
                        t.object_id,
                        t.expected_application_id,
                    )
                })
        })) || state
            .held
            .as_ref()
            .map(|receipt| &receipt.binding.target)
            .or_else(|| state.pending.as_ref().map(|pending| &pending.target))
            .or_else(|| state.in_flight.as_ref().map(|attempt| &attempt.target))
            .is_some_and(|active| target.as_ref().ok() != Some(active))
        {
            state.invalidate();
        }
        Ok(ReviewContext::new(target?, state.revision))
    }

    fn begin_verification(
        &self,
        resolve: impl FnOnce(u64) -> AppResult<Target>,
    ) -> AppResult<VerificationAttempt> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| invalid("Application review is unavailable."))?;
        state.selecting = None;
        state.reviewed = None;
        state.held = None;
        state.pending = None;
        state.in_flight = None;
        let target = resolve(state.revision).inspect_err(|_| {
            if state.prior.as_ref().is_some_and(|p| p.review_profile()) {
                state.invalidate();
            }
        })?;
        let attempt = VerificationAttempt {
            prior: state.prior.clone(),
            id: Uuid::new_v4(),
            target,
        };
        state.in_flight = Some(attempt.clone());
        Ok(attempt)
    }

    #[cfg(test)]
    fn verify(
        &self,
        resolve: impl Fn(u64) -> AppResult<Target>,
        transport: &impl Transport,
    ) -> AppResult<Verification> {
        let attempt = self.begin_verification(&resolve)?;
        let id = attempt.id;
        let identity = match transport.identity() {
            Ok(identity) => identity,
            Err(reason) => return self.reject_verification(id, Verification::Unknown { reason }),
        };
        let endpoint_host = transport.reviewed_endpoint_host(&attempt.target);
        let admitted = match attempt.admit(identity, endpoint_host) {
            Ok(admitted) => admitted,
            Err(verification) => return self.reject_verification(id, verification),
        };
        let target = &admitted.attempt.target;
        let request = match application_request(target.object_id) {
            Ok(request) => request,
            Err(error) => {
                self.discard_attempt(id)?;
                return Err(error);
            }
        };
        let response = transport.read(target.tenant_id, request);
        self.finish_verification(resolve, admitted, response)
    }

    fn discard_attempt(&self, id: Uuid) -> AppResult<bool> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| invalid("Application review is unavailable."))?;
        Ok(state.finish_attempt(id))
    }

    fn reject_verification(&self, id: Uuid, verification: Verification) -> AppResult<Verification> {
        Ok(if self.discard_attempt(id)? {
            verification
        } else {
            Verification::Unknown {
                reason: Unknown::Cancelled,
            }
        })
    }

    fn finish_verification(
        &self,
        resolve: impl FnOnce(u64) -> AppResult<Target>,
        admitted: AdmittedVerification,
        response: Result<ApplicationRead, Unknown>,
    ) -> AppResult<Verification> {
        let AdmittedVerification {
            attempt,
            identity,
            endpoint_host,
        } = admitted;
        let mut state = self
            .0
            .lock()
            .map_err(|_| invalid("Application review is unavailable."))?;
        if !state.finish_attempt(attempt.id) {
            return Ok(Verification::Unknown {
                reason: Unknown::Cancelled,
            });
        }
        let target = resolve(state.revision)?;
        if target != attempt.target {
            return Ok(Verification::Unknown {
                reason: Unknown::Cancelled,
            });
        }
        let response = match response {
            Ok(response) => response,
            Err(reason) => return Ok(Verification::Unknown { reason }),
        };
        if response.identity.tenant != identity.tenant {
            return Ok(Verification::Foreign {
                reason: "differentTenant",
            });
        }
        if response.identity != identity {
            return Ok(Verification::Foreign {
                reason: "differentOperator",
            });
        }
        let application = match response.application() {
            Ok(application) => application,
            Err(reason) => return Ok(Verification::Unknown { reason }),
        };
        if application.id != target.object_id {
            return Ok(Verification::Mismatch {
                reason: "differentObject",
            });
        }
        if application.api.requested_access_token_version.is_none() {
            return Ok(Verification::Unknown {
                reason: Unknown::Incomplete,
            });
        }
        if target
            .expected_application_id
            .is_some_and(|expected| expected != application.app_id)
        {
            return Ok(Verification::Mismatch {
                reason: "differentApplication",
            });
        }
        if !application.matches_properties(&endpoint_host) {
            return Ok(Verification::Mismatch {
                reason: "unexpectedProperties",
            });
        }
        let properties = Properties::verified(application.id, application.app_id);
        if !response.authority.current(&identity) {
            return Ok(Verification::Unknown {
                reason: Unknown::Cancelled,
            });
        }
        let checked_at = crate::timestamp::now();
        let verification_digest =
            properties.verification_digest(&target, &identity.operator, &checked_at);
        let binding = Box::new(Binding::new(target.clone(), &identity));
        state.pending = Some(Pending {
            prior: attempt.prior,
            authority: response.authority,
            target,
            identity,
            endpoint_host,
            properties: properties.clone(),
            checked_at: checked_at.clone(),
            digest: verification_digest.clone(),
            issued: Instant::now(),
        });
        Ok(Verification::Verified {
            kind: "verification",
            binding,
            properties,
            checked_at,
            verification_digest,
        })
    }

    fn take_pending(&self) -> AppResult<(Pending, u64)> {
        let mut state = self
            .0
            .lock()
            .map_err(|_| invalid("Application review is unavailable."))?;
        let pending = state.pending.take().ok_or_else(|| {
            invalid("Verify this exact application again before recording the review.")
        })?;
        Ok((pending, state.revision))
    }

    #[cfg(test)]
    fn confirm(
        &self,
        resolve: impl FnOnce(u64) -> AppResult<Target>,
        transport: &impl Transport,
        expected_digest: &str,
    ) -> AppResult<ReviewReceipt> {
        let (pending, revision) = self.take_pending()?;
        let target = resolve(revision)?;
        if transport.identity().ok().as_ref() != Some(&pending.identity)
            || transport.reviewed_endpoint_host(&target) != Some(pending.endpoint_host.as_str())
        {
            return Err(invalid(
                "The application review context changed. Verify again.",
            ));
        }
        pending.receipt(target, expected_digest)
    }
}

impl Pending {
    fn check(&self, target: &Target, expected_digest: &str) -> AppResult<()> {
        if self.issued.elapsed() >= REVIEW_LIFETIME
            || !self.authority.current(&self.identity)
            || &self.target != target
            || expected_digest != self.digest
        {
            return Err(invalid(
                "The application review context changed. Verify again.",
            ));
        }
        Ok(())
    }

    fn receipt(self, target: Target, expected_digest: &str) -> AppResult<ReviewReceipt> {
        self.check(&target, expected_digest)?;
        let pending = self;
        let reviewed_at = crate::timestamp::now();
        let binding = binding_values(&target, &pending.identity.operator);
        let receipt_digest = digest(json!([
            "application-registration-review-receipt",
            binding,
            pending.properties.application_id,
            pending.checked_at,
            reviewed_at,
            pending.digest
        ]));
        Ok(ReviewReceipt {
            handle: Uuid::new_v4(),
            prior: pending.prior,
            authority: pending.authority,
            binding: Binding::new(target, &pending.identity),
            kind: "ownershipReviewDecision",
            application_id: pending.properties.application_id,
            verified_at: pending.checked_at,
            reviewed_at,
            verification_digest: pending.digest,
            receipt_digest,
            endpoint_host: pending.endpoint_host,
            issued: pending.issued,
        })
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewReceipt {
    #[serde(skip)]
    handle: Uuid,
    #[serde(skip)]
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    prior: Option<Arc<PriorDeployment>>,
    #[serde(skip)]
    authority: AdoptionAuthority,
    kind: &'static str,
    binding: Binding,
    application_id: Uuid,
    verified_at: String,
    reviewed_at: String,
    verification_digest: String,
    receipt_digest: String,
    #[serde(skip)]
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    endpoint_host: String,
    #[serde(skip)]
    issued: Instant,
}

/// Native-only authorization consumed by the one selected operation.
/// The serialized review decision never contains this authority.
#[cfg_attr(test, derive(Clone))]
enum AdoptionAuthority {
    OwnedGraph(crate::graph_session::AdoptionSession),
    #[cfg(test)]
    ReviewOnly,
}

impl AdoptionAuthority {
    fn current(&self, identity: &Identity) -> bool {
        match self {
            Self::OwnedGraph(session) => session
                .while_current(identity.tenant, &identity.operator, || ())
                .is_some(),
            #[cfg(test)]
            _ => true,
        }
    }
}

impl ReviewReceipt {
    #[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
    fn while_current<T>(&self, action: impl FnOnce() -> T) -> Option<T> {
        // Evaluate the deadline after acquiring the worker registry lock, immediately
        // before consuming the private checkpoint authority.
        let launch = || (self.issued.elapsed() < REVIEW_LIFETIME).then(action);
        match &self.authority {
            AdoptionAuthority::OwnedGraph(session) => session
                .while_current(
                    self.binding.target.tenant_id,
                    &self.binding.operator_digest,
                    launch,
                )
                .flatten(),
            #[cfg(test)]
            AdoptionAuthority::ReviewOnly => None,
        }
    }

    #[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
    pub(crate) fn is_current(&self) -> bool {
        self.while_current(|| ()).is_some()
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Binding {
    provider: &'static str,
    cloud: &'static str,
    operator_digest: String,
    #[serde(flatten)]
    target: Target,
}

impl Binding {
    fn new(target: Target, identity: &Identity) -> Self {
        Self {
            provider: PROVIDER,
            cloud: "AzureCloud",
            operator_digest: identity.operator.clone(),
            target,
        }
    }
}

const MAX_OWNERSHIP_RECEIPT_BYTES: usize = 16 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HistoricalBinding {
    provider: String,
    cloud: String,
    tenant_id: Uuid,
    subscription_id: Uuid,
    environment: String,
    operator_digest: String,
    target_resource_digest: String,
    source_contract_digest: String,
    inputs_digest: String,
    object_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected_application_id: Option<Uuid>,
}

impl HistoricalBinding {
    fn matches(&self, target: &Target) -> bool {
        self.provider == PROVIDER
            && self.cloud == "AzureCloud"
            && self.tenant_id == target.tenant_id
            && self.subscription_id == target.subscription_id
            && self.environment == target.environment
            && self.target_resource_digest == target.target_resource_digest
            && self.source_contract_digest == target.source_contract_digest
            && self.inputs_digest == target.inputs_digest
            && self.object_id == target.object_id
            && self.expected_application_id == target.expected_application_id
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum OwnershipSource {
    Created,
    VerifiedLegacyMigration,
    ExplicitlyAdopted,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HistoricalOwnershipReceipt {
    kind: String,
    binding: HistoricalBinding,
    application_id: Uuid,
    ownership_source: OwnershipSource,
    verified_at: String,
    recorded_at: String,
    verification_digest: String,
    receipt_digest: String,
}

fn valid_receipt_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

impl HistoricalOwnershipReceipt {
    #[cfg(target_os = "linux")]
    fn from_adoption(review: &ReviewReceipt, recorded_at: String) -> AppResult<Self> {
        Self::recorded(
            &review.binding,
            review.application_id,
            &review.verified_at,
            &review.verification_digest,
            recorded_at,
            OwnershipSource::ExplicitlyAdopted,
        )
    }

    #[cfg(target_os = "linux")]
    fn recorded(
        binding: &Binding,
        application_id: Uuid,
        verified_at: &str,
        verification_digest: &str,
        recorded_at: String,
        ownership_source: OwnershipSource,
    ) -> AppResult<Self> {
        let mut receipt = Self {
            kind: "ownershipReceipt".into(),
            binding: serde_json::from_value(serde_json::to_value(binding)?)?,
            application_id,
            ownership_source,
            verified_at: verified_at.into(),
            recorded_at,
            verification_digest: verification_digest.into(),
            receipt_digest: String::new(),
        };
        receipt.receipt_digest = receipt.expected_digest(&binding.target);
        Self::inspect(&serde_json::to_string(&receipt)?, &binding.target)
    }

    // Documents are historical evidence. This path never creates, persists or
    // authorizes ownership, even if a caller can compute a matching digest.
    fn inspect(document: &str, target: &Target) -> AppResult<Self> {
        let rejected = || {
            invalid("The historical receipt is malformed or does not match this saved application target.")
        };
        if document.len() > MAX_OWNERSHIP_RECEIPT_BYTES {
            return Err(rejected());
        }
        let receipt: Self = serde_json::from_str(document).map_err(|_| rejected())?;
        // The typed decode rejects duplicate and unexpected fields. Comparing
        // the wire values also rejects alternate UUIDs and explicit optional nulls.
        let wire: Value = serde_json::from_str(document).map_err(|_| rejected())?;
        if serde_json::to_value(&receipt).map_err(|_| rejected())? != wire {
            return Err(rejected());
        }
        let date = &time::format_description::well_known::Rfc3339;
        let verified =
            time::OffsetDateTime::parse(&receipt.verified_at, date).map_err(|_| rejected())?;
        let recorded =
            time::OffsetDateTime::parse(&receipt.recorded_at, date).map_err(|_| rejected())?;
        if receipt.kind != "ownershipReceipt"
            || !receipt.binding.matches(target)
            || receipt.application_id.is_nil()
            || target
                .expected_application_id
                .is_some_and(|expected| expected != receipt.application_id)
            || verified > recorded
            || !valid_receipt_digest(&receipt.binding.operator_digest)
            || receipt.verification_digest
                != Properties::verified(target.object_id, receipt.application_id)
                    .verification_digest(
                        target,
                        &receipt.binding.operator_digest,
                        &receipt.verified_at,
                    )
            || receipt.receipt_digest != receipt.expected_digest(target)
        {
            return Err(rejected());
        }
        Ok(receipt)
    }

    fn expected_digest(&self, target: &Target) -> String {
        digest(json!([
            "application-registration-ownership-receipt",
            binding_values(target, &self.binding.operator_digest),
            self.application_id,
            self.ownership_source,
            self.verified_at,
            self.recorded_at,
            self.verification_digest
        ]))
    }
}

#[tauri::command]
pub(crate) async fn get_project_application_ownership_receipt(
    state: tauri::State<'_, crate::AppState>,
    request: ReviewRequest,
) -> AppResult<Option<HistoricalOwnershipReceipt>> {
    let _lock = state.environment_writes.lock().await;
    let review = state
        .application_reviews
        .0
        .lock()
        .map_err(|_| invalid("Application review is unavailable."))?;
    let target = request.resolve(&state.database, review.revision)?;
    let binding = target.adoption_binding(&request.project_path);
    state
        .database
        .latest_application_ownership_receipt(&binding)?
        .map(|document| HistoricalOwnershipReceipt::inspect(&document, &target))
        .transpose()
}

#[tauri::command]
pub(crate) async fn inspect_project_application_ownership_receipt(
    state: tauri::State<'_, crate::AppState>,
    request: ReviewRequest,
    document: String,
) -> AppResult<HistoricalOwnershipReceipt> {
    let _lock = state.environment_writes.lock().await;
    let review = state
        .application_reviews
        .0
        .lock()
        .map_err(|_| invalid("Application review is unavailable."))?;
    let target = request.resolve(&state.database, review.revision)?;
    HistoricalOwnershipReceipt::inspect(&document, &target)
}

async fn saved_review_context(
    state: &crate::AppState,
    path: &str,
    environment: &str,
) -> AppResult<ReviewContext> {
    let _lock = state.environment_writes.lock().await;
    let mut context = state
        .application_reviews
        .context(&state.database, path, environment)?;
    let source = state
        .database
        .project_template_exact(path)?
        .filter(|source| source.digest == context.target.source_contract_digest)
        .ok_or_else(|| invalid("The saved project source changed."))?;
    if review_profile::requires_review(&source) {
        let snapshot = review_profile::resolve(&state.database, path, environment, &source)?;
        if registered_target(&state.database, path, environment)?.reviewable()? != context.target {
            return Err(invalid("The saved review target changed."));
        }
        context.review_sign_in_verified =
            Some(state.graph_sessions.review_sign_in_verified(&snapshot));
    }
    Ok(context)
}

#[tauri::command]
pub(crate) async fn get_project_legacy_application_context(
    state: tauri::State<'_, crate::AppState>,
    project_path: String,
    environment: String,
) -> AppResult<Value> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        let _writes = state.environment_writes.lock().await;
        adoption::legacy::context(state.inner(), &project_path, &environment)
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
    {
        let _ = (state, project_path, environment);
        Ok(Value::Null)
    }
}

#[tauri::command]
pub(crate) async fn verify_and_save_legacy_application(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    request: ReviewRequest,
) -> AppResult<Value> {
    let unavailable = || invalid("Legacy verification is unavailable or the saved target changed.");
    #[cfg(all(target_os = "linux", target_arch = "x86_64", not(test)))]
    {
        if !adoption::legacy::available() {
            return Err(unavailable());
        }
        use admission::picker;
        let provision = adoption::legacy::enroll(&app).ok_or_else(unavailable)?;
        admission::legacy::run(
            state.inner(),
            &request,
            async || picker::deployment_id(&app).await,
            async |message| {
                picker::confirm(&app, "Verified legacy application", "Save locally", message).await
            },
            provision,
        )
        .await
        // All fallible host admission steps precede the commit phase.
        .or_else(|_| Ok(json!({"outcome":"failedBeforeCommit"})))
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", not(test))))]
    {
        let _ = (app, state, request);
        Err(unavailable())
    }
}

#[tauri::command]
pub(crate) async fn get_project_application_review_context(
    state: tauri::State<'_, crate::AppState>,
    project_path: String,
    environment: String,
) -> AppResult<ReviewContext> {
    saved_review_context(state.inner(), &project_path, &environment).await
}

#[tauri::command]
pub(crate) async fn select_project_application_deployment(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    request: ReviewRequest,
) -> AppResult<Value> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", not(test)))]
    {
        use admission::picker;
        admission::select_pilot(
            state.inner(),
            &request,
            async || picker::deployment_id(&app).await,
            async |message| {
                picker::confirm(
                    &app,
                    "Select existing deployment",
                    "Use for review",
                    message,
                )
                .await
            },
        )
        .await
        .map_err(|_| invalid("Existing deployment review is unavailable or changed."))
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", not(test))))]
    {
        let _ = (app, state, request);
        Err(invalid("Existing deployment review is unavailable."))
    }
}

#[tauri::command]
pub(crate) async fn verify_project_application_ownership(
    state: tauri::State<'_, crate::AppState>,
    request: ReviewRequest,
) -> AppResult<Verification> {
    verify_registered(&state, &request).await
}

#[tauri::command]
pub(crate) async fn confirm_project_application_review(
    state: tauri::State<'_, crate::AppState>,
    request: ReviewRequest,
    verification_digest: String,
) -> AppResult<Value> {
    confirm_and_hold(&state, &request, &verification_digest).await
}

#[tauri::command]
pub(crate) async fn adopt_project_application_ownership(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    request: ReviewRequest,
    receipt_digest: String,
) -> AppResult<Value> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", not(test)))]
    {
        let host = app.clone();
        let outcome = adoption::adopt_existing_application(
            state.inner(),
            &request,
            &receipt_digest,
            async move {
                tauri::async_runtime::spawn_blocking(move || adoption::Provision::enroll(&host))
                    .await
                    .ok()
                    .flatten()
            },
            async |message| {
                admission::picker::confirm(
                    &app,
                    "Confirm local application adoption",
                    "Record explicit ownership",
                    message,
                )
                .await
            },
        )
        .await?;
        Ok(serde_json::to_value(outcome)?)
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", not(test))))]
    {
        let _ = (app, state, request, receipt_digest);
        Err(invalid(
            "The reviewed application adoption runtime is unavailable.",
        ))
    }
}

#[tauri::command]
pub(crate) async fn has_pending_application_checkpoint(
    state: tauri::State<'_, crate::AppState>,
    project_path: String,
    environment: String,
) -> AppResult<bool> {
    let _lock = state.environment_writes.lock().await;
    Ok(cfg!(all(target_os = "linux", target_arch = "x86_64"))
        && read_target(&state.database, &project_path, &environment, true).is_ok())
}

#[tauri::command]
pub(crate) async fn inspect_pending_application_checkpoint(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    project_path: String,
    environment: String,
) -> AppResult<Value> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", not(test)))]
    {
        let unavailable = || invalid("The pending checkpoint cannot be verified for this target.");
        let needs_selection = {
            let mut reviews = state
                .application_reviews
                .0
                .lock()
                .map_err(|_| unavailable())?;
            reviews.pending_inspection = None;
            !reviews.inspection_prior().is_some_and(|prior| {
                prior.project() == project_path
                    && prior.scope().0.environment == environment
                    && adoption::pending_operation(&state.database, prior).is_some()
            })
        };
        if needs_selection
            && !admission::select_recovery(&app, state.inner(), &project_path, &environment).await?
        {
            return Ok(Value::Null);
        }
        let inspection = adoption::inspect_pending_application(&state, &project_path)
            .filter(|inspection| inspection.matches(&project_path, &environment))
            .ok_or_else(unavailable)?;
        let summary = inspection.summary();
        state
            .application_reviews
            .0
            .lock()
            .map_err(|_| unavailable())?
            .pending_inspection = Some(inspection);
        Ok(summary)
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", not(test))))]
    {
        let _ = (app, state, project_path, environment);
        Err(invalid("Pending checkpoint inspection is unavailable."))
    }
}

#[tauri::command]
pub(crate) async fn resolve_pending_application_checkpoint(
    app: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    project_path: String,
    environment: String,
) -> AppResult<Value> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", not(test)))]
    {
        let unavailable = || invalid("Inspect the pending checkpoint again.");
        let inspection = {
            let mut reviews = state
                .application_reviews
                .0
                .lock()
                .map_err(|_| unavailable())?;
            if !reviews
                .pending_inspection
                .as_ref()
                .is_some_and(|inspection| inspection.matches(&project_path, &environment))
            {
                return Err(unavailable());
            }
            reviews.pending_inspection.take().ok_or_else(unavailable)?
        };
        Ok(serde_json::to_value(
            adoption::resolve_pending_application(&app, &state, inspection).await,
        )?)
    }
    #[cfg(not(all(target_os = "linux", target_arch = "x86_64", not(test))))]
    {
        let _ = (app, state, project_path, environment);
        Err(invalid("Pending checkpoint resolution is unavailable."))
    }
}

async fn verify_registered(
    state: &crate::AppState,
    request: &ReviewRequest,
) -> AppResult<Verification> {
    let _lock = state.environment_writes.lock().await;
    verify_saved_project(
        &state.application_reviews,
        &state.database,
        &state.graph_sessions,
        request,
    )
    .await
}

// The registered command returns the same public review projection. Only
// host memory retains the actual receipt, session, prior and random handle.
async fn confirm_and_hold(
    state: &crate::AppState,
    request: &ReviewRequest,
    digest: &str,
) -> AppResult<Value> {
    let _lock = state.environment_writes.lock().await;
    let reviews = &state.application_reviews;
    let receipt = confirm_prior_review(reviews, &state.database, request, digest).await?;
    let public = serde_json::to_value(&receipt)?;
    let changed = || invalid("The application review changed. Verify again.");
    let mut active = reviews.0.lock().map_err(|_| changed())?;
    if active.reviewed != Some(receipt.handle) || !receipt.is_current() {
        return Err(changed());
    }
    active.held = Some(receipt);
    Ok(public)
}

impl ReviewRequest {
    fn matches_prior(&self, database: &Database, target: &Target, prior: &PriorDeployment) -> bool {
        prior.current(
            database,
            &self.project_path,
            &self.environment,
            target.object_id,
            target.expected_application_id,
        )
    }
}

async fn verify_saved_project(
    reviews: &Reviews,
    database: &Database,
    sessions: &crate::graph_session::GraphSessions,
    request: &ReviewRequest,
) -> AppResult<Verification> {
    let resolve = |revision| request.resolve(database, revision);
    let attempt = reviews.begin_verification(resolve)?;
    let id = attempt.id;
    let reject = |reason| reviews.reject_verification(id, Verification::Unknown { reason });
    let prior = attempt.prior.clone();
    let Some(prior) = prior.filter(|prior| request.matches_prior(database, &attempt.target, prior))
    else {
        return reject(Unknown::ProviderUnavailable);
    };
    let expected = attempt.target.clone();
    let current = || {
        request.matches_prior(database, &expected, &prior)
            && reviews.0.lock().is_ok_and(|state| {
                state
                    .in_flight
                    .as_ref()
                    .is_some_and(|active| active.id == id)
                    && state.prior.as_ref().is_some_and(|p| Arc::ptr_eq(p, &prior))
                    && resolve(state.revision).as_ref().ok() == Some(&expected)
            })
    };
    let Ok(hostname) = prior.read(database, current).await else {
        return reject(Unknown::Unavailable);
    };
    if !request.matches_prior(database, &attempt.target, &prior) {
        return reject(Unknown::Cancelled);
    }
    let identity = Identity {
        tenant: attempt.target.tenant_id,
        operator: prior.worker.operator.clone(),
    };
    let admitted = match attempt.admit(identity, Some(&hostname)) {
        Ok(value) => value,
        Err(result) => return reviews.reject_verification(id, result),
    };
    let response = sessions
        .read_selected_application(&prior.worker, admitted.attempt.target.object_id, current)
        .await
        .map_err(|_| Unknown::ProviderUnavailable);
    if !request.matches_prior(database, &admitted.attempt.target, &prior) {
        return reject(Unknown::Cancelled);
    }
    if response.as_ref().is_ok_and(|read| !prior.matches(read)) {
        return reject(Unknown::Cancelled);
    }
    reviews.finish_verification(resolve, admitted, response)
}

async fn confirm_prior_review(
    reviews: &Reviews,
    database: &Database,
    request: &ReviewRequest,
    digest: &str,
) -> AppResult<ReviewReceipt> {
    // Consume before awaiting. A declined, failed or cancelled recheck cannot be replayed.
    let (pending, revision) = reviews.take_pending()?;
    let target = request.resolve(database, revision)?;
    pending.check(&target, digest)?;
    let changed = || invalid("The existing deployment changed. Verify again.");
    let prior = pending
        .prior
        .as_ref()
        .filter(|prior| request.matches_prior(database, &target, prior))
        .ok_or_else(changed)?;
    let current = || {
        request.resolve(database, revision).as_ref().ok() == Some(&target)
            && request.matches_prior(database, &target, prior)
            && pending.check(&target, digest).is_ok()
            && reviews.0.lock().is_ok_and(|state| {
                state.revision == revision
                    && state.prior.as_ref().is_some_and(|p| Arc::ptr_eq(p, prior))
                    && state.pending.is_none()
                    && state.in_flight.is_none()
            })
    };
    if prior.read(database, current).await? != pending.endpoint_host {
        return Err(changed());
    }
    let mut state = reviews.0.lock().map_err(|_| changed())?;
    if state.revision != revision
        || !state
            .prior
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, prior))
        || state.pending.is_some()
        || state.in_flight.is_some()
        || !request.matches_prior(database, &target, prior)
    {
        return Err(changed());
    }
    let receipt = pending.receipt(request.resolve(database, revision)?, digest)?;
    state.reviewed = Some(receipt.handle);
    Ok(receipt)
}

#[cfg(test)]
fn confirm_saved_project(
    reviews: &Reviews,
    database: &Database,
    request: &ReviewRequest,
    transport: &impl Transport,
    verification_digest: &str,
) -> AppResult<ReviewReceipt> {
    reviews.confirm(
        |revision| request.resolve(database, revision),
        transport,
        verification_digest,
    )
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::models::{CatalogEntry, ProjectSummary, ProjectTemplateSnapshot};
    use std::{cell::Cell, collections::HashMap, fs, sync::Arc};

    const TENANT: &str = "11111111-1111-4111-8111-111111111111";
    const SUBSCRIPTION: &str = "22222222-2222-4222-8222-222222222222";
    const OBJECT: &str = "33333333-3333-4333-8333-333333333333";
    const APPLICATION: &str = "44444444-4444-4444-8444-444444444444";
    const OTHER: &str = "55555555-5555-4555-8555-555555555555";
    const FIELD: &str = "AZD_PIM_REVOCATION_APPLICATION_OBJECT_ID";

    struct Fixture {
        _root: tempfile::TempDir,
        state: crate::AppState,
        project: String,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let database = Database::open(&root.path().join("test.sqlite")).unwrap();
            let path = root.path().join("project");
            fs::create_dir_all(path.join(".azure/dev")).unwrap();
            let project = fs::canonicalize(&path).unwrap().display().to_string();
            let summary = ProjectSummary {
                id: "fixture".into(),
                name: "Fixture".into(),
                path: project.clone(),
                environment: Some("dev".into()),
                template_id: Some("fixture".into()),
                revision: Some("a".repeat(40)),
                last_operation: None,
                state: "ready".into(),
            };
            let snapshot = selector_contract();
            database.upsert_project(&summary).unwrap();
            database.save_project_template(&summary, &snapshot).unwrap();
            let fixture = Self {
                _root: root,
                state: crate::AppState {
                    database: Arc::new(database),
                    operations: Default::default(),
                    environment_writes: Default::default(),
                    application_reviews: Reviews::default(),
                    template_cache: Path::new(&project).join("cache"),
                    inspected_manifests: Mutex::new(HashMap::new()),
                    reviewed_contracts: Mutex::new(HashMap::new()),
                    catalog_reviews: Default::default(),
                    execution_approvals: Default::default(),
                    tool_install_approvals: Default::default(),
                    graph_sessions: Default::default(),
                    option_views: Default::default(),
                },
                project,
            };
            fixture.set_saved(TENANT, OBJECT);
            fixture
        }

        fn set_saved(&self, tenant: &str, object_id: &str) {
            fs::write(Path::new(&self.project).join(".azure/dev/.env"), format!(
                "AZD_GUI_AZURE_CLOUD=AzureCloud\nAZURE_TENANT_ID={tenant}\nAZURE_SUBSCRIPTION_ID={SUBSCRIPTION}\nAZURE_RESOURCE_GROUP=rg-fixture\n{FIELD}={object_id}\nAZD_PIM_REVOCATION_APPLICATION_CLIENT_ID={APPLICATION}\n"
            )).unwrap();
        }

        fn target(&self) -> Target {
            registered_target(&self.state.database, &self.project, "dev").unwrap()
        }
    }

    #[test]
    fn historical_receipt_keeps_original_binding_and_cannot_be_rebound() {
        let fixture = Fixture::new();
        let target = fixture.target();
        let binding = Binding::new(
            target.clone(),
            &Identity {
                tenant: target.tenant_id,
                operator: "a".repeat(64),
            },
        );
        let verified_at = "2026-11-23T00:00:00Z";
        let verification_digest =
            Properties::verified(target.object_id, APPLICATION.parse().unwrap())
                .verification_digest(&target, &binding.operator_digest, verified_at);
        let mut receipt = json!({
            "kind": "ownershipReceipt",
            "binding": binding,
            "applicationId": APPLICATION,
            "ownershipSource": "verifiedLegacyMigration",
            "verifiedAt": verified_at,
            "recordedAt": "2026-11-23T00:01:00Z",
            "verificationDigest": verification_digest,
            "receiptDigest": ""
        });
        let typed: HistoricalOwnershipReceipt = serde_json::from_value(receipt.clone()).unwrap();
        receipt["receiptDigest"] = json!(typed.expected_digest(&target));
        let encoded = receipt.to_string();
        let inspected = HistoricalOwnershipReceipt::inspect(&encoded, &target).unwrap();
        assert_eq!(serde_json::to_value(inspected).unwrap(), receipt);
        assert!(fixture
            .state
            .application_reviews
            .0
            .lock()
            .unwrap()
            .pending
            .is_none());

        for (field, value) in [
            ("operatorDigest", "c".repeat(64)),
            ("subscriptionId", OTHER.to_owned()),
            ("tenantId", OTHER.to_owned()),
            ("environment", "other".to_owned()),
            ("sourceContractDigest", "c".repeat(64)),
            ("inputsDigest", "d".repeat(64)),
            ("objectId", OTHER.to_owned()),
        ] {
            let mut changed = receipt.clone();
            changed["binding"][field] = json!(value);
            assert!(
                HistoricalOwnershipReceipt::inspect(&changed.to_string(), &target).is_err(),
                "{field}"
            );
        }
        let mut inconsistent = receipt.clone();
        inconsistent["verificationDigest"] = json!("b".repeat(64));
        let typed: HistoricalOwnershipReceipt =
            serde_json::from_value(inconsistent.clone()).unwrap();
        inconsistent["receiptDigest"] = json!(typed.expected_digest(&target));
        assert!(HistoricalOwnershipReceipt::inspect(&inconsistent.to_string(), &target).is_err());

        let mut alternate_ids = receipt.clone();
        alternate_ids["binding"]["objectId"] = json!(OBJECT.replace('-', ""));
        assert!(HistoricalOwnershipReceipt::inspect(&alternate_ids.to_string(), &target).is_err());

        let target_without_expected_id = Target {
            expected_application_id: None,
            ..target.clone()
        };
        let mut no_expected = receipt.clone();
        no_expected["binding"]
            .as_object_mut()
            .unwrap()
            .remove("expectedApplicationId");
        no_expected["verificationDigest"] = json!(Properties::verified(
            target.object_id,
            APPLICATION.parse().unwrap()
        )
        .verification_digest(
            &target_without_expected_id,
            &binding.operator_digest,
            verified_at
        ));
        let typed: HistoricalOwnershipReceipt =
            serde_json::from_value(no_expected.clone()).unwrap();
        no_expected["receiptDigest"] = json!(typed.expected_digest(&target_without_expected_id));
        assert!(HistoricalOwnershipReceipt::inspect(
            &no_expected.to_string(),
            &target_without_expected_id
        )
        .is_ok());
        no_expected["binding"]["expectedApplicationId"] = Value::Null;
        assert!(HistoricalOwnershipReceipt::inspect(
            &no_expected.to_string(),
            &target_without_expected_id
        )
        .is_err());

        let mut review = receipt.clone();
        review["kind"] = json!("ownershipReviewDecision");
        assert!(HistoricalOwnershipReceipt::inspect(&review.to_string(), &target).is_err());
        let mut with_secret = receipt;
        with_secret["binding"]["accessToken"] = json!("untrusted");
        assert!(HistoricalOwnershipReceipt::inspect(&with_secret.to_string(), &target).is_err());
        assert!(HistoricalOwnershipReceipt::inspect(
            &" ".repeat(MAX_OWNERSHIP_RECEIPT_BYTES + 1),
            &target
        )
        .is_err());

        fixture.set_saved(OTHER, OBJECT);
        assert!(HistoricalOwnershipReceipt::inspect(&encoded, &fixture.target()).is_err());
    }

    pub(crate) mod selection;

    pub(super) fn selector_contract() -> ProjectTemplateSnapshot {
        let entry: CatalogEntry = serde_json::from_value(json!({
                "id":"fixture","title":"Fixture","description":"","summary":"","repository":"https://github.com/nathanmcnulty/azd-pim",
                "commit":"a".repeat(40),"tags":[],"platforms":["windows"],"trusted":true,
                "manifest":{
                    "schemaVersion":"1.0","prerequisites":[],"connections":[{"id":"graphPowerShell","name":"Graph","required":true,
                        "reason":"Offline registration review","scopes":["Directory.Read.All","Application.Read.All"]}],
                    "applicationOwnership":{"kind":"verifier","provider":PROVIDER,"objectIdField":"object","applicationIdField":"client"},
                    "configuration":{"groups":[{"id":"ownership","title":"Ownership","fields":[
                        {"id":"object","environmentVariable":FIELD,"type":"entraObject","label":"Application object ID"},
                        {"id":"client","environmentVariable":"AZD_PIM_REVOCATION_APPLICATION_CLIENT_ID","type":"entraObject","label":"Application ID"}
                    ]}]}
                }
            })).unwrap();
        ProjectTemplateSnapshot::new(entry).unwrap()
    }

    pub(crate) fn selector_binding() -> crate::graph_session::GraphBinding {
        let requirements = crate::requirements::resolve(
            &selector_contract(),
            &Default::default(),
            "dev",
            crate::models::ExecutionTarget {
                tenant_id: Some(TENANT.into()),
                subscription_id: Some(SUBSCRIPTION.into()),
                location: None,
                resource_group: Some("rg-fixture".into()),
            },
        )
        .unwrap();
        crate::graph_session::GraphBinding::from_requirements(
            &requirements,
            "operator@example.test".into(),
            SUBSCRIPTION.into(),
        )
        .unwrap()
    }

    const WORKFLOW_HOST: &str = "example.logic.azure.com";

    pub(crate) fn application_body() -> Value {
        json!({
            "@odata.context": "https://graph.microsoft.com/v1.0/$metadata#applications(id,appId,signInAudience,identifierUris,api)/$entity",
            "id": OBJECT,
            "appId": APPLICATION,
            "signInAudience": "AzureADMyOrg",
            "identifierUris": [format!("api://{WORKFLOW_HOST}/{APPLICATION}")],
            "api": { "requestedAccessTokenVersion": 2 }
        })
    }

    struct Scripted {
        identity: Option<Identity>,
        reviewed_host: Option<&'static str>,
        response: Result<ApplicationRead, Unknown>,
        read_count: Cell<usize>,
    }

    impl Scripted {
        fn matching() -> Self {
            let identity = Identity {
                tenant: uuid(TENANT).unwrap(),
                operator: "b".repeat(64),
            };
            Self {
                identity: Some(identity.clone()),
                reviewed_host: Some(WORKFLOW_HOST),
                response: Ok(ApplicationRead {
                    authority: AdoptionAuthority::ReviewOnly,
                    identity,
                    status: reqwest::StatusCode::OK,
                    body: serde_json::to_vec(&application_body()).unwrap(),
                }),
                read_count: Cell::new(0),
            }
        }
    }

    impl Transport for Scripted {
        fn identity(&self) -> Result<Identity, Unknown> {
            self.identity.clone().ok_or(Unknown::Unavailable)
        }
        fn reviewed_endpoint_host(&self, target: &Target) -> Option<&str> {
            assert_eq!(target.tenant_id, uuid(TENANT).unwrap());
            assert_eq!(target.subscription_id, uuid(SUBSCRIPTION).unwrap());
            assert_eq!(target.resource_group, "rg-fixture");
            self.reviewed_host
        }

        fn read(
            &self,
            tenant: Uuid,
            request: reqwest::Request,
        ) -> Result<ApplicationRead, Unknown> {
            assert_eq!(tenant, uuid(TENANT).unwrap());
            assert_eq!(request.method(), reqwest::Method::GET);
            let url = request.url();
            assert_eq!(
                url.origin().ascii_serialization(),
                "https://graph.microsoft.com"
            );
            assert_eq!(url.path(), format!("/v1.0/applications/{OBJECT}"));
            assert_eq!(
                url.query_pairs()
                    .map(|(key, value)| (key.into_owned(), value.into_owned()))
                    .collect::<Vec<_>>(),
                [(
                    "$select".to_owned(),
                    "id,appId,signInAudience,identifierUris,api".to_owned()
                )]
            );
            assert!(
                url.username().is_empty() && url.password().is_none() && url.fragment().is_none()
            );
            assert!(request.body().is_none() && request.headers().is_empty());
            self.read_count.set(self.read_count.get() + 1);
            self.response.clone()
        }
    }

    pub(crate) async fn exercise_wizard(
        sessions: &crate::graph_session::GraphSessions,
        #[cfg(target_os = "linux")] graph_fixture: &Path,
    ) {
        let fixture = Fixture::new();
        let database = &fixture.state.database;
        let reviews = &fixture.state.application_reviews;
        let workflow = format!("/subscriptions/{SUBSCRIPTION}/resourcegroups/rg-fixture/providers/microsoft.logic/workflows/example");
        let principal = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
        let root = Path::new(&fixture.project);
        let env = root.join(".azure/dev/.env");
        let saved = format!(
            "{}AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID={workflow}\nAZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID={principal}\n",
            fs::read_to_string(&env).unwrap()
        );
        fs::write(&env, &saved).unwrap();
        let database_files = || {
            ["test.sqlite", "test.sqlite-wal"]
                .map(|file| fs::read(fixture._root.path().join(file)).ok())
        };
        let initial_database = std::cell::RefCell::new(database_files());
        let checkpoint = root.join(".azure/dev/azd-pim-state.json");
        let initial_state = std::cell::RefCell::new(Vec::<u8>::new());
        let unchanged = || {
            assert_eq!(database_files(), *initial_database.borrow());
            assert_eq!(fs::read_to_string(&env).unwrap(), saved);
            assert_eq!(
                fs::read_dir(root.join(".azure/dev")).unwrap().count(),
                1 + usize::from(!initial_state.borrow().is_empty())
            );
            assert_eq!(
                fs::read(&checkpoint).unwrap_or_default(),
                *initial_state.borrow()
            );
            assert!(!root.join("reports").exists());
            assert!(database
                .operation_history(&fixture.project)
                .unwrap()
                .is_empty());
        };
        let request = fixture.request();
        let verify = || verify_saved_project(reviews, database, sessions, &request);
        // Even a complete saved selection supplies no authority.
        assert!(matches!(
            verify().await.unwrap(),
            Verification::Unknown {
                reason: Unknown::ProviderUnavailable
            }
        ));
        unchanged();
        let responses = admission::Replies::default();
        let deployment = format!("/subscriptions/{SUBSCRIPTION}/resourceGroups/rg-fixture/providers/Microsoft.Resources/deployments/dev-prior");
        let queue = |host: &str, output: &str, identity: &str, id: &str| {
            let replies = [
                json!({"subscriptionId": SUBSCRIPTION, "tenantId": TENANT, "state": "Enabled"}),
                json!({"id": id, "properties": {"provisioningState": "Succeeded", "outputs": {
                    "AZD_PIM_REVOCATION_LOGIC_APP_RESOURCE_ID": {"type": "String", "value": output},
                    "AZD_PIM_REVOCATION_LOGIC_APP_PRINCIPAL_ID": {"type": "String", "value": principal}
                }}}),
                json!({"id": workflow, "principalId": identity}),
                json!({"basePath": format!("https://{host}/workflows/fixture/triggers/manual/paths/invoke")}),
            ];
            *responses.lock().unwrap() = replies.map(|value| value.to_string().into_bytes()).into();
        };
        queue(WORKFLOW_HOST, &workflow, principal, &deployment);
        assert!(admission::select(
            &fixture.state,
            sessions,
            &fixture.project,
            "dev",
            || Some(deployment.clone()),
            |message| {
                unchanged();
                for value in [
                    deployment.to_ascii_lowercase().as_str(),
                    &workflow,
                    principal,
                    WORKFLOW_HOST,
                    TENANT,
                    SUBSCRIPTION,
                    OBJECT,
                    APPLICATION,
                    "operator@example.test",
                    &format!("Project: {:?}", fixture.project),
                ] {
                    assert!(message.contains(value), "missing {value}");
                }
                assert!(responses.lock().unwrap().is_empty());
                assert!(fixture.state.environment_writes.try_lock().is_err());
                assert!(fixture.state.operations.begin_preparation().is_err());
                queue(WORKFLOW_HOST, &workflow, principal, &deployment);
                true
            },
            responses.clone()
        )
        .await
        .unwrap());
        unchanged();
        assert!(responses.lock().unwrap().is_empty());
        let prior = reviews.0.lock().unwrap().prior.clone().unwrap();
        assert!(verify().await.is_err());
        let request = fixture.request();
        let verify = || verify_saved_project(reviews, database, sessions, &request);
        let foreign_deployment = format!("{deployment}-other");
        let foreign_workflow = format!("{workflow}-other");
        for (id, output, identity, remaining) in [
            (&foreign_deployment, &workflow, principal, 2),
            (&deployment, &foreign_workflow, principal, 2),
            (&deployment, &workflow, OTHER, 1),
        ] {
            queue(WORKFLOW_HOST, output, identity, id);
            assert!(matches!(
                verify().await.unwrap(),
                Verification::Unknown { .. }
            ));
            assert_eq!(prior.responses.lock().unwrap().len(), remaining);
            unchanged();
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            for directory in [root.join(".azure"), root.join(".azure/dev")] {
                fs::set_permissions(directory, fs::Permissions::from_mode(0o700)).unwrap();
            }
            for scenario in adoption::tests::scenarios() {
                assert!(!checkpoint.exists());
                *initial_state.borrow_mut() = adoption::tests::setup(
                    scenario,
                    &fixture._root.path().join("test.sqlite"),
                    root,
                    TENANT,
                );
                *initial_database.borrow_mut() = database_files();
                let request = fixture.request();
                let verify = || verify_saved_project(reviews, database, sessions, &request);
                let arm = || queue(WORKFLOW_HOST, &workflow, principal, &deployment);
                arm();
                let Verification::Verified {
                    verification_digest,
                    ..
                } = verify().await.unwrap()
                else {
                    panic!("missing private review");
                };
                arm();
                let receipt =
                    confirm_prior_review(reviews, database, &request, &verification_digest)
                        .await
                        .unwrap();
                unchanged();
                arm();
                let entered = adoption::tests::exercise(
                    scenario,
                    &fixture.state,
                    sessions,
                    receipt,
                    &request,
                    &fixture._root.path().join("test.sqlite"),
                    || {
                        unchanged();
                        arm();
                        if scenario == "graph-drift" {
                            let mut changed = application_body();
                            changed["appId"] = json!(OTHER);
                            fs::write(graph_fixture.join("application.json"), changed.to_string())
                                .unwrap();
                        }
                    },
                )
                .await;
                if entered {
                    *initial_database.borrow_mut() = database_files();
                }
                initial_state.borrow_mut().clear();
                assert!(!checkpoint.exists());
                if scenario == "graph-drift" {
                    fs::write(
                        graph_fixture.join("application.json"),
                        application_body().to_string(),
                    )
                    .unwrap();
                }
                unchanged();
            }
        }
        let request = fixture.request();
        let verify = || verify_saved_project(reviews, database, sessions, &request);
        for scenario in ["changed-host", "confirmed", "revoked"] {
            let changed = scenario == "changed-host";
            queue(WORKFLOW_HOST, &workflow, principal, &deployment);
            let Verification::Verified {
                verification_digest,
                ..
            } = verify().await.unwrap()
            else {
                panic!("expected owned application verification")
            };
            assert!(prior.responses.lock().unwrap().is_empty());
            unchanged();
            queue(
                if changed {
                    "changed.logic.azure.com"
                } else {
                    WORKFLOW_HOST
                },
                &workflow,
                principal,
                &deployment,
            );
            if scenario == "revoked" {
                sessions.invalidate();
                assert!(
                    confirm_prior_review(reviews, database, &request, &verification_digest)
                        .await
                        .is_err()
                );
                assert_eq!(prior.responses.lock().unwrap().len(), 4);
                unchanged();
                continue;
            }
            let receipt =
                confirm_prior_review(reviews, database, &request, &verification_digest).await;
            assert!(prior.responses.lock().unwrap().is_empty());
            assert!(
                confirm_prior_review(reviews, database, &request, &verification_digest)
                    .await
                    .is_err()
            );
            unchanged();
            if changed {
                assert!(receipt.is_err());
            } else {
                let receipt = receipt.unwrap();
                let serialized = serde_json::to_string(&receipt).unwrap();
                assert!(
                    !serialized.contains("dev-prior")
                        && !serialized.contains("operator@example.test")
                );
                assert!(receipt.is_current());
                unchanged();
            }
        }
    }

    pub(crate) fn verify_worker_response(
        response: ApplicationRead,
        status: u16,
        expected_unknown: Option<Unknown>,
    ) -> Option<ReviewReceipt> {
        let fixture = Fixture::new();
        let request = fixture.request();
        assert_eq!(response.status.as_u16(), status);
        assert_eq!(response.body.is_empty(), expected_unknown.is_some());
        let transport = Scripted {
            identity: Some(response.identity.clone()),
            reviewed_host: Some(WORKFLOW_HOST),
            response: Ok(response),
            read_count: Cell::new(0),
        };
        let result = fixture.verify_saved(&request, &transport).unwrap();
        assert_eq!(transport.read_count.get(), 1);
        match (result, expected_unknown) {
            (
                Verification::Verified {
                    verification_digest,
                    ..
                },
                None,
            ) => {
                let receipt = fixture
                    .confirm_saved(&request, &transport, &verification_digest)
                    .unwrap();
                let serialized = serde_json::to_value(&receipt).unwrap();
                assert!(!serialized.to_string().contains("operator@example.test"));
                assert_eq!(serialized["binding"]["objectId"], OBJECT);
                assert_eq!(serialized["applicationId"], APPLICATION);
                assert!(serialized.get("body").is_none());
                assert!(fixture
                    .confirm_saved(&request, &transport, &verification_digest)
                    .is_err());
                Some(receipt)
            }
            (Verification::Unknown { reason }, Some(expected)) => {
                assert_eq!(
                    serde_json::to_value(reason).unwrap(),
                    serde_json::to_value(expected).unwrap()
                );
                assert!(fixture
                    .confirm_saved(&request, &transport, &"a".repeat(64))
                    .is_err());
                None
            }
            _ => panic!("Unexpected application verification state"),
        }
    }

    #[test]
    fn stale_application_read_cannot_replace_a_newer_review_or_survive_an_edit() {
        let fixture = Fixture::new();
        let reviews = &fixture.state.application_reviews;
        let transport = Scripted::matching();
        let resolve = |_| Ok(fixture.target());
        let prepare = || {
            reviews
                .begin_verification(resolve)
                .unwrap()
                .admit(transport.identity.clone().unwrap(), transport.reviewed_host)
                .ok()
                .unwrap()
        };

        let earlier = prepare();
        let latest = prepare();
        let result = reviews
            .finish_verification(resolve, latest, transport.response.clone())
            .unwrap();
        let Verification::Verified {
            verification_digest,
            ..
        } = result
        else {
            panic!("the current verification did not complete");
        };
        let result = reviews
            .finish_verification(resolve, earlier, transport.response.clone())
            .unwrap();
        assert!(matches!(
            result,
            Verification::Unknown {
                reason: Unknown::Cancelled
            }
        ));
        let receipt = reviews
            .confirm(resolve, &transport, &verification_digest)
            .unwrap();
        assert_eq!(receipt.kind, "ownershipReviewDecision");

        let editing = prepare();
        fixture.set_saved(TENANT, "44444444-4444-4444-8444-444444444444");
        let result = reviews
            .finish_verification(resolve, editing, transport.response.clone())
            .unwrap();
        assert!(matches!(
            result,
            Verification::Unknown {
                reason: Unknown::Cancelled
            }
        ));
        assert!(reviews.0.lock().unwrap().pending.is_none());

        let revoked = prepare();
        reviews.invalidate();
        let result = reviews
            .finish_verification(resolve, revoked, transport.response.clone())
            .unwrap();
        assert!(matches!(
            result,
            Verification::Unknown {
                reason: Unknown::Cancelled
            }
        ));
        assert!(reviews.0.lock().unwrap().pending.is_none());
    }

    #[test]
    fn observing_a_target_round_trip_revokes_an_in_flight_read() {
        let fixture = Fixture::new();
        let reviews = &fixture.state.application_reviews;
        let database = &fixture.state.database;
        let path = Path::new(&fixture.project).join(".azure/dev/.env");
        let contents = fs::read_to_string(&path).unwrap();
        let stamp = 1_800_000_000;
        fixture.set_file(&contents, stamp);
        let transport = Scripted::matching();

        for missing in [false, true] {
            let original = fixture.request();
            let attempt = reviews
                .begin_verification(|revision| original.resolve(database, revision))
                .unwrap()
                .admit(transport.identity.clone().unwrap(), transport.reviewed_host)
                .ok()
                .unwrap();
            if missing {
                fs::remove_file(&path).unwrap();
                assert!(reviews.context(database, &fixture.project, "dev").is_err());
            } else {
                fixture.set_file(&contents.replace("rg-fixture", "rg-changed"), stamp);
                let observed = reviews.context(database, &fixture.project, "dev").unwrap();
                assert_eq!(observed.resource_group, "rg-changed");
            }
            fixture.set_file(&contents, stamp);
            assert_ne!(fixture.request().context_digest, original.context_digest);
            let result = reviews
                .finish_verification(
                    |_| Ok(fixture.target()),
                    attempt,
                    transport.response.clone(),
                )
                .unwrap();
            assert!(matches!(
                result,
                Verification::Unknown {
                    reason: Unknown::Cancelled
                }
            ));
            assert!(reviews.0.lock().unwrap().pending.is_none());
        }
    }

    #[test]
    fn failed_admission_retires_only_the_matching_attempt() {
        let fixture = Fixture::new();
        let reviews = &fixture.state.application_reviews;
        let resolve = |_| Ok(fixture.target());

        let result = reviews.verify(resolve, &OfflineTransport).unwrap();
        assert!(matches!(
            result,
            Verification::Unknown {
                reason: Unknown::ProviderUnavailable
            }
        ));
        assert!(reviews.0.lock().unwrap().in_flight.is_none());

        let earlier = reviews.begin_verification(resolve).unwrap();
        let newer = reviews.begin_verification(resolve).unwrap();
        let result = reviews
            .reject_verification(
                earlier.id,
                Verification::Unknown {
                    reason: Unknown::Unavailable,
                },
            )
            .unwrap();
        assert!(matches!(
            result,
            Verification::Unknown {
                reason: Unknown::Cancelled
            }
        ));
        let active = reviews
            .0
            .lock()
            .unwrap()
            .in_flight
            .as_ref()
            .map(|attempt| attempt.id);
        assert_eq!(active, Some(newer.id));
    }

    fn verify(reviews: &Reviews, target: Target, transport: &Scripted) -> String {
        let result =
            serde_json::to_value(reviews.verify(|_| Ok(target.clone()), transport).unwrap())
                .unwrap();
        assert_eq!(result["kind"], "verification");
        assert_eq!(result["state"], "verified");
        assert_eq!(result["binding"]["objectId"], OBJECT);
        assert_eq!(result["properties"]["applicationId"], APPLICATION);
        assert!(result.get("reason").is_none());
        result["verificationDigest"].as_str().unwrap().to_owned()
    }

    impl Fixture {
        fn request(&self) -> ReviewRequest {
            let context = self
                .state
                .application_reviews
                .context(&self.state.database, &self.project, "dev")
                .unwrap();
            ReviewRequest {
                project_path: self.project.clone(),
                environment: "dev".into(),
                context_digest: context.context_digest,
            }
        }

        fn verify_saved(
            &self,
            request: &ReviewRequest,
            transport: &impl Transport,
        ) -> AppResult<Verification> {
            self.state.application_reviews.verify(
                |revision| request.resolve(&self.state.database, revision),
                transport,
            )
        }

        fn confirm_saved(
            &self,
            request: &ReviewRequest,
            transport: &impl Transport,
            digest: &str,
        ) -> AppResult<ReviewReceipt> {
            confirm_saved_project(
                &self.state.application_reviews,
                &self.state.database,
                request,
                transport,
                digest,
            )
        }

        fn fingerprint(&self, request: &ReviewRequest, transport: &Scripted) -> String {
            let result =
                serde_json::to_value(self.verify_saved(request, transport).unwrap()).unwrap();
            assert_eq!(result["kind"], "verification");
            assert_eq!(result["state"], "verified");
            assert_eq!(result["binding"]["objectId"], OBJECT);
            assert_eq!(result["properties"]["applicationId"], APPLICATION);
            assert!(result.get("reason").is_none());
            result["verificationDigest"].as_str().unwrap().to_owned()
        }

        fn set_file(&self, contents: &str, seconds: u64) {
            let file = fs::File::create(Path::new(&self.project).join(".azure/dev/.env")).unwrap();
            use std::io::Write;
            (&file).write_all(contents.as_bytes()).unwrap();
            file.set_times(
                fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(seconds)),
            )
            .unwrap();
        }
    }

    #[test]
    fn ownership_only_context_uses_narrow_native_values_and_reaches_offline_transport() {
        let fixture = Fixture::new();
        let path = Path::new(&fixture.project).join(".azure/dev/.env");
        let text =
            fs::read_to_string(&path).unwrap() + "UNRELATED_SECRET=sentinel-not-for-renderer\n";
        fixture.set_file(&text, 1_800_000_000);
        let reviews = &fixture.state.application_reviews;
        let database = &fixture.state.database;
        let shown = reviews.context(database, &fixture.project, "dev").unwrap();
        let serialized = serde_json::to_value(&shown).unwrap();
        assert_eq!(serialized["tenantId"], TENANT);
        assert_eq!(serialized["subscriptionId"], SUBSCRIPTION);
        assert_eq!(serialized["resourceGroup"], "rg-fixture");
        assert_eq!(serialized["objectId"], OBJECT);
        assert_eq!(serialized["expectedApplicationId"], APPLICATION);
        assert_eq!(
            serialized["sourceContractDigest"],
            fixture.target().source_contract_digest
        );
        assert_eq!(
            serialized["targetResourceDigest"],
            fixture.target().target_resource_digest
        );
        assert_eq!(serialized.as_object().unwrap().len(), 10);
        assert!(!serialized.to_string().contains("sentinel-not-for-renderer"));
        assert!(reviews
            .context(database, &fixture.project, "foreign")
            .is_err());
        assert!(reviews
            .context(database, r"\\not-registered.invalid\share", "dev")
            .is_err());
        assert!(matches!(
            fixture
                .verify_saved(&fixture.request(), &OfflineTransport)
                .unwrap(),
            Verification::Unknown {
                reason: Unknown::ProviderUnavailable
            }
        ));
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }

    #[test]
    fn verify_and_confirm_reject_subscription_group_and_source_drift() {
        let fixture = Fixture::new();
        let transport = Scripted::matching();
        let path = Path::new(&fixture.project).join(".azure/dev/.env");
        let before = fs::read_to_string(&path).unwrap();
        for (old, new) in [
            (SUBSCRIPTION, OTHER),
            ("rg-fixture", "rg-changed"),
            (TENANT, OTHER),
            (OBJECT, OTHER),
        ] {
            fixture.set_file(&before, 1_800_000_000);
            let request = fixture.request();
            let digest = fixture.fingerprint(&request, &transport);
            fixture.set_file(&before.replace(old, new), 1_800_000_001);
            let reads = transport.read_count.get();
            assert!(fixture
                .confirm_saved(&request, &transport, &digest)
                .is_err());
            assert!(fixture.verify_saved(&request, &transport).is_err());
            assert_eq!(transport.read_count.get(), reads);
            fixture.set_file(&before, 1_800_000_002);
            assert!(fixture
                .confirm_saved(&fixture.request(), &transport, &digest)
                .is_err());
        }

        let database = &fixture.state.database;
        let old_snapshot = database
            .project_template_exact(&fixture.project)
            .unwrap()
            .unwrap();
        let request = fixture.request();
        let digest = fixture.fingerprint(&request, &transport);
        let mut entry = old_snapshot.entry;
        entry
            .manifest
            .as_mut()
            .unwrap()
            .application_ownership
            .as_mut()
            .unwrap()
            .application_id_field = None;
        let changed = ProjectTemplateSnapshot::new(entry).unwrap();
        assert_ne!(changed.digest, old_snapshot.digest);
        let project = database.projects().unwrap().remove(0);
        database.save_project_template(&project, &changed).unwrap();
        assert!(fixture.verify_saved(&request, &transport).is_err());
        assert!(fixture
            .confirm_saved(&request, &transport, &digest)
            .is_err());
    }

    #[tokio::test]
    async fn failed_requests_and_native_edits_cannot_revive_a_pending_review() {
        let fixture = Fixture::new();
        let transport = Scripted::matching();
        let path = Path::new(&fixture.project).join(".azure/dev/.env");
        let before = fs::read_to_string(&path).unwrap();
        fixture.set_file(&before, 1_800_000_000);

        let request = fixture.request();
        let digest = fixture.fingerprint(&request, &transport);
        fs::remove_file(&path).unwrap();
        assert!(fixture.verify_saved(&request, &transport).is_err());
        fixture.set_file(&before, 1_800_000_000);
        assert!(fixture
            .confirm_saved(&request, &transport, &digest)
            .is_err());

        let digest = fixture.fingerprint(&request, &transport);
        fs::remove_file(&path).unwrap();
        assert!(fixture
            .confirm_saved(&request, &transport, &digest)
            .is_err());
        fixture.set_file(&before, 1_800_000_000);
        assert!(fixture
            .confirm_saved(&request, &transport, &digest)
            .is_err());

        let digest = fixture.fingerprint(&request, &transport);
        fixture.set_file(&before.replace("rg-fixture", "rg-changed"), 1_800_000_001);
        assert!(fixture.verify_saved(&request, &transport).is_err());
        fixture.set_file(&before, 1_800_000_000);
        assert!(fixture
            .confirm_saved(&request, &transport, &digest)
            .is_err());

        let digest = fixture.fingerprint(&request, &transport);
        fixture.set_file(&before.replace("rg-fixture", "rg-changed"), 1_800_000_001);
        fixture.set_file(&before, 1_800_000_002);
        assert!(fixture
            .confirm_saved(&request, &transport, &digest)
            .is_err());

        fixture.set_file(&before, 1_800_000_000);
        let digest = fixture.fingerprint(&request, &transport);
        {
            let _write = fixture.state.lock_environment_for_write().await;
            fixture.set_file(&before.replace("rg-fixture", "rg-changed"), 1_800_000_000);
        }
        {
            let _write = fixture.state.lock_environment_for_write().await;
            fixture.set_file(&before, 1_800_000_000);
        }
        let fresh_request = fixture.request();
        assert_ne!(fresh_request.context_digest, request.context_digest);
        assert!(fixture
            .confirm_saved(&fresh_request, &transport, &digest)
            .is_err());
        assert!(fixture.verify_saved(&request, &transport).is_err());

        let digest = fixture.fingerprint(&fresh_request, &transport);
        let receipt = serde_json::to_value(
            fixture
                .confirm_saved(&fresh_request, &transport, &digest)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(receipt["kind"], "ownershipReviewDecision");
        assert_eq!(receipt["binding"]["objectId"], OBJECT);
        assert!(receipt.get("ownershipSource").is_none());
        assert!(receipt.get("accessToken").is_none());
        assert!(fixture
            .confirm_saved(&fresh_request, &transport, &digest)
            .is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), before);
    }

    #[tokio::test]
    async fn native_pim_environment_selection_cannot_revive_earlier_review() {
        let fixture = Fixture::new();
        fs::create_dir(Path::new(&fixture.project).join(".azure/recovery")).unwrap();
        let transport = Scripted::matching();
        let original = fixture.request();
        let proof = fixture.fingerprint(&original, &transport);

        crate::pim_pilot::select_saved_pim_environment(
            &fixture.state,
            fixture.project.clone(),
            "recovery".into(),
        )
        .await
        .unwrap();
        let selected = fixture.state.database.projects().unwrap().remove(0);
        assert_eq!(selected.environment.as_deref(), Some("recovery"));

        crate::pim_pilot::select_saved_pim_environment(
            &fixture.state,
            fixture.project.clone(),
            "dev".into(),
        )
        .await
        .unwrap();
        let restored = fixture.request();
        assert_ne!(restored.context_digest, original.context_digest);
        assert!(fixture
            .confirm_saved(&restored, &transport, &proof)
            .is_err());
        assert_eq!(transport.read_count.get(), 1);
    }

    #[test]
    fn native_context_observation_revokes_pending_on_failure_or_change() {
        let fixture = Fixture::new();
        let reviews = &fixture.state.application_reviews;
        let database = &fixture.state.database;
        let path = Path::new(&fixture.project).join(".azure/dev/.env");
        let before = fs::read_to_string(&path).unwrap();
        let transport = Scripted::matching();
        let stamp = 1_800_000_000;
        fixture.set_file(&before, stamp);

        let original = fixture.request();
        let proof = fixture.fingerprint(&original, &transport);
        assert_eq!(fixture.request().context_digest, original.context_digest);
        fs::remove_file(&path).unwrap();
        assert!(reviews.context(database, &fixture.project, "dev").is_err());
        fixture.set_file(&before, stamp);
        let restored = fixture.request();
        assert_ne!(restored.context_digest, original.context_digest);
        assert!(fixture
            .confirm_saved(&restored, &transport, &proof)
            .is_err());

        let proof = fixture.fingerprint(&restored, &transport);
        fixture.set_file(&before.replace("rg-fixture", "rg-changed"), stamp);
        let changed = reviews.context(database, &fixture.project, "dev").unwrap();
        assert_eq!(changed.resource_group, "rg-changed");
        fixture.set_file(&before, stamp);
        let restored_again = fixture.request();
        assert_ne!(restored_again.context_digest, restored.context_digest);
        assert!(fixture
            .confirm_saved(&restored_again, &transport, &proof)
            .is_err());
        assert_eq!(transport.read_count.get(), 2);
    }

    #[test]
    fn changed_operator_and_expired_proof_cannot_issue_a_receipt() {
        let fixture = Fixture::new();
        let transport = Scripted::matching();
        let request = fixture.request();
        let digest = fixture.fingerprint(&request, &transport);
        let mut different_operator = Scripted::matching();
        different_operator.identity.as_mut().unwrap().operator = "e".repeat(64);
        assert!(fixture
            .confirm_saved(&request, &different_operator, &digest)
            .is_err());
        let digest = fixture.fingerprint(&request, &transport);
        fixture
            .state
            .application_reviews
            .0
            .lock()
            .unwrap()
            .pending
            .as_mut()
            .unwrap()
            .issued -= REVIEW_LIFETIME;
        assert!(fixture
            .confirm_saved(&request, &transport, &digest)
            .is_err());
    }

    fn result(fixture: &Fixture, request: &ReviewRequest, transport: &Scripted) -> Value {
        serde_json::to_value(fixture.verify_saved(request, transport).unwrap()).unwrap()
    }

    #[test]
    fn exact_read_projects_safe_evidence_without_changing_saved_project() {
        let fixture = Fixture::new();
        let env = Path::new(&fixture.project).join(".azure/dev/.env");
        let before = fs::read(&env).unwrap();
        let database = &fixture.state.database;
        let source = database
            .project_template_exact(&fixture.project)
            .unwrap()
            .unwrap()
            .digest;
        let project = serde_json::to_value(database.projects().unwrap()).unwrap();

        let mut transport = Scripted::matching();
        let mut payload = application_body();
        payload["web"] = json!({"redirectUris":["https://synthetic.invalid/callback?sig=opaque"]});
        payload["displayName"] = json!("Untrusted display metadata");
        payload["accessToken"] = json!("synthetic-secret");
        payload["api"]["oauth2PermissionScopes"] = json!([{"value":"synthetic-grant"}]);
        transport.response.as_mut().unwrap().body = serde_json::to_vec(&payload).unwrap();

        let request = fixture.request();
        let evidence = result(&fixture, &request, &transport);
        assert_eq!(evidence["state"], "verified");
        assert_eq!(evidence["binding"]["tenantId"], TENANT);
        assert_eq!(
            evidence["properties"],
            json!({
                "objectId": OBJECT, "applicationId": APPLICATION,
                "singleTenant": true, "identifierUriMatches": true, "accessTokenVersion": 2
            })
        );
        let serialized = evidence.to_string();
        for private in [
            WORKFLOW_HOST,
            "synthetic.invalid",
            "Untrusted display metadata",
            "synthetic-secret",
            "synthetic-grant",
        ] {
            assert!(!serialized.contains(private));
        }
        assert!(evidence.get("ownershipSource").is_none());
        assert_eq!(transport.read_count.get(), 1);
        assert_eq!(fs::read(&env).unwrap(), before);
        assert_eq!(
            database
                .project_template_exact(&fixture.project)
                .unwrap()
                .unwrap()
                .digest,
            source
        );
        assert_eq!(
            serde_json::to_value(database.projects().unwrap()).unwrap(),
            project
        );

        // Older state can use the returned client ID after an exact object-ID read.
        let only_object = String::from_utf8(before).unwrap().replace(
            &format!("AZD_PIM_REVOCATION_APPLICATION_CLIENT_ID={APPLICATION}\n"),
            "",
        );
        fs::write(&env, only_object).unwrap();
        let evidence = result(&fixture, &fixture.request(), &transport);
        assert_eq!(evidence["state"], "verified");
        assert_eq!(evidence["properties"]["applicationId"], APPLICATION);
        assert!(evidence["binding"].get("expectedApplicationId").is_none());
        assert_eq!(transport.read_count.get(), 2);
    }

    #[test]
    fn changed_properties_remain_distinct_from_missing_or_wrong_resource_type() {
        let fixture = Fixture::new();
        let request = fixture.request();
        let mut transport = Scripted::matching();
        let mut changed = application_body();
        changed["api"]["requestedAccessTokenVersion"] = Value::Null;
        let mut missing_version = application_body();
        missing_version["api"] = json!({});
        let mut missing_api = application_body();
        missing_api.as_object_mut().unwrap().remove("api");
        let mut missing_type = application_body();
        missing_type
            .as_object_mut()
            .unwrap()
            .remove("@odata.context");
        let mut explicit_type = missing_type.clone();
        explicit_type["@odata.type"] = json!("#microsoft.graph.application");
        transport.response.as_mut().unwrap().body = serde_json::to_vec(&explicit_type).unwrap();
        assert_eq!(result(&fixture, &request, &transport)["state"], "verified");
        let baseline = fixture.fingerprint(&request, &Scripted::matching());

        let cases = [
            (changed, "mismatch", "unexpectedProperties"),
            (missing_version, "unknown", "incomplete"),
            (missing_api, "unknown", "incomplete"),
            (missing_type, "unknown", "incomplete"),
            (
                application_body_for("@odata.type", json!("#microsoft.graph.servicePrincipal")),
                "unknown",
                "incomplete",
            ),
            (
                application_body_for(
                    "@odata.type",
                    json!("#microsoft.graph.agentIdentityBlueprint"),
                ),
                "unknown",
                "incomplete",
            ),
            (
                application_body_for(
                    "@odata.context",
                    json!("https://graph.microsoft.com/v1.0/$metadata#servicePrincipals/$entity"),
                ),
                "unknown",
                "incomplete",
            ),
            (
                application_body_for("appId", json!(OTHER)),
                "mismatch",
                "differentApplication",
            ),
            (
                application_body_for("signInAudience", json!("AzureADMultipleOrgs")),
                "mismatch",
                "unexpectedProperties",
            ),
            (
                application_body_for(
                    "identifierUris",
                    json!([format!("api://foreign.logic.azure.com/{APPLICATION}")]),
                ),
                "mismatch",
                "unexpectedProperties",
            ),
        ];
        for (body, state, reason) in cases {
            transport.response.as_mut().unwrap().body = serde_json::to_vec(&body).unwrap();
            assert_eq!(
                result(&fixture, &request, &transport),
                json!({"state":state,"reason":reason})
            );
            assert!(fixture
                .confirm_saved(&request, &transport, &baseline)
                .is_err());
        }
    }

    fn application_body_for(key: &str, value: Value) -> Value {
        let mut body = application_body();
        body[key] = value;
        body
    }

    #[test]
    fn unavailable_and_unsupported_reads_are_single_attempts_without_proof() {
        use reqwest::StatusCode;
        let fixture = Fixture::new();
        let request = fixture.request();
        let mut transport = Scripted::matching();
        for (status, reason) in [
            (StatusCode::UNAUTHORIZED, "accessDenied"),
            (StatusCode::FORBIDDEN, "accessDenied"),
            (StatusCode::NOT_FOUND, "unavailable"),
            (StatusCode::TOO_MANY_REQUESTS, "unavailable"),
            (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
            (StatusCode::FOUND, "incomplete"),
            (StatusCode::PARTIAL_CONTENT, "incomplete"),
        ] {
            let response = transport.response.as_mut().unwrap();
            response.status = status;
            response.body = br#"{"error":{"message":"synthetic-provider-details"}}"#.to_vec();
            let before = transport.read_count.get();
            assert_eq!(
                result(&fixture, &request, &transport),
                json!({"state":"unknown","reason":reason})
            );
            assert_eq!(transport.read_count.get(), before + 1);
        }
        transport.response.as_mut().unwrap().status = StatusCode::OK;
        for body in [
            b"{".to_vec(),
            serde_json::to_vec(&json!({"value":[application_body()]})).unwrap(),
            serde_json::to_vec(&application_body_for(
                "@odata.nextLink",
                json!("https://synthetic.invalid/next"),
            ))
            .unwrap(),
            vec![b' '; MAX_APPLICATION_RESPONSE_BYTES + 1],
        ] {
            transport.response.as_mut().unwrap().body = body;
            assert_eq!(
                result(&fixture, &request, &transport),
                json!({"state":"unknown","reason":"incomplete"})
            );
        }
        transport.response = Err(Unknown::Cancelled);
        assert_eq!(
            result(&fixture, &request, &transport),
            json!({"state":"unknown","reason":"cancelled"})
        );
        assert!(fixture
            .state
            .application_reviews
            .0
            .lock()
            .unwrap()
            .pending
            .is_none());
    }

    #[test]
    fn only_transport_identity_and_independent_endpoint_evidence_can_bind_the_read() {
        let fixture = Fixture::new();
        let request = fixture.request();
        let mut transport = Scripted::matching();
        transport.reviewed_host = None;
        assert_eq!(
            result(&fixture, &request, &transport),
            json!({"state":"unknown","reason":"unavailable"})
        );
        transport.reviewed_host = Some("example.logic.azure.com/path?sig=secret");
        assert_eq!(
            result(&fixture, &request, &transport),
            json!({"state":"unknown","reason":"unavailable"})
        );
        assert_eq!(transport.read_count.get(), 0);

        transport.reviewed_host = Some(WORKFLOW_HOST);
        let response = transport.response.as_mut().unwrap();
        response.identity.tenant = uuid(OTHER).unwrap();
        response.body =
            serde_json::to_vec(&application_body_for("tenantId", json!(TENANT))).unwrap();
        assert_eq!(
            result(&fixture, &request, &transport),
            json!({"state":"foreign","reason":"differentTenant"})
        );
        let response = transport.response.as_mut().unwrap();
        response.identity.tenant = uuid(TENANT).unwrap();
        response.identity.operator = "e".repeat(64);
        assert_eq!(
            result(&fixture, &request, &transport),
            json!({"state":"foreign","reason":"differentOperator"})
        );
        transport.response.as_mut().unwrap().identity.operator = "b".repeat(64);

        let digest = fixture.fingerprint(&request, &transport);
        transport.reviewed_host = Some("changed.logic.azure.com");
        assert!(fixture
            .confirm_saved(&request, &transport, &digest)
            .is_err());
        transport.reviewed_host = Some(WORKFLOW_HOST);
        assert!(fixture
            .confirm_saved(&request, &transport, &digest)
            .is_err());
        assert_eq!(transport.read_count.get(), 3);
    }

    #[test]
    fn workflow_observation_uses_a_canonical_dns_hostname() {
        let observation: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/azd-pim-workflow-host-observation.json"
        ))
        .unwrap();
        let host = observation["hostname"].as_str().unwrap();
        assert_eq!(host, WORKFLOW_HOST);
        assert!(valid_endpoint_host(host));
        for invalid in [
            "https://example.logic.azure.com",
            "example.logic.azure.com.",
            "example.logic.azure.com:443",
            "example.logic.azure.com\n",
            "127.0.0.1",
            "0x7f.0.0.1",
            "example.logic.0x1",
        ] {
            assert!(!valid_endpoint_host(invalid), "{invalid:?}");
        }
    }

    #[tokio::test]
    async fn a_current_deployment_receipt_cannot_supply_workflow_hostname_provenance() {
        let fixture = Fixture::new();
        let database = &fixture.state.database;
        let project = database.project_by_path(&fixture.project).unwrap().unwrap();
        let context = crate::expected_evidence_context(database, &project)
            .unwrap()
            .current;
        let event = crate::models::OperationEvent {
            operation_id: OTHER.into(),
            kind: "up".into(),
            state: "succeeded".into(),
            timestamp: "2026-09-20T12:00:00Z".into(),
            stream: "system".into(),
            level: "success".into(),
            message: "complete".into(),
            progress: Some(100),
            outcome: None,
            environment_binding: None,
            exit_code: Some(0),
        };
        database
            .record_operation_with_context(&event, &fixture.project, Some(&context))
            .unwrap();
        let expected = crate::expected_evidence_context(database, &project).unwrap();
        let observation: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/azd-pim-workflow-host-observation.json"
        ))
        .unwrap();
        let mut receipt: Value = serde_json::from_str(include_str!(
            "../tests/fixtures/deployment-receipt-bound-v1.1.json"
        ))
        .unwrap();
        receipt["details"]["workflowHostObservation"] = observation;
        receipt["details"]["azdManagementEvidence"]["binding"] = json!({
            "project": {"id": context.project_id, "environment": context.environment},
            "target": {"azureCloud": context.azure_cloud, "tenantId": context.tenant_id,
                "subscriptionId": context.subscription_id, "resourceGroup": context.resource_group},
            "source": {"templateId": context.template_id, "revision": context.revision,
                "contractDigest": context.contract_digest},
            "operation": {"id": event.operation_id, "kind": event.kind}
        });
        let root = Path::new(&fixture.project);
        fs::create_dir(root.join("reports")).unwrap();
        fs::write(
            root.join("reports/deployment-receipt.json"),
            serde_json::to_vec(&receipt).unwrap(),
        )
        .unwrap();
        let report = crate::deployment_receipt::read_with_context(root, Some(&expected));
        assert_eq!(
            report.receipt.unwrap().binding_state,
            crate::evidence::EvidenceBindingState::Current
        );
        let result = verify_saved_project(
            &fixture.state.application_reviews,
            database,
            &fixture.state.graph_sessions,
            &fixture.request(),
        )
        .await
        .unwrap();
        assert!(matches!(
            result,
            Verification::Unknown {
                reason: Unknown::ProviderUnavailable
            }
        ));
    }

    #[test]
    fn wrong_identity_denied_incomplete_and_mismatched_results_cannot_be_reviewed() {
        let fixture = Fixture::new();
        let target = fixture.target();
        let reviews = Reviews::default();
        let mut transport = Scripted::matching();
        transport.identity.as_mut().unwrap().tenant = uuid(OTHER).unwrap();
        assert!(matches!(
            reviews.verify(|_| Ok(target.clone()), &transport).unwrap(),
            Verification::Foreign {
                reason: "differentTenant"
            }
        ));
        assert_eq!(transport.read_count.get(), 0);

        let mut transport = Scripted::matching();
        let token = verify(&reviews, target.clone(), &transport);
        transport.response = Err(Unknown::AccessDenied);
        assert!(matches!(
            reviews.verify(|_| Ok(target.clone()), &transport).unwrap(),
            Verification::Unknown {
                reason: Unknown::AccessDenied
            }
        ));
        assert!(reviews
            .confirm(|_| Ok(target.clone()), &transport, &token)
            .is_err());

        let mut transport = Scripted::matching();
        let mut foreign_object = application_body();
        foreign_object["id"] = json!(OTHER);
        transport.response.as_mut().unwrap().body = serde_json::to_vec(&foreign_object).unwrap();
        assert!(matches!(
            reviews.verify(|_| Ok(target.clone()), &transport).unwrap(),
            Verification::Mismatch {
                reason: "differentObject"
            }
        ));
        let mut missing_version = application_body();
        missing_version["api"] = json!({});
        transport.response.as_mut().unwrap().body = serde_json::to_vec(&missing_version).unwrap();
        assert!(matches!(
            reviews.verify(|_| Ok(target.clone()), &transport).unwrap(),
            Verification::Unknown {
                reason: Unknown::Incomplete
            }
        ));
        assert!(matches!(
            reviews
                .verify(|_| Ok(target.clone()), &OfflineTransport)
                .unwrap(),
            Verification::Unknown {
                reason: Unknown::ProviderUnavailable
            }
        ));
    }
}
