//! The review namespace is disjoint from both legacy PIM migration and
//! the process-only native approval inputs.
use super::*;
use crate::models::ProjectTemplateSnapshot;
use std::collections::HashMap;

pub(crate) const SWITCH: &str = "AZD_GUI_PIM_REVIEW_ENABLED";
const OBJECT: &str = "AZD_GUI_PIM_REVIEW_APPLICATION_OBJECT_ID";
const CLIENT: &str = "AZD_GUI_PIM_REVIEW_APPLICATION_CLIENT_ID";
pub(crate) const PRODUCTION_PROFILE: &str = "pim-application-adoption";
const PRODUCTION_REVISION: &str = "6b12bf8e5d0abc82ba7bb74f6e44b86572dc8c50";
const REPOSITORY: &str = "https://github.com/nathanmcnulty/azd-pim";
// Synthetic saved-review contract identity. The independent checkpoint and
// deployment packages have their own shipping byte pins. Do not use a
// shipping PIM revision here to classify ordinary manifests as downgrades.
const REVISION: &str = "3764c84b1a228092f88cc4e4c7b86c2be80feae8";

fn denied() -> AppError {
    invalid("The registered application review is disabled or its saved binding changed.")
}

pub(crate) fn typed(manifest: &TemplateManifest) -> bool {
    manifest
        .application_ownership
        .as_ref()
        .is_some_and(|d| d.enabled_by.is_some())
}

pub(crate) fn validate(m: &TemplateManifest) -> AppResult<()> {
    let fields = || m.configuration.groups.iter().flat_map(|g| &g.fields);
    if !typed(m) {
        return if fields().any(|f| f.environment_variable.starts_with("AZD_GUI_PIM_REVIEW_")) {
            Err(denied())
        } else {
            Ok(())
        };
    }
    let d = m.application_ownership.as_ref().ok_or_else(denied)?;
    let [c] = m.connections.as_slice() else {
        return Err(denied());
    };
    let [group] = m.configuration.groups.as_slice() else {
        return Err(denied());
    };
    let condition = c.condition.as_ref().ok_or_else(denied)?;
    if m.schema_version != "1.1"
        || group.condition.is_some()
        || group.fields.len() != 3
        || !m.permission_checks.is_empty()
        || !m.prerequisites.is_empty()
        || !m.recommendation_profiles.is_empty()
        || m.post_deployment.is_some()
        || m.requires_interactive_terminal
        || m.minimum_azd_version.is_some()
        || d.enabled_by.as_deref() != Some("reviewExistingApplication")
        || d.object_id_field != "reviewApplicationObjectId"
        || d.application_id_field.as_deref() != Some("reviewApplicationClientId")
        || c.id != "graphPowerShell"
        || !c.required
        || c.scope_groups.is_some()
        || c.scopes != ["Application.Read.All", "User.Read"]
        || condition.field != "reviewExistingApplication"
        || condition.equals != Some(json!(true))
        || condition.includes.is_some()
        || condition.not_equals.is_some()
    {
        return Err(denied());
    }
    for (id, key, kind, default) in [
        (
            "reviewExistingApplication",
            SWITCH,
            "boolean",
            Some(json!(false)),
        ),
        ("reviewApplicationObjectId", OBJECT, "entraObject", None),
        ("reviewApplicationClientId", CLIENT, "entraObject", None),
    ] {
        let f = fields().find(|f| f.id == id).ok_or_else(denied)?;
        if f.environment_variable != key
            || f.field_type != kind
            || f.default != default
            || f.sensitive
            || f.required
            || f.condition.is_some()
            || f.lookup.is_some()
            || f.options_provider.is_some()
            || !f.options.is_empty()
            || f.pattern.is_some()
            || f.acknowledgement_provider.is_some()
        {
            return Err(denied());
        }
    }
    Ok(())
}

// The pinned review contract cannot be downgraded to a legacy verifier by
// dropping enabledBy and swapping in the lifecycle selector names.
pub(crate) fn requires_review(s: &ProjectTemplateSnapshot) -> bool {
    applies(s)
        || s.entry.id == PRODUCTION_PROFILE
        || (s.entry.repository == REPOSITORY
            && s.entry.commit == REVISION
            && s.entry
                .manifest
                .as_ref()
                .is_some_and(|m| m.application_ownership.is_some()))
}

pub(crate) fn applies(s: &ProjectTemplateSnapshot) -> bool {
    s.entry.manifest.as_ref().is_some_and(typed)
}

pub(super) fn catalog(s: &ProjectTemplateSnapshot) -> AppResult<()> {
    #[cfg(not(test))]
    let entry = crate::catalog::entry_by_id(&s.entry.id)?;
    #[cfg(test)]
    let entry = if s.entry.id == PRODUCTION_PROFILE {
        crate::catalog::entry_by_id(&s.entry.id)?
    } else if applies(s) {
        fixture().entry
    } else {
        super::tests::selector_contract().entry
    };
    if (requires_review(s) && !applies(s))
        || !entry.trusted
        || ProjectTemplateSnapshot::new(entry)?.digest != s.digest
        || (applies(s)
            && (s.entry.repository != REPOSITORY
                || s.entry.commit
                    != if s.entry.id == PRODUCTION_PROFILE {
                        PRODUCTION_REVISION
                    } else {
                        REVISION
                    }
                || s.entry.subdirectory.is_some()))
    {
        return Err(denied());
    }
    Ok(())
}

