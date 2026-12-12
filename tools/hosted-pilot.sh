#!/usr/bin/env bash
# Disposable Ubuntu qualification only. Build from the immutable parent.
set -euo pipefail
umask 077
parent=aceeeb3c4516cd82892889f73c50c13398b07461
pin=3764c84b1a228092f88cc4e4c7b86c2be80feae8
case_name=graph_session::tests::saved_pilot_selection_reaches_verifier_without_writes
report="$RUNNER_TEMP/linux-pilot.json"
[[ ! -e $report && ! -L $report && $(git rev-parse "$parent^{tree}") == d2ed5f1469a3f7ef2b3b26bd6bf9cf583d9d0448 ]]
work=$(mktemp -d "$HOME/gui-pilot.XXXXXXXX")
mkdir "$work"/{source,home,tmp}
git archive "$parent" | tar -x -C "$work/source"
cd "$work/source"
export TMPDIR="$work/tmp" DOTNET_CLI_TELEMETRY_OPTOUT=1 DOTNET_NOLOGO=1
export CARGO_TARGET_DIR="$work/target" RUSTUP_TOOLCHAIN=1.94.0

# The saved review consumes the synthetic catalog's repository and revision.
# Check that public commit alone. No adoption package is loaded by this case.
fixture=src-tauri/tests/fixtures/pim-review.fixture.json
fixture_hash=afaa3c33c0c1edc9d67a3d2e1888a75888f43d70a0bfbd648d62f6dfe288c0f7
commit_hash=5df9fb377940b9a4009f3829f2220f90b7abffe4126275389510c09fe376fb18
printf '%s  %s\n' "$fixture_hash" "$fixture" | sha256sum --check --strict --status
jq -e --arg pin "$pin" '.repository == "https://github.com/nathanmcnulty/azd-pim"
    and .commit == $pin and .trusted == false and .platforms == []' "$fixture" >/dev/null
git init -q -b provenance "$work/pim"
timeout -k 5s 60s env -i PATH=/usr/bin:/bin HOME="$work/home" GIT_CONFIG_NOSYSTEM=1 GIT_TERMINAL_PROMPT=0 \
    git -C "$work/pim" -c credential.helper= fetch -q --no-tags --depth=1 --filter=tree:0 \
    https://github.com/nathanmcnulty/azd-pim.git "$pin"
[[ $(git -C "$work/pim" rev-parse FETCH_HEAD) == "$pin" ]]
git -C "$work/pim" cat-file commit FETCH_HEAD >"$work/commit"
printf '%s  %s\n' "$commit_hash" "$work/commit" | sha256sum --check --strict --status

pwsh -NoLogo -NoProfile -NonInteractive -File scripts/assert-powershell-version.ps1
manifest=src-tauri/Cargo.toml
timeout -k 10s 180s cargo fetch --manifest-path "$manifest" --locked --target x86_64-unknown-linux-gnu
# build.rs publishes the locked production adapter into Cargo's output directory.
timeout -k 10s 720s cargo test --manifest-path "$manifest" --locked --offline --lib --no-run \
    --message-format=json-render-diagnostics >"$work/build.jsonl"
test_bin=$(jq -ser '
    [.[] | select(.reason == "compiler-artifact" and .target.name == "azd_gui_lib"
                   and .profile.test == true and .executable != null) | .executable]
    | if length == 1 then .[0] else error("Expected one native library test binary") end
' "$work/build.jsonl")
[[ $test_bin == "$CARGO_TARGET_DIR"/* && -x $test_bin && -f $test_bin && ! -L $test_bin ]]
(
    # Resolve the .NET 8 SDK from the production adapter's global.json.
    cd src-tauri/graph-adapter
    timeout -k 10s 120s dotnet publish ../graph-adapter-tests/AzdGui.GraphAdapter.Tests.csproj \
        --configuration Release --output "$work/managed" -p:RestoreLockedMode=true --nologo
)
[[ -s $work/managed/AzdGui.GraphAdapter.Tests.dll && -s $work/managed/AzdGui.GraphAdapter.dll ]]

# No host credentials, adoption inputs or runner workflow commands cross this boundary.
timeout -k 5s 90s env -i HOME="$work/home" TMPDIR="$TMPDIR" PATH="$(dirname "$(command -v pwsh)"):/usr/bin:/bin" \
    POWERSHELL_TELEMETRY_OPTOUT=1 POWERSHELL_UPDATECHECK=Off AZD_GUI_GRAPH_TEST_ADAPTER_DIR="$work/managed" \
    "$test_bin" --ignored --exact "$case_name" --test-threads=1 --color never --format pretty \
    >"$work/result" 2>"$work/stderr"
[[ ! -s $work/stderr ]]
python3 - "$work/result" "$report" "$case_name" "$parent" "$pin" "$fixture_hash" "$commit_hash" <<'PY'
import hashlib, json, os, re, sys

path, report, case, parent, pin, fixture_hash, commit_hash = sys.argv[1:]
with open(path, 'rb') as stream:
    raw = stream.read(2049)
pattern = (rb'\nrunning 1 test\ntest ' + re.escape(case.encode('ascii')) +
           rb' \.\.\. ok\n\ntest result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; '
           rb'[1-9][0-9]{0,5} filtered out; finished in [0-9]{1,2}\.[0-9]{2}s\n\n')
if not re.fullmatch(pattern, raw):
    raise SystemExit('Expected exactly one successful saved pilot test')
summary = dict(scope='offline-saved-pilot-selection', supervisor=os.environ['GITHUB_SHA'],
               run=os.environ['GITHUB_RUN_ID'], attempt=1, gui=parent, case=case,
               passed=1, failed=0, ignored=0, transcriptSha256=hashlib.sha256(raw).hexdigest(),
               reviewFixtureSha256=fixture_hash, pimCatalogRevision=pin, pimCommitSha256=commit_hash)
with open(report, 'x', encoding='ascii') as stream:
    json.dump(summary, stream, indent=2)
PY
