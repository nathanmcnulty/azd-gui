# Tauri Utils 2.11.0

This is the crates.io package whose SHA-256 is
`4b3bb2217a2c5632f25a375c305f5a1f9b3beaa7b0614a21e79f297b6b3cbc92`.
The package manifests and source are provided under the accompanying licenses.
The only change from that archive is to build serde_with with its macros
feature and without its default features in the Cargo manifest. Tauri Utils
uses its skip_serializing_none attribute. This removes chrono from the
resolved lockfile.

cargo-audit skips path dependencies when checking the registry identity.
The application lock is still audited in full with denied warnings. The
supplemental lock names the original crates.io package so cargo-audit also
checks its registry advisories and yank status. The supplemental lock is
solely an audit input and is never used to build the app.

When the matching upstream fix ships, remove the local Cargo patch and crate,
resolve the registry version, and remove the supplemental lock and audit.
