//! Upgrade only the two CLI-assisted pilots, using the published target's updater.
use super::{discover, repository_path, PilotUpgrade, SolutionUpdate};
use crate::{
    catalog::{entry_by_id, is_cli_pilot, pinned_git_options, validate_cli_pilot_checkout},
    command_runner::{capture, git_command, CommandSpec, Executable},
    error::{AppError, AppResult},
    local_source,
    models::{CatalogEntry, LocalSourceBinding, ProjectSummary, ProjectTemplateSnapshot},
    persistence::Database,
    AppState,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use tauri::{AppHandle, State};
use tempfile::TempDir;

const HELPER: &str = "scripts/Update-Solution.ps1";
const PREVIEW_LIFETIME: Duration = Duration::from_secs(900);

#[derive(Default)]
pub(crate) struct Pending(Mutex<Option<Prepared>>);

impl Pending {
    pub(crate) fn clear(&self) -> AppResult<()> {
        self.lock()?.take();
        Ok(())
    }

    fn lock(&self) -> AppResult<std::sync::MutexGuard<'_, Option<Prepared>>> {
        self.0
            .lock()
            .map_err(|_| invalid("Upgrade preview storage is unavailable."))
    }
}

pub(super) struct Source {
    pub entry: CatalogEntry,
}

struct Prepared {
    id: String,
    created_at: Instant,
    project: ProjectSummary,
    selection_revision: i64,
    binding: LocalSourceBinding,
    upgrade: PilotUpgrade,
    checkout: TempDir,
    checkout_binding: LocalSourceBinding,
    stage: TempDir,
    installed: ProjectTemplateSnapshot,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Preview {
    id: String,
    output: String,
}

#[derive(Serialize)]
pub(crate) struct Applied {
    project: ProjectSummary,
    version: String,
}

fn invalid(message: impl Into<String>) -> AppError {
    AppError::Invalid(message.into())
}

pub(super) fn project_source(
    database: &Database,
    project: &ProjectSummary,
) -> AppResult<Option<Source>> {
    let snapshot = database.project_template_exact(&project.path)?;
    if let Some(snapshot) = snapshot {
        if matches!(
            snapshot.entry.id.as_str(),
            "pim-pilot" | "pim-application-adoption"
        ) {
            return Ok(None);
        }
        if is_cli_pilot(&snapshot.entry) {
            let canonical = entry_by_id(&snapshot.entry.id)?;
            if canonical.repository != snapshot.entry.repository {
                return Err(invalid(
                    "The saved pilot repository does not match the bundled source.",
                ));
            }
            return Ok(Some(Source {
                entry: snapshot.entry,
            }));
        }
        if snapshot.entry.source.as_deref() != Some("local") {
            return Ok(None);
        }
    } else if project
        .template_id
        .as_deref()
        .is_some_and(|id| !id.starts_with("local-"))
    {
        return Ok(None);
    }

    // Historical CLI installs may predate the GUI manifest and have no saved
    // commit. Match the original v1 launch manifests, allowing CRLF line endings.
    // The target helper must still check that their local files accept the patch.
    let path = Path::new(&project.path).join("azure.yaml");
    if !std::fs::symlink_metadata(&path)
        .is_ok_and(|metadata| metadata.is_file() && metadata.len() <= 32_768)
    {
        return Ok(None);
    }
    let hash = hex::encode(Sha256::digest(normalized_manifest(&std::fs::read(path)?)));
    let (id, revision) = match hash.as_str() {
        "6630471554d43bf311f39d8f5ed3e1891363bda1a1f86d9ae0fa8c3133054589" => (
            "pim-notifications-cli",
            "8b6d957a51d2f7df64b2d940d89bd2bf24bc049c",
        ),
        "5ba9b210546e90713a769b43433c3426433267935519f69394219929b7546350" => (
            "risk-based-ca-cli",
            "1bf666c4842608ae79e6443c7211564ee6c5fcaa",
        ),
        _ => return Ok(None),
    };
    let mut entry = entry_by_id(id)?;
    entry.commit = revision.into();
    Ok(Some(Source { entry }))
}

fn normalized_manifest(bytes: &[u8]) -> Vec<u8> {
    bytes
        .iter()
        .copied()
        .enumerate()
        .filter_map(|(index, byte)| {
            (byte != b'\r' || bytes.get(index + 1) != Some(&b'\n')).then_some(byte)
        })
        .collect()
}

async fn checked(spec: CommandSpec, label: &str) -> AppResult<String> {
    let result = capture(spec, Duration::from_secs(90)).await?;
    if !result.success || result.stdout.contains("[output truncated]") {
        return Err(invalid(format!(
            "{label}: {}\n{}",
            result.stdout.trim(),
            result.stderr.trim()
        )));
    }
    Ok(result.stdout)
}

async fn verify_tags(path: &Path, pair: &PilotUpgrade) -> AppResult<()> {
    for (tag, commit) in [
        (&pair.from_tag, &pair.from_revision),
        (&pair.to_tag, &pair.to_revision),
    ] {
        let result = checked(
            git_command(
                path,
                [
                    "rev-parse",
                    "--verify",
                    &format!("refs/tags/{tag}^{{commit}}"),
                ],
            ),
            "Could not verify the release tag",
        )
        .await?;
        if !result.trim().eq_ignore_ascii_case(commit) {
            return Err(invalid(
                "A release tag moved after review. Check for updates again.",
            ));
        }
    }
    Ok(())
}

async fn release_checkout(
    cache: &Path,
    repository: &str,
    pair: &PilotUpgrade,
) -> AppResult<TempDir> {
    std::fs::create_dir_all(cache)?;
    let checkout = tempfile::Builder::new()
        .prefix("pilot-release-")
        .tempdir_in(cache)?;
    let path = checkout.path();
    checked(
        git_command(path, ["init", "--quiet", "--template="]),
        "Could not initialize the release checkout",
    )
    .await?;
    let mut args = pinned_git_options(repository).await?;
    args.extend([
        "fetch".into(),
        "--quiet".into(),
        "--no-tags".into(),
        repository.into(),
    ]);
    for tag in [&pair.from_tag, &pair.to_tag] {
        args.push(format!("refs/tags/{tag}:refs/tags/{tag}"));
    }
    checked(
        git_command(path, args),
        "Could not fetch the exact published release tags",
    )
    .await?;
    verify_tags(path, pair).await?;
    // Use the exact target revision rather than a worktree selected by the renderer.
    let tree = checked(
        git_command(path, ["ls-tree", "-r", "-l", &pair.to_revision]),
        "Could not inspect the target release",
    )
    .await?;
    crate::deployment::validate_template_tree(&tree)?;
    checked(
        git_command(path, ["checkout", "--quiet", "--detach", &pair.to_revision]),
        "Could not check out the target release",
    )
    .await?;
    Ok(checkout)
}

fn target_contract(
    mut source: CatalogEntry,
    checkout: &Path,
    upgrade: &PilotUpgrade,
) -> AppResult<ProjectTemplateSnapshot> {
    use crate::inspection_yaml::{parse, Value};
    let version = upgrade
        .to_tag
        .strip_prefix('v')
        .ok_or_else(|| invalid("Expected a stable target release tag."))?;
    let slug = if source.id == "pim-notifications-cli" {
        "azd-pim"
    } else {
        "azd-risk-based-ca"
    };
    local_source::inspect(checkout)?;
    let helper = checkout.join(HELPER);
    if !helper.is_file() || !helper.canonicalize()?.starts_with(checkout.canonicalize()?) {
        return Err(invalid(
            "The exact target release does not package an upgrade helper.",
        ));
    }
    let manifest = parse(&std::fs::read_to_string(checkout.join("azure.yaml"))?)?;
    if manifest.get("name").and_then(Value::as_str) != Some(slug)
        || manifest
            .get("metadata")
            .and_then(|value| value.get("template"))
            .and_then(Value::as_str)
            != Some(format!("{slug}@{version}").as_str())
    {
        return Err(invalid(
            "The target template version does not match its release tag.",
        ));
    }
    source.commit = upgrade.to_revision.clone();
    source.manifest_sha256 = Some(hex::encode(Sha256::digest(std::fs::read(
        checkout.join("azd-gui.json"),
    )?)));
    validate_cli_pilot_checkout(&source, checkout)?;
    ProjectTemplateSnapshot::new(source)
}

async fn helper(
    stage: &Path,
    checkout: &Path,
    upgrade: &PilotUpgrade,
    apply: bool,
) -> AppResult<String> {
    let wrapper = tempfile::tempdir_in(
        checkout
            .parent()
            .ok_or_else(|| invalid("Invalid checkout location."))?,
    )?;
    let path = wrapper.path().join("Invoke-Upgrade.ps1");
    std::fs::write(&path, include_str!("pilot_upgrade.ps1"))?;
    let mut args = vec![
        "-NoLogo".into(),
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-File".into(),
        path.display().to_string(),
        "-Source".into(),
        checkout.display().to_string(),
        "-From".into(),
        upgrade.from_tag.clone(),
        "-To".into(),
        upgrade.to_tag.clone(),
    ];
    if apply {
        args.push("-Apply".into());
    }
    checked(
        CommandSpec::new(Executable::PowerShell, args).cwd(stage),
        "The target upgrade helper could not complete",
    )
    .await
}

#[tauri::command]
pub(crate) async fn preview_pilot_upgrade(
    state: State<'_, AppState>,
    project_path: String,
    upgrade: PilotUpgrade,
) -> AppResult<Preview> {
    let _guard = state.operations.begin_preparation()?;
    state.pilot_upgrade.lock()?.take();
    let project = state
        .database
        .project_by_path(&project_path)?
        .filter(|project| project.path == project_path)
        .ok_or_else(|| invalid("Open a saved pilot project before previewing an upgrade."))?;
    let source = project_source(&state.database, &project)?
        .ok_or_else(|| invalid("This project's pilot source could not be verified."))?;
    let repository = repository_path(&source.entry.repository)
        .ok_or_else(|| invalid("Invalid pilot repository."))?;
    let current = match discover(repository, &source.entry.commit, false, true).await {
        Some(SolutionUpdate::Available { pilot_upgrade, .. }) => pilot_upgrade,
        _ => None,
    };
    if current.as_ref() != Some(&upgrade) {
        return Err(invalid(
            "The upgrade offer changed. Check the published release again.",
        ));
    }
    let selection_revision = state
        .database
        .project_selection_revision(&project.path)?
        .ok_or_else(|| invalid("The saved project changed."))?;
    let checkout =
        release_checkout(&state.template_cache, &source.entry.repository, &upgrade).await?;
    let checkout_binding = local_source::inspect(checkout.path())?;
    let installed = target_contract(source.entry, checkout.path(), &upgrade)?;
    let project_root = Path::new(&project.path);
    let binding = local_source::inspect(project_root)?;
    let stage = local_source::stage_for_path(&binding, project_root, &state.template_cache)?;
    local_source::verify_for_path(&checkout_binding, checkout.path())?;
    let output = helper(stage.path(), checkout.path(), &upgrade, false).await?;
    if local_source::inspect(stage.path())?.content_digest != binding.content_digest {
        return Err(invalid("The target helper changed files during preview."));
    }
    let id = uuid::Uuid::new_v4().to_string();
    *state.pilot_upgrade.lock()? = Some(Prepared {
        id: id.clone(),
        created_at: Instant::now(),
        project,
        selection_revision,
        binding,
        upgrade,
        checkout,
        checkout_binding,
        stage,
        installed,
    });
    Ok(Preview { id, output })
}

#[tauri::command]
pub(crate) fn discard_pilot_upgrade(
    state: State<'_, AppState>,
    preview_id: String,
) -> AppResult<()> {
    let mut pending = state.pilot_upgrade.lock()?;
    if pending
        .as_ref()
        .is_some_and(|pending| pending.id == preview_id)
    {
        pending.take();
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn apply_pilot_upgrade(
    app: AppHandle,
    state: State<'_, AppState>,
    preview_id: String,
) -> AppResult<Applied> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

    let pending = {
        let mut slot = state.pilot_upgrade.lock()?;
        if !slot
            .as_ref()
            .is_some_and(|pending| pending.id == preview_id)
        {
            return Err(invalid("Preview the upgrade again before applying it."));
        }
        slot.take().expect("matched preview")
    };
    if pending.created_at.elapsed() > PREVIEW_LIFETIME {
        return Err(invalid("The upgrade preview expired. Preview it again."));
    }
    if !app.dialog().message(format!(
        "Apply the reviewed local upgrade from {} to {}?\n\nProject: {}\nTarget commit: {}\n\nThe patch preserves azd environments and does not deploy.",
        pending.upgrade.from_tag, pending.upgrade.to_tag, pending.project.path, pending.upgrade.to_revision
    )).title("Apply local pilot upgrade").kind(MessageDialogKind::Warning)
      .buttons(MessageDialogButtons::OkCancelCustom("Apply local upgrade".into(), "Cancel".into())).blocking_show() {
        return Err(invalid("Upgrade cancelled. Project files were not changed."));
    }
    let _lock = state.lock_environment_for_write().await;
    let _guard = state.operations.begin_preparation()?;
    state.execution_approvals.clear()?;
    let version = pending.upgrade.to_tag.trim_start_matches('v').to_string();
    let project = pending.apply(&state.database).await?;
    Ok(Applied { project, version })
}

impl Prepared {
    async fn apply(self, database: &Database) -> AppResult<ProjectSummary> {
        let path = Path::new(&self.project.path);
        if database.project_selection_revision(&self.project.path)? != Some(self.selection_revision)
        {
            return Err(invalid(
                "The saved project changed. Preview the upgrade again.",
            ));
        }
        local_source::verify_for_path(&self.binding, path)?;
        verify_tags(self.checkout.path(), &self.upgrade).await?;
        local_source::verify_for_path(&self.checkout_binding, self.checkout.path())?;
        let stage = self.stage.path();
        let metadata = tempfile::tempdir_in(
            stage
                .parent()
                .ok_or_else(|| invalid("Invalid stage location."))?,
        )?;
        let git_dir = metadata.path().join("git");
        checked(
            git_command(
                metadata.path(),
                [
                    "init",
                    "--quiet",
                    "--bare",
                    "--template=",
                    &git_dir.display().to_string(),
                ],
            ),
            "Could not initialize local patch metadata",
        )
        .await?;
        // The GUI verifies exact bytes. Isolate this transfer from the installed
        // template's line-ending and filter attributes, including Windows CRLF.
        let attributes_dir = git_dir.join("info");
        std::fs::create_dir_all(&attributes_dir)?;
        std::fs::write(
            attributes_dir.join("attributes"),
            "* -text -crlf -filter -working-tree-encoding -ident -diff\n",
        )?;
        let git = |work: &Path, args: &[&str]| {
            let mut command = vec![
                format!("--git-dir={}", git_dir.display()),
                format!("--work-tree={}", work.display()),
            ];
            command.extend(args.iter().map(|arg| arg.to_string()));
            git_command(work, command)
        };
        checked(
            git(stage, &["add", "--force", "--all", "--", "."]),
            "Could not snapshot the local preview",
        )
        .await?;
        let before = checked(
            git(stage, &["write-tree"]),
            "Could not snapshot the local preview",
        )
        .await?;
        helper(stage, self.checkout.path(), &self.upgrade, true).await?;
        for name in ["azure.yaml", "azd-gui.json"] {
            let current = std::fs::read(stage.join(name))?;
            let release = std::fs::read(self.checkout.path().join(name))?;
            let matches = if name == "azure.yaml" {
                normalized_manifest(&current) == normalized_manifest(&release)
            } else {
                current == release
            };
            if !matches {
                return Err(invalid("The upgraded manifest differs from the exact target release. Resolve local edits first."));
            }
        }
        if stage.join(".azure").exists() || stage.join(".git").exists() {
            return Err(invalid(
                "The target helper unexpectedly changed environment or Git metadata.",
            ));
        }
        let expected = local_source::inspect(stage)?.content_digest;
        checked(
            git(stage, &["add", "--force", "--all", "--", "."]),
            "Could not snapshot the upgraded files",
        )
        .await?;
        let after = checked(
            git(stage, &["write-tree"]),
            "Could not snapshot the upgraded files",
        )
        .await?;
        let patch = metadata.path().join("upgrade.patch");
        checked(
            git(
                stage,
                &[
                    "diff",
                    "--binary",
                    "--no-renames",
                    "--no-ext-diff",
                    "--no-textconv",
                    &format!("--output={}", patch.display()),
                    before.trim(),
                    after.trim(),
                    "--",
                    ".",
                ],
            ),
            "Could not prepare the reviewed local patch",
        )
        .await?;
        local_source::verify_for_path(&self.binding, path)?;
        let patch_path = patch.display().to_string();
        checked(
            git(path, &["apply", "--check", "--", &patch_path]),
            "The reviewed patch conflicts with local files",
        )
        .await?;
        checked(
            git(path, &["apply", "--", &patch_path]),
            "The reviewed local patch could not be applied",
        )
        .await?;
        if local_source::inspect(path)?.content_digest != expected {
            return Err(invalid(
                "The local files changed during apply. The saved release pin was not advanced.",
            ));
        }
        let version = self.upgrade.to_tag.trim_start_matches('v');
        if let Err(error) = database.record_pilot_upgrade(
            &self.project,
            self.selection_revision,
            &self.installed,
            &self.upgrade.from_revision,
            version,
        ) {
            if !local_source::inspect(path).is_ok_and(|actual| actual.content_digest == expected) {
                return Err(invalid(format!("The upgrade could not be recorded and the project changed during apply: {error}. Review the local files before retrying.")));
            }
            let recovery = checked(
                git(path, &["apply", "--reverse", "--", &patch_path]),
                "Could not restore the original files after a recording failure",
            )
            .await;
            return Err(invalid(match recovery {
                Ok(_) => format!(
                    "The upgrade could not be recorded and the local patch was reverted: {error}"
                ),
                Err(recovery) => format!("The upgrade could not be recorded: {error}. {recovery}"),
            }));
        }
        database
            .project_by_path(&self.project.path)?
            .ok_or_else(|| invalid("The upgraded project registration is unavailable."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires local v1/v2 release fixtures, azd, git and PowerShell; no network"]
    async fn actual_v1_pilots_upgrade_with_target_helpers_and_keep_original_pins() {
        let fixtures = std::path::PathBuf::from(
            std::env::var_os("AZD_GUI_TEST_UPGRADE_RELEASES")
                .expect("stage the exact local release fixtures"),
        );
        let root = tempfile::tempdir().unwrap();
        let database = Database::open(&root.path().join("projects.db")).unwrap();
        for (repo, crlf) in ["azd-pim", "azd-risk-based-ca"]
            .into_iter()
            .flat_map(|repo| [(repo, false), (repo, true)])
        {
            let fixture = fixtures.join(repo);
            let checkout = fixture.join("source");
            let id = format!("{repo}-{}", if crlf { "crlf" } else { "lf" });
            let project_path = root.path().join(&id);
            std::fs::create_dir(&project_path).unwrap();
            checked(
                CommandSpec::new(
                    Executable::Azd,
                    [
                        "init".into(),
                        "--template".into(),
                        fixture.join("v1-template").display().to_string(),
                        "--environment".into(),
                        "pilot".into(),
                        "--location".into(),
                        "westus2".into(),
                        "--subscription".into(),
                        "11111111-1111-1111-1111-111111111111".into(),
                        "--no-prompt".into(),
                    ],
                )
                .cwd(&project_path),
                "Could not initialize the actual v1 template",
            )
            .await
            .unwrap();
            assert!(!project_path.join(HELPER).exists());
            let runtime = project_path.join(".azure/pilot/.env");
            let environment = std::fs::read(&runtime).unwrap();
            let project = ProjectSummary {
                id,
                name: repo.into(),
                path: project_path.canonicalize().unwrap().display().to_string(),
                environment: Some("pilot".into()),
                template_id: None,
                revision: None,
                last_operation: None,
                state: "ready".into(),
            };
            database.upsert_project(&project).unwrap();
            let original_source = project_source(&database, &project).unwrap().unwrap();
            let manifest_path = project_path.join("azure.yaml");
            let original = std::fs::read_to_string(&manifest_path).unwrap();
            let lf_manifest = original.replace("\r\n", "\n");
            let manifest = if crlf {
                lf_manifest.replace("\n", "\r\n")
            } else {
                lf_manifest
            };
            std::fs::write(&manifest_path, &manifest).unwrap();
            let source = project_source(&database, &project).unwrap().unwrap();
            assert_eq!(source.entry.id, original_source.entry.id);
            assert_eq!(source.entry.commit, original_source.entry.commit);
            let eol = if crlf { "\r\n" } else { "\n" };
            std::fs::write(&manifest_path, format!("{manifest}# local change{eol}")).unwrap();
            assert!(project_source(&database, &project).unwrap().is_none());
            std::fs::write(&manifest_path, &manifest).unwrap();
            let upgrade = PilotUpgrade {
                from_tag: "v1.0.0".into(),
                from_revision: source.entry.commit.clone(),
                to_tag: "v2.0.0".into(),
                to_revision: entry_by_id(&source.entry.id).unwrap().commit,
            };
            verify_tags(&checkout, &upgrade).await.unwrap();
            let installed = target_contract(source.entry, &checkout, &upgrade).unwrap();

            // The local fixture grants no native or network bypass. Take a private
            // copy of the exact tagged repository for the same helper and apply path.
            let release = tempfile::tempdir_in(root.path()).unwrap();
            checked(
                git_command(
                    release.path(),
                    [
                        "clone",
                        "--quiet",
                        "--no-hardlinks",
                        checkout.to_str().unwrap(),
                        ".",
                    ],
                )
                .env("GIT_ALLOW_PROTOCOL", "file"),
                "Could not stage the local release simulation",
            )
            .await
            .unwrap();
            checked(
                git_command(
                    release.path(),
                    ["checkout", "--quiet", "--detach", &upgrade.to_revision],
                ),
                "Could not stage target helper",
            )
            .await
            .unwrap();
            // Exercise a changed file, then restore it and generate a fresh preview.
            let readme = project_path.join("README.md");
            let before = std::fs::read(&readme).unwrap();
            std::fs::write(&readme, "Conflicting local README").unwrap();
            let changed = local_source::inspect(&project_path).unwrap();
            let stage = local_source::stage_for_path(&changed, &project_path, root.path()).unwrap();
            assert!(helper(stage.path(), release.path(), &upgrade, false)
                .await
                .is_err());
            assert_eq!(std::fs::read(&runtime).unwrap(), environment);
            assert!(database
                .project_by_path(&project.path)
                .unwrap()
                .unwrap()
                .revision
                .is_none());
            assert_eq!(
                std::fs::read_to_string(&readme).unwrap(),
                "Conflicting local README"
            );
            std::fs::write(&readme, before).unwrap();

            let binding = local_source::inspect(&project_path).unwrap();
            let stage = local_source::stage_for_path(&binding, &project_path, root.path()).unwrap();
            helper(stage.path(), release.path(), &upgrade, false)
                .await
                .unwrap();
            assert_eq!(std::fs::read(&manifest_path).unwrap(), manifest.as_bytes());
            assert_eq!(
                std::fs::read(stage.path().join("azure.yaml")).unwrap(),
                manifest.as_bytes()
            );
            local_source::verify_for_path(&binding, &project_path).unwrap();
            assert_eq!(
                local_source::inspect(stage.path()).unwrap().content_digest,
                binding.content_digest
            );
            let original_pin = upgrade.from_revision.clone();
            let target = upgrade.to_revision.clone();
            let checkout_binding = local_source::inspect(release.path()).unwrap();
            let prepared = Prepared {
                id: "test-preview".into(),
                created_at: Instant::now(),
                selection_revision: database
                    .project_selection_revision(&project.path)
                    .unwrap()
                    .unwrap(),
                project,
                binding,
                upgrade,
                checkout: release,
                checkout_binding,
                stage,
                installed,
            };
            let applied = prepared.apply(&database).await.unwrap();
            assert_eq!(applied.revision.as_deref(), Some(target.as_str()));
            let installed_manifest = std::fs::read_to_string(&manifest_path).unwrap();
            let expected_manifest = std::fs::read_to_string(checkout.join("azure.yaml")).unwrap();
            assert_eq!(
                installed_manifest,
                expected_manifest.replace("\r\n", "\n").replace("\n", eol)
            );
            assert_eq!(
                database.pilot_upgrade_provenance(&applied.path).unwrap(),
                (original_pin, "2.0.0".into())
            );
            let checked_source = project_source(&database, &applied).unwrap().unwrap();
            assert_eq!(checked_source.entry.commit, target);
            assert_eq!(std::fs::read(&runtime).unwrap(), environment);
            assert_eq!(
                std::fs::read(project_path.join(HELPER)).unwrap(),
                std::fs::read(checkout.join(HELPER)).unwrap()
            );
            assert!(!project_path.join("reports").exists());
        }
    }
}
