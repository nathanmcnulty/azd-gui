//! Read-only discovery of repository-wide solution releases for a saved source pin.
use crate::{error::AppResult, AppState};
use reqwest::{redirect::Policy, Client, Url};
use semver::Version;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{collections::HashSet, time::Duration};
use tauri::State;

pub(crate) mod pilot;

const ASSET: &str = "azd-solution-update.json";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
    commit: Commit,
}

#[derive(Deserialize)]
struct Commit {
    sha: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Declaration {
    schema_version: u64,
    version: String,
    transitions: Vec<Transition>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Transition {
    from: String,
    breaking: bool,
    permissions_changed: bool,
    configuration_changed: bool,
    notes: String,
}

#[derive(Serialize)]
pub(crate) struct ReleaseTemplate {
    repository: String,
    revision: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PilotUpgrade {
    from_tag: String,
    from_revision: String,
    to_tag: String,
    to_revision: String,
}

#[derive(Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum SolutionUpdate {
    SourceUnavailable,
    ReleaseUnavailable,
    Unknown {
        version: String,
        release_url: String,
        preparation: Option<ReleaseTemplate>,
    },
    Current {
        version: String,
        release_url: String,
    },
    Ahead {
        version: String,
        installed_version: String,
        release_url: String,
    },
    Available {
        version: String,
        release_url: String,
        transition: Transition,
        preparation: Option<ReleaseTemplate>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pilot_upgrade: Option<PilotUpgrade>,
    },
}

fn version(value: &str) -> Option<Version> {
    let parsed = Version::parse(value).ok()?;
    (parsed.pre.is_empty() && parsed.build.is_empty()).then_some(parsed)
}

fn tag_version(tag: &str) -> Option<Version> {
    version(tag.strip_prefix('v').unwrap_or(tag))
}

fn repository_path(repository: &str) -> Option<&str> {
    let path = repository.strip_prefix("https://github.com/")?;
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let valid = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    };
    (valid(owner) && valid(name)).then_some(path)
}

fn valid_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

fn installed_version(tags: &[Tag], installed: &str) -> Option<Version> {
    let versions: HashSet<_> = tags
        .iter()
        .filter(|tag| tag.commit.sha.eq_ignore_ascii_case(installed))
        .filter_map(|tag| tag_version(&tag.name))
        .collect();
    if versions.len() != 1 {
        return None;
    }
    let version = versions.into_iter().next()?;
    tag_sha(tags, &version)?
        .eq_ignore_ascii_case(installed)
        .then_some(version)
}

fn tag_sha<'a>(tags: &'a [Tag], version: &Version) -> Option<&'a str> {
    let mut matching = tags
        .iter()
        .filter(|tag| tag_version(&tag.name).as_ref() == Some(version));
    let sha = &matching.next()?.commit.sha;
    (valid_sha(sha) && matching.all(|tag| tag.commit.sha.eq_ignore_ascii_case(sha))).then_some(sha)
}

fn classify(declaration: Declaration, target: &Version, installed: &Version) -> Option<Transition> {
    if declaration.schema_version != 1 || version(&declaration.version).as_ref() != Some(target) {
        return None;
    }
    let mut seen = HashSet::new();
    let mut result = None;
    for transition in declaration.transitions {
        let from = version(&transition.from)?;
        if &from >= target || transition.notes.trim().is_empty() || !seen.insert(from.clone()) {
            return None;
        }
        if &from == installed {
            result = Some(transition);
        }
    }
    result
}

