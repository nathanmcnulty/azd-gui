mod acknowledgement_provider;
mod acknowledgements;
mod application_ownership;
mod azd;
mod azure;
mod catalog;
mod command_runner;
mod component_provenance;
mod component_updates;
mod connection_profiles;
mod connections;
mod deployment;
mod deployment_receipt;
mod error;
mod evidence;
mod execution_approval;
mod feature_advisory;
mod graph_session;
mod inspection_yaml;
mod local_source;
mod manifest;
mod models;
mod options_provider;
mod permissions;
mod persistence;
mod pim_pilot;
mod pim_plan;
mod pim_roles;
mod project_verification;
mod redaction;
mod report_artifacts;
mod requirements;
mod security_groups;
mod solution_updates;
mod terminal;
mod timestamp;
mod tools;
mod validation_report;
#[cfg(windows)]
mod windows_file_handles;

use crate::{
    command_runner::{spawn_operation, OperationManager, OperationPersistence},
    error::{AppError, AppResult},
    evidence::{read_target_values, ExpectedEvidenceContext, OperationEvidenceContext},
    models::{
        AppSettings, AzureDiscovery, BootstrapData, Catalog, CatalogEntry, CatalogSource,
        ConnectionStatus, ConnectionTarget, ExecutionApprovalGrant, ExecutionApprovalRequest,
        ExecutionTarget, ExternalCatalogPreview, OperationEvent, PermissionCheckRequest,
        PermissionCheckResult, PrepareDeploymentRequest, ProjectEnvironment,
        ProjectEnvironmentValue, ProjectEnvironmentValueInput, ProjectSummary,
        ProjectTemplateSnapshot, SecurityGroupSearch, TemplateInspection, TemplateManifest,
        ToolInstallApprovalGrant, ToolInstallPlan, ToolStatus,
    },
    persistence::Database,
};
use std::{
    collections::{HashMap, HashSet},
    io::BufRead,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, Manager, State};
use tokio::sync::Mutex as AsyncMutex;

const MAX_INSPECTED_MANIFESTS: usize = 128;
const MAX_DRAFT_IDENTITY_BYTES: usize = 1024 * 1024;

pub struct AppState {
    database: Arc<Database>,
    operations: OperationManager,
    environment_writes: AsyncMutex<()>,
    application_reviews: application_ownership::Reviews,
    template_cache: PathBuf,
    inspected_manifests: Mutex<HashMap<String, TemplateManifest>>,
    reviewed_contracts: Mutex<HashMap<String, ProjectTemplateSnapshot>>,
    catalog_reviews: CatalogReviews,
    execution_approvals: execution_approval::ExecutionApprovals,
    tool_install_approvals: tools::ToolInstallApprovals,
    graph_sessions: graph_session::GraphSessions,
    option_views: options_provider::Cache,
    pilot_upgrade: solution_updates::pilot::Pending,
}

impl AppState {
    async fn lock_environment_for_write(&self) -> tokio::sync::MutexGuard<'_, ()> {
        let lock = self.environment_writes.lock().await;
        self.application_reviews.invalidate();
        lock
    }
}

#[derive(Clone)]
struct PendingCatalogReview {
    source_url: String,
    catalog: Catalog,
}

#[derive(Default)]
struct CatalogReviews {
    pending: Mutex<HashMap<String, PendingCatalogReview>>,
}

impl CatalogReviews {
    fn register(&self, source_url: String, catalog: Catalog) -> AppResult<ExternalCatalogPreview> {
        let review_token = uuid::Uuid::new_v4().to_string();
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| AppError::Invalid("Catalog review cache is unavailable.".into()))?;
        pending.clear();
        pending.insert(
            review_token.clone(),
            PendingCatalogReview {
                source_url,
                catalog: catalog.clone(),
            },
        );
        Ok(ExternalCatalogPreview {
            catalog,
            review_token,
        })
    }

    fn accept(&self, review_token: &str, source_url: &str) -> AppResult<Catalog> {
        let review = self
            .pending
            .lock()
            .map_err(|_| AppError::Invalid("Catalog review cache is unavailable.".into()))?
            .remove(review_token)
            .ok_or_else(|| {
                AppError::Invalid("Catalog review expired. Preview the source again.".into())
            })?;
        if review.source_url != source_url {
            return Err(AppError::Invalid(
                "Catalog source changed after review. Preview the source again.".into(),
            ));
        }
        catalog::validate_external_snapshot(&review.catalog)?;
        Ok(review.catalog)
    }
}

fn platform_name() -> String {
    match std::env::consts::OS {
        "macos" => "macos",
        "linux" => "linux",
        _ => "windows",
    }
    .into()
}

#[tauri::command]
async fn bootstrap(state: State<'_, AppState>) -> AppResult<BootstrapData> {
    let (tools, connections) = tokio::join!(tools::check_all(false), connections::check_all(None));
    let mut catalog = catalog::bundled_catalog()?;
    for mut external in state.database.accepted_catalogs()? {
        for entry in &mut external.entries {
            entry.source = Some("external".into());
            entry.trusted = true;
        }
        catalog.entries.extend(external.entries);
    }
    Ok(BootstrapData {
        catalog,
        catalog_sources: state.database.catalog_sources()?,
        tools,
        connections,
        projects: state.database.projects()?,
        settings: state.database.app_settings()?,
        platform: platform_name(),
        app_version: env!("CARGO_PKG_VERSION").into(),
        is_native: true,
    })
}

#[tauri::command]
fn list_projects(state: State<'_, AppState>) -> AppResult<Vec<ProjectSummary>> {
    state.database.projects()
}

#[tauri::command]
fn save_app_settings(state: State<'_, AppState>, settings: AppSettings) -> AppResult<()> {
    state.database.save_app_settings(&settings)
}

#[tauri::command]
async fn clear_local_app_data(app: AppHandle, state: State<'_, AppState>) -> AppResult<bool> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

    if !state.operations.is_idle().await {
        return Err(AppError::Invalid(
            "Wait for the active command to finish or cancel it before clearing local data.".into(),
        ));
    }
    let approved = app
        .dialog()
        .message(
            "This permanently clears Azure Deployment Studio project references, operation history, wizard drafts, catalog trust decisions, and settings.\n\nProject folders and credential caches owned by azd, Azure CLI, and PowerShell are not deleted.",
        )
        .title("Clear local application data?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Clear local data".into(),
            "Cancel".into(),
        ))
        .blocking_show();
    if !approved {
        return Ok(false);
    }
    let _environment_lock = state.lock_environment_for_write().await;
    let _clear_guard = state.operations.begin_clear()?;

    if state.template_cache.exists() {
        std::fs::remove_dir_all(&state.template_cache)?;
    }
    std::fs::create_dir_all(&state.template_cache)?;
    state.graph_sessions.dispose().await;
    state.pilot_upgrade.clear()?;
    state.database.clear_local_data()?;
    state
        .inspected_manifests
        .lock()
        .map_err(|_| AppError::Invalid("Template inspection cache is unavailable.".into()))?
        .clear();
    state
        .catalog_reviews
        .pending
        .lock()
        .map_err(|_| AppError::Invalid("Catalog review cache is unavailable.".into()))?
        .clear();
    state
        .reviewed_contracts
        .lock()
        .map_err(|_| AppError::Invalid("Reviewed contract cache is unavailable.".into()))?
        .clear();
    state.graph_sessions.clear_acknowledgement_catalog();
    state.execution_approvals.clear()?;
    state.tool_install_approvals.clear()?;
    Ok(true)
}

#[tauri::command]
fn inspect_local_template(
    state: State<'_, AppState>,
    path: String,
) -> AppResult<TemplateInspection> {
    let inspection = catalog::inspect_local(&path)?;
    remember_inspection_manifest(state.inner(), &inspection)?;
    Ok(inspection)
}

#[tauri::command]
async fn inspect_github_template(
    state: State<'_, AppState>,
    url: String,
    revision: Option<String>,
) -> AppResult<TemplateInspection> {
    let inspection = match revision {
        Some(revision) => catalog::inspect_github_at_revision(&url, &revision).await?,
        None => catalog::inspect_github(&url).await?,
    };
    remember_inspection_manifest(state.inner(), &inspection)?;
    Ok(inspection)
}

fn remember_inspection_manifest(
    state: &AppState,
    inspection: &TemplateInspection,
) -> AppResult<()> {
    let Some(manifest) = inspection.entry.manifest.clone() else {
        return Ok(());
    };
    let mut manifests = state
        .inspected_manifests
        .lock()
        .map_err(|_| AppError::Invalid("Template inspection cache is unavailable.".into()))?;
    if manifests.len() >= MAX_INSPECTED_MANIFESTS && !manifests.contains_key(&inspection.entry.id) {
        return Err(AppError::Invalid(
            "Too many templates have been inspected in this session. Restart the app before inspecting another source."
                .into(),
        ));
    }
    manifests.insert(inspection.entry.id.clone(), manifest);
    Ok(())
}

#[tauri::command]
async fn check_tools() -> AppResult<Vec<ToolStatus>> {
    Ok(tools::check_all(true).await)
}

#[tauri::command]
async fn check_template_prerequisites(
    manifest: TemplateManifest,
    environment_values: Option<HashMap<String, String>>,
) -> AppResult<Vec<ToolStatus>> {
    manifest::validate(&manifest)?;
    tools::evaluate_manifest_prerequisites(&manifest, &environment_values.unwrap_or_default()).await
}

#[tauri::command]
async fn preview_tool_install(id: String) -> AppResult<ToolInstallPlan> {
    tools::resolve_install_plan(&id).await
}

#[tauri::command]
async fn request_tool_install_approval(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    exact_version: String,
) -> AppResult<ToolInstallApprovalGrant> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

    let plan = tools::resolve_install_plan(&id).await?;
    if plan.exact_version != exact_version {
        return Err(AppError::Invalid(
            "The available module version changed. Review the installation again.".into(),
        ));
    }
    let approved = app
        .dialog()
        .message(format!(
            "Approve once to install {} version {} from {}.\n\nScope: {}\nDestination: {}\n\nExact command:\n{}",
            plan.tool_name,
            plan.exact_version,
            plan.source,
            plan.scope,
            plan.destination,
            plan.command
        ))
        .title("Confirm exact PowerShell module installation")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Install exact version".into(),
            "Cancel".into(),
        ))
        .blocking_show();
    if !approved {
        return Err(AppError::Invalid(
            "Tool installation approval was cancelled.".into(),
        ));
    }
    state.tool_install_approvals.issue(&plan)
}

#[tauri::command]
fn install_tool(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    exact_version: String,
    approval_token: String,
) -> AppResult<String> {
    state
        .tool_install_approvals
        .consume(&approval_token, &id, &exact_version)?;
    let spec = tools::install_spec(&id, &exact_version)?;
    spawn_operation(
        app,
        state.operations.clone(),
        format!("install:{id}"),
        spec,
        None,
    )
}

#[tauri::command]
async fn check_connections(
    state: State<'_, AppState>,
    target: Option<ConnectionTarget>,
) -> AppResult<Vec<ConnectionStatus>> {
    connections::validate_target(target.as_ref())?;
    let mut statuses = connections::check_all(target.as_ref()).await;
    refresh_graph_connection(&state, target.as_ref(), &mut statuses).await?;
    Ok(statuses)
}

async fn refresh_graph_connection(
    state: &AppState,
    target: Option<&ConnectionTarget>,
    statuses: &mut [ConnectionStatus],
) -> AppResult<()> {
    let verified = state
        .graph_sessions
        .verified_binding(target.map(|target| target.tenant_id.as_str()), || {
            state.execution_approvals.clear()
        })
        .await?;
    if let Some((binding, observation)) = verified {
        if let Some(graph) = statuses
            .iter_mut()
            .find(|status| status.id == "graphPowerShell")
        {
            graph.state = "connected".into();
            graph.account = Some(binding.account);
            graph.tenant_id = Some(binding.tenant_id);
            graph.granted_scopes = observation.scopes;
            graph.detail=Some("Fresh owned-process Graph read verified. This evidence cannot authorize separate azd hooks.".into());
        }
    }
    Ok(())
}

#[tauri::command]
async fn list_visible_profiles(
    provider_id: String,
) -> AppResult<connection_profiles::VisibleProfiles> {
    connection_profiles::list(&provider_id).await
}

#[tauri::command]
async fn discover_azure_scope(
    subscription_id: Option<String>,
    refresh: bool,
) -> AppResult<AzureDiscovery> {
    azure::discover(subscription_id.as_deref(), refresh).await
}

#[tauri::command]
async fn list_log_analytics_workspaces(
    subscription_id: String,
) -> AppResult<Vec<azure::AzureWorkspace>> {
    azure::list_workspaces(&subscription_id).await
}

#[tauri::command]
async fn search_security_groups(
    tenant_id: String,
    subscription_id: String,
    query: String,
) -> AppResult<SecurityGroupSearch> {
    security_groups::search(&tenant_id, &subscription_id, &query).await
}

#[tauri::command]
async fn run_permission_checks(
    request: PermissionCheckRequest,
) -> AppResult<Vec<PermissionCheckResult>> {
    if request
        .checks
        .iter()
        .any(|check| check.id == "graph-delegated-scopes")
    {
        return Err(AppError::Invalid(
            "Graph checks require an owned process session and native requirement snapshot.".into(),
        ));
    }
    permissions::run(request).await
}

#[tauri::command]
fn start_login(
    app: AppHandle,
    state: State<'_, AppState>,
    provider_id: String,
    scopes: Vec<String>,
    target: Option<ConnectionTarget>,
) -> AppResult<String> {
    if provider_id == "graphPowerShell" {
        return Err(AppError::Invalid("Graph sign-in requires the owned session adapter with an exact account, tenant and requirement snapshot.".into()));
    }
    let spec = connections::login_spec(&provider_id, &scopes, target.as_ref())?;
    spawn_operation(
        app,
        state.operations.clone(),
        format!("login:{provider_id}"),
        spec,
        None,
    )
}

fn registered_verification_target(
    state: &AppState,
    project_path: &str,
    environment: &str,
) -> AppResult<(
    ProjectSummary,
    ProjectTemplateSnapshot,
    OperationEvidenceContext,
    String,
)> {
    // Match a stored path before touching filesystem or network paths.
    let project = state
        .database
        .projects()?
        .into_iter()
        .find(|p| p.path == project_path)
        .ok_or_else(|| AppError::Invalid("Select an exact registered project.".into()))?;
    if project.environment.as_deref() != Some(environment) {
        return Err(AppError::Invalid(
            "Project environment changed. Reopen the project.".into(),
        ));
    }
    let snapshot = resolve_project_template(&state.database, &project)?
        .ok_or_else(|| AppError::Invalid("Review the saved source contract first.".into()))?;
    if !project_verification::supported(&snapshot) {
        return Err(AppError::Invalid(
            "This source has no supported validation action.".into(),
        ));
    }
    let context = operation_evidence_context(&project, &snapshot, environment);
    if context.tenant_id.is_none()
        || context.subscription_id.is_none()
        || context.resource_group.as_deref().is_none_or(str::is_empty)
        || context.azure_cloud.as_deref() != Some("AzureCloud")
    {
        return Err(AppError::Invalid("Save a valid tenant, subscription, resource group and public Azure cloud before validation.".into()));
    }
    deployment::validate_resource_group(context.resource_group.as_deref())?;
    let digest = {
        use sha2::{Digest, Sha256};
        hex::encode(Sha256::digest(serde_json::to_vec(&context)?))
    };
    Ok((project, snapshot, context, digest))
}

#[tauri::command]
fn get_project_verification_target(
    state: State<'_, AppState>,
    project_path: String,
    environment: String,
) -> AppResult<serde_json::Value> {
    let (_, _, context, digest) =
        registered_verification_target(&state, &project_path, &environment)?;
    Ok(
        serde_json::json!({"tenant":context.tenant_id,"subscription":context.subscription_id,"resourceGroup":context.resource_group,"azureCloud":context.azure_cloud,"digest":digest}),
    )
}

#[tauri::command]
async fn start_project_verification(
    app: AppHandle,
    state: State<'_, AppState>,
    project_path: String,
    environment: String,
    expected_target_digest: String,
) -> AppResult<String> {
    let _lock = state.environment_writes.lock().await;
    let (project, snapshot, context, digest) =
        registered_verification_target(&state, &project_path, &environment)?;
    if digest != expected_target_digest {
        return Err(AppError::Invalid(
            "Saved target or source changed. Refresh and review before checking.".into(),
        ));
    }
    let spec = project_verification::command(&snapshot, Path::new(&project.path), &environment)?;
    // Process, displayed target and persisted evidence describe one frozen context.
    for (key, expected) in [
        ("AZURE_TENANT_ID", context.tenant_id.as_deref()),
        ("AZURE_SUBSCRIPTION_ID", context.subscription_id.as_deref()),
        ("AZURE_RESOURCE_GROUP", context.resource_group.as_deref()),
    ] {
        if spec
            .environment
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
            != expected
        {
            return Err(AppError::Invalid(
                "Target changed while preparing validation. Review and retry.".into(),
            ));
        }
    }
    if context.azure_cloud.as_deref() != Some("AzureCloud") {
        return Err(AppError::Invalid(
            "Review the public Azure target before validation.".into(),
        ));
    }
    let persistence =
        OperationPersistence::with_context(state.database.clone(), project.path.clone(), context);
    spawn_operation(
        app,
        state.operations.clone(),
        "validate",
        spec,
        Some(persistence),
    )
}

#[tauri::command]
async fn start_azd_operation(
    app: AppHandle,
    state: State<'_, AppState>,
    action: String,
    project_path: String,
    environment: Option<String>,
    execution_approval_token: Option<String>,
) -> AppResult<String> {
    start_azd_operation_checked(
        state.inner(),
        action,
        project_path,
        environment,
        execution_approval_token,
        |action, spec, persistence| {
            spawn_operation(
                app,
                state.operations.clone(),
                action,
                spec,
                Some(persistence),
            )
        },
    )
    .await
}

// Keep the entire production validation-to-launch path testable without a GUI
// runtime. The Tauri command above has no independent process-launch route.
async fn start_azd_operation_checked<F>(
    state: &AppState,
    action: String,
    project_path: String,
    environment: Option<String>,
    execution_approval_token: Option<String>,
    launch: F,
) -> AppResult<String>
where
    F: FnOnce(String, command_runner::CommandSpec, OperationPersistence) -> AppResult<String>,
{
    start_azd_operation_with_probe(
        state,
        action,
        project_path,
        environment,
        execution_approval_token,
        |snapshot| async move { snapshot.ensure_ready().await },
        launch,
    )
    .await
}

