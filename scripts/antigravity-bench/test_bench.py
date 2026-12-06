"""Unit tests for the Antigravity benchmark trace parser and redaction (#1286)."""

import json
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import bench  # noqa: E402


class AntigravityBenchTests(unittest.TestCase):
    def test_parses_lazy_eager_native_search_schema_reads_and_redacts_secrets(self) -> None:
        secret_prompt_fragment = "SECRET_TOKEN_XYZ_999"
        events = [
            json.dumps({"event": "init", "init": {"tools": ["call_mcp_tool", "run_command"]}}),
            json.dumps(
                {
                    "event": "step_update",
                    "step_update": {
                        "step_index": 2,
                        "state": "DONE",
                        "step_type": "tool",
                        "tool_name": "read_file",
                        "tool_info": {
                            "parameters": {
                                "Path": "/home/user/.gemini/antigravity-cli/mcp/tokensave/tokensave_callees.json"
                            },
                            "output": "schema bytes",
                        },
                    },
                }
            ),
            json.dumps(
                {
                    "event": "step_update",
                    "step_update": {
                        "step_index": 3,
                        "state": "DONE",
                        "step_type": "tool",
                        "tool_name": "call_mcp_tool",
                        "tool_info": {
                            "parameters": {
                                "ServerName": "tokensave",
                                "ToolName": "tokensave_callees",
                                "Arguments": {"symbol": secret_prompt_fragment},
                            },
                            "output": "0123456789abcdef",
                        },
                    },
                }
            ),
            json.dumps(
                {
                    "event": "step_update",
                    "step_update": {
                        "step_index": 4,
                        "state": "DONE",
                        "step_type": "tool",
                        "tool_name": "mcp_tokensave_tokensave_body",
                        "tool_info": {
                            "parameters": {"symbol": secret_prompt_fragment},
                            "output": "body",
                        },
                    },
                }
            ),
            json.dumps(
                {
                    "event": "step_update",
                    "step_update": {
                        "step_index": 5,
                        "state": "DONE",
                        "step_type": "tool",
                        "tool_name": "run_command",
                        "tool_info": {
                            "parameters": {
                                "CommandLine": f"TOKENSAVE_DISABLE_GREP_HOOK=1 rg {secret_prompt_fragment} src/"
                            },
                            "output": "match",
                        },
                    },
                }
            ),
            json.dumps(
                {
                    "event": "step_update",
                    "step_update": {
                        "step_index": 6,
                        "state": "DONE",
                        "step_type": "tool",
                        "tool_name": "read_file",
                        "tool_info": {
                            "parameters": {"Path": "/repo/inventory/pricing.py"},
                            "output": "source",
                        },
                    },
                }
            ),
            json.dumps(
                {
                    "event": "result",
                    "result": {
                        "status": "SUCCESS",
                        "response": f"Answer containing {secret_prompt_fragment}",
                        "duration_seconds": 3.5,
                        "num_turns": 2,
                        "usage": {
                            "input_tokens": 5000,
                            "output_tokens": 250,
                            "thinking_tokens": 120,
                            "cache_read_tokens": 4000,
                            "total_tokens": 5250,
                        },
                    },
                }
            ),
        ]

        metrics, answer = bench.parse_stream_json(events)
        self.assertIn(secret_prompt_fragment, answer)
        self.assertEqual(metrics.status, "ok")
        self.assertEqual(metrics.semantic_mcp_calls, 2)
        self.assertEqual(metrics.schema_discovery_reads, 1)
        self.assertEqual(metrics.native_search_calls, 1)
        self.assertEqual(metrics.fallback_opt_out_calls, 1)
        self.assertEqual(metrics.native_read_calls, 1)
        self.assertEqual(metrics.total_tool_calls, 5)
        self.assertEqual(metrics.input_tokens, 5000)
        self.assertEqual(metrics.cache_read_tokens, 4000)
        self.assertIsNone(metrics.billed_cost_usd)

        serialized = json.dumps(metrics.to_redacted_dict())
        self.assertNotIn(secret_prompt_fragment, serialized)
        self.assertNotIn("/home/user", serialized)
        self.assertNotIn("pricing.py", serialized)

    def test_report_separates_measured_and_unsupported_metrics(self) -> None:
        sample = [
            {
                "arm": "baseline",
                "correct": True,
                "wall_ms": 4000,
                "measured_usage": {
                    "input_tokens": 1000,
                    "output_tokens": 100,
                    "cache_read_tokens": 0,
                    "total_tokens": 1100,
                    "billed_cost_usd": None,
                },
                "tool_counts": {
                    "semantic_mcp": 0,
                    "schema_discovery_reads": 0,
                    "native_search": 2,
                    "native_read": 3,
                    "tool_errors": 0,
                },
            },
            {
                "arm": "tokensave-guardrails",
                "correct": True,
                "wall_ms": 5000,
                "measured_usage": {
                    "input_tokens": 800,
                    "output_tokens": 120,
                    "cache_read_tokens": 500,
                    "total_tokens": 920,
                    "billed_cost_usd": None,
                },
                "tool_counts": {
                    "semantic_mcp": 2,
                    "schema_discovery_reads": 2,
                    "native_search": 0,
                    "native_read": 0,
                    "tool_errors": 0,
                },
            },
        ]
        md = bench.render_markdown_report(sample)
        self.assertIn("`baseline`", md)
        self.assertIn("`tokensave-guardrails`", md)
        self.assertIn("Unsupported (`null`)", md)


if __name__ == "__main__":
    unittest.main()
