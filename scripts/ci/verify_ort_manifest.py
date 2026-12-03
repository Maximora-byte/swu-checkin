"""Verify a local copy of the pinned NuGet package without extracting libraries."""

import argparse
import hashlib
import json
import zipfile
from pathlib import Path

MANIFEST = Path(__file__).resolve().parents[2] / "packaging/rust/ort-manifest.json"


def verify(package, manifest):
    if package.stat().st_size != manifest["bytes"]:
        raise ValueError("package size mismatch")
    with package.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != manifest["sha256"]:
            raise ValueError("package digest mismatch")
        with zipfile.ZipFile(stream) as archive:
            if set(manifest["libraries"]) != {"win-x64", "linux-x64", "linux-arm64", "osx-arm64", "osx-x64"}:
                raise ValueError("unexpected target inventory")
            for target, entry in manifest["libraries"].items():
                matches = [info for info in archive.infolist() if info.filename == entry["path"]]
                if len(matches) != 1 or matches[0].file_size != entry["bytes"]:
                    raise ValueError(f"{target}: missing, ambiguous or incorrectly sized member")
                with archive.open(matches[0]) as lib:
                    if hashlib.file_digest(lib, "sha256").hexdigest() != entry["sha256"]:
                        raise ValueError(f"{target}: library digest mismatch")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    verify(parser.parse_args().package, json.loads(MANIFEST.read_text(encoding="utf-8")))
    print("Verified the package and all five native libraries.")
