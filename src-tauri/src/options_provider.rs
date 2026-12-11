//! Native allowlist and transient normalized views for template option fields.
use crate::{
    error::{AppError, AppResult},
    models::{ConfigurationField, TemplateManifest},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::Mutex,
    time::{Duration, Instant},
};
use uuid::{uuid, Uuid};

const FIXTURE_TENANT: Uuid = uuid!("f1000000-0000-4000-8000-000000000001");
const LIFETIME: Duration = Duration::from_secs(5 * 60);
const MAX_OPTIONS: usize = 200;
const MAX_PAGES: usize = 20;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Provider {
    SyntheticRoleDefinitions,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Classification {
    Privileged,
    LessPrivileged,
    All,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Parameters {
    classification: Classification,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Declaration {
    id: Provider,
    parameters: Parameters,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicOption {
    value: Uuid,
    label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ViewState {
    Ready,
    Empty,
    Partial,
    Unavailable,
    Error,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct View {
    state: ViewState,
    tenant_id: Option<Uuid>,
    options: Vec<DynamicOption>,
}

struct Role {
    option: DynamicOption,
    privileged: bool,
}

struct Page {
    roles: Vec<Role>,
    has_more: bool,
}

struct Observation {
    tenant: Uuid,
    observed: Instant,
    roles: Vec<Role>,
}

impl Observation {
    fn from_pages(tenant: Uuid, pages: Vec<Page>) -> Result<Self, ViewState> {
        if pages.is_empty() || pages.len() > MAX_PAGES {
            return Err(ViewState::Partial);
        }
        let page_count = pages.len();
        let mut roles = BTreeMap::new();
        for (index, page) in pages.into_iter().enumerate() {
            if page.has_more != (index + 1 < page_count) {
                return Err(ViewState::Partial);
            }
            for mut role in page.roles {
                role.option.label = role.option.label.trim().to_owned();
                if role.option.value.is_nil()
                    || role.option.label.is_empty()
                    || role.option.label.len() > 128
                    || role.option.label.chars().any(char::is_control)
                    || roles.insert(role.option.value, role).is_some()
                    || roles.len() > MAX_OPTIONS
                {
                    return Err(ViewState::Error);
                }
            }
        }
        Ok(Self {
            tenant,
            observed: Instant::now(),
            roles: roles.into_values().collect(),
        })
    }

    fn options(&self, classification: Classification) -> impl Iterator<Item = &DynamicOption> {
        self.roles
            .iter()
            .filter(move |role| match classification {
                Classification::All => true,
                Classification::Privileged => role.privileged,
                Classification::LessPrivileged => !role.privileged,
            })
            .map(|role| &role.option)
    }
}

fn fixture_pages() -> Vec<Page> {
    vec![
        Page {
            roles: vec![Role {
                option: DynamicOption {
                    value: uuid!("f2000000-0000-4000-8000-000000000002"),
                    label: "Fixture service reader".into(),
                },
                privileged: false,
            }],
            has_more: true,
        },
        Page {
            roles: vec![Role {
                option: DynamicOption {
                    value: uuid!("f2000000-0000-4000-8000-000000000001"),
                    label: "Fixture privileged operator".into(),
                },
                privileged: true,
            }],
            has_more: false,
        },
    ]
}

#[derive(Default)]
pub struct Cache(Mutex<Option<Observation>>);

impl Cache {
    pub fn refresh(&self, tenant_id: &str, provider: &Declaration) -> View {
        let tenant = tenant_id.parse::<Uuid>().ok().filter(|id| !id.is_nil());
        let mut view = View {
            state: ViewState::Unavailable,
            tenant_id: tenant,
            options: vec![],
        };
        let Some(tenant) = tenant.filter(|id| *id == FIXTURE_TENANT) else {
            return view;
        };
        let Ok(mut cache) = self.0.lock() else {
            view.state = ViewState::Error;
            return view;
        };
        // Clear the prior view before replacing it. Partial and invalid results
        // cannot keep a previous observation usable.
        *cache = None;
        let result = match provider.id {
            Provider::SyntheticRoleDefinitions => Observation::from_pages(tenant, fixture_pages()),
        };
        match result {
            Ok(observation) => {
                view.options = observation
                    .options(provider.parameters.classification)
                    .cloned()
                    .collect();
                view.state = if view.options.is_empty() {
                    ViewState::Empty
                } else {
                    ViewState::Ready
                };
                *cache = Some(observation);
            }
            Err(state) => view.state = state,
        }
        view
    }

    fn validate(
        &self,
        manifest: &TemplateManifest,
        values: &HashMap<String, Value>,
        tenant: Option<&str>,
    ) -> AppResult<()> {
        let cache = self
            .0
            .lock()
            .map_err(|_| invalid("Option provider evidence is unavailable."))?;
        for (field, declaration) in fields(manifest) {
            let ids = selected_ids(field, values.get(&field.environment_variable))?;
            if field.required && ids.is_empty() {
                return Err(invalid(format!("Choose a value for {}.", field.id)));
            }
            let tenant = tenant.and_then(|value| value.parse::<Uuid>().ok());
            let observation = cache
                .as_ref()
                .filter(|observation| {
                    Some(observation.tenant) == tenant && observation.observed.elapsed() < LIFETIME
                })
                .ok_or_else(|| {
                    invalid("Refresh the complete option provider result for the selected tenant.")
                })?;
            if ids.iter().any(|id| {
                !observation
                    .options(declaration.parameters.classification)
                    .any(|option| option.value == *id)
            }) {
                return Err(invalid(format!("Re-select values for {}. A saved ID is missing or outside the provider classification.", field.id)));
            }
        }
        Ok(())
    }
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::Invalid(message.into())
}

fn fields(
    manifest: &TemplateManifest,
) -> impl Iterator<Item = (&ConfigurationField, &Declaration)> {
    manifest
        .configuration
        .groups
        .iter()
        .flat_map(|group| &group.fields)
        .filter_map(|field| {
            field
                .options_provider
                .as_ref()
                .map(|provider| (field, provider))
        })
}

pub fn has_fields(manifest: &TemplateManifest) -> bool {
    fields(manifest).next().is_some()
}

pub fn reject_fixture_execution(manifest: &TemplateManifest) -> AppResult<()> {
    if has_fields(manifest) {
        return Err(invalid("Synthetic option providers support offline configuration only. This template cannot execute through the GUI."));
    }
    Ok(())
}

pub fn validate_for_execution(
    cache: &Cache,
    manifest: &TemplateManifest,
    values: &HashMap<String, Value>,
    tenant: Option<&str>,
) -> AppResult<()> {
    if has_fields(manifest) {
        cache.validate(manifest, values, tenant)?;
    }
    reject_fixture_execution(manifest)
}

fn selected_ids(field: &ConfigurationField, value: Option<&Value>) -> AppResult<Vec<Uuid>> {
    let bad = || {
        invalid(format!(
            "Use unique role-definition GUIDs for {}.",
            field.id
        ))
    };
    let raw: Vec<&str> = match (field.field_type.as_str(), value) {
        (_, None | Some(Value::Null)) => vec![],
        (_, Some(Value::String(value))) if value.is_empty() => vec![],
        ("select", Some(Value::String(value))) => vec![value],
        ("multiselect", Some(Value::Array(values))) if values.len() <= MAX_OPTIONS => values
            .iter()
            .map(|value| value.as_str().ok_or_else(bad))
            .collect::<AppResult<Vec<_>>>()?,
        _ => return Err(bad()),
    };
    let mut ids = raw
        .into_iter()
        .map(|value| {
            if value.len() != 36 {
                return Err(bad());
            }
            value
                .parse::<Uuid>()
                .ok()
                .filter(|id| !id.is_nil())
                .ok_or_else(bad)
        })
        .collect::<AppResult<Vec<_>>>()?;
    ids.sort_unstable();
    if ids.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(bad());
    }
    Ok(ids)
}

pub fn binding_values(
    manifest: &TemplateManifest,
    supplied: &HashMap<String, Value>,
) -> AppResult<HashMap<String, Value>> {
    fields(manifest)
        .map(|(field, _)| {
            let mut ids = selected_ids(field, supplied.get(&field.environment_variable))?
                .into_iter()
                .map(|id| id.to_string());
            let value = if field.field_type == "select" {
                Value::String(ids.next().unwrap_or_default())
            } else {
                Value::Array(ids.map(Value::String).collect())
            };
            Ok((field.environment_variable.clone(), value))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn wire_manifest() -> Value {
        serde_json::from_str(include_str!(
            "../../src/lib/fixtures/synthetic-options-v1.2.json"
        ))
        .unwrap()
    }

    fn manifest() -> TemplateManifest {
        serde_json::from_value(wire_manifest()).unwrap()
    }

    #[test]
    fn manifest_accepts_only_the_versioned_closed_contract() {
        let original = wire_manifest();
        let manifest = manifest();
        crate::manifest::validate(&manifest).unwrap();
        let restored: TemplateManifest =
            serde_json::from_value(serde_json::to_value(&manifest).unwrap()).unwrap();
        crate::manifest::validate(&restored).unwrap();
        let mut old = original.clone();
        old["schemaVersion"] = json!("1.1");
        assert!(crate::manifest::validate(&serde_json::from_value(old).unwrap()).is_err());
        for (key, change) in [
            ("type", json!("text")),
            ("sensitive", json!(true)),
            ("options", json!([])),
            ("default", Value::Null),
            (
                "optionsProvider",
                json!({"id": "entra-pim-role-definitions", "parameters": {"classification":"privileged"}}),
            ),
            (
                "optionsProvider",
                json!({"id": "synthetic-role-definitions", "parameters": {"classification":"unknown"}}),
            ),
            (
                "optionsProvider",
                json!({"id": "synthetic-role-definitions", "parameters": {"classification":"all", "query":"raw"}}),
            ),
        ] {
            let mut invalid = original.clone();
            invalid["configuration"]["groups"][0]["fields"][0][key] = change;
            assert!(
                serde_json::from_value::<TemplateManifest>(invalid).is_err(),
                "{key}"
            );
        }
    }

    #[test]
    fn pagination_requires_complete_unique_bounded_results() {
        let complete = Observation::from_pages(FIXTURE_TENANT, fixture_pages()).unwrap();
        let all: Vec<_> = complete
            .options(Classification::All)
            .map(|option| option.value)
            .collect();
        assert_eq!(
            all,
            [
                uuid!("f2000000-0000-4000-8000-000000000001"),
                uuid!("f2000000-0000-4000-8000-000000000002"),
            ]
        );
        assert_eq!(complete.options(Classification::Privileged).count(), 1);
        assert_eq!(complete.options(Classification::LessPrivileged).count(), 1);
        let mut partial = fixture_pages();
        partial.pop();
        assert!(matches!(
            Observation::from_pages(FIXTURE_TENANT, partial),
            Err(ViewState::Partial)
        ));
        let mut duplicate = fixture_pages();
        duplicate[1].roles[0].option.value = duplicate[0].roles[0].option.value;
        assert!(matches!(
            Observation::from_pages(FIXTURE_TENANT, duplicate),
            Err(ViewState::Error)
        ));
        let mut invalid_label = fixture_pages();
        invalid_label[0].roles[0].option.label = "untrusted\nlabel".into();
        assert!(matches!(
            Observation::from_pages(FIXTURE_TENANT, invalid_label),
            Err(ViewState::Error)
        ));
        let empty = Observation::from_pages(
            FIXTURE_TENANT,
            vec![Page {
                roles: vec![],
                has_more: false,
            }],
        )
        .unwrap();
        assert_eq!(empty.options(Classification::All).count(), 0);
    }

    #[test]
    fn tenant_classification_and_expiry_gate_stable_ids_without_authorizing_execution() {
        let manifest = manifest();
        let (_, provider) = fields(&manifest).next().unwrap();
        let tenant = FIXTURE_TENANT.to_string();
        let foreign = "f1000000-0000-4000-8000-000000000002";
        let id = "f2000000-0000-4000-8000-000000000001";
        let other_id = "f2000000-0000-4000-8000-000000000002";
        let selected = HashMap::from([
            (
                "FIXTURE_PRIMARY_ROLE_ID".into(),
                json!(id.to_ascii_uppercase()),
            ),
            ("FIXTURE_ROLE_IDS".into(), json!([other_id, id])),
        ]);
        let cache = Cache::default();
        assert!(cache.validate(&manifest, &selected, Some(&tenant)).is_err());
        assert_eq!(cache.refresh(&tenant, provider).state, ViewState::Ready);
        let unavailable = cache.refresh(foreign, provider);
        assert_eq!(unavailable.state, ViewState::Unavailable);
        assert!(unavailable.options.is_empty());
        assert!(cache.validate(&manifest, &selected, Some(foreign)).is_err());
        cache.validate(&manifest, &selected, Some(&tenant)).unwrap();

        let bound = crate::acknowledgements::binding_values(&manifest, &selected).unwrap();
        assert_eq!(bound["FIXTURE_PRIMARY_ROLE_ID"], json!(id));
        assert_eq!(bound["FIXTURE_ROLE_IDS"], json!([id, other_id]));
        let empty = crate::acknowledgements::binding_values(&manifest, &HashMap::new()).unwrap();
        assert_eq!(empty["FIXTURE_PRIMARY_ROLE_ID"], json!(""));
        assert_eq!(empty["FIXTURE_ROLE_IDS"], json!([]));
        let mut wrong_tier = selected.clone();
        wrong_tier.insert("FIXTURE_PRIMARY_ROLE_ID".into(), json!(other_id));
        assert!(cache
            .validate(&manifest, &wrong_tier, Some(&tenant))
            .unwrap_err()
            .to_string()
            .contains("classification"));
        assert!(
            validate_for_execution(&cache, &manifest, &selected, Some(&tenant))
                .unwrap_err()
                .to_string()
                .contains("offline configuration only")
        );
        cache.0.lock().unwrap().as_mut().unwrap().observed -= LIFETIME;
        assert!(cache
            .validate(&manifest, &selected, Some(&tenant))
            .unwrap_err()
            .to_string()
            .contains("Refresh"));
    }
}
