#!/usr/bin/env python3
"""Build a release archive for the requested Rust target."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import zipfile


ROOT = Path(__file__).resolve().parent.parent
TARGETS = {
    "aarch64-apple-darwin": "macos-arm64",
    "x86_64-apple-darwin": "macos-x86_64",
    "aarch64-unknown-linux-gnu": "linux-arm64",
    "x86_64-unknown-linux-gnu": "linux-x86_64",
    "x86_64-pc-windows-msvc": "windows-x86_64",
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("target", choices=TARGETS)
    parser.add_argument("--skip-build", action="store_true", help="package an existing release build")
    args = parser.parse_args()
    target = args.target
    platform = TARGETS[target]

    os.chdir(ROOT)
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--no-deps", "--format-version", "1",
    ]))
    version = metadata["packages"][0]["version"]
    if os.environ.get("GITHUB_REF_TYPE") == "tag" and os.environ.get("GITHUB_REF_NAME") != f"v{version}":
        raise SystemExit(f"Release tag must match Cargo.toml (expected v{version}).")

    target_dir = Path(metadata["target_directory"])
    output = target_dir / "packages"
    output.mkdir(parents=True, exist_ok=True)
    name = f"btopi-{platform}"

    if platform.startswith("macos"):
        command = ["sh", "make-app.sh"]
        if args.skip_build:
            command.append("--skip-build")
        subprocess.run([*command, target], check=True, env={
            **os.environ, "CARGO_TARGET_DIR": str(target_dir),
        })
        archive = output / f"{name}.zip"
        archive.unlink(missing_ok=True)
        subprocess.run([
            "ditto", "-c", "-k", "--keepParent", str(target_dir / target / "btopi.app"), str(archive),
        ], check=True)
    else:
        if not args.skip_build:
            subprocess.run(["cargo", "build", "--locked", "--release", "--target", target], check=True)
        release = target_dir / target / "release"
        docs = [ROOT / filename for filename in ("README.md", "LICENSE", "THIRD-PARTY-LICENSES.txt")]
        if platform.startswith("windows"):
            archive = output / f"{name}.zip"
            with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as bundle:
                for path in [release / "btopi.exe", *docs]:
                    bundle.write(path, path.name)
        else:
            archive = output / f"{name}.tar.gz"
            with tempfile.TemporaryDirectory() as temp:
                staging = Path(temp)
                staging.chmod(0o755)
                for path in [release / "btopi", *docs,
                             ROOT / "packaging/linux/btopi.desktop", ROOT / "assets/icons/btopi.svg"]:
                    shutil.copy2(path, staging)
                with tarfile.open(archive, "w:gz") as bundle:
                    bundle.add(staging, arcname=name)

    print(archive)


if __name__ == "__main__":
    main()
