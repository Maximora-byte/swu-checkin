"""Verify the installed distribution and imported code before switching a deployment."""

import sys
from importlib.metadata import version

from swu_checkin import __version__

if __name__ == "__main__":
    (tag,) = sys.argv[1:]
    installed = version("swu-checkin")
    if not tag.startswith("v") or installed != tag[1:] or __version__ != tag[1:]:
        sys.exit(f"Version mismatch: deploy tag {tag}, package metadata {installed}, imported code {__version__}")
