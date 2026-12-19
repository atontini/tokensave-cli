
from pathlib import Path
import tomllib

ROOT = Path.cwd()

manifest = ROOT / "Cargo.toml"
tui_manifest = ROOT / "tokensave-tui/Cargo.toml"
ci = ROOT / ".github/workflows/ci.yml"
noncode = ROOT / ".github/scripts/non-code-only.sh"


def replace_once(content, old, new):
    if content.count(old) != 1:
        raise RuntimeError(f"Expected exactly one occurrence of: {old}")
    return content.replace(old, new, 1)


# Read the existing files.
cargo = manifest.read_text(encoding="utf-8")
workflow = ci.read_text(encoding="utf-8")
script = noncode.read_text(encoding="utf-8")

if not tui_manifest.is_file():
    raise RuntimeError("tokensave-tui/Cargo.toml not found")

if "workspace" in tomllib.loads(cargo):
    raise RuntimeError("Workspace already configured")


# --------------------------------------------------
# 1. Root Cargo.toml
# --------------------------------------------------

cargo += """
# CLI and terminal frontend share a Cargo workspace.
[workspace]
members = ["tokensave-tui"]
default-members = ["."]
exclude = ["vendor/libsql"]
resolver = "2"
"""

tomllib.loads(cargo)


# --------------------------------------------------
# 2. CI change detection
# --------------------------------------------------

workflow = workflow.replace(
    "              - 'Cargo.lock'\n",
    "              - 'Cargo.lock'\n"
    "              - 'tokensave-tui/Cargo.toml'\n",
)

workflow = replace_once(
    workflow,
    "            lib: &lib\n"
    "              - 'src/**'\n",
    "            lib: &lib\n"
    "              - 'src/**'\n"
    "              - 'tokensave-tui/src/**'\n",
)

workflow = replace_once(
    workflow,
    "              - '.github/workflows/ci.yml'\n",
    "              - '.github/workflows/ci.yml'\n"
    "              - '.github/scripts/non-code-only.sh'\n",
)

workflow = replace_once(
    workflow,
    "            fmt:\n"
    "              - *ci\n"
    "              - *toolchain\n",
    "            fmt:\n"
    "              - *ci\n"
    "              - *toolchain\n"
    "              - *cargo\n",
)

workflow = replace_once(
    workflow,
    "              - 'tests/**/*.rs'\n",
    "              - 'tests/**/*.rs'\n"
    "              - 'tokensave-tui/tests/**'\n"
    "              - 'tokensave-tui/examples/**'\n"
    "              - 'tokensave-tui/benches/**'\n",
)

workflow = replace_once(
    workflow,
    "              - 'scripts/upgrade-windows.ps1'\n",
    "              - 'scripts/upgrade-windows.ps1'\n"
    "              - 'tokensave-tui/tests/**'\n"
    "              - 'tokensave-tui/examples/**'\n"
    "              - 'tokensave-tui/benches/**'\n",
)


# --------------------------------------------------
# 3. Preserve strict TUI validation
# --------------------------------------------------

workflow = replace_once(
    workflow,
    "      - name: Test Windows Cargo upgrades\n",
    """      - name: Check TUI targets
        run: cargo check -p tokensave-tui --all-targets --locked

      - name: Strict TUI Clippy
        run: cargo clippy -p tokensave-tui --all-targets --locked -- -D warnings

      - name: Test TUI targets
        run: cargo test -p tokensave-tui --all-targets --locked

      - name: Test Windows Cargo upgrades
""",
)


# --------------------------------------------------
# 4. Keep feature-tier tests scoped to the CLI
# --------------------------------------------------

workflow = workflow.replace(
    "cargo test --workspace --locked --no-default-features",
    "cargo test -p tokensave --locked --no-default-features",
)

workflow = workflow.replace(
    "cargo check --workspace --all-targets --locked --no-default-features",
    "cargo check -p tokensave --all-targets --locked --no-default-features",
)


# --------------------------------------------------
# 5. Update non-code change detection
# --------------------------------------------------

script = replace_once(
    script,
    "    src/* | tests/*",
    "    tokensave-tui/src/* | tokensave-tui/tests/* | "
    "tokensave-tui/examples/* | tokensave-tui/benches/*) return 1 ;;\n"
    "    src/* | tests/*",
)


# --------------------------------------------------
# Write complete replacement files
# --------------------------------------------------

manifest.write_text(cargo, encoding="utf-8")
ci.write_text(workflow, encoding="utf-8")
noncode.write_text(script, encoding="utf-8")

print("Updated:")
print("  Cargo.toml")
print("  .github/workflows/ci.yml")
print("  .github/scripts/non-code-only.sh")
print()
print("Next: reconcile the workspace Cargo.lock and validate.")

