use crate::{
    error::{AppError, AppResult},
    models::{
        CatalogEntry, ConfigurationField, FieldCondition, Prerequisite, ProjectTemplateSnapshot,
        TemplateManifest,
    },
    permissions,
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

const MAX_SNAPSHOT_BYTES: usize = 600_000;

pub(crate) fn is_standard_environment_variable(name: &str) -> bool {
    matches!(
        name,
        "AZURE_ENV_NAME"
            | "AZURE_TENANT_ID"
            | "AZURE_SUBSCRIPTION_ID"
            | "AZURE_LOCATION"
            | "AZURE_RESOURCE_GROUP"
    )
}

pub(crate) fn validate(manifest: &TemplateManifest) -> AppResult<()> {
    if !matches!(manifest.schema_version.as_str(), "1.0" | "1.1" | "1.2") {
        return Err(AppError::Invalid(
            "Unsupported template manifest version.".into(),
        ));
    }
    permissions::validate(&manifest.permission_checks)?;
    if let Some(contract) = &manifest.post_deployment {
        crate::report_artifacts::validate(contract)?;
    }
    let mut groups = HashSet::new();
    let mut fields = HashMap::new();
    let mut variables = HashSet::new();
    for group in &manifest.configuration.groups {
        if group.id.is_empty() || !groups.insert(group.id.as_str()) {
            return Err(AppError::Invalid(
                "Template group IDs must be nonempty and unique.".into(),
            ));
        }
        for field in &group.fields {
            if field.options_provider.is_some()
                && (manifest.schema_version != "1.2" || group.condition.is_some())
            {
                return Err(AppError::Invalid(
                    "Option provider fields require manifest version 1.2 and an unconditional group.".into(),
                ));
            }
            let reserved_id = [
                "sourceMode",
                "sourcePath",
                "projectPath",
                "environmentName",
                "tenantId",
                "subscriptionId",
                "location",
                "resourceGroup",
            ]
            .iter()
            .any(|id| field.id.eq_ignore_ascii_case(id));
            if reserved_id
                || field.id.len() > 128
                || !field.id.starts_with(|c: char| c.is_ascii_alphabetic())
                || !field
                    .id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                return Err(AppError::Invalid(
                    "Template field IDs cannot replace wizard target or source fields.".into(),
                ));
            }
            if field.id.is_empty()
                || fields.insert(field.id.as_str(), field).is_some()
                || !variables.insert(field.environment_variable.as_str())
            {
                return Err(AppError::Invalid(
                    "Template field IDs and environment variables must be unique.".into(),
                ));
            }
            if is_standard_environment_variable(&field.environment_variable)
                || field.environment_variable.len() > 128
                || !field
                    .environment_variable
                    .starts_with(|c: char| c.is_ascii_uppercase())
                || !field
                    .environment_variable
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
            {
                return Err(AppError::Invalid(
                    "Template fields must declare valid non-reserved environment variables.".into(),
                ));
            }
            if !matches!(
                field.field_type.as_str(),
                "text"
                    | "acknowledgement"
                    | "secret"
                    | "boolean"
                    | "select"
                    | "multiselect"
                    | "tenant"
                    | "subscription"
                    | "location"
                    | "resourceGroup"
                    | "entraObject"
            ) {
                return Err(AppError::Invalid("Unsupported template field type.".into()));
            }
            if let Some(lookup) = &field.lookup {
                if lookup != "securityGroup" || field.sensitive || field.field_type != "entraObject"
                {
                    return Err(AppError::Invalid(
                        "Only non-sensitive entraObject fields may use the securityGroup lookup."
                            .into(),
                    ));
                }
            }
            let mut options = HashSet::new();
            if field
                .options
                .iter()
                .any(|option| !options.insert(option.value.as_str()))
            {
                return Err(AppError::Invalid(
                    "Template option values must be unique.".into(),
                ));
            }
            if field.field_type == "multiselect"
                && field
                    .options
                    .iter()
                    .any(|option| option.value.contains(','))
            {
                return Err(AppError::Invalid(
                    "Multiselect values cannot contain commas.".into(),
                ));
            }
        }
    }
    for group in &manifest.configuration.groups {
        validate_condition(group.condition.as_ref(), &fields)?;
        for field in &group.fields {
            validate_condition(field.condition.as_ref(), &fields)?;
        }
    }
    crate::acknowledgements::validate_manifest(manifest)?;
    crate::application_ownership::review_profile::validate(manifest)?;
    if let Some(declaration) = &manifest.application_ownership {
        declaration.validate(manifest)?;
    }
    for prerequisite in &manifest.prerequisites {
        validate_requirement_condition(prerequisite.condition.as_ref(), manifest)?;
    }
    let mut connection_ids = HashSet::new();
    for connection in &manifest.connections {
        if manifest.schema_version != "1.0"
            && (!matches!(
                connection.id.as_str(),
                "azd" | "azureCli" | "azPowerShell" | "graphPowerShell"
            ) || !connection_ids.insert(&connection.id))
        {
            return Err(AppError::Invalid(
                "Manifest 1.1 and later connections must have unique registered provider IDs."
                    .into(),
            ));
        }
        validate_requirement_condition(connection.condition.as_ref(), manifest)?;
        if let Some(groups) = &connection.scope_groups {
            if manifest.schema_version == "1.0" || connection.id != "graphPowerShell" {
                return Err(AppError::Invalid(
                    "Conditional Graph scope groups require manifest version 1.1 or later and the Graph PowerShell connection.".into(),
                ));
            }
            if groups.len() > 32 {
                return Err(AppError::Invalid("Too many Graph scope groups.".into()));
            }
            let mut ids = HashSet::new();
            for group in groups {
                if group.id.is_empty()
                    || group.id.len() > 64
                    || !group
                        .id
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'-')
                    || !ids.insert(&group.id)
                    || group.scopes.is_empty()
                    || group.scopes.len() > 64
                    || group.scopes.iter().any(|scope| !valid_scope(scope))
                    || group.scopes.iter().collect::<HashSet<_>>().len() != group.scopes.len()
                {
                    return Err(AppError::Invalid("Invalid Graph scope group.".into()));
                }
                validate_requirement_condition(group.condition.as_ref(), manifest)?;
            }
        }
        if manifest.schema_version != "1.0"
            && (connection.scopes.len() > 64
                || connection.scopes.iter().any(|scope| !valid_scope(scope))
                || connection.scopes.iter().collect::<HashSet<_>>().len()
                    != connection.scopes.len())
        {
            return Err(AppError::Invalid("Invalid connection scopes.".into()));
        }
    }
    for check in &manifest.permission_checks {
        validate_requirement_condition(check.condition.as_ref(), manifest)?;
    }
    let mut profiles = HashSet::new();
    for profile in &manifest.recommendation_profiles {
        if profile.id.is_empty()
            || profile.id.len() > 128
            || !profile.id.starts_with(|c: char| c.is_ascii_alphabetic())
            || !profile
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            || profile.title.trim().is_empty()
            || profile.description.trim().is_empty()
            || !profiles.insert(profile.id.as_str())
        {
            return Err(AppError::Invalid(
                "Recommendation profile IDs and descriptions must be nonempty and unique.".into(),
            ));
        }
        for (field_id, value) in &profile.values {
            let field = fields.get(field_id.as_str()).ok_or_else(|| {
                AppError::Invalid("Recommendation profiles must reference declared fields.".into())
            })?;
            validate_recommendation_value(field, value)?;
        }
    }
    Ok(())
}

