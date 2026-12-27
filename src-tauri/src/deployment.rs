use crate::{
    azd,
    catalog::{entry_by_id, template_path},
    command_runner::{capture, CommandSpec, Executable},
    error::{AppError, AppResult},
    models::{
        CatalogEntry, PrepareDeploymentRequest, ProjectEnvironment, ProjectSummary,
        ProjectTemplateSnapshot,
    },
    persistence::Database,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_TEMPLATE_FILE_COUNT: usize = 20_000;
const MAX_TEMPLATE_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TEMPLATE_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
use uuid::Uuid;

pub(crate) fn validate_environment_name(value: &str) -> AppResult<()> {
    if matches!(value, "" | "." | "..")
        || value.len() > 64
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-()_.".contains(character))
    {
        return Err(AppError::Invalid(
            "Use 1–64 letters, numbers, hyphens, underscores, periods, or parentheses. Choose a name other than a bare \".\" or \"..\"."
                .into(),
        ));
    }
    Ok(())
}

fn environment_exists(environments: &[ProjectEnvironment], name: &str) -> bool {
    environments
        .iter()
        .any(|environment| environment.name == name)
}

pub(crate) fn validate_location(value: &str) -> AppResult<()> {
    if value.is_empty()
        || value.len() > 64
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return Err(AppError::Invalid("Invalid Azure location.".into()));
    }
    Ok(())
}

pub(crate) fn validate_optional_guid(label: &str, value: Option<&str>) -> AppResult<()> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(());
    };
    let parsed = Uuid::parse_str(value)
        .map_err(|_| AppError::Invalid(format!("{label} must be a valid UUID.")))?;
    if parsed.is_nil() {
        return Err(AppError::Invalid(format!(
            "{label} cannot be the all-zero UUID."
        )));
    }
    Ok(())
}

pub(crate) fn validate_resource_group(value: Option<&str>) -> AppResult<()> {
    let Some(value) = value.filter(|value| !value.is_empty()) else {
        return Ok(());
    };
    if value.len() > 90
        || value.ends_with('.')
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "-_.()".contains(character))
    {
        return Err(AppError::Invalid(
            "Invalid Azure resource group name.".into(),
        ));
    }
    Ok(())
}

fn validate_template_id(value: &str) -> AppResult<()> {
    if value.is_empty()
        || value.len() > 128
        || value.contains("..")
        || !value
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "._-".contains(character))
    {
        return Err(AppError::Invalid("Invalid template ID.".into()));
    }
    Ok(())
}

fn valid_environment_variable_name(value: &str) -> bool {
    let mut characters = value.chars();
    !value.is_empty()
        && value.len() <= 128
        && characters
            .next()
            .is_some_and(|character| character.is_ascii_uppercase())
        && characters.all(|character| {
            character.is_ascii_uppercase() || character.is_ascii_digit() || character == '_'
        })
}

fn environment_value_as_string(
    environment_variable: &str,
    value: &serde_json::Value,
) -> AppResult<Option<String>> {
    let value = match value {
        serde_json::Value::Null => return Ok(None),
        serde_json::Value::String(value) => value.clone(),
        serde_json::Value::Bool(value) => value.to_string(),
        serde_json::Value::Array(values) => values
            .iter()
            .filter_map(serde_json::Value::as_str)
            .collect::<Vec<_>>()
            .join(","),
        _ => {
            return Err(AppError::Invalid(format!(
                "Unsupported environment value type: {environment_variable}"
            )))
        }
    };
    if value.len() > 32_768 {
        return Err(AppError::Invalid(format!(
            "Environment value is too large: {environment_variable}"
        )));
    }
    Ok(Some(value))
}

fn environment_assignments(
    request: &PrepareDeploymentRequest,
    entry: Option<&crate::models::CatalogEntry>,
) -> AppResult<Vec<(String, String)>> {
    let allowed = entry.map(|entry| {
        entry
            .manifest
            .iter()
            .flat_map(|manifest| &manifest.configuration.groups)
            .flat_map(|group| &group.fields)
            .map(|field| field.environment_variable.as_str())
            .collect::<HashSet<_>>()
    });
    let mut assignments = BTreeMap::new();
    assignments.insert("AZURE_LOCATION".into(), request.location.clone());
    // The current product targets the public Azure cloud. Persist the app-owned
    // comparator explicitly so evidence never infers a cloud from tenant IDs.
    assignments.insert("AZD_GUI_AZURE_CLOUD".into(), "AzureCloud".into());
    if let Some(tenant) = request.tenant.as_deref().filter(|value| !value.is_empty()) {
        assignments.insert("AZURE_TENANT_ID".into(), tenant.into());
    }
    if let Some(subscription) = request
        .subscription
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        assignments.insert("AZURE_SUBSCRIPTION_ID".into(), subscription.into());
    }
    if let Some(resource_group) = request
        .resource_group
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        assignments.insert("AZURE_RESOURCE_GROUP".into(), resource_group.into());
    }

    for (environment_variable, value) in &request.environment_values {
        if !valid_environment_variable_name(environment_variable) {
            return Err(AppError::Invalid(format!(
                "Invalid environment variable name: {environment_variable}"
            )));
        }
        if crate::manifest::is_standard_environment_variable(environment_variable) {
            return Err(AppError::Invalid(format!(
                "Standard azd environment values must use their dedicated fields: {environment_variable}"
            )));
        }
        if allowed
            .as_ref()
            .is_some_and(|allowed| !allowed.contains(environment_variable.as_str()))
        {
            return Err(AppError::Invalid(format!(
                "Catalog manifest does not declare environment variable: {environment_variable}"
            )));
        }
        if let Some(value) = environment_value_as_string(environment_variable, value)? {
            assignments.insert(environment_variable.clone(), value);
        }
    }
    if let Some(manifest) = entry.and_then(|entry| entry.manifest.as_ref()) {
        for (name, value) in
            crate::acknowledgements::binding_values(manifest, &request.environment_values)?
        {
            if let Some(value) = environment_value_as_string(&name, &value)? {
                assignments.insert(name, value);
            }
        }
        // Persist exactly the typed defaults/inputs used by the native snapshot.
        // Omission in an existing project must overwrite a prior mode choice.
        assignments.extend(crate::manifest::normalized_requirement_values(
            manifest,
            &requirement_environment_values(manifest, &request.environment_values)?,
        )?);
    }
    Ok(assignments.into_iter().collect())
}

pub(crate) fn requirement_environment_values(
    manifest: &crate::models::TemplateManifest,
    environment_values: &HashMap<String, serde_json::Value>,
) -> AppResult<HashMap<String, String>> {
    let mut resolved = HashMap::new();
    for environment_variable in crate::manifest::requirement_controller_variables(manifest)? {
        let Some(value) = environment_values.get(&environment_variable) else {
            continue;
        };
        match value {
            serde_json::Value::Null => {}
            serde_json::Value::Bool(value) => {
                resolved.insert(environment_variable, value.to_string());
            }
            serde_json::Value::String(value) => {
                resolved.insert(environment_variable, value.clone());
            }
            _ => {
                return Err(AppError::Invalid(
                    "Requirement controller values must be booleans or strings.".into(),
                ))
            }
        }
    }
    Ok(resolved)
}

