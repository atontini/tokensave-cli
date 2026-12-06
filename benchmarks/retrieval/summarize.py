"""Summarise a retrieval benchmark run directory (see run.sh) into summary.json.

For each repository: median and range over the runs (independent index builds) of the
total tokens without and with TokenSave, and of the mean per-question saving; per question,
the median tokens without and with. Prints a Markdown table of the totals.

Usage: python3 benchmarks/retrieval/summarize.py <output-dir>
"""
import json
import statistics
import sys
from pathlib import Path

out = Path(sys.argv[1])
lines = (out / "run-info.txt").read_text().splitlines()
header = dict(line.split(": ", 1) for line in lines if ": " in line and "=" not in line.split(": ", 1)[0])
runs = {}
for line in lines:
    if " run=" not in line:
        continue
    name, *fields = line.split()
    f = dict(field.split("=", 1) for field in fields)
    runs.setdefault(name, {"ref": f["ref"], "commit": f["commit"], "files": int(f["files"]), "index_s": [], "results": []})
    runs[name]["index_s"].append(float(f["init_s"]))
    runs[name]["results"].append(json.loads((out / f"{name}-run{f['run']}.json").read_text()))

med = statistics.median
repos = []
for name, r in runs.items():
    totals_without = [x["aggregate"]["total_baseline_tokens"] for x in r["results"]]
    totals_with = [x["aggregate"]["total_context_tokens"] for x in r["results"]]
    savings = [x["aggregate"]["mean_savings_pct"] for x in r["results"]]
    questions = []
    for i, q in enumerate(r["results"][0]["results"]):
        without = [x["results"][i]["baseline_tokens"] for x in r["results"]]
        with_ = [x["results"][i]["context_tokens"] for x in r["results"]]
        questions.append({"task": q["task"], "without": med(without), "with": med(with_),
                          "without_range": [min(without), max(without)], "with_range": [min(with_), max(with_)]})
    repos.append({
        "id": name, "ref": r["ref"], "commit": r["commit"], "tracked_files": r["files"], "runs": len(r["results"]),
        "index_seconds": round(med(r["index_s"]), 1),
        "total_without": med(totals_without), "total_without_range": [min(totals_without), max(totals_without)],
        "total_with": med(totals_with), "total_with_range": [min(totals_with), max(totals_with)],
        "mean_savings_pct": round(med(savings), 1), "mean_savings_range": [round(min(savings), 1), round(max(savings), 1)],
        "questions": questions,
    })

summary = {"date": header.get("date", "")[:10], "binary": header.get("binary", ""), "host": header.get("host", ""),
           "runs": int(header.get("runs", "1")), "profiles": header.get("profiles", ""), "repos": repos}
(out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")

print(f"| Repository | Tag | Without TokenSave (median) | With TokenSave (median) | Mean saving per question, median (range) | Initial index (median) |")
print("|---|---|---:|---:|---:|---:|")
for r in repos:
    lo, hi = r["mean_savings_range"]
    print(f"| {r['id']} | `{r['ref']}` | {r['total_without']:,} | {r['total_with']:,} | {r['mean_savings_pct']}% ({lo}–{hi}%) | {r['index_seconds']} s |")