fn validate_recommendation_value(
    field: &ConfigurationField,
    value: &serde_json::Value,
) -> AppResult<()> {
    if field.sensitive || field.field_type == "secret" {
        return Err(AppError::Invalid(
            "Recommendation profiles cannot set sensitive fields.".into(),
        ));
    }
    let valid = match field.field_type.as_str() {
        "boolean" => value.is_boolean(),
        "multiselect" => value.as_array().is_some_and(|values| {
            let options = field
                .options
                .iter()
                .map(|option| option.value.as_str())
                .collect::<HashSet<_>>();
            values
                .iter()
                .all(|item| item.as_str().is_some_and(|item| options.contains(item)))
        }),
        "select" => value
            .as_str()
            .is_some_and(|item| field.options.iter().any(|option| option.value == item)),
        "tenant" | "subscription" | "entraObject" => value.as_str().is_some_and(is_uuid),
        "location" => value.as_str().is_some_and(|item| {
            !item.is_empty() && item.len() <= 64 && item.chars().all(|c| c.is_ascii_alphanumeric())
        }),
        "resourceGroup" => value.as_str().is_some_and(|item| {
            !item.is_empty()
                && item.len() <= 90
                && !item.ends_with('.')
                && item
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '(' | ')' | '-'))
        }),
        "text" => value.is_string(),
        _ => false,
    };
    if valid {
        if let (Some(pattern), Some(value)) = (field.pattern.as_deref(), value.as_str()) {
            let pattern = regex::Regex::new(pattern).map_err(|_| {
                AppError::Invalid(
                    "Recommendation field patterns must use supported native regular expressions."
                        .into(),
                )
            })?;
            if !value.is_empty() && !pattern.is_match(value) {
                return Err(AppError::Invalid(format!(
                    "Recommendation profile value for '{}' does not match its validation rule.",
                    field.id
                )));
            }
        }
        Ok(())
    } else {
        Err(AppError::Invalid(format!(
            "Recommendation profile value for '{}' does not match its field type.",
            field.id
        )))
    }
}

