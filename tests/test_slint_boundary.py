import subprocess
import sys
from pathlib import Path


def test_transitive_slint_in_non_desktop_crate_fails(tmp_path):
    script = Path(__file__).resolve().parents[1] / "scripts/ci/check_slint_boundary.py"
    roots = ["swu-core", "swu-platform", "swu-ocr", "swu-notify", "swu-cli", "swu-android-ffi", "swu-desktop"]
    packages = [*roots, "helper", "i-slint-core"]
    (tmp_path / "Cargo.toml").write_text(f'[workspace]\nresolver="3"\nmembers={packages!r}\n')
    for name in packages:
        folder = tmp_path / name
        (folder / "src").mkdir(parents=True)
        (folder / "src/lib.rs").touch()
        manifest = f'[package]\nname="{name}"\nversion="0.1.0"\nedition="2024"\n'
        (folder / "Cargo.toml").write_text(manifest)

    def depend(package, dependency):
        with (tmp_path / package / "Cargo.toml").open("a") as out:
            out.write(f'[dependencies]\n{dependency}={{path="../{dependency}"}}\n')

    depend("swu-desktop", "helper")
    depend("helper", "i-slint-core")
    subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=tmp_path, check=True)
    subprocess.run([sys.executable, str(script)], cwd=tmp_path, check=True)
    depend("swu-android-ffi", "helper")
    subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=tmp_path, check=True)
    result = subprocess.run([sys.executable, str(script)], cwd=tmp_path, capture_output=True, text=True)
    assert result.returncode == 1 and "i-slint-core" in result.stderr
