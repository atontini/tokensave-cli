# Release smoke tests

Run **Packaged release smoke** before publishing a stable release. Create a Git tag that matches the version in `Cargo.toml`, then publish its GitHub release. The **Release** workflow checks out the selected tag and builds the archives. GitHub lists the release while those jobs are still running. The workflow publishes the workspace’s pinned `tokensave-tui` version to crates.io before publishing the CLI crate. Future releases reuse that TUI version until the pin changes.

Approve the x64 and ARM64 requests in SignPath within one hour. Once both Windows archives are signed and uploaded, the workflow publishes `SHA256SUMS`. Scoop updates after the checksum job succeeds for the latest release. For a Windows recovery, dispatch **Release** from the default branch and pass the already-published stable `tag`. The recovery rebuilds and signs both Windows architectures and carries forward the existing Linux and macOS checksums.

A **Release** dispatch with a blank tag builds the current ref for preflight. The separate Release drift workflow reports missing GitHub releases, missing checksum manifests, and stale Homebrew formula metadata.

## Release candidates

Publish a release candidate as a GitHub prerelease whose tag is a SemVer prerelease version that matches `Cargo.toml`, for example `v8.0.0-rc.1` for version `8.0.0-rc.1`. The **Release** workflow refuses a prerelease whose tag or crate version does not match. It builds `tokensave-beta-<tag>-<platform>` archives for `aarch64-macos`, `x86_64-macos`, `x86_64-linux`, `aarch64-linux` and `x86_64-windows`, with the same layout as stable archives, and publishes `SHA256SUMS` for them. Only the x64 Windows binary goes through SignPath. The crate is published to crates.io under its prerelease version, which `cargo install tokensave` does not select. Release candidates never update Homebrew or Scoop, and GitHub never marks a prerelease as latest. The release drift workflow checks only the latest stable crate version. A Windows recovery dispatch also accepts a release candidate tag. The automated release validation workflow covers stable releases. The local upgrade smoke harness also accepts staged release candidate archives.

If Windows signing fails after all candidate builds succeed, the workflow still publishes `SHA256SUMS` for the Linux and macOS archives. A successful Windows recovery uploads the signed archive and adds its checksum to the existing manifest.

To test a release candidate upgrade locally, stage the previous and candidate archives with their SHA256SUMS files. The harness runs the original updater against a loopback release server that also models redirects from former GitHub repository names. For an RC-to-RC upgrade, pass the stable tag that the fixture should advertise.

```sh
python3 -B scripts/release-smoke/upgrade_smoke.py \
  --previous v8.0.0-rc.5 --candidate v8.0.0-rc.6 --latest-stable v7.19.1 \
  --previous-dir /path/to/rc5 --candidate-dir /path/to/rc6 --platform x86_64-linux
```

The fixture checks that a non-interactive upgrade keeps the installed version unless prereleases are enabled. It also checks that a missing checksum, a corrupt archive or an unavailable candidate cannot replace the installed executable. Standalone upgrades also verify the installed archive against its own release manifest, so an older prerelease with a missing manifest cannot be upgraded in place through this path.

Run the archive verifier's regression tests with `python3 -B -m unittest discover -s scripts/release-smoke`. Run the packaged smoke tests locally from the source checkout with Python 3.12 or newer and the pinned Rust toolchain.

```sh
python3 -B scripts/release-smoke/install-package.py --source .
python3 -B scripts/release-smoke/smoke.py /absolute/path/to/tokensave
python3 -B scripts/release-smoke/install-package.py --registry-version 7.17.2
```

The first command packages a clean checkout, extracts the crate and installs from its contents. The second tests an existing binary, such as a source build or an extracted release archive. The third installs an already published version with Cargo's locked dependencies. Use `--lite` on the package installer for local iteration. The release gate tests default features.

The smoke runner uses temporary homes, Cargo state and Git repositories with spaces in their paths. It checks version output, initialization, repeated initialization with recovery instructions, sync before and after changes, symbol lookup, database verification, local Git hooks, and repeatable Cursor installation and uninstall with unrelated configuration present. `TOKENSAVE_USER_CONFIG_DIR` points machine config and lock files at the disposable home even when the OS resolves the profile directory independently of the environment.

Failed commands print the platform, arguments and output. Packaged and signed archive smoke jobs retain their smoke logs on failure. The crates.io smoke job runs only after publication and reports registry or installation failures separately from the draft gate. The archive and upgrade validation scripts remain available for independent checks. Recovery of the already-published releases is tracked in [#1249](https://github.com/tokensave-dev/tokensave-cli/issues/1249).