fn is_uuid(value: &str) -> bool {
    let groups = [8, 4, 4, 4, 12];
    let mut parts = value.split('-');
    groups.iter().all(|length| {
        parts.next().is_some_and(|part| {
            part.len() == *length && part.chars().all(|c| c.is_ascii_hexdigit())
        })
    }) && parts.next().is_none()
        && value
            .chars()
            .any(|character| character != '-' && character != '0')
}

fn validate_condition(
    condition: Option<&FieldCondition>,
    fields: &HashMap<&str, &ConfigurationField>,
) -> AppResult<()> {
    let Some(condition) = condition else {
        return Ok(());
    };
    let field = fields
        .get(condition.field.as_str())
        .ok_or_else(|| AppError::Invalid("A condition references an undeclared field.".into()))?;
    if field.options_provider.is_some() {
        return Err(AppError::Invalid(
            "Conditions cannot depend on option provider fields.".into(),
        ));
    }
    if field.sensitive || field.field_type == "secret" {
        return Err(AppError::Invalid(
            "Conditions cannot depend on sensitive fields.".into(),
        ));
    }
    if usize::from(condition.equals.is_some())
        + usize::from(condition.not_equals.is_some())
        + usize::from(condition.includes.is_some())
        != 1
    {
        return Err(AppError::Invalid(
            "Conditions must specify exactly one comparison.".into(),
        ));
    }
    if condition
        .equals
        .as_ref()
        .or(condition.not_equals.as_ref())
        .is_some_and(|value| !value.is_string() && !value.is_boolean())
    {
        return Err(AppError::Invalid(
            "Conditions require scalar string or boolean comparisons.".into(),
        ));
    }
    if condition.includes.is_some() && field.field_type != "multiselect" {
        return Err(AppError::Invalid(
            "Includes conditions require a multiselect field.".into(),
        ));
    }
    Ok(())
}

fn requirement_controller<'a>(
    manifest: &'a TemplateManifest,
    condition: &FieldCondition,
) -> AppResult<&'a ConfigurationField> {
    for group in &manifest.configuration.groups {
        if let Some(field) = group
            .fields
            .iter()
            .find(|field| field.id == condition.field)
        {
            if group.condition.is_some() || field.condition.is_some() {
                return Err(AppError::Invalid(
                    "Requirement conditions cannot depend on conditional controller fields.".into(),
                ));
            }
            return Ok(field);
        }
    }
    Err(AppError::Invalid(
        "A requirement condition references an undeclared field.".into(),
    ))
}

fn valid_scope(scope: &str) -> bool {
    !scope.is_empty()
        && scope.len() <= 512
        && scope
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ":/._-".contains(c))
}

