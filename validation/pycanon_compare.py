#!/usr/bin/env python3
"""Compare howunique with pyCANON on k-anonymity, l-diversity and t-closeness.

For every quasi-identifier set and sensitive column this runs `howunique audit`
and pyCANON's k_anonymity, l_diversity, entropy_l_diversity and t_closeness on
the same file, and records both values, their absolute difference and whether
they match. A third, independent numpy computation of the same quantities is
recorded as well, so that a disagreement can be attributed to one side.

How the file is handed to pyCANON matters, so it is fixed here:
  * every cell is read as a trimmed string and each missing token becomes one
    ordinary value (howunique groups missing values as a value of their own;
    pandas' groupby, which pyCANON uses, silently drops rows whose key is NaN);
  * a sensitive column marked numeric is converted to numbers, which is what
    makes pyCANON take its ordered-distance path for t-closeness.
`--naive-missing` additionally runs pyCANON on a frame where missing tokens are
NaN, to show what that does.

When the sensitive column is one of the quasi-identifiers it is removed from
the quasi-identifier set for that run.

Usage:
    pycanon_compare.py [--bin PATH] [--adult CSV] [--arx-adult CSV] [--out JSON]
                       [--sets NAME,...] [--jobs N] [--naive-missing]

Defaults come from HOWUNIQUE_BIN, ADULT_CSV, ARX_ADULT_CSV, VALIDATION_RESULTS.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import datetime
import importlib.metadata
import json
import math
import os
import platform
import sys
import time
import warnings

import numpy as np
import pandas as pd

import _common as C

PYCANON = "pycanon"
INDEP = "numpy (independent)"
NAIVE = "pycanon, missing read as NaN"
# The sets pyCANON is run on. qi9_arx_all has no column left to be sensitive
# apart from those already covered by qi8_arx, so it is left to pandas_reference.
DEFAULT_SETS = ["qi1_sex", "qi2_sex_race", "qi3_age_sex_race", "qi4_with_missing",
                "qi6_pycanon_readme", "qi8_arx"]

_frames = {}


def frame(ds):
    if ds.key not in _frames:
        _frames[ds.key] = C.load_strings(ds)
    return _frames[ds.key]


def as_number(series: pd.Series) -> pd.Series:
    out = pd.to_numeric(series, errors="raise")
    return out


# --------------------------------------------------------------------------
# Independent computation (no pyCANON): one contingency table, then arithmetic.
# --------------------------------------------------------------------------
def independent(df: pd.DataFrame, qi: list, sens: str, numeric: bool) -> dict:
    group = df.groupby(qi, sort=False, dropna=False).ngroup().to_numpy()
    values = df[sens]
    if numeric:
        values = as_number(values)
    codes, uniques = pd.factorize(values, sort=True)  # sorted: numeric order if numeric
    m, g = len(uniques), int(group.max()) + 1
    table = np.zeros((g, m), dtype=np.int64)
    np.add.at(table, (group, codes), 1)
    size = table.sum(axis=1)
    n = int(size.sum())
    q = table / size[:, None]
    p = table.sum(axis=0) / n

    distinct = (table > 0).sum(axis=1)
    with np.errstate(divide="ignore", invalid="ignore"):
        plogp = np.where(table > 0, q * np.log(q), 0.0)
    entropy = -plogp.sum(axis=1)  # natural log
    equal = 0.5 * np.abs(q - p).sum(axis=1)
    ordered = (np.abs(np.cumsum(q - p, axis=1)).sum(axis=1) / (m - 1)) if m > 1 else np.zeros(g)
    homogeneous = distinct == 1
    return {
        "min_k": int(size.min()),
        "values": m,
        "distinct_l": int(distinct.min()),
        "min_entropy_nats": float(entropy.min()),
        "entropy_l": float(math.exp(entropy.min())),
        "t_equal_max": float(equal.max()),
        "t_ordered_max": float(ordered.max()),
        "t_equal_mean_rows": float((equal * size).sum() / n),
        "t_ordered_mean_rows": float((ordered * size).sum() / n),
        "t_equal_mean_classes": float(equal.mean()),
        "t_ordered_mean_classes": float(ordered.mean()),
        "homogeneous_classes": int(homogeneous.sum()),
        "homogeneous_rows": int(size[homogeneous].sum()),
        "homogeneous_rows_k2": int(size[homogeneous & (size >= 2)].sum()),
        "share_below_l2": float(size[distinct < 2].sum() / n),
        "share_below_l3": float(size[distinct < 3].sum() / n),
    }


# --------------------------------------------------------------------------
# pyCANON
# --------------------------------------------------------------------------
def run_pycanon(df: pd.DataFrame, qi: list, sens: str) -> dict:
    from pycanon import anonymity

    out = {"t_path": "ordered" if pd.api.types.is_numeric_dtype(df[sens]) else "equal"}
    for name, fn in [
        ("k", lambda: anonymity.k_anonymity(df, qi)),
        ("distinct_l", lambda: anonymity.l_diversity(df, qi, [sens])),
        ("entropy_l", lambda: anonymity.entropy_l_diversity(df, qi, [sens])),
        ("t", lambda: anonymity.t_closeness(df, qi, [sens])),
    ]:
        try:
            v = fn()
            out[name] = v.item() if hasattr(v, "item") else v
        except Exception as e:  # recorded, not hidden
            out[name] = None
            out[name + "_error"] = f"{type(e).__name__}: {e}"[:300]
    return out


def one_task(task):
    """Runs in a worker process: (dataset, set name, qi, sensitive, kind, naive)."""
    warnings.simplefilter("ignore")
    ds, set_name, qi, sens, kind, naive, binary = task
    t0 = time.time()
    df = frame(ds)
    work = df[qi + [sens]].copy()
    numeric = kind == "numeric"
    if numeric:
        work[sens] = as_number(work[sens])
    result = {"dataset": ds.key, "qi_set": set_name, "qi": qi, "sensitive": sens, "kind": kind}
    result["pycanon"] = run_pycanon(work, qi, sens)
    result["independent"] = independent(df, qi, sens, numeric)
    if naive:
        nan = df[qi + [sens]].replace(C.MISSING_SENTINEL, np.nan)
        if numeric:
            nan[sens] = pd.to_numeric(nan[sens])
        result["naive"] = run_pycanon(nan, qi, sens)
        result["naive"]["rows_with_missing_qi"] = int(nan[qi].isna().any(axis=1).sum())
        result["naive"]["rows_with_missing_sensitive"] = int(nan[sens].isna().sum())
    hu = C.run_howunique(binary, ds, qi, [sens])
    s = hu["sensitive"][0]
    result["howunique"] = {"rows": hu["rows"], "min_k": hu["headline"]["min_k"], **s,
                           "notes": hu.get("notes")}
    result["seconds"] = round(time.time() - t0, 1)
    return result


def to_records(res: dict) -> list:
    rows = []
    hu, pc, ind = res["howunique"], res["pycanon"], res["independent"]
    base = dict(dataset=res["dataset"], qi_set=res["qi_set"], qi=res["qi"], sensitive=res["sensitive"])

    def rec(metric, a, b, impl, note=None):
        return C.record(rows, metric=metric, howunique=a, reference=b, reference_impl=impl,
                        note=note, **base)

    def err(key):
        return pc.get(key + "_error")

    # --- against pyCANON
    rec("k", hu["min_k"], pc["k"], PYCANON, err("k"))
    rec("distinct_l", hu["distinct_l"], pc["distinct_l"], PYCANON, err("distinct_l"))
    rec("entropy_l", hu["entropy_l"], pc["entropy_l"], PYCANON,
        err("entropy_l") or "as reported: howunique gives exp(min entropy) as a float, "
                            "pyCANON truncates it to an integer")
    rec("entropy_l_floor", int(math.floor(hu["entropy_l"])), pc["entropy_l"], PYCANON,
        "floor(howunique) against pyCANON's truncated integer")
    rec("t", hu["t_max"], pc["t"], PYCANON, err("t"))
    rec("t_distance", hu["distance"], pc["t_path"], PYCANON,
        "ground distance each tool used: equal = half the L1 distance, "
        "ordered = ordered-distance EMD")

    # --- against the independent computation
    kind = hu["distance"]
    if kind not in ("equal", "ordered"):
        kind = "equal"
    rec("k", hu["min_k"], ind["min_k"], INDEP)
    rec("values", hu["values"], ind["values"], INDEP)
    rec("distinct_l", hu["distinct_l"], ind["distinct_l"], INDEP)
    rec("entropy_l", hu["entropy_l"], ind["entropy_l"], INDEP, "exp(min natural-log entropy), not truncated")
    rec("t", hu["t_max"], ind[f"t_{kind}_max"], INDEP, f"{kind} distance")
    other = "ordered" if kind == "equal" else "equal"
    rec(f"t_under_{other}_distance", hu["t_max"], ind[f"t_{other}_max"], INDEP,
        "the distance howunique did NOT use; a mismatch is expected and shows the two "
        "distances give different numbers here")
    rec("t_mean", hu["t_mean"], ind[f"t_{kind}_mean_rows"], INDEP, "mean over rows")
    if abs(hu["t_mean"] - ind[f"t_{kind}_mean_rows"]) > C.FLOAT_TOLERANCE:
        rec("t_mean_over_classes", hu["t_mean"], ind[f"t_{kind}_mean_classes"], INDEP, "mean over classes")
    for key in ["homogeneous_classes", "homogeneous_rows", "homogeneous_rows_k2",
                "share_below_l2", "share_below_l3"]:
        if key in hu:
            rec(key, hu[key], ind[key], INDEP)

    # --- pyCANON with NaN for missing values
    if "naive" in res:
        nv = res["naive"]
        note = (f"{nv['rows_with_missing_qi']} rows have a missing quasi-identifier and "
                f"{nv['rows_with_missing_sensitive']} a missing sensitive value")
        for metric, a, key in [("k", hu["min_k"], "k"), ("distinct_l", hu["distinct_l"], "distinct_l"),
                               ("entropy_l_floor", int(math.floor(hu["entropy_l"])), "entropy_l"),
                               ("t", hu["t_max"], "t")]:
            e = nv.get(key + "_error")
            rec(metric, a, nv[key], NAIVE, note + (f"; pyCANON raised {e}" if e else ""))
    return rows


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--bin", default=C.DEFAULT_BIN, help="howunique binary")
    ap.add_argument("--adult", default=C.DEFAULT_ADULT, help="UCI Adult CSV with header")
    ap.add_argument("--arx-adult", default=C.DEFAULT_ARX_ADULT, help="ARX adult.csv (';')")
    ap.add_argument("--out", default=os.path.join(C.DEFAULT_RESULTS, "pycanon.json"))
    ap.add_argument("--sets", default=",".join(DEFAULT_SETS), help="comma-separated QI set names")
    ap.add_argument("--jobs", type=int, default=min(8, os.cpu_count() or 1))
    ap.add_argument("--naive-missing", action="store_true",
                    help="also run pyCANON with missing tokens as NaN (files with missing values)")
    args = ap.parse_args(argv)

    tasks, skipped = [], []
    all_ds = C.datasets(args.adult, args.arx_adult)
    for ds in all_ds:
        if not os.path.exists(ds.path):
            skipped.append({"dataset": ds.key, "skipped": f"file not found: {ds.path}"})
            continue
        df = frame(ds)
        has_missing = bool((df == C.MISSING_SENTINEL).any().any())
        for name in args.sets.split(","):
            qi_all = [ds.col(c) for c in C.QI_SETS[name]]
            absent = [c for c in qi_all if c not in df.columns]
            if absent:
                skipped.append({"dataset": ds.key, "qi_set": name, "skipped": f"no column(s) {absent}"})
                continue
            for canonical, kind in C.SENSITIVE.items():
                sens = ds.col(canonical)
                if sens not in df.columns:
                    skipped.append({"dataset": ds.key, "qi_set": name, "sensitive": sens,
                                    "skipped": "no such column"})
                    continue
                qi = [c for c in qi_all if c != sens]
                if not qi:
                    skipped.append({"dataset": ds.key, "qi_set": name, "sensitive": sens,
                                    "skipped": "sensitive column is the only quasi-identifier"})
                    continue
                tasks.append((ds, name, qi, sens, kind, args.naive_missing and has_missing, args.bin))

    results = []
    print(f"{len(tasks)} runs on {args.jobs} workers", file=sys.stderr, flush=True)
    with concurrent.futures.ProcessPoolExecutor(max_workers=args.jobs) as pool:
        for i, res in enumerate(pool.map(one_task, tasks), 1):
            print(f"[{i}/{len(tasks)}] {res['dataset']} {res['qi_set']} sensitive={res['sensitive']} "
                  f"{res['seconds']}s", file=sys.stderr, flush=True)
            results.append(res)

    rows = [r for res in results for r in to_records(res)]
    cols = ["dataset", "qi_set", "sensitive", "metric", "howunique", "reference", "abs_diff", "match"]
    for impl in [PYCANON, INDEP, NAIVE]:
        part = [r for r in rows if r["reference_impl"] == impl]
        if part:
            print(f"\n== howunique against {impl} ==")
            C.print_table(part, cols)
    summary = {}
    for r in rows:
        s = summary.setdefault(r["reference_impl"], {}).setdefault(r["metric"], {"match": 0, "differ": 0})
        s["match" if r["match"] else "differ"] += 1
    print("\nmatches / differences by reference and metric:")
    for impl, metrics in summary.items():
        for metric, s in metrics.items():
            print(f"  {impl:32s} {metric:28s} {s['match']:3d} match  {s['differ']:3d} differ")
    for s in skipped:
        print("skipped:", s)

    out = {
        "generated": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
        "versions": {
            "howunique": C.howunique_version(args.bin),
            "pycanon": importlib.metadata.version("pycanon"),
            "pandas": pd.__version__, "numpy": np.__version__,
            "python": platform.python_version(),
        },
        "inputs": {d.key: os.path.basename(d.path) for d in all_ds},
        "tolerance": {"integers": 0, "floats": C.FLOAT_TOLERANCE},
        "preparation": "cells trimmed, read as strings, each missing token replaced by one "
                       "ordinary value; numeric sensitive columns converted to numbers; a "
                       "sensitive column is removed from the quasi-identifiers for its run",
        "summary": summary,
        "skipped": skipped,
        "comparisons": rows,
        "raw": [{k: v for k, v in res.items()} for res in results],
    }
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "w") as f:
        json.dump(out, f, indent=1)
        f.write("\n")
    print("wrote", args.out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