async fn read_json<T: DeserializeOwned>(client: &Client, url: &str, limit: usize) -> Option<T> {
    let mut response = client.get(url).send().await.ok()?;
    if !response.status().is_success()
        || response.content_length().is_some_and(|n| n > limit as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > limit {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).ok()
}

fn allowed_asset_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && matches!(
            url.host_str(),
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
}

async fn discover(
    repository: &str,
    revision: &str,
    supports_preparation: bool,
    supports_local_upgrade: bool,
) -> Option<SolutionUpdate> {
    let client = Client::builder()
        .user_agent("azd-gui")
        .timeout(Duration::from_secs(8))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() <= 2 && allowed_asset_redirect(attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
        .build()
        .ok()?;
    let api = format!("https://api.github.com/repos/{repository}");
    let release: Release =
        read_json(&client, &format!("{api}/releases/latest"), 512 * 1024).await?;
    let target = tag_version(&release.tag_name)?;
    if release.draft || release.prerelease {
        return None;
    }
    let release_url = format!(
        "https://github.com/{repository}/releases/tag/{}",
        release.tag_name
    );
    let unknown = |preparation| SolutionUpdate::Unknown {
        version: target.to_string(),
        release_url: release_url.clone(),
        preparation,
    };
    let Some(tags): Option<Vec<Tag>> =
        read_json(&client, &format!("{api}/tags?per_page=100"), 256 * 1024).await
    else {
        return Some(unknown(None));
    };
    let Some(target_sha) = tag_sha(&tags, &target) else {
        return Some(unknown(None));
    };
    if !tags.iter().any(|tag| tag.name == release.tag_name) {
        return Some(unknown(None));
    }
    if target_sha.eq_ignore_ascii_case(revision) {
        return Some(SolutionUpdate::Current {
            version: target.to_string(),
            release_url,
        });
    }
    let Some(installed) = installed_version(&tags, revision) else {
        return Some(unknown(None));
    };
    if installed > target {
        return Some(SolutionUpdate::Ahead {
            version: target.to_string(),
            installed_version: installed.to_string(),
            release_url,
        });
    }
    let upgrade = supports_local_upgrade
        .then(|| pilot_upgrade(&tags, &installed, revision, &release.tag_name, target_sha))
        .flatten();
    let preparation = supports_preparation.then(|| ReleaseTemplate {
        repository: format!("https://github.com/{repository}"),
        revision: target_sha.into(),
    });
    if release
        .assets
        .iter()
        .filter(|asset| asset.name == ASSET)
        .count()
        != 1
    {
        return Some(unknown(preparation));
    }
    let asset_url = format!(
        "https://github.com/{repository}/releases/download/{}/{ASSET}",
        release.tag_name
    );
    let transition = read_json(&client, &asset_url, 64 * 1024)
        .await
        .and_then(|declaration| classify(declaration, &target, &installed));
    Some(match transition {
        Some(transition) => SolutionUpdate::Available {
            version: target.to_string(),
            release_url,
            transition,
            preparation,
            pilot_upgrade: upgrade,
        },
        None => unknown(preparation),
    })
}

fn pilot_upgrade(
    tags: &[Tag],
    installed: &Version,
    revision: &str,
    to_tag: &str,
    to_revision: &str,
) -> Option<PilotUpgrade> {
    let from_tag = format!("v{installed}");
    let target = tag_version(to_tag)?;
    if to_tag != format!("v{target}")
        || !tags
            .iter()
            .any(|tag| tag.name == from_tag && tag.commit.sha.eq_ignore_ascii_case(revision))
    {
        return None;
    }
    Some(PilotUpgrade {
        from_tag,
        from_revision: revision.to_ascii_lowercase(),
        to_tag: to_tag.into(),
        to_revision: to_revision.to_ascii_lowercase(),
    })
}

#[tauri::command]
pub(crate) async fn check_solution_update(
    state: State<'_, AppState>,
    project_path: String,
    include_legacy: Option<bool>,
) -> AppResult<SolutionUpdate> {
    let Some(project) = state
        .database
        .projects()?
        .into_iter()
        .find(|p| p.path == project_path)
    else {
        return Ok(SolutionUpdate::SourceUnavailable);
    };
    if include_legacy == Some(true) {
        if let Some(source) = pilot::project_source(&state.database, &project)? {
            let repository =
                repository_path(&source.entry.repository).expect("bundled pilot repository");
            return Ok(discover(repository, &source.entry.commit, false, true)
                .await
                .unwrap_or(SolutionUpdate::ReleaseUnavailable));
        }
    }
    let entry = match state.database.project_template_exact(&project.path) {
        Ok(Some(snapshot)) => Some(snapshot.entry),
        Ok(None) => crate::catalog::bundled_catalog()?
            .entries
            .into_iter()
            .find(|entry| {
                entry.id == "pim-pilot"
                    && project.template_id.as_deref() == Some(entry.id.as_str())
                    && project.revision.as_deref() == Some(entry.commit.as_str())
            }),
        Err(_) => None,
    };
    let Some(entry) = entry else {
        return Ok(SolutionUpdate::SourceUnavailable);
    };
    let Some(repository) = repository_path(&entry.repository).filter(|_| valid_sha(&entry.commit))
    else {
        return Ok(SolutionUpdate::SourceUnavailable);
    };
    let supports_local_upgrade = crate::catalog::is_cli_pilot(&entry)
        || crate::catalog::standalone_template_name(&entry).is_some();
    let supports_preparation = !supports_local_upgrade
        && entry.subdirectory.as_deref().is_none_or(str::is_empty)
        && !matches!(entry.id.as_str(), "pim-pilot" | "pim-application-adoption");
    Ok(discover(
        repository,
        &entry.commit,
        supports_preparation,
        supports_local_upgrade,
    )
    .await
    .unwrap_or(SolutionUpdate::ReleaseUnavailable))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declaration(transitions: serde_json::Value) -> Declaration {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1,
            "version": "2.0.0",
            "transitions": transitions
        }))
        .unwrap()
    }

    fn transition(from: &str) -> serde_json::Value {
        serde_json::json!({
            "from": from,
            "breaking": true,
            "permissionsChanged": true,
            "configurationChanged": false,
            "notes": "Review consent before upgrading."
        })
    }

    #[test]
    fn requires_an_exact_complete_transition() {
        let target = version("2.0.0").unwrap();
        let installed = version("1.0.0").unwrap();
        let metadata = || {
            declaration(serde_json::json!([
                transition("1.0.0"),
                transition("1.5.0")
            ]))
        };
        let result = classify(metadata(), &target, &installed).unwrap();
        assert!(result.breaking && result.permissions_changed && !result.configuration_changed);
        assert!(classify(metadata(), &target, &version("1.1.0").unwrap()).is_none());
        assert!(classify(metadata(), &version("2.0.1").unwrap(), &installed).is_none());
        let mut unsupported = metadata();
        unsupported.schema_version = 2;
        assert!(classify(unsupported, &target, &installed).is_none());

        let duplicate = declaration(serde_json::json!([
            transition("1.0.0"),
            transition("1.0.0")
        ]));
        assert!(classify(duplicate, &target, &installed).is_none());

        for field in [
            "breaking",
            "permissionsChanged",
            "configurationChanged",
            "notes",
        ] {
            let mut incomplete = transition("1.0.0");
            incomplete.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<Transition>(incomplete).is_err());
        }
    }

    #[test]
    fn pilot_upgrade_requires_the_reviewed_stable_tag_pair() {
        let base = "1".repeat(40);
        let target = "2".repeat(40);
        let tags = [Tag {
            name: "v1.0.0".into(),
            commit: Commit { sha: base.clone() },
        }];
        let installed = Version::new(1, 0, 0);
        let upgrade = pilot_upgrade(&tags, &installed, &base, "v2.0.0", &target).unwrap();
        assert_eq!(upgrade.from_tag, "v1.0.0");
        assert_eq!(upgrade.from_revision, base);
        assert_eq!(upgrade.to_revision, target);
        assert!(pilot_upgrade(&tags, &installed, &target, "v2.0.0", &target).is_none());
        assert!(pilot_upgrade(&tags, &installed, &base, "2.0.0", &target).is_none());
    }

    #[test]
    fn saved_pin_must_match_an_unambiguous_stable_tag() {
        fn tag(name: &str, sha: &str) -> Tag {
            Tag {
                name: name.into(),
                commit: Commit { sha: sha.into() },
            }
        }
        let pin = "a".repeat(40);
        let different = "b".repeat(40);
        let mut tags = vec![
            tag("v1.0.0", &pin),
            tag("1.0.0", &pin),
            tag("v2.0.0-rc.1", &pin),
        ];
        assert_eq!(installed_version(&tags, &pin), version("1.0.0"));
        assert_eq!(installed_version(&tags, &different), None);
        tags.push(tag("1.0.0", &different));
        assert_eq!(installed_version(&tags, &pin), None);
    }

    #[test]
    fn repository_and_redirect_are_restricted_to_github() {
        assert_eq!(
            repository_path("https://github.com/owner/repo.git/"),
            Some("owner/repo")
        );
        for repository in [
            "http://github.com/owner/repo",
            "https://github.com.example.org/owner/repo",
            "https://github.com/owner/repo?other=value",
            "https://github.com/../repo",
            "https://github.com/owner/repo/extra",
        ] {
            assert_eq!(repository_path(repository), None);
        }
        assert!(allowed_asset_redirect(
            &Url::parse("https://release-assets.githubusercontent.com/file").unwrap()
        ));
        assert!(!allowed_asset_redirect(
            &Url::parse("https://release-assets.githubusercontent.com.example.net/file").unwrap()
        ));
    }
}
