#!/usr/bin/env python3
"""Turn an xtask staged bundle into the stable GitHub release archive name."""
from __future__ import annotations

import hashlib
import shutil
import re
import sys
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PLATFORMS = {
    "x86_64-unknown-linux-gnu": "linux-amd64",
    "aarch64-unknown-linux-gnu": "linux-arm64",
    "x86_64-apple-darwin": "darwin-amd64",
    "aarch64-apple-darwin": "darwin-arm64",
    "x86_64-pc-windows-msvc": "windows-amd64",
}


def workspace_version() -> str:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    match = re.search(
        r'(?ms)^\[workspace\.package\]\s*$.*?^version\s*=\s*"([^"]+)"\s*$',
        text,
    )
    if match is None:
        raise RuntimeError("workspace.package version not found in Cargo.toml")
    return match.group(1)


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        while block := handle.read(1024 * 1024):
            digest.update(block)
    return digest.hexdigest()


def main() -> int:
    if len(sys.argv) != 2 or sys.argv[1] not in PLATFORMS:
        choices = ", ".join(sorted(PLATFORMS))
        print(f"usage: {Path(sys.argv[0]).name} <rust-target>\nsupported: {choices}", file=sys.stderr)
        return 2
    target = sys.argv[1]
    platform = PLATFORMS[target]
    dist = ROOT / "dist"
    source = dist / f"nekotui-{workspace_version()}-{target}"
    if not source.is_dir():
        print(f"staged package is missing: {source}", file=sys.stderr)
        return 1

    bundle_name = f"nekotui-{platform}"
    if platform.startswith("windows-"):
        archive = dist / f"{bundle_name}.zip"
        if archive.exists():
            archive.unlink()
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as output:
            for path in sorted(source.rglob("*")):
                if path.is_file():
                    relative = path.relative_to(source)
                    output.write(path, Path(bundle_name) / relative)
    else:
        archive = dist / f"{bundle_name}.tar.gz"
        if archive.exists():
            archive.unlink()
        with tarfile.open(archive, "w:gz") as output:
            output.add(source, arcname=bundle_name, recursive=True)

    print(f"created {archive.relative_to(ROOT)} sha256={sha256(archive)}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