fn validate_requirement_condition(
    condition: Option<&FieldCondition>,
    manifest: &TemplateManifest,
) -> AppResult<()> {
    let Some(condition) = condition else {
        return Ok(());
    };
    if condition.not_equals.is_some() || condition.includes.is_some() {
        return Err(AppError::Invalid(
            "Requirement conditions support only equals comparisons.".into(),
        ));
    }
    let field = requirement_controller(manifest, condition)?;
    if field.sensitive || !matches!(field.field_type.as_str(), "boolean" | "select") {
        return Err(AppError::Invalid(
            "Requirement conditions must depend on non-sensitive boolean or select fields.".into(),
        ));
    }
    if field.field_type == "select" {
        let expected = condition
            .equals
            .as_ref()
            .and_then(serde_json::Value::as_str);
        let default = field.default.as_ref().and_then(serde_json::Value::as_str);
        let declared = |value: Option<&str>| {
            value.is_some_and(|value| {
                !value.is_empty() && field.options.iter().any(|option| option.value == value)
            })
        };
        let mut options = HashSet::new();
        if manifest.schema_version == "1.0"
            || !declared(expected)
            || !declared(default)
            || field.options.len() > 128
            || field.options.iter().any(|option| {
                option.value.is_empty()
                    || option.value.len() > 128
                    || option.value.chars().any(char::is_control)
                    || !options.insert(&option.value)
            })
        {
            return Err(AppError::Invalid(
                "Select requirement conditions need manifest version 1.1 or later and declared comparison/default options.".into(),
            ));
        }
        return Ok(());
    }
    if !matches!(field.default, Some(serde_json::Value::Bool(_)))
        || !matches!(condition.equals, Some(serde_json::Value::Bool(_)))
    {
        return Err(AppError::Invalid(
            "Boolean requirement controllers need a boolean comparison and default.".into(),
        ));
    }
    Ok(())
}

pub(crate) fn requirement_condition_matches(
    manifest: &TemplateManifest,
    condition: Option<&FieldCondition>,
    environment_values: &HashMap<String, String>,
) -> AppResult<bool> {
    let Some(condition) = condition else {
        return Ok(true);
    };
    let field = requirement_controller(manifest, condition)?;
    if field.field_type == "select" {
        let value = environment_values
            .get(&field.environment_variable)
            .map(String::as_str)
            .or_else(|| field.default.as_ref().and_then(serde_json::Value::as_str));
        if !value.is_some_and(|value| field.options.iter().any(|option| option.value == value)) {
            return Err(AppError::Invalid(
                "Invalid saved requirement selection.".into(),
            ));
        }
        return Ok(value
            == condition
                .equals
                .as_ref()
                .and_then(serde_json::Value::as_str));
    }
    let default = field
        .default
        .as_ref()
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| {
            AppError::Invalid(
                "Requirement controller fields must declare a boolean default.".into(),
            )
        })?;
    let value = match environment_values.get(&field.environment_variable) {
        Some(value) => match value.as_str() {
            "true" => true,
            "false" => false,
            _ => {
                return Err(AppError::Invalid(format!(
                    "Requirement controller value must be true or false: {}",
                    field.environment_variable
                )))
            }
        },
        None => default,
    };
    let expected = condition
        .equals
        .as_ref()
        .and_then(serde_json::Value::as_bool)
        .ok_or_else(|| {
            AppError::Invalid("Requirement conditions must compare a boolean equals value.".into())
        })?;
    Ok(value == expected)
}

fn requirement_conditions(manifest: &TemplateManifest) -> Vec<&FieldCondition> {
    manifest
        .prerequisites
        .iter()
        .filter_map(|item| item.condition.as_ref())
        .chain(
            manifest
                .connections
                .iter()
                .filter_map(|item| item.condition.as_ref()),
        )
        .chain(
            manifest
                .connections
                .iter()
                .flat_map(|item| item.scope_groups.iter().flatten())
                .filter_map(|group| group.condition.as_ref()),
        )
        .chain(
            manifest
                .permission_checks
                .iter()
                .filter_map(|item| item.condition.as_ref()),
        )
        .collect()
}