async fn start_azd_operation_with_probe<F, P, Fut>(
    state: &AppState,
    action: String,
    project_path: String,
    environment: Option<String>,
    execution_approval_token: Option<String>,
    probe: P,
    launch: F,
) -> AppResult<String>
where
    F: FnOnce(String, command_runner::CommandSpec, OperationPersistence) -> AppResult<String>,
    P: FnOnce(requirements::RequirementSnapshot) -> Fut,
    Fut: std::future::Future<Output = AppResult<()>>,
{
    // Keep in-app environment writes outside the target read -> approval consume
    // -> operation reservation window. Once reserved, edits fail until completion.
    let _environment_lock = state.environment_writes.lock().await;
    let canonical = std::fs::canonicalize(&project_path)?;
    if !canonical.join("azure.yaml").is_file() {
        return Err(AppError::Invalid(format!(
            "{} does not contain azure.yaml.",
            canonical.display()
        )));
    }
    let spec = azd::lifecycle_command(&action, &canonical, environment.as_deref())?;
    let mut persistence_context = None;
    let mut persistence_requirements = None;
    if matches!(
        action.as_str(),
        "preview" | "up" | "provision" | "deploy" | "down"
    ) {
        let environment = environment.as_deref().ok_or_else(|| {
            AppError::Invalid("A lifecycle action requires an explicit environment.".into())
        })?;
        let token = execution_approval_token
            .as_deref()
            .ok_or_else(|| AppError::Invalid("A native execution approval is required.".into()))?;
        let project = state
            .database
            .project_by_path(&canonical.display().to_string())?;
        let snapshot = if let Some(project) = &project {
            let snapshot = resolve_project_template(&state.database, project)?;
            ensure_registered_project_lifecycle_contract(&action, snapshot.as_ref())?;
            if let Some(snapshot) = &snapshot {
                graph_session::reject_unadapted_execution(snapshot)?;
                ensure_project_lifecycle_route(&action, snapshot)?;
            }
            snapshot
        } else {
            None
        };
        if let (Some(project), Some(snapshot)) = (project.as_ref(), snapshot.as_ref()) {
            persistence_context = Some(operation_evidence_context(project, snapshot, environment));
        }
        let manifest = snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.entry.manifest.as_ref());
        let acknowledgement_values = if action == "down" {
            HashMap::new()
        } else {
            manifest
                .map(|manifest| {
                    acknowledgements::saved_binding_values(manifest, &canonical, environment)
                })
                .transpose()?
                .unwrap_or_default()
        };
        let requirements = if action == "down" || snapshot.is_none() {
            None
        } else {
            Some(resolve_effective_requirements(
                state,
                None,
                Some(project.as_ref().expect("registered snapshot").path.clone()),
                environment.into(),
                None,
                None,
            )?)
        };
        let expected = ExecutionApprovalRequest {
            requirements: requirements.clone(),
            action: action.clone(),
            project_path: canonical.display().to_string(),
            environment: environment.to_string(),
            template_id: project
                .as_ref()
                .and_then(|project| project.template_id.clone())
                .unwrap_or_default(),
            revision: project
                .as_ref()
                .and_then(|project| project.revision.clone()),
            snapshot_digest: snapshot.as_ref().map(|snapshot| snapshot.digest.clone()),
            source_binding: None,
            acknowledgement_proofs: Vec::new(),
            acknowledgement_values,
            target: Some(lifecycle_execution_target(&canonical, environment)?),
        };
        if action != "down" {
            if let Some(manifest) = manifest {
                options_provider::validate_for_execution(
                    &state.option_views,
                    manifest,
                    &expected.acknowledgement_values,
                    expected
                        .target
                        .as_ref()
                        .and_then(|target| target.tenant_id.as_deref()),
                )?;
            }
        }
        let proofs = state.execution_approvals.consume_lifecycle(
            token,
            expected.clone(),
            manifest,
            state.graph_sessions.acknowledgement_catalog().as_deref(),
        )?;
        if let Some(requirements) = &requirements {
            probe(requirements.clone()).await?;
        } else if let Some(manifest) = manifest {
            let requirement_values =
                registered_requirement_environment_values(manifest, &canonical, environment)
                    .await?;
            tools::ensure_manifest_requirements(manifest, &requirement_values).await?;
        }
        // Tool checks can take time. Re-read immediately before the final launch,
        // in addition to the pre-process gate, to catch external environment edits.
        let current_values = if action == "down" {
            HashMap::new()
        } else {
            manifest
                .map(|manifest| {
                    acknowledgements::saved_binding_values(manifest, &canonical, environment)
                })
                .transpose()?
                .unwrap_or_default()
        };
        if current_values != expected.acknowledgement_values
            || Some(lifecycle_execution_target(&canonical, environment)?) != expected.target
        {
            return Err(AppError::Invalid(
                "The saved execution context changed before launch. Review and approve again."
                    .into(),
            ));
        }
        if action != "down" {
            if let Some(manifest) = manifest {
                acknowledgements::validate(
                    manifest,
                    &current_values,
                    expected
                        .target
                        .as_ref()
                        .and_then(|target| target.tenant_id.as_deref()),
                    &proofs,
                    state.graph_sessions.acknowledgement_catalog().as_deref(),
                )?;
            }
        }
        if let Some(requirements) = &requirements {
            let current = resolve_effective_requirements(
                state,
                None,
                Some(project.as_ref().expect("registered snapshot").path.clone()),
                environment.into(),
                None,
                None,
            )?;
            if &current != requirements {
                return Err(AppError::Invalid(
                    "Effective requirements changed before launch. Review and approve again."
                        .into(),
                ));
            }
        }
        persistence_requirements = requirements;
    }
    launch(
        action,
        spec,
        (match persistence_context {
            Some(context) => OperationPersistence::with_context(
                state.database.clone(),
                canonical.display().to_string(),
                context,
            ),
            None => {
                OperationPersistence::new(state.database.clone(), canonical.display().to_string())
            }
        })
        .with_requirements(persistence_requirements),
    )
}

fn ensure_registered_project_lifecycle_contract(
    action: &str,
    snapshot: Option<&ProjectTemplateSnapshot>,
) -> AppResult<()> {
    if !matches!(action, "preview" | "up" | "provision" | "deploy" | "down") {
        return Ok(());
    }
    let snapshot = snapshot.ok_or_else(|| AppError::Invalid(
        "This registered project needs a saved reviewed template contract before lifecycle actions. Refresh and inspection remain available; for an external catalog, review and add the exact recorded revision first.".into(),
    ))?;
    // Down skips option membership checks for ordinary projects, but a fixture
    // contract cannot reach the destructive confirmation or launcher.
    if action == "down" {
        if let Some(manifest) = &snapshot.entry.manifest {
            options_provider::reject_fixture_execution(manifest)?;
        }
    }
    Ok(())
}

fn validate_registered_project_approval(
    database: &Database,
    request: ExecutionApprovalRequest,
) -> AppResult<ExecutionApprovalRequest> {
    if request.action == "prepare" {
        return Ok(request);
    }
    let Some(project) = database.project_by_path(&request.project_path)? else {
        return Ok(request);
    };
    let snapshot = resolve_project_template(database, &project)?;
    ensure_registered_project_lifecycle_contract(&request.action, snapshot.as_ref())?;
    let snapshot = snapshot.expect("registered lifecycle contract was required");
    if request.snapshot_digest.as_deref() != Some(snapshot.digest.as_str()) {
        return Err(AppError::Invalid(
            "The saved template contract changed. Review and approve the lifecycle action again."
                .into(),
        ));
    }
    Ok(request)
}

fn ensure_project_lifecycle_route(
    action: &str,
    snapshot: &ProjectTemplateSnapshot,
) -> AppResult<()> {
    if matches!(action, "preview" | "up" | "provision" | "deploy" | "down")
        && application_ownership::review_profile::requires_review(snapshot)
    {
        return Err(AppError::Invalid("The application ownership profile supports existing deployment review and local checkpoint adoption only.".into()));
    }
    if matches!(action, "preview" | "up" | "provision" | "deploy" | "down")
        && snapshot
            .entry
            .manifest
            .as_ref()
            .is_some_and(|manifest| manifest.requires_interactive_terminal)
    {
        return Err(AppError::Invalid(
            "This project's saved template contract requires an interactive terminal. Open the project terminal to run azd.".into(),
        ));
    }
    Ok(())
}

#[tauri::command]
async fn cancel_operation(state: State<'_, AppState>, operation_id: String) -> AppResult<()> {
    if state.operations.cancel(&operation_id).await {
        Ok(())
    } else {
        Err(AppError::Invalid(format!(
            "Operation is not running: {operation_id}"
        )))
    }
}

#[tauri::command]
async fn open_external_terminal(
    app: AppHandle,
    state: State<'_, AppState>,
    project_path: String,
    environment: Option<String>,
    pilot_action: Option<terminal::PilotAction>,
) -> AppResult<terminal::TerminalLaunch> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

    let Some(action) = pilot_action else {
        return terminal::open_recorded(&state.database, &project_path, environment.as_deref());
    };
    let environment = environment
        .as_deref()
        .ok_or_else(|| AppError::Invalid("Select a saved CLI pilot environment first.".into()))?;
    if !state.operations.is_idle().await {
        return Err(AppError::Invalid(
            "Wait for the current operation to finish.".into(),
        ));
    }
    let reviewed = terminal::PilotTerminalReview::inspect(
        &state.database,
        &project_path,
        environment,
        action,
    )?;
    let label = format!("Launch azd {}", action.command());
    let approved = app
        .dialog()
        .message(reviewed.confirmation())
        .title(label.clone())
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(label, "Cancel".into()))
        .blocking_show();
    if !approved {
        return Err(AppError::Invalid(
            "Interactive azd launch cancelled.".into(),
        ));
    }
    let _lock = state.environment_writes.lock().await;
    let _guard = state.operations.begin_environment_change()?;
    let current = terminal::PilotTerminalReview::inspect(
        &state.database,
        &project_path,
        environment,
        action,
    )?;
    if current != reviewed {
        return Err(AppError::Invalid(
            "Project files or saved Azure scope changed during review. Review the project again."
                .into(),
        ));
    }
    current.launch(&state.database)
}

#[tauri::command]
fn get_external_terminal_handoff(
    state: State<'_, AppState>,
    project_path: String,
    environment: Option<String>,
) -> AppResult<Option<terminal::TerminalLaunch>> {
    terminal::saved(&state.database, &project_path, environment.as_deref())
}

#[tauri::command]
async fn preview_external_catalog(
    state: State<'_, AppState>,
    url: String,
) -> AppResult<ExternalCatalogPreview> {
    let source_url = catalog::normalize_catalog_url(url.trim())?.to_string();
    let catalog = catalog::preview_external_catalog(&source_url).await?;
    state.catalog_reviews.register(source_url, catalog)
}

#[tauri::command]
fn save_catalog_source(
    state: State<'_, AppState>,
    url: String,
    review_token: String,
) -> AppResult<Catalog> {
    let source_url = catalog::normalize_catalog_url(url.trim())?.to_string();
    let accepted_catalog = state.catalog_reviews.accept(&review_token, &source_url)?;
    state.database.save_catalog_source(&CatalogSource {
        id: accepted_catalog.id.clone(),
        label: accepted_catalog.title.clone(),
        url: source_url,
        trusted: true,
        pinned_revision: None,
        accepted_catalog: Some(accepted_catalog.clone()),
    })?;
    Ok(accepted_catalog)
}

#[tauri::command]
fn remove_catalog_source(state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.database.remove_catalog_source(&id)
}

#[tauri::command]
async fn prepare_deployment(
    state: State<'_, AppState>,
    request: PrepareDeploymentRequest,
) -> AppResult<ProjectSummary> {
    let _environment_lock = state.lock_environment_for_write().await;
    let _preparation_guard = state.operations.begin_preparation()?;
    let requires_local_binding = matches!(
        request.source_mode.as_str(),
        "localTemplate" | "existingProject"
    );
    if requires_local_binding != request.source_binding.is_some() {
        return Err(AppError::Invalid(
            "Local sources require the exact binding returned by native inspection.".into(),
        ));
    }
    let mut expected = ExecutionApprovalRequest {
        requirements: None,
        action: "prepare".into(),
        project_path: request.destination.clone(),
        environment: request.environment.clone(),
        template_id: request.template_id.clone(),
        revision: request.source_revision.clone(),
        snapshot_digest: Some(request.reviewed_contract_digest.clone()),
        acknowledgement_proofs: request.acknowledgement_proofs.clone(),
        acknowledgement_values: request.environment_values.clone(),
        source_binding: request.source_binding.clone(),
        target: Some(execution_approval::validate_target(ExecutionTarget {
            tenant_id: request.tenant.clone(),
            subscription_id: request.subscription.clone(),
            location: Some(request.location.clone()),
            resource_group: request.resource_group.clone(),
        })?),
    };
    let contract = state
        .reviewed_contracts
        .lock()
        .map_err(|_| AppError::Invalid("Reviewed contract cache is unavailable.".into()))?
        .get(&request.reviewed_contract_digest)
        .cloned()
        .ok_or_else(|| AppError::Invalid("Review the exact contract before preparation.".into()))?;
    let requirement_values = contract
        .entry
        .manifest
        .as_ref()
        .map(|manifest| {
            deployment::requirement_environment_values(manifest, &request.environment_values)
        })
        .transpose()?
        .unwrap_or_default();
    if application_ownership::review_profile::requires_review(&contract)
        && (contract.entry.id != application_ownership::review_profile::PRODUCTION_PROFILE
            || application_ownership::review_profile::enabled(&requirement_values) != Some(false))
    {
        return Err(AppError::Invalid(
            "Enable application review only after preparing the saved project.".into(),
        ));
    }
    expected.requirements = Some(requirements::resolve(
        &contract,
        &requirement_values,
        &request.environment,
        expected.target.clone().expect("preparation target"),
    )?);
    prepare_approval_acknowledgements(state.inner(), &mut expected)?;
    let requirement_snapshot = expected.requirements.clone();
    state
        .execution_approvals
        .consume(&request.execution_approval_token, expected)?;
    if let Some(snapshot) = requirement_snapshot {
        state.database.save_requirement_snapshot(
            &uuid::Uuid::new_v4().to_string(),
            &request.destination,
            "prepare",
            &snapshot,
        )?;
    }
    // Preparation can also rewrite an existing environment. Revoke any other
    // pending grants before those writes, including an A -> B -> A sequence.
    state.execution_approvals.clear()?;
    deployment::prepare(
        request,
        &state.template_cache,
        &state.database,
        Some(&state.graph_sessions),
    )
    .await
}

#[tauri::command]
fn reviewed_contract_digest(state: State<'_, AppState>, entry: CatalogEntry) -> AppResult<String> {
    let snapshot = reviewed_contract_snapshot(entry)?;
    let digest = snapshot.digest.clone();
    let mut contracts = state
        .reviewed_contracts
        .lock()
        .map_err(|_| AppError::Invalid("Reviewed contract cache is unavailable.".into()))?;
    if contracts.len() >= MAX_INSPECTED_MANIFESTS {
        contracts.clear();
    }
    contracts.insert(digest.clone(), snapshot);
    Ok(digest)
}

#[tauri::command]
fn get_effective_requirements(
    state: State<'_, AppState>,
    reviewed_contract_digest: Option<String>,
    project_path: Option<String>,
    environment: String,
    environment_values: Option<HashMap<String, String>>,
    target: Option<ExecutionTarget>,
) -> AppResult<requirements::RequirementSnapshot> {
    let snapshot = resolve_effective_requirements(
        state.inner(),
        reviewed_contract_digest,
        project_path,
        environment,
        environment_values,
        target,
    )?;
    if state.graph_sessions.requirements_changed(&snapshot.digest) {
        state.execution_approvals.clear()?;
    }
    Ok(snapshot)
}

/// Compare one feature using the reviewed contract without changing graph
/// sessions, executing checks or entering the execution approval path.
#[tauri::command]
fn get_optional_feature_advisory(
    state: State<'_, AppState>,
    selection: requirements::RequirementSelection,
    expected_digest: String,
    feature_id: String,
    receipt_project_path: Option<String>,
) -> AppResult<feature_advisory::FeatureAdvisory> {
    if feature_id.len() > 128 || selection.project_path.is_some() {
        return Err(AppError::Invalid(
            "Select a reviewed wizard feature.".into(),
        ));
    }
    let contract_digest = selection
        .reviewed_contract_digest
        .ok_or_else(|| AppError::Invalid("Review the exact template contract first.".into()))?;
    let current = resolve_effective_requirements(
        state.inner(),
        Some(contract_digest.clone()),
        None,
        selection.environment,
        selection.environment_values,
        selection.target,
    )?;
    if current.digest != expected_digest {
        return Err(AppError::Invalid(
            "Feature requirement context changed.".into(),
        ));
    }
    let contract = state
        .reviewed_contracts
        .lock()
        .map_err(|_| AppError::Invalid("Reviewed contract cache is unavailable.".into()))?
        .get(&contract_digest)
        .cloned()
        .ok_or_else(|| AppError::Invalid("Review the exact template contract first.".into()))?;
    let delta = feature_advisory::for_boolean(&contract, &current, &feature_id)?;
    let receipt = receipt_project_path.as_deref().map_or(
        feature_advisory::FeatureReceipt::Unavailable,
        |path| {
            read_optional_feature_receipt(state.inner(), path, &current)
                .unwrap_or(feature_advisory::FeatureReceipt::ContextChanged)
        },
    );
    Ok(feature_advisory::FeatureAdvisory { delta, receipt })
}

fn read_optional_feature_receipt(
    state: &AppState,
    path: &str,
    current: &requirements::RequirementSnapshot,
) -> AppResult<feature_advisory::FeatureReceipt> {
    use evidence::EvidenceBindingState;
    let database = &state.database;
    let project = database
        .projects()?
        .into_iter()
        .find(|project| project.path == path)
        .ok_or_else(|| AppError::Invalid("The project is not registered.".into()))?;
    let environment = &current.requirements.environment;
    if project.environment.as_ref() != Some(environment) {
        return Err(AppError::Invalid("The saved environment changed.".into()));
    }
    let saved = resolve_effective_requirements(
        state,
        None,
        Some(project.path.clone()),
        environment.clone(),
        None,
        None,
    )?;
    if saved.digest != current.digest {
        return Err(AppError::Invalid(
            "The saved requirement context changed.".into(),
        ));
    }
    let expected = expected_evidence_context(database, &project)?;
    let bind_requirement = |operation_id: &str| match database
        .operation_requirement_digest(operation_id, &project.path)
    {
        Ok(Some(digest)) if digest == current.digest => EvidenceBindingState::Current,
        Ok(Some(_)) => EvidenceBindingState::Stale,
        _ => EvidenceBindingState::InsufficientContext,
    };
    Ok(deployment_receipt::read_for_requirements(
        Path::new(&project.path),
        Some(&expected),
        Some(&bind_requirement),
    )
    .into())
}

