#!/usr/bin/env python3
"""Recompute howunique's headline numbers with pandas alone and compare.

For every quasi-identifier set: rows, equivalence classes, unique rows, the
smallest class, rows (and share of rows) in classes smaller than 2/3/5/10/20,
the mean over rows of 1/class-size, the median over rows of class size, and the
class-size histogram. Counts must be equal; shares and the mean are compared as
floats and also checked for bit-identity.

A second, optional section checks howunique against the constants that ARX's
own unit tests assert for its adult.csv (arx_expected.json).

Usage:
    pandas_reference.py [--bin PATH] [--adult CSV] [--arx-adult CSV] [--out JSON]

Defaults come from HOWUNIQUE_BIN, ADULT_CSV, ARX_ADULT_CSV, VALIDATION_RESULTS.
"""

from __future__ import annotations

import argparse
import datetime
import json
import math
import os
import platform
import sys

import numpy as np
import pandas as pd

import _common as C

THRESHOLDS = [2, 3, 5, 10, 20]
IMPL = "pandas"


def reference_headline(df: pd.DataFrame, qi: list) -> dict:
    sizes = df.groupby(qi, sort=False, dropna=False).size().to_numpy()
    n = int(sizes.sum())
    per_row = np.repeat(sizes, sizes)  # class size seen by each row
    out = {
        "rows": n,
        "classes": int(len(sizes)),
        "unique_rows": int((sizes == 1).sum()),
        "min_k": int(sizes.min()),
        # The mean over rows of 1/size. (Algebraically classes / rows.)
        "mean_row_risk": math.fsum(1.0 / s for s in per_row.tolist()) / n,
        "median_row_class_size": float(np.median(per_row)),
        "median_row_class_size_lower": int(np.sort(per_row)[(n - 1) // 2]),
        "median_over_classes": float(np.median(sizes)),
    }
    out["unique_share"] = out["unique_rows"] / n
    for k in THRESHOLDS:
        rows = int(sizes[sizes < k].sum())
        out[f"rows_below_{k}"] = rows
        out[f"share_below_{k}"] = rows / n
    out["_sizes"] = sizes
    return out


def bucket_bounds(label: str):
    """'1' -> (1, 1); '3-4' -> (3, 4); '100+' -> (100, inf)."""
    if label.endswith("+"):
        return int(label[:-1]), math.inf
    if "-" in label:
        lo, hi = label.split("-")
        return int(lo), int(hi)
    return int(label), int(label)


def compare_set(rows, binary, ds, name, canonical_qi):
    qi = [ds.col(c) for c in canonical_qi]
    df = compare_set.frames.setdefault(ds.key, C.load_strings(ds))
    missing = [c for c in qi if c not in df.columns]
    if missing:
        return {"dataset": ds.key, "qi_set": name, "skipped": f"no column(s) {missing}"}
    ref = reference_headline(df, qi)
    hu = C.run_howunique(binary, ds, qi)
    h = hu["headline"]
    below = {b["k"]: b for b in h["below"]}

    def rec(metric, a, b, note=None, tolerance=1e-12):
        r = C.record(rows, dataset=ds.key, qi_set=name, qi=qi, metric=metric,
                     howunique=a, reference=b, reference_impl=IMPL, note=note,
                     tolerance=tolerance)
        if isinstance(a, float) or isinstance(b, float):
            r["bit_identical"] = (a is not None and b is not None and float(a) == float(b))

    rec("rows", hu["rows"], ref["rows"])
    rec("classes", h["classes"], ref["classes"])
    rec("unique_rows", h["unique_rows"], ref["unique_rows"])
    rec("unique_share", h["unique_share"], ref["unique_share"])
    rec("min_k", h["min_k"], ref["min_k"])
    for k in THRESHOLDS:
        rec(f"rows_below_{k}", below[k]["rows"], ref[f"rows_below_{k}"])
        rec(f"share_below_{k}", below[k]["share"], ref[f"share_below_{k}"])
    rec("mean_row_risk", h["mean_row_risk"], ref["mean_row_risk"])
    rec("mean_row_risk_vs_classes_over_rows", h["mean_row_risk"], ref["classes"] / ref["rows"],
        note="identity check: mean of 1/size over rows equals classes/rows")
    med = h["median_class_size"]
    rec("median_row_class_size", med, ref["median_row_class_size"],
        note="reference: numpy median of each row's class size (mean of the two middle "
             "rows when the row count is even)")
    if float(med) != ref["median_row_class_size"]:
        rec("median_row_class_size_lower", med, ref["median_row_class_size_lower"],
            note="reference: lower median over rows")
        rec("median_over_classes", med, ref["median_over_classes"],
            note="reference: median over classes, not rows")
    sizes = ref["_sizes"]
    for b in h["class_sizes"]:
        lo, hi = bucket_bounds(b["label"])
        sel = sizes[(sizes >= lo) & (sizes <= hi)]
        rec(f"class_sizes[{b['label']}].classes", b["classes"], int(len(sel)))
        rec(f"class_sizes[{b['label']}].rows", b["rows"], int(sel.sum()))
    return None


compare_set.frames = {}


def arx_section(rows, binary, ds, expected):
    """howunique against the constants in ARX's TestRiskMetrics."""
    impl = "ARX TestRiskMetrics (published constants)"
    name = expected["qi_set"]
    qi = [ds.col(c) for c in C.QI_SETS[name]]

    def rec(metric, a, b, note=None, tolerance=1e-12):
        C.record(rows, dataset=ds.key, qi_set=name, qi=qi, metric=metric, howunique=a,
                 reference=b, reference_impl=impl, note=note, tolerance=tolerance)

    h = C.run_howunique(binary, ds, qi)["headline"]
    rec("mean_row_risk (ARX average risk)", h["mean_row_risk"], expected["average_risk"])
    rec("unique_share (ARX sample uniqueness)", h["unique_share"], expected["sample_uniqueness"])
    for f, models in expected["population_uniqueness_dankar"].items():
        p = C.run_howunique(binary, ds, qi, extra=["--sampling-fraction", f])["headline"]["population"]
        size = p["population_size"]
        pit = p.get("pitman") or {}
        candidates = {
            "headline population_unique_share (model=%s)" % p.get("model"): p.get("population_unique_share"),
            "pitman.population_uniques / N": (pit.get("population_uniques") or math.nan) / size,
            "pitman.population_uniques_asymptotic / N":
                (pit.get("population_uniques_asymptotic") or math.nan) / size,
            "zayatz_population_uniques / N": (p.get("zayatz_population_uniques") or math.nan) / size,
        }
        # ARX's Pitman figure is the large-population (asymptotic) form; an
        # unnamed model is compared with everything howunique reports.
        wanted = {"pitman": ["pitman."], "zayatz": ["zayatz"], "any": [""]}
        for arx_model, value in models.items():
            for label, ours in candidates.items():
                if ours is None or (isinstance(ours, float) and math.isnan(ours)):
                    continue
                if not any(label.startswith(w) for w in wanted[arx_model]):
                    continue
                rec(f"f={f}: {label} vs ARX Dankar[{arx_model}]", ours, value, tolerance=1e-6)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--bin", default=C.DEFAULT_BIN, help="howunique binary")
    ap.add_argument("--adult", default=C.DEFAULT_ADULT, help="UCI Adult CSV with header")
    ap.add_argument("--arx-adult", default=C.DEFAULT_ARX_ADULT, help="ARX adult.csv (';')")
    ap.add_argument("--out", default=os.path.join(C.DEFAULT_RESULTS, "pandas.json"))
    ap.add_argument("--arx-expected",
                    default=os.path.join(os.path.dirname(os.path.abspath(__file__)), "arx_expected.json"))
    args = ap.parse_args(argv)

    rows, skipped = [], []
    all_ds = C.datasets(args.adult, args.arx_adult)
    for ds in all_ds:
        if not os.path.exists(ds.path):
            skipped.append({"dataset": ds.key, "skipped": f"file not found: {ds.path}"})
            continue
        for name, qi in C.QI_SETS.items():
            s = compare_set(rows, args.bin, ds, name, qi)
            if s:
                skipped.append(s)

    arx_rows = []
    arx = next(d for d in all_ds if d.key == "arx_adult")
    if os.path.exists(args.arx_expected) and os.path.exists(arx.path):
        with open(args.arx_expected) as f:
            arx_section(arx_rows, args.bin, arx, json.load(f))

    cols = ["dataset", "qi_set", "metric", "howunique", "reference", "abs_diff", "match"]
    C.print_table(rows, cols + ["bit_identical"])
    if arx_rows:
        print("\nAgainst ARX's published test constants:")
        C.print_table(arx_rows, cols)
    bad = [r for r in rows if not r["match"]]
    not_bit = [r for r in rows if r.get("bit_identical") is False and r["match"]]
    print(f"\n{len(rows)} pandas comparisons, {len(rows) - len(bad)} match, {len(bad)} differ; "
          f"{len(not_bit)} float comparisons match within 1e-12 but are not bit-identical.")
    for s in skipped:
        print("skipped:", s)

    out = {
        "generated": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
        "versions": {"howunique": C.howunique_version(args.bin), "pandas": pd.__version__,
                     "numpy": np.__version__, "python": platform.python_version()},
        "inputs": {d.key: os.path.basename(d.path) for d in all_ds},
        "tolerance": {"integers": 0, "floats": 1e-12, "arx_risk_constants": 1e-12,
                      "arx_population_estimates": 1e-6},
        "summary": {"comparisons": len(rows), "matches": len(rows) - len(bad),
                    "mismatches": len(bad), "float_matches_not_bit_identical": len(not_bit)},
        "skipped": skipped,
        "comparisons": rows,
        "arx_published": arx_rows,
    }
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w") as f:
        json.dump(out, f, indent=1)
        f.write("\n")
    print("wrote", args.out)
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
