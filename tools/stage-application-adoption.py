#!/usr/bin/env python3
"""Stage the measured Linux x64 application-adoption package for an installer."""

import argparse
import glob
import hashlib
import json
from pathlib import Path
import re
import shutil
import stat
import subprocess


SOURCE = Path(__file__).resolve().parents[1] / "src-tauri" / "src" / "application_ownership"
TAURI = SOURCE.parents[1]
WORKFLOW = SOURCE.parent / "command_runner" / "workflow_producer.rs"



def pin_value(path, name):
    source = path.read_text()
    match = re.search(rf'const {name}: &str =\s*"([0-9a-f]+)";', source)
    if not match:
        raise ValueError(f"Missing installer pin: {name}")
    return match[1]


def runtime_digest(root):
    digest = hashlib.sha256()
    paths = sorted(root.rglob("*"), key=lambda path: path.relative_to(root).as_posix())
    if len(paths) > 4096:
        raise ValueError("Runtime inventory exceeds the enrollment limit")
    total = 0
    for path in paths:
        metadata = path.lstat()
        if metadata.st_mode & 0o7022 or not (stat.S_ISDIR(metadata.st_mode) or stat.S_ISREG(metadata.st_mode)):
            raise ValueError(f"Unsafe runtime entry: {path.relative_to(root)}")
        if not stat.S_ISREG(metadata.st_mode):
            continue
        total += metadata.st_size
        if metadata.st_nlink != 1 or metadata.st_size > 64 * 1024**2 or total > 512 * 1024**2:
            raise ValueError(f"Runtime file exceeds enrollment bounds: {path.relative_to(root)}")
        with path.open("rb") as stream:
            file_digest = hashlib.file_digest(stream, "sha256").hexdigest()
        digest.update(path.relative_to(root).as_posix().encode() + b"\0" + file_digest.encode())
    return digest.hexdigest()


def installer_config(package):
    base = json.loads((TAURI / "tauri.conf.json").read_text())
    resources = {}
    for pattern in base["bundle"]["resources"]:
        matches = sorted(glob.glob(pattern, root_dir=TAURI, recursive=True))
        if not matches:
            raise ValueError(f"Missing bundled resources: {pattern}")
        for match in matches:
            path = Path(match)
            if path.is_absolute() or not (TAURI / path).is_file():
                raise ValueError(f"Expected a relative bundled file: {match}")
            resources[match] = "/".join("_up_" if part == ".." else part for part in path.parts)
    resources[str(package) + "/"] = "application-adoption/"
    return {"bundle": {"resources": resources}}


def pinned_blobs(git, revision, pins):
    blobs = {}
    for name, length, expected in pins:
        data = subprocess.check_output(git + ["show", f"{revision}:{name}"])
        if name in blobs or len(data) != int(length) or hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f"PIM producer pin mismatch: {name}")
        blobs[name] = data
    return blobs


def workflow_blobs(git, revision, checkpoint):
    if pin_value(WORKFLOW, "REVISION") != revision:
        raise ValueError("Workflow and checkpoint producers have different revisions")
    registry = WORKFLOW.read_text()
    entrypoint = re.search(r'const ENTRYPOINT: &str = "([^"]+)";', registry)
    if not entrypoint:
        raise ValueError("Missing workflow producer entrypoint")
    registry = registry.replace("\n        ENTRYPOINT,", f'\n        "{entrypoint[1]}",')
    parts = registry.split("pub(super) const PROVISION_ASSETS:", maxsplit=1)
    match_pins = r'"([^"\n]+)",\s*(\d+),\s*"([0-9a-f]{64})"'
    producer = re.findall(match_pins, parts[0])
    provision = re.findall(match_pins, parts[1])
    if len(producer) != 9 or len(provision) != 11:
        raise ValueError("Incomplete workflow producer or provisioning registry")
    blobs = pinned_blobs(git, revision, (*producer, *provision))
    if blobs["scripts/AzdPim.Checkpoint.cs"] != checkpoint["scripts/AzdPim.Checkpoint.cs"]:
        raise ValueError("Workflow and checkpoint helper bytes differ")
    return blobs