fn resolve_effective_requirements(
    state: &AppState,
    reviewed_contract_digest: Option<String>,
    project_path: Option<String>,
    environment: String,
    environment_values: Option<HashMap<String, String>>,
    target: Option<ExecutionTarget>,
) -> AppResult<requirements::RequirementSnapshot> {
    let (snapshot, values, target) = match (reviewed_contract_digest, project_path) {
        (Some(digest), None) => {
            let snapshot = state
                .reviewed_contracts
                .lock()
                .map_err(|_| AppError::Invalid("Reviewed contract cache is unavailable.".into()))?
                .get(&digest)
                .cloned()
                .ok_or_else(|| {
                    AppError::Invalid(
                        "Review the exact contract before resolving requirements.".into(),
                    )
                })?;
            let values = environment_values.unwrap_or_default();
            if application_ownership::review_profile::requires_review(&snapshot)
                && (snapshot.entry.id != application_ownership::review_profile::PRODUCTION_PROFILE
                    || application_ownership::review_profile::enabled(&values) != Some(false))
            {
                return Err(AppError::Invalid(
                    "Enable application review only after preparing the saved project.".into(),
                ));
            }
            (
                snapshot,
                values,
                target.unwrap_or(ExecutionTarget {
                    tenant_id: None,
                    subscription_id: None,
                    location: None,
                    resource_group: None,
                }),
            )
        }
        (None, Some(path)) => {
            if environment_values.is_some() || target.is_some() {
                return Err(AppError::Invalid(
                    "Saved-project requirements use native saved values and target.".into(),
                ));
            }
            let project = state
                .database
                .projects()?
                .into_iter()
                .find(|project| project.path == path)
                .ok_or_else(|| AppError::Invalid("This project is not registered.".into()))?;
            let snapshot = state
                .database
                .project_template_exact(&project.path)?
                .ok_or_else(|| {
                    AppError::Invalid("This project needs a reviewed template contract.".into())
                })?;
            if application_ownership::review_profile::requires_review(&snapshot) {
                return application_ownership::review_profile::requirements(
                    state,
                    &path,
                    &environment,
                    &snapshot,
                );
            }
            let root = Path::new(&project.path);
            let (values, target) =
                requirements::saved_context(snapshot.entry.manifest.as_ref(), root, &environment)?;
            (snapshot, values, target)
        }
        _ => {
            return Err(AppError::Invalid(
                "Select exactly one reviewed contract or registered project.".into(),
            ))
        }
    };
    requirements::resolve(&snapshot, &values, &environment, target)
}

fn selected_requirements(
    state: &AppState,
    selection: &requirements::RequirementSelection,
    expected_digest: &str,
) -> AppResult<requirements::RequirementSnapshot> {
    let snapshot = resolve_effective_requirements(
        state,
        selection.reviewed_contract_digest.clone(),
        selection.project_path.clone(),
        selection.environment.clone(),
        selection.environment_values.clone(),
        selection.target.clone(),
    )?;
    if state.graph_sessions.requirements_changed(&snapshot.digest) {
        state.execution_approvals.clear()?;
    }
    if snapshot.digest != expected_digest {
        return Err(AppError::Invalid(
            "Requirements changed. Review the effective requirements and run checks again.".into(),
        ));
    }
    Ok(snapshot)
}

fn bind_approval_requirements(
    state: &AppState,
    request: &mut ExecutionApprovalRequest,
) -> AppResult<()> {
    if request.action == "down" {
        request.requirements = None;
        return Ok(());
    }
    let resolved = if request.action == "prepare" {
        let supplied = request.requirements.as_ref().ok_or_else(|| {
            AppError::Invalid(
                "Review the effective requirements before preparation approval.".into(),
            )
        })?;
        resolve_effective_requirements(
            state,
            request.snapshot_digest.clone(),
            None,
            request.environment.clone(),
            Some(
                supplied
                    .requirements
                    .controller_values
                    .clone()
                    .into_iter()
                    .collect(),
            ),
            request.target.clone(),
        )?
    } else {
        let project = state
            .database
            .project_by_path(&request.project_path)?
            .ok_or_else(|| AppError::Invalid("This project is not registered.".into()))?;
        resolve_effective_requirements(
            state,
            None,
            Some(project.path),
            request.environment.clone(),
            None,
            None,
        )?
    };
    if request
        .requirements
        .as_ref()
        .is_some_and(|supplied| supplied != &resolved)
    {
        return Err(AppError::Invalid(
            "Effective requirements changed. Review and approve again.".into(),
        ));
    }
    request.requirements = Some(resolved);
    Ok(())
}

async fn check_selected_requirements<T, F, Fut>(
    state: &AppState,
    selection: &requirements::RequirementSelection,
    expected_digest: &str,
    probe: F,
) -> AppResult<T>
where
    F: FnOnce(requirements::RequirementSnapshot) -> Fut,
    Fut: std::future::Future<Output = AppResult<T>>,
{
    let snapshot = selected_requirements(state, selection, expected_digest)?;
    let result = probe(snapshot).await?;
    // External editors can change a saved environment while provider/tool probes run.
    selected_requirements(state, selection, expected_digest)?;
    Ok(result)
}

#[tauri::command]
async fn check_requirement_prerequisites(
    state: State<'_, AppState>,
    selection: requirements::RequirementSelection,
    expected_digest: String,
) -> AppResult<Vec<ToolStatus>> {
    check_selected_requirements(
        state.inner(),
        &selection,
        &expected_digest,
        |snapshot| async move {
            Ok(tools::evaluate_prerequisites(&snapshot.requirements.prerequisites).await)
        },
    )
    .await
}

#[tauri::command]
async fn check_requirement_permissions(
    state: State<'_, AppState>,
    selection: requirements::RequirementSelection,
    expected_digest: String,
) -> AppResult<Vec<PermissionCheckResult>> {
    check_selected_requirements(state.inner(), &selection, &expected_digest, |snapshot| {
        let state = state.inner();
        async move { run_owned_permission_checks(state, &snapshot).await }
    })
    .await
}

async fn run_owned_permission_checks(
    state: &AppState,
    snapshot: &requirements::RequirementSnapshot,
) -> AppResult<Vec<PermissionCheckResult>> {
    let graph_checks = snapshot
        .requirements
        .permission_checks
        .iter()
        .filter(|check| check.id == "graph-delegated-scopes")
        .collect::<Vec<_>>();
    let mut results = Vec::new();
    if !graph_checks.is_empty() {
        let binding = match state.graph_sessions.binding_for(snapshot) {
            Ok(binding) => binding,
            Err(error) => {
                state.execution_approvals.clear()?;
                return Err(error);
            }
        };
        if let Err(error) = state.graph_sessions.probe(&binding).await {
            state.execution_approvals.clear()?;
            return Err(error);
        }
        for check in graph_checks {
            results.push(PermissionCheckResult {id:check.id.clone(),name:check.name.clone(),provider:check.provider.clone(),required:check.required,
                description:check.description.clone(),state:"passed".into(),blocking:false,
                detail:"The owned Graph PowerShell process matched the exact selected account, tenant, client, resource and requested delegated scopes, and completed its registered read. This is not proof for separate azd hook processes or write authority.".into()});
        }
    }
    let other = snapshot
        .requirements
        .permission_checks
        .iter()
        .filter(|check| check.id != "graph-delegated-scopes")
        .cloned()
        .collect::<Vec<_>>();
    if !other.is_empty() {
        let mut request = snapshot.permission_request()?;
        request.checks = other;
        results.extend(permissions::run(request).await?);
    }
    Ok(results)
}

#[tauri::command]
async fn request_graph_session(
    app: AppHandle,
    state: State<'_, AppState>,
    selection: requirements::RequirementSelection,
    expected_digest: String,
    account: String,
) -> AppResult<Option<graph_session::GraphBinding>> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let snapshot = selected_requirements(state.inner(), &selection, &expected_digest)?;
    let binding = graph_session::GraphBinding::from_requirements(&snapshot, account)?;
    let ticket = state.graph_sessions.begin(&binding)?;
    state.execution_approvals.clear()?;
    let arm_notice = if graph_session::GraphWorker::saved_review(&snapshot) {
        "\n\nPrior-deployment selection uses the existing Azure CLI session for the same administrator."
    } else {
        ""
    };
    let approved=app.dialog().message(format!(
        "Approve Graph sign-in in one owned PowerShell session.\n\nAccount: {}\nTenant: {}\nClient: Microsoft Graph Command Line Tools\nResource: {}\nRequested delegated scopes: {}\nRead probe: {}\nRequirement snapshot: {}\n\nThe Graph PowerShell SDK owns this session. Separate azd hooks cannot use its evidence. Do not accept unexpected consent or alternate authentication flows.{arm_notice}",
        binding.account,binding.tenant_id,binding.resource,binding.scopes.join(", "),binding.probe_uri,binding.requirements_digest))
        .title("Confirm exact Graph session sign-in").kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Sign in to owned session".into(),"Cancel".into())).blocking_show();
    if !approved {
        state.graph_sessions.invalidate_ticket(ticket);
        return Err(AppError::Invalid(
            "Graph sign-in approval cancelled.".into(),
        ));
    }
    selected_requirements(state.inner(), &selection, &expected_digest)?;
    let _authentication_guard = match state.operations.begin_preparation() {
        Ok(guard) => guard,
        Err(error) => {
            state.graph_sessions.invalidate_ticket(ticket);
            return Err(error);
        }
    };
    state.execution_approvals.clear()?;
    let worker = graph_session::GraphWorker::spawn_selected(binding.clone(), &snapshot).await?;
    state.graph_sessions.install(ticket, worker.clone()).await?;
    let result =
        complete_graph_sign_in(state.inner(), ticket, &worker, &selection, &expected_digest).await;
    if result.is_err() {
        state.graph_sessions.invalidate_worker(&worker);
        worker.close().await;
    }
    result
}

async fn complete_graph_sign_in(
    state: &AppState,
    ticket: uuid::Uuid,
    worker: &std::sync::Arc<graph_session::GraphWorker>,
    selection: &requirements::RequirementSelection,
    expected_digest: &str,
) -> AppResult<Option<graph_session::GraphBinding>> {
    state.graph_sessions.ensure_current(ticket, worker)?;
    worker.authenticate().await?;
    state
        .graph_sessions
        .probe_selected(ticket, worker, state, selection)
        .await?;
    let snapshot = selected_requirements(state, selection, expected_digest)?;
    state
        .graph_sessions
        .finish_sign_in(ticket, worker, &snapshot)
}

#[tauri::command]
async fn dispose_graph_session(state: State<'_, AppState>) -> AppResult<()> {
    state.execution_approvals.clear()?;
    state.graph_sessions.dispose().await;
    Ok(())
}

#[tauri::command]
fn review_pim_plan(input: pim_plan::Input) -> AppResult<pim_plan::Review> {
    input.review_catalog()
}

#[tauri::command]
async fn cancel_pim_plan(
    state: State<'_, AppState>,
    expected_digest: String,
) -> AppResult<Option<graph_session::PimCancellationReceipt>> {
    state
        .graph_sessions
        .dispose_pim_with_receipt(&expected_digest)
        .await
}

#[tauri::command]
async fn request_pim_plan_session(
    app: AppHandle,
    state: State<'_, AppState>,
    input: pim_plan::Input,
    expected_digest: String,
) -> AppResult<graph_session::ProcessEvidence> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let review = input.review_catalog()?;
    review.expect_digest(&expected_digest)?;
    let existing_objects_notice = review.configuration.existing_objects_notice();
    let binding = review.binding;
    let ticket = state.graph_sessions.begin(&binding)?;
    state.execution_approvals.clear()?;
    let approved = app.dialog().message(format!(
        "Approve sign-in for the pinned azd-pim read-only planner.\n\nAccount: {}\nTenant: {}\nClient: Microsoft Graph Command Line Tools\nTemplate commit: {}\nRequested read permissions: {}\nVerification GET after sign-in: {}\nReview digest: {}\n\n{}\n\nThe planner can propose policy changes but cannot apply them. Stop if the browser asks for new consent or unexpected permissions.",
        binding.account, binding.tenant_id, pim_plan::SOURCE, binding.scopes.join(", "), binding.probe_uri, binding.requirements_digest, existing_objects_notice))
        .title("Confirm PIM planner sign-in")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Sign in to plan".into(), "Cancel".into())).blocking_show();
    if !approved {
        state.graph_sessions.invalidate_ticket(ticket);
        return Err(AppError::Invalid("PIM planner sign-in cancelled.".into()));
    }
    let guard = match state.operations.begin_preparation() {
        Ok(guard) => guard,
        Err(error) => {
            state.graph_sessions.invalidate_ticket(ticket);
            return Err(error);
        }
    };
    let worker = graph_session::GraphWorker::spawn(binding.clone()).await?;
    state.graph_sessions.install(ticket, worker.clone()).await?;
    let result = async {
        state.graph_sessions.ensure_current(ticket, &worker)?;
        worker.authenticate().await?;
        state.graph_sessions.probe(&binding).await?;
        state.graph_sessions.ensure_current(ticket, &worker)?;
        worker.process_evidence()
    }
    .await;
    drop(guard);
    if result.is_err() {
        state.graph_sessions.retain_pim_failure(&worker);
        state.graph_sessions.invalidate_worker(&worker);
        worker.close().await;
    }
    result
}

#[tauri::command]
async fn run_pim_plan(
    app: AppHandle,
    state: State<'_, AppState>,
    input: pim_plan::Input,
    expected_digest: String,
    expected_roles: Vec<pim_roles::Role>,
) -> AppResult<serde_json::Value> {
    let review = input.review()?;
    review.expect_digest(&expected_digest)?;
    let _guard = state.operations.begin_preparation()?;
    let catalog = state
        .graph_sessions
        .refresh_pim_roles(
            &expected_digest,
            &app.path()
                .app_data_dir()
                .map_err(|_| AppError::Invalid("Application cache directory unavailable.".into()))?
                .join("pim-role-cache-v1"),
        )
        .await?;
    catalog.validate_expected_roles(&review.configuration, &expected_roles)?;
    let mut artifact = state.graph_sessions.pim_plan(&review).await?;
    artifact["roleCatalog"] = serde_json::to_value(catalog)?;
    Ok(artifact)
}

#[tauri::command]
async fn refresh_pim_roles(
    app: AppHandle,
    state: State<'_, AppState>,
    expected_digest: String,
) -> AppResult<pim_roles::Catalog> {
    let _guard = state.operations.begin_preparation()?;
    state
        .graph_sessions
        .refresh_pim_roles(
            &expected_digest,
            &app.path()
                .app_data_dir()
                .map_err(|_| AppError::Invalid("Application cache directory unavailable.".into()))?
                .join("pim-role-cache-v1"),
        )
        .await
}
#[tauri::command]
fn refresh_option_provider(
    state: State<'_, AppState>,
    tenant_id: String,
    declaration: options_provider::Declaration,
) -> options_provider::View {
    state.option_views.refresh(&tenant_id, &declaration)
}

#[tauri::command]
fn acknowledgement_provider_view(
    state: State<'_, AppState>,
    tenant_id: String,
    declaration: acknowledgement_provider::Declaration,
) -> Option<acknowledgement_provider::View> {
    let tenant = uuid::Uuid::parse_str(&tenant_id).ok()?;
    state
        .graph_sessions
        .acknowledgement_catalog()?
        .view(tenant, &declaration)
        .cloned()
}

#[tauri::command]
fn cached_pim_roles(app: AppHandle, tenant_id: String) -> AppResult<Option<pim_roles::Catalog>> {
    pim_roles::Catalog::load(
        &app.path()
            .app_data_dir()
            .map_err(|_| AppError::Invalid("Application cache directory unavailable.".into()))?
            .join("pim-role-cache-v1"),
        &tenant_id,
    )
}

#[tauri::command]
fn get_pim_plan_evidence(
    state: State<'_, AppState>,
    expected_digest: String,
) -> AppResult<Option<graph_session::ProcessEvidence>> {
    state.graph_sessions.pim_evidence(&expected_digest)
}

#[cfg(test)]
mod requirement_snapshot_caller_tests {
    use super::*;

    fn fixture() -> (tempfile::TempDir, AppState, ProjectTemplateSnapshot, String) {
        let root = tempfile::tempdir().unwrap();
        let state = AppState {
            database: Arc::new(Database::open(&root.path().join("state.sqlite")).unwrap()),
            operations: OperationManager::default(),
            environment_writes: AsyncMutex::new(()),
            application_reviews: Default::default(),
            template_cache: root.path().join("cache"),
            inspected_manifests: Mutex::new(HashMap::new()),
            reviewed_contracts: Mutex::new(HashMap::new()),
            catalog_reviews: CatalogReviews::default(),
            execution_approvals: execution_approval::ExecutionApprovals::default(),
            tool_install_approvals: tools::ToolInstallApprovals::default(),
            graph_sessions: crate::graph_session::GraphSessions::default(),
            option_views: Default::default(),
            pilot_upgrade: Default::default(),
        };
        let mut entry = catalog::entry_by_id("myworkid").unwrap();
        entry.manifest = Some(
            serde_json::from_str(include_str!(
                "../../src/lib/fixtures/conditional-requirements-v1.1.json"
            ))
            .unwrap(),
        );
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        let path = root.path().display().to_string();
        state
            .database
            .upsert_project(&ProjectSummary {
                id: "requirement-test".into(),
                name: "Requirement test".into(),
                path: path.clone(),
                environment: Some("dev".into()),
                template_id: Some(snapshot.entry.id.clone()),
                revision: Some(snapshot.entry.commit.clone()),
                last_operation: None,
                state: "ready".into(),
            })
            .unwrap();
        let project = state.database.projects().unwrap().remove(0);
        state
            .database
            .save_project_template(&project, &snapshot)
            .unwrap();
        state
            .reviewed_contracts
            .lock()
            .unwrap()
            .insert(snapshot.digest.clone(), snapshot.clone());
        std::fs::create_dir_all(root.path().join(".azure/dev")).unwrap();
        std::fs::write(root.path().join("azure.yaml"), "name: requirement-test\n").unwrap();
        std::fs::write(root.path().join(".azure/dev/.env"),"MODE=enforced\nINCLUDE_AZURE=false\nAZURE_TENANT_ID=11111111-1111-4111-8111-111111111111\nAZURE_SUBSCRIPTION_ID=22222222-2222-4222-8222-222222222222\n").unwrap();
        (root, state, snapshot, path)
    }

    #[tokio::test]
    async fn synthetic_manifest_down_reaches_neither_confirmation_nor_launcher() {
        use std::cell::Cell;

        let (root, state, prior, path) = fixture();
        let mut entry = prior.entry;
        let manifest: TemplateManifest = serde_json::from_str(include_str!(
            "../../src/lib/fixtures/synthetic-options-v1.2.json"
        ))
        .unwrap();
        let selection = manifest.configuration.groups[0].fields[0]
            .options_provider
            .clone()
            .unwrap();
        entry.manifest = Some(manifest);
        let contract = ProjectTemplateSnapshot::new(entry).unwrap();
        let project = state.database.projects().unwrap().remove(0);
        state
            .database
            .save_project_template(&project, &contract)
            .unwrap();
        let tenant = "f1000000-0000-4000-8000-000000000001";
        state.option_views.refresh(tenant, &selection);
        std::fs::write(root.path().join(".azure/dev/.env"), format!(
            "AZURE_TENANT_ID={tenant}\nAZURE_SUBSCRIPTION_ID=22222222-2222-4222-8222-222222222222\nFIXTURE_PRIMARY_ROLE_ID=f2000000-0000-4000-8000-000000000001\n"
        )).unwrap();
        let request = ExecutionApprovalRequest {
            requirements: None,
            action: "down".into(),
            project_path: path.clone(),
            environment: "dev".into(),
            template_id: contract.entry.id.clone(),
            revision: Some(contract.entry.commit.clone()),
            snapshot_digest: Some(contract.digest),
            source_binding: None,
            acknowledgement_proofs: vec![],
            acknowledgement_values: HashMap::new(),
            target: Some(lifecycle_execution_target(Path::new(&path), "dev").unwrap()),
        };
        let confirmations = Cell::new(0);
        let failed_approval =
            request_execution_approval_with_confirmation(&state, request.clone(), |_| {
                confirmations.set(confirmations.get() + 1);
                true
            })
            .unwrap_err();
        assert!(failed_approval
            .to_string()
            .contains("offline configuration only"));
        assert_eq!(confirmations.get(), 0);

        // Even a directly seeded token cannot bypass the launcher-time guard.
        let seeded = state.execution_approvals.issue(request).unwrap();
        let launches = Cell::new(0);
        let probes = Cell::new(0);
        let failed_launch = start_azd_operation_with_probe(
            &state,
            "down".into(),
            path,
            Some("dev".into()),
            Some(seeded.token),
            |_| async {
                probes.set(probes.get() + 1);
                Ok(())
            },
            |_, _, _| {
                launches.set(launches.get() + 1);
                Ok("unexpected-launch".into())
            },
        )
        .await
        .unwrap_err();
        assert!(failed_launch
            .to_string()
            .contains("offline configuration only"));
        assert_eq!(probes.get(), 0);
        assert_eq!(launches.get(), 0);
    }

