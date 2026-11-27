#!/usr/bin/env python3
"""Build a native release download for the requested Rust target."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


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
    package = metadata["packages"][0]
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
        download = output / f"{name}.dmg"
        with tempfile.TemporaryDirectory() as temp:
            staging = Path(temp)
            staging.chmod(0o755)
            subprocess.run([
                "ditto", str(target_dir / target / "btopi.app"), str(staging / "btopi.app"),
            ], check=True)
            (staging / "Applications").symlink_to("/Applications", target_is_directory=True)
            subprocess.run([
                "hdiutil", "create", "-ov", "-volname", "btopi", "-fs", "HFS+",
                "-format", "UDZO", "-srcfolder", str(staging), str(download),
            ], check=True)
    else:
        if not args.skip_build:
            subprocess.run(["cargo", "build", "--locked", "--release", "--target", target], check=True)
        release = target_dir / target / "release"
        if platform.startswith("windows"):
            download = output / f"{name}.exe"
            shutil.copy2(release / "btopi.exe", download)
        else:
            download = output / f"{name}.deb"
            build_deb(release / "btopi", download, package, platform)

    print(download)


def build_deb(binary, download, package, platform):
    architecture = {"linux-x86_64": "amd64", "linux-arm64": "arm64"}[platform]
    version, separator, build = package["version"].partition("+")
    version = version.replace("-", "~", 1) + separator + build

    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        staging = work / "debian/btopi"
        for source, destination in (
            (binary, "usr/bin/btopi"),
            (ROOT / "packaging/linux/btopi.desktop", "usr/share/applications/btopi.desktop"),
            (ROOT / "assets/icons/btopi.svg", "usr/share/icons/hicolor/scalable/apps/btopi.svg"),
        ):
            path = staging / destination
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(source, path)

        doc = staging / "usr/share/doc/btopi"
        doc.mkdir(parents=True)
        (doc / "copyright").write_text(
            f"Source: {package['repository']}\n\n"
            + (ROOT / "LICENSE").read_text(encoding="utf-8") + "\n"
            + (ROOT / "THIRD-PARTY-LICENSES.txt").read_text(encoding="utf-8"),
            encoding="utf-8",
        )

        # dpkg-shlibdeps reads the source control file and reports ELF dependencies.
        (work / "debian/control").write_text(
            "Source: btopi\n\nPackage: btopi\nArchitecture: any\n", encoding="utf-8",
        )
        shlibs = subprocess.check_output([
            "dpkg-shlibdeps", "-O", "-e", "debian/btopi/usr/bin/btopi",
        ], cwd=work, text=True).strip().split("=", 1)[1]
        # The window and graphics libraries below are loaded at runtime.
        runtime = (
            "libegl1, libgl1, libwayland-client0, libwayland-cursor0, libx11-6, "
            "libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxrandr2"
        )
        control = staging / "DEBIAN"
        control.mkdir()
        (control / "control").write_text(
            f"Package: btopi\nVersion: {version}\nArchitecture: {architecture}\n"
            "Section: utils\nPriority: optional\nMaintainer: btopi contributors\n"
            f"Depends: {shlibs}, {runtime}\nRecommends: openssh-client\n"
            f"Homepage: {package['repository']}\nDescription: {package['description']}\n",
            encoding="utf-8",
        )
        subprocess.run(["dpkg-deb", "--root-owner-group", "--build", staging, download], check=True)


if __name__ == "__main__":
    main()
