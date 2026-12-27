//! Private saved inputs for the pinned revocation infrastructure. A projection
//! supplies no approval, authentication, or authority to launch a process.
use super::{invalid, verified_saved_environment, SavedEnvironment};
use crate::{
    command_runner::{workflow_producer::REVISION, OperationPersistence},
    component_provenance::{bounded_bytes, Root},
    deployment::validate_environment_name,
    error::AppResult,
    evidence::OperationEvidenceContext,
    execution_approval::validate_target,
    models::ExecutionTarget,
    persistence::Database,
};
use std::{fs, path::Path};

#[derive(PartialEq, Eq)]
pub(in crate::command_runner) struct SavedProvisionInputs {
    project: String,
    context: OperationEvidenceContext,
    target: ExecutionTarget,
    binding: SavedEnvironment,
    dotenv: String,
    configuration: String,
}

impl SavedProvisionInputs {
    // There is no production issuer yet. Its native caller must supply the
    // target from its reviewed approval, which includes the location.
    pub(in crate::command_runner) fn capture(
        database: &Database,
        project: &str,
        context: &OperationEvidenceContext,
        reviewed_target: &ExecutionTarget,
    ) -> AppResult<Self> {
        let (binding, snapshot) =
            verified_saved_environment(database, project, context).ok_or_else(invalid)?;
        if binding.review.is_some() || context.revision.as_deref() != Some(REVISION) {
            return Err(invalid());
        }
        let environment = &context.environment;
        validate_environment_name(environment)?;
        if matches!(environment.as_str(), "." | "..") {
            return Err(invalid());
        }
        let saved = |key| snapshot.values.get(key).map(String::as_str);
        let target = validate_target(reviewed_target.clone())?;
        let saved_target = validate_target(ExecutionTarget {
            tenant_id: context.tenant_id.clone(),
            subscription_id: context.subscription_id.clone(),
            resource_group: context.resource_group.clone(),
            location: saved("AZURE_LOCATION").map(str::to_owned),
        })?;
        let (Some(tenant), Some(subscription), Some(group), Some(location)) = (
            target.tenant_id.as_deref(),
            target.subscription_id.as_deref(),
            target.resource_group.as_deref(),
            target.location.as_deref(),
        ) else {
            return Err(invalid());
        };
        if target != saved_target || saved("AZURE_ENV_NAME").is_some_and(|name| name != environment)
        {
            return Err(invalid());
        }

        // The pinned Bicep produces the revocation workflow only when both
        // inputs are selected. Never turn a saved plan or disabled mode on.
        if !saved("AZD_PIM_MODE").is_some_and(|mode| mode.eq_ignore_ascii_case("enforced"))
            || !saved("AZD_PIM_ENABLE_SESSION_REVOCATION").is_some_and(|enabled| {
                matches!(enabled.to_ascii_lowercase().as_str(), "true" | "1" | "yes")
            })
            || saved("AZD_PIM_NOTIFICATION_MODE")
                .is_some_and(|mode| !mode.is_empty() && !mode.eq_ignore_ascii_case("none"))
            || saved("AZD_PIM_REVOCATION_ALERT_ACTION_GROUP_RESOURCE_ID")
                .is_some_and(|target| !target.is_empty())
        {
            return Err(invalid());
        }
        let failure = match saved("AZD_PIM_REVOCATION_FAILURE_BEHAVIOR")
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "deny" => "deny",
            "approve" => "approve",
            _ => return Err(invalid()),
        };
        let dotenv = [
            ("AZURE_ENV_NAME", environment.as_str()),
            ("AZURE_TENANT_ID", tenant),
            ("AZURE_SUBSCRIPTION_ID", subscription),
            ("AZURE_RESOURCE_GROUP", group),
            ("AZURE_LOCATION", location),
            ("AZD_PIM_MODE", "enforced"),
            ("AZD_PIM_ENABLE_SESSION_REVOCATION", "true"),
            ("AZD_PIM_NOTIFICATION_MODE", "none"),
            ("AZD_PIM_REVOCATION_FAILURE_BEHAVIOR", failure),
        ]
        .into_iter()
        .map(|(name, value)| format!("{name}={value}\n"))
        .collect();
        // The pinned hook calls azd env get-values without --environment.
        let configuration = serde_json::json!({"defaultEnvironment": environment}).to_string();
        Ok(Self {
            project: project.into(),
            context: context.clone(),
            target,
            binding,
            dotenv,
            configuration,
        })
    }

    pub(in crate::command_runner) fn recheck(
        &self,
        persistence: &OperationPersistence,
    ) -> AppResult<()> {
        let context = persistence.context.as_ref().ok_or_else(invalid)?;
        if self
            != &Self::capture(
                &persistence.database,
                &persistence.project_path,
                context,
                &self.target,
            )?
        {
            return Err(invalid());
        }
        Ok(())
    }

    // Only called after the native stage has verified a pristine inventory.
    #[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
    pub(in crate::command_runner) fn write_new(&self, stage: &Path) -> AppResult<()> {
        use std::io::Write;

        let azure = stage.join(".azure");
        let environment = azure.join(&self.context.environment);
        fs::create_dir(&azure)?;
        fs::create_dir(&environment)?;
        for (file, contents) in [
            (azure.join("config.json"), self.configuration.as_bytes()),
            (environment.join(".env"), self.dotenv.as_bytes()),
        ] {
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(file)?
                .write_all(contents)?;
        }
        Ok(())
    }

    pub(in crate::command_runner) fn verify_files(&self, stage: &Path) -> AppResult<()> {
        let azure = stage.join(".azure");
        let directory = azure.join(&self.context.environment);
        // Exact entry counts and non-following Root opens reject additional
        // environment configuration, alternate environments, or links.
        let root = Root::open(stage).map_err(|_| invalid())?;
        Root::open(&directory).map_err(|_| invalid())?;
        let files = [
            (
                ".azure/config.json".to_owned(),
                self.configuration.as_bytes(),
            ),
            (
                format!(".azure/{}/.env", self.context.environment),
                self.dotenv.as_bytes(),
            ),
        ];
        for (file, expected) in files {
            let reader = root.file(&file).map_err(|_| invalid())?;
            if bounded_bytes(reader, expected.len() as u64).map_err(|_| invalid())? != expected {
                return Err(invalid());
            }
        }
        let entry_count = |path, limit| -> AppResult<usize> {
            Ok(fs::read_dir(path)?
                .take(limit)
                .collect::<Result<Vec<_>, _>>()?
                .len())
        };
        if entry_count(azure, 3)? != 2 || entry_count(directory, 2)? != 1 {
            return Err(invalid());
        }
        Ok(())
    }
}
