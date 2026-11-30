#!/usr/bin/env python3
"""Turn an xtask staged bundle into the stable GitHub release archive name.

`xtask package --target <triple>` stages a complete bundle into `dist/<platform>/`.
This script archives that directory as `dist/nekotui-<platform>.tar.gz` (or `.zip` for
Windows) with `nekotui-<platform>` as the single top-level directory, which is exactly the
layout the generated installers unpack. It refuses a bundle that carries the raw-tier zapret
engine, which a local preflight may stage into the same directory. The platform table below mirrors
`PLATFORM_TARGETS` in
`tools/xtask/src/main.rs`; `scripts/verify-static.py` fails when the two tables drift apart.
"""
from __future__ import annotations

import hashlib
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
# Members every bundle must carry. `scripts/install.sh` refuses a release missing any of them, so an
# incomplete staging directory is rejected here instead of by end users. Xray is the WARP engine for
# both transports (`ADR-0203`) and ships in the archive (rule §22.20): a bundle without it installs an
# emergency channel that cannot start. There is no third WARP binary since `ADR-0207`.
REQUIRED_MEMBERS = (
    "nekotui",
    "nekotuid",
    "bin/sing-box",
    "bin/xray",
    "bin/sing-box-lx",
    # The `mieru` client (`ADR-0251`): a bundle without it refuses a mieru node at connect time.
    "bin/mieru",
)
# The launch pair every bundle carries (iteration 64): `start_nekotui` runs the bundle beside itself and
# `start_nekotui_sticky` runs `start_nekotui` with `NEKOTUI_RESTORE=full` (`ADR-0166`). They are named per platform
# because the file a person runs is a shell script on Unix and a batch file on Windows — and they are
# required for the same reason the engines are: a bundle without them is a directory of binaries that
# documents how to start it, which is the thing they exist to remove.
LAUNCH_MEMBERS = ("start_nekotui.sh", "start_nekotui_sticky.sh")
LAUNCH_MEMBERS_WINDOWS = ("start_nekotui.cmd", "start_nekotui_sticky.cmd")
# Members no bundle may carry. A local preflight may stage these for a local
# run, and this script archives the directory verbatim, so a staging directory that still holds an
# engine would publish it — the one act ADR-0031 exists to avoid. Missing is fine, present is not.
RAW_TIER_MEMBERS = (
    "bin/zapretd",
    "bin/zapretd.exe",
    "bin/nfqws",
    "bin/winws.exe",
    "bin/zaprctl",
    "bin/WinDivert.dll",
    "bin/WinDivert64.sys",
    "bin/cygwin1.dll",
)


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


def verify_staging(source: Path, platform: str) -> None:
    """Fail closed on an incomplete bundle before it becomes a published archive."""
    suffix = ".exe" if platform.startswith("windows-") else ""
    missing = [
        f"{member}{suffix}"
        for member in REQUIRED_MEMBERS
        if not (source / f"{member}{suffix}").is_file()
    ]
    if platform.startswith("windows-") and not (source / "nekotui-win-helper.exe").is_file():
        missing.append("nekotui-win-helper.exe")
    if platform.startswith("windows-") and not (source / "nekotuid-background.exe").is_file():
        # The windowless daemon the Windows service registration starts (`ADR-0162`). A release
        # without it installs a service whose action is a console window, which is the defect the
        # binary exists to remove.
        missing.append("nekotuid-background.exe")
    launch = LAUNCH_MEMBERS_WINDOWS if platform.startswith("windows-") else LAUNCH_MEMBERS
    missing.extend(member for member in launch if not (source / member).is_file())
    if missing:
        raise RuntimeError(f"{source} is incomplete; missing: {', '.join(missing)}")


def refuse_redistributed_engine(source: Path) -> None:
    """Fail closed on a bundle carrying bytes that are fetched, never archived (ADR-0031)."""
    present = [member for member in RAW_TIER_MEMBERS if (source / member).is_file()]
    if present:
        raise RuntimeError(
            f"{source} carries the raw-tier zapret engine ({', '.join(present)}); "
            "a staged engine is local only, because the engine is fetched at install time "
            "and never redistributed (ADR-0031). Run `just package` to re-stage the bundle without "
            "it, then archive again"
        )


def main() -> int:
    if len(sys.argv) not in (2, 3) or sys.argv[1] not in PLATFORMS:
        choices = ", ".join(sorted(PLATFORMS))
        print(
            f"usage: {Path(sys.argv[0]).name} <rust-target> [dist-dir]\n"
            f"supported: {choices}\n"
            f"dist-dir defaults to the repository 'dist' directory",
            file=sys.stderr,
        )
        return 2
    target = sys.argv[1]
    platform = PLATFORMS[target]
    dist = Path(sys.argv[2]) if len(sys.argv) == 3 else ROOT / "dist"
    if not dist.is_absolute():
        dist = ROOT / dist
    source = dist / platform
    if not source.is_dir():
        print(f"staged package is missing: {source}", file=sys.stderr)
        return 1
    try:
        verify_staging(source, platform)
        refuse_redistributed_engine(source)
    except RuntimeError as error:
        print(str(error), file=sys.stderr)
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

    print(
        f"created {display(archive)} sha256={sha256(archive)} "
        f"(version {workspace_version()})"
    )
    return 0


def display(path: Path) -> str:
    """Prefer a repository-relative path, but stay usable for an out-of-tree dist directory."""
    try:
        return str(path.relative_to(ROOT))
    except ValueError:
        return str(path)


if __name__ == "__main__":
    raise SystemExit(main())
