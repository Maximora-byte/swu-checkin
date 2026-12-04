# Rust desktop crate license originals

Crates.io tarballs for several workspace sub-crates used by `swu-desktop`
omit the workspace root `LICENSE*` file from the packaged `.crate` archive
even though the crate declares a valid SPDX license in `Cargo.toml`.

Rather than synthesizing generic license files at build time, this directory
stores verbatim upstream license texts fetched from each crate's exact
`.cargo_vcs_info.json` git commit SHA. `SOURCES.json` records:

1. `files`: the exact `https://` upstream URL and SHA-256 digest of every
   pinned original file.
2. `crates`: the exact `<crate-name>==<version>` mapping to one or more pinned
   files under `packaging/rust/licenses/`.

Both [scripts/windows/build-rust.ps1](../../../scripts/windows/build-rust.ps1)
and [scripts/macos/build-rust.sh](../../../scripts/macos/build-rust.sh)
look up `<crate-name>==<version>` here only when the unpacked crate directory
itself contains no notice files and no `license_file`, and verify the exact
SHA-256 digest before bundling. An unreviewed new crate or version bump still
fails the build closed.

For `dispatch==0.2.0` (whose upstream repository `SSheldon/rust-dispatch` at
commit `82d6c7a5b75dc0c71c3f46f87bb6c16a476f7748` contains no standalone
license file), the pinned fallback bundles the exact upstream `Cargo.toml`
declaring `license = "MIT"` together with the canonical SPDX `MIT` license text.
