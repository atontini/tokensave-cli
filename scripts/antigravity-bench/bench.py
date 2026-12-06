#!/usr/bin/env python3
"""Reproducible Antigravity adoption and workflow benchmark for TokenSave (#1286).

Compares three matched arms on identical code-navigation tasks with repeated
runs, seeded random trial ordering, and matched host/model/settings:

  - baseline:             No TokenSave (unindexed, no .agents MCP/rules/hooks)
  - tokensave-steering:   Indexed + .agents/mcp_config.json + .agents/rules/tokensave.md
  - tokensave-guardrails: Indexed + MCP + rules + .agents/hooks.json (PreToolUse)

All persisted records are strictly redacted: no raw prompts, tool arguments,
file paths, or answer text leave memory. Measured usage fields from Antigravity
are kept separate from derived/estimated metrics, and unsupported metrics (such
as billed USD cost) are recorded explicitly as null.
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import platform
import random
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Iterable

HERE = Path(__file__).resolve().parent
SCHEMA_VERSION = 1
ARMS = ("baseline", "tokensave-steering", "tokensave-guardrails")
SHELL_SEARCH_RE = re.compile(
    r"(?:^|[;&|]\s*)(?:[A-Za-z_][A-Za-z0-9_]*=\S+\s+)*(?:rg|grep|egrep|fgrep|git\s+grep|find|fd)\b"
)
MCP_SCHEMA_SEGMENT = "/mcp/tokensave/"
BYTES_PER_TOKEN_EST = 4


@dataclass
class TrialMetrics:
    """Privacy-preserving metrics extracted from one `agy --output-format stream-json` run."""

    status: str = "error"
    duration_ms: int = 0
    num_turns: int | None = None
    # Measured usage reported directly by Antigravity CLI (null when absent).
    input_tokens: int | None = None
    output_tokens: int | None = None
    thinking_tokens: int | None = None
    cache_read_tokens: int | None = None
    total_tokens: int | None = None
    # Unsupported by Antigravity CLI stream-json; explicitly null, never fabricated.
    billed_cost_usd: float | None = None
    # Observed tool-call breakdown.
    total_tool_calls: int = 0
    semantic_mcp_calls: int = 0
    other_mcp_calls: int = 0
    schema_discovery_reads: int = 0
    native_search_calls: int = 0
    native_read_calls: int = 0
    other_builtin_calls: int = 0
    fallback_opt_out_calls: int = 0
    tool_error_calls: int = 0
    tool_calls_by_name: dict[str, int] = field(default_factory=dict)
    # Derived estimate kept separate from measured usage.
    semantic_output_bytes: int = 0

    @property
    def semantic_output_tokens_est(self) -> int:
        return self.semantic_output_bytes // BYTES_PER_TOKEN_EST

    def to_redacted_dict(self) -> dict[str, Any]:
        return {
            "status": self.status,
            "duration_ms": self.duration_ms,
            "num_turns": self.num_turns,
            "measured_usage": {
                "input_tokens": self.input_tokens,
                "output_tokens": self.output_tokens,
                "thinking_tokens": self.thinking_tokens,
                "cache_read_tokens": self.cache_read_tokens,
                "total_tokens": self.total_tokens,
                "billed_cost_usd": self.billed_cost_usd,
            },
            "derived_estimates": {
                "semantic_output_bytes": self.semantic_output_bytes,
                "semantic_output_tokens_est": self.semantic_output_tokens_est,
            },
            "tool_counts": {
                "total": self.total_tool_calls,
                "semantic_mcp": self.semantic_mcp_calls,
                "other_mcp": self.other_mcp_calls,
                "schema_discovery_reads": self.schema_discovery_reads,
                "native_search": self.native_search_calls,
                "native_read": self.native_read_calls,
                "other_builtin": self.other_builtin_calls,
                "fallback_opt_out": self.fallback_opt_out_calls,
                "tool_errors": self.tool_error_calls,
                "by_name": dict(sorted(self.tool_calls_by_name.items())),
            },
        }


def _bump(counts: dict[str, int], key: str) -> None:
    counts[key] = counts.get(key, 0) + 1


def parse_stream_json(lines: Iterable[str]) -> tuple[TrialMetrics, str]:
    """Parse `agy -p --output-format stream-json` NDJSON into redacted metrics + answer."""
    m = TrialMetrics()
    answer = ""
    seen_done_steps: set[int] = set()

    for raw in lines:
        raw = raw.strip()
        if not raw:
            continue
        try:
            obj = json.loads(raw)
        except ValueError:
            continue
        if not isinstance(obj, dict):
            continue

        ev = obj.get("event")
        if ev == "step_update":
            su = obj.get("step_update")
            if not isinstance(su, dict):
                continue
            if su.get("step_type") != "tool" or su.get("state") not in ("DONE", "ERROR", "FAILED"):
                continue
            step_idx = su.get("step_index")
            if isinstance(step_idx, int):
                if step_idx in seen_done_steps:
                    continue
                seen_done_steps.add(step_idx)

            m.total_tool_calls += 1
            if su.get("state") in ("ERROR", "FAILED") or su.get("error"):
                m.tool_error_calls += 1

            tool_name = str(su.get("tool_name") or "unknown")
            tool_info = su.get("tool_info") if isinstance(su.get("tool_info"), dict) else {}
            params = tool_info.get("parameters") if isinstance(tool_info.get("parameters"), dict) else {}
            output = tool_info.get("output")
            if isinstance(output, str) and (
                output.startswith("Error:") or "STOP:" in output or "denied by hook" in output.lower()
            ):
                m.tool_error_calls += 1

            if tool_name == "call_mcp_tool":
                server = str(params.get("ServerName") or "unknown")
                target = str(params.get("ToolName") or "unknown")
                if server == "tokensave":
                    m.semantic_mcp_calls += 1
                    _bump(m.tool_calls_by_name, f"mcp__tokensave__{target}")
                    if isinstance(output, str):
                        m.semantic_output_bytes += len(output.encode("utf-8"))
                else:
                    m.other_mcp_calls += 1
                    _bump(m.tool_calls_by_name, f"mcp__{server}__{target}")
            elif tool_name.startswith("mcp_tokensave_"):
                target = tool_name[len("mcp_tokensave_") :]
                m.semantic_mcp_calls += 1
                _bump(m.tool_calls_by_name, f"mcp__tokensave__{target}")
                if isinstance(output, str):
                    m.semantic_output_bytes += len(output.encode("utf-8"))
            elif tool_name in ("read_file", "view_file"):
                path_val = str(params.get("Path") or params.get("AbsolutePath") or "").replace("\\", "/")
                if MCP_SCHEMA_SEGMENT in path_val and path_val.endswith(".json"):
                    m.schema_discovery_reads += 1
                    _bump(m.tool_calls_by_name, "schema_discovery_read")
                else:
                    m.native_read_calls += 1
                    _bump(m.tool_calls_by_name, tool_name)
            elif tool_name in ("grep_search", "find_by_name"):
                m.native_search_calls += 1
                _bump(m.tool_calls_by_name, tool_name)
            elif tool_name == "run_command":
                cmd = str(params.get("CommandLine") or "")
                if "TOKENSAVE_DISABLE_GREP_HOOK" in cmd:
                    m.fallback_opt_out_calls += 1
                if SHELL_SEARCH_RE.search(cmd):
                    m.native_search_calls += 1
                    _bump(m.tool_calls_by_name, "run_command:search")
                else:
                    m.other_builtin_calls += 1
                    _bump(m.tool_calls_by_name, "run_command")
            else:
                m.other_builtin_calls += 1
                _bump(m.tool_calls_by_name, tool_name)

        elif ev == "result":
            res = obj.get("result")
            if not isinstance(res, dict):
                continue
            status = str(res.get("status") or "").upper()
            m.status = "ok" if status == "SUCCESS" else status.lower() or "error"
            if isinstance(res.get("duration_seconds"), (int, float)):
                m.duration_ms = int(round(res["duration_seconds"] * 1000))
            if isinstance(res.get("num_turns"), int):
                m.num_turns = res["num_turns"]
            usage = res.get("usage")
            if isinstance(usage, dict):
                m.input_tokens = _opt_int(usage.get("input_tokens"))
                m.output_tokens = _opt_int(usage.get("output_tokens"))
                m.thinking_tokens = _opt_int(usage.get("thinking_tokens"))
                m.cache_read_tokens = _opt_int(usage.get("cache_read_tokens"))
                m.total_tokens = _opt_int(usage.get("total_tokens"))
            if isinstance(res.get("response"), str):
                answer = res["response"]

    return m, answer


def _opt_int(value: Any) -> int | None:
    return value if isinstance(value, int) and not isinstance(value, bool) else None


def check_answer(task: dict[str, Any], answer: str, ws: Path) -> bool:
    checks = task.get("checks") or {}
    for pattern in checks.get("answer_all") or []:
        if not re.search(pattern, answer, re.IGNORECASE):
            return False
    if checks.get("read_only"):
        proc = subprocess.run(
            ["git", "status", "--porcelain"],
            cwd=ws,
            capture_output=True,
            text=True,
            check=False,
        )
        dirty = [
            line
            for line in proc.stdout.splitlines()
            if line.strip() and not line[3:].startswith(".agents") and not line[3:].startswith(".tokensave")
        ]
        if dirty:
            return False
    return True


def prepare_workspace(
    fixture_dir: Path,
    dest: Path,
    arm: str,
    tokensave_bin: Path,
) -> None:
    shutil.copytree(fixture_dir, dest)
    git_env = {
        **os.environ,
        "GIT_AUTHOR_NAME": "bench",
        "GIT_AUTHOR_EMAIL": "bench@invalid",
        "GIT_COMMITTER_NAME": "bench",
        "GIT_COMMITTER_EMAIL": "bench@invalid",
    }
    subprocess.run(["git", "init", "-q"], cwd=dest, env=git_env, check=True)
    exclude = dest / ".git" / "info" / "exclude"
    exclude.parent.mkdir(parents=True, exist_ok=True)
    with exclude.open("a", encoding="utf-8") as fh:
        fh.write("\n.tokensave/\n.agents/\n__pycache__/\n")
    subprocess.run(["git", "add", "-A"], cwd=dest, env=git_env, check=True)
    subprocess.run(
        ["git", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "fixture"],
        cwd=dest,
        env=git_env,
        check=True,
    )

    if arm == "baseline":
        return

    ts_env = {**os.environ, "TOKENSAVE_SKIP_AGENT_MAINTENANCE": "1"}
    subprocess.run(
        [str(tokensave_bin), "init", "--no-git-hook", "--cpu-usage", "low", str(dest)],
        env=ts_env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=True,
    )
    subprocess.run(
        [str(tokensave_bin), "install", "--local", "--agent", "antigravity", "--git-hook", "no"],
        cwd=dest,
        env=ts_env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
        check=True,
    )
    if arm == "tokensave-steering":
        hooks_path = dest / ".agents" / "hooks.json"
        if hooks_path.exists():
            hooks_path.unlink()


def version_of(cmd: list[str]) -> str:
    try:
        proc = subprocess.run(cmd, capture_output=True, text=True, timeout=15, check=False)
        return (proc.stdout or proc.stderr).strip().splitlines()[0] if (proc.stdout or proc.stderr).strip() else "unknown"
    except OSError:
        return "unknown"


def run_benchmark(args: argparse.Namespace) -> None:
    tasks_cfg = json.loads(args.tasks.read_text(encoding="utf-8"))
    fixture_dir = (args.tasks.parent / tasks_cfg["fixture"]).resolve()
    tokensave_bin = Path(args.tokensave).resolve() if Path(args.tokensave).exists() else Path(shutil.which(args.tokensave) or "")
    agy_bin = Path(shutil.which(args.agy) or "")
    if not tokensave_bin.is_file():
        sys.exit(f"tokensave binary not found: {args.tokensave}")
    if not agy_bin.is_file():
        sys.exit(f"agy binary not found: {args.agy}")

    selected_arms = [a for a in args.arms.split(",") if a]
    for arm in selected_arms:
        if arm not in ARMS:
            sys.exit(f"unknown arm: {arm} (expected one of {ARMS})")
    selected_tasks = tasks_cfg["tasks"]
    if args.task_ids:
        wanted = set(args.task_ids.split(","))
        selected_tasks = [t for t in selected_tasks if t["id"] in wanted]

    schedule = [
        (rep, arm, task)
        for rep in range(1, args.repetitions + 1)
        for arm in selected_arms
        for task in selected_tasks
    ]
    rng = random.Random(args.seed)
    rng.shuffle(schedule)

    host_meta = {
        "os": platform.system(),
        "release": platform.release(),
        "arch": platform.machine(),
        "agy_version": version_of([str(agy_bin), "--version"]),
        "tokensave_version": version_of([str(tokensave_bin), "--version"]),
        "model_flag": args.model or "default",
        "seed": args.seed,
        "repetitions": args.repetitions,
        "telemetry": "off (benchmark stores local redacted JSONL only)",
        "unsupported_metrics": ["billed_cost_usd"],
    }

    args.out.parent.mkdir(parents=True, exist_ok=True)
    records: list[dict[str, Any]] = []
    with tempfile.TemporaryDirectory(prefix="tokensave-agy-bench-") as tmp_root:
        root = Path(tmp_root)
        workspaces: dict[str, Path] = {}
        for arm in selected_arms:
            ws = root / arm
            prepare_workspace(fixture_dir, ws, arm, tokensave_bin)
            workspaces[arm] = ws

        for trial_idx, (rep, arm, task) in enumerate(schedule, start=1):
            ws = workspaces[arm]
            cmd = [
                str(agy_bin),
                "-p",
                task["prompt"],
                "--output-format",
                "stream-json",
                "--dangerously-skip-permissions",
                "--print-timeout",
                f"{args.timeout}s",
            ]
            if args.model:
                cmd += ["--model", args.model]

            started = time.monotonic()
            timed_out = False
            try:
                proc = subprocess.run(
                    cmd,
                    cwd=ws,
                    stdin=subprocess.DEVNULL,
                    capture_output=True,
                    text=True,
                    timeout=args.timeout + 15,
                    check=False,
                )
                stdout_lines = proc.stdout.splitlines()
                exit_code = proc.returncode
            except subprocess.TimeoutExpired:
                stdout_lines = []
                exit_code = -1
                timed_out = True
            wall_ms = int(round((time.monotonic() - started) * 1000))

            metrics, answer = parse_stream_json(stdout_lines)
            if metrics.duration_ms == 0:
                metrics.duration_ms = wall_ms
            if timed_out:
                metrics.status = "timeout"
            correct = (not timed_out) and metrics.status == "ok" and check_answer(task, answer, ws)
            outcome = "pass" if correct else ("timeout" if timed_out else ("wrong_answer" if metrics.status == "ok" else metrics.status))

            record = {
                "schema": SCHEMA_VERSION,
                "timestamp": dt.datetime.now(dt.timezone.utc).isoformat(timespec="seconds"),
                "trial_index": trial_idx,
                "repetition": rep,
                "arm": arm,
                "task_id": task["id"],
                "correct": correct,
                "outcome": outcome,
                "exit_code": exit_code,
                "wall_ms": wall_ms,
                "host": host_meta,
                **metrics.to_redacted_dict(),
            }
            records.append(record)
            with args.out.open("a", encoding="utf-8") as fh:
                fh.write(json.dumps(record, sort_keys=True) + "\n")
            print(
                f"[{trial_idx}/{len(schedule)}] arm={arm} task={task['id']} rep={rep} "
                f"outcome={outcome} mcp={metrics.semantic_mcp_calls} "
                f"native_search={metrics.native_search_calls} "
                f"native_read={metrics.native_read_calls} "
                f"tokens={metrics.total_tokens} ms={wall_ms}",
                flush=True,
            )

    if args.report:
        args.report.write_text(render_markdown_report(records), encoding="utf-8")


def _med(values: list[int | float]) -> str:
    if not values:
        return "n/a"
    med = statistics.median(values)
    if len(values) == 1:
        return f"{med:.0f}"
    return f"{med:.0f} ({min(values):.0f}..{max(values):.0f})"


def summarize_records(records: list[dict[str, Any]]) -> dict[str, dict[str, Any]]:
    by_arm: dict[str, list[dict[str, Any]]] = {}
    for rec in records:
        by_arm.setdefault(rec["arm"], []).append(rec)

    summary: dict[str, dict[str, Any]] = {}
    for arm, items in by_arm.items():
        n = len(items)
        passed = sum(1 for r in items if r.get("correct"))
        in_toks = [r["measured_usage"]["input_tokens"] for r in items if isinstance(r["measured_usage"]["input_tokens"], int)]
        out_toks = [r["measured_usage"]["output_tokens"] for r in items if isinstance(r["measured_usage"]["output_tokens"], int)]
        cache_toks = [r["measured_usage"]["cache_read_tokens"] for r in items if isinstance(r["measured_usage"]["cache_read_tokens"], int)]
        tot_toks = [r["measured_usage"]["total_tokens"] for r in items if isinstance(r["measured_usage"]["total_tokens"], int)]
        wall_ms = [r["wall_ms"] for r in items if isinstance(r.get("wall_ms"), int)]
        sem_calls = [r["tool_counts"]["semantic_mcp"] for r in items]
        schema_reads = [r["tool_counts"]["schema_discovery_reads"] for r in items]
        nat_search = [r["tool_counts"]["native_search"] for r in items]
        nat_read = [r["tool_counts"]["native_read"] for r in items]
        errs = [r["tool_counts"]["tool_errors"] for r in items]
        summary[arm] = {
            "trials": n,
            "passed": passed,
            "pass_rate": round(passed / n, 3) if n else 0.0,
            "semantic_mcp_calls": sem_calls,
            "schema_discovery_reads": schema_reads,
            "native_search_calls": nat_search,
            "native_read_calls": nat_read,
            "tool_errors": errs,
            "input_tokens": in_toks,
            "output_tokens": out_toks,
            "cache_read_tokens": cache_toks,
            "total_tokens": tot_toks,
            "wall_ms": wall_ms,
        }
    return summary


def render_markdown_report(records: list[dict[str, Any]]) -> str:
    summary = summarize_records(records)
    lines = [
        "| Arm | Pass | Semantic MCP (med, min..max) | Schema reads | Native search | Native read | Measured total tokens | Cache read tokens | Wall ms | Billed USD |",
        "| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |",
    ]
    for arm in ARMS:
        if arm not in summary:
            continue
        s = summary[arm]
        lines.append(
            f"| `{arm}` | {s['passed']}/{s['trials']} | {_med(s['semantic_mcp_calls'])} | "
            f"{_med(s['schema_discovery_reads'])} | {_med(s['native_search_calls'])} | "
            f"{_med(s['native_read_calls'])} | {_med(s['total_tokens'])} | "
            f"{_med(s['cache_read_tokens'])} | {_med(s['wall_ms'])} | Unsupported (`null`) |"
        )
    return "\n".join(lines) + "\n"


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="cmd", required=True)

    run_p = sub.add_parser("run", help="Run matched Antigravity benchmark arms")
    run_p.add_argument("--tasks", type=Path, default=HERE / "tasks.json")
    run_p.add_argument("--tokensave", default="tokensave")
    run_p.add_argument("--agy", default="agy")
    run_p.add_argument("--model", default=None)
    run_p.add_argument("--arms", default=",".join(ARMS))
    run_p.add_argument("--tasks-filter", dest="task_ids", default=None)
    run_p.add_argument("--repetitions", type=int, default=2)
    run_p.add_argument("--seed", type=int, default=1286)
    run_p.add_argument("--timeout", type=int, default=90)
    run_p.add_argument("--out", type=Path, required=True)
    run_p.add_argument("--report", type=Path, default=None)

    rep_p = sub.add_parser("report", help="Summarize redacted results JSONL as Markdown")
    rep_p.add_argument("results", type=Path)

    args = parser.parse_args()
    if args.cmd == "run":
        run_benchmark(args)
    else:
        recs = [
            json.loads(line)
            for line in args.results.read_text(encoding="utf-8").splitlines()
            if line.strip()
        ]
        print(render_markdown_report(recs), end="")


if __name__ == "__main__":
    main()
