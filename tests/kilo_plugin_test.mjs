// Run with Node 22.6+: node --experimental-strip-types --test tests/kilo_plugin_test.mjs
// No Kilo installation, model API, user configuration, or additional dependency.
// The relay cases render the plugin against a fake `tokensave` shell script, so
// they need a POSIX shell and are skipped on Windows; CI runs them on Linux.
import assert from "node:assert/strict";
import { chmodSync, mkdtempSync, readFileSync, writeFileSync, existsSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { test } from "node:test";
import { TokensaveGuardrail } from "../src/agents/integrations/kilo_plugin.ts";

const PLUGIN_SOURCE = new URL("../src/agents/integrations/kilo_plugin.ts", import.meta.url);
const POSIX = process.platform !== "win32";
const PROJECT_DIR = "/work/project";

// Fake binary behaviour, read from its environment.
const FAKE_DIR_VAR = "TOKENSAVE_TEST_FAKE_DIR";
const FAKE_EXIT_VAR = "TOKENSAVE_TEST_FAKE_EXIT";
const FAKE_REASON_VAR = "TOKENSAVE_TEST_FAKE_REASON";

let rendered = 0;

/** Renders the plugin for a fake binary and returns its hook and record dir. */
async function pluginWithFakeBinary({ exit = 0, reason = "" } = {}) {
  const dir = mkdtempSync(join(tmpdir(), "tskilo-"));
  const bin = join(dir, "tokensave");
  writeFileSync(
    bin,
    [
      "#!/bin/sh",
      `printf '%s\\n' "$*" > "$${FAKE_DIR_VAR}/args"`,
      `cat > "$${FAKE_DIR_VAR}/stdin"`,
      `[ -n "$${FAKE_REASON_VAR}" ] && printf '%s' "$${FAKE_REASON_VAR}" >&2`,
      `exit "$${FAKE_EXIT_VAR}"`,
      "",
    ].join("\n"),
  );
  chmodSync(bin, 0o755);
  process.env[FAKE_DIR_VAR] = dir;
  process.env[FAKE_EXIT_VAR] = String(exit);
  process.env[FAKE_REASON_VAR] = reason;

  const source = readFileSync(PLUGIN_SOURCE, "utf8").replace(
    '"__TOKENSAVE_BIN__"',
    JSON.stringify(bin),
  );
  rendered += 1;
  const file = join(dir, `plugin-${rendered}.ts`);
  writeFileSync(file, source);
  const module = await import(pathToFileURL(file).href);
  const hooks = await module.TokensaveGuardrail({ directory: PROJECT_DIR });
  return { hook: hooks["tool.execute.before"], dir };
}

test("the unrendered plugin fails open when the binary cannot run", async () => {
  const hooks = await TokensaveGuardrail({ directory: PROJECT_DIR });
  const hook = hooks["tool.execute.before"];
  for (const tool of ["grep", "glob", "bash"]) {
    assert.equal(await hook({ tool, sessionID: "s" }, { args: { pattern: "Sym" } }), undefined);
  }
});

test("tools other than grep, glob and bash are never relayed", { skip: !POSIX }, async () => {
  const { hook, dir } = await pluginWithFakeBinary({ exit: 2, reason: "blocked" });
  for (const tool of ["read", "edit", "list", "tokensave_tokensave_search", "task"]) {
    assert.equal(await hook({ tool, sessionID: "s" }, { args: { pattern: "Sym" } }), undefined);
  }
  assert.equal(existsSync(join(dir, "stdin")), false, "the binary was not run");
});

test("a guarded call is relayed with its envelope and blocked on exit 2", { skip: !POSIX }, async () => {
  const { hook, dir } = await pluginWithFakeBinary({ exit: 2, reason: "STOP: use tokensave_search" });
  const args = { pattern: "my_function", include: "*.rs" };
  await assert.rejects(hook({ tool: "grep", sessionID: "ses_1" }, { args }), {
    message: "STOP: use tokensave_search",
  });
  assert.equal(readFileSync(join(dir, "args"), "utf8").trim(), "hook-kilo-pre-tool-use");
  assert.deepEqual(JSON.parse(readFileSync(join(dir, "stdin"), "utf8")), {
    tool: "grep",
    args,
    cwd: PROJECT_DIR,
    session_id: "ses_1",
  });
});

test("a block without a reason uses the default message", { skip: !POSIX }, async () => {
  const { hook } = await pluginWithFakeBinary({ exit: 2 });
  await assert.rejects(hook({ tool: "glob" }, { args: { pattern: "*.rs" } }), /tokensave MCP tools/);
});

test("any other exit status lets the call through", { skip: !POSIX }, async () => {
  for (const exit of [0, 1, 3]) {
    const { hook } = await pluginWithFakeBinary({ exit, reason: "ignored" });
    assert.equal(await hook({ tool: "bash" }, { args: { command: "grep -rn Sym src" } }), undefined);
  }
});

test("missing args are sent as an empty object", { skip: !POSIX }, async () => {
  const { hook, dir } = await pluginWithFakeBinary();
  assert.equal(await hook({ tool: "grep" }, {}), undefined);
  assert.deepEqual(JSON.parse(readFileSync(join(dir, "stdin"), "utf8")).args, {});
});