pub(crate) fn validate_requirement_value_keys(
    manifest: &TemplateManifest,
    environment_values: &HashMap<String, String>,
) -> AppResult<()> {
    validate(manifest)?;
    let mut controllers = HashSet::new();
    for condition in requirement_conditions(manifest) {
        validate_requirement_condition(Some(condition), manifest)?;
        // Resolve every controller here, including controllers used only by a
        // connection or permission check. Tool evaluation must not make a
        // malformed value appear harmless just because no prerequisite uses it.
        requirement_condition_matches(manifest, Some(condition), environment_values)?;
        controllers.insert(
            requirement_controller(manifest, condition)?
                .environment_variable
                .as_str(),
        );
    }
    if environment_values
        .keys()
        .any(|key| !controllers.contains(key.as_str()))
    {
        return Err(AppError::Invalid(
            "Only declared requirement-controller environment values may be evaluated.".into(),
        ));
    }
    Ok(())
}

pub(crate) fn effective_prerequisites(
    manifest: &TemplateManifest,
    environment_values: &HashMap<String, String>,
) -> AppResult<Vec<Prerequisite>> {
    validate_requirement_value_keys(manifest, environment_values)?;
    let mut effective = Vec::new();
    for requirement in &manifest.prerequisites {
        if requirement_condition_matches(
            manifest,
            requirement.condition.as_ref(),
            environment_values,
        )? {
            effective.push(requirement.clone());
        }
    }
    Ok(effective)
}

pub(crate) fn requirement_controller_variables(
    manifest: &TemplateManifest,
) -> AppResult<Vec<String>> {
    let mut variables = HashSet::new();
    for condition in requirement_conditions(manifest) {
        validate_requirement_condition(Some(condition), manifest)?;
        variables.insert(
            requirement_controller(manifest, condition)?
                .environment_variable
                .clone(),
        );
    }
    let mut variables = variables.into_iter().collect::<Vec<_>>();
    variables.sort();
    Ok(variables)
}

pub(crate) fn normalized_requirement_values(
    manifest: &TemplateManifest,
    supplied: &HashMap<String, String>,
) -> AppResult<std::collections::BTreeMap<String, String>> {
    validate_requirement_value_keys(manifest, supplied)?;
    let mut values = std::collections::BTreeMap::new();
    for condition in requirement_conditions(manifest) {
        let field = requirement_controller(manifest, condition)?;
        let value = supplied
            .get(&field.environment_variable)
            .cloned()
            .unwrap_or_else(|| match field.default.as_ref() {
                Some(serde_json::Value::Bool(value)) => value.to_string(),
                Some(serde_json::Value::String(value)) => value.clone(),
                _ => unreachable!("validated requirement controller default"),
            });
        values.insert(field.environment_variable.clone(), value);
    }
    Ok(values)
}

pub(crate) fn effective_connections(
    manifest: &TemplateManifest,
    values: &HashMap<String, String>,
) -> AppResult<Vec<crate::models::ConnectionRequirement>> {
    validate_requirement_value_keys(manifest, values)?;
    let mut result = Vec::new();
    for connection in &manifest.connections {
        if !requirement_condition_matches(manifest, connection.condition.as_ref(), values)? {
            continue;
        }
        let mut effective = connection.clone();
        for group in connection.scope_groups.iter().flatten() {
            if requirement_condition_matches(manifest, group.condition.as_ref(), values)? {
                effective.scopes.extend(group.scopes.iter().cloned());
            }
        }
        effective
            .scopes
            .sort_by_key(|scope| (scope.to_ascii_lowercase(), scope.clone()));
        effective.scopes.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        effective.scope_groups = None;
        result.push(effective);
    }
    Ok(result)
}

pub(crate) fn effective_permission_checks(
    manifest: &TemplateManifest,
    values: &HashMap<String, String>,
) -> AppResult<Vec<crate::models::PermissionCheck>> {
    validate_requirement_value_keys(manifest, values)?;
    manifest
        .permission_checks
        .iter()
        .filter_map(|check| {
            match requirement_condition_matches(manifest, check.condition.as_ref(), values) {
                Ok(true) => Some(Ok(check.clone())),
                Ok(false) => None,
                Err(error) => Some(Err(error)),
            }
        })
        .collect()
}

