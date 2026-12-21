#!/usr/bin/env python3
"""Stage the measured Linux x64 application-adoption package for an installer."""

import argparse
import hashlib
from pathlib import Path
import re
import shutil
import stat
import subprocess


SOURCE = Path(__file__).resolve().parents[1] / "src-tauri" / "src" / "application_ownership"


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


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pim_checkout", type=Path)
    parser.add_argument("verified_pim_main_ref")
    parser.add_argument("powershell_distribution", type=Path)
    parser.add_argument("installer_resource_directory", type=Path)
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
    assets = []
    for name, length, expected in pins:
        data = subprocess.check_output(git + ["show", f"{revision}:scripts/{name}"])
        if len(data) != int(length) or hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f"PIM producer pin mismatch: {name}")
        assets.append((name, data))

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
        for name, data in assets:
            (producer / name).write_bytes(data)
    except BaseException:
        shutil.rmtree(package)
        raise
    print(f"Staged {package} from verified PIM revision {revision}")


if __name__ == "__main__":
    main()
