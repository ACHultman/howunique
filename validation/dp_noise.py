#!/usr/bin/env python3
"""End-to-end test of the released noise, through the command line.

Builds a count table whose every cell holds the same known value, releases it
with `howunique release`, subtracts the known value, and compares the noise
with the exact discrete Laplace distribution

    P(X = x) = (1 - a) / (1 + a) * a^|x|,   a = exp(-epsilon / sensitivity)

by a chi-square goodness-of-fit test, and by its mean and variance. The noise
here comes from the operating system's generator, not a seeded test generator,
so the result differs from run to run; a correct sampler fails the 0.001
threshold about one run in a thousand per configuration.

Standard library only (the chi-square tail uses the Wilson-Hilferty normal
approximation, which is accurate to a few parts in a thousand at these
degrees of freedom).
"""
import argparse
import csv
import json
import math
import os
import subprocess
import tempfile
from collections import Counter
from fractions import Fraction

CONFIGS = [("1", 1), ("1/2", 1), ("1/10", 1), ("2", 1), ("1", 3), ("0.3", 2)]


def chi2_sf(x, k):
    z = ((x / k) ** (1 / 3) - (1 - 2 / (9 * k))) / math.sqrt(2 / (9 * k))
    return 0.5 * math.erfc(z / math.sqrt(2))


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--howunique", required=True)
    ap.add_argument("--cells", type=int, default=400_000)
    ap.add_argument("--out", required=True)
    args = ap.parse_args()
    true_count = 1_000_000
    results = []
    with tempfile.TemporaryDirectory() as tmp:
        table = os.path.join(tmp, "counts.csv")
        with open(table, "w", newline="") as f:
            w = csv.writer(f)
            w.writerow(["cell", "n"])
            w.writerows((i, true_count) for i in range(args.cells))
        for eps, sens in CONFIGS:
            out = os.path.join(tmp, "released.csv")
            subprocess.run(
                [args.howunique, "release", table, "--count", "n", "--epsilon", eps, "--max-contribution", str(sens),
                 "--public-domain", "--keep-negative", "-o", out],
                check=True, capture_output=True)
            with open(out, newline="") as f:
                noise = [int(r["count"]) - true_count for r in csv.DictReader(f)]
            n = len(noise)
            a = math.exp(-float(Fraction(eps)) / sens)
            pmf = lambda x: (1 - a) / (1 + a) * a ** abs(x)
            counts = Counter(noise)
            # Bins: each integer whose expected count is at least 10, plus two tails.
            lim = 0
            while n * pmf(lim + 1) >= 10:
                lim += 1
            chi2 = 0.0
            for x in range(-lim, lim + 1):
                e = n * pmf(x)
                chi2 += (counts.get(x, 0) - e) ** 2 / e
            tail_e = n * (1 - sum(pmf(x) for x in range(-lim, lim + 1))) / 2
            for sign in (-1, 1):
                o = sum(c for x, c in counts.items() if sign * x > lim)
                chi2 += (o - tail_e) ** 2 / tail_e
            dof = 2 * lim + 2
            mean = sum(noise) / n
            var = sum(x * x for x in noise) / n - mean * mean
            true_var = 2 * a / (1 - a) ** 2
            row = {
                "epsilon": eps, "sensitivity": sens, "draws": n,
                "chi_square": chi2, "degrees_of_freedom": dof, "p_value": chi2_sf(chi2, dof),
                "mean": mean, "mean_standard_error": math.sqrt(true_var / n),
                "variance": var, "exact_variance": true_var,
                "min": min(noise), "max": max(noise),
            }
            results.append(row)
            print(f"eps {eps:>5} sens {sens}  n {n}  chi2 {chi2:8.1f} on {dof:3d} dof  p {row['p_value']:.3f}  "
                  f"mean {mean:+.4f} (se {row['mean_standard_error']:.4f})  var {var:.3f} vs {true_var:.3f}")
    with open(args.out, "w") as f:
        json.dump({"cells": args.cells, "results": results}, f, indent=1)
        f.write("\n")
    if any(r["p_value"] < 0.001 for r in results):
        raise SystemExit("a goodness-of-fit test failed at the 0.001 level")


if __name__ == "__main__":
    main()
