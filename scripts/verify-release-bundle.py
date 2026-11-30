#!/usr/bin/env python3
"""Fail closed on an assembled release bundle before it is uploaded or published.

`prepare-release-metadata.sh` only proves that the five archives and the metadata files exist.
This script adds the content contract the generated installers depend on:

* every archive holds exactly one top-level ``nekotui-<platform>`` directory — that is the
  directory ``install.sh`` / ``install.ps1`` unpack into, so a rename here would break ``curl | sh``
  for every user while every other check stayed green;
* that directory carries ``nekotui``, ``nekotuid``, both digest-verified runtimes — sing-box and
  Xray, the engine behind both WARP transports since ``ADR-0203`` — and, on Windows, the elevated
  TUN helper;
* ``version.txt`` is a ``vX.Y.Z`` tag matching the workspace version;
* ``checksums.txt`` covers exactly the archives plus the installer assets, and every recorded
  digest matches the file on disk.

Used both by ``scripts/test-release-packaging.sh`` (no network) and by the release workflow's
assembly job, so the smoke and CI cannot disagree about what a valid bundle is.
"""
from __future__ import annotations

import hashlib
import re
import sys
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
ARCHIVE_PLATFORMS = {
    "darwin-amd64": "tar.gz",
    "darwin-arm64": "tar.gz",
    "linux-amd64": "tar.gz",
    "linux-arm64": "tar.gz",
    "windows-amd64": "zip",
}
# Every non-archive asset `prepare-release-metadata.sh` writes into checksums.txt. The zapret
# installer trio is in the list because that script hashes it too: `checksums.txt` is the set of
# published assets, and a release whose assembly job rejected its own file would never upload.
METADATA_FILES = (
    "install",
    "install.sh",
    "install.ps1",
    "install-zapret",
    "install-zapret.sh",
    "install-zapret.ps1",
    "nekotui-subsystems.tar.gz",
    "version.txt",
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


def archive_names(archive: Path) -> list[str]:
    if archive.suffix == ".zip":
        with zipfile.ZipFile(archive) as handle:
            return handle.namelist()
    with tarfile.open(archive) as handle:
        return handle.getnames()


def verify_archive(dist: Path, platform: str, extension: str) -> None:
    archive = dist / f"nekotui-{platform}.{extension}"
    if not archive.is_file():
        raise RuntimeError(f"release bundle is missing {archive.name}")
    bundle = f"nekotui-{platform}"
    suffix = ".exe" if platform.startswith("windows-") else ""
    names = archive_names(archive)
    roots = {name.split("/")[0] for name in names if name}
    if roots != {bundle}:
        raise RuntimeError(
            f"{archive.name}: expected one top-level directory {bundle}, found {sorted(roots)}"
        )
    required = [
        "nekotui",
        "nekotuid",
        "bin/sing-box",
        "bin/xray",
        # The AmneziaWG engine (`ADR-0209`): without it an imported AWG node refuses at connect
        # time, which is exactly the "install is complete but the node cannot run" state this
        # checker exists to catch.
        "bin/sing-box-lx",
        # The `mieru` client (`ADR-0251`): a `mieru` node cannot start without it, and the bundle
        # would otherwise refuse the node at connect time for a file it could have carried.
        "bin/mieru",
    ]
    # The launch pair (iteration 64). Its members carry their own extension, so they are checked
    # without the executable suffix the four binaries get.
    launch = ["start_nekotui.cmd", "start_nekotui_sticky.cmd"] if suffix else ["start_nekotui.sh", "start_nekotui_sticky.sh"]
    if suffix:
        required.append("nekotui-win-helper")
        # The windowless daemon the Windows service registration starts (`ADR-0162`).
        required.append("nekotuid-background")
    missing = [member for member in required if f"{bundle}/{member}{suffix}" not in names]
    missing += [member for member in launch if f"{bundle}/{member}" not in names]
    if missing:
        raise RuntimeError(f"{archive.name}: missing {', '.join(missing)}")


def verify_subsystems(dist: Path) -> None:
    """The bundle `install.sh --subsystems` downloads must carry the ecosystem script and its inputs.

    The tar is produced on the assembly runner, but a missing `fixtures/` directory or the wrong
    `zapret-ctr.sh` path would only fail on a user's machine, after the application had installed.
    """
    archive = dist / "nekotui-subsystems.tar.gz"
    if not archive.is_file():
        raise RuntimeError("release bundle is missing nekotui-subsystems.tar.gz")
    with tarfile.open(archive) as handle:
        names = handle.getnames()
    roots = {name.split("/")[0] for name in names if name}
    if roots != {"nekotui-subsystems"}:
        raise RuntimeError(
            "nekotui-subsystems.tar.gz: expected one top-level directory "
            f"nekotui-subsystems, found {sorted(roots)}"
        )
    required = [
        "scripts/zapret-ctr.sh",
        "packaging/zapret-ctr/Dockerfile.published",
        "packaging/zapret-ctr/fetch-engines.sh",
        "packaging/zapret-ctr/engine-pins.sh",
        "packaging/zapret-pack/bobr/bobr-v1.jsonl.deflate",
        "upstream/zapret.toml",
        "upstream/zapret2.toml",
        "VERSION",
    ]
    missing = [
        member for member in required if f"nekotui-subsystems/{member}" not in names
    ]
    if not any(
        name.startswith("nekotui-subsystems/fixtures/zapret/bat/") for name in names
    ):
        missing.append("fixtures/zapret/bat/")
    if missing:
        raise RuntimeError(
            "nekotui-subsystems.tar.gz is incomplete: missing " + ", ".join(missing)
        )


def verify_metadata(dist: Path, version: str) -> None:
    version_file = dist / "version.txt"
    if not version_file.is_file():
        raise RuntimeError("release bundle is missing version.txt")
    tag = version_file.read_text(encoding="utf-8").strip()
    if tag != f"v{version}":
        raise RuntimeError(f"version.txt reports {tag!r}, expected 'v{version}'")

    checksums = dist / "checksums.txt"
    if not checksums.is_file():
        raise RuntimeError("release bundle is missing checksums.txt")

    recorded: dict[str, str] = {}
    for line in checksums.read_text(encoding="utf-8").splitlines():
        if not line.strip():
            continue
        parts = line.split()
        if len(parts) != 2 or not re.fullmatch(r"[0-9a-fA-F]{64}", parts[0]):
            raise RuntimeError(f"malformed checksums.txt line: {line!r}")
        recorded[parts[1]] = parts[0].lower()

    expected = {f"nekotui-{p}.{e}" for p, e in ARCHIVE_PLATFORMS.items()} | set(METADATA_FILES)
    if set(recorded) != expected:
        raise RuntimeError(
            "checksums.txt coverage mismatch; "
            f"missing={sorted(expected - set(recorded))} extra={sorted(set(recorded) - expected)}"
        )

    for name, digest in sorted(recorded.items()):
        path = dist / name
        if not path.is_file():
            raise RuntimeError(f"checksums.txt lists a missing file: {name}")
        actual = sha256(path)
        if actual != digest:
            raise RuntimeError(f"checksum mismatch for {name}: recorded {digest}, actual {actual}")


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {Path(sys.argv[0]).name} <dist-dir>", file=sys.stderr)
        return 2
    dist = Path(sys.argv[1])
    if not dist.is_absolute():
        dist = ROOT / dist
    if not dist.is_dir():
        print(f"release bundle directory is missing: {dist}", file=sys.stderr)
        return 1
    try:
        for platform, extension in ARCHIVE_PLATFORMS.items():
            verify_archive(dist, platform, extension)
        verify_subsystems(dist)
        verify_metadata(dist, workspace_version())
    except RuntimeError as error:
        print(str(error), file=sys.stderr)
        return 1
    print(
        f"release bundle verified: {len(ARCHIVE_PLATFORMS)} archives, "
        f"{len(METADATA_FILES)} metadata assets, version.txt and checksums.txt"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
