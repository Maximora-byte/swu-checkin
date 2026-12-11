"""Release settings that must remain shared across the migration crates."""

import tomllib
from pathlib import Path


def test_workspace_build_contract():
    root = Path(__file__).resolve().parents[1]
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    workspace = manifest["workspace"]
    assert set(workspace["members"]) >= {
        f"crates/swu-{name}" for name in ("core", "platform", "ocr", "notify", "cli", "desktop", "android-ffi")
    }
    pyproject = tomllib.loads((root / "pyproject.toml").read_text(encoding="utf-8"))
    assert workspace["package"]["rust-version"] == "1.89"
    assert workspace["package"]["edition"] == "2024"
    assert workspace["package"]["version"] == pyproject["project"]["version"] == "3.1.1"
    assert manifest["profile"]["release"] == {
        "opt-level": "z",
        "lto": "thin",
        "codegen-units": 1,
        "strip": True,
        "panic": "unwind",
    }
