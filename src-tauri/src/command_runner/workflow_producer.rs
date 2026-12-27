//! Reviewed azd-pim source pin for offline qualification.
use super::{workflow_capture::provision_inputs::SavedProvisionInputs, OperationPersistence};
use crate::{
    component_provenance::{bounded_bytes, Root},
    error::{AppError, AppResult},
};
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::io::Write;
use std::path::Path;

pub(super) mod manifest;

#[cfg_attr(not(all(test, windows)), allow(dead_code))]
pub(super) const REVISION: &str = "13e2a5a9e6e672d26db5995de7dd397e1fce0a6c";
pub(super) const ENTRYPOINT: &str = "scripts/Post-Provision.Native.ps1";

// Raw Git bytes for the revocation-only producer, including the azd hook
// declaration and both files of the vendored Graph authentication module.
// The optional polling deployment and external Graph SDK/CLI are not enrolled.
pub(super) const ASSETS: &[(&str, u64, &str)] = &[
    (
        "azure.yaml",
        479,
        "5bfa1981235813ae4a33dbbba90ce1ef65a18aeed4935f91bad54d49a668ed5b",
    ),
    (
        ENTRYPOINT,
        823,
        "1b0f181a54a1584571eeaabebcc039c3635d4116be14fbfcfedb8bb0bc918dd3",
    ),
    (
        "scripts/Post-Provision.ps1",
        10461,
        "00194ae78c3c4919863ead8e8dcd5a500250e1beb56426016a78fda741911872",
    ),
    (
        "scripts/AzdPim.Common.psm1",
        28767,
        "404a2e97e900aca4acf7567b308b5235896be685635d8eb0b2e04a5819f12de9",
    ),
    (
        "scripts/AzdPim.Graph.psm1",
        77364,
        "c70cb7f8de941d346b0289a80e33d5c2bbbc403db59780e85815e9bb6d929b4e",
    ),
    (
        "scripts/AzdPim.Optional.psm1",
        40503,
        "ea0435e1c564a51f5fd5ed9e7063a196399b6c848a8d2731b21699ad9e8d3c2d",
    ),
    (
        "scripts/AzdPim.Authentication.psm1",
        7454,
        "93e2f6417704b66da0e39f7a08effa659987113755ecb3c35b8e66f896b2d947",
    ),
    (
        "scripts/vendor/Azd.GraphAuthentication/Azd.GraphAuthentication.psd1",
        932,
        "ec59e266d49a54c4bfac8180880f1eda317338d09f97b41d86181f73d8e46395",
    ),
    (
        "scripts/vendor/Azd.GraphAuthentication/Azd.GraphAuthentication.psm1",
        14841,
        "89d1964b3f6554f9b5c5291bed23a037fb9e2328dd2276a5e5b56a2e63b5702a",
    ),
    (
        "scripts/AzdPim.OwnedLifecycle.psm1",
        13580,
        "b6d4226d0b6c1a9d7c81fb5643dd64db1e0e9aa0d4571450aa84a13982ed9d1f",
    ),
];

// Exact local inputs for the revocation-only Bicep project and preserved validation hooks.
pub(super) const PROVISION_ASSETS: &[(&str, u64, &str)] = &[
    (
        "scripts/Pre-Provision.ps1",
        4499,
        "d6bea3f5e25ef14e700421bd46303bdad4718d704e3ce4ddd18209c39e08d830",
    ),
    (
        "scripts/Pre-Down.ps1",
        2864,
        "fbf583e66bf8f1d4d09f317c4e2076fb8d506e7847125f7d85c8db062f7cb23b",
    ),
    (
        "infra/main.bicep",
        4788,
        "af4f2e596c0be51d79f4681db5b3df2e6fbc3570cff23f3a4da8d73c995d6993",
    ),
    (
        "infra/main.parameters.json",
        1195,
        "d38c37b9facdb97c7098748a6cf672d338cdf9fad2d3eb97202f6f3cae5db968",
    ),
    (
        "infra/modules/polling-function.bicep",
        1824,
        "c4e3d93486df62fc529a81ddd99a9e8720423220b29c5a79806cebd8f8e87673",
    ),
    (
        "infra/modules/revocation-logic-app.bicep",
        5018,
        "77d53fe618d0ea840554748d05bd7cce1ea2514fca3906c077fe318fe70d2ab6",
    ),
    (
        "infra/modules/sentinel-notifications.bicep",
        5368,
        "83f3e31f4f2b9159eb1b6f412ff035dea9da810a5ce983bb6cae64bf1dd091d5",
    ),
    (
        "infra/vendor/Azd.AzureMonitorNotifications/logic-app-action-group.bicep",
        1235,
        "90b3dc9bc40c87b88052a021b390db8e7fc960dd7776a3f686ae2ee000b880f9",
    ),
    (
        "infra/vendor/Azd.AzureMonitorNotifications/scheduled-query-alert.bicep",
        2392,
        "a8a6940be9150b1e60670f3b866f515232769647df816a5f158c4a7f0c67b22b",
    ),
    (
        "infra/vendor/Azd.FlexScheduledPoller/flex-scheduled-poller-host.bicep",
        9404,
        "b659aa2d8c208ac66cc08dab3aa71707bb438d5a68fd932f649748b5bab22be3",
    ),
    (
        "scripts/AzdPim.Checkpoint.cs",
        9842,
        "1ca6aefe10dc8dffdf976bb65bfa8474249aa323a4a7f71653b0e5ce9278fae9",
    ),
];

