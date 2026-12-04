import re
from pathlib import Path

REPOSITORY_ROOT = Path(__file__).resolve().parents[1]


def _read(relative_path: str) -> str:
    return (REPOSITORY_ROOT / relative_path).read_text(encoding="utf-8")


def test_notifier_target_is_externalized_from_public_systemd_unit():
    unit = _read("deploy/systemd/swu-checkin-notify.service")

    assert "EnvironmentFile=/etc/swu-checkin/notify.env" in unit
    assert "SWUDK_NOTIFY_TARGET=" not in unit
    assert not re.search(r"Environment=SWUDK_NOTIFY_TARGET=\d+", unit)


def test_notifier_has_a_separate_user_and_private_writable_directory():
    unit = _read("deploy/systemd/swu-checkin-notify.service")

    assert "DynamicUser=yes" in unit
    assert "User=swu-checkin-notify" in unit
    assert "SupplementaryGroups=swu-checkin" in unit
    assert "ProtectHome=true" in unit
    assert "ProtectSystem=strict" in unit
    assert "ReadWritePaths=" not in unit
    assert "StateDirectory=swu-checkin-notify" in unit
    assert "StateDirectoryMode=0700" in unit
    assert "CapabilityBoundingSet=" in unit
    assert "CAP_DAC_OVERRIDE" not in unit
    assert "CAP_DAC_READ_SEARCH" not in unit


def test_checkin_service_uses_dedicated_account_and_private_state():
    unit = _read("deploy/systemd/swu-checkin.service")
    probe = _read("deploy/systemd/swu-checkin-probe.service")

    assert "User=swu-checkin" in unit
    assert "Group=swu-checkin" in unit
    assert "StateDirectory=swu-checkin" in unit
    assert "StateDirectoryMode=0770" in unit
    assert "Environment=SWUDK_LOCK_FILE=/var/lib/swu-checkin/checkin.lock" in unit
    assert "SWUDK_LOCK_FILE" not in probe
    assert "User=swu-checkin" in probe
    assert "Group=swu-checkin" in probe


def test_timers_use_explicit_shanghai_schedule_without_late_catchup():
    timer = _read("deploy/systemd/swu-checkin.timer")
    notify_timer = _read("deploy/systemd/swu-checkin-notify.timer")

    assert timer.count("Asia/Shanghai") == 3
    assert "OnCalendar=*-*-* 21:10:00 Asia/Shanghai" in timer
    assert "OnCalendar=*-*-* 21:29:00 Asia/Shanghai" in timer
    assert "OnCalendar=*-*-* 21:45:00 Asia/Shanghai" in timer
    assert "Persistent=false" in timer
    assert "Asia/Shanghai" in notify_timer
    assert "Persistent=false" in notify_timer


def test_actions_use_locked_dependencies_and_shanghai_timezone():
    workflow = _read(".github/workflows/checkin.yml")
    ci = _read(".github/workflows/ci.yml")

    assert "TZ: Asia/Shanghai" in workflow
    assert "sha256sum -c tarball.sha256" in workflow
    assert '(cd "$install_dir" && sha256sum -c SHA256SUMS.txt)' in workflow
    assert '"$SWU_CLI_BIN" run --json' in workflow
    assert '"$SWU_CLI_BIN" actions-result' in workflow
    assert "tail -1" not in workflow
    assert "BASH_REMATCH" not in workflow
    assert "pip install" not in workflow
    assert "uv sync --locked --all-groups --python 3.13" in ci
    assert "actionlint/cmd/actionlint@v1.7.7" in ci
    assert "systemd-analyze verify deploy/systemd/*.service deploy/systemd/*.timer" in ci
    assert "systemd-analyze verify deploy/systemd-rust/*.service deploy/systemd-rust/*.timer" in ci
    assert "uv lock --check" in ci
    assert "verify-state-permissions.sh" in ci


def test_actions_treat_status_5_as_success_and_fail_on_real_errors():
    workflow = _read(".github/workflows/checkin.yml")

    assert '"$status_code" != "5"' in workflow
    assert "steps.execution_result.outputs.ok != 'true'" in workflow
    assert 'steps.checkin.outputs.status_code }}" = "5"' in workflow
    assert "exit 1" in workflow


def test_systemd_units_invoke_rust_cli_and_workspace_defines_single_cli():
    unit = _read("deploy/systemd/swu-checkin.service")
    cargo = _read("Cargo.toml")

    assert "ExecStart=/opt/swu-checkin-rust/bin/swu-checkin run" in unit
    assert ".venv" not in unit
    assert "python" not in unit.lower()
    assert '"crates/swu-cli"' in cargo


def test_telegram_deployment_uses_notify_preflight_instead_of_direct_enable():
    deployment = _read("DEPLOYMENT.md")

    assert "sudo swu-checkin-set-credentials --sync-notify" in deployment
    assert "sudo systemctl enable --now swu-checkin-notify.timer" not in deployment