    #[test]
    fn optional_feature_receipt_uses_saved_and_persisted_native_requirements() {
        use feature_advisory::FeatureReceipt;
        use serde_json::json;

        let (root, state, contract, path) = fixture();
        let project = state.database.projects().unwrap().remove(0);
        let dotenv = root.path().join(".azure/dev/.env");
        let original = std::fs::read_to_string(&dotenv).unwrap();
        std::fs::write(
            &dotenv,
            format!("{original}AZD_GUI_AZURE_CLOUD=AzureCloud\n"),
        )
        .unwrap();
        let saved = || {
            resolve_effective_requirements(
                &state,
                None,
                Some(path.clone()),
                "dev".into(),
                None,
                None,
            )
            .unwrap()
        };
        let reviewed = saved();
        let context = operation_evidence_context(&project, &contract, "dev");
        let id = "22222222-2222-2222-2222-222222222222";
        state
            .database
            .begin_operation(id, "up", &path, Some(&context))
            .unwrap();
        let mut receipt: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/fixtures/deployment-receipt-bound-v1.1.json"
        ))
        .unwrap();
        let binding = &mut receipt["details"]["azdManagementEvidence"]["binding"];
        binding["project"]["id"] = json!(context.project_id);
        binding["source"] = json!({
            "templateId": context.template_id, "revision": context.revision, "contractDigest": context.contract_digest
        });
        binding["target"] = json!({
            "azureCloud": context.azure_cloud, "tenantId": context.tenant_id,
            "subscriptionId": context.subscription_id, "resourceGroup": context.resource_group
        });
        let reports = root.path().join("reports");
        std::fs::create_dir(&reports).unwrap();
        std::fs::write(reports.join("deployment-receipt.json"), receipt.to_string()).unwrap();
        assert!(matches!(
            read_optional_feature_receipt(&state, &path, &reviewed).unwrap(),
            FeatureReceipt::InsufficientContext
        ));
        state
            .database
            .save_requirement_snapshot(id, &path, "up", &reviewed)
            .unwrap();
        assert!(matches!(
            read_optional_feature_receipt(&state, &path, &reviewed).unwrap(),
            FeatureReceipt::Current { .. }
        ));

        std::fs::write(
            &dotenv,
            format!(
                "{}AZD_GUI_AZURE_CLOUD=AzureCloud\n",
                original.replace("INCLUDE_AZURE=false", "INCLUDE_AZURE=true")
            ),
        )
        .unwrap();
        assert!(read_optional_feature_receipt(&state, &path, &reviewed).is_err());
        assert!(matches!(
            read_optional_feature_receipt(&state, &path, &saved()).unwrap(),
            FeatureReceipt::Stale
        ));
    }

    #[test]
    fn verification_target_is_exact_registered_source_bound_and_changes_with_target() {
        let (root, state, _, path) = fixture();
        let snapshot =
            ProjectTemplateSnapshot::new(catalog::entry_by_id("deployment-check").unwrap())
                .unwrap();
        let mut project = state.database.projects().unwrap().remove(0);
        project.template_id = Some(snapshot.entry.id.clone());
        project.revision = Some(snapshot.entry.commit.clone());
        state.database.upsert_project(&project).unwrap();
        state
            .database
            .save_project_template(&project, &snapshot)
            .unwrap();
        let dotenv = root.path().join(".azure/dev/.env");
        let values="AZD_GUI_AZURE_CLOUD=AzureCloud\nAZURE_TENANT_ID=11111111-1111-4111-8111-111111111111\nAZURE_SUBSCRIPTION_ID=22222222-2222-4222-8222-222222222222\nAZURE_RESOURCE_GROUP=rg-fixture\n";
        std::fs::write(&dotenv, values).unwrap();
        let (_, _, context, digest) = registered_verification_target(&state, &path, "dev").unwrap();
        assert_eq!(context.resource_group.as_deref(), Some("rg-fixture"));
        std::fs::write(&dotenv, values.replace("rg-fixture", "rg-other")).unwrap();
        assert_ne!(
            registered_verification_target(&state, &path, "dev")
                .unwrap()
                .3,
            digest
        );
        std::fs::write(&dotenv, values.replace("AzureCloud", "AzureUSGovernment")).unwrap();
        assert!(registered_verification_target(&state, &path, "dev").is_err());
        assert!(
            registered_verification_target(&state, "\\\\unregistered.invalid\\share", "dev")
                .is_err()
        );
        assert!(registered_verification_target(&state, &path, "other").is_err());
    }

    #[test]
    fn saved_snapshot_query_uses_native_values_and_rejects_renderer_overrides() {
        let (_root, state, _snapshot, path) = fixture();
        let saved = resolve_effective_requirements(
            &state,
            None,
            Some(path.clone()),
            "dev".into(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(saved.requirements.controller_values["MODE"], "enforced");
        assert!(saved.requirements.connections[0]
            .scopes
            .contains(&"Policy.ReadWrite.ConditionalAccess".into()));
        assert!(resolve_effective_requirements(
            &state,
            None,
            Some(path),
            "dev".into(),
            Some(HashMap::new()),
            None
        )
        .is_err());
    }

    fn approval(
        state: &AppState,
        contract: &ProjectTemplateSnapshot,
        path: &str,
    ) -> ExecutionApprovalRequest {
        let mut request = ExecutionApprovalRequest {
            requirements: None,
            action: "preview".into(),
            project_path: path.into(),
            environment: "dev".into(),
            template_id: contract.entry.id.clone(),
            revision: Some(contract.entry.commit.clone()),
            snapshot_digest: Some(contract.digest.clone()),
            source_binding: None,
            target: Some(lifecycle_execution_target(Path::new(path), "dev").unwrap()),
            acknowledgement_proofs: vec![],
            acknowledgement_values: HashMap::new(),
        };
        bind_approval_requirements(state, &mut request).unwrap();
        request
    }

    #[tokio::test]
    async fn actual_lifecycle_requirement_change_during_probes_never_launches_or_reuses_approval() {
        for (from, to) in [("enforced", "plan"), ("plan", "enforced")] {
            let (root, state, mut contract, path) = fixture();
            // Generic azd no longer borrows a Graph worker's context. Exercise
            // its existing select-mode reread with a conditional tool instead.
            let manifest = contract.entry.manifest.as_mut().unwrap();
            manifest
                .connections
                .retain(|connection| connection.id != "graphPowerShell");
            manifest
                .permission_checks
                .retain(|check| check.id != "graph-delegated-scopes");
            manifest.prerequisites[0].condition = Some(
                serde_json::from_value(serde_json::json!({"field":"mode","equals":"enforced"}))
                    .unwrap(),
            );
            contract = ProjectTemplateSnapshot::new(contract.entry).unwrap();
            let project = state.database.project_by_path(&path).unwrap().unwrap();
            state
                .database
                .save_project_template(&project, &contract)
                .unwrap();
            let dotenv = root.path().join(".azure/dev/.env");
            let original = std::fs::read_to_string(&dotenv).unwrap();
            std::fs::write(
                &dotenv,
                original.replace("MODE=enforced", &format!("MODE={from}")),
            )
            .unwrap();
            let request = approval(&state, &contract, &path);
            let grant = state.execution_approvals.issue(request).unwrap();
            let dotenv_ref = &dotenv;
            let original_ref = &original;
            let result = start_azd_operation_with_probe(
                &state,
                "preview".into(),
                path.clone(),
                Some("dev".into()),
                Some(grant.token.clone()),
                |snapshot| async move {
                    assert_eq!(snapshot.requirements.controller_values["MODE"], from);
                    std::fs::write(
                        dotenv_ref,
                        original_ref.replace("MODE=enforced", &format!("MODE={to}")),
                    )
                    .unwrap();
                    Ok(())
                },
                |_, _, _| panic!("Changed effective requirements must not launch"),
            )
            .await;
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("requirements changed"));
            std::fs::write(
                &dotenv,
                original.replace("MODE=enforced", &format!("MODE={from}")),
            )
            .unwrap();
            assert!(start_azd_operation_with_probe(
                &state,
                "preview".into(),
                path,
                Some("dev".into()),
                Some(grant.token),
                |_| async {
                    panic!("Consumed grant cannot probe again");
                    #[allow(unreachable_code)]
                    Ok(())
                },
                |_, _, _| panic!("Consumed grant cannot launch again")
            )
            .await
            .is_err());
        }
    }

    #[tokio::test]
    async fn actual_graph_lifecycle_never_borrows_check_worker_proof_for_separate_hooks() {
        for action in ["preview", "up", "provision", "deploy", "down"] {
            let (_root, state, contract, path) = fixture();
            let mut request = approval(&state, &contract, &path);
            request.action = action.into();
            let grant = state.execution_approvals.issue(request).unwrap();
            let error = start_azd_operation_with_probe(
                &state,
                action.into(),
                path,
                Some("dev".into()),
                Some(grant.token),
                |_| async {
                    panic!("Separate hook route must reject before worker proof is consulted");
                    #[allow(unreachable_code)]
                    Ok(())
                },
                |_, _, _| panic!("Unadapted Graph hook must not launch"),
            )
            .await
            .unwrap_err();
            assert!(
                error.to_string().contains("process-bound Graph execution"),
                "{error}"
            );
        }
    }

    #[tokio::test]
    async fn missing_graph_evidence_revokes_an_outstanding_execution_approval() {
        let (_root, state, contract, path) = fixture();
        let request = approval(&state, &contract, &path);
        let snapshot = request.requirements.clone().unwrap();
        let grant = state.execution_approvals.issue(request.clone()).unwrap();
        assert!(run_owned_permission_checks(&state, &snapshot)
            .await
            .is_err());
        assert!(state
            .execution_approvals
            .consume(&grant.token, request)
            .is_err());
    }

    #[test]
    fn a_new_native_snapshot_revokes_pending_graph_sign_in_and_execution_approval() {
        let (_root, state, contract, path) = fixture();
        let request = approval(&state, &contract, &path);
        let snapshot = request.requirements.clone().unwrap();
        let mut binding = graph_session::GraphBinding::from_requirements(
            &snapshot,
            "operator@example.test".into(),
        )
        .unwrap();
        binding.requirements_digest = "b".repeat(64);
        state.graph_sessions.begin(&binding).unwrap();
        let grant = state.execution_approvals.issue(request.clone()).unwrap();
        let selection = requirements::RequirementSelection {
            reviewed_contract_digest: None,
            project_path: Some(path),
            environment: "dev".into(),
            environment_values: None,
            target: None,
        };
        selected_requirements(&state, &selection, &snapshot.digest).unwrap();
        assert!(state
            .execution_approvals
            .consume(&grant.token, request)
            .is_err());
        assert!(!state.graph_sessions.requirements_changed(&snapshot.digest));
    }

    #[test]
    fn preparation_requirement_binding_rejects_forged_arrays_and_both_changed_modes() {
        let (_root, state, contract, path) = fixture();
        let mut request = approval(&state, &contract, &path);
        request.action = "prepare".into();
        let mut forged = request.clone();
        forged
            .requirements
            .as_mut()
            .unwrap()
            .requirements
            .permission_checks
            .clear();
        assert!(bind_approval_requirements(&state, &mut forged).is_err());
        for mode in ["plan", "enforced"] {
            let values = HashMap::from([("MODE".into(), mode.into())]);
            let resolved =
                requirements::resolve(&contract, &values, "dev", request.target.clone().unwrap())
                    .unwrap();
            request.requirements = Some(resolved);
            bind_approval_requirements(&state, &mut request).unwrap();
            let grant = state.execution_approvals.issue(request.clone()).unwrap();
            let mut changed = request.clone();
            let other = if mode == "plan" { "enforced" } else { "plan" };
            changed.requirements = Some(
                requirements::resolve(
                    &contract,
                    &HashMap::from([("MODE".into(), other.into())]),
                    "dev",
                    request.target.clone().unwrap(),
                )
                .unwrap(),
            );
            assert!(state
                .execution_approvals
                .consume(&grant.token, changed)
                .is_err());
        }
    }

    #[test]
    fn snapshot_query_requires_one_native_known_source_and_exact_registered_path() {
        let (_root, state, snapshot, path) = fixture();
        assert!(resolve_effective_requirements(
            &state,
            Some(snapshot.digest),
            Some(path),
            "dev".into(),
            None,
            None
        )
        .is_err());
        assert!(resolve_effective_requirements(
            &state,
            Some("forged".into()),
            None,
            "dev".into(),
            None,
            None
        )
        .is_err());
        for path in [r"\\example.invalid\share\project", "/not/registered"] {
            let error = resolve_effective_requirements(
                &state,
                None,
                Some(path.into()),
                "dev".into(),
                None,
                None,
            )
            .unwrap_err();
            assert!(error.to_string().contains("not registered"));
        }
    }

    #[tokio::test]
    async fn requirement_preflight_rejects_forged_digest_before_running_a_probe() {
        let (_root, state, _snapshot, path) = fixture();
        let selection = requirements::RequirementSelection {
            reviewed_contract_digest: None,
            project_path: Some(path),
            environment: "dev".into(),
            environment_values: None,
            target: None,
        };
        let error = check_selected_requirements(&state, &selection, "forged", |_| async {
            panic!("A stale or forged requirement digest must not reach a provider probe");
            #[allow(unreachable_code)]
            Ok(())
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("Requirements changed"));
    }

    #[tokio::test]
    async fn requirement_preflight_uses_native_checks_and_rejects_external_expansion_and_reduction()
    {
        let (root, state, _snapshot, path) = fixture();
        let selection = requirements::RequirementSelection {
            reviewed_contract_digest: None,
            project_path: Some(path),
            environment: "dev".into(),
            environment_values: None,
            target: None,
        };
        let dotenv = root.path().join(".azure/dev/.env");
        let original = std::fs::read_to_string(&dotenv).unwrap();
        for (from, to) in [("enforced", "plan"), ("plan", "enforced")] {
            std::fs::write(
                &dotenv,
                original.replace("MODE=enforced", &format!("MODE={from}")),
            )
            .unwrap();
            let snapshot = resolve_effective_requirements(
                &state,
                None,
                selection.project_path.clone(),
                "dev".into(),
                None,
                None,
            )
            .unwrap();
            let expected = snapshot.digest.clone();
            let dotenv = &dotenv;
            let original = &original;
            let error =
                check_selected_requirements(&state, &selection, &expected, |native| async move {
                    let request = native.permission_request().unwrap();
                    assert_eq!(request.checks.len(), 1);
                    assert_eq!(request.checks[0].id, "graph-delegated-scopes");
                    assert_eq!(
                        request
                            .required_graph_scopes
                            .contains(&"Policy.ReadWrite.ConditionalAccess".into()),
                        from == "enforced"
                    );
                    std::fs::write(
                        dotenv,
                        original.replace("MODE=enforced", &format!("MODE={to}")),
                    )
                    .unwrap();
                    Ok(())
                })
                .await
                .unwrap_err();
            assert!(error.to_string().contains("Requirements changed"));
        }
    }

    #[tokio::test]
    async fn requirement_preflight_rejects_external_target_change_and_accepts_unchanged_context() {
        let (root, state, _snapshot, path) = fixture();
        let selection = requirements::RequirementSelection {
            reviewed_contract_digest: None,
            project_path: Some(path),
            environment: "dev".into(),
            environment_values: None,
            target: None,
        };
        let snapshot = resolve_effective_requirements(
            &state,
            None,
            selection.project_path.clone(),
            "dev".into(),
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            check_selected_requirements(&state, &selection, &snapshot.digest, |_| async { Ok(42) })
                .await
                .unwrap(),
            42
        );
        let dotenv = root.path().join(".azure/dev/.env");
        let error = check_selected_requirements(&state, &selection, &snapshot.digest, |_| async {
            let content = std::fs::read_to_string(&dotenv).unwrap().replace(
                "11111111-1111-4111-8111-111111111111",
                "33333333-3333-4333-8333-333333333333",
            );
            std::fs::write(&dotenv, content).unwrap();
            Ok(())
        })
        .await
        .unwrap_err();
        assert!(error.to_string().contains("Requirements changed"));
    }
}

fn reviewed_contract_snapshot(mut entry: CatalogEntry) -> AppResult<ProjectTemplateSnapshot> {
    // Bootstrap marks accepted external entries as reviewed for presentation. The
    // persisted contract retains the source document's false value, so exclude
    // that UI-only state from the digest supplied for native preparation.
    if entry.source.as_deref() == Some("external") {
        entry.trusted = false;
    }
    ProjectTemplateSnapshot::new(entry)
}

fn prepare_approval_acknowledgements(
    state: &AppState,
    request: &mut ExecutionApprovalRequest,
) -> AppResult<()> {
    let contracts = state
        .reviewed_contracts
        .lock()
        .map_err(|_| AppError::Invalid("Reviewed contract cache is unavailable.".into()))?;
    let snapshot = request
        .snapshot_digest
        .as_ref()
        .and_then(|digest| contracts.get(digest))
        .ok_or_else(|| {
            AppError::Invalid(
                "Review the exact template contract before requesting preparation approval.".into(),
            )
        })?;
    let revision = (snapshot.entry.commit != "local").then_some(snapshot.entry.commit.as_str());
    if snapshot.entry.id != request.template_id || request.revision.as_deref() != revision {
        return Err(AppError::Invalid(
            "The reviewed contract does not match this template and revision.".into(),
        ));
    }
    if let Some(manifest) = &snapshot.entry.manifest {
        options_provider::validate_for_execution(
            &state.option_views,
            manifest,
            &request.acknowledgement_values,
            request
                .target
                .as_ref()
                .and_then(|target| target.tenant_id.as_deref()),
        )?;
        acknowledgements::validate_preparation(
            manifest,
            &request.acknowledgement_values,
            request
                .target
                .as_ref()
                .and_then(|target| target.tenant_id.as_deref()),
            &request.acknowledgement_proofs,
            state.graph_sessions.acknowledgement_catalog().as_deref(),
        )?;
        request.acknowledgement_values =
            acknowledgements::binding_values(manifest, &request.acknowledgement_values)?;
    } else {
        request.acknowledgement_values.clear();
        if !request.acknowledgement_proofs.is_empty() {
            return Err(AppError::Invalid(
                "This template does not declare acknowledgements.".into(),
            ));
        }
    }
    Ok(())
}

fn lifecycle_approval_acknowledgements(
    state: &AppState,
    request: &mut ExecutionApprovalRequest,
) -> AppResult<()> {
    if request.action == "down" {
        request.acknowledgement_values.clear();
        request.acknowledgement_proofs.clear();
        return Ok(());
    }
    let database = &state.database;
    let manifest = database
        .project_by_path(&request.project_path)?
        .map(|project| resolve_project_template(database, &project))
        .transpose()?
        .flatten()
        .and_then(|snapshot| snapshot.entry.manifest);
    if let Some(manifest) = manifest {
        request.acknowledgement_values = acknowledgements::saved_binding_values(
            &manifest,
            Path::new(&request.project_path),
            &request.environment,
        )?;
        options_provider::validate_for_execution(
            &state.option_views,
            &manifest,
            &request.acknowledgement_values,
            request
                .target
                .as_ref()
                .and_then(|target| target.tenant_id.as_deref()),
        )?;
        acknowledgements::validate(
            &manifest,
            &request.acknowledgement_values,
            request
                .target
                .as_ref()
                .and_then(|target| target.tenant_id.as_deref()),
            &request.acknowledgement_proofs,
            state.graph_sessions.acknowledgement_catalog().as_deref(),
        )?;
    } else if !request.acknowledgement_proofs.is_empty()
        || !request.acknowledgement_values.is_empty()
    {
        return Err(AppError::Invalid(
            "This project does not declare acknowledgements.".into(),
        ));
    }
    Ok(())
}

#[tauri::command]
fn request_execution_approval(
    app: AppHandle,
    state: State<'_, AppState>,
    request: ExecutionApprovalRequest,
) -> AppResult<ExecutionApprovalGrant> {
    request_execution_approval_with_confirmation(state.inner(), request, |request| {
        confirm_execution_approval(&app, request)
    })
}

fn confirm_execution_approval(app: &AppHandle, request: &ExecutionApprovalRequest) -> bool {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

    let destructive = request.action == "down";
    let action = if destructive {
        "delete the environment's Azure resources with azd down --force"
    } else if request.action == "prepare" {
        "materialize the template and run azd init"
    } else {
        request.action.as_str()
    };
    let revision = request
        .revision
        .as_deref()
        .map(|revision| format!("\nRevision: {revision}"))
        .unwrap_or_default();
    let source_binding = request
        .source_binding
        .as_ref()
        .map(|binding| {
            format!(
                "\nReviewed local source: {}\nContent digest: {}\n.git and .azure runtime state are excluded. Local templates are staged after verification; existing-project working trees remain mutable after approval.",
                binding.source_path,
                &binding.content_digest[..12]
            )
        })
        .unwrap_or_default();
    let target = request.target.as_ref().expect("validated approval target");
    let target_summary =
        format!(
        "\nAzure cloud: AzureCloud\nTenant: {}\nSubscription: {}\nLocation: {}\nResource group: {}",
        target.tenant_id.as_deref().unwrap_or("not selected"),
        target.subscription_id.as_deref().unwrap_or("not selected"),
        target.location.as_deref().unwrap_or("not selected"),
        target.resource_group.as_deref().unwrap_or("azd/template default")
    );
    let requirement_summary = request.requirements.as_ref().map(|snapshot| format!(
        "\n\nEffective requirement snapshot: {}\nTools: {}\nConnections and requested scopes: {}\nPermission checks: {}\nRequested requirements do not prove current access. Reducing requested scopes does not revoke existing consent.",
        snapshot.digest,
        snapshot.requirements.prerequisites.iter().map(|tool| tool.id.as_str()).collect::<Vec<_>>().join(", "),
        snapshot.requirements.connections.iter().map(|connection| format!("{} [{}]",connection.id,connection.scopes.join(", "))).collect::<Vec<_>>().join("; "),
        snapshot.requirements.permission_checks.iter().map(|check| check.id.as_str()).collect::<Vec<_>>().join(", "),
    )).unwrap_or_default();
    app
        .dialog()
        .message(format!(
            "Approve once to {action}.\n\nProject: {}\nEnvironment: {}\nTemplate: {}{revision}{source_binding}{target_summary}{requirement_summary}\n\nTemplate hooks can change local files, Azure resources, or directory objects.",
            request.project_path, request.environment, request.template_id
        ))
        .title(if destructive {
            "Confirm Azure resource deletion"
        } else {
            "Confirm template code execution"
        })
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            if destructive { "Delete resources" } else { "Approve once" }.into(),
            "Cancel".into(),
        ))
        .blocking_show()
}