async fn run_checked(spec: CommandSpec, label: &str, timeout: Duration) -> AppResult<String> {
    let output = capture(spec, timeout).await?;
    if !output.success {
        let detail = if label == "Applying environment value" {
            "azd rejected an environment value; the value was withheld from diagnostics."
                .to_string()
        } else {
            output.stderr.trim().to_string()
        };
        return Err(AppError::Command(format!("{label} failed: {detail}")));
    }
    Ok(output.stdout)
}

pub(crate) fn validate_template_tree(output: &str) -> AppResult<()> {
    if output.contains("[output truncated]") {
        return Err(AppError::Invalid(
            "Template tree listing exceeded the inspection limit.".into(),
        ));
    }
    let mut file_count = 0_usize;
    let mut total_bytes = 0_u64;
    for line in output.lines().filter(|line| !line.trim().is_empty()) {
        let (metadata, _) = line.split_once('\t').ok_or_else(|| {
            AppError::Invalid("Git returned an invalid template tree entry.".into())
        })?;
        let fields = metadata.split_whitespace().collect::<Vec<_>>();
        if fields.get(1) != Some(&"blob") {
            continue;
        }
        let size = fields
            .get(3)
            .and_then(|value| value.parse::<u64>().ok())
            .ok_or_else(|| AppError::Invalid("Git omitted a template file size.".into()))?;
        file_count = file_count.saturating_add(1);
        total_bytes = total_bytes.saturating_add(size);
        if file_count > MAX_TEMPLATE_FILE_COUNT {
            return Err(AppError::Invalid(format!(
                "Template contains more than {MAX_TEMPLATE_FILE_COUNT} files."
            )));
        }
        if size > MAX_TEMPLATE_FILE_BYTES {
            return Err(AppError::Invalid(format!(
                "Template contains a file larger than {} MB.",
                MAX_TEMPLATE_FILE_BYTES / 1024 / 1024
            )));
        }
        if total_bytes > MAX_TEMPLATE_TOTAL_BYTES {
            return Err(AppError::Invalid(format!(
                "Template content exceeds {} MB.",
                MAX_TEMPLATE_TOTAL_BYTES / 1024 / 1024
            )));
        }
    }
    Ok(())
}

async fn checkout_pinned_template(
    cache_root: &Path,
    repository: &str,
    commit: &str,
    template_id: &str,
) -> AppResult<tempfile::TempDir> {
    let pinned_options = crate::catalog::pinned_git_options(repository).await?;
    std::fs::create_dir_all(cache_root)?;
    let checkout = tempfile::Builder::new()
        .prefix(&format!("{template_id}-"))
        .tempdir_in(cache_root)?;
    let git_command = |checkout: &Path, args: &[&str]| {
        let mut options = pinned_options.clone();
        options.extend(args.iter().map(|arg| (*arg).to_string()));
        crate::command_runner::git_command(checkout, options)
    };
    run_checked(
        git_command(checkout.path(), &["init", "--quiet", "--template="]),
        "Initializing template checkout",
        Duration::from_secs(20),
    )
    .await?;
    run_checked(
        git_command(checkout.path(), &["remote", "add", "origin", repository]),
        "Configuring template source",
        Duration::from_secs(20),
    )
    .await?;
    run_checked(
        git_command(
            checkout.path(),
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "--depth",
                "1",
                "origin",
                commit,
            ],
        ),
        "Fetching pinned template",
        Duration::from_secs(180),
    )
    .await?;
    let tree = run_checked(
        git_command(checkout.path(), &["ls-tree", "-r", "-l", "FETCH_HEAD"]),
        "Inspecting pinned template size",
        Duration::from_secs(30),
    )
    .await?;
    validate_template_tree(&tree)?;
    run_checked(
        git_command(
            checkout.path(),
            &["checkout", "--quiet", "--detach", "FETCH_HEAD"],
        ),
        "Checking out pinned template",
        Duration::from_secs(60),
    )
    .await?;
    let actual = run_checked(
        git_command(checkout.path(), &["rev-parse", "HEAD"]),
        "Verifying pinned template",
        Duration::from_secs(15),
    )
    .await?;
    if !actual.trim().eq_ignore_ascii_case(commit) {
        return Err(AppError::Invalid(format!(
            "Repository returned {} instead of pinned commit {commit}.",
            actual.trim()
        )));
    }
    Ok(checkout)
}

fn ensure_destination(path: &str, allow_existing_project: bool) -> AppResult<PathBuf> {
    let destination = PathBuf::from(path);
    if !destination.is_absolute() {
        return Err(AppError::Invalid(
            "Project destination must be an absolute path.".into(),
        ));
    }
    if destination.exists() {
        if !destination.is_dir() {
            return Err(AppError::Invalid(
                "Project destination must be a folder.".into(),
            ));
        }
        if allow_existing_project && destination.join("azure.yaml").is_file() {
            return Ok(std::fs::canonicalize(destination)?);
        }
        let mut entries = std::fs::read_dir(&destination)?;
        if entries.next().is_some() {
            return Err(AppError::Invalid(
                "New project destination must be empty.".into(),
            ));
        }
    } else {
        std::fs::create_dir_all(&destination)?;
    }
    Ok(std::fs::canonicalize(destination)?)
}

async fn resolve_entry_with_local_source(
    request: &PrepareDeploymentRequest,
    database: &Database,
    inspected_local_source: Option<&Path>,
) -> AppResult<CatalogEntry> {
    let entry = match request.source_mode.as_str() {
        "catalog" => {
            let entry = entry_by_id(&request.template_id)?;
            if entry.local_only == Some(true) {
                return Err(AppError::Invalid(
                    "This private template requires an authorized local checkout and its documented azd CLI workflow.".into(),
                ));
            }
            entry
        }
        "externalCatalog" => database
            .accepted_catalog_entry(&request.template_id)?
            .ok_or_else(|| {
                AppError::Invalid(
                    "External template is not present in an accepted catalog snapshot.".into(),
                )
            })?,
        "localTemplate" | "existingProject" => {
            let source = request
                .source_path
                .as_deref()
                .ok_or_else(|| AppError::Invalid("Local source path is required.".into()))?;
            if request.source_mode == "existingProject"
                && std::fs::canonicalize(source)? != std::fs::canonicalize(&request.destination)?
            {
                return Err(AppError::Invalid(
                    "The inspected source and existing project must match.".into(),
                ));
            }
            let source = inspected_local_source
                .unwrap_or_else(|| Path::new(source))
                .to_str()
                .ok_or_else(|| {
                    AppError::Invalid("Local source path is not valid Unicode.".into())
                })?;
            let mut entry = crate::catalog::inspect_local(source)?.entry;
            if let Some(binding) = &request.source_binding {
                entry.repository = binding.source_path.clone();
                entry.description = format!("Local project loaded from {}", binding.source_path);
            }
            entry
        }
        "github" => {
            crate::catalog::inspect_github_at_revision(
                request
                    .source_path
                    .as_deref()
                    .ok_or_else(|| AppError::Invalid("GitHub source is required.".into()))?,
                request.source_revision.as_deref().ok_or_else(|| {
                    AppError::Invalid("Pinned GitHub revision is required.".into())
                })?,
            )
            .await?
            .entry
        }
        _ => return Err(AppError::Invalid("Unsupported template source.".into())),
    };
    let expected_revision = (entry.commit != "local").then_some(entry.commit.as_str());
    if entry.id != request.template_id || request.source_revision.as_deref() != expected_revision {
        return Err(AppError::Invalid(
            "Template identity changed. Inspect and approve the source again.".into(),
        ));
    }
    if let Some(manifest) = &entry.manifest {
        crate::manifest::validate(manifest)?;
    }
    Ok(entry)
}