def deferred_workflow_manifest(original):
    hook = (
        b"  postprovision:\n    shell: pwsh\n    run: ./scripts/Post-Provision.ps1\n"
        b"    interactive: true\n    continueOnError: false\n"
    )
    projected = original.replace(hook, b"", 1)
    expected = pin_value(WORKFLOW, "DEFERRED_MANIFEST_SHA256")
    if original.count(hook) != 1 or hashlib.sha256(projected).hexdigest() != expected:
        raise ValueError("Deferred project manifest does not match the reviewed projection")
    return projected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pim_checkout", type=Path)
    parser.add_argument("verified_pim_main_ref")
    parser.add_argument("powershell_distribution", type=Path)
    parser.add_argument("installer_resource_directory", type=Path)
    parser.add_argument("--tauri-config", action="store_true", help="write a Linux installer config beside the staged resources")
    parser.add_argument("--workflow-source", action="store_true", help="stage the reviewed revocation-only workflow and provisioning sources")
    args = parser.parse_args()
    revision = pin_value(SOURCE / "review_profile.rs", "PRODUCTION_REVISION")
    expected_runtime = pin_value(SOURCE / "adoption" / "runtime.rs", "DISTRIBUTION_SHA256")
    runtime = args.powershell_distribution.resolve(strict=True)
    if runtime_digest(runtime) != expected_runtime:
        raise ValueError("PowerShell distribution does not match the approved runtime")
    git = ["git", "-C", str(args.pim_checkout.resolve(strict=True))]
    main_ref = subprocess.check_output(
        git + ["rev-parse", "--verify", "--end-of-options", args.verified_pim_main_ref + "^{commit}"],
        text=True,
    ).strip()
    subprocess.run(git + ["merge-base", "--is-ancestor", revision, main_ref], check=True)
    pins = re.findall(r'"([^"\n]+\.(?:cs|ps1|psm1))",\s*(\d+),\s*"([0-9a-f]{64})"', (SOURCE / "adoption.rs").read_text())
    if len(pins) != 4:
        raise ValueError("Expected four pinned checkpoint producer files")
    assets = pinned_blobs(git, revision, [(f"scripts/{name}", length, expected) for name, length, expected in pins])
    workflow = workflow_blobs(git, revision, assets) if args.workflow_source else {}

    package = args.installer_resource_directory.resolve(strict=True) / "application-adoption"
    if package.is_relative_to(runtime):
        raise ValueError("Installer output must be outside the input distribution")
    package.mkdir(mode=0o700)
    try:
        staged_runtime = package / "powershell-7.6.6"
        shutil.copytree(runtime, staged_runtime, symlinks=True)
        if runtime_digest(staged_runtime) != expected_runtime:
            raise ValueError("Staged PowerShell distribution changed")
        producer = package / "producer"
        producer.mkdir(mode=0o700)
        for name, data in assets.items():
            (producer / Path(name).name).write_bytes(data)
        for name, data in workflow.items():
            file = package / "workflow-source" / name
            file.parent.mkdir(parents=True, exist_ok=True)
            with file.open("xb") as stream:
                stream.write(data)
        if workflow:
            provision = package / "workflow-provision"
            shutil.copytree(package / "workflow-source", provision)
            (provision / "azure.yaml").write_bytes(deferred_workflow_manifest(workflow["azure.yaml"]))
        if args.tauri_config:
            config = package.parent / "application-adoption.tauri.json"
            payload = json.dumps(installer_config(package), indent=2) + "\n"
            with config.open("x", encoding="utf-8") as stream:
                stream.write(payload)
    except BaseException:
        shutil.rmtree(package)
        raise
    print(f"Staged {package} from verified PIM revision {revision}")


if __name__ == "__main__":
    main()
