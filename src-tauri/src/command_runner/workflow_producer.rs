//! Reviewed azd-pim source pin for offline qualification.
use crate::{
    component_provenance::{bounded_bytes, Root},
    error::{AppError, AppResult},
};
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::io::Write;
use std::path::Path;

#[cfg(test)]
pub(super) mod manifest;

#[cfg_attr(not(all(test, windows)), allow(dead_code))]
pub(super) const REVISION: &str = "6b12bf8e5d0abc82ba7bb74f6e44b86572dc8c50";
pub(super) const ENTRYPOINT: &str = "scripts/Post-Provision.Native.ps1";

// Raw Git bytes for the revocation-only producer, including the azd hook
// declaration and both files of the vendored Graph authentication module.
// The optional polling deployment and external Graph SDK/CLI are not enrolled.
pub(super) const ASSETS: &[(&str, u64, &str)] = &[
    (
        "azure.yaml",
        479,
        "6630471554d43bf311f39d8f5ed3e1891363bda1a1f86d9ae0fa8c3133054589",
    ),
    (
        ENTRYPOINT,
        617,
        "94117df6eb860995f8fed952737269a12836041b21d289182440477c33f3d2df",
    ),
    (
        "scripts/Post-Provision.ps1",
        8301,
        "8aaeec99b26c3afa16dd16605bf22f10bd41d6bfe1d4af796dd75dcf2a023726",
    ),
    (
        "scripts/AzdPim.Common.psm1",
        26954,
        "5643d943493433d1ed2760e30c4c310abebaeaa9fa65febaaf4f9bd6dfb9592b",
    ),
    (
        "scripts/AzdPim.Graph.psm1",
        66248,
        "6d9fd45b095ce0f1447e34cf7c90fd272a67a94dc07a4069eb14728cd342e60c",
    ),
    (
        "scripts/AzdPim.Optional.psm1",
        38752,
        "55b54b58aa7f11a278afcfe015bd41261cf3dc27e77569e8ebf869a03a138021",
    ),
    (
        "scripts/AzdPim.Authentication.psm1",
        4556,
        "d8f506e2c2ad0d4d5018921ee98eaf15967f4f43b052b0d096b23e579ee3fa02",
    ),
    (
        "scripts/vendor/Azd.GraphAuthentication/Azd.GraphAuthentication.psd1",
        932,
        "6994ecd6dc301649c9c5c53d43ff39e0a930e61c43e443772e9ee0bafc948729",
    ),
    (
        "scripts/vendor/Azd.GraphAuthentication/Azd.GraphAuthentication.psm1",
        9773,
        "f727f0680a6f11be057d5a0993c6fec9917d7de8870685427a5ec8ca4d739b5e",
    ),
];

// Exact local inputs for the revocation-only Bicep project and preserved validation hooks.
pub(super) const PROVISION_ASSETS: &[(&str, u64, &str)] = &[
    (
        "scripts/Pre-Provision.ps1",
        4427,
        "f2b7a29cd2ca5e18ceb673a6f34f8a8c7b204642e7d2e29713b8f87e1ecf93b1",
    ),
    (
        "scripts/Pre-Down.ps1",
        2607,
        "69e289088b195a96408b33b6b83af23a1e88655bb79f34747f8311edb8ef19c4",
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
        2382,
        "fbb1ba6a7caf1085cce8d1a0ae69a98270b2f587aab9370f23fee145ac46968e",
    ),
    (
        "infra/vendor/Azd.FlexScheduledPoller/flex-scheduled-poller-host.bicep",
        6962,
        "1440b6e809c4642e3cf9af4cf3f50377a2cadfd9713e7c9e6e2e155a2d1bc70b",
    ),
    (
        "scripts/AzdPim.Checkpoint.cs",
        9842,
        "1ca6aefe10dc8dffdf976bb65bfa8474249aa323a4a7f71653b0e5ce9278fae9",
    ),
];

const DEFERRED_MANIFEST_LENGTH: u64 = 359;
const DEFERRED_MANIFEST_SHA256: &str =
    "57b35b4d94ac77657d912b427da7613710fe2d68083304371bed542340ed66a9";

pub(super) fn verify_provision_project(project: &Path) -> AppResult<()> {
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
            if kind.is_dir() && matches!(relative.to_str(), Some(".azure" | "reports")) {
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
    std::fs::write(temp.path().join("scripts/Pre-Provision.ps1"), b"changed").unwrap();
    assert!(verify_provision_project(temp.path()).is_err());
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