fn stage_local_source(
    request: &PrepareDeploymentRequest,
    cache_root: &Path,
) -> AppResult<Option<tempfile::TempDir>> {
    if !matches!(
        request.source_mode.as_str(),
        "localTemplate" | "existingProject"
    ) {
        return Ok(None);
    }
    let source = request
        .source_path
        .as_deref()
        .ok_or_else(|| AppError::Invalid("Local source path is required.".into()))?;
    let binding = request.source_binding.as_ref().ok_or_else(|| {
        AppError::Invalid(
            "Local templates require a fresh native source inspection before approval.".into(),
        )
    })?;
    Ok(Some(crate::local_source::stage_for_path(
        binding,
        Path::new(source),
        &cache_root.join("local-source-staging"),
    )?))
}

pub async fn prepare(
    request: PrepareDeploymentRequest,
    cache_root: &Path,
    database: &Database,
    graph_sessions: Option<&crate::graph_session::GraphSessions>,
) -> AppResult<ProjectSummary> {
    validate_template_id(&request.template_id)?;
    validate_environment_name(&request.environment)?;
    validate_location(&request.location)?;
    validate_optional_guid("Tenant ID", request.tenant.as_deref())?;
    validate_optional_guid("Subscription ID", request.subscription.as_deref())?;
    validate_resource_group(request.resource_group.as_deref())?;
    let existing_project = request.source_mode == "existingProject";

    let local_stage = stage_local_source(&request, cache_root)?;
    let entry = Some(
        resolve_entry_with_local_source(
            &request,
            database,
            local_stage.as_ref().map(|stage| stage.path()),
        )
        .await?,
    );
    let selected_entry = entry.as_ref().expect("resolved template");
    let cli_pilot =
        request.source_mode == "catalog" && crate::catalog::is_cli_pilot(selected_entry);
    let standalone_cli = request.source_mode == "catalog"
        && crate::catalog::standalone_template_name(selected_entry).is_some();
    if standalone_cli
        && !selected_entry
            .platforms
            .iter()
            .any(|os| os == std::env::consts::OS)
    {
        return Err(AppError::Invalid(format!(
            "{} supports preparation on {}.",
            selected_entry.title,
            selected_entry.platforms.join(", ")
        )));
    }
    if standalone_cli
        && matches!(
            selected_entry.id.as_str(),
            "auth-notifications" | "device-notifications"
        )
    {
        validate_optional_monitor_workspace(&request)?;
    }
    if cli_pilot {
        validate_cli_pilot_target(&request, selected_entry)?;
    } else {
        crate::graph_session::reject_unadapted_execution(&ProjectTemplateSnapshot::new(
            selected_entry.clone(),
        )?)?;
    }
    if let Some(manifest) = entry.as_ref().and_then(|entry| entry.manifest.as_ref()) {
        crate::options_provider::reject_fixture_execution(manifest)?;
        crate::acknowledgements::validate_preparation(
            manifest,
            &request.environment_values,
            request.tenant.as_deref(),
            &request.acknowledgement_proofs,
            graph_sessions
                .and_then(|sessions| sessions.acknowledgement_catalog())
                .as_deref(),
        )?;
        let requirement_values =
            requirement_environment_values(manifest, &request.environment_values)?;
        let contract =
            ProjectTemplateSnapshot::new(entry.as_ref().expect("resolved template").clone())?;
        ensure_reviewed_contract_digest(&request, &contract)?;
        crate::requirements::resolve(
            &contract,
            &requirement_values,
            &request.environment,
            crate::models::ExecutionTarget {
                tenant_id: request.tenant.clone(),
                subscription_id: request.subscription.clone(),
                location: Some(request.location.clone()),
                resource_group: request.resource_group.clone(),
            },
        )?
        .ensure_ready()
        .await?;
    }
    // Verify reviewed source content before creating a destination or recording a project.
    // Retain this exact checkout through azd init; do not fetch it a second time.
    let reviewed_checkout = if request.source_mode == "externalCatalog"
        || cli_pilot
        || standalone_cli
    {
        let entry = entry.as_ref().expect("resolved template");
        let checkout =
            checkout_pinned_template(cache_root, &entry.repository, &entry.commit, &entry.id).await;
        let checkout = match checkout {
            Err(error) if cli_pilot || standalone_cli => return Err(AppError::Invalid(format!(
                "Could not retrieve the exact catalog source {} at {}. A local-only commit must be published to the configured repository before catalog preparation. {error}",
                entry.repository, entry.commit
            ))),
            result => result?,
        };
        let source = template_path(checkout.path(), entry)?;
        if cli_pilot {
            crate::catalog::validate_cli_pilot_checkout(entry, &source)?;
        } else if standalone_cli {
            crate::catalog::validate_standalone_cli_checkout(entry, &source)?;
        } else {
            crate::catalog::validate_external_checkout(entry, &source)?;
        }
        Some(checkout)
    } else {
        None
    };
    let snapshot =
        ProjectTemplateSnapshot::new(entry.as_ref().expect("resolved template").clone())?;
    ensure_reviewed_contract_digest(&request, &snapshot)?;
    if let Some(manifest) = snapshot.entry.manifest.as_ref() {
        crate::acknowledgements::validate(
            manifest,
            &request.environment_values,
            request.tenant.as_deref(),
            &request.acknowledgement_proofs,
            graph_sessions
                .and_then(|sessions| sessions.acknowledgement_catalog())
                .as_deref(),
        )?;
    }
    if request.source_mode == "github" && database.project_by_path(&request.destination)?.is_some()
    {
        return Err(AppError::Invalid(
            "Choose a fresh destination for the GitHub template. This folder is already registered."
                .into(),
        ));
    }
    let environment_assignments = environment_assignments(&request, entry.as_ref())?;
    let destination = ensure_destination(&request.destination, existing_project)?;
    let name = destination
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("azd-project")
        .to_string();
    let mut project = ProjectSummary {
        id: format!("{}-{}", name, request.environment),
        name,
        path: database
            .project_by_path(&destination.display().to_string())?
            .map(|project| project.path)
            .unwrap_or_else(|| destination.display().to_string()),
        environment: Some(request.environment.clone()),
        template_id: Some(request.template_id.clone()),
        revision: entry
            .as_ref()
            .filter(|entry| entry.commit != "local")
            .map(|entry| entry.commit.clone())
            .or_else(|| request.source_revision.clone()),
        last_operation: Some(crate::timestamp::now()),
        state: "attention".into(),
    };

    database.upsert_project(&project)?;
    database.save_project_template(&project, &snapshot)?;

    if !existing_project {
        let mut temporary_checkout = None;
        let source = match request.source_mode.as_str() {
            "externalCatalog" | "catalog" if reviewed_checkout.is_some() => {
                template_path(
                    reviewed_checkout.as_ref().expect("verified checkout").path(),
                    entry.as_ref().expect("resolved template"),
                )?
            }
            "catalog" => {
                let entry = entry
                    .as_ref()
                    .ok_or_else(|| AppError::Invalid("Missing catalog entry.".into()))?;
                let checkout = checkout_pinned_template(
                    cache_root,
                    &entry.repository,
                    &entry.commit,
                    &entry.id,
                )
                .await?;
                let source = template_path(checkout.path(), entry)?;
                temporary_checkout = Some(checkout);
                source
            }
            "localTemplate" => {
                let source = local_stage
                    .as_ref()
                    .ok_or_else(|| AppError::Invalid("Approved local source is unavailable.".into()))?
                    .path()
                    .to_path_buf();
                if !source.join("azure.yaml").is_file() {
                    return Err(AppError::Invalid(
                        "Approved local source does not contain azure.yaml.".into(),
                    ));
                }
                source
            }
            "github" => {
                let repository = request
                    .source_path
                    .as_deref()
                    .ok_or_else(|| AppError::Invalid("GitHub repository URL is required.".into()))?;
                let commit = request
                    .source_revision
                    .as_deref()
                    .ok_or_else(|| AppError::Invalid("Pinned GitHub revision is required.".into()))?;
                let parsed = url::Url::parse(repository)
                    .map_err(|error| AppError::Url(error.to_string()))?;
                if parsed.scheme() != "https" || parsed.host_str() != Some("github.com") {
                    return Err(AppError::Url(
                        "Direct repositories must use an HTTPS GitHub URL.".into(),
                    ));
                }
                if !parsed.username().is_empty()
                    || parsed.password().is_some()
                    || parsed.query().is_some()
                    || parsed.fragment().is_some()
                {
                    return Err(AppError::Url(
                        "Direct repository URLs cannot contain credentials, query parameters, or fragments."
                            .into(),
                    ));
                }
                if commit.len() != 40
                    || !commit
                        .chars()
                        .all(|character| character.is_ascii_hexdigit())
                {
                    return Err(AppError::Invalid("Invalid pinned GitHub revision.".into()));
                }
                let checkout =
                    checkout_pinned_template(cache_root, repository, commit, &request.template_id)
                        .await?;
                let source = template_path(
                    checkout.path(),
                    &crate::models::CatalogEntry {
                        id: request.template_id.clone(),
                        title: request.template_id.clone(),
                        summary: String::new(),
                        description: String::new(),
                        repository: repository.into(),
                        commit: commit.into(),
                        subdirectory: None,
                        tags: vec![],
                        platforms: vec![],
                        manifest: None,
                        manifest_sha256: None,
                        local_only: None,
                        source: Some("external".into()),
                        trusted: false,
                    },
                )?;
                temporary_checkout = Some(checkout);
                source
            }
            _ => {
                return Err(AppError::Invalid(
                    "Only catalog, local template, and existing project sources are materialized in V1."
                        .into(),
                ))
            }
        };
        initialize_azd_project(&source, &destination, &request).await?;
        drop(temporary_checkout);
    } else if !destination.join("azure.yaml").is_file() {
        return Err(AppError::Invalid(
            "Existing project does not contain azure.yaml.".into(),
        ));
    }

    let existing_environment_missing = if existing_project {
        let environments = azd::environment_list(&destination).await?;
        !environment_exists(&environments, &request.environment)
    } else {
        false
    };
    if existing_environment_missing {
        let mut args = vec![
            "env".into(),
            "new".into(),
            request.environment.clone(),
            "--location".into(),
            request.location.clone(),
            "--no-prompt".into(),
        ];
        if let Some(subscription) = request
            .subscription
            .as_deref()
            .filter(|value| !value.is_empty())
        {
            args.extend(["--subscription".into(), subscription.into()]);
        }
        run_checked(
            CommandSpec::new(Executable::Azd, args).cwd(&destination),
            "Creating azd environment",
            Duration::from_secs(60),
        )
        .await?;
    }

    azd::environment_set_values(&destination, &request.environment, &environment_assignments)
        .await?;

    project.state = if snapshot
        .entry
        .manifest
        .as_ref()
        .is_some_and(|manifest| manifest.requires_interactive_terminal)
    {
        "prepared"
    } else {
        "ready"
    }
    .into();
    project.last_operation = Some(crate::timestamp::now());
    database.upsert_project(&project)?;
    Ok(project)
}