#[cfg(test)]
pub(crate) fn fixture() -> ProjectTemplateSnapshot {
    let mut entry: crate::models::CatalogEntry =
        serde_json::from_str(include_str!("../../tests/fixtures/pim-review.fixture.json")).unwrap();
    assert!(!entry.trusted && entry.platforms.is_empty());
    // Synthetic catalog authority in this offline test process only.
    entry.trusted = true;
    ProjectTemplateSnapshot::new(entry).unwrap()
}

pub(crate) fn ids(values: &HashMap<String, String>) -> Option<(Uuid, Uuid)> {
    let parse = |key: &str| {
        let raw = values.get(key)?;
        let id = uuid(raw)?;
        raw.eq_ignore_ascii_case(&id.to_string()).then_some(id)
    };
    let pair = (parse(OBJECT)?, parse(CLIENT)?);
    if pair.0 == pair.1 {
        return None;
    }
    for (key, id) in [
        ("AZD_PIM_REVOCATION_APPLICATION_OBJECT_ID", pair.0),
        ("AZD_PIM_REVOCATION_APPLICATION_CLIENT_ID", pair.1),
    ] {
        if values.get(key).is_some_and(|v| !v.is_empty()) && parse(key) != Some(id) {
            return None;
        }
    }
    Some(pair)
}

pub(crate) const LEGACY_OBJECT: &str = "AZD_PIM_REVOCATION_APPLICATION_OBJECT_ID";
pub(crate) const LEGACY_CLIENT: &str = "AZD_PIM_REVOCATION_APPLICATION_CLIENT_ID";

// Read the lifecycle pair only from the complete, private saved snapshot.
// Never synthesize it from review fields, a receipt, or an alternate key.
pub(crate) fn legacy_ids(values: &HashMap<String, String>) -> Option<(Uuid, Uuid)> {
    if values.keys().any(|k| {
        k.eq_ignore_ascii_case("AZD_PIM_STATE_PATH")
            || [LEGACY_OBJECT, LEGACY_CLIENT, OBJECT, CLIENT]
                .iter()
                .any(|name| k.eq_ignore_ascii_case(name) && k != name)
    }) {
        return None;
    }
    let exact = |key: &str| {
        let value = values.get(key)?;
        let id = uuid(value)?;
        value.eq_ignore_ascii_case(&id.to_string()).then_some(id)
    };
    let pair = (exact(LEGACY_OBJECT)?, exact(LEGACY_CLIENT)?);
    if pair.0 == pair.1
        || [(OBJECT, pair.0), (CLIENT, pair.1)]
            .iter()
            .any(|(k, id)| values.get(*k).is_some_and(|v| !v.is_empty()) && exact(k) != Some(*id))
    {
        return None;
    }
    Some(pair)
}

pub(crate) fn enabled(values: &HashMap<String, String>) -> Option<bool> {
    match values.get(SWITCH).map(String::as_str) {
        None | Some("false") => Some(false),
        Some("true") => Some(true),
        _ => None,
    }
}

// A raw requirement preview cannot authorize a Graph worker. Both native
// callers bind the same saved project, selection revision and full input set.
pub(crate) fn requirements(
    state: &crate::AppState,
    path: &str,
    env: &str,
    source: &ProjectTemplateSnapshot,
) -> AppResult<crate::requirements::RequirementSnapshot> {
    let result = resolve(&state.database, path, env, source);
    let mut active = state.application_reviews.0.lock().map_err(|_| denied())?;
    if !result.as_ref().is_ok_and(|r| {
        !r.requirements.connections.is_empty()
            && active.prior.as_ref().is_none_or(|prior| {
                !prior.review_profile() || prior.worker.binding.requirements_digest == r.digest
            })
    }) {
        active.invalidate();
    }
    result
}

pub(super) fn resolve(
    database: &Database,
    path: &str,
    env: &str,
    source: &ProjectTemplateSnapshot,
) -> AppResult<crate::requirements::RequirementSnapshot> {
    catalog(source)?;
    let (values, scope) =
        crate::requirements::saved_context(source.entry.manifest.as_ref(), Path::new(path), env)?;
    let mut r = crate::requirements::resolve(source, &values, env, scope)?;
    if r.requirements.connections.is_empty() {
        return Ok(r);
    }
    let target = registered_target(database, path, env).or_else(|error| {
        // The existing saved opt-in still governs delegated sign-in. A legacy
        // pair can scope that session, never an explicit adoption request.
        #[cfg(target_os = "linux")]
        if adoption::legacy::writer_current(path) && (adoption::legacy::available() || cfg!(test)) {
            return read_bound_target(database, path, env, false, true);
        }
        Err(error)
    })?;
    let bound = &r.requirements.target;
    if target.source_contract_digest != source.digest
        || bound.tenant_id.as_deref().and_then(uuid) != Some(target.tenant_id)
        || bound.subscription_id.as_deref().and_then(uuid) != Some(target.subscription_id)
        || bound.resource_group.as_ref() != Some(&target.resource_group)
    {
        return Err(denied());
    }
    r.digest = digest(json!([
        r.digest,
        path,
        target.inputs_digest,
        target.environment_modified.to_string()
    ]));
    Ok(r)
}
