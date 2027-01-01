#!/usr/bin/env python3
"""Install the packed .crate into a disposable prefix and exercise its CLI."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import time
import tomllib

from smoke import smoke


def cargo(*args, cwd=None):
    cmd = ["cargo", *map(str, args)]
    print(cmd, flush=True)
    subprocess.run(cmd, cwd=cwd, timeout=3600, check=True)


def unpack(archive, destination):
    with tarfile.open(archive) as package:
        package.extractall(destination, filter="data")
    return destination / archive.stem


def install_from_source(source, work, target, install):
    with (source / "Cargo.toml").open("rb") as manifest_file:
        manifest = tomllib.load(manifest_file)
    tui = manifest.get("dependencies", {}).get("tokensave-tui")
    local_tui = isinstance(tui, dict) and "path" in tui

    package = ["package", "--locked", "--no-verify", "--target-dir", target]
    if local_tui:
        # Cargo can resolve both packages against its temporary registry, even
        # when this version of the TUI has yet to reach crates.io.
        package.extend(["--package", "tokensave", "--package", "tokensave-tui"])
    cargo(*package, cwd=source)

    archives = target / "package"
    extracted = work / "crate"
    (archive,) = archives.glob("tokensave-[0-9]*.crate")
    cli = unpack(archive, extracted)
    if local_tui:
        (tui_archive,) = archives.glob("tokensave-tui-[0-9]*.crate")
        packaged_tui = unpack(tui_archive, extracted)
        path_config = json.dumps(str(packaged_tui), ensure_ascii=False)
        patch = ["--config", f"patch.crates-io.tokensave-tui.path={path_config}"]
        # Temporary for #1559 until tokensave-mcp#124 ships. Cargo strips
        # workspace patches from the crate. Keep release runs registry-only
        # for MCP and exercise the same pinned revision as CI on this PR.
        if os.environ.get("GITHUB_EVENT_NAME") == "pull_request":
            mcp = manifest["patch"]["crates-io"].get("tokensave-mcp")
            if mcp:
                for key in ("git", "rev"):
                    value = json.dumps(mcp[key])
                    patch.extend(["--config", f"patch.crates-io.tokensave-mcp.{key}={value}"])
        tui_version = tui_archive.stem.removeprefix("tokensave-tui-")
        # Switch the TUI source in the extracted lockfile before the locked
        # install. The version and source tree come from the packaged crate.
        cargo("update", "--package", "tokensave-tui", "--precise", tui_version, *patch, cwd=cli)
        install = [*install, *patch]
    cargo(*install, "--path", cli)


def run(source, version, lite):
    with tempfile.TemporaryDirectory(prefix="tokensave-package-") as directory:
        work = Path(directory)
        root = work / "installed"
        target = work / "target"
        install = ["install", "--locked", "--root", root, "--target-dir", target]
        if lite:
            install.extend(["--no-default-features", "--features", "lite"])
        if version:
            # A successful publish can precede registry index propagation.
            for attempt in range(6):
                try:
                    cargo("info", f"tokensave@{version}", "--registry", "crates-io")
                    break
                except subprocess.CalledProcessError:
                    if attempt == 5:
                        raise
                    time.sleep(10)
            cargo(*install, "--version", f"={version}", "tokensave")
        else:
            install_from_source(source, work, target, install)
        smoke(root / "bin" / ("tokensave.exe" if os.name == "nt" else "tokensave"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--source", type=Path)
    mode.add_argument("--registry-version")
    parser.add_argument("--lite", action="store_true", help="Use the lite feature tier for local iteration")
    args = parser.parse_args()
    run(args.source, args.registry_version, args.lite)
