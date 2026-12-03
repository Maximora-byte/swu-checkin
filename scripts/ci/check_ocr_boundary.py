"""Keep the optional OCR runtime out of independent distribution targets."""

import subprocess
import sys


def main():
    for root in ("swu-notify", "swu-android-ffi", "swu-cli"):
        features = "--no-default-features" if root == "swu-cli" else "--all-features"
        tree = subprocess.run(
            [
                "cargo",
                "tree",
                "--locked",
                "-p",
                root,
                features,
                "--target",
                "all",
                "--edges",
                "normal,build",
                "--prefix",
                "none",
                "--format",
                "{p}",
            ],
            check=True,
            capture_output=True,
            text=True,
        )
        packages = {line.split()[0] for line in tree.stdout.splitlines() if line.strip()}
        forbidden = packages & {"ort", "ort-sys", "swu-ocr"}
        if forbidden:
            print(f"{root} includes forbidden dependencies: {', '.join(sorted(forbidden))}", file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