async fn initialize_azd_project(
    source: &Path,
    destination: &Path,
    request: &PrepareDeploymentRequest,
) -> AppResult<()> {
    let mut args = vec![
        "init".into(),
        "--template".into(),
        source.display().to_string(),
        "--environment".into(),
        request.environment.clone(),
        "--location".into(),
        request.location.clone(),
        "--no-prompt".into(),
    ];
    if let Some(subscription) = request
        .subscription
        .as_deref()
        .filter(|value| !value.is_empty())
    {
        args.extend(["--subscription".into(), subscription.into()]);
    }
    run_checked(
        CommandSpec::new(Executable::Azd, args).cwd(destination),
        "Initializing azd project",
        Duration::from_secs(180),
    )
    .await?;
    Ok(())
}

fn validate_cli_pilot_target(
    request: &PrepareDeploymentRequest,
    entry: &CatalogEntry,
) -> AppResult<()> {
    let (id_key, location_key) = cli_pilot_workspace_keys(&entry.id);
    let value = |key: &str| {
        request
            .environment_values
            .get(key)
            .and_then(serde_json::Value::as_str)
    };
    validate_cli_pilot_workspace(
        request.subscription.as_deref(),
        request.resource_group.as_deref(),
        value(id_key).unwrap_or_default(),
        value(location_key).unwrap_or_default(),
    )
}

pub(crate) fn cli_pilot_workspace_keys(template_id: &str) -> (&'static str, &'static str) {
    if template_id == "pim-notifications-cli" {
        (
            "AZD_PIM_SENTINEL_WORKSPACE_RESOURCE_ID",
            "AZD_PIM_SENTINEL_WORKSPACE_LOCATION",
        )
    } else {
        (
            "AZD_CA_LOG_ANALYTICS_WORKSPACE_RESOURCE_ID",
            "AZD_CA_LOG_ANALYTICS_WORKSPACE_LOCATION",
        )
    }
}

