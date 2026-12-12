#!/usr/bin/env bash
# Opt-in after the normal Ubuntu cargo test step, in the same checkout.
set -euo pipefail
umask 077
cd "$(dirname "$0")/../.."
[[ $(uname -s) == Linux ]] || exit 2
missing=0
for tool in Xvfb xvfb-run xauth strace timeout python3 cargo rustc ldd; do
    command -v "$tool" >/dev/null || { echo "Missing $tool" >&2; missing=1; }
done
if (( missing )); then exit 2; fi
work=$(mktemp -d "${TMPDIR:-/tmp}/gtk-modal.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir "$work"/{project,home,runtime}
# Ask Cargo for this exact test graph. Never pick the newest rlib in a cache.
cargo test --locked --offline --manifest-path src-tauri/Cargo.toml --lib --no-run \
    --message-format=json-render-diagnostics > "$work/artifacts.jsonl"
python3 - "$work" <<'PY'
import json
from pathlib import Path
import subprocess
import sys

work = Path(sys.argv[1])
libs = {"gtk": set(), "tokio": set()}
search = []
for line in (work / "artifacts.jsonl").read_text().splitlines():
    item = json.loads(line)
    if item["reason"] == "build-script-executed":
        search.extend(p for p in item["linked_paths"] if p.startswith("native="))
    if item["reason"] != "compiler-artifact":
        continue
    # Cargo 1.100 can place each dependency in a separate output directory.
    # Include transitive Rust libraries and proc macros from this build only.
    files = [Path(f) for f in item["filenames"]]
    search.extend(f"dependency={f.parent}" for f in files if f.suffix in (".rlib", ".so"))
    name = item["target"]["name"]
    if name in libs:
        libs[name].update(f for f in files if f.suffix == ".rlib")

args = ["rustc", "--edition=2021", "-Dwarnings", "tools/gtk-modal/main.rs", "-o", work / "probe"]
for name, paths in libs.items():
    if len(paths) != 1:
        sys.exit(f"Expected one test library for {name}, got {paths}")
    lib, = paths
    print(f"Using {lib}", flush=True)
    args.extend(["--extern", f"{name}={lib}"])
for path in dict.fromkeys(search):
    args.extend(["-L", path])
subprocess.run(args, check=True)
PY

ldd "$work/probe" > "$work/link.txt"
grep -F 'libgtk-3.so.0 =>' "$work/link.txt"
# Run on a fresh display in an empty directory without the invoking user's environment.
cd "$work/project"
before=$(stat -c '%i %y %z' .)
timeout -k 5s 60s xvfb-run -a -s '-screen 0 1280x960x24 -nolisten tcp' \
    bash -ec '
        exec env -i DISPLAY="$DISPLAY" XAUTHORITY="$XAUTHORITY" \
            HOME="$1/home" XDG_RUNTIME_DIR="$1/runtime" TMPDIR="$1/runtime" \
            PATH="$1/home" LANG=C.UTF-8 GDK_BACKEND=x11 GDK_CORE_DEVICE_EVENTS=1 GSETTINGS_BACKEND=memory \
            DBUS_SESSION_BUS_ADDRESS="unix:path=$1/runtime/no-bus" \
            G_DEBUG=fatal-criticals NO_AT_BRIDGE=1 AZD_GUI_GTK_FIXTURE=xvfb \
            "$(command -v strace)" -f -qq -s 4096 -e trace=execve,execveat -o "$1/exec.log" "$1/probe"
    ' bash "$work"
[[ "$before" == "$(stat -c '%i %y %z' .)" && -z "$(ls -A)" ]]
[[ $(grep -Ec 'execve(at)?\(' "$work/exec.log") == 1 ]]
grep -Fq "execve(\"$work/probe\"" "$work/exec.log"
echo 'Empty project unchanged and no additional executable attempted'