const DEFERRED_MANIFEST_LENGTH: u64 = 359;
const DEFERRED_MANIFEST_SHA256: &str =
    "85e9808865d1d236c702a0805328135b6ee2a2a81a1f76e454d1cbdb649d514c";

// A future native issuer can acquire a private project from the installed raw
// source. This type carries only source provenance, never deployment authority.
// It is deliberately unavailable through Tauri commands or catalog inputs.
#[cfg_attr(not(test), allow(dead_code))]
pub(super) struct ProvisionProject {
    directory: tempfile::TempDir,
    saved_inputs: Option<SavedProvisionInputs>,
}

#[cfg_attr(not(test), allow(dead_code))]
impl ProvisionProject {
    pub(super) fn from_installed_resources(resource_dir: &Path) -> AppResult<Self> {
        if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            return Err(AppError::Invalid(
                "The pinned PIM checkpoint worker requires Linux x64.".into(),
            ));
        }

        let source = resource_dir.join("application-adoption/workflow-source");
        let root = Root::open(&source).map_err(|_| invalid())?;
        verify_inventory(&source, StageContents::Pristine)?;
        let mut files = Vec::with_capacity(ASSETS.len() + PROVISION_ASSETS.len());
        for &(path, length, digest) in ASSETS.iter().chain(PROVISION_ASSETS) {
            files.push((path, verify_file(&root, path, length, digest)?));
        }

        let mut builder = tempfile::Builder::new();
        builder.prefix("azd-gui-workflow-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let project = builder.tempdir()?;
        for (path, bytes) in files {
            let bytes = if path == "azure.yaml" {
                let original = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
                let projected = project_manifest(original)?;
                projected.into_bytes()
            } else {
                bytes
            };
            let destination = project.path().join(path);
            std::fs::create_dir_all(destination.parent().ok_or_else(invalid)?)?;
            use std::io::Write;
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(destination)?
                .write_all(&bytes)?;
        }
        verify_pristine_provision_project(project.path())?;
        Ok(Self {
            directory: project,
            saved_inputs: None,
        })
    }

    pub(super) fn path(&self) -> &Path {
        self.directory.path()
    }

    // Exercise a verified projection in the native Linux installer tests.
    #[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
    pub(super) fn with_saved_inputs(mut self, inputs: SavedProvisionInputs) -> AppResult<Self> {
        verify_pristine_provision_project(self.path())?;
        inputs.write_new(self.path())?;
        verify_project(self.path(), StageContents::ProjectedInputs)?;
        inputs.verify_files(self.path())?;
        self.saved_inputs = Some(inputs);
        Ok(self)
    }

    pub(super) fn verify_before_spawn(&self, persistence: &OperationPersistence) -> AppResult<()> {
        let Some(inputs) = &self.saved_inputs else {
            return verify_pristine_provision_project(self.path());
        };
        inputs.recheck(persistence)?;
        verify_project(self.path(), StageContents::ProjectedInputs)?;
        inputs.verify_files(self.path())
    }
}

fn project_manifest(original: &str) -> AppResult<String> {
    let projected = manifest::defer_postprovision(original).ok_or_else(invalid)?;
    if projected.len() as u64 != DEFERRED_MANIFEST_LENGTH
        || hex::encode(Sha256::digest(projected.as_bytes())) != DEFERRED_MANIFEST_SHA256
    {
        return Err(invalid());
    }
    Ok(projected)
}

pub(super) fn verify_provision_project(project: &Path) -> AppResult<()> {
    verify_project(project, StageContents::OperationOutputs)
}

pub(super) fn verify_pristine_provision_project(project: &Path) -> AppResult<()> {
    verify_project(project, StageContents::Pristine)
}

#[derive(Clone, Copy)]
enum StageContents {
    Pristine,
    ProjectedInputs,
    OperationOutputs,
}