fn digest(entry: &CatalogEntry) -> AppResult<String> {
    let bytes = serde_json::to_vec(entry)?;
    if bytes.len() > MAX_SNAPSHOT_BYTES {
        return Err(AppError::Invalid(
            "Template snapshot exceeds its size limit.".into(),
        ));
    }
    Ok(hex::encode(Sha256::digest(bytes)))
}

impl ProjectTemplateSnapshot {
    pub(crate) fn new(mut entry: CatalogEntry) -> AppResult<Self> {
        if let Some(manifest) = &mut entry.manifest {
            validate(manifest)?;
            // Even template-authored sensitive defaults do not belong in project state.
            for field in manifest
                .configuration
                .groups
                .iter_mut()
                .flat_map(|group| &mut group.fields)
            {
                if field.sensitive || field.field_type == "secret" {
                    field.default = None;
                }
            }
        }
        Ok(Self {
            digest: digest(&entry)?,
            entry,
        })
    }

    pub(crate) fn validate_binding(
        &self,
        template_id: Option<&str>,
        revision: Option<&str>,
    ) -> AppResult<()> {
        let expected_revision =
            (self.entry.commit != "local").then_some(self.entry.commit.as_str());
        if template_id != Some(self.entry.id.as_str())
            || revision != expected_revision
            || self.digest != digest(&self.entry)?
        {
            return Err(AppError::Invalid("The saved template contract does not match this project. Inspect the source again.".into()));
        }
        if let Some(manifest) = &self.entry.manifest {
            validate(manifest)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn conditional_manifest() -> TemplateManifest {
        serde_json::from_value(json!({
            "schemaVersion": "1.0",
            "configuration": {
                "groups": [{
                    "id": "options",
                    "title": "Options",
                    "fields": [{
                        "id": "includeExchange",
                        "environmentVariable": "INCLUDE_EXCHANGE",
                        "label": "Include Exchange",
                        "type": "boolean",
                        "default": true
                    }]
                }]
            },
            "prerequisites": [{
                "id": "exchange-online-management",
                "name": "ExchangeOnlineManagement",
                "kind": "powershellModule",
                "required": true,
                "installProvider": "manual",
                "installId": "ExchangeOnlineManagement",
                "condition": {"field": "includeExchange", "equals": true}
            }],
            "connections": [{
                "id": "exchange-connection",
                "name": "Exchange connection",
                "required": true,
                "reason": "Runs Exchange checks.",
                "condition": {"field": "includeExchange", "equals": true}
            }],
            "permissionChecks": [{
                "id": "graph-directory-read",
                "name": "Directory read",
                "provider": "graph",
                "required": true,
                "description": "Reads directory objects.",
                "condition": {"field": "includeExchange", "equals": true}
            }]
        }))
        .unwrap()
    }

    #[test]
    fn condition_roundtrip_preserves_only_the_declared_comparison() {
        let value = json!({"field":"components", "includes":"worker"});
        let condition: FieldCondition = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(serde_json::to_value(condition).unwrap(), value);
    }

    #[test]
    fn prerequisite_conditions_use_defaults_and_explicit_values() {
        let manifest = conditional_manifest();
        validate(&manifest).unwrap();
        assert_eq!(
            effective_prerequisites(&manifest, &HashMap::new())
                .unwrap()
                .len(),
            1
        );
        let disabled = HashMap::from([("INCLUDE_EXCHANGE".into(), "false".into())]);
        assert!(effective_prerequisites(&manifest, &disabled)
            .unwrap()
            .is_empty());
    }
    #[test]
    fn requirement_controller_values_fail_closed_even_without_a_prerequisite() {
        let mut manifest = conditional_manifest();
        manifest.prerequisites.clear();
        let invalid = HashMap::from([("INCLUDE_EXCHANGE".into(), "TRUE".into())]);

        let error = effective_prerequisites(&manifest, &invalid)
            .unwrap_err()
            .to_string();
        assert!(error.contains("true or false"));
        assert!(effective_prerequisites(
            &manifest,
            &HashMap::from([("UNDECLARED".into(), "true".into())])
        )
        .is_err());
    }

    #[test]
    fn rejects_unsafe_or_ambiguous_requirement_conditions() {
        let mut manifest = conditional_manifest();
        manifest.prerequisites[0]
            .condition
            .as_mut()
            .unwrap()
            .not_equals = Some(json!(false));
        assert!(validate(&manifest).is_err());

        let mut manifest = conditional_manifest();
        manifest.configuration.groups[0].condition = Some(FieldCondition {
            field: "includeExchange".into(),
            equals: Some(json!(true)),
            not_equals: None,
            includes: None,
        });
        assert!(validate(&manifest).is_err());

        let mut manifest = conditional_manifest();
        manifest.configuration.groups[0].fields[0].condition = Some(FieldCondition {
            field: "includeExchange".into(),
            equals: Some(json!(true)),
            not_equals: None,
            includes: None,
        });
        assert!(validate(&manifest).is_err());

        let mut manifest = conditional_manifest();
        manifest.configuration.groups[0].fields[0].default = None;
        assert!(validate(&manifest).is_err());

        let mut manifest = conditional_manifest();
        manifest.configuration.groups[0].fields[0].sensitive = true;
        assert!(validate(&manifest).is_err());
    }

    #[test]
    fn absent_requirement_conditions_preserve_legacy_snapshot_contracts() {
        let entry = crate::catalog::entry_by_id("myworkid").unwrap();
        let serialized = serde_json::to_value(&entry).unwrap();
        assert!(serialized
            .pointer("/manifest/prerequisites/0/condition")
            .is_none());
        assert!(serialized
            .pointer("/manifest/connections/0/condition")
            .is_none());
        assert!(serialized
            .pointer("/manifest/permissionChecks/0/condition")
            .is_none());

        let legacy: CatalogEntry = serde_json::from_value(serialized).unwrap();
        assert_eq!(digest(&entry).unwrap(), digest(&legacy).unwrap());
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        let value = serde_json::to_value(&snapshot).unwrap();
        for requirements in ["prerequisites", "connections", "permissionChecks"] {
            for requirement in value["entry"]["manifest"][requirements].as_array().unwrap() {
                assert!(requirement.get("condition").is_none());
            }
        }
        let reopened: ProjectTemplateSnapshot = serde_json::from_value(value).unwrap();
        reopened
            .validate_binding(Some(&snapshot.entry.id), Some(&snapshot.entry.commit))
            .unwrap();
    }

    #[test]
    fn validates_all_bundled_contracts() {
        for entry in crate::catalog::bundled_catalog().unwrap().entries {
            validate(entry.manifest.as_ref().unwrap()).unwrap();
        }
    }

    #[test]
    fn rejects_ambiguous_fields_and_sensitive_conditions() {
        let mut manifest = crate::catalog::entry_by_id("maester-automation")
            .unwrap()
            .manifest
            .unwrap();
        manifest.configuration.groups[0].fields[0].sensitive = true;
        assert!(validate(&manifest).is_err());
        manifest.configuration.groups[0].fields[0].sensitive = false;
        let duplicate = manifest.configuration.groups[0].fields[0].clone();
        manifest.configuration.groups[0].fields.push(duplicate);
        assert!(validate(&manifest).is_err());
    }

    #[test]
    fn security_group_lookup_is_limited_to_non_sensitive_entra_object_fields() {
        let mut manifest = crate::catalog::entry_by_id("myworkid")
            .unwrap()
            .manifest
            .unwrap();

        manifest.configuration.groups[0].fields[0].field_type = "entraObject".into();
        manifest.configuration.groups[0].fields[0].sensitive = false;
        manifest.configuration.groups[0].fields[0].lookup = Some("securityGroup".into());
        validate(&manifest).unwrap();

        manifest.configuration.groups[0].fields[0].lookup = Some("unknownDirectoryObject".into());
        assert!(validate(&manifest).is_err());
        manifest.configuration.groups[0].fields[0].lookup = Some("securityGroup".into());
        manifest.configuration.groups[0].fields[0].sensitive = true;
        assert!(validate(&manifest).is_err());

        manifest.configuration.groups[0].fields[0].lookup = None;
        assert!(!serde_json::to_string(&manifest)
            .unwrap()
            .contains("\"lookup\":null"));
    }

    #[test]
    fn snapshot_strips_sensitive_defaults_and_rejects_changed_contract_or_revision() {
        let mut entry = crate::catalog::entry_by_id("myworkid").unwrap();
        let field = &mut entry.manifest.as_mut().unwrap().configuration.groups[2].fields[0];
        field.sensitive = true;
        field.default = Some(json!("never-persist-this"));
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        assert!(!serde_json::to_string(&snapshot)
            .unwrap()
            .contains("never-persist-this"));
        snapshot
            .validate_binding(Some(&snapshot.entry.id), Some(&snapshot.entry.commit))
            .unwrap();
        assert!(snapshot
            .validate_binding(Some(&snapshot.entry.id), Some("changed"))
            .is_err());
        let mut altered = snapshot.clone();
        altered
            .entry
            .manifest
            .as_mut()
            .unwrap()
            .configuration
            .groups[0]
            .fields[0]
            .required = false;
        assert!(altered
            .validate_binding(Some(&snapshot.entry.id), Some(&snapshot.entry.commit))
            .is_err());
    }

    #[test]
    fn recommendation_profiles_only_set_declared_non_sensitive_values() {
        let mut manifest = crate::catalog::entry_by_id("maester-automation")
            .unwrap()
            .manifest
            .unwrap();
        validate(&manifest).unwrap();

        manifest.recommendation_profiles[0]
            .values
            .insert("unknownField".into(), serde_json::json!(true));
        assert!(validate(&manifest).is_err());

        manifest.recommendation_profiles[0]
            .values
            .remove("unknownField");
        manifest.recommendation_profiles[0]
            .values
            .insert("permissionProfile".into(), serde_json::json!(true));
        assert!(validate(&manifest).is_err());

        manifest.recommendation_profiles[0]
            .values
            .insert("permissionProfile".into(), serde_json::json!("Unsupported"));
        assert!(validate(&manifest).is_err());

        manifest.recommendation_profiles[0]
            .values
            .insert("permissionProfile".into(), serde_json::json!("Minimal"));
        manifest.configuration.groups[2].fields[0].sensitive = true;
        assert!(validate(&manifest).is_err());
    }

    #[test]
    fn profiles_preserve_snapshot_digests_across_reopen_and_legacy_absence() {
        let entry = crate::catalog::entry_by_id("maester-automation").unwrap();
        let snapshot = ProjectTemplateSnapshot::new(entry).unwrap();
        for _ in 0..8 {
            let reopened: ProjectTemplateSnapshot =
                serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap();
            reopened
                .validate_binding(Some(&snapshot.entry.id), Some(&snapshot.entry.commit))
                .unwrap();
        }
        let mut legacy = snapshot.entry;
        legacy
            .manifest
            .as_mut()
            .unwrap()
            .recommendation_profiles
            .clear();
        assert!(!serde_json::to_string(&legacy)
            .unwrap()
            .contains("recommendationProfiles"));
        let legacy = ProjectTemplateSnapshot::new(legacy).unwrap();
        let reopened: ProjectTemplateSnapshot =
            serde_json::from_str(&serde_json::to_string(&legacy).unwrap()).unwrap();
        reopened
            .validate_binding(Some(&legacy.entry.id), Some(&legacy.entry.commit))
            .unwrap();
    }

    #[test]
    fn recommendation_profiles_respect_declared_text_patterns() {
        let mut manifest = crate::catalog::entry_by_id("maester-automation")
            .unwrap()
            .manifest
            .unwrap();
        let field = &mut manifest.configuration.groups[2].fields[0];
        field.pattern = Some("^[^@]+@example\\.com$".into());
        manifest.recommendation_profiles[0]
            .values
            .insert("mailRecipient".into(), serde_json::json!("invalid"));
        assert!(validate(&manifest).is_err());
        manifest.recommendation_profiles[0].values.insert(
            "mailRecipient".into(),
            serde_json::json!("pilot@example.com"),
        );
        validate(&manifest).unwrap();
    }
}
