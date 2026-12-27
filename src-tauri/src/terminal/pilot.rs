use super::{
    describe, launch_candidates, providers, record_launch, shell_path, spawn, TerminalLaunch,
    TerminalProvider,
};
use crate::{
    catalog::{is_cli_pilot, validate_cli_pilot_checkout},
    command_runner::resolve_system_executable,
    deployment::{cli_pilot_workspace_keys, validate_cli_pilot_workspace},
    error::{AppError, AppResult},
    evidence::read_environment_values,
    local_source,
    models::{ExecutionTarget, LocalSourceBinding},
    persistence::Database,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, ffi::OsString, path::Path};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum PilotAction {
    Up,
    Down,
}

impl PilotAction {
    pub fn command(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PilotTerminalReview {
    project_id: String,
    template_id: String,
    revision: String,
    contract_digest: String,
    source: LocalSourceBinding,
    environment: String,
    action: PilotAction,
    scope: BTreeMap<&'static str, String>,
}

impl PilotTerminalReview {
    pub fn inspect(
        database: &Database,
        project_path: &str,
        environment: &str,
        action: PilotAction,
    ) -> AppResult<Self> {
        crate::deployment::validate_environment_name(environment)?;
        let path = std::fs::canonicalize(project_path)?;
        let project = database
            .project_by_path(&path.display().to_string())?
            .filter(|project| project.environment.as_deref() == Some(environment))
            .ok_or_else(|| {
                AppError::Invalid("Select the saved CLI pilot environment again.".into())
            })?;
        let contract = database
            .project_template_exact(&project.path)?
            .filter(|contract| is_cli_pilot(&contract.entry))
            .ok_or_else(|| AppError::Invalid("A reviewed CLI pilot source is required.".into()))?;
        let source = local_source::inspect(&path)?;
        validate_cli_pilot_checkout(&contract.entry, &path)?;
        let (workspace, workspace_region) = cli_pilot_workspace_keys(&contract.entry.id);
        let cleanup = if contract.entry.id == "pim-notifications-cli" {
            "AZD_PIM_REMOVE_TENANT_CONFIGURATION"
        } else {
            "AZD_CA_CLEANUP"
        };
        let keys = [
            "AZURE_TENANT_ID",
            "AZURE_SUBSCRIPTION_ID",
            "AZURE_LOCATION",
            "AZURE_RESOURCE_GROUP",
            workspace,
            workspace_region,
            "AZD_GUI_AZURE_CLOUD",
        ];
        let mut wanted = keys.to_vec();
        let mode = if contract.entry.id == "pim-notifications-cli" {
            "AZD_PIM_MODE"
        } else {
            "AZD_CA_POLICY_STATE"
        };
        let review_variable = if action == PilotAction::Down {
            cleanup
        } else {
            mode
        };
        wanted.push(review_variable);
        let values = read_environment_values(&path, environment, &wanted).ok_or_else(|| {
            AppError::Invalid("The saved pilot environment could not be read.".into())
        })?;
        let mut scope = BTreeMap::new();
        for key in keys {
            let value = values
                .get(key)
                .filter(|value| !value.is_empty())
                .ok_or_else(|| {
                    AppError::Invalid(format!(
                        "Save {key} in the selected pilot environment first."
                    ))
                })?;
            scope.insert(key, value.clone());
        }
        crate::execution_approval::validate_target(ExecutionTarget {
            tenant_id: Some(scope["AZURE_TENANT_ID"].clone()),
            subscription_id: Some(scope["AZURE_SUBSCRIPTION_ID"].clone()),
            location: Some(scope["AZURE_LOCATION"].clone()),
            resource_group: Some(scope["AZURE_RESOURCE_GROUP"].clone()),
        })?;
        if scope["AZD_GUI_AZURE_CLOUD"] != "AzureCloud" {
            return Err(AppError::Invalid(
                "The saved CLI pilot must target AzureCloud.".into(),
            ));
        }
        validate_cli_pilot_workspace(
            Some(&scope["AZURE_SUBSCRIPTION_ID"]),
            Some(&scope["AZURE_RESOURCE_GROUP"]),
            &scope[workspace],
            &scope[workspace_region],
        )?;
        let value = values
            .get(review_variable)
            .map(String::as_str)
            .unwrap_or_default();
        let valid = match (action, mode) {
            (PilotAction::Down, _) => matches!(
                value.to_ascii_lowercase().as_str(),
                "" | "true" | "false" | "1" | "0" | "yes" | "no"
            ),
            (_, "AZD_PIM_MODE") => matches!(value, "" | "plan" | "enforced"),
            _ => matches!(value, "" | "reportOnly" | "enabled"),
        };
        if !valid {
            return Err(AppError::Invalid(format!(
                "Review the saved value of {review_variable}."
            )));
        }
        scope.insert(review_variable, value.into());
        local_source::verify_for_path(&source, &path)?;
        Ok(Self {
            project_id: project.id,
            template_id: contract.entry.id,
            revision: contract.entry.commit,
            contract_digest: contract.digest,
            source,
            environment: environment.into(),
            action,
            scope,
        })
    }

    pub fn confirmation(&self) -> String {
        let scope = self
            .scope
            .iter()
            .map(|(key, value)| {
                format!(
                    "{key}: {}",
                    if value.is_empty() {
                        "unset (default)"
                    } else {
                        value
                    }
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let effect = match self.action {
            PilotAction::Up => "The template may create or change Azure resources and Entra configuration. Review its CLI prompts in the terminal.",
            PilotAction::Down => "The template may delete Azure resources in the environment's group and run its cleanup hooks. Verify the deletion scope and shared workspace before confirming the standard azd down prompt.",
        };
        format!(
            "Launch interactive azd {} for this reviewed project?\n\nProject: {}\nEnvironment: {}\nTemplate: {}\nSource pin: {}\nCurrent files: {}\n\n{}\n\n{}",
            self.action.command(), self.source.source_path, self.environment, self.template_id,
            self.revision, self.source.content_digest, scope, effect
        )
    }

    pub fn launch(self, database: &Database) -> AppResult<TerminalLaunch> {
        let project = database
            .project_by_path(&self.source.source_path)?
            .ok_or_else(|| {
                AppError::Invalid("The reviewed CLI pilot project is no longer registered.".into())
            })?;
        let mut handoff = describe(&project.path, Some(&self.environment))?;
        handoff.action = Some(self.action);
        handoff.command = format!(
            "azd {} --environment '{}'",
            self.action.command(),
            self.environment
        );
        let pwsh = resolve_system_executable("pwsh")?;
        let azd = resolve_system_executable("azd")?;
        let az = match self.action {
            PilotAction::Up => Some(resolve_system_executable("az")?),
            PilotAction::Down => None,
        };
        let script = self.script(&azd, az.as_deref());
        let encoded = STANDARD.encode(
            script
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<_>>(),
        );
        let candidates = pilot_providers(
            std::env::consts::OS,
            Path::new(&handoff.working_directory),
            &pwsh,
            &encoded,
        );
        record_launch(database, project, handoff, |handoff| {
            launch_candidates(
                handoff,
                candidates,
                |name| {
                    if name == "pwsh" {
                        Ok(pwsh.clone())
                    } else {
                        resolve_system_executable(name)
                    }
                },
                spawn,
            )
        })
    }

    fn script(&self, azd: &Path, az: Option<&Path>) -> String {
        let ps_literal = |value: &str| format!("'{}'", value.replace('\'', "''"));
        let scope = self
            .scope
            .iter()
            .map(|(key, value)| format!("    {key} = {}", ps_literal(value)))
            .collect::<Vec<_>>()
            .join("\n");
        let az = az.map_or_else(|| "$null".into(), |path| ps_literal(&shell_path(path)));
        let (workspace, region) = cli_pilot_workspace_keys(&self.template_id);
        format!(
            "& {{\nif ([Console]::IsInputRedirected) {{ throw 'Open an interactive terminal for this pilot.' }}\n$project = {}\n$environment = {}\n$azd = {}\n$az = {az}\n$action = {}\n$reviewed = @{{\n{scope}\n}}\n$workspaceKey = '{workspace}'\n$regionKey = '{region}'\n{}\n}}",
            ps_literal(&shell_path(Path::new(&self.source.source_path))),
            ps_literal(&self.environment), ps_literal(&shell_path(azd)),
            ps_literal(self.action.command()), include_str!("pilot.ps1")
        )
    }
}

fn pilot_providers(
    platform: &str,
    project: &Path,
    pwsh: &Path,
    encoded: &str,
) -> Vec<TerminalProvider> {
    let command: Vec<OsString> = [
        "-NoLogo",
        "-NoProfile",
        "-NoExit",
        "-EncodedCommand",
        encoded,
    ]
    .into_iter()
    .map(OsString::from)
    .collect();
    match platform {
        "windows" => vec![TerminalProvider { program: "pwsh", args: command }],
        "macos" => vec![TerminalProvider {
            program: "osascript",
            args: vec![
                "-e".into(),
                "on run argv\nset commandLine to (quoted form of (item 1 of argv)) & \" -NoLogo -NoProfile -NoExit -EncodedCommand \" & (quoted form of (item 2 of argv))\ntell application \"Terminal\"\nactivate\ndo script commandLine\nend tell\nend run".into(),
                pwsh.as_os_str().into(),
                encoded.into(),
            ],
        }],
        _ => providers(platform, project).into_iter().map(|mut provider| {
            match provider.program {
                "xdg-terminal-exec" | "gnome-terminal" => provider.args.push("--".into()),
                "x-terminal-emulator" | "konsole" => provider.args.push("-e".into()),
                "xfce4-terminal" => provider.args.push("--execute".into()),
                _ => {}
            }
            provider.args.push(pwsh.as_os_str().into());
            provider.args.extend(command.iter().cloned());
            provider
        }).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilot_actions_accept_only_fixed_interactive_azd_operations() {
        assert_eq!(
            serde_json::from_str::<PilotAction>("\"up\"").unwrap(),
            PilotAction::Up
        );
        assert_eq!(
            serde_json::from_str::<PilotAction>("\"down\"").unwrap(),
            PilotAction::Down
        );
        assert!(serde_json::from_str::<PilotAction>("\"down --force\"").is_err());
        assert!(serde_json::from_str::<PilotAction>("\"preview\"").is_err());
    }

    #[test]
    fn terminal_providers_receive_one_encoded_prompt_preserving_command() {
        let project = Path::new("/reviewed project");
        let pwsh = Path::new("/tools with spaces/pwsh");
        for platform in ["windows", "macos", "linux"] {
            for provider in pilot_providers(platform, project, pwsh, "encoded") {
                assert_eq!(
                    provider.args.last().unwrap().as_os_str(),
                    std::ffi::OsStr::new("encoded")
                );
                assert!(!provider
                    .args
                    .iter()
                    .any(|arg| arg.as_os_str() == std::ffi::OsStr::new("-NonInteractive")));
                if platform != "windows" {
                    assert_eq!(
                        provider
                            .args
                            .iter()
                            .filter(|arg| arg.as_os_str() == pwsh.as_os_str())
                            .count(),
                        1
                    );
                }
            }
        }
    }
}
