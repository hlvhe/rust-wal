#!/usr/bin/env bash
# Measures append latency for batches of 1, 10 and 100 records (3 runs each) on
# this machine, saves the output to my-results/, then runs fit_batch_cost.py on it.
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p my-results

for run in 1 2 3; do
  for args in "1 10000" "10 10000" "100 100000"; do
    read -r k n <<< "$args"
    echo "run $run, $k records per fsync" >&2
    cargo run --release --quiet --bin wal_bench -- bench.wal "$n" 100 fsync "$k" \
      > "my-results/wal-k$k-run$run-local.txt"
  done
done

python3 -I scripts/fit_batch_cost.py my-results