fn request_execution_approval_with_confirmation(
    state: &AppState,
    mut request: ExecutionApprovalRequest,
    confirm: impl FnOnce(&ExecutionApprovalRequest) -> bool,
) -> AppResult<ExecutionApprovalGrant> {
    if matches!(
        request.action.as_str(),
        "preview" | "up" | "provision" | "deploy" | "down"
    ) {
        request.target = Some(lifecycle_execution_target(
            Path::new(&request.project_path),
            &request.environment,
        )?);
    }
    let request = execution_approval::ExecutionApprovals::validate_request(request)?;
    let mut request = validate_registered_project_approval(&state.database, request)?;
    bind_approval_requirements(state, &mut request)?;
    if request.action == "prepare" {
        prepare_approval_acknowledgements(state, &mut request)?;
    } else {
        lifecycle_approval_acknowledgements(state, &mut request)?;
    }
    if !confirm(&request) {
        return Err(AppError::Invalid(
            "Execution approval was cancelled.".into(),
        ));
    }
    if request.action != "prepare"
        && request.target.as_ref()
            != Some(&lifecycle_execution_target(
                Path::new(&request.project_path),
                &request.environment,
            )?)
    {
        return Err(AppError::Invalid(
            "The saved Azure target changed during approval. Review the target and approve again."
                .into(),
        ));
    }
    if request.action != "prepare" {
        let mut fresh = request.clone();
        bind_approval_requirements(state, &mut fresh)?;
        lifecycle_approval_acknowledgements(state, &mut fresh)?;
        if fresh != request {
            return Err(AppError::Invalid("The saved acknowledgement context changed during approval. Review and acknowledge again.".into()));
        }
    }
    if request.action == "prepare" {
        prepare_approval_acknowledgements(state, &mut request)?;
    }
    state.execution_approvals.issue(request)
}

fn lifecycle_execution_target(
    project_path: &Path,
    environment: &str,
) -> AppResult<ExecutionTarget> {
    let values = read_target_values(project_path, environment);
    if values
        .azure_cloud
        .as_deref()
        .is_some_and(|cloud| cloud != "AzureCloud")
    {
        return Err(AppError::Invalid(
            "The selected environment is not configured for AzureCloud.".into(),
        ));
    }
    let target = execution_approval::validate_target(ExecutionTarget {
        tenant_id: values.tenant_id,
        subscription_id: values.subscription_id,
        location: values.location,
        resource_group: values.resource_group,
    })?;
    if target.tenant_id.is_none() || target.subscription_id.is_none() {
        return Err(AppError::Invalid(
            "The selected environment needs explicit AZURE_TENANT_ID and AZURE_SUBSCRIPTION_ID before lifecycle approval."
                .into(),
        ));
    }
    Ok(target)
}

#[tauri::command]
async fn get_project_state(
    project_path: String,
    environment: Option<String>,
) -> AppResult<serde_json::Value> {
    let canonical = std::fs::canonicalize(project_path)?;
    azd::show(&canonical, environment.as_deref()).await
}

#[tauri::command]
fn get_project_validation_report(
    state: State<'_, AppState>,
    project_path: String,
) -> AppResult<validation_report::ValidationReportRead> {
    let root = PathBuf::from(project_path);
    let canonical = std::fs::canonicalize(&root)?.display().to_string();
    let project = state
        .database
        .project_by_path(&canonical)?
        .ok_or_else(|| AppError::Invalid("The project is not registered.".into()))?;
    let expected = expected_evidence_context(&state.database, &project)?;
    Ok(validation_report::read_with_context(
        &root,
        project.environment.as_deref(),
        Some(&expected),
    ))
}

fn registered_component_root(database: &Database, project_path: &str) -> AppResult<PathBuf> {
    // Match the stored path before any filesystem access. Canonicalizing an
    // unregistered UNC path could otherwise trigger a network filesystem lookup.
    database
        .projects()?
        .into_iter()
        .find(|project| project.path == project_path)
        .map(|project| PathBuf::from(project.path))
        .ok_or_else(|| AppError::Invalid("The project is not registered.".into()))
}

#[tauri::command]
async fn get_project_component_provenance(
    state: State<'_, AppState>,
    project_path: String,
) -> AppResult<component_provenance::ComponentProvenanceRead> {
    let root = registered_component_root(&state.database, &project_path)?;
    // Hashing is optional workspace metadata, never a deployment prerequisite.
    tauri::async_runtime::spawn_blocking(move || component_provenance::read(&root))
        .await
        .map_err(|_| AppError::Invalid("Component provenance is unavailable.".into()))
}

#[tauri::command]
async fn get_template_component_provenance(
    source_binding: models::LocalSourceBinding,
) -> AppResult<component_provenance::ComponentProvenanceRead> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = PathBuf::from(&source_binding.source_path);
        let _local_root = component_provenance::Root::open(&root).map_err(|_| {
            AppError::Invalid("Template component provenance requires a safe local folder.".into())
        })?;
        local_source::verify_for_path(&source_binding, &root)?;
        Ok(component_provenance::read(&root))
    })
    .await
    .map_err(|_| AppError::Invalid("Template component provenance is unavailable.".into()))?
}

struct PreparedArtifactRead {
    root: PathBuf,
    contract: report_artifacts::ArtifactContract,
    context: report_artifacts::ReadContext,
}

fn prepare_artifact_read(
    database: &Database,
    project_path: &str,
    reveal_id: Option<&str>,
    snapshot_digest: Option<&str>,
) -> AppResult<Option<PreparedArtifactRead>> {
    let root = registered_component_root(database, project_path)?;
    let project = database
        .projects()?
        .into_iter()
        .find(|project| project.path == project_path)
        .ok_or_else(|| AppError::Invalid("The project is not registered.".into()))?;
    let Some(snapshot) = database.project_template_exact(project_path)? else {
        return Ok(None);
    };
    let Some(contract) = snapshot
        .entry
        .manifest
        .as_ref()
        .and_then(|m| m.post_deployment.clone())
    else {
        return Ok(None);
    };
    report_artifacts::validate(&contract)?;
    // Reveals are explicit and tied to the currently reviewed manifest, never a path from JS.
    if let Some(id) = reveal_id {
        if snapshot_digest != Some(snapshot.digest.as_str())
            || !contract.artifacts.iter().any(|a| a.id == id)
        {
            return Err(AppError::Invalid(
                "Review the current report list before revealing content.".into(),
            ));
        }
    }
    let context = report_artifacts::ReadContext {
        snapshot_digest: snapshot.digest,
        environment: project.environment,
        revision: project.revision,
    };
    Ok(Some(PreparedArtifactRead {
        root,
        contract,
        context,
    }))
}

#[tauri::command]
async fn get_project_report_artifacts(
    state: State<'_, AppState>,
    project_path: String,
    reveal_id: Option<String>,
    snapshot_digest: Option<String>,
) -> AppResult<report_artifacts::ArtifactRead> {
    let Some(prepared) = prepare_artifact_read(
        &state.database,
        &project_path,
        reveal_id.as_deref(),
        snapshot_digest.as_deref(),
    )?
    else {
        return Ok(report_artifacts::ArtifactRead::absent());
    };
    tauri::async_runtime::spawn_blocking(move || {
        report_artifacts::read(
            &prepared.root,
            &prepared.contract,
            prepared.context,
            reveal_id.as_deref(),
        )
    })
    .await
    .map_err(|_| AppError::Invalid("Report artifacts are unavailable.".into()))
}

#[tauri::command]
fn get_project_deployment_receipt(
    state: State<'_, AppState>,
    project_path: String,
) -> AppResult<deployment_receipt::DeploymentReceiptRead> {
    let root = PathBuf::from(project_path);
    let canonical = std::fs::canonicalize(&root)?.display().to_string();
    let project = state
        .database
        .project_by_path(&canonical)?
        .ok_or_else(|| AppError::Invalid("The project is not registered.".into()))?;
    let expected = expected_evidence_context(&state.database, &project)?;
    Ok(deployment_receipt::read_with_context(
        Path::new(&project.path),
        Some(&expected),
    ))
}

fn operation_evidence_context(
    project: &ProjectSummary,
    snapshot: &ProjectTemplateSnapshot,
    environment: &str,
) -> OperationEvidenceContext {
    let target = read_target_values(Path::new(&project.path), environment);
    OperationEvidenceContext {
        project_id: project.id.clone(),
        environment: environment.to_string(),
        azure_cloud: target.azure_cloud,
        tenant_id: target.tenant_id,
        subscription_id: target.subscription_id,
        resource_group: target.resource_group,
        template_id: snapshot.entry.id.clone(),
        revision: (snapshot.entry.commit != "local").then(|| snapshot.entry.commit.clone()),
        contract_digest: Some(snapshot.digest.clone()),
    }
}

fn expected_evidence_context(
    database: &Database,
    project: &ProjectSummary,
) -> AppResult<ExpectedEvidenceContext> {
    let snapshot = database.project_template(&project.path)?;
    let environment = project.environment.clone().unwrap_or_default();
    let current = if let Some(snapshot) = snapshot {
        operation_evidence_context(project, &snapshot, &environment)
    } else {
        let target = read_target_values(Path::new(&project.path), &environment);
        OperationEvidenceContext {
            project_id: project.id.clone(),
            environment,
            azure_cloud: target.azure_cloud,
            tenant_id: target.tenant_id,
            subscription_id: target.subscription_id,
            resource_group: target.resource_group,
            template_id: project.template_id.clone().unwrap_or_default(),
            revision: project.revision.clone(),
            contract_digest: None,
        }
    };
    Ok(ExpectedEvidenceContext {
        current,
        operations: database.evidence_operations(&project.path)?,
    })
}

#[tauri::command]
async fn list_project_environments(project_path: String) -> AppResult<Vec<ProjectEnvironment>> {
    let canonical = std::fs::canonicalize(project_path)?;
    azd::environment_list(&canonical).await
}

#[tauri::command]
async fn create_project_environment(
    state: State<'_, AppState>,
    project_path: String,
    environment: String,
    subscription: Option<String>,
    location: Option<String>,
) -> AppResult<Vec<ProjectEnvironment>> {
    let _environment_lock = state.lock_environment_for_write().await;
    let _environment_change = state.operations.begin_environment_change()?;
    let canonical = std::fs::canonicalize(project_path)?;
    if !canonical.join("azure.yaml").is_file() {
        return Err(AppError::Invalid(format!(
            "{} does not contain azure.yaml.",
            canonical.display()
        )));
    }
    azd::environment_new(
        &canonical,
        &environment,
        subscription.as_deref(),
        location.as_deref(),
    )
    .await?;
    let environments = azd::environment_list(&canonical).await?;
    let selected = environments
        .iter()
        .find(|item| item.is_default)
        .ok_or_else(|| AppError::Invalid("azd did not select the new environment.".into()))?;
    state
        .database
        .set_project_environment(&canonical.display().to_string(), &selected.name)?;
    Ok(environments)
}

#[tauri::command]
async fn select_project_environment(
    state: State<'_, AppState>,
    project_path: String,
    environment: String,
) -> AppResult<Vec<ProjectEnvironment>> {
    let _environment_lock = state.lock_environment_for_write().await;
    let _environment_change = state.operations.begin_environment_change()?;
    state.graph_sessions.invalidate();
    state.execution_approvals.clear()?;
    let canonical = std::fs::canonicalize(project_path)?;
    if !canonical.join("azure.yaml").is_file() {
        return Err(AppError::Invalid(format!(
            "{} does not contain azure.yaml.",
            canonical.display()
        )));
    }
    azd::environment_select(&canonical, &environment).await?;
    let environments = azd::environment_list(&canonical).await?;
    let selected = environments
        .iter()
        .find(|item| item.is_default)
        .ok_or_else(|| AppError::Invalid("azd did not select an environment.".into()))?;
    state
        .database
        .set_project_environment(&canonical.display().to_string(), &selected.name)?;
    Ok(environments)
}

fn dotenv_keys(path: &Path) -> AppResult<HashSet<String>> {
    if !path.is_file() {
        return Ok(HashSet::new());
    }
    let file = std::fs::File::open(path)?;
    let mut keys = HashSet::new();
    for line in std::io::BufReader::new(file).lines() {
        let line = line?;
        let candidate = line
            .trim()
            .strip_prefix("export ")
            .unwrap_or(line.trim())
            .split_once('=')
            .map(|(key, _)| key.trim());
        if let Some(key) = candidate.filter(|key| !key.is_empty()) {
            keys.insert(key.to_string());
        }
    }
    Ok(keys)
}

pub(crate) fn resolve_project_template(
    database: &Database,
    project: &ProjectSummary,
) -> AppResult<Option<ProjectTemplateSnapshot>> {
    if let Some(snapshot) = database.project_template(&project.path)? {
        return Ok(Some(snapshot));
    }
    Ok(None)
}

#[tauri::command]
fn get_project_template(
    state: State<'_, AppState>,
    project_path: String,
) -> AppResult<Option<ProjectTemplateSnapshot>> {
    let canonical = std::fs::canonicalize(project_path)?.display().to_string();
    let project = state
        .database
        .project_by_path(&canonical)?
        .ok_or_else(|| AppError::Invalid("The project is not registered.".into()))?;
    resolve_project_template(&state.database, &project)
}

#[tauri::command]
async fn refresh_project_template(
    state: State<'_, AppState>,
    project_path: String,
) -> AppResult<ProjectTemplateSnapshot> {
    let _environment_lock = state.lock_environment_for_write().await;
    if !state.operations.is_idle().await {
        return Err(AppError::Invalid(
            "Wait for active operations before replacing a project contract.".into(),
        ));
    }
    state.graph_sessions.invalidate();
    state.execution_approvals.clear()?;
    let canonical = std::fs::canonicalize(project_path)?;
    state
        .database
        .refresh_project_template(&canonical.display().to_string())
}

fn project_configuration_fields(
    state: &AppState,
    project_path: &str,
) -> AppResult<Vec<crate::models::ConfigurationField>> {
    let project = state
        .database
        .project_by_path(project_path)?
        .ok_or_else(|| AppError::Invalid("The project is not registered.".into()))?;
    template_configuration_fields(state, &project)
}

