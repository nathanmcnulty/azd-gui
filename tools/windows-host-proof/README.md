# Offline Windows GUI ownership proof (#59, #161)

This is an isolated Rust test crate. The application, pilot, production PIM
loader and release workflows have no dependency on it. Run 48949782014
(supervisor e3ffbe376f38785ecef36d567ae38855c18c1be6) qualified the **PIM
fixture only**. Its exact ten raw hashes, commit and tree are in fixture.json.
The parent GUI draft is 0270ed0653f48466f8782feee8c27658b125dced.

The host compiles the GUI's actual decision, response, bounds, protocol,
projection and receipt checks. A separate PowerShell process loads the exact
offline candidate and runs the GUI worker with the disposable Common + adapter
composition. Rust supplies fixed synthetic evidence. No UI, database, credential
provider, ARM, Graph or deployment is involved. This does not qualify runtime
installation, production path admission, interrupted transaction recovery or
the full GUI.

## Independent review and execution

Review the entire GUI delta and lockfile against the parent. Verify the clean
read-only GUI tree and fixture.json against independent evidence before running
any build or script. Use a clean detached PIM checkout at
558036d82caa8d8fea9c41f151df7cdd0e039c47 with no line ending conversion.
Select trusted Git, Rust 1.94 with cached locked dependencies, and a separately
verified x64 PowerShell 7.6.6 installation. Keep tools and source immutable.
Run offline without credentials in a disposable supervisor with a hard process
tree timeout. No elevation, policy changes, grants or fallback filesystem.

From this directory, portable checks are `cargo test --locked --offline --lib`
and `pwsh -NoProfile -NonInteractive -File ./Prepare.ps1 -Pim <absolute-checkout> -VerifyOnly`.
The latter checks Git identity, byte pins, parsing and candidate ABI.
Cross-check with `cargo check --locked --offline --tests --target x86_64-pc-windows-msvc`.

For native testing first require the exact PIM qualification on a suitable
Windows x64 runner (build 19041+). Use the same prerequisites documented in
its tests/windows-checkpoint/README.md including existing owner-test authority
and symbolic link support. Use a fresh empty canonical private scratch outside
both checkouts on fixed NTFS with a protected single inheritable user full
control rule. Set TMP, TEMP and TMPDIR to it before starting. Set PROOF_PWSH
and PROOF_PIM to the approved absolute executable and PIM checkout paths.
Use a separate build target directory. Run only the parent test.

```powershell
cargo test --locked --offline --lib native::offline_windows_host -- --ignored --exact --nocapture
if ($LASTEXITCODE) { throw 'Host proof failed' }
```

Require exactly one executed passing parent test with all eight case markers,
including legacy, oversize, weak, redirect, abort, decline, create and replace.
A zero-test exit is insufficient. Retain stdout, stderr, tool identities, hashes
and scratch for independent inspection before disposing of the runner.

## Review points

* The GUI owns zero-share list access on .azure through child exit and readback.
  The producer must acquire the project root while GUI metadata handles remain
  open. A separate contender must observe two sharing violations at each bound
  callback. Check the callback identity and byte snapshots and root reacquisition.
* Review ancestor assumptions, protected DACL representation, no-reparse opens,
  single-link state, and file identity across replacement. The private generated
  namespace assumes trusted ancestors and cooperating writers. It cannot defend
  against malicious same-user processes, administrators or drive remapping.
* Existing priors are exactly 1 MiB with JSON whitespace padding. Only the
  read-only inspection case accepts up to 6 MiB + 4096 bytes. The producer
  never receives legacy files. Decline and dropped authority must preserve
  identity and bytes. Success requires the exact receipt and full projected
  readback, with another insertion rejected locally. No worker retry, repair
  or recovery write follows an abort, timeout or ambiguous result.