fn validate_optional_monitor_workspace(request: &PrepareDeploymentRequest) -> AppResult<()> {
    let value = |key| {
        request
            .environment_values
            .get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .trim()
    };
    let id = value("AZD_MONITOR_WORKSPACE_RESOURCE_ID");
    let location = value("AZD_MONITOR_WORKSPACE_LOCATION");
    if id.is_empty() && location.is_empty() {
        return Ok(());
    }
    if !location.eq_ignore_ascii_case(&request.location) || location.is_empty() {
        return Err(AppError::Invalid(
            "Select a shared workspace in the deployment region, or leave both workspace values blank.".into(),
        ));
    }
    let deployment_group = format!("rg-{}", request.environment);
    validate_cli_pilot_workspace(
        request.subscription.as_deref(),
        Some(&deployment_group),
        id,
        location,
    )
}

pub(crate) fn validate_cli_pilot_workspace(
    subscription: Option<&str>,
    resource_group: Option<&str>,
    id: &str,
    location: &str,
) -> AppResult<()> {
    static WORKSPACE_ID: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)^/subscriptions/([0-9a-f-]{36})/resourceGroups/([a-z0-9._()-]{1,90})",
            r"/providers/Microsoft\.OperationalInsights/workspaces/[a-z0-9][a-z0-9-]{2,61}[a-z0-9]$"
        ))
        .expect("static Log Analytics resource ID pattern")
    });
    let correct_target = WORKSPACE_ID.captures(id).is_some_and(|parts| {
        subscription.is_some_and(|expected| expected.eq_ignore_ascii_case(&parts[1]))
            && resource_group
                .is_some_and(|target| !target.is_empty() && !target.eq_ignore_ascii_case(&parts[2]))
    });
    if !correct_target || validate_location(location).is_err() {
        return Err(AppError::Invalid(
            "Select a workspace and region in the deployment subscription, outside the dedicated deployment resource group.".into(),
        ));
    }
    Ok(())
}

