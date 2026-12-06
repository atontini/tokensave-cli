#!/usr/bin/env bash
# Retrieval benchmark: context needed per question, without vs with TokenSave.
#
# Runs `tokensave bench` (the shipped default query set, benchmarks/queries/default.toml)
# on pinned public repositories and writes one JSON result per repository plus run-info.txt.
# TokenSave runs with an isolated HOME, telemetry/counter uploads and update checks off,
# so it touches neither your own TokenSave state nor the worldwide counter.
#
# The index is rebuilt from scratch for every run. The query is deterministic on a given index,
# but index builds have been seen to differ, so report the median and range over RUNS.
#
# Usage: [RUNS=5] benchmarks/retrieval/run.sh <tokensave-binary> <work-dir> <output-dir>
# Then:  python3 benchmarks/retrieval/summarize.py <output-dir>
set -euo pipefail
if [ $# -ne 3 ]; then
  echo "usage: $0 <tokensave-binary> <work-dir> <output-dir>" >&2
  exit 2
fi
BIN=$(realpath "$1")
WORK=$(realpath -m "$2")
OUT=$(realpath -m "$3")
RUNS=${RUNS:-5}

# name|clone URL|tag (pinned: change them together with the published results)
REPOS=(
  "tokensave|https://github.com/tokensave-dev/tokensave-cli.git|v7.19.1"
  "fastapi|https://github.com/fastapi/fastapi.git|0.165.2"
  "ripgrep|https://github.com/BurntSushi/ripgrep.git|16.0.0"
  "vue-core|https://github.com/vuejs/core.git|v3.5.47"
)

mkdir -p "$WORK/home" "$WORK/repos" "$OUT"
if [ -n "$(ls -A "$OUT")" ]; then
  echo "refusing to overwrite: $OUT is not empty" >&2
  exit 1
fi
export HOME="$WORK/home" USERPROFILE="$WORK/home" TOKENSAVE_UPDATE_CHECK=off \
       TOKENSAVE_SKIP_AGENT_MAINTENANCE=1 TOKENSAVE_AUTO_INIT=0 TOKENSAVE_TELEMETRY=off DO_NOT_TRACK=1
unset TOKENSAVE_TOOLS TOKENSAVE_REPORT_SAVINGS
# Pin the CPU profile so runs are comparable: otherwise the first `tokensave init` benchmarks
# the machine and picks one, which depends on how busy the machine is at that moment.
# memory_usage is a per-project setting and stays at its default (balanced) on a fresh index.
export TOKENSAVE_CPU_USAGE=${TOKENSAVE_CPU_USAGE:-balanced}

{
  echo "date: $(date -u +%FT%TZ)"
  echo "binary: $("$BIN" --version) sha256 $(sha256sum "$BIN" | cut -d' ' -f1)"
  echo "host: $(uname -srm), $(nproc) CPUs"
  echo "runs: $RUNS"
  echo "profiles: cpu_usage=$TOKENSAVE_CPU_USAGE memory_usage=balanced (project default)"
} > "$OUT/run-info.txt"

for entry in "${REPOS[@]}"; do
  IFS='|' read -r name url ref <<<"$entry"
  dir="$WORK/repos/$name"
  if [ ! -d "$dir/.git" ]; then
    git -c advice.detachedHead=false clone --quiet --depth 1 --branch "$ref" "$url" "$dir"
  fi
  commit=$(git -C "$dir" rev-parse HEAD)
  files=$(git -C "$dir" ls-files | wc -l)
  for run in $(seq 1 "$RUNS"); do
    rm -rf "$dir/.tokensave"
    start=$(date +%s.%N)
    (cd "$dir" && "$BIN" init >/dev/null 2>"$OUT/$name.init.err")
    init_s=$(echo "$(date +%s.%N) - $start" | bc)
    (cd "$dir" && "$BIN" bench --json > "$OUT/$name-run$run.json" 2>"$OUT/$name.bench.err")
    echo "$name run=$run ref=$ref commit=$commit files=$files init_s=$init_s" >> "$OUT/run-info.txt"
  done
  rm -f "$OUT/$name.init.err" "$OUT/$name.bench.err"
done
echo "done" >> "$OUT/run-info.txt"
