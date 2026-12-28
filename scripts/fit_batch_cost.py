# Least-squares fit T(k) = a + b * k per run, p50 per call (ms) from
# results/wal-k*.txt. Run: python3 -I scripts/fit_batch_cost.py
KS = [1, 10, 100]
RUNS = [
    [3.648, 3.785, 4.218],  # run 1
    [3.688, 4.023, 4.154],  # run 2
    [3.692, 3.841, 4.210],  # run 3
]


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
    for i, ts in enumerate(RUNS, 1):
        a, b = fit(KS, ts)
        res = residuals(KS, ts, a, b)
        fits.append((a, b))
        print(f"run {i}: a = {a:.4f} ms, b = {b:.6f} ms/record, residuals = "
              + ", ".join(f"{r:+.4f}" for r in res))
    for name, vals in (("a", [f[0] for f in fits]), ("b", [f[1] for f in fits])):
        print(f"{name}: min {min(vals):.6f}, max {max(vals):.6f}")


if __name__ == "__main__":
    main()