fn verify_project(project: &Path, contents: StageContents) -> AppResult<()> {
    let root = Root::open(project).map_err(|_| invalid())?;
    verify_file(
        &root,
        "azure.yaml",
        DEFERRED_MANIFEST_LENGTH,
        DEFERRED_MANIFEST_SHA256,
    )?;
    for &(path, length, digest) in ASSETS.iter().chain(PROVISION_ASSETS) {
        if path != "azure.yaml" {
            verify_file(&root, path, length, digest)?;
        }
    }
    // Outputs are never a source pin or imported into the registered project.
    verify_inventory(project, contents)
}

fn verify_inventory(project: &Path, contents: StageContents) -> AppResult<()> {
    let expected = ASSETS
        .iter()
        .chain(PROVISION_ASSETS)
        .map(|(name, _, _)| Path::new(name));
    let mut directories = vec![project.to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).map_err(|_| invalid())? {
            let entry = entry.map_err(|_| invalid())?;
            let path = entry.path();
            let relative = path.strip_prefix(project).map_err(|_| invalid())?;
            let kind = entry.file_type().map_err(|_| invalid())?;
            if kind.is_dir()
                && match relative.to_str() {
                    Some(".azure") => !matches!(contents, StageContents::Pristine),
                    Some("reports") => matches!(contents, StageContents::OperationOutputs),
                    _ => false,
                }
            {
                continue;
            }
            if kind.is_dir() && expected.clone().any(|p| p.starts_with(relative)) {
                directories.push(path);
            } else if !kind.is_file() || !expected.clone().any(|p| p == relative) {
                return Err(invalid());
            }
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires the staged pinned PIM sources"]
fn checks_real_provisioning_view_and_rejects_source_drift() {
    let packaged =
        std::path::PathBuf::from(std::env::var_os("AZD_GUI_WORKFLOW_PROVISION_FIXTURE").unwrap());
    verify_provision_project(&packaged).unwrap();
    let temp = tempfile::tempdir().unwrap();
    for &(path, _, _) in ASSETS.iter().chain(PROVISION_ASSETS) {
        let destination = temp.path().join(path);
        std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
        std::fs::copy(packaged.join(path), destination).unwrap();
    }
    verify_provision_project(temp.path()).unwrap();
    let config = temp.path().join("infra/bicepconfig.json");
    std::fs::write(&config, b"{}").unwrap();
    assert!(verify_provision_project(temp.path()).is_err());
    std::fs::remove_file(config).unwrap();
    let owned_transport = "scripts/AzdPim.OwnedLifecycle.psm1";
    std::fs::remove_file(temp.path().join(owned_transport)).unwrap();
    assert!(verify_provision_project(temp.path()).is_err());
    std::fs::copy(
        packaged.join(owned_transport),
        temp.path().join(owned_transport),
    )
    .unwrap();
    std::fs::write(temp.path().join("scripts/Pre-Provision.ps1"), b"changed").unwrap();
    assert!(verify_provision_project(temp.path()).is_err());
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
#[ignore = "requires pinned installer resources and local stock azd"]
fn stages_installed_source_privately_and_stock_azd_does_not_dispatch_the_producer() {
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

    let resources = PathBuf::from(std::env::var_os("AZD_GUI_WORKFLOW_RESOURCE_FIXTURE").unwrap());
    let original = resources.join("application-adoption/workflow-source");
    let original_manifest = fs::read_to_string(original.join("azure.yaml")).unwrap();
    let project = ProvisionProject::from_installed_resources(&resources).unwrap();
    let staged = project.path().to_owned();
    assert_eq!(
        fs::metadata(&staged).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(!staged.starts_with(&resources));
    assert!(!staged.join(".azure").exists());
    assert!(!staged.join("reports").exists());
    assert_eq!(
        fs::read_to_string(staged.join("azure.yaml")).unwrap(),
        manifest::defer_postprovision(&original_manifest).unwrap()
    );
    for &(path, _, _) in ASSETS.iter().chain(PROVISION_ASSETS) {
        if path != "azure.yaml" {
            assert_eq!(
                fs::read(staged.join(path)).unwrap(),
                fs::read(original.join(path)).unwrap()
            );
        }
    }

    let env = staged.join(".azure/dev");
    fs::create_dir_all(&env).unwrap();
    fs::write(env.join(".env"), "AZURE_ENV_NAME=dev\n").unwrap();
    assert!(verify_pristine_provision_project(&staged).is_err());
    verify_provision_project(&staged).unwrap();
    let config = tempfile::tempdir().unwrap();
    let azd = PathBuf::from(std::env::var_os("AZD_GUI_WORKFLOW_TEST_AZD").unwrap());
    let output = Command::new(azd)
        .current_dir(&staged)
        .env_clear()
        .env("AZD_CONFIG_DIR", config.path())
        .env("AZURE_DEV_COLLECT_TELEMETRY", "no")
        .args([
            "hooks",
            "run",
            "postprovision",
            "--environment",
            "dev",
            "--no-prompt",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stock azd rejected deferred dispatch: {output:?}"
    );
    assert!(!staged.join("reports").exists());
    assert_eq!(
        fs::read_to_string(original.join("azure.yaml")).unwrap(),
        original_manifest
    );

    drop(project);
    assert!(!staged.exists());

    let altered = tempfile::tempdir().unwrap();
    let altered_source = altered.path().join("application-adoption/workflow-source");
    for &(path, _, _) in ASSETS.iter().chain(PROVISION_ASSETS) {
        let destination = altered_source.join(path);
        fs::create_dir_all(destination.parent().unwrap()).unwrap();
        fs::copy(original.join(path), destination).unwrap();
    }
    let extra = altered_source.join("infra/bicepconfig.json");
    fs::write(&extra, b"{}").unwrap();
    assert!(ProvisionProject::from_installed_resources(altered.path()).is_err());
    fs::remove_file(extra).unwrap();
    let replaced = altered_source.join(ENTRYPOINT);
    fs::remove_file(&replaced).unwrap();
    std::os::unix::fs::symlink(original.join(ENTRYPOINT), &replaced).unwrap();
    assert!(ProvisionProject::from_installed_resources(altered.path()).is_err());
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
#[test]
fn refuses_workflow_stage_on_unqualified_checkpoint_platforms() {
    let resources = tempfile::tempdir().unwrap();
    match ProvisionProject::from_installed_resources(resources.path()) {
        Err(AppError::Invalid(message)) => assert!(message.contains("requires Linux x64")),
        _ => panic!("unexpected platform admission"),
    }
}

fn verify_file(root: &Root, path: &str, length: u64, digest: &str) -> AppResult<Vec<u8>> {
    let bytes =
        bounded_bytes(root.file(path).map_err(|_| invalid())?, length).map_err(|_| invalid())?;
    if bytes.len() as u64 != length || hex::encode(Sha256::digest(&bytes)) != digest {
        return Err(invalid());
    }
    Ok(bytes)
}

#[cfg(test)]
pub(super) struct VerifiedPackage {
    manifest: String,
    pub(super) entrypoint: Vec<u8>,
}

#[cfg(test)]
impl VerifiedPackage {
    /// Install only into a caller-owned, isolated stage. Never overwrite the
    /// reviewed source manifest or a previously prepared provisioning view.
    pub(super) fn stage_provision_manifest(&self, stage: &Path) -> AppResult<()> {
        let deferred = manifest::defer_postprovision(&self.manifest).ok_or_else(invalid)?;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(stage.join("azure.yaml"))?
            .write_all(deferred.as_bytes())?;
        Ok(())
    }
}

fn invalid() -> AppError {
    AppError::Invalid("The pinned workflow producer files could not be verified.".into())
}

/// Verify every source file before issuing a provisioning view.
#[cfg(test)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn verify_source(root: &Path) -> AppResult<VerifiedPackage> {
    let root = Root::open(root).map_err(|_| invalid())?;
    let mut entrypoint = None;
    let mut manifest = None;
    for &(path, length, digest) in ASSETS {
        let bytes = verify_file(&root, path, length, digest)?;
        match path {
            ENTRYPOINT => entrypoint = Some(bytes),
            "azure.yaml" => manifest = Some(String::from_utf8(bytes).map_err(|_| invalid())?),
            _ => {}
        }
    }
    Ok(VerifiedPackage {
        manifest: manifest.ok_or_else(invalid)?,
        entrypoint: entrypoint.ok_or_else(invalid)?,
    })
}

#[test]
fn removes_only_the_exact_reviewed_hook_and_refuses_ambiguous_entries() {
    let before = "name: example\nhooks:\n  preprovision: {shell: sh, run: ./validate.sh}\n";
    let after = "  predown: {shell: sh, run: ./validate-down.sh}\n";
    let original = [before, manifest::POSTPROVISION, after].concat();
    assert_eq!(
        manifest::defer_postprovision(&original),
        Some([before, after].concat())
    );
    assert!(manifest::defer_postprovision(before).is_none());
    assert!(
        manifest::defer_postprovision(&[&original, manifest::POSTPROVISION].concat()).is_none()
    );
    assert!(manifest::defer_postprovision(&original.replace("hooks:", "infra:")).is_none());
    let stage = tempfile::tempdir().unwrap();
    let package = VerifiedPackage {
        manifest: original,
        entrypoint: Vec::new(),
    };
    assert!(package.entrypoint.is_empty());
    package.stage_provision_manifest(stage.path()).unwrap();
    assert_eq!(
        std::fs::read_to_string(stage.path().join("azure.yaml")).unwrap(),
        [before, after].concat()
    );
    assert!(package.stage_provision_manifest(stage.path()).is_err());
}
