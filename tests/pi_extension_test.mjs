// Run with Node 22.6+: node --experimental-strip-types --test tests/pi_extension_test.mjs
// No Pi installation, model API, user configuration, or additional dependency.
import assert from "node:assert/strict";
import { test } from "node:test";
import register from "../src/agents/integrations/pi_extension.ts";

function extension() {
  const handlers = new Map();
  register({ on: (name, handler) => handlers.set(name, handler) });
  return handlers;
}

const DIRECT_TOOLS = [
  "tokensave_context",
  "tokensave_search",
  "tokensave_callers",
  "tokensave_callees",
  "tokensave_impact",
  "tokensave_files",
  "tokensave_read",
];

/** Options shaped like Pi's, with the native guidelines Pi builds for these tools. */
function promptOptions(selectedTools) {
  return {
    customPrompt: "User's custom prefix",
    selectedTools,
    promptGuidelines: ["User guideline"],
    toolGuidelines: {
      read: ["Use read to examine files instead of cat or sed."],
      grep: ["Use grep to search files"],
      find: ["Use find to list files"],
      bash: ["Use bash for shell commands"],
      edit: ["Use edit to change files"],
    },
    sections: { mcp_servers: "Adapter-owned server inventory" },
  };
}

test("adds one retrieval section and one redirect per shadowed native tool", async () => {
  const handler = extension().get("before_agent_start");
  const options = promptOptions(["read", "bash", "grep", "find", ...DIRECT_TOOLS]);
  const original = structuredClone(options);
  assert.equal(await handler({ messageType: "user", systemPromptOptions: options }), undefined);

  const guidance = options.sections.tokensave_retrieval;
  assert.match(guidance, /prefer tokensave when its tools are reachable/);
  assert.match(guidance, /appropriate project index/);
  assert.match(guidance, /This session declares `tokensave_context`, `tokensave_search`/);
  assert.match(guidance, /Start with tokensave_context for a question, tokensave_search for a symbol/);
  assert.match(guidance, /documentation, configuration, logs, unindexed/);
  assert.match(guidance, /exact current-source verification/);
  assert.match(guidance, /missing, stale, failing, or insufficient/);
  assert.match(guidance, /empty index result/);

  for (const native of ["read", "grep", "find", "bash"]) {
    assert.equal(options.toolGuidelines[native].length, 2, native);
    assert.deepEqual(options.toolGuidelines[native][0], original.toolGuidelines[native][0], native);
  }
  assert.match(options.toolGuidelines.read[1], /Use tokensave_read instead of read/);
  assert.match(options.toolGuidelines.grep[1], /Use tokensave_search with literal: true/);
  assert.match(options.toolGuidelines.find[1], /Use tokensave_files instead of find/);
  assert.match(options.toolGuidelines.bash[1], /instead of rg, grep, sed, or cat/);
  assert.deepEqual(options.toolGuidelines.edit, original.toolGuidelines.edit);

  await handler({ messageType: "user", systemPromptOptions: options });
  assert.equal(options.sections.tokensave_retrieval, guidance);
  for (const native of ["read", "grep", "find", "bash"]) {
    assert.equal(options.toolGuidelines[native].length, 2, native);
  }
  delete options.sections.tokensave_retrieval;
  options.toolGuidelines = original.toolGuidelines;
  assert.deepEqual(options, original);
});

test("uses prefixed tool names verbatim when Pi's MCP declares them that way", async () => {
  const handler = extension().get("before_agent_start");
  const options = promptOptions(["read", ...DIRECT_TOOLS.map((name) => `mcp__tokensave__${name}`)]);
  await handler({ systemPromptOptions: options });
  assert.match(options.sections.tokensave_retrieval, /`mcp__tokensave__tokensave_read`/);
  assert.match(options.sections.tokensave_retrieval, /Start with mcp__tokensave__tokensave_context for a question/);
  assert.match(options.toolGuidelines.read[1], /Use mcp__tokensave__tokensave_read instead of read/);
});

test("keeps the section generic and adds no guideline while no tool is declared", async () => {
  const handler = extension().get("before_agent_start");
  const options = promptOptions(["read", "bash", "grep", "find"]);
  const original = structuredClone(options);
  await handler({ systemPromptOptions: options });
  assert.match(options.sections.tokensave_retrieval, /do not invent tool names/);
  assert.equal(options.toolGuidelines.read.length, 1);
  delete options.sections.tokensave_retrieval;
  assert.deepEqual(options, original);
});

test("never creates a guideline list Pi did not build for a tool", async () => {
  const handler = extension().get("before_agent_start");
  const options = { selectedTools: [...DIRECT_TOOLS], toolGuidelines: {}, sections: {} };
  await handler({ systemPromptOptions: options });
  assert.deepEqual(options.toolGuidelines, {});
});

test("guidance is rebuilt from fresh options without conversation or extension memory", async () => {
  // This simulates the event boundary after compaction; it does not run Pi's compactor.
  const before = { sections: {} };
  await extension().get("before_agent_start")({ systemPromptOptions: before });
  const after = { sections: {} };
  await extension().get("before_agent_start")({ systemPromptOptions: after });
  assert.deepEqual(after, before);
});

test("older event contracts and an unavailable accounting binary fail open", async () => {
  // The unrendered __TOKENSAVE_BIN__ cannot spawn; no installed binary is invoked.
  assert.equal(await extension().get("before_agent_start")({}), undefined);
});

test("native reads and indexed or adapter calls remain unintercepted", async () => {
  const handler = extension().get("tool_call");
  for (const path of ["README.md", "package.json", "excluded/example.rs", "src/example.rs"]) {
    const event = { toolName: "read", input: { path, offset: 10, limit: 5 } };
    const original = structuredClone(event);
    assert.equal(await handler(event, { cwd: "/tmp" }), undefined);
    assert.deepEqual(event, original);
  }
  for (const toolName of ["read", "mcp", "mcp__tokensave__tokensave_read", "tokensave_search", "edit", "write"]) {
    assert.equal(await handler({ toolName, input: { path: "src/example.rs" } }, { cwd: "/tmp" }), undefined);
  }
  // An unavailable hook binary also leaves existing guarded native tools usable.
  for (const toolName of ["bash", "grep", "find"]) {
    assert.equal(await handler({ toolName, input: {} }, { cwd: "/tmp" }), undefined);
  }
});
