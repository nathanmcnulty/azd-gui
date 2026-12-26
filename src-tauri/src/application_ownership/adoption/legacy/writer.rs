//! Measure the project's independent standalone save path. Never stage, load,
//! repair or execute these files. The GUI producer is a separate admission.
use super::*;

const FILES: [&str; 10] = [
    "azure.yaml",
    "scripts/Pre-Provision.ps1",
    "scripts/Post-Provision.ps1",
    "scripts/Pre-Down.ps1",
    "scripts/AzdPim.Common.psm1",
    "scripts/AzdPim.Checkpoint.cs",
    "scripts/AzdPim.Optional.psm1",
    "scripts/AzdPim.Graph.psm1",
    "scripts/AzdPim.Authentication.psm1",
    "scripts/AzdPim.OwnedLifecycle.psm1",
];

#[cfg(test)]
const SOURCE: &str = "f3217346733fc348ce5d07973809d5bd1035c3df";
#[cfg(test)]
const MANIFEST: &str = "e70ff8b7cb28dd45c6729efe56efc62499b575eb894e9b30ff5662f0b1203371";

#[cfg(test)]
pub(crate) fn fixture(path: &str) {
    let src = std::path::PathBuf::from(std::env::var_os("AZD_GUI_TEST_LEGACY_PIN_DIR").unwrap());
    let root = Path::new(path);
    std::fs::create_dir(root.join("scripts")).unwrap();
    for name in FILES {
        std::fs::copy(src.parent().unwrap().join(name), root.join(name)).unwrap();
    }
}

// A trusted review profile is not a claim about the checkout's revision.
// No production source or package has been admitted.
fn admitted() -> Option<(&'static str, &'static str)> {
    #[cfg(test)]
    {
        Some((SOURCE, MANIFEST))
    }
    #[cfg(not(test))]
    {
        None
    }
}

pub(super) fn verified(path: &str) -> Option<(&'static str, &'static str)> {
    let (source, expected) = admitted()?;
    let root = Root::open(Path::new(path)).ok()?;
    let scripts = Root::open(&Path::new(path).join("scripts")).ok()?;
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let dir = scripts.directory().metadata().ok()?;
    if dir.uid() != uid || dir.mode() & 0o022 != 0 {
        return None;
    }
    let mut digest = Sha256::new();
    for name in FILES {
        let file = root.file(name).ok()?;
        let m = file.metadata().ok()?;
        if m.nlink() != 1 || m.uid() != uid || m.mode() & 0o7022 != 0 {
            return None;
        }
        let bytes = crate::component_provenance::bounded_bytes(file, 1024 * 1024).ok()?;
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(Sha256::digest(bytes));
    }
    (hex::encode(digest.finalize()) == expected).then_some((source, expected))
}
