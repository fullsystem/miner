#!/bin/sh
# Runs each miner's own sha256d benchmark for BENCH_SECONDS on BENCH_THREADS
# threads and prints their raw output. No pool, no wallet, no network.
set -u

SECONDS_PER_RUN="${BENCH_SECONDS:-60}"
THREADS="${BENCH_THREADS:-$(nproc)}"

echo "== machine"
echo "arch: $(uname -m) · threads available: $(nproc) · threads used: $THREADS · seconds per run: $SECONDS_PER_RUN"
grep -m1 -E "^(model name|Hardware|CPU part)" /proc/cpuinfo || true
# x86 reports sha_ni/avx2/avx512f, arm64 reports sha2
echo "cpu flags: $(grep -m1 -E "^(flags|Features)" /proc/cpuinfo | tr ' ' '\n' | grep -E "^(sha_ni|sha2|avx2|avx512f|neon|asimd)$" | sort -u | tr '\n' ' ')"

echo
echo "== pooler/cpuminer v2.5.1 (previous engine)"
timeout "$SECONDS_PER_RUN" /pooler/minerd -a sha256d --benchmark -t "$THREADS" 2>&1 | tail -n 12

echo
echo "== cpuminer-opt v26.1 (-march=native)"
timeout "$SECONDS_PER_RUN" /opt/cpuminer -a sha256d --benchmark -t "$THREADS" 2>&1 | tail -n 16
