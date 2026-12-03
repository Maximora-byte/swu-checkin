import importlib.util
import tarfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("rust_pack", ROOT / "scripts/release/package_rust_cli.py")
assert SPEC and SPEC.loader
pack = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(pack)


def test_archives_are_reproducible_and_preserve_notify_alias(tmp_path):
    files = {"LICENSE": b"example", "bin/swu-checkin": b"synthetic"}
    for linux in (True, False):
        first, second = tmp_path / "one", tmp_path / "two"
        pack.archive(first, files, linux)
        pack.archive(second, dict(reversed(list(files.items()))), linux)
        assert first.read_bytes() == second.read_bytes()
        if linux:
            with tarfile.open(first, "r:gz") as archive:
                assert archive.getmember("bin/swu-checkin").mode == 0o755
                alias = archive.getmember("bin/swu-checkin-notify")
                assert alias.issym() and alias.linkname == "swu-checkin"
        else:
            with zipfile.ZipFile(first) as archive:
                assert archive.read("bin/swu-checkin") == b"synthetic"


def test_preview_units_are_read_only_and_keep_existing_defaults():
    units = ROOT / "deploy/systemd-rust"
    for name in ("probe", "notify"):
        unit = (units / f"swu-checkin-rust-{name}.service").read_text(encoding="utf-8")
        for directive in (
            "NoNewPrivileges=true",
            "ProtectSystem=strict",
            "ProtectHome=true",
            "KillMode=control-group",
            "UMask=0077",
        ):
            assert directive in unit
        assert "/opt/swu-checkin-rust/bin/" in unit
        assert ".venv" not in unit
    assert "SWUDK_PROBE_ONLY=1" in (units / "swu-checkin-rust-probe.service").read_text()
    assert "DynamicUser=yes" in (units / "swu-checkin-rust-notify.service").read_text()
