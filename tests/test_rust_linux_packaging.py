"""Contract tests for Linux Rust packaging, systemd unit hardening, and Actions workflows."""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SYSTEMD_RUST_UNIT = ROOT / "deploy/systemd-rust/swu-checkin.service"
BUILD_SCRIPT = ROOT / "scripts/linux/build-rust.sh"
RUST_CLI_WORKFLOW = ROOT / ".github/workflows/rust-cli.yml"
CHECKIN_RUST_WORKFLOW = ROOT / ".github/workflows/checkin-rust.yml"


def _step(workflow_text: str, name: str) -> str:
    return workflow_text.split(f"      - name: {name}\n", 1)[1].split("\n      - ", 1)[0]


def test_rust_production_systemd_unit_retains_hardening_and_avoids_python():
    unit = SYSTEMD_RUST_UNIT.read_text(encoding="utf-8")

    for directive in (
        "Type=oneshot",
        "User=swu-checkin",
        "Group=swu-checkin",
        "WorkingDirectory=/opt/swu-checkin-rust",
        "EnvironmentFile=/etc/swu-checkin/credentials.env",
        "Environment=TZ=Asia/Shanghai",
        "Environment=SWUDK_MAX_ATTEMPTS=3",
        "Environment=SWUDK_RETRY_DELAY=8",
        "Environment=SWUDK_STATUS_FILE=/var/lib/swu-checkin/status.json",
        "Environment=SWUDK_LOCK_FILE=/var/lib/swu-checkin/checkin.lock",
        "ExecStart=/opt/swu-checkin-rust/bin/swu-checkin run",
        "StateDirectory=swu-checkin",
        "StateDirectoryMode=0770",
        "KillMode=control-group",
        "UMask=0077",
        "NoNewPrivileges=true",
        "PrivateTmp=true",
        "PrivateDevices=true",
        "ProtectSystem=strict",
        "ProtectHome=true",
        "ProtectKernelTunables=true",
        "ProtectKernelModules=true",
        "ProtectKernelLogs=true",
        "ProtectControlGroups=true",
        "RestrictSUIDSGID=true",
        "LockPersonality=true",
        "CapabilityBoundingSet=",
        "RestrictAddressFamilies=AF_INET AF_INET6",
    ):
        assert directive in unit

    lowered = unit.lower()
    assert ".venv" not in lowered
    assert "python" not in lowered
    assert "SWUDK_PROBE_ONLY" not in unit


def test_build_rust_script_structure_checks_glibc_rpath_ort_and_budgets():
    raw_bytes = BUILD_SCRIPT.read_bytes()
    assert b"\r\n" not in raw_bytes, "Linux shell script must use LF line endings"
    script = raw_bytes.decode("utf-8")

    assert script.startswith("#!/usr/bin/env bash\nset -euo pipefail\n")
    for required in (
        "--no-ocr",
        "--with-ocr",
        "--ocr-dir",
        "--ocr-license",
        "x86_64",
        "aarch64",
        "x86_64-unknown-linux-gnu.2.28",
        "aarch64-unknown-linux-gnu.2.28",
        "cargo zigbuild",
        "$ORIGIN/../lib",
        "packaging/rust/ort-manifest.json",
        "packaging/rust/ocr-manifest.json",
        "packaging/rust/licenses",
        "SOURCES.json",
        "libonnxruntime.so",
        "OrtGetApiBase",
        "Microsoft.ML.OnnxRuntime",
        "ddddocr",
        "common_old.onnx",
        "charset.json",
        "ocr-manifest.json",
        "readelf",
        "BUILD-INFO.json",
        "LICENSE-INVENTORY.json",
        "SHA256SUMS.txt",
        "METRICS.json",
        "6 * 1024 * 1024",
        "25 * 1024 * 1024",
    ):
        assert required in script

    for marker in ("SWU_CONTRACT_URL", "contract-offline-version"):
        assert marker in script


def test_rust_cli_packaging_workflow_covers_both_linux_arches_and_ocr_template():
    raw = RUST_CLI_WORKFLOW.read_text(encoding="utf-8")

    assert "fail-fast: false" in raw
    assert "workflow_call:" in raw
    assert "include_ocr:" in raw
    assert "default: true" in raw
    assert "crates/swu-ocr/**" in raw
    assert "scripts/rust/prepare_ocr_assets.py" in raw
    assert "arch: x86_64, triple: x86_64-unknown-linux-gnu" in raw
    assert "arch: aarch64, triple: aarch64-unknown-linux-gnu" in raw
    assert "scripts/linux/build-rust.sh --no-ocr" in raw
    assert "scripts/linux/build-rust.sh --with-ocr" in raw
    assert "--ocr-dir" in raw
    assert "--ocr-license" in raw
    assert "inputs.include_ocr != false" in raw
    assert "rust-cli-linux-${{ matrix.arch }}-no-ocr" in raw
    assert "rust-cli-linux-${{ matrix.arch }}-with-ocr" in raw
    assert "sha256sum -c SHA256SUMS.txt" in raw


def test_checkin_rust_workflow_verifies_checksum_before_extract_and_keeps_matrix_and_mail():
    raw = CHECKIN_RUST_WORKFLOW.read_text(encoding="utf-8")

    assert "TZ: Asia/Shanghai" in raw
    assert "fail-fast: false" in raw
    assert "username_secret: SWU_USERNAME" in raw
    assert "password_secret: SWU_PASSWORD" in raw
    assert "token_secret: SWU_TOKEN" in raw

    download_step = _step(raw, "下载并校验 Rust CLI 发行包")
    checksum_idx = download_step.index("sha256sum -c")
    extract_idx = download_step.index("tar -xzf")
    assert checksum_idx < extract_idx
    assert "--ignore-missing" not in download_step

    run_step = _step(raw, "执行签到")
    assert "SWUDK_USERNAME: ${{ secrets[matrix.account.username_secret] }}" in run_step
    assert "SWUDK_PASSWORD: ${{ secrets[matrix.account.password_secret] }}" in run_step
    assert "SWUDK_AUTH_TOKEN: ${{ secrets[matrix.account.token_secret] }}" in run_step
    assert '"$SWU_CLI_BIN" run --json > checkin_result.json' in run_step
    assert '"$SWU_CLI_BIN" actions-result checkin_result.json "$GITHUB_OUTPUT"' in run_step

    for banned in ("uv sync", "uv run", "pip install", "python -m", "tail -1", "BASH_REMATCH"):
        assert banned not in raw

    for step_name in ("检查邮件通知配置", "发送通知邮件", "邮件通知结果"):
        condition = re.search(r"^        if: (.+)$", _step(raw, step_name), re.MULTILINE)
        assert condition is not None
        assert "steps.execution_result.outputs.ok != 'true'" in condition[1]
        assert "steps.checkin.outputs.status_code" not in condition[1]


def test_checkin_rust_workflow_treats_status_1_2_5_and_exit_0_as_success():
    raw = CHECKIN_RUST_WORKFLOW.read_text(encoding="utf-8")
    summary_step = _step(raw, "汇总签到执行结果")
    final_step = _step(raw, "最终状态检查")

    assert '"$CHECKIN_OUTCOME" == "success" && "$CHECKIN_EXIT_CODE" == "0"' in summary_step
    for code in ("1", "2", "5"):
        assert f'"$CHECKIN_STATUS_CODE" == "{code}"' in summary_step
        assert f'steps.checkin.outputs.status_code }}}}" = "{code}"' in final_step
    assert 'if [ "$CHECKIN_OK" = "true" ]' in final_step
    assert "dawidd6/action-send-mail@" in raw
