#!/usr/bin/env python3
"""Population-uniqueness estimators against known truth.

Take a file to stand for the whole population. Count how many of its rows
are unique on a set of columns: that is the truth. Then draw simple random
samples without replacement, show howunique only the sample and the sampling
fraction, and compare what it estimates with the truth.

Standard library only. Writes a JSON file and prints a table.

    python3 validation/population_sim.py --howunique target/release/howunique \
        --population pop.csv --qi age,sex,postcode --qi sex,postcode,occupation \
        --out validation/results/population_synthetic.json
"""
import argparse
import json
import os
import random
import statistics
import subprocess
import tempfile

FRACTIONS = [0.01, 0.05, 0.1, 0.2, 0.5]


def audit(binary, path, qi, fraction=None, delimiter=None):
    cmd = [binary, "audit", path, "--qi", qi, "--no-search", "--format", "json"]
    if fraction is not None:
        cmd += ["--sampling-fraction", repr(fraction)]
    if delimiter:
        cmd += ["--delimiter", delimiter]
    return json.loads(subprocess.run(cmd, check=True, capture_output=True).stdout)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--howunique", required=True)
    ap.add_argument("--population", required=True, help="CSV with a header row")
    ap.add_argument("--qi", action="append", required=True, help="comma-separated columns; repeatable")
    ap.add_argument("--repeats", type=int, default=20)
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--delimiter")
    ap.add_argument("--label", default="")
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    with open(args.population, "rb") as f:
        header = f.readline()
        lines = [line for line in f if line.strip()]
    n_pop = len(lines)
    rng = random.Random(args.seed)
    results = []
    with tempfile.TemporaryDirectory() as tmp:
        sample_path = os.path.join(tmp, "sample.csv")
        for qi in args.qi:
            truth = audit(args.howunique, args.population, qi, delimiter=args.delimiter)["headline"]
            true_share = truth["unique_rows"] / n_pop
            for fraction in FRACTIONS:
                n = round(n_pop * fraction)
                estimates, chosen, pitman, zayatz, theta = [], [], [], [], []
                for _ in range(args.repeats):
                    idx = rng.sample(range(n_pop), n)
                    with open(sample_path, "wb") as out:
                        out.write(header)
                        out.writelines(lines[i] for i in idx)
                    pop = audit(args.howunique, sample_path, qi, n / n_pop, args.delimiter)["headline"]["population"]
                    estimates.append(pop["population_unique_share"])
                    chosen.append(pop["model"])
                    if pop.get("pitman"):
                        pitman.append(pop["pitman"]["population_uniques"] / n_pop)
                    if pop.get("zayatz_population_uniques") is not None:
                        zayatz.append(pop["zayatz_population_uniques"] / n_pop)
                    if pop.get("skinner_elliot_theta") is not None:
                        theta.append(pop["skinner_elliot_theta"])
                mean = statistics.fmean(estimates)
                row = {
                    "qi": qi,
                    "population_rows": n_pop,
                    "true_population_unique_share": true_share,
                    "sampling_fraction": fraction,
                    "sample_rows": n,
                    "repeats": args.repeats,
                    "estimator_chosen": max(set(chosen), key=chosen.count),
                    "estimate_mean": mean,
                    "estimate_min": min(estimates),
                    "estimate_max": max(estimates),
                    "relative_error_of_mean": (mean - true_share) / true_share if true_share else None,
                    "pitman_mean": statistics.fmean(pitman) if pitman else None,
                    "pitman_fits": len(pitman),
                    "zayatz_mean": statistics.fmean(zayatz) if zayatz else None,
                    "skinner_elliot_theta_mean": statistics.fmean(theta) if theta else None,
                }
                results.append(row)
                fmt = lambda v: "   n/a" if v is None else f"{100 * v:6.2f}"
                print(
                    f"{qi:44.44} pi={fraction:<5} truth {100 * true_share:6.2f}%  chosen {row['estimator_chosen']:7} "
                    f"{100 * mean:6.2f}% [{100 * min(estimates):6.2f}, {100 * max(estimates):6.2f}]  "
                    f"pitman {fmt(row['pitman_mean'])}%  zayatz {fmt(row['zayatz_mean'])}%",
                    flush=True,
                )
    with open(args.out, "w") as f:
        json.dump({"label": args.label, "seed": args.seed, "results": results}, f, indent=1)
        f.write("\n")


if __name__ == "__main__":
    main()