fn ensure_reviewed_contract_digest(
    request: &PrepareDeploymentRequest,
    snapshot: &ProjectTemplateSnapshot,
) -> AppResult<()> {
    if request.reviewed_contract_digest != snapshot.digest {
        return Err(AppError::Invalid(
            "The reviewed template contract changed. Inspect and approve the source again.".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        environment_assignments, environment_exists, validate_environment_name,
        validate_optional_guid, validate_resource_group, validate_template_tree,
        MAX_TEMPLATE_FILE_BYTES,
    };
    use crate::{
        catalog::entry_by_id,
        models::{PrepareDeploymentRequest, ProjectEnvironment, ProjectTemplateSnapshot},
    };
    use serde_json::json;

    #[test]
    fn environment_names_accept_periods_and_parentheses_but_reject_path_components() {
        for name in ["lab.v1(test)", "sandbox_2", "pilot-west"] {
            assert!(validate_environment_name(name).is_ok(), "{name}");
        }
        for name in ["", ".", "..", "../pilot", "pilot/test"] {
            assert!(validate_environment_name(name).is_err(), "{name}");
        }
    }

    #[test]
    fn template_tree_limits_files_and_total_content() {
        let valid = "100644 blob 0123456789abcdef 128\tazure.yaml\n100644 blob fedcba9876543210 64\tsrc/main.ts\n";
        assert!(validate_template_tree(valid).is_ok());
        let oversized = format!(
            "100644 blob 0123456789abcdef {}\tlarge.bin\n",
            MAX_TEMPLATE_FILE_BYTES + 1
        );
        assert!(validate_template_tree(&oversized).is_err());
        assert!(validate_template_tree("[output truncated]").is_err());
    }
    use std::collections::HashMap;

    fn myworkid_request() -> PrepareDeploymentRequest {
        PrepareDeploymentRequest {
            template_id: "myworkid".into(),
            source_mode: "catalog".into(),
            execution_approval_token: "test-approval".into(),
            acknowledgement_proofs: Vec::new(),
            reviewed_contract_digest: ProjectTemplateSnapshot::new(
                entry_by_id("myworkid").unwrap(),
            )
            .unwrap()
            .digest,
            source_path: None,
            source_revision: None,
            source_binding: None,
            destination: "/tmp/myworkid".into(),
            environment: "dev".into(),
            tenant: Some("11111111-1111-1111-1111-111111111111".into()),
            subscription: Some("22222222-2222-2222-2222-222222222222".into()),
            location: "westus2".into(),
            resource_group: Some("rg-myworkid-dev".into()),
            environment_values: HashMap::from([
                ("MYWORKID_DEPLOY_MODE".into(), json!("releaseZip")),
                ("MYWORKID_RELEASE_VERSION".into(), json!("latest")),
                (
                    "MYWORKID_ENABLE_APP_SERVICE_MANAGED_CERTIFICATE".into(),
                    json!(true),
                ),
            ]),
        }
    }

    #[test]
    fn preparation_persists_the_controller_defaults_used_by_readiness() {
        let mut request = myworkid_request();
        request.environment_values.clear();
        let entry = entry_by_id("maester-automation").unwrap();
        let values: HashMap<_, _> = environment_assignments(&request, Some(&entry))
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(values["INCLUDE_EXCHANGE"], "true");
        assert_eq!(values["INCLUDE_WEB_APP"], "false");
        request
            .environment_values
            .insert("INCLUDE_EXCHANGE".into(), json!(false));
        let values: HashMap<_, _> = environment_assignments(&request, Some(&entry))
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(values["INCLUDE_EXCHANGE"], "false");
        request
            .environment_values
            .insert("INCLUDE_EXCHANGE".into(), json!(null));
        let values: HashMap<_, _> = environment_assignments(&request, Some(&entry))
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(values["INCLUDE_EXCHANGE"], "true");
    }

    #[test]
    fn select_requirement_assignments_persist_reviewed_defaults_and_replace_existing_modes() {
        let mut entry = entry_by_id("myworkid").unwrap();
        entry.manifest = Some(
            serde_json::from_str(include_str!(
                "../../src/lib/fixtures/conditional-requirements-v1.1.json"
            ))
            .unwrap(),
        );
        let contract = ProjectTemplateSnapshot::new(entry.clone()).unwrap();
        for supplied in [None, Some("plan"), Some("enforced")] {
            let root = tempfile::tempdir().unwrap();
            std::fs::create_dir_all(root.path().join(".azure/dev")).unwrap();
            let file = root.path().join(".azure/dev/.env");
            std::fs::write(&file, "MODE=enforced\nINCLUDE_AZURE=true\n").unwrap();
            let mut request = myworkid_request();
            request.source_mode = "existingProject".into();
            request.destination = root.path().display().to_string();
            request.environment_values.clear();
            if let Some(mode) = supplied {
                request
                    .environment_values
                    .insert("MODE".into(), json!(mode));
            }
            let assignments = environment_assignments(&request, Some(&entry)).unwrap();
            let assigned: HashMap<_, _> = assignments.iter().cloned().collect();
            assert_eq!(assigned["MODE"], supplied.unwrap_or("plan"));
            assert_eq!(assigned["INCLUDE_AZURE"], "false");
            std::fs::write(
                &file,
                assignments
                    .into_iter()
                    .map(|(name, value)| format!("{name}={value}\n"))
                    .collect::<String>(),
            )
            .unwrap();
            let (values, target) =
                crate::requirements::saved_context(entry.manifest.as_ref(), root.path(), "dev")
                    .unwrap();
            let saved = crate::requirements::resolve(&contract, &values, "dev", target).unwrap();
            assert_eq!(
                saved.requirements.controller_values["MODE"],
                supplied.unwrap_or("plan")
            );
        }
        let mut request = myworkid_request();
        request.environment_values = HashMap::from([("MODE".into(), json!("unknown"))]);
        assert!(environment_assignments(&request, Some(&entry)).is_err());
    }

    #[test]
    fn cli_pilot_requires_a_same_subscription_workspace_in_another_group() {
        let subscription = "11111111-1111-1111-1111-111111111111";
        for (id, prefix) in [
            ("pim-notifications-cli", "AZD_PIM_SENTINEL_WORKSPACE"),
            ("risk-based-ca-cli", "AZD_CA_LOG_ANALYTICS_WORKSPACE"),
        ] {
            let entry = entry_by_id(id).unwrap();
            let mut request = myworkid_request();
            request.subscription = Some(subscription.into());
            request.resource_group = Some("dedicated".into());
            request.environment_values = HashMap::from([
                (format!("{prefix}_RESOURCE_ID"), json!(format!("/subscriptions/{subscription}/resourceGroups/foundation/providers/Microsoft.OperationalInsights/workspaces/shared-logs"))),
                (format!("{prefix}_LOCATION"), json!("eastus")),
            ]);
            assert!(super::validate_cli_pilot_target(&request, &entry).is_ok());
            request.resource_group = Some("FOUNDATION".into());
            assert!(super::validate_cli_pilot_target(&request, &entry).is_err());
            request.resource_group = Some("dedicated".into());
            request.subscription = Some("22222222-2222-2222-2222-222222222222".into());
            assert!(super::validate_cli_pilot_target(&request, &entry).is_err());
        }
    }

    #[test]
    fn changed_manifest_invalidates_the_reviewed_preparation_contract() {
        let entry = entry_by_id("myworkid").unwrap();
        let snapshot = ProjectTemplateSnapshot::new(entry.clone()).unwrap();
        let mut request = myworkid_request();
        request.reviewed_contract_digest = snapshot.digest;
        assert!(super::ensure_reviewed_contract_digest(
            &request,
            &ProjectTemplateSnapshot::new(entry.clone()).unwrap()
        )
        .is_ok());

        let mut changed = entry;
        changed.manifest.as_mut().unwrap().minimum_azd_version = Some(">=99.0.0".into());
        assert!(super::ensure_reviewed_contract_digest(
            &request,
            &ProjectTemplateSnapshot::new(changed).unwrap()
        )
        .is_err());
    }

    #[tokio::test]
    #[ignore = "requires installed azd; initializes only a temporary hook-free local fixture"]
    async fn installed_azd_prepares_the_selected_destination() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("fixture-source");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("azure.yaml"), "name: local-preparation-smoke\n").unwrap();
        // The inferred deployment contract requires a signed-in azd connection.
        // This fixture exercises local initialization and needs only the azd executable.
        std::fs::write(
            source.join("azd-gui.json"),
            json!({
                "schemaVersion": "1.0",
                "prerequisites": [{
                    "id": "azd",
                    "name": "Azure Developer CLI",
                    "kind": "tool",
                    "required": true
                }],
                "connections": [],
                "configuration": { "groups": [] }
            })
            .to_string(),
        )
        .unwrap();
        let inspection = crate::catalog::inspect_local(source.to_str().unwrap()).unwrap();
        assert_eq!(inspection.manifest_source, "embedded");
        let mut request = myworkid_request();
        request.reviewed_contract_digest = ProjectTemplateSnapshot::new(inspection.entry.clone())
            .unwrap()
            .digest;
        request.template_id = inspection.entry.id;
        request.source_mode = "localTemplate".into();
        request.source_path = Some(source.display().to_string());
        request.source_binding = inspection.source_binding;
        request.destination = root
            .path()
            .join("selected-destination")
            .display()
            .to_string();
        request.resource_group = Some("rg-local-preparation-smoke".into());
        let tenant = request.tenant.clone().unwrap();
        let subscription = request.subscription.clone().unwrap();
        request.environment_values.clear();
        let database = crate::persistence::Database::open(&root.path().join("review.db")).unwrap();
        let project = super::prepare(request, &root.path().join("cache"), &database, None)
            .await
            .unwrap();
        let destination = std::path::Path::new(&project.path);
        assert!(destination.join("azure.yaml").is_file());
        assert!(destination.join(".azure/dev/.env").is_file());
        let values = crate::azd::environment_get_values(destination, "dev")
            .await
            .unwrap();
        assert_eq!(values["AZURE_TENANT_ID"], tenant);
        assert_eq!(values["AZURE_SUBSCRIPTION_ID"], subscription);
        assert_eq!(values["AZURE_RESOURCE_GROUP"], "rg-local-preparation-smoke");
    }

    #[tokio::test]
    #[ignore = "requires installed azd and both exact local template archives in AZD_GUI_TEST_CLI_PILOT_SOURCES"]
    async fn installed_azd_prepares_the_selected_destination_for_cli_pilots() {
        let sources = std::path::PathBuf::from(
            std::env::var_os("AZD_GUI_TEST_CLI_PILOT_SOURCES")
                .expect("stage the pinned pilot fixtures"),
        );
        let root = tempfile::tempdir().unwrap();
        let database = crate::persistence::Database::open(&root.path().join("review.db")).unwrap();
        for (id, workspace_prefix, mode_key, mode) in [
            (
                "pim-notifications-cli",
                "AZD_PIM_SENTINEL_WORKSPACE",
                "AZD_PIM_MODE",
                "plan",
            ),
            (
                "risk-based-ca-cli",
                "AZD_CA_LOG_ANALYTICS_WORKSPACE",
                "AZD_CA_POLICY_STATE",
                "reportOnly",
            ),
        ] {
            let entry = entry_by_id(id).unwrap();
            let source = sources.join(id);
            let destination = root.path().join(id);
            assert!(crate::catalog::is_cli_pilot(&entry));
            crate::catalog::validate_cli_pilot_checkout(&entry, &source).unwrap();

            let mut request = myworkid_request();
            request.template_id = id.into();
            request.destination = destination.display().to_string();
            request.environment = format!("{id}.lab(test)");
            request.resource_group = Some(format!("{id}-rg"));
            let workspace = format!(
                "/subscriptions/{}/resourceGroups/foundation/providers/Microsoft.OperationalInsights/workspaces/shared-logs",
                request.subscription.as_deref().unwrap()
            );
            request.environment_values = HashMap::from([
                (format!("{workspace_prefix}_RESOURCE_ID"), json!(workspace)),
                (format!("{workspace_prefix}_LOCATION"), json!("eastus")),
                (mode_key.into(), json!(mode)),
            ]);
            if id == "risk-based-ca-cli" {
                request.environment_values.extend([
                    ("AZD_CA_NOTIFICATION_MODE".into(), json!("logAnalytics")),
                    (
                        "AZD_CA_EMERGENCY_ACCESS_GROUP_ID".into(),
                        json!("33333333-3333-3333-3333-333333333333"),
                    ),
                ]);
            }
            super::validate_cli_pilot_target(&request, &entry).unwrap();
            let assignments = environment_assignments(&request, Some(&entry)).unwrap();
            std::fs::create_dir(&destination).unwrap();
            // Exercise the materialization used after source and readiness approval, without contacting Azure.
            super::initialize_azd_project(&source, &destination, &request)
                .await
                .unwrap();
            crate::azd::environment_set_values(&destination, &request.environment, &assignments)
                .await
                .unwrap();

            assert_eq!(
                std::fs::read(destination.join("azure.yaml")).unwrap(),
                std::fs::read(source.join("azure.yaml")).unwrap()
            );
            assert!(destination
                .join(".azure")
                .join(&request.environment)
                .join(".env")
                .is_file());
            assert!(!destination.join("reports").exists());
            let values = crate::azd::environment_get_values(&destination, &request.environment)
                .await
                .unwrap();
            for (key, expected) in assignments {
                assert_eq!(
                    values.get(&key),
                    Some(&expected),
                    "wrong saved value for {key}"
                );
            }
            let project = crate::models::ProjectSummary {
                id: id.into(),
                name: id.into(),
                path: destination.canonicalize().unwrap().display().to_string(),
                environment: Some(request.environment.clone()),
                template_id: Some(id.into()),
                revision: Some(entry.commit.clone()),
                last_operation: None,
                state: "prepared".into(),
            };
            database.upsert_project(&project).unwrap();
            let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
            database.save_project_template(&project, &snapshot).unwrap();
            for action in [
                crate::terminal::PilotAction::Up,
                crate::terminal::PilotAction::Down,
            ] {
                let review = crate::terminal::PilotTerminalReview::inspect(
                    &database,
                    &project.path,
                    &request.environment,
                    action,
                )
                .unwrap();
                let confirmation = review.confirmation();
                for detail in [
                    &project.path,
                    &request.environment,
                    &values["AZURE_TENANT_ID"],
                    &values["AZURE_SUBSCRIPTION_ID"],
                    &values["AZURE_RESOURCE_GROUP"],
                    &values["AZD_GUI_AZURE_CLOUD"],
                    &values[&format!("{workspace_prefix}_RESOURCE_ID")],
                ] {
                    assert!(
                        confirmation.contains(detail.as_str()),
                        "missing reviewed value {detail}"
                    );
                }
                assert!(confirmation.contains(&format!("azd {}", action.command())));
                assert!(confirmation.contains(&format!("{workspace_prefix}_LOCATION: eastus")));
            }
            assert!(crate::terminal::PilotTerminalReview::inspect(
                &database,
                &project.path,
                "another-environment",
                crate::terminal::PilotAction::Up,
            )
            .is_err());
            crate::azd::environment_set_values(
                &destination,
                &request.environment,
                &[("AZURE_RESOURCE_GROUP".into(), "foundation".into())],
            )
            .await
            .unwrap();
            assert!(crate::terminal::PilotTerminalReview::inspect(
                &database,
                &project.path,
                &request.environment,
                crate::terminal::PilotAction::Down,
            )
            .is_err());
        }
    }

    #[tokio::test]
    #[ignore = "requires installed azd and exact standalone archives in AZD_GUI_TEST_STANDALONE_SOURCES"]
    async fn installed_azd_prepares_reviewed_standalone_catalog_projects() {
        let sources = std::path::PathBuf::from(
            std::env::var_os("AZD_GUI_TEST_STANDALONE_SOURCES")
                .expect("stage the standalone archives"),
        );
        let root = tempfile::tempdir().unwrap();
        let entries = crate::catalog::bundled_catalog().unwrap().entries;
        let mut tested = 0;
        for entry in entries
            .iter()
            .filter(|entry| crate::catalog::standalone_template_name(entry).is_some())
        {
            let source = sources.join(&entry.id);
            crate::catalog::validate_standalone_cli_checkout(entry, &source).unwrap();
            let mut request = myworkid_request();
            request.template_id = entry.id.clone();
            request.environment = "portfolio-lab".into();
            request.destination = root.path().join(&entry.id).display().to_string();
            request.resource_group = None;
            request.environment_values.clear();
            let destination = std::path::Path::new(&request.destination);
            std::fs::create_dir(destination).unwrap();
            super::initialize_azd_project(&source, destination, &request)
                .await
                .unwrap();
            let before = crate::azd::environment_get_values(destination, &request.environment)
                .await
                .unwrap();
            assert!(!before.contains_key("AZD_MONITOR_WORKSPACE_RESOURCE_ID"));
            if matches!(
                entry.id.as_str(),
                "auth-notifications" | "device-notifications"
            ) {
                let workspace = format!("/subscriptions/{}/resourceGroups/foundation/providers/Microsoft.OperationalInsights/workspaces/shared-logs", request.subscription.as_deref().unwrap());
                request
                    .environment_values
                    .insert("AZD_MONITOR_WORKSPACE_RESOURCE_ID".into(), json!(workspace));
                assert!(super::validate_optional_monitor_workspace(&request).is_err());
                request.environment_values.insert(
                    "AZD_MONITOR_WORKSPACE_LOCATION".into(),
                    json!(request.location),
                );
                super::validate_optional_monitor_workspace(&request).unwrap();
                let assignments = environment_assignments(&request, Some(entry)).unwrap();
                crate::azd::environment_set_values(destination, &request.environment, &assignments)
                    .await
                    .unwrap();
                let saved = crate::azd::environment_get_values(destination, &request.environment)
                    .await
                    .unwrap();
                assert_eq!(
                    saved.get("AZD_MONITOR_WORKSPACE_RESOURCE_ID"),
                    Some(&workspace)
                );
                assert_eq!(
                    saved.get("AZD_MONITOR_WORKSPACE_LOCATION"),
                    Some(&request.location)
                );
            }
            assert_eq!(
                std::fs::read(destination.join("azure.yaml")).unwrap(),
                std::fs::read(source.join("azure.yaml")).unwrap()
            );
            assert!(!destination.join("reports").exists());
            tested += 1;
        }
        assert_eq!(tested, 16);
    }

    #[tokio::test]
    async fn private_templates_require_the_local_cli_before_any_checkout() {
        let cache = tempfile::tempdir().unwrap();
        let database =
            crate::persistence::Database::open(&cache.path().join("projects.db")).unwrap();
        for id in ["auth-notifications", "entra-iga"] {
            let mut request = myworkid_request();
            request.template_id = id.into();
            request.source_revision = Some(entry_by_id(id).unwrap().commit);
            let error = super::resolve_entry_with_local_source(&request, &database, None)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("authorized local checkout"));
        }
    }

    #[tokio::test]
    async fn staged_local_contract_preserves_reviewed_identity() {
        let source = tempfile::tempdir().unwrap();
        let cache = tempfile::tempdir().unwrap();
        std::fs::write(source.path().join("azure.yaml"), "name: staged-sample").unwrap();
        let inspected = crate::catalog::inspect_local(source.path().to_str().unwrap()).unwrap();
        let mut request = myworkid_request();
        request.template_id = inspected.entry.id.clone();
        request.source_mode = "localTemplate".into();
        request.source_path = Some(source.path().display().to_string());
        request.source_binding = inspected.source_binding;
        let staged = super::stage_local_source(&request, cache.path())
            .unwrap()
            .unwrap();
        let database = crate::persistence::Database::open(&cache.path().join("review.db")).unwrap();
        let entry =
            super::resolve_entry_with_local_source(&request, &database, Some(staged.path()))
                .await
                .unwrap();
        assert_eq!(entry.id, inspected.entry.id);
        assert_eq!(
            entry.repository,
            request.source_binding.unwrap().source_path
        );
        assert_eq!(entry.commit, "local");
    }

    #[tokio::test]
    #[ignore = "requires Git and public GitHub access; fetches an immutable reference template without executing it"]
    async fn installed_git_fetches_a_pinned_public_template() {
        let cache = tempfile::tempdir().unwrap();
        let checkout = super::checkout_pinned_template(
            cache.path(),
            "https://github.com/nathanmcnulty/azd-reference",
            "20a5059c53c105f8c6999f33fa0852410eac8ace",
            "reference-transport-smoke",
        )
        .await
        .unwrap();
        assert!(checkout.path().join("skeleton/azure.yaml").is_file());
        assert!(checkout.path().join("skeleton/azd-gui.json").is_file());
        let source = checkout.path().join("skeleton");
        let mut entry = entry_by_id("myworkid").unwrap();
        entry.manifest = Some(
            serde_json::from_slice(&std::fs::read(source.join("azd-gui.json")).unwrap()).unwrap(),
        );
        // Reviewed reference sidecar bytes, unchanged at this immutable revision.
        entry.manifest_sha256 =
            Some("68db596141d29fc75d4fa9d118ad27b5a54822511aba8daaa11d13f03da8748e".into());
        crate::catalog::validate_external_checkout(&entry, &source).unwrap();
    }

    #[test]
    fn materializes_standard_and_manifest_declared_values() {
        let entry = entry_by_id("myworkid").unwrap();
        let assignments = environment_assignments(&myworkid_request(), Some(&entry)).unwrap();
        let assignments = assignments.into_iter().collect::<HashMap<_, _>>();

        assert_eq!(assignments["AZURE_LOCATION"], "westus2");
        assert_eq!(assignments["AZD_GUI_AZURE_CLOUD"], "AzureCloud");
        assert_eq!(
            assignments["AZURE_TENANT_ID"],
            "11111111-1111-1111-1111-111111111111"
        );
        assert_eq!(
            assignments["AZURE_SUBSCRIPTION_ID"],
            "22222222-2222-2222-2222-222222222222"
        );
        assert_eq!(assignments["AZURE_RESOURCE_GROUP"], "rg-myworkid-dev");
        assert_eq!(assignments["MYWORKID_DEPLOY_MODE"], "releaseZip");
        assert_eq!(
            assignments["MYWORKID_ENABLE_APP_SERVICE_MANAGED_CERTIFICATE"],
            "true"
        );
    }

    #[test]
    fn rejects_undeclared_catalog_environment_values() {
        let entry = entry_by_id("myworkid").unwrap();
        let mut request = myworkid_request();
        request
            .environment_values
            .insert("MYWORKID_ENABLE_GRAPH_EXPORT".into(), json!(true));

        let error = environment_assignments(&request, Some(&entry))
            .unwrap_err()
            .to_string();
        assert!(error.contains("does not declare"));
    }

    #[test]
    fn reserves_standard_azd_values_for_typed_fields() {
        let entry = entry_by_id("myworkid").unwrap();
        let mut request = myworkid_request();
        request.environment_values.insert(
            "AZURE_SUBSCRIPTION_ID".into(),
            json!("33333333-3333-3333-3333-333333333333"),
        );

        let error = environment_assignments(&request, Some(&entry))
            .unwrap_err()
            .to_string();
        assert!(error.contains("dedicated fields"));
    }

    #[test]
    fn allows_maester_declared_azure_rbac_scopes_without_overriding_target() {
        let entry = entry_by_id("maester-automation").unwrap();
        let mut request = myworkid_request();
        request.environment_values =
            HashMap::from([("AZURE_RBAC_SCOPES".into(), json!("/subscriptions/example"))]);
        let values = environment_assignments(&request, Some(&entry))
            .unwrap()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(values["AZURE_RBAC_SCOPES"], "/subscriptions/example");
        assert_eq!(
            values["AZURE_SUBSCRIPTION_ID"],
            request.subscription.unwrap()
        );
    }

    #[test]
    fn validates_azure_identifiers_before_materialization() {
        assert!(validate_optional_guid("Tenant ID", Some("not-a-guid")).is_err());
        assert!(
            validate_optional_guid("Tenant ID", Some("00000000-0000-0000-0000-000000000000"))
                .is_err()
        );
        assert!(validate_resource_group(Some("invalid.")).is_err());
        assert!(validate_resource_group(Some("rg-valid_(dev)")).is_ok());
    }

    #[test]
    fn checks_the_requested_environment_instead_of_the_azure_folder() {
        let environments = vec![ProjectEnvironment {
            name: "dev".into(),
            dot_env_path: String::new(),
            has_local: true,
            has_remote: false,
            is_default: true,
        }];
        assert!(environment_exists(&environments, "dev"));
        assert!(!environment_exists(&environments, "staging"));
    }
    #[test]
    fn preparation_persists_optional_blank_ack_controller_and_clears_hidden_true() {
        let mut manifest = crate::acknowledgements::tests::fixture_manifest();
        manifest.configuration.groups[0].fields[0].default = None;
        let mut entry = entry_by_id("myworkid").unwrap();
        entry.manifest = Some(manifest.clone());
        let mut request = myworkid_request();
        request.environment_values = crate::acknowledgements::tests::values();
        request.environment_values.insert("MODE".into(), json!(""));
        let assignments = environment_assignments(&request, Some(&entry))
            .unwrap()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(assignments.get("MODE").map(String::as_str), Some(""));
        assert_eq!(
            assignments.get("CONFIRM_ALL").map(String::as_str),
            Some("false")
        );
        manifest.configuration.groups[0].fields[0].required = true;
        entry.manifest = Some(manifest);
        assert!(environment_assignments(&request, Some(&entry)).is_err());
    }
}
