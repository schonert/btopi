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
        build_macos_dmg(target_dir / target / "btopi.app", download)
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


def build_macos_dmg(app, download):
    try:
        from dmgbuild import build_dmg
    except ModuleNotFoundError as error:
        if error.name != "dmgbuild":
            raise
        raise SystemExit(
            "Install macOS packaging dependencies with "
            "python3 -m pip install -r packaging/macos-requirements.txt"
        ) from error

    artwork = ROOT / "assets/btopi-dmg-background.png"
    width, height = 768, 512
    with tempfile.TemporaryDirectory(dir=download.parent) as temp:
        work = Path(temp)
        standard = work / "background.png"
        retina = work / "background@2x.png"
        background = work / "background.tiff"
        subprocess.run([
            "sips", "-z", str(height), str(width), str(artwork), "--out", str(standard),
        ], check=True)
        subprocess.run([
            "sips", "-s", "dpiWidth", "144", "-s", "dpiHeight", "144",
            str(artwork), "--out", str(retina),
        ], check=True)
        subprocess.run([
            "tiffutil", "-cathidpicheck", str(standard), str(retina), "-out", str(background),
        ], check=True)

        image = work / download.name
        build_dmg(str(image), "btopi", settings={
            "format": "UDZO",
            "files": [str(app)],
            "symlinks": {"Applications": "/Applications"},
            "background": str(background),
            "window_rect": ((100, 100), (width, height)),
            "icon_size": 128,
            "text_size": 14,
            # The glow and arrow are centered near y=457 in the 2x artwork.
            "icon_locations": {app.name: (205, 229), "Applications": (563, 229)},
        })
        image.replace(download)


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
