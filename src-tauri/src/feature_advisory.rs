//! Read-only comparison of two native effective requirement snapshots.
use crate::{
    deployment_receipt::{DeploymentReceiptRead, DeploymentReceiptState, ReceiptMode},
    error::{AppError, AppResult},
    evidence::EvidenceBindingState,
    models::{PermissionCheck, ProjectTemplateSnapshot},
    requirements::{resolve, RequirementSnapshot},
};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureAdvisory {
    pub delta: FeatureDelta,
    pub receipt: FeatureReceipt,
}

#[derive(Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum FeatureReceipt {
    Current {
        generated_at: String,
        mode: ReceiptMode,
    },
    Stale,
    Mismatch,
    LegacyUnbound,
    InsufficientContext,
    ContextChanged,
    NotFound,
    Unavailable,
}

impl From<DeploymentReceiptRead> for FeatureReceipt {
    fn from(result: DeploymentReceiptRead) -> Self {
        match (result.state, result.receipt) {
            (DeploymentReceiptState::Available, Some(receipt)) => match receipt.binding_state {
                EvidenceBindingState::Current => Self::Current {
                    generated_at: receipt.generated_at,
                    mode: receipt.mode,
                },
                EvidenceBindingState::Stale => Self::Stale,
                EvidenceBindingState::Mismatch => Self::Mismatch,
                EvidenceBindingState::LegacyUnbound => Self::LegacyUnbound,
                EvidenceBindingState::InsufficientContext => Self::InsufficientContext,
            },
            (DeploymentReceiptState::NotFound, _) => Self::NotFound,
            _ => Self::Unavailable,
        }
    }
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureDelta {
    pub added_scopes: Vec<FeatureScope>,
    pub removed_scopes: Vec<FeatureScope>,
    pub added_checks: Vec<PermissionCheck>,
    pub added_roles: Vec<FeatureRole>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureScope {
    pub provider: String,
    pub scope: String,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureRole {
    pub authority: &'static str,
    pub name: &'static str,
    pub principal: &'static str,
    pub scope: &'static str,
    pub source_path: &'static str,
}

fn reviewed_role_delta(
    contract: &ProjectTemplateSnapshot,
    field_id: &str,
    variable: &str,
) -> AppResult<Vec<FeatureRole>> {
    const PIN: &str = "1cbaf9064a6ac4c61dd175bf2f61ca08367de0ff";
    const PRINCIPAL: &str = "Automation account managed identity";
    const SETUP: &str = "automation-account/scripts/Setup-PostDeploy.ps1";
    let entry = &contract.entry;
    if entry.id != "maester-automation"
        || entry.commit != PIN
        || entry.repository != "https://github.com/nathanmcnulty/azd-maester"
        || entry.subdirectory.as_deref() != Some("automation-account")
        || entry.source.as_deref() != Some("bundled")
        || !entry.trusted
    {
        return Ok(vec![]);
    }
    let bundled = ProjectTemplateSnapshot::new(crate::catalog::entry_by_id("maester-automation")?)?;
    if contract.digest != bundled.digest {
        return Ok(vec![]);
    }

    // These source-reviewed declarations describe the template's requested roles.
    // Neither catalog input nor receipt contents can supply role data.
    let role = |authority, name, scope, source_path| FeatureRole {
        authority,
        name,
        principal: PRINCIPAL,
        scope,
        source_path,
    };
    Ok(match (field_id, variable) {
        ("includeWebApp", "INCLUDE_WEB_APP") => vec![role(
            "Azure RBAC",
            "Website Contributor",
            "Report App Service site",
            "automation-account/infra/vendor/Azd.MaesterReportWebApp/maester-report-webapp.bicep",
        )],
        ("includeExchange", "INCLUDE_EXCHANGE") => vec![
            role(
                "Exchange application role",
                "Exchange.ManageAsApp",
                "Exchange Online",
                SETUP,
            ),
            role(
                "Exchange RBAC",
                "View-Only Configuration",
                "Exchange Online",
                SETUP,
            ),
        ],
        ("includeTeams", "INCLUDE_TEAMS") => {
            vec![role(
                "Entra directory role",
                "Teams Reader",
                "Selected tenant",
                SETUP,
            )]
        }
        ("includeAzure", "INCLUDE_AZURE") => {
            vec![role(
                "Azure RBAC",
                "Reader",
                "Selected subscription by default, or each configured Azure check scope",
                SETUP,
            )]
        }
        _ => vec![],
    })
}

pub fn for_boolean(
    contract: &ProjectTemplateSnapshot,
    current: &RequirementSnapshot,
    field_id: &str,
) -> AppResult<FeatureDelta> {
    let field = contract
        .entry
        .manifest
        .iter()
        .flat_map(|manifest| &manifest.configuration.groups)
        .filter(|group| group.condition.is_none())
        .flat_map(|group| &group.fields)
        .find(|field| {
            field.id == field_id
                && field.field_type == "boolean"
                && field.condition.is_none()
                && !field.sensitive
        })
        .ok_or_else(|| AppError::Invalid("Select a supported Boolean feature.".into()))?;

    let requirements = &current.requirements;
    let added_roles = reviewed_role_delta(contract, &field.id, &field.environment_variable)?;
    // A display-only feature may change the template's behavior even when the
    // requirement contract declares no controller for it.
    if !requirements
        .controller_values
        .contains_key(&field.environment_variable)
    {
        return Ok(FeatureDelta {
            added_roles,
            ..FeatureDelta::default()
        });
    }
    let mut values = requirements
        .controller_values
        .clone()
        .into_iter()
        .collect::<HashMap<_, _>>();
    let mut evaluate = |enabled: bool| {
        values.insert(field.environment_variable.clone(), enabled.to_string());
        resolve(
            contract,
            &values,
            &requirements.environment,
            requirements.target.clone(),
        )
    };
    let without = evaluate(false)?;
    let with = evaluate(true)?;
    let mut delta = compare(&without, &with);
    delta.added_roles = added_roles;
    Ok(delta)
}

fn compare(without: &RequirementSnapshot, with: &RequirementSnapshot) -> FeatureDelta {
    let added_checks = with
        .requirements
        .permission_checks
        .iter()
        .filter(|check| {
            !without.requirements.permission_checks.iter().any(|before| {
                before.id == check.id
                    && before.provider == check.provider
                    && before.required == check.required
            })
        })
        .cloned()
        .collect();
    FeatureDelta {
        added_scopes: scope_difference(with, without),
        removed_scopes: scope_difference(without, with),
        added_checks,
        added_roles: vec![],
    }
}

fn requested_scopes(snapshot: &RequirementSnapshot) -> BTreeMap<(&str, String), &str> {
    let mut scopes = BTreeMap::new();
    for connection in &snapshot.requirements.connections {
        for scope in &connection.scopes {
            scopes
                .entry((connection.id.as_str(), scope.to_ascii_lowercase()))
                .or_insert(scope.as_str());
        }
    }
    scopes
}

fn scope_difference(
    proposed: &RequirementSnapshot,
    baseline: &RequirementSnapshot,
) -> Vec<FeatureScope> {
    let baseline = requested_scopes(baseline);
    requested_scopes(proposed)
        .into_iter()
        .filter(|(key, _)| !baseline.contains_key(key))
        .map(|((provider, _), scope)| FeatureScope {
            provider: provider.into(),
            scope: scope.into(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ExecutionTarget;
    use serde_json::json;
    fn contract() -> ProjectTemplateSnapshot {
        let mut entry = crate::catalog::entry_by_id("myworkid").unwrap();
        let mut manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../../src/lib/fixtures/conditional-requirements-v1.1.json"
        ))
        .unwrap();
        let groups = manifest["connections"][0]["scopeGroups"]
            .as_array_mut()
            .unwrap();
        groups.push(json!({
            "id": "optional-extra",
            "condition": { "field": "includeAzure", "equals": true },
            "scopes": ["Policy.ReadWrite.ConditionalAccess", "directory.read.all", "User.Read.All"]
        }));
        groups.push(json!({
            "id": "optional-off",
            "condition": { "field": "includeAzure", "equals": false },
            "scopes": ["Group.Read.All"]
        }));
        manifest["configuration"]["groups"][0]["fields"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "id": "unmodeled", "environmentVariable": "UNMODELED", "label": "Unmodeled",
                "type": "boolean", "default": false
            }));
        entry.manifest = Some(serde_json::from_value(manifest).unwrap());
        ProjectTemplateSnapshot::new(entry).unwrap()
    }

    #[test]
    fn compares_native_scopes_case_insensitively_and_preserves_other_controllers() {
        let contract = contract();
        let snapshot = resolve(
            &contract,
            &HashMap::from([("MODE".into(), "enforced".into())]),
            "dev",
            ExecutionTarget {
                tenant_id: None,
                subscription_id: None,
                location: None,
                resource_group: None,
            },
        )
        .unwrap();
        assert_eq!(
            snapshot.requirements.controller_values["INCLUDE_AZURE"],
            "false"
        );
        let delta = for_boolean(&contract, &snapshot, "includeAzure").unwrap();
        assert_eq!(delta.added_scopes.len(), 1);
        assert_eq!(delta.added_scopes[0].scope, "User.Read.All");
        assert_eq!(delta.added_scopes[0].provider, "graphPowerShell");
        assert_eq!(delta.removed_scopes.len(), 1);
        assert_eq!(delta.removed_scopes[0].scope, "Group.Read.All");
        assert_eq!(delta.added_checks.len(), 1);
        assert_eq!(delta.added_checks[0].id, "azure-subscription-access");

        let unknown = for_boolean(&contract, &snapshot, "unmodeled").unwrap();
        assert!(unknown.added_scopes.is_empty() && unknown.added_checks.is_empty());
        assert!(for_boolean(&contract, &snapshot, "mode").is_err());
    }
    #[test]
    fn shows_reviewed_role_deltas_for_each_pinned_maester_feature() {
        let contract = ProjectTemplateSnapshot::new(
            crate::catalog::entry_by_id("maester-automation").unwrap(),
        )
        .unwrap();
        let snapshot = resolve(
            &contract,
            &HashMap::new(),
            "dev",
            ExecutionTarget {
                tenant_id: None,
                subscription_id: None,
                location: None,
                resource_group: None,
            },
        )
        .unwrap();
        for (field, roles) in [
            ("includeWebApp", vec!["Website Contributor"]),
            (
                "includeExchange",
                vec!["Exchange.ManageAsApp", "View-Only Configuration"],
            ),
            ("includeTeams", vec!["Teams Reader"]),
            ("includeAzure", vec!["Reader"]),
        ] {
            let delta = for_boolean(&contract, &snapshot, field).unwrap();
            assert_eq!(
                delta
                    .added_roles
                    .iter()
                    .map(|role| role.name)
                    .collect::<Vec<_>>(),
                roles
            );
            assert!(delta
                .added_roles
                .iter()
                .all(|role| role.principal == "Automation account managed identity"));
        }
    }

    #[test]
    fn cannot_use_role_evidence_with_an_altered_manifest_or_another_revision() {
        let entry = crate::catalog::entry_by_id("maester-automation").unwrap();
        let mut revision = entry.clone();
        revision.commit = "a".repeat(40);
        let mut altered = entry;
        altered.manifest.as_mut().unwrap().permission_checks.clear();
        for variant in [revision, altered] {
            let contract = ProjectTemplateSnapshot::new(variant).unwrap();
            let snapshot = resolve(
                &contract,
                &HashMap::new(),
                "dev",
                ExecutionTarget {
                    tenant_id: None,
                    subscription_id: None,
                    location: None,
                    resource_group: None,
                },
            )
            .unwrap();
            assert!(for_boolean(&contract, &snapshot, "includeWebApp")
                .unwrap()
                .added_roles
                .is_empty());
        }
    }
}
