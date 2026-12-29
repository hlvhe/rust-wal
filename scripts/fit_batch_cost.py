# Least-squares fit T(k) = a + b * k per run, p50 per call (ms) from
# results/wal-k*.txt. Run: python3 -I scripts/fit_batch_cost.py
# k: records per call. a: fixed cost of one call. b: cost of each record.
import re
import sys
from pathlib import Path

KS = [1, 10, 100]
# An optional argument selects another folder of result files.
RESULTS = (Path(sys.argv[1]) if len(sys.argv) > 1
           else Path(__file__).resolve().parent.parent / "results")


def p50(k, run):
    # Exactly one file per (k, run): two dates would mix measurements.
    [path] = RESULTS.glob(f"wal-k{k}-run{run}-*.txt")
    match = re.search(r"^p50 per call: ([\d.]+) ms", path.read_text(), re.M)
    if match is None:
        sys.exit(f"{path}: no 'p50 per call' line, run the benchmark again")
    return float(match[1])


def fit(ks, ts):
    k_mean = sum(ks) / len(ks)
    t_mean = sum(ts) / len(ts)
    top = sum((k - k_mean) * (t - t_mean) for k, t in zip(ks, ts))
    bottom = sum((k - k_mean) ** 2 for k in ks)
    b = top / bottom
    a = t_mean - b * k_mean
    return a, b


def residuals(ks, ts, a, b):
    return [t - (a + b * k) for k, t in zip(ks, ts)]


def main():
    fits = []
    for i in (1, 2, 3):
        ts = [p50(k, i) for k in KS]
        a, b = fit(KS, ts)
        res = residuals(KS, ts, a, b)
        fits.append((a, b))
        print(f"run {i}: a = {a:.4f} ms, b = {b:.6f} ms/record, residuals = "
              + ", ".join(f"{r:+.4f}" for r in res))
    for name, vals in (("a", [f[0] for f in fits]), ("b", [f[1] for f in fits])):
        print(f"{name}: min {min(vals):.6f}, max {max(vals):.6f}")


if __name__ == "__main__":
    main()
