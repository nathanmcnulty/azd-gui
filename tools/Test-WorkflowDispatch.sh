#!/usr/bin/env bash
# Local-only fixture. The stock azd CLI dispatches hooks. The provider writes
# one synthetic locator. Azure provisioning and production admission are outside this test.
set -euo pipefail
umask 077

if [[ $# != 2 ]]; then
    echo "Usage: $0 <PIM checkout> <verified PIM main ref>" >&2
    exit 2
fi
pim=$(realpath "$1")
main=$2
gui=$(cd "$(dirname "$0")/.." && pwd)
producer="$gui/src-tauri/src/command_runner/workflow_producer.rs"
azd=$(realpath "$(command -v azd)")
pwsh=$(realpath "$(command -v pwsh)")
work=$(mktemp -d "${TMPDIR:-/tmp}/gui-workflow-dispatch.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir -p "$work"/{package,original,staged,home,config}
python3 - "$producer" "$pim" "$main" "$work/package" <<'PY'
import hashlib
from pathlib import Path
import re
import subprocess
import sys

source, pim, main, stage = sys.argv[1:]
text = Path(source).read_text()
revision = re.search(r'const REVISION: &str = "([0-9a-f]{40})"', text).group(1)
entrypoint = re.search(r'const ENTRYPOINT: &str = "([^"]+)"', text).group(1)
subprocess.run(["git", "-C", pim, "merge-base", "--is-ancestor", revision, main], check=True)
assets = re.findall(r'\(\s*("[^"\n]+"|ENTRYPOINT),\s*(\d+),\s*"([0-9a-f]{64})",\s*\)', text.split("pub(super) const PROVISION_ASSETS:", 1)[0])
# Verify the complete reviewed hook set, including the owned lifecycle adapter.
expected = {
    "azure.yaml", "scripts/Post-Provision.Native.ps1", "scripts/Post-Provision.ps1",
    "scripts/AzdPim.Common.psm1", "scripts/AzdPim.Graph.psm1",
    "scripts/AzdPim.Optional.psm1", "scripts/AzdPim.Authentication.psm1",
    "scripts/AzdPim.OwnedLifecycle.psm1",
    "scripts/vendor/Azd.GraphAuthentication/Azd.GraphAuthentication.psd1",
    "scripts/vendor/Azd.GraphAuthentication/Azd.GraphAuthentication.psm1",
}
enrolled = {
    (entrypoint if name == "ENTRYPOINT" else name.strip('"')): (int(length), digest)
    for name, length, digest in assets
}
if len(assets) != len(expected) or enrolled.keys() != expected:
    sys.exit("Unexpected, duplicate or missing workflow hook assets")
for path, (length, digest) in enrolled.items():
    data = subprocess.check_output(["git", "-C", pim, "show", f"{revision}:{path}"])
    if len(data) != length or hashlib.sha256(data).hexdigest() != digest:
        sys.exit(f"Workflow hook asset mismatch: {path}")
    dest = Path(stage, path)
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_bytes(data)
PY

# Exercise the exact Rust manifest projection with the pinned PIM manifest and
# with a synthetic manifest accepted by the GUI coordinator.
cp "$gui/src-tauri/src/command_runner/workflow_producer/manifest.rs" "$work/manifest.rs"
cat > "$work/project.rs" <<'RUST'
mod manifest;
fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    let pinned = std::fs::read_to_string(&args[1]).unwrap();
    let projected = manifest::defer_postprovision(&pinned).unwrap();
    assert_eq!(pinned, projected.replacen("  predown:", &format!("{}  predown:", manifest::POSTPROVISION), 1));
    let synthetic = manifest::validation_fixture();
    std::fs::write(&args[2], &synthetic).unwrap();
    std::fs::write(&args[3], manifest::defer_postprovision(&synthetic).unwrap()).unwrap();
}
RUST
rustc --edition=2021 --cfg test "$work/project.rs" -o "$work/project"
"$work/project" "$work/package/azure.yaml" "$work/original/azure.yaml" "$work/staged/azure.yaml"

trace="$work/trace"
id=/subscriptions/22222222-2222-4222-8222-222222222222/resourcegroups/rg-fixture/providers/microsoft.logic/workflows/fixture
hostname=example.logic.azure.com
for variant in original staged; do
    project="$work/$variant"
    mkdir -p "$project"/{scripts,infra/scripts,.azure/dev}
    printf 'AZURE_ENV_NAME=dev\n' > "$project/.azure/dev/.env"
    cat > "$project/scripts/project-check.sh" <<'HOOK'
printf 'project validation\n' >> "$TRACE_FILE"
HOOK
    cat > "$project/infra/scripts/layer-check.sh" <<'HOOK'
printf 'layer validation\n' >> "$TRACE_FILE"
HOOK
    chmod 700 "$project/scripts/project-check.sh" "$project/infra/scripts/layer-check.sh"
    cat > "$project/scripts/Post-Provision.ps1" <<'HOOK'
[IO.File]::AppendAllText($env:TRACE_FILE, "automatic producer`n")
HOOK
done

run_hook() {
    env -i HOME="$work/home" AZD_CONFIG_DIR="$work/config" AZURE_DEV_COLLECT_TELEMETRY=no \
        PATH="$(dirname "$pwsh"):/usr/bin:/bin" TRACE_FILE="$trace" \
        "$azd" --cwd "$1" hooks run "$2" --environment dev --no-prompt > "$work/hook.log" 2>&1 ||
        { cat "$work/hook.log" >&2; return 1; }
}

run_hook "$work/original" postprovision
grep -Fxq 'automatic producer' "$trace"
: > "$trace"
run_hook "$work/staged" preprovision
# The no-cloud fixture provider supplies the record the Bicep deployment would
# write. Stock azd runs the real hook phases around this synthetic boundary.
locator="$work/deployment.ndjson"
deployment=/subscriptions/22222222-2222-4222-8222-222222222222/resourcegroups/rg-fixture/providers/microsoft.resources/deployments/dev-fixture
(set -C; printf '{"deploymentId":"%s","layer":""}\n' "$deployment" > "$locator")
run_hook "$work/staged" postprovision
test "$(cat "$trace")" = "$(printf 'project validation\nlayer validation')"
python3 - "$locator" "$deployment" <<'PYLOCATOR'
import json
from pathlib import Path
import sys

path, expected = sys.argv[1:]
records = Path(path).read_text().splitlines()
assert len(records) == 1
assert json.loads(records[0]) == {"deploymentId": expected, "layer": ""}
PYLOCATOR

# Supply a standalone mock of the deployed workflow output and callback. Use
# the pinned entrypoint and module; only its nested deployment adapter is fake.
cp -a "$work/package/scripts" "$work/wrapper"
cat > "$work/wrapper/Post-Provision.ps1" <<'HOOK'
param([ref] $NativeWorkflowHostObservation)
Import-Module (Join-Path $PSScriptRoot 'AzdPim.Optional.psm1')
[IO.File]::AppendAllText($env:TRACE_FILE, "reviewed producer`n")
$NativeWorkflowHostObservation.Value = New-AzdPimWorkflowHostObservation -WorkflowResourceId $env:FIXTURE_WORKFLOW -CallbackUri ([uri]"https://$($env:FIXTURE_HOST)/paths/invoke?sig=synthetic")
HOOK
env -i HOME="$work/home" PATH="/usr/bin:/bin" TRACE_FILE="$trace" \
    FIXTURE_WORKFLOW="$id" FIXTURE_HOST="$hostname" \
    "$pwsh" -NoLogo -NoProfile -NonInteractive -File "$work/wrapper/Post-Provision.Native.ps1" > "$work/observation.json"
python3 - "$work/observation.json" "$id" "$hostname" <<'PY'
import json
from pathlib import Path
import sys

path, resource, hostname = sys.argv[1:]
assert json.loads(Path(path).read_text()) == {"workflowResourceId": resource, "hostname": hostname}
PY
test "$(cat "$trace")" = "$(printf 'project validation\nlayer validation\nreviewed producer')"
printf 'PASS: stock azd hook dispatch, both validations, one fixture locator, one pinned wrapper observation\n'
