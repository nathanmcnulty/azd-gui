//! Reviewed azd-pim source pin for offline qualification.
use crate::{
    component_provenance::{bounded_bytes, Root},
    error::{AppError, AppResult},
};
use sha2::{Digest, Sha256};
use std::{io::Write, path::Path};

pub(super) mod manifest;

#[cfg_attr(not(windows), allow(dead_code))]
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

pub(super) struct VerifiedPackage {
    manifest: String,
    pub(super) entrypoint: Vec<u8>,
}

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
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn verify_source(root: &Path) -> AppResult<VerifiedPackage> {
    let root = Root::open(root).map_err(|_| invalid())?;
    let mut entrypoint = None;
    let mut manifest = None;
    for &(path, length, digest) in ASSETS {
        let bytes = bounded_bytes(root.file(path).map_err(|_| invalid())?, length)
            .map_err(|_| invalid())?;
        if bytes.len() as u64 != length || hex::encode(Sha256::digest(&bytes)) != digest {
            return Err(invalid());
        }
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