fn template_configuration_fields(
    state: &AppState,
    project: &ProjectSummary,
) -> AppResult<Vec<models::ConfigurationField>> {
    Ok(resolve_project_template(&state.database, project)?
        .and_then(|snapshot| snapshot.entry.manifest)
        .map(|manifest| {
            manifest
                .configuration
                .groups
                .into_iter()
                .flat_map(|group| group.fields)
                .collect()
        })
        .unwrap_or_default())
}

async fn registered_requirement_environment_values(
    manifest: &TemplateManifest,
    project_path: &Path,
    environment: &str,
) -> AppResult<HashMap<String, String>> {
    let controllers = manifest::requirement_controller_variables(manifest)?;
    if controllers.is_empty() {
        return Ok(HashMap::new());
    }
    // Read once immediately before spawning. This preserves the distinction
    // between a missing key (manifest default) and an explicitly empty value
    // (invalid), without returning other environment values to the renderer.
    let persisted = azd::environment_get_values(project_path, environment).await?;
    Ok(controllers
        .into_iter()
        .filter_map(|environment_variable| {
            persisted
                .get(&environment_variable)
                .map(|value| (environment_variable, value.clone()))
        })
        .collect())
}

fn saved_configuration_tenant(
    fields: &[models::ConfigurationField],
    project: &Path,
    environment: &str,
) -> Option<ProjectEnvironmentValue> {
    if !fields
        .iter()
        .any(|field| field.field_type == "acknowledgement" || field.options_provider.is_some())
    {
        return None;
    }
    let tenant = read_target_values(project, environment)
        .tenant_id
        .and_then(|value| value.parse::<uuid::Uuid>().ok())
        .filter(|id| !id.is_nil())
        .map(|id| id.to_string());
    Some(ProjectEnvironmentValue {
        name: "AZURE_TENANT_ID".into(),
        is_set: tenant.is_some(),
        value: tenant,
        sensitive: false,
        declared: true,
        required: false,
    })
}

#[tauri::command]
async fn get_project_environment_values(
    state: State<'_, AppState>,
    project_path: String,
    environment: String,
) -> AppResult<Vec<ProjectEnvironmentValue>> {
    deployment::validate_environment_name(&environment)?;
    let canonical = std::fs::canonicalize(project_path)?;
    if !canonical.join("azure.yaml").is_file() {
        return Err(AppError::Invalid(format!(
            "{} does not contain azure.yaml.",
            canonical.display()
        )));
    }
    let description = azd::environment_list(&canonical)
        .await?
        .into_iter()
        .find(|item| item.name == environment)
        .ok_or_else(|| AppError::Invalid(format!("Environment does not exist: {environment}")))?;
    let keys = if description.dot_env_path.is_empty() {
        HashSet::new()
    } else {
        let dotenv = PathBuf::from(&description.dot_env_path);
        let azure_root = std::fs::canonicalize(canonical.join(".azure"))?;
        let dotenv = std::fs::canonicalize(dotenv)?;
        if !dotenv.starts_with(&azure_root) {
            return Err(AppError::Invalid(
                "azd returned an environment path outside .azure.".into(),
            ));
        }
        dotenv_keys(&dotenv)?
    };
    let canonical_path = canonical.display().to_string();
    let fields = project_configuration_fields(&state, &canonical_path)?;
    let mut declared_names = fields
        .iter()
        .map(|field| field.environment_variable.clone())
        .collect::<HashSet<_>>();
    let mut values = Vec::new();
    if let Some(tenant) = saved_configuration_tenant(&fields, &canonical, &environment) {
        declared_names.insert(tenant.name.clone());
        values.push(tenant);
    }
    for field in fields {
        let is_set = keys.contains(&field.environment_variable);
        let sensitive = field.sensitive || field.field_type == "secret";
        let value = if is_set && !sensitive {
            azd::environment_get_value(&canonical, &environment, &field.environment_variable)
                .await
                .ok()
        } else {
            None
        };
        values.push(ProjectEnvironmentValue {
            name: field.environment_variable,
            value,
            is_set,
            sensitive,
            declared: true,
            required: field.required,
        });
    }
    let mut raw = keys
        .into_iter()
        .filter(|name| !declared_names.contains(name))
        .collect::<Vec<_>>();
    raw.sort_unstable();
    values.extend(raw.into_iter().map(|name| ProjectEnvironmentValue {
        name,
        value: None,
        is_set: true,
        sensitive: true,
        declared: false,
        required: false,
    }));
    Ok(values)
}

fn bind_tenant_option_selections(
    fields: &[models::ConfigurationField],
    current_tenant: Option<&str>,
    expected_tenant: Option<&str>,
    values: &mut Vec<(String, String)>,
) -> AppResult<()> {
    let provider_names: HashSet<_> = fields
        .iter()
        .filter(|field| field.options_provider.is_some())
        .map(|field| field.environment_variable.as_str())
        .collect();
    if provider_names.is_empty() {
        return Ok(());
    }
    let current_tenant = current_tenant
        .and_then(|id| id.parse::<uuid::Uuid>().ok())
        .filter(|id| !id.is_nil());
    let mut tenant_changes = values.iter().filter(|(name, _)| name == "AZURE_TENANT_ID");
    if let Some((_, new_tenant)) = tenant_changes.next() {
        if tenant_changes.next().is_some() {
            return Err(AppError::Invalid(
                "Specify the environment tenant once.".into(),
            ));
        }
        let tenant = new_tenant
            .parse::<uuid::Uuid>()
            .ok()
            .filter(|id| !id.is_nil())
            .ok_or_else(|| AppError::Invalid("Enter a valid environment tenant ID.".into()))?;
        if current_tenant != Some(tenant) {
            // Use the same azd environment write for the target and its dependent choices.
            values.retain(|(name, _)| !provider_names.contains(name.as_str()));
            let mut provider_names: Vec<_> = provider_names.into_iter().collect();
            provider_names.sort_unstable();
            values.extend(
                provider_names
                    .into_iter()
                    .map(|name| (name.into(), String::new())),
            );
            return Ok(());
        }
    }
    let writes_selections = values
        .iter()
        .any(|(name, value)| !value.is_empty() && provider_names.contains(name.as_str()));
    let expected_tenant = expected_tenant.and_then(|id| id.parse::<uuid::Uuid>().ok());
    if writes_selections && (current_tenant.is_none() || current_tenant != expected_tenant) {
        return Err(AppError::Invalid(
            "Reload the environment and confirm its tenant before saving option selections.".into(),
        ));
    }
    Ok(())
}

#[tauri::command]
async fn set_project_environment_values(
    state: State<'_, AppState>,
    project_path: String,
    environment: String,
    values: Vec<ProjectEnvironmentValueInput>,
    expected_options_tenant_id: Option<String>,
) -> AppResult<()> {
    save_environment(
        &state,
        project_path,
        environment,
        values,
        expected_options_tenant_id,
        azd::environment_set_values,
    )
    .await
}

// Use the same intent boundary for an offline writer and the azd adapter.
async fn save_environment(
    state: &AppState,
    project_path: String,
    environment: String,
    values: Vec<ProjectEnvironmentValueInput>,
    expected_options_tenant_id: Option<String>,
    write: impl AsyncFnOnce(&Path, &str, &[(String, String)]) -> AppResult<()>,
) -> AppResult<()> {
    let _environment_lock = state.lock_environment_for_write().await;
    let _environment_change = state.operations.begin_environment_change()?;
    let canonical = std::fs::canonicalize(project_path)?;
    if !canonical.join("azure.yaml").is_file() {
        return Err(AppError::Invalid(format!(
            "{} does not contain azure.yaml.",
            canonical.display()
        )));
    }
    let mut values = values
        .into_iter()
        .map(|value| (value.name, value.value))
        .collect::<Vec<_>>();
    if let Some(project) = state
        .database
        .project_by_path(&canonical.display().to_string())?
    {
        let fields = template_configuration_fields(state, &project)?;
        if fields.iter().any(|field| field.options_provider.is_some()) {
            deployment::validate_environment_name(&environment)?;
            let tenant = read_target_values(&canonical, &environment).tenant_id;
            bind_tenant_option_selections(
                &fields,
                tenant.as_deref(),
                expected_options_tenant_id.as_deref(),
                &mut values,
            )?;
        }
    }
    // A GUI edit is a new intent boundary even if the user later restores the
    // previous values. Never revive a native grant across an A -> B -> A edit.
    state.graph_sessions.invalidate();
    state.execution_approvals.clear()?;
    state
        .database
        .note_project_environment_edit(&canonical.display().to_string())?;
    write(&canonical, &environment, &values).await
}

#[tauri::command]
fn get_operation_history(
    state: State<'_, AppState>,
    project_path: String,
    environment: Option<String>,
) -> AppResult<Vec<OperationEvent>> {
    let canonical = std::fs::canonicalize(project_path)?;
    state
        .database
        .operation_history_for_environment(&canonical.display().to_string(), environment.as_deref())
}

fn sanitized_draft(
    mut values: serde_json::Value,
    allowed_keys: &HashSet<String>,
    sensitive_keys: &HashSet<String>,
) -> AppResult<serde_json::Value> {
    let object = values
        .as_object_mut()
        .ok_or_else(|| AppError::Invalid("Wizard draft must be an object.".into()))?;
    object.retain(|key, value| {
        let key = key.to_ascii_lowercase();
        !value.is_null()
            && allowed_keys.contains(&key)
            && !sensitive_keys.contains(&key)
            && !["secret", "password", "token", "webhook", "credential"]
                .iter()
                .any(|marker| key.contains(marker))
    });
    if object.values().any(|value| {
        !(value.is_string()
            || value.is_boolean()
            || value
                .as_array()
                .is_some_and(|values| values.iter().all(serde_json::Value::is_string)))
    }) {
        return Err(AppError::Invalid(
            "Wizard draft values must be strings, booleans, or string arrays.".into(),
        ));
    }
    Ok(values)
}

fn draft_keys(
    state: &AppState,
    template_id: &str,
) -> AppResult<(HashSet<String>, HashSet<String>)> {
    let mut allowed_keys = [
        "sourceMode",
        "projectPath",
        "sourcePath",
        "environmentName",
        "subscriptionId",
        "location",
        "tenantId",
        "resourceGroup",
    ]
    .into_iter()
    .map(str::to_ascii_lowercase)
    .collect::<HashSet<_>>();
    let mut sensitive_keys = HashSet::new();
    let mut manifests = Vec::new();
    if let Ok(entry) = catalog::entry_by_id(template_id) {
        manifests.extend(entry.manifest);
    }
    manifests.extend(
        state
            .database
            .accepted_catalogs()?
            .into_iter()
            .flat_map(|catalog| catalog.entries)
            .filter(|entry| entry.id == template_id)
            .filter_map(|entry| entry.manifest),
    );
    manifests.extend(
        state
            .inspected_manifests
            .lock()
            .map_err(|_| AppError::Invalid("Template inspection cache is unavailable.".into()))?
            .get(template_id)
            .cloned(),
    );
    for field in manifests
        .into_iter()
        .flat_map(|manifest| manifest.configuration.groups)
        .flat_map(|group| group.fields)
    {
        let field_id = field.id.to_ascii_lowercase();
        allowed_keys.insert(field_id.clone());
        if field.sensitive || matches!(field.field_type.as_str(), "secret" | "acknowledgement") {
            sensitive_keys.insert(field_id);
        }
    }
    Ok((allowed_keys, sensitive_keys))
}

fn draft_storage_key(template_id: &str, identity: &CatalogEntry) -> AppResult<String> {
    if template_id.len() > 128 {
        return Err(AppError::Invalid("Template ID is too long.".into()));
    }
    if identity.id != template_id {
        return Err(AppError::Invalid(
            "Draft identity does not match the template ID.".into(),
        ));
    }
    if serde_json::to_vec(identity)?.len() > MAX_DRAFT_IDENTITY_BYTES {
        return Err(AppError::Invalid("Draft identity is too large.".into()));
    }
    let snapshot = ProjectTemplateSnapshot::new(identity.clone())?;
    Ok(format!("v2:{template_id}:{}", snapshot.digest))
}

#[tauri::command]
fn save_wizard_draft(
    state: State<'_, AppState>,
    template_id: String,
    identity: CatalogEntry,
    values: serde_json::Value,
) -> AppResult<()> {
    let storage_key = draft_storage_key(&template_id, &identity)?;
    let (allowed_keys, sensitive_keys) = draft_keys(state.inner(), &template_id)?;
    state.database.save_draft(
        &storage_key,
        &sanitized_draft(values, &allowed_keys, &sensitive_keys)?,
    )
}

#[tauri::command]
fn load_wizard_draft(
    state: State<'_, AppState>,
    template_id: String,
    identity: CatalogEntry,
) -> AppResult<Option<serde_json::Value>> {
    let storage_key = draft_storage_key(&template_id, &identity)?;
    let Some(values) = state.database.load_draft(&storage_key)? else {
        return Ok(None);
    };
    let (allowed_keys, sensitive_keys) = draft_keys(state.inner(), &template_id)?;
    let sanitized = sanitized_draft(values.clone(), &allowed_keys, &sensitive_keys)?;
    if sanitized != values {
        state.database.save_draft(&storage_key, &sanitized)?;
    }
    Ok(Some(sanitized))
}

pub fn run() {
    tauri::Builder::default()
        .manage(component_updates::Cache::default())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let app_data = app.path().app_data_dir()?;
            std::fs::create_dir_all(&app_data)?;
            let database = Database::open(&app_data.join("azd-gui.sqlite"))
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            let template_cache = app_data.join("cache").join("templates");
            std::fs::create_dir_all(&template_cache)?;
            app.manage(AppState {
                database: Arc::new(database),
                operations: OperationManager::default(),
                environment_writes: AsyncMutex::new(()),
                application_reviews: Default::default(),
                template_cache,
                inspected_manifests: Mutex::new(HashMap::new()),
                reviewed_contracts: Mutex::new(HashMap::new()),
                catalog_reviews: CatalogReviews::default(),
                execution_approvals: execution_approval::ExecutionApprovals::default(),
                tool_install_approvals: tools::ToolInstallApprovals::default(),
                graph_sessions: crate::graph_session::GraphSessions::default(),
                option_views: Default::default(),
                pilot_upgrade: Default::default(),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            bootstrap,
            list_projects,
            get_project_template,
            refresh_project_template,
            inspect_local_template,
            inspect_github_template,
            check_tools,
            check_template_prerequisites,
            preview_tool_install,
            request_tool_install_approval,
            install_tool,
            check_connections,
            list_visible_profiles,
            discover_azure_scope,
            list_log_analytics_workspaces,
            search_security_groups,
            run_permission_checks,
            start_login,
            start_azd_operation,
            start_project_verification,
            get_project_verification_target,
            application_ownership::get_project_application_review_context,
            application_ownership::select_project_application_deployment,
            application_ownership::verify_project_application_ownership,
            application_ownership::confirm_project_application_review,
            application_ownership::adopt_project_application_ownership,
            application_ownership::has_pending_application_checkpoint,
            application_ownership::inspect_pending_application_checkpoint,
            application_ownership::resolve_pending_application_checkpoint,
            application_ownership::get_project_application_ownership_receipt,
            application_ownership::inspect_project_application_ownership_receipt,
            cancel_operation,
            open_external_terminal,
            get_external_terminal_handoff,
            preview_external_catalog,
            save_catalog_source,
            remove_catalog_source,
            reviewed_contract_digest,
            get_effective_requirements,
            get_optional_feature_advisory,
            request_graph_session,
            dispose_graph_session,
            pim_pilot::register_pim_pilot,
            pim_pilot::load_pim_pilot,
            pim_pilot::save_pim_pilot_draft,
            pim_pilot::inspect_pim_pilot,
            pim_pilot::select_pim_environment,
            pim_pilot::review_pim_pilot,
            pim_pilot::connect_pim_pilot,
            pim_pilot::run_pim_pilot,
            review_pim_plan,
            refresh_pim_roles,
            cached_pim_roles,
            acknowledgement_provider_view,
            refresh_option_provider,
            cancel_pim_plan,
            request_pim_plan_session,
            run_pim_plan,
            get_pim_plan_evidence,
            check_requirement_prerequisites,
            check_requirement_permissions,
            prepare_deployment,
            request_execution_approval,
            get_project_state,
            get_project_validation_report,
            get_project_deployment_receipt,
            get_project_component_provenance,
            get_template_component_provenance,
            component_updates::check_component_updates,
            solution_updates::check_solution_update,
            solution_updates::pilot::preview_pilot_upgrade,
            solution_updates::pilot::apply_pilot_upgrade,
            solution_updates::pilot::discard_pilot_upgrade,
            get_project_report_artifacts,
            list_project_environments,
            create_project_environment,
            select_project_environment,
            get_project_environment_values,
            set_project_environment_values,
            get_operation_history,
            save_wizard_draft,
            load_wizard_draft,
            save_app_settings,
            clear_local_app_data
        ])
        .run(tauri::generate_context!())
        .expect("error while running Azure Deployment Studio");
}

#[cfg(test)]
mod component_project_tests {
    use super::{registered_component_root, Database, ProjectSummary};

    #[test]
    fn matches_only_a_registered_path_without_resolving_the_filesystem() {
        let directory = tempfile::tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        let path = directory.path().join("not-created").display().to_string();
        database
            .upsert_project(&ProjectSummary {
                id: "component-project".into(),
                name: "Component project".into(),
                path: path.clone(),
                environment: None,
                template_id: None,
                revision: None,
                last_operation: None,
                state: "ready".into(),
            })
            .unwrap();
        assert_eq!(
            registered_component_root(&database, &path).unwrap(),
            std::path::PathBuf::from(&path)
        );
        assert!(registered_component_root(&database, &format!("{path}/../not-created")).is_err());
        assert!(registered_component_root(&database, r"\\example.invalid\share\project").is_err());
        assert!(!std::path::Path::new(&path).exists());
    }
}

#[cfg(test)]
mod environment_value_tests {
    use super::dotenv_keys;
    use std::io::Write;

    #[test]
    fn saved_dynamic_select_and_multiselect_receive_only_a_validated_tenant() {
        let manifest: super::TemplateManifest = serde_json::from_str(include_str!(
            "../../src/lib/fixtures/synthetic-options-v1.2.json"
        ))
        .unwrap();
        let root = tempfile::tempdir().unwrap();
        let environment = root.path().join(".azure/dev");
        std::fs::create_dir_all(&environment).unwrap();
        let dotenv = environment.join(".env");
        let tenant = "f1000000-0000-4000-8000-000000000001";
        std::fs::write(
            &dotenv,
            format!(
                "AZURE_TENANT_ID={}\nUNDECLARED=private\n",
                tenant.to_uppercase()
            ),
        )
        .unwrap();
        for field in &manifest.configuration.groups[0].fields {
            let row =
                super::saved_configuration_tenant(std::slice::from_ref(field), root.path(), "dev")
                    .unwrap();
            assert_eq!(row.name, "AZURE_TENANT_ID");
            assert_eq!(row.value.as_deref(), Some(tenant));
            assert!(row.is_set && row.declared && !row.sensitive);
        }
        for invalid in ["invalid", "00000000-0000-0000-0000-000000000000"] {
            std::fs::write(&dotenv, format!("AZURE_TENANT_ID={invalid}\n")).unwrap();
            let row = super::saved_configuration_tenant(
                &manifest.configuration.groups[0].fields,
                root.path(),
                "dev",
            )
            .unwrap();
            assert!(!row.is_set && row.value.is_none());
        }
        assert!(super::saved_configuration_tenant(&[], root.path(), "dev").is_none());
    }

