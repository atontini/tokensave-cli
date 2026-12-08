// tokensave-managed plugin: rewritten by `tokensave install --agent kilo`,
// removed by `tokensave uninstall --agent kilo`. Local edits are lost on the
// next install, so keep your own logic in a separate plugin file.
//
// Kilo CLI calls `tool.execute.before` before every tool call, native and MCP.
// This plugin relays the native search tools to the hidden
// `tokensave hook-kilo-pre-tool-use` subcommand, which keeps the
// classification in Rust, and blocks the call when it exits with status 2.
// Any other outcome, including a missing or failing binary, lets the call
// through.

import { spawn } from "node:child_process";

const TOKENSAVE_BIN = "__TOKENSAVE_BIN__";

/** Native tools whose arguments the guardrail classifies; every other tool passes. */
const GUARDED_TOOLS = new Set(["bash", "glob", "grep"]);

/** Exit status with which the subcommand asks to block the call. */
const BLOCK_EXIT_CODE = 2;

/** Used when the subcommand blocks without printing a reason. */
const DEFAULT_BLOCK_REASON =
  "This search looks like a code-symbol lookup; use the tokensave MCP tools.";

interface TokensaveRun {
  /** Process exit code, or null when the process could not run at all. */
  code: number | null;
  stderr: string;
}

/** Runs a hidden tokensave subcommand, failing open on any spawn problem. */
function runTokensave(args: string[], stdin: string): Promise<TokensaveRun> {
  return new Promise((resolve) => {
    let stderr = "";
    let settled = false;
    const finish = (code: number | null) => {
      if (!settled) {
        settled = true;
        resolve({ code, stderr });
      }
    };
    let child;
    try {
      child = spawn(TOKENSAVE_BIN, args, { stdio: ["pipe", "ignore", "pipe"] });
    } catch {
      finish(null);
      return;
    }
    child.stderr?.on("data", (chunk: Buffer) => {
      stderr += chunk.toString();
    });
    child.on("error", () => finish(null));
    child.on("close", (code: number | null) => finish(code));
    child.stdin?.on("error", () => finish(null));
    child.stdin?.end(stdin);
  });
}

export const TokensaveGuardrail = async ({ directory }: { directory?: string }) => ({
  "tool.execute.before": async (
    input: { tool: string; sessionID?: string },
    output: { args?: unknown },
  ) => {
    if (!GUARDED_TOOLS.has(input.tool)) {
      return;
    }
    const request = JSON.stringify({
      tool: input.tool,
      args: output.args ?? {},
      cwd: directory ?? process.cwd(),
      session_id: input.sessionID,
    });
    const { code, stderr } = await runTokensave(["hook-kilo-pre-tool-use"], request);
    if (code === BLOCK_EXIT_CODE) {
      throw new Error(stderr.trim() || DEFAULT_BLOCK_REASON);
    }
  },
});
