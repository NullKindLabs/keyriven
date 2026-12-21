# CI and releases

CI runs on pull requests and pushes to `main` with read-only `contents`
permission, skipping the run when the changes are limited to Markdown files
or `docs/`. It checks both standalone Rust packages:

- `cargo fmt --check` and strict `cargo clippy --all-targets --locked -- -D warnings`
- locked dependency fetch, then `cargo build`/`cargo test` with
  `CARGO_NET_OFFLINE=true` (mock engine and mock AI fixtures included; shared
  Rust `ports::ai` shaping/parsing tests also run in `ports.yml` core,
  `ports.yml` macOS/Windows native builds and `dotnet test` for Windows)
- a real desktop `EngineClient` to real `keyriven-engine` smoke test
- build-only package validation (`scripts/package.sh`) that builds both
  release binaries with `--locked`, creates the `.deb` and AppImage, verifies
  `SHA256SUMS`, extracts both, installs the `.deb` with `dpkg`, and smoke
  tests the packaged `keyriven-engine`
- isolated fake-`gsettings` regression tests for GNOME shortcut setup and
  ownership safeguards (`scripts/test-shortcut-setup.sh`, invoked by
  `scripts/test-shortcut.sh` and `scripts/test-mock.sh`)

The package job is a reusable workflow (`package.yml`) shared with releases.
Pull requests and manual `workflow_dispatch` runs upload artifacts named
`keyriven-packages` and never publish.

The standalone `ports.yml` workflow also runs native ports checks on pull
requests (except docs-only changes) and manual dispatch with read-only
`contents` permission:

- `macos` (`macos-15`): runs the hosted SwiftPM tests (including
  `KeyrivenAppTests` exercising the real AppKit palette/field editor, Monitor
  activation/empty-launcher pinning, hotkey occupancy/conflict preservation,
  Settings recorder/persistence/display refresh, async search cancellation and
  `NSMetadataQuery` lifecycle, plus mocked AI settings/keychain-seam,
  URLProtocol request/cancellation/stale-result tests with no live keys) and
  builds the universal arm64 + x86_64 `Keyriven.app` with
  `scripts/macos-build.sh`,
  producing both the unsigned zip and a read-only drag-install DMG
  (`Keyriven-<version>-macos-universal-unsigned.dmg` with `Keyriven.app` plus
  `Applications -> /Applications`) via `hdiutil`.
  `scripts/macos-smoke.sh` verifies the extracted zip and
  `scripts/macos-dmg-smoke.sh` verifies the DMG checksum, read-only mount
  (`hdiutil attach -readonly`, write rejection), drag-install layout, universal
  architecture, ad-hoc signature integrity, statically linked Rust core,
  byte-identical app versus the verified zip, and packaged `--smoke` checks
  from the mounted bundle. Both artifacts and `.sha256` sidecars are uploaded
  as `keyriven-macos-unsigned`.
- `windows` (`windows-2022`): builds, runs Rust core + `.NET` mocked AI/bridge
  tests (no live keys/network), smoke tests and uploads the unsigned Windows
  zip as `keyriven-windows-unsigned`.

`.github/workflows/macos-dmg-repackage.yml` is a manual, read-only
`workflow_dispatch` workflow that repackages an already released public macOS
zip into a DMG without touching tags, releases or assets. Dispatch supplies
the existing release tag, asset filename, expected SHA256 and version. It
downloads the release assets with the read-only `GITHUB_TOKEN`, checks the
GitHub asset digest, `.sha256` sidecar and expected SHA256, extracts with
`ditto`, builds the DMG with `hdiutil`, verifies it with
`scripts/macos-dmg-smoke.sh` (including mounted-app identity with the
released zip app and packaged smoke) and uploads
`keyriven-macos-dmg-repackage`. It has no release-write permission and never
uploads to a release. Attaching the verified DMG + sidecar to an existing
release is a separate, explicit maintainer upload step using new asset names
(no overwrite).

## Release tags

Pushing a version tag such as `v0.1.0-alpha.4` runs `release.yml`:

1. Build and verify all three platforms in parallel after `meta` using the
   same ref and prerelease version:
   - Linux packages via `package.yml` (`.deb` + AppImage + `SHA256SUMS`);
   - unsigned macOS universal zip + DMG on `macos-15` (Swift bridge/AppKit
     tests, packaged zip smoke, read-only DMG mount/app-identity/signature/
     packaged smoke);
   - unsigned Windows x64 zip on `windows-2022` using `scripts/windows-build.ps1`
     with `VERSION` from the tag metadata, `scripts/windows-smoke.ps1`, and an
     explicit verification that the versioned zip contains `Keyriven.exe` and
     `keyriven_core.dll` and matches its `.sha256` sidecar.
   All build jobs are read-only (`contents: read`, no persisted checkout
   credentials).
2. If the workflow is publishing (tag push only), the publish job is gated on
   `meta`, Linux packages, macOS and Windows. It downloads all three artifact
   sets, verifies `SHA256SUMS`, every `.sha256` sidecar and the expected
   versioned asset names for all platforms, then creates the GitHub Release
   with the `.deb`, AppImage, `SHA256SUMS`, unsigned macOS zip and DMG, unsigned
   Windows zip (plus their `.sha256` sidecars) using the built-in
   `GITHUB_TOKEN`. Only the publish job has `contents: write`. An existing
   release is never overwritten; the publish job fails if the release already
   exists.
3. Tags containing `-` (for example `v0.1.0-alpha.5`) are marked prerelease.
4. macOS artifacts remain ad-hoc signed only (no Developer ID, no
   notarization) and Windows artifacts unsigned; no Apple/Windows credentials
   or repository secrets are used.

No repository secrets are needed. Manual `workflow_dispatch` runs are always
build-only, even when dispatched on a tag. Debian control versions replace `-`
with `~` (so `0.1.0-alpha.4` becomes `0.1.0~alpha.4` and sorts before final).
Published asset filenames avoid `~`: the `.deb` filename uses the tag-style
version (`keyriven_0.1.0-alpha.4_amd64.deb`) while its control metadata keeps
`Version: 0.1.0~alpha.4`; the AppImage is
`keyriven-0.1.0-alpha.4-x86_64.AppImage`.

## Local packaging

```sh
# Pinned x86_64 appimagetool 1.9.1 and type2-runtime 20251108; workflows
# download and checksum-verify these exact files before packaging.
curl -fsSL -o /tmp/appimagetool \
  https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
curl -fsSL -o /tmp/appimage-runtime \
  https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
chmod +x /tmp/appimagetool

APPIMAGETOOL=/tmp/appimagetool APPIMAGE_RUNTIME=/tmp/appimage-runtime \
  VERSION=0.1.0-alpha.4 ./scripts/package.sh
KEYRIVEN_REQUIRE_INSTALL=0 ./scripts/test-packages.sh
```

Outputs are `dist/keyriven_<version>_amd64.deb`,
`dist/keyriven-<version>-x86_64.AppImage` and `dist/SHA256SUMS` (asset
filenames contain no `~`; the `.deb` control `Version` retains Debian `~`
prerelease sorting).

## Notes and limitations

- Packages target x86_64 Linux/Ubuntu GNOME and link against system GTK4
  (`libgtk-4-1`); the AppImage does not bundle GTK or its schemas.
- CI verifies package contents, metadata (`Package: keyriven`, Debian `~`
  version metadata), asset filenames with no `~`, dynamic library resolution,
  installation, extraction and engine
  protocol behaviour. Interactive GNOME flows (toggle, focus, shortcut,
  clipboard) remain manual acceptance checks from `README.md`.