    #[test]
    fn changing_saved_tenant_resets_provider_values_in_the_same_write() {
        let manifest: super::TemplateManifest = serde_json::from_str(include_str!(
            "../../src/lib/fixtures/synthetic-options-v1.2.json"
        ))
        .unwrap();
        let fields = &manifest.configuration.groups[0].fields;
        let current = "f1000000-0000-4000-8000-000000000001";
        let other = "f1000000-0000-4000-8000-000000000002";
        let mut same = vec![("AZURE_TENANT_ID".into(), current.to_uppercase())];
        super::bind_tenant_option_selections(fields, Some(current), None, &mut same).unwrap();
        assert_eq!(same.len(), 1);

        let mut changed = vec![
            ("AZURE_TENANT_ID".into(), other.into()),
            ("FIXTURE_ROLE_IDS".into(), "old-selection".into()),
            ("AZURE_LOCATION".into(), "westus".into()),
        ];
        super::bind_tenant_option_selections(fields, Some(current), None, &mut changed).unwrap();
        assert_eq!(
            changed,
            vec![
                ("AZURE_TENANT_ID".into(), other.into()),
                ("AZURE_LOCATION".into(), "westus".into()),
                ("FIXTURE_PRIMARY_ROLE_ID".into(), String::new()),
                ("FIXTURE_ROLE_IDS".into(), String::new()),
            ]
        );
        let mut invalid = vec![("AZURE_TENANT_ID".into(), "invalid".into())];
        assert!(
            super::bind_tenant_option_selections(fields, Some(current), None, &mut invalid)
                .is_err()
        );
        let mut ordinary = invalid;
        super::bind_tenant_option_selections(&[], Some(current), None, &mut ordinary).unwrap();
        assert_eq!(ordinary.len(), 1);

        let mut selection = vec![("FIXTURE_ROLE_IDS".into(), "old-selection".into())];
        assert!(super::bind_tenant_option_selections(
            fields,
            Some(other),
            Some(current),
            &mut selection
        )
        .is_err());
        assert!(
            super::bind_tenant_option_selections(fields, Some(other), None, &mut selection)
                .is_err()
        );
        super::bind_tenant_option_selections(fields, Some(current), Some(current), &mut selection)
            .unwrap();
        assert_eq!(selection[0].1, "old-selection");
        selection[0].1.clear();
        super::bind_tenant_option_selections(fields, Some(other), None, &mut selection).unwrap();
    }

    #[test]
    fn reads_only_dotenv_key_names() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        writeln!(file, "# comment\nexport FIRST=value\nSECOND=secret-value\n").unwrap();
        let keys = dotenv_keys(file.path()).unwrap();
        assert_eq!(keys.len(), 2);
        assert!(keys.contains("FIRST"));
        assert!(keys.contains("SECOND"));
    }
}

#[cfg(test)]
mod catalog_review_tests {
    use super::{catalog, reviewed_contract_snapshot, CatalogReviews, ProjectTemplateSnapshot};

    fn external_catalog() -> crate::models::Catalog {
        let mut catalog = catalog::bundled_catalog().unwrap();
        catalog.id = "review-test".into();
        catalog.title = "Review test".into();
        for entry in &mut catalog.entries {
            entry.id = format!("external-review-test.{}", entry.id);
            use sha2::{Digest, Sha256};
            entry.manifest_sha256 = Some(hex::encode(Sha256::digest(
                serde_json::to_vec(entry.manifest.as_ref().unwrap()).unwrap(),
            )));
            entry.source = Some("external".into());
            entry.trusted = false;
        }
        catalog
    }

    #[test]
    fn accepts_only_the_backend_preview_for_the_same_source_once() {
        let reviews = CatalogReviews::default();
        let source = "https://example.com/azd-gui.catalog.json";
        let preview = reviews.register(source.into(), external_catalog()).unwrap();

        assert!(reviews
            .accept(&preview.review_token, "https://example.com/changed.json")
            .is_err());
        let preview = reviews.register(source.into(), external_catalog()).unwrap();
        let accepted = reviews.accept(&preview.review_token, source).unwrap();
        assert_eq!(accepted.id, preview.catalog.id);
        assert!(reviews.accept(&preview.review_token, source).is_err());
    }

    #[test]
    fn reviewed_external_display_state_keeps_the_persisted_contract_digest() {
        let mut catalog = external_catalog();
        let mut persisted = catalog.entries.remove(0);
        let expected = ProjectTemplateSnapshot::new(persisted.clone())
            .unwrap()
            .digest;
        persisted.trusted = true;

        assert_eq!(
            reviewed_contract_snapshot(persisted).unwrap().digest,
            expected
        );
    }
}

#[cfg(test)]
mod interactive_lifecycle_tests {
    use super::{
        catalog, ensure_project_lifecycle_route, ensure_registered_project_lifecycle_contract,
        lifecycle_execution_target, operation_evidence_context,
        validate_registered_project_approval, Database, ExecutionApprovalRequest, ExecutionTarget,
        ProjectSummary, ProjectTemplateSnapshot,
    };
    use crate::{application_ownership::review_profile, execution_approval::ExecutionApprovals};
    use tempfile::tempdir;

    #[test]
    fn shipping_application_review_profile_admits_no_generic_lifecycle_actions() {
        let entry = catalog::entry_by_id(review_profile::PRODUCTION_PROFILE).unwrap();
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        assert!(review_profile::requires_review(&snapshot));
        for action in ["preview", "provision", "deploy", "up", "down"] {
            assert!(ensure_project_lifecycle_route(action, &snapshot).is_err());
        }
        assert!(ensure_project_lifecycle_route("refresh", &snapshot).is_ok());
    }

    #[test]
    fn registered_project_without_saved_contract_blocks_all_native_lifecycle_actions() {
        for action in ["preview", "up", "provision", "deploy", "down"] {
            assert!(ensure_registered_project_lifecycle_contract(action, None).is_err());
        }
        assert!(ensure_registered_project_lifecycle_contract("refresh", None).is_ok());
        let snapshot =
            ProjectTemplateSnapshot::new(catalog::entry_by_id("myworkid").unwrap()).unwrap();
        assert!(ensure_registered_project_lifecycle_contract("up", Some(&snapshot)).is_ok());
        assert!(ensure_project_lifecycle_route("refresh", &snapshot).is_ok());
    }

    #[test]
    fn registered_project_approval_requires_the_current_saved_contract_digest() {
        let directory = tempdir().unwrap();
        std::fs::write(directory.path().join("azure.yaml"), "name: sample").unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        let entry = catalog::entry_by_id("myworkid").unwrap();
        let project = ProjectSummary {
            id: "sample-dev".into(),
            name: "sample".into(),
            path: directory.path().display().to_string(),
            environment: Some("dev".into()),
            template_id: Some(entry.id.clone()),
            revision: Some(entry.commit.clone()),
            last_operation: None,
            state: "ready".into(),
        };
        database.upsert_project(&project).unwrap();
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        database.save_project_template(&project, &snapshot).unwrap();
        let request = ExecutionApprovalRequest {
            requirements: None,
            action: "preview".into(),
            project_path: project.path.clone(),
            environment: "dev".into(),
            template_id: project.template_id.clone().unwrap(),
            revision: project.revision.clone(),
            snapshot_digest: Some(snapshot.digest.clone()),
            source_binding: None,
            acknowledgement_proofs: Vec::new(),
            acknowledgement_values: Default::default(),
            target: Some(ExecutionTarget {
                tenant_id: Some("11111111-1111-1111-1111-111111111111".into()),
                subscription_id: Some("22222222-2222-2222-2222-222222222222".into()),
                location: Some("westus2".into()),
                resource_group: None,
            }),
        };
        assert!(validate_registered_project_approval(&database, request.clone()).is_ok());
        let mut stale = request;
        stale.snapshot_digest = Some("a".repeat(64));
        assert!(validate_registered_project_approval(&database, stale).is_err());
    }

    #[test]
    fn operation_evidence_uses_the_approved_environment_not_the_saved_selection() {
        let directory = tempdir().unwrap();
        for (environment, subscription) in [
            ("dev", "11111111-1111-1111-1111-111111111111"),
            ("staging", "22222222-2222-2222-2222-222222222222"),
        ] {
            let environment_dir = directory.path().join(".azure").join(environment);
            std::fs::create_dir_all(&environment_dir).unwrap();
            std::fs::write(
                environment_dir.join(".env"),
                format!("AZURE_SUBSCRIPTION_ID={subscription}\n"),
            )
            .unwrap();
        }
        let entry = catalog::entry_by_id("myworkid").unwrap();
        let snapshot = ProjectTemplateSnapshot::new(entry.clone()).unwrap();
        let project = ProjectSummary {
            id: "sample-dev".into(),
            name: "sample".into(),
            path: directory.path().display().to_string(),
            environment: Some("dev".into()),
            template_id: Some(entry.id),
            revision: Some(entry.commit),
            last_operation: None,
            state: "ready".into(),
        };

        let context = operation_evidence_context(&project, &snapshot, "staging");

        assert_eq!(context.environment, "staging");
        assert_eq!(
            context.subscription_id.as_deref(),
            Some("22222222-2222-2222-2222-222222222222")
        );
    }

    #[test]
    fn lifecycle_approval_target_tracks_saved_environment_changes() {
        let directory = tempdir().unwrap();
        std::fs::write(directory.path().join("azure.yaml"), "name: sample").unwrap();
        let environment = directory.path().join(".azure/dev");
        std::fs::create_dir_all(&environment).unwrap();
        let dotenv = environment.join(".env");
        std::fs::write(
            &dotenv,
            "AZD_GUI_AZURE_CLOUD=AzureCloud\nAZURE_TENANT_ID=11111111-1111-1111-1111-111111111111\nAZURE_SUBSCRIPTION_ID=22222222-2222-2222-2222-222222222222\nAZURE_LOCATION=westus2\nAZURE_RESOURCE_GROUP=rg-original\n",
        ).unwrap();
        let original = lifecycle_execution_target(directory.path(), "dev").unwrap();
        assert_eq!(original.resource_group.as_deref(), Some("rg-original"));
        let approvals = ExecutionApprovals::default();
        let request = ExecutionApprovalRequest {
            requirements: None,
            action: "down".into(),
            project_path: directory.path().display().to_string(),
            environment: "dev".into(),
            template_id: "sample".into(),
            revision: None,
            snapshot_digest: None,
            source_binding: None,
            acknowledgement_proofs: Vec::new(),
            acknowledgement_values: Default::default(),
            target: Some(original.clone()),
        };
        let grant = approvals.issue(request.clone()).unwrap();

        std::fs::write(
            &dotenv,
            "AZD_GUI_AZURE_CLOUD=AzureCloud\nAZURE_TENANT_ID=11111111-1111-1111-1111-111111111111\nAZURE_SUBSCRIPTION_ID=33333333-3333-3333-3333-333333333333\nAZURE_LOCATION=eastus2\nAZURE_RESOURCE_GROUP=rg-other\n",
        ).unwrap();
        let changed = lifecycle_execution_target(directory.path(), "dev").unwrap();
        assert_ne!(original, changed);
        assert_eq!(
            changed.subscription_id.as_deref(),
            Some("33333333-3333-3333-3333-333333333333")
        );
        let mut retargeted = request;
        retargeted.target = Some(changed);
        assert!(approvals.consume(&grant.token, retargeted).is_err());

        std::fs::write(&dotenv, "AZURE_LOCATION=westus2\n").unwrap();
        assert!(lifecycle_execution_target(directory.path(), "dev").is_err());
    }

    #[test]
    fn saved_interactive_contract_requires_terminal_for_all_template_actions() {
        let mut entry = catalog::entry_by_id("myworkid").unwrap();
        entry
            .manifest
            .as_mut()
            .unwrap()
            .requires_interactive_terminal = true;
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        for action in ["preview", "up", "provision", "deploy", "down"] {
            assert!(ensure_project_lifecycle_route(action, &snapshot).is_err());
        }
        assert!(ensure_project_lifecycle_route("refresh", &snapshot).is_ok());
    }

    #[test]
    fn noninteractive_contract_keeps_output_panel_route() {
        let mut entry = catalog::entry_by_id("myworkid").unwrap();
        entry
            .manifest
            .as_mut()
            .unwrap()
            .requires_interactive_terminal = false;
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        for action in ["preview", "up", "provision", "deploy", "down", "refresh"] {
            assert!(ensure_project_lifecycle_route(action, &snapshot).is_ok());
        }
    }
}

#[cfg(test)]
mod draft_tests {
    use super::{
        catalog, draft_keys, draft_storage_key, sanitized_draft, AppState, CatalogReviews,
        Database, OperationManager, MAX_DRAFT_IDENTITY_BYTES,
    };
    use crate::models::CatalogEntry;
    use std::{
        collections::{HashMap, HashSet},
        sync::{Arc, Mutex},
    };
    use tempfile::tempdir;

    fn keys(values: &[&str]) -> HashSet<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    fn draft_identity() -> CatalogEntry {
        catalog::entry_by_id("myworkid").unwrap()
    }

    #[test]
    fn draft_storage_keys_bind_the_complete_template_identity() {
        let identity = draft_identity();
        let key = draft_storage_key(&identity.id, &identity).unwrap();
        assert_eq!(key, draft_storage_key(&identity.id, &identity).unwrap());
        assert!(key.starts_with(&format!("v2:{}:", identity.id)));

        let mut changed_revision = identity.clone();
        changed_revision.commit = "different-revision".into();
        assert_ne!(
            key,
            draft_storage_key(&identity.id, &changed_revision).unwrap()
        );

        let mut changed_repository = identity.clone();
        changed_repository.repository = "https://example.invalid/other-template".into();
        assert_ne!(
            key,
            draft_storage_key(&identity.id, &changed_repository).unwrap()
        );

        let mut changed_subdirectory = identity.clone();
        changed_subdirectory.subdirectory = Some("other-subdirectory".into());
        assert_ne!(
            key,
            draft_storage_key(&identity.id, &changed_subdirectory).unwrap()
        );

        let mut changed_manifest = identity.clone();
        let manifest = changed_manifest.manifest.as_mut().unwrap();
        manifest.requires_interactive_terminal = !manifest.requires_interactive_terminal;
        assert_ne!(
            key,
            draft_storage_key(&identity.id, &changed_manifest).unwrap()
        );
    }

    #[test]
    fn draft_storage_key_rejects_mismatched_or_oversized_identity() {
        let identity = draft_identity();
        assert!(draft_storage_key("different-template", &identity).is_err());

        let mut oversized = identity.clone();
        oversized.summary = "x".repeat(MAX_DRAFT_IDENTITY_BYTES + 1);
        assert!(draft_storage_key(&oversized.id, &oversized).is_err());
    }

    #[test]
    fn legacy_template_id_drafts_are_safe_misses_without_deletion() {
        let directory = tempdir().unwrap();
        let database = Database::open(&directory.path().join("state.sqlite")).unwrap();
        let identity = draft_identity();
        let legacy = serde_json::json!({"location": "westus2"});
        database.save_draft(&identity.id, &legacy).unwrap();

        let storage_key = draft_storage_key(&identity.id, &identity).unwrap();
        assert_ne!(storage_key, identity.id);
        assert!(database.load_draft(&storage_key).unwrap().is_none());
        assert_eq!(database.load_draft(&identity.id).unwrap(), Some(legacy));
    }

    #[test]
    fn removes_manifest_secrets_even_when_the_name_is_neutral() {
        let draft = serde_json::json!({
            "apiKey": "do-not-store",
            "location": "westus2",
            "unexpected": "do-not-store-either"
        });

        let sanitized =
            sanitized_draft(draft, &keys(&["apikey", "location"]), &keys(&["apikey"])).unwrap();

        assert_eq!(sanitized, serde_json::json!({"location": "westus2"}));
    }

    #[test]
    fn optional_null_defaults_do_not_prevent_saving_other_draft_values() {
        let sanitized = sanitized_draft(
            serde_json::json!({
                "projectPath": "C:\\Deployments\\draft-only",
                "customDomains": null,
                "managedCertificate": false
            }),
            &keys(&["projectpath", "customdomains", "managedcertificate"]),
            &HashSet::new(),
        )
        .unwrap();

        assert_eq!(
            sanitized,
            serde_json::json!({
                "projectPath": "C:\\Deployments\\draft-only",
                "managedCertificate": false
            })
        );
    }

    #[test]
    fn rejects_values_outside_the_typed_wizard_contract() {
        let error = sanitized_draft(
            serde_json::json!({"location": {"token": "nested-secret"}}),
            &keys(&["location"]),
            &HashSet::new(),
        )
        .unwrap_err();

        assert!(error
            .to_string()
            .contains("strings, booleans, or string arrays"));
    }

    #[test]
    fn resolves_sensitive_fields_from_bundled_and_inspected_manifests() {
        let directory = tempdir().unwrap();
        let state = AppState {
            database: Arc::new(Database::open(&directory.path().join("state.sqlite")).unwrap()),
            operations: OperationManager::default(),
            environment_writes: tokio::sync::Mutex::new(()),
            application_reviews: Default::default(),
            template_cache: directory.path().join("cache"),
            inspected_manifests: Mutex::new(HashMap::new()),
            reviewed_contracts: Mutex::new(HashMap::new()),
            catalog_reviews: CatalogReviews::default(),
            execution_approvals: crate::execution_approval::ExecutionApprovals::default(),
            tool_install_approvals: crate::tools::ToolInstallApprovals::default(),
            graph_sessions: crate::graph_session::GraphSessions::default(),
            option_views: Default::default(),
            pilot_upgrade: Default::default(),
        };

        let (allowed, sensitive) = draft_keys(&state, "entra-health-monitoring").unwrap();
        assert!(allowed.contains("teamschannellink"));
        assert!(!sensitive.contains("teamschannellink"));

        let manifest = catalog::entry_by_id("entra-health-monitoring")
            .unwrap()
            .manifest
            .unwrap();
        state
            .inspected_manifests
            .lock()
            .unwrap()
            .insert("local-template".into(), manifest);
        let (allowed, sensitive) = draft_keys(&state, "local-template").unwrap();
        assert!(allowed.contains("teamschannellink"));
        assert!(!sensitive.contains("teamschannellink"));
    }
}

#[cfg(test)]
mod acknowledgement_caller_tests {
    use super::*;
    use crate::acknowledgements::tests::{fixture_manifest, fixture_value, proof, values, TENANT};
    use serde_json::json;

