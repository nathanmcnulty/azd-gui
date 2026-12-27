use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Catalog {
    pub schema_version: String,
    pub id: String,
    pub title: String,
    pub entries: Vec<CatalogEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalCatalogPreview {
    pub catalog: Catalog,
    pub review_token: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSourceSummary {
    pub id: String,
    pub label: String,
    pub url: String,
    pub requires_review: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogEntry {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub description: String,
    pub repository: String,
    pub commit: String,
    #[serde(default)]
    pub subdirectory: Option<String>,
    pub tags: Vec<String>,
    pub platforms: Vec<String>,
    #[serde(default)]
    pub manifest: Option<TemplateManifest>,
    /// SHA-256 declared by an external catalog for its fetched manifest sidecar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_only: Option<bool>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub trusted: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogFile {
    pub schema_version: String,
    pub id: String,
    pub title: String,
    pub entries: Vec<CatalogFileEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogFileEntry {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub description: String,
    pub repository: String,
    pub commit: String,
    #[serde(default)]
    pub subdirectory: Option<String>,
    pub tags: Vec<String>,
    pub platforms: Vec<String>,
    #[serde(default)]
    pub manifest: Option<String>,
    #[serde(default)]
    pub manifest_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_only: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TemplateManifest {
    pub schema_version: String,
    #[serde(default)]
    pub minimum_azd_version: Option<String>,
    #[serde(default)]
    pub requires_interactive_terminal: bool,
    #[serde(default)]
    pub prerequisites: Vec<Prerequisite>,
    #[serde(default)]
    pub connections: Vec<ConnectionRequirement>,
    #[serde(default)]
    pub configuration: Configuration,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recommendation_profiles: Vec<RecommendationProfile>,
    #[serde(default)]
    pub permission_checks: Vec<PermissionCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_deployment: Option<crate::report_artifacts::ArtifactContract>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub application_ownership: Option<crate::application_ownership::Declaration>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecommendationProfile {
    pub id: String,
    pub title: String,
    pub description: String,
    pub values: std::collections::BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Prerequisite {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub minimum_version: Option<String>,
    pub required: bool,
    #[serde(default)]
    pub install_provider: Option<String>,
    #[serde(default)]
    pub install_id: Option<String>,
    #[serde(default)]
    pub documentation_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<FieldCondition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolStatus {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub minimum_version: Option<String>,
    pub required: bool,
    pub state: String,
    #[serde(default)]
    pub installed_version: Option<String>,
    #[serde(default)]
    pub executable_path: Option<String>,
    #[serde(default)]
    pub latest_version: Option<String>,
    #[serde(default)]
    pub update_available: bool,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub install_provider: Option<String>,
    #[serde(default)]
    pub install_id: Option<String>,
    #[serde(default)]
    pub documentation_url: Option<String>,
    #[serde(default)]
    pub install_command: Option<String>,
    pub can_install: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolInstallPlan {
    pub id: String,
    pub tool_name: String,
    pub provider: String,
    pub action: String,
    pub source: String,
    pub scope: String,
    pub destination: String,
    pub exact_version: String,
    pub command: String,
    pub documentation_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolInstallApprovalGrant {
    pub token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionRequirement {
    pub id: String,
    pub name: String,
    pub required: bool,
    #[serde(default)]
    pub scopes: Vec<String>,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<FieldCondition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_groups: Option<Vec<ScopeGroup>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScopeGroup {
    pub id: String,
    pub scopes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<FieldCondition>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionTarget {
    pub tenant_id: String,
    pub subscription_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionStatus {
    pub id: String,
    pub name: String,
    pub required: bool,
    pub reason: String,
    pub state: String,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub granted_scopes: Vec<String>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub azure_cloud: Option<String>,
    #[serde(default)]
    pub tenant_id: Option<String>,
    #[serde(default)]
    pub subscription_id: Option<String>,
    #[serde(default)]
    pub subscription_name: Option<String>,
    #[serde(default)]
    pub expires_on: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
    #[serde(default)]
    pub wrong_active_account: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AzureTenant {
    pub tenant_id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub default_domain: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AzureSubscription {
    pub id: String,
    pub name: String,
    pub tenant_id: String,
    #[serde(default)]
    pub tenant_display_name: Option<String>,
    #[serde(default)]
    pub tenant_default_domain: Option<String>,
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AzureLocation {
    pub name: String,
    pub display_name: String,
    #[serde(default)]
    pub regional_display_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AzureResourceGroup {
    pub name: String,
    pub location: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AzureDiscovery {
    pub provider: String,
    pub subscriptions: Vec<AzureSubscription>,
    pub tenants: Vec<AzureTenant>,
    pub locations: Vec<AzureLocation>,
    pub resource_groups: Vec<AzureResourceGroup>,
    #[serde(default)]
    pub selected_subscription_id: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Configuration {
    #[serde(default)]
    pub groups: Vec<ConfigurationGroup>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigurationGroup {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub condition: Option<FieldCondition>,
    pub fields: Vec<ConfigurationField>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FieldCondition {
    pub field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub equals: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_equals: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub includes: Option<String>,
}

impl<'de> Deserialize<'de> for FieldCondition {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let object = value
            .as_object()
            .ok_or_else(|| serde::de::Error::custom("Conditions must be objects."))?;
        let field = object
            .get("field")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| serde::de::Error::custom("Conditions need a field ID."))?;
        if object
            .keys()
            .any(|key| !matches!(key.as_str(), "field" | "equals" | "notEquals" | "includes"))
            || ["equals", "notEquals", "includes"]
                .iter()
                .filter(|key| object.contains_key(**key))
                .count()
                != 1
        {
            return Err(serde::de::Error::custom(
                "Conditions must declare exactly one comparison and no unknown properties.",
            ));
        }
        for key in ["equals", "notEquals"] {
            if object
                .get(key)
                .is_some_and(|value| !value.is_string() && !value.is_boolean())
            {
                return Err(serde::de::Error::custom(
                    "Equals conditions require a string or boolean comparison.",
                ));
            }
        }
        if object
            .get("includes")
            .is_some_and(|value| !value.is_string())
        {
            return Err(serde::de::Error::custom(
                "Includes conditions require a string comparison.",
            ));
        }
        Ok(Self {
            field: field.into(),
            equals: object.get("equals").cloned(),
            not_equals: object.get("notEquals").cloned(),
            includes: object
                .get("includes")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
        })
    }
}

#[derive(Debug, Clone)]
pub struct ConfigurationField {
    pub id: String,
    pub environment_variable: String,
    pub label: String,
    pub field_type: String,
    pub required: bool,
    pub sensitive: bool,
    pub help: Option<String>,
    pub placeholder: Option<String>,
    pub default: Option<serde_json::Value>,
    pub options: Vec<FieldOption>,
    pub pattern: Option<String>,
    pub condition: Option<FieldCondition>,
    pub lookup: Option<String>,
    pub validation_message: Option<String>,
    pub acknowledgement_provider: Option<crate::acknowledgement_provider::Declaration>,
    pub options_provider: Option<crate::options_provider::Declaration>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigurationFieldWire {
    pub id: String,
    pub environment_variable: String,
    pub label: String,
    #[serde(rename = "type")]
    pub field_type: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub sensitive: bool,
    #[serde(default)]
    pub help: Option<String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub default: Option<serde_json::Value>,
    #[serde(default)]
    pub options: Vec<FieldOption>,
    #[serde(default)]
    pub pattern: Option<String>,
    #[serde(default)]
    pub condition: Option<FieldCondition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lookup: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledgement_provider: Option<crate::acknowledgement_provider::Declaration>,
    #[serde(default)]
    pub options_provider: Option<crate::options_provider::Declaration>,
}

impl<'de> Deserialize<'de> for ConfigurationField {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        if value.get("type").and_then(serde_json::Value::as_str) == Some("acknowledgement") {
            if value.as_object().is_some_and(|object| {
                object.keys().any(|key| {
                    !matches!(
                        key.as_str(),
                        "id" | "environmentVariable"
                            | "label"
                            | "type"
                            | "required"
                            | "sensitive"
                            | "help"
                            | "condition"
                            | "validationMessage"
                            | "acknowledgementProvider"
                    )
                })
            }) {
                return Err(serde::de::Error::custom(
                    "Acknowledgement fields cannot declare unknown or unsupported properties.",
                ));
            }
            if value.get("help").is_some_and(|help| !help.is_string()) {
                return Err(serde::de::Error::custom(
                    "Acknowledgement help must be a string when supplied.",
                ));
            }
            for key in ["default", "options", "pattern", "placeholder", "lookup"] {
                if value.get(key).is_some() {
                    return Err(serde::de::Error::custom(format!(
                        "Acknowledgement fields cannot declare {key}."
                    )));
                }
            }
        }
        if let Some(message) = value.get("validationMessage") {
            if value.get("type").and_then(serde_json::Value::as_str) != Some("acknowledgement")
                || message.as_str().is_none_or(|message| message.is_empty())
            {
                return Err(serde::de::Error::custom(
                    "Only acknowledgement fields may declare a nonempty validationMessage.",
                ));
            }
        }
        if let Some(provider) = value.get("acknowledgementProvider") {
            if value.get("type").and_then(serde_json::Value::as_str) != Some("acknowledgement")
                || !provider.is_object()
            {
                return Err(serde::de::Error::custom(
                    "Only acknowledgement fields may declare an acknowledgement provider.",
                ));
            }
        }
        if let Some(provider) = value.get("optionsProvider") {
            let supported_type = matches!(
                value.get("type").and_then(serde_json::Value::as_str),
                Some("select" | "multiselect")
            );
            if !provider.is_object()
                || !supported_type
                || value.get("sensitive").and_then(serde_json::Value::as_bool) == Some(true)
                || ["options", "default", "lookup", "pattern", "condition"]
                    .iter()
                    .any(|key| value.get(key).is_some())
            {
                return Err(serde::de::Error::custom("Option providers require an unconditional, non-sensitive select or multiselect without static choices."));
            }
        }
        let field: ConfigurationFieldWire =
            serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(Self {
            id: field.id,
            environment_variable: field.environment_variable,
            label: field.label,
            field_type: field.field_type,
            required: field.required,
            sensitive: field.sensitive,
            help: field.help,
            placeholder: field.placeholder,
            default: field.default,
            options: field.options,
            pattern: field.pattern,
            condition: field.condition,
            lookup: field.lookup,
            validation_message: field.validation_message,
            acknowledgement_provider: field.acknowledgement_provider,
            options_provider: field.options_provider,
        })
    }
}

impl Serialize for ConfigurationField {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Preserve the exact legacy field layout and order for saved-contract digests.
        // New acknowledgement fields omit forbidden properties, including null defaults.
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("id", &self.id)?;
        map.serialize_entry("environmentVariable", &self.environment_variable)?;
        map.serialize_entry("label", &self.label)?;
        map.serialize_entry("type", &self.field_type)?;
        map.serialize_entry("required", &self.required)?;
        map.serialize_entry("sensitive", &self.sensitive)?;
        if self.field_type != "acknowledgement" || self.help.is_some() {
            map.serialize_entry("help", &self.help)?;
        }
        if self.field_type != "acknowledgement" {
            map.serialize_entry("placeholder", &self.placeholder)?;
        }
        if self.field_type != "acknowledgement" && self.options_provider.is_none() {
            map.serialize_entry("default", &self.default)?;
        }
        if self.field_type != "acknowledgement" && self.options_provider.is_none() {
            map.serialize_entry("options", &self.options)?;
        }
        if self.field_type != "acknowledgement" && self.options_provider.is_none() {
            map.serialize_entry("pattern", &self.pattern)?;
        }
        if let Some(provider) = &self.options_provider {
            map.serialize_entry("optionsProvider", provider)?;
        } else {
            map.serialize_entry("condition", &self.condition)?;
        }
        if let Some(value) = &self.lookup {
            map.serialize_entry("lookup", value)?;
        }
        if let Some(value) = &self.validation_message {
            map.serialize_entry("validationMessage", value)?;
        }
        if let Some(provider) = &self.acknowledgement_provider {
            map.serialize_entry("acknowledgementProvider", provider)?;
        }
        map.end()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityGroup {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SecurityGroupSearch {
    pub tenant_id: String,
    pub subscription_id: String,
    pub groups: Vec<SecurityGroup>,
    pub has_more: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldOption {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PermissionCheck {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub required: bool,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<FieldCondition>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionCheckRequest {
    pub checks: Vec<PermissionCheck>,
    pub tenant_id: String,
    pub subscription_id: String,
    #[serde(default)]
    pub required_graph_scopes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionCheckResult {
    pub id: String,
    pub name: String,
    pub provider: String,
    pub required: bool,
    pub description: String,
    pub state: String,
    pub detail: String,
    pub blocking: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub environment: Option<String>,
    #[serde(default)]
    pub template_id: Option<String>,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub last_operation: Option<String>,
    pub state: String,
}

/// The reviewed template contract, never the entered environment values.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectTemplateSnapshot {
    pub entry: CatalogEntry,
    pub digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEnvironment {
    #[serde(alias = "Name")]
    pub name: String,
    #[serde(default, alias = "DotEnvPath")]
    pub dot_env_path: String,
    #[serde(default, alias = "HasLocal")]
    pub has_local: bool,
    #[serde(default, alias = "HasRemote")]
    pub has_remote: bool,
    #[serde(default, alias = "IsDefault")]
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEnvironmentValue {
    pub name: String,
    #[serde(default)]
    pub value: Option<String>,
    pub is_set: bool,
    pub sensitive: bool,
    pub declared: bool,
    pub required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectEnvironmentValueInput {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub theme: ThemePreference,
    pub navigation_expanded: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: ThemePreference::System,
            navigation_expanded: true,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapData {
    pub catalog: Catalog,
    pub catalog_sources: Vec<CatalogSourceSummary>,
    pub tools: Vec<ToolStatus>,
    pub connections: Vec<ConnectionStatus>,
    pub projects: Vec<ProjectSummary>,
    pub settings: AppSettings,
    pub platform: String,
    pub app_version: String,
    pub is_native: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInspection {
    pub entry: CatalogEntry,
    pub source_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_binding: Option<LocalSourceBinding>,
    pub azure_yaml_found: bool,
    pub manifest_source: String,
    pub interactive_hooks: bool,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalSourceBinding {
    pub source_path: String,
    pub content_digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationEvent {
    pub operation_id: String,
    pub kind: String,
    pub state: String,
    pub timestamp: String,
    pub stream: String,
    pub level: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<OperationOutcome>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_binding: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OperationOutcome {
    pub resource_state: String,
    pub summary: String,
    pub guidance: String,
    pub retryable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogSource {
    pub id: String,
    pub label: String,
    pub url: String,
    pub trusted: bool,
    #[serde(default)]
    pub pinned_revision: Option<String>,
    #[serde(default)]
    pub accepted_catalog: Option<Catalog>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AcknowledgementProof {
    pub field_id: String,
    pub tenant_id: String,
    pub controlling_values: std::collections::BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<crate::acknowledgement_provider::Proof>,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionApprovalRequest {
    #[serde(default)]
    pub requirements: Option<crate::requirements::RequirementSnapshot>,
    pub action: String,
    pub project_path: String,
    pub environment: String,
    pub template_id: String,
    #[serde(default)]
    pub revision: Option<String>,
    #[serde(default)]
    pub snapshot_digest: Option<String>,
    #[serde(default)]
    pub source_binding: Option<LocalSourceBinding>,
    #[serde(default)]
    pub target: Option<ExecutionTarget>,
    #[serde(default)]
    pub acknowledgement_proofs: Vec<AcknowledgementProof>,
    #[serde(default)]
    pub acknowledgement_values: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionTarget {
    pub tenant_id: Option<String>,
    pub subscription_id: Option<String>,
    pub location: Option<String>,
    pub resource_group: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecutionApprovalGrant {
    pub token: String,
    pub project_path: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareDeploymentRequest {
    pub template_id: String,
    pub source_mode: String,
    pub execution_approval_token: String,
    pub reviewed_contract_digest: String,
    #[serde(default)]
    pub source_path: Option<String>,
    #[serde(default)]
    pub source_revision: Option<String>,
    #[serde(default)]
    pub source_binding: Option<LocalSourceBinding>,
    pub destination: String,
    pub environment: String,
    #[serde(default)]
    pub tenant: Option<String>,
    #[serde(default)]
    pub subscription: Option<String>,
    pub location: String,
    #[serde(default)]
    pub resource_group: Option<String>,
    #[serde(default)]
    pub environment_values: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub acknowledgement_proofs: Vec<AcknowledgementProof>,
}
