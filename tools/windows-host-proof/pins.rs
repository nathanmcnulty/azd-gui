// Keep the exact staged bytes open without write/delete sharing across
// all launches. The reviewed checkout and runtime are supervisor inputs.
use super::*;
use std::{
    fs::{File, OpenOptions},
    io::Read as _,
    os::windows::fs::OpenOptionsExt,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ};

pub(super) fn retain(base: &Path, pim: &Path) -> Vec<File> {
    let pins: Value = serde_json::from_str(include_str!("fixture.json")).unwrap();
    let source = |path: &str| {
        let bytes = std::fs::read(pim.join(path)).unwrap();
        assert_eq!(hash(&bytes), pins["sha256"][path]);
        bytes
    };
    let mut common = source("scripts/AzdPim.Common.psm1");
    common.extend_from_slice(b"\r\n");
    common.extend(source("tests/windows-checkpoint/FixtureAdapter.ps1"));
    [
        ("start.ps1", include_bytes!("Start-Worker.ps1").to_vec()),
        (
            "worker.ps1",
            include_bytes!("../../src-tauri/src/adoption_worker.ps1").to_vec(),
        ),
        (
            "Adopt-Application.Native.ps1",
            source("scripts/Adopt-Application.Native.ps1"),
        ),
        (
            "AzdPim.Optional.psm1",
            source("scripts/AzdPim.Optional.psm1"),
        ),
        ("AzdPim.Common.psm1", common),
        (
            "AzdPim.WindowsCheckpoint.cs",
            source("tests/windows-checkpoint/AzdPim.WindowsCheckpoint.cs"),
        ),
    ]
    .into_iter()
    .map(|(name, expected)| {
        let file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(base.join(name))
            .unwrap();
        assert_eq!(file.metadata().unwrap().len(), expected.len() as u64);
        let mut bytes = Vec::new();
        (&file)
            .take(expected.len() as u64 + 1)
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(hash(&bytes), hash(&expected), "{name}");
        file
    })
    .collect()
}