    fn fixture() -> (
        tempfile::TempDir,
        AppState,
        ProjectTemplateSnapshot,
        ExecutionApprovalRequest,
    ) {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(
            root.path().join("azure.yaml"),
            "name: acknowledgement-test\n",
        )
        .unwrap();
        write_environment(root.path(), "all", "true");
        let state = AppState {
            database: Arc::new(Database::open(&root.path().join("state.sqlite")).unwrap()),
            operations: OperationManager::default(),
            environment_writes: AsyncMutex::new(()),
            application_reviews: Default::default(),
            template_cache: root.path().join("cache"),
            inspected_manifests: Mutex::new(HashMap::new()),
            reviewed_contracts: Mutex::new(HashMap::new()),
            catalog_reviews: CatalogReviews::default(),
            execution_approvals: execution_approval::ExecutionApprovals::default(),
            tool_install_approvals: tools::ToolInstallApprovals::default(),
            graph_sessions: crate::graph_session::GraphSessions::default(),
            option_views: Default::default(),
            pilot_upgrade: Default::default(),
        };
        let mut entry = catalog::entry_by_id("myworkid").unwrap();
        entry.manifest = Some(fixture_manifest());
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        let project = ProjectSummary {
            id: "ack-test".into(),
            name: "Acknowledgement test".into(),
            path: root.path().display().to_string(),
            environment: Some("dev".into()),
            template_id: Some(snapshot.entry.id.clone()),
            revision: Some(snapshot.entry.commit.clone()),
            last_operation: None,
            state: "ready".into(),
        };
        state.database.upsert_project(&project).unwrap();
        state
            .database
            .save_project_template(&project, &snapshot)
            .unwrap();
        state
            .reviewed_contracts
            .lock()
            .unwrap()
            .insert(snapshot.digest.clone(), snapshot.clone());
        let request = ExecutionApprovalRequest {
            requirements: None,
            action: "preview".into(),
            project_path: project.path,
            environment: "dev".into(),
            template_id: snapshot.entry.id.clone(),
            revision: project.revision,
            snapshot_digest: Some(snapshot.digest.clone()),
            source_binding: None,
            target: Some(lifecycle_execution_target(root.path(), "dev").unwrap()),
            acknowledgement_proofs: vec![proof()],
            acknowledgement_values: values(),
        };
        (root, state, snapshot, request)
    }

    fn write_environment(path: &Path, mode: &str, enabled: &str) {
        let environment = path.join(".azure/dev");
        std::fs::create_dir_all(&environment).unwrap();
        std::fs::write(environment.join(".env"), format!("AZURE_TENANT_ID={TENANT}\nAZURE_SUBSCRIPTION_ID=22222222-2222-2222-2222-222222222222\nAZURE_LOCATION=westus2\nMODE={mode}\nENABLED={enabled}\nCONFIRM_ALL=true\n")).unwrap();
    }

    #[test]
    fn preparation_approval_independently_requires_proof_and_binds_submitted_values() {
        let (_root, state, _snapshot, mut request) = fixture();
        request.action = "prepare".into();
        let mut missing = request.clone();
        missing.acknowledgement_proofs.clear();
        assert!(prepare_approval_acknowledgements(&state, &mut missing).is_err());
        prepare_approval_acknowledgements(&state, &mut request).unwrap();
        let grant = state.execution_approvals.issue(request.clone()).unwrap();
        let mut changed = request.clone();
        changed
            .acknowledgement_values
            .insert("MODE".into(), json!("limited"));
        prepare_approval_acknowledgements(&state, &mut changed).unwrap();
        assert!(state
            .execution_approvals
            .consume(&grant.token, changed)
            .is_err());
        let grant = state.execution_approvals.issue(request.clone()).unwrap();
        state
            .execution_approvals
            .consume(&grant.token, request.clone())
            .unwrap();
        assert!(state
            .execution_approvals
            .consume(&grant.token, request)
            .is_err());
    }

    #[test]
    fn lifecycle_approval_reads_saved_values_and_saved_true_alone_never_approves() {
        let (root, state, snapshot, mut request) = fixture();
        request.acknowledgement_proofs.clear();
        request
            .acknowledgement_values
            .insert("MODE".into(), json!("limited"));
        assert!(lifecycle_approval_acknowledgements(&state, &mut request).is_err());
        request.acknowledgement_proofs = vec![proof()];
        lifecycle_approval_acknowledgements(&state, &mut request).unwrap();
        assert_eq!(request.acknowledgement_values, values());
        let grant = state.execution_approvals.issue(request.clone()).unwrap();
        write_environment(root.path(), "limited", "true");
        let mut expected = request.clone();
        expected.acknowledgement_values = acknowledgements::saved_binding_values(
            snapshot.entry.manifest.as_ref().unwrap(),
            root.path(),
            "dev",
        )
        .unwrap();
        expected.acknowledgement_proofs.clear();
        assert!(state
            .execution_approvals
            .consume_lifecycle(
                &grant.token,
                expected,
                snapshot.entry.manifest.as_ref(),
                None
            )
            .is_err());
    }

    #[test]
    fn actual_lifecycle_consumption_rejects_forged_saved_true_without_proof_for_each_expansion_action(
    ) {
        let (_root, state, snapshot, request) = fixture();
        for action in ["preview", "up", "provision", "deploy"] {
            let mut forged = request.clone();
            forged.action = action.into();
            forged.acknowledgement_proofs.clear();
            // Even a mistakenly issued internal grant cannot bypass the actual
            // consumer used by start_azd_operation.
            let grant = state.execution_approvals.issue(forged.clone()).unwrap();
            assert!(
                state
                    .execution_approvals
                    .consume_lifecycle(&grant.token, forged, snapshot.entry.manifest.as_ref(), None)
                    .is_err(),
                "{action}"
            );
        }
    }

    #[test]
    fn lifecycle_consumption_rejects_stale_tenant_and_group_controller() {
        let (_root, state, snapshot, request) = fixture();
        for change in ["tenant", "group"] {
            let grant = state.execution_approvals.issue(request.clone()).unwrap();
            let mut changed = request.clone();
            if change == "tenant" {
                changed.target.as_mut().unwrap().tenant_id =
                    Some("33333333-3333-3333-3333-333333333333".into());
            } else {
                changed
                    .acknowledgement_values
                    .insert("ENABLED".into(), json!(false));
            }
            assert!(state
                .execution_approvals
                .consume_lifecycle(
                    &grant.token,
                    changed,
                    snapshot.entry.manifest.as_ref(),
                    None
                )
                .is_err());
        }
    }

    #[test]
    fn down_does_not_require_expansion_acknowledgement_and_gui_writes_invalidate_grants() {
        let (_root, state, snapshot, mut request) = fixture();
        request.action = "down".into();
        lifecycle_approval_acknowledgements(&state, &mut request).unwrap();
        assert!(request.acknowledgement_proofs.is_empty());
        assert!(request.acknowledgement_values.is_empty());
        let grant = state.execution_approvals.issue(request.clone()).unwrap();
        state
            .execution_approvals
            .consume_lifecycle(
                &grant.token,
                request.clone(),
                snapshot.entry.manifest.as_ref(),
                None,
            )
            .unwrap();
        let grant = state.execution_approvals.issue(request.clone()).unwrap();
        state.execution_approvals.clear().unwrap(); // Same invalidation used before GUI environment writes.
        assert!(state
            .execution_approvals
            .consume_lifecycle(
                &grant.token,
                request,
                snapshot.entry.manifest.as_ref(),
                None
            )
            .is_err());
    }

    #[test]
    fn hidden_false_and_omitted_preparation_acknowledgements_have_identical_binding() {
        let (_root, state, _snapshot, mut request) = fixture();
        request.action = "prepare".into();
        request.acknowledgement_proofs.clear();
        request
            .acknowledgement_values
            .insert("MODE".into(), json!("limited"));
        request
            .acknowledgement_values
            .insert("CONFIRM_ALL".into(), json!(false));
        prepare_approval_acknowledgements(&state, &mut request).unwrap();
        let grant = state.execution_approvals.issue(request.clone()).unwrap();
        request.acknowledgement_values.remove("CONFIRM_ALL");
        prepare_approval_acknowledgements(&state, &mut request).unwrap();
        state
            .execution_approvals
            .consume(&grant.token, request)
            .unwrap();
    }

    #[test]
    fn native_drafts_never_save_or_restore_acknowledgements() {
        let (_root, state, snapshot, _request) = fixture();
        state
            .inspected_manifests
            .lock()
            .unwrap()
            .insert(snapshot.entry.id.clone(), fixture_manifest());
        let (allowed, blocked) = draft_keys(&state, &snapshot.entry.id).unwrap();
        let cleaned = sanitized_draft(
            json!({"mode":"all","confirm":true,"acknowledgementProofs":[proof()]}),
            &allowed,
            &blocked,
        )
        .unwrap();
        assert_eq!(cleaned, json!({"mode":"all"}));
    }

    #[tokio::test]
    async fn actual_preparation_revalidates_resolved_manifest_before_azd_or_destination_creation() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("azure.yaml"), "name: acknowledgement-test\n").unwrap();
        std::fs::write(
            source.join("azd-gui.json"),
            serde_json::to_vec(&fixture_value()).unwrap(),
        )
        .unwrap();
        let inspected = catalog::inspect_local(source.to_str().unwrap()).unwrap();
        let snapshot = ProjectTemplateSnapshot::new(inspected.entry.clone()).unwrap();
        let destination = root.path().join("not-created");
        let request = PrepareDeploymentRequest {
            template_id: inspected.entry.id,
            source_mode: "localTemplate".into(),
            execution_approval_token: "cannot-bypass".into(),
            reviewed_contract_digest: snapshot.digest,
            source_path: Some(source.display().to_string()),
            source_revision: None,
            source_binding: inspected.source_binding,
            destination: destination.display().to_string(),
            environment: "dev".into(),
            tenant: Some(TENANT.into()),
            subscription: Some("22222222-2222-2222-2222-222222222222".into()),
            location: "westus2".into(),
            resource_group: None,
            environment_values: values(),
            acknowledgement_proofs: Vec::new(),
        };
        let database = Database::open(&root.path().join("state.sqlite")).unwrap();
        let error = deployment::prepare(request, &root.path().join("cache"), &database, None)
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("Confirm all users first"),
            "{error}"
        );
        assert!(!destination.exists());
        assert!(database
            .project_by_path(destination.to_str().unwrap())
            .unwrap()
            .is_none());
    }
    #[tokio::test]
    async fn actual_lifecycle_start_blocks_before_launcher_for_missing_or_stale_acknowledgement() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for action in ["preview", "up", "provision", "deploy"] {
            for scenario in ["missing", "false", "tenant", "controller", "group"] {
                let (root, state, _snapshot, mut request) = fixture();
                request.action = action.into();
                if scenario == "missing" {
                    request.acknowledgement_proofs.clear();
                }
                if scenario == "tenant" {
                    request.acknowledgement_proofs[0].tenant_id =
                        "33333333-3333-3333-3333-333333333333".into();
                }
                let grant = state.execution_approvals.issue(request.clone()).unwrap();
                match scenario {
                    "false" => {
                        let file = root.path().join(".azure/dev/.env");
                        let text = std::fs::read_to_string(&file)
                            .unwrap()
                            .replace("CONFIRM_ALL=true", "CONFIRM_ALL=false");
                        std::fs::write(file, text).unwrap();
                    }
                    "controller" => write_environment(root.path(), "limited", "true"),
                    "group" => write_environment(root.path(), "all", "false"),
                    _ => {}
                }
                let launches = AtomicUsize::new(0);
                let result = start_azd_operation_checked(
                    &state,
                    action.into(),
                    request.project_path,
                    Some("dev".into()),
                    Some(grant.token),
                    |_, _, _| {
                        launches.fetch_add(1, Ordering::Relaxed);
                        Ok("must-not-launch".into())
                    },
                )
                .await;
                assert!(result.is_err(), "{action}: {scenario}");
                assert_eq!(launches.load(Ordering::Relaxed), 0, "{action}: {scenario}");
            }
        }
    }

    #[tokio::test]
    async fn actual_lifecycle_start_accepts_fresh_proof_once_and_hidden_fields_without_proof() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for hidden in [false, true] {
            let (root, state, _snapshot, mut request) = fixture();
            if hidden {
                write_environment(root.path(), "limited", "true");
                request.acknowledgement_proofs.clear();
            }
            lifecycle_approval_acknowledgements(&state, &mut request).unwrap();
            bind_approval_requirements(&state, &mut request).unwrap();
            let grant = state.execution_approvals.issue(request.clone()).unwrap();
            let launches = AtomicUsize::new(0);
            let result = start_azd_operation_checked(
                &state,
                "preview".into(),
                request.project_path.clone(),
                Some("dev".into()),
                Some(grant.token.clone()),
                |_, _, _| {
                    launches.fetch_add(1, Ordering::Relaxed);
                    Ok("launched".into())
                },
            )
            .await;
            assert_eq!(result.unwrap(), "launched");
            let result = start_azd_operation_checked(
                &state,
                "preview".into(),
                request.project_path,
                Some("dev".into()),
                Some(grant.token),
                |_, _, _| {
                    launches.fetch_add(1, Ordering::Relaxed);
                    Ok("must-not-repeat".into())
                },
            )
            .await;
            assert!(result.is_err());
            assert_eq!(launches.load(Ordering::Relaxed), 1);
        }
    }

    #[tokio::test]
    async fn actual_existing_project_preparation_rejects_null_and_missing_controller_retention() {
        for has_default in [false, true] {
            for explicit_null in [false, true] {
                let root = tempfile::tempdir().unwrap();
                let source = root.path().join("source");
                std::fs::create_dir(&source).unwrap();
                std::fs::write(source.join("azure.yaml"), "name: acknowledgement-test\n").unwrap();
                let mut manifest = fixture_value();
                if !has_default {
                    manifest["configuration"]["groups"][0]["fields"][1]
                        .as_object_mut()
                        .unwrap()
                        .remove("default");
                }
                std::fs::write(
                    source.join("azd-gui.json"),
                    serde_json::to_vec(&manifest).unwrap(),
                )
                .unwrap();
                write_environment(&source, "all", "true");
                let inspected = catalog::inspect_local(source.to_str().unwrap()).unwrap();
                let snapshot = ProjectTemplateSnapshot::new(inspected.entry.clone()).unwrap();
                let mut submitted = values();
                submitted.remove("ENABLED");
                submitted.remove("CONFIRM_ALL");
                if explicit_null {
                    submitted.insert("ENABLED".into(), serde_json::Value::Null);
                }
                let request = PrepareDeploymentRequest {
                    template_id: inspected.entry.id,
                    source_mode: "existingProject".into(),
                    execution_approval_token: "cannot-bypass".into(),
                    reviewed_contract_digest: snapshot.digest,
                    source_path: Some(source.display().to_string()),
                    source_revision: None,
                    source_binding: inspected.source_binding,
                    destination: source.display().to_string(),
                    environment: "dev".into(),
                    tenant: Some(TENANT.into()),
                    subscription: Some("22222222-2222-2222-2222-222222222222".into()),
                    location: "westus2".into(),
                    resource_group: None,
                    environment_values: submitted,
                    acknowledgement_proofs: Vec::new(),
                };
                let database = Database::open(&root.path().join("state.sqlite")).unwrap();
                let error =
                    deployment::prepare(request, &root.path().join("cache"), &database, None)
                        .await
                        .unwrap_err();
                assert!(
                    error
                        .to_string()
                        .contains("explicit acknowledgement controller value: ENABLED"),
                    "{error}"
                );
                assert!(std::fs::read_to_string(source.join(".azure/dev/.env"))
                    .unwrap()
                    .contains("ENABLED=true"));
            }
        }
    }
    #[tokio::test]
    async fn actual_lifecycle_start_rejects_unset_controller_without_default_before_launch() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let (root, state, mut snapshot, mut request) = fixture();
        snapshot
            .entry
            .manifest
            .as_mut()
            .unwrap()
            .configuration
            .groups[0]
            .fields[1]
            .default = None;
        snapshot = ProjectTemplateSnapshot::new(snapshot.entry).unwrap();
        let project = state
            .database
            .project_by_path(&request.project_path)
            .unwrap()
            .unwrap();
        state
            .database
            .save_project_template(&project, &snapshot)
            .unwrap();
        request.snapshot_digest = Some(snapshot.digest.clone());
        let file = root.path().join(".azure/dev/.env");
        let content = std::fs::read_to_string(&file)
            .unwrap()
            .replace("ENABLED=true\n", "");
        std::fs::write(file, content).unwrap();
        assert!(lifecycle_approval_acknowledgements(&state, &mut request.clone()).is_err());
        let grant = state.execution_approvals.issue(request.clone()).unwrap();
        let launches = AtomicUsize::new(0);
        let error = start_azd_operation_checked(
            &state,
            "preview".into(),
            request.project_path,
            Some("dev".into()),
            Some(grant.token),
            |_, _, _| {
                launches.fetch_add(1, Ordering::Relaxed);
                Ok("must-not-launch".into())
            },
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("controller value is missing: ENABLED"),
            "{error}"
        );
        assert_eq!(launches.load(Ordering::Relaxed), 0);
    }
}

#[cfg(test)]
mod report_artifact_command_tests {
    use super::*;

    #[test]
    fn command_preparation_rejects_unregistered_paths_before_reading_them() {
        let d = tempfile::tempdir().unwrap();
        let database = Database::open(&d.path().join("state.sqlite")).unwrap();
        assert!(
            prepare_artifact_read(&database, r"\\example.invalid\share\reports", None, None)
                .is_err()
        );
        assert!(prepare_artifact_read(&database, "/not/a/registered/project", None, None).is_err());
    }

    #[test]
    fn command_preparation_requires_exact_current_snapshot_and_declared_reveal_id() {
        let d = tempfile::tempdir().unwrap();
        let database = Database::open(&d.path().join("state.sqlite")).unwrap();
        let mut entry = catalog::entry_by_id("myworkid").unwrap();
        entry.manifest.as_mut().unwrap().post_deployment = Some(serde_json::from_value(serde_json::json!({
            "schemaVersion": "1.0", "artifacts": [{ "id": "plan", "label": "Plan", "path": "reports/plan.json", "format": "json", "stage": "plan", "required": true, "sensitive": true }]
        })).unwrap());
        let project = ProjectSummary {
            id: "reports-test".into(),
            name: "Reports".into(),
            path: d.path().display().to_string(),
            environment: Some("dev".into()),
            template_id: Some(entry.id.clone()),
            revision: Some(entry.commit.clone()),
            last_operation: None,
            state: "ready".into(),
        };
        database.upsert_project(&project).unwrap();
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        database.save_project_template(&project, &snapshot).unwrap();
        assert!(prepare_artifact_read(&database, &project.path, Some("plan"), None).is_err());
        assert!(
            prepare_artifact_read(&database, &project.path, Some("plan"), Some("stale")).is_err()
        );
        assert!(prepare_artifact_read(
            &database,
            &project.path,
            Some("undeclared"),
            Some(&snapshot.digest)
        )
        .is_err());
        let prepared = prepare_artifact_read(
            &database,
            &project.path,
            Some("plan"),
            Some(&snapshot.digest),
        )
        .unwrap()
        .unwrap();
        assert_eq!(prepared.context.environment.as_deref(), Some("dev"));
        assert_eq!(prepared.contract.artifacts[0].path, "reports/plan.json");
        // Preparation does not open any report or require it to exist.
        assert!(!d.path().join("reports").exists());
    }
}
