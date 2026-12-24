"""Shared pieces of the howunique cross-validation scripts.

Nothing in here is specific to one machine: every path is an overridable
default (environment variable or command-line flag), and the only things taken
from the datasets are column names.
"""

from __future__ import annotations

import json
import math
import os
import subprocess
import time
from dataclasses import dataclass, field

import pandas as pd

_SCRATCH = (
    "/private/tmp/claude-501/-Users-adam-dev/"
    "8f9e422c-5f31-47e5-a21b-e9efb95320c7/scratchpad/reid"
)
_HERE = os.path.dirname(os.path.abspath(__file__))

DEFAULT_BIN = os.environ.get(
    "HOWUNIQUE_BIN",
    os.path.join(os.path.dirname(_HERE), "target", "release", "howunique"),
)
DEFAULT_ADULT = os.environ.get("ADULT_CSV", f"{_SCRATCH}/data/adult.csv")
DEFAULT_ARX_ADULT = os.environ.get(
    "ARX_ADULT_CSV", f"{_SCRATCH}/research/data/arx_adult/adult.csv"
)
DEFAULT_RESULTS = os.environ.get("VALIDATION_RESULTS", os.path.join(_HERE, "results"))

# howunique's default missing-value tokens (cells are trimmed first).
MISSING_TOKENS = ["", "NA", "N/A", "n/a", "null", "NULL", "NaN", "nan", "?"]
# What the references put in place of every missing token, so that "missing"
# is one ordinary value, which is how howunique groups it.
MISSING_SENTINEL = "\u2400missing\u2400"

FLOAT_TOLERANCE = 1e-9


@dataclass
class Dataset:
    key: str
    path: str
    delimiter: str
    # canonical column name -> name in this file
    alias: dict = field(default_factory=dict)

    def col(self, canonical: str) -> str:
        return self.alias.get(canonical, canonical)


def datasets(adult: str, arx_adult: str) -> list:
    return [
        Dataset("uci_adult", adult, ","),
        Dataset(
            "arx_adult",
            arx_adult,
            ";",
            {
                "marital_status": "marital-status",
                "native_country": "native-country",
                "income": "salary-class",
            },
        ),
    ]


# Quasi-identifier sets, in canonical (UCI file) column names. A set is skipped
# for a file that lacks one of its columns.
QI_SETS = {
    "qi1_sex": ["sex"],
    "qi2_sex_race": ["sex", "race"],
    "qi3_age_sex_race": ["age", "sex", "race"],
    # Chosen because three of its columns carry missing values in the UCI file.
    "qi4_with_missing": ["workclass", "education", "marital_status", "native_country"],
    # The example in pyCANON's README.
    "qi6_pycanon_readme": [
        "age", "education", "occupation", "relationship", "sex", "native_country",
    ],
    # ARX TestRiskMetrics: every column of ARX's adult.csv that has a hierarchy
    # file is a quasi-identifier. Without the class label ...
    "qi8_arx": [
        "sex", "age", "race", "marital_status", "education", "native_country",
        "workclass", "occupation",
    ],
    # ... and with it, which is what the ARX test actually groups on.
    "qi9_arx_all": [
        "sex", "age", "race", "marital_status", "education", "native_country",
        "workclass", "occupation", "income",
    ],
}

# Sensitive columns (canonical names) and whether the reference should treat
# them as numbers.
SENSITIVE = {
    "income": "categorical",
    "occupation": "categorical",
    "hours_per_week": "numeric",
    "age": "numeric",
}


def load_strings(ds: Dataset) -> pd.DataFrame:
    """Read a file the way howunique sees it: every cell a trimmed string and
    every missing token folded into one value."""
    df = pd.read_csv(
        ds.path, sep=ds.delimiter, dtype=str, keep_default_na=False, na_filter=False,
        encoding="utf-8-sig",
    )
    df.columns = [c.strip() for c in df.columns]
    for c in df.columns:
        df[c] = df[c].str.strip()
    return df.where(~df.isin(MISSING_TOKENS), MISSING_SENTINEL)


def run_howunique(binary, ds: Dataset, qi, sensitive=(), extra=(), retries=3, wait=60):
    """Run `howunique audit` and return the parsed JSON report.

    The binary may be mid-rebuild, so a missing file or a crash is retried
    after a pause before giving up.
    """
    cmd = [binary, "audit", ds.path, "--delimiter", ds.delimiter, "--qi", ",".join(qi),
           "--no-search", "--format", "json"]
    if sensitive:
        cmd += ["--sensitive", ",".join(sensitive)]
    cmd += list(extra)
    last = None
    for attempt in range(retries + 1):
        try:
            p = subprocess.run(cmd, capture_output=True, text=True)
            if p.returncode in (0, 1) and p.stdout.lstrip().startswith("{"):
                return json.loads(p.stdout)
            last = f"exit {p.returncode}: {p.stderr.strip()[:500]}"
        except OSError as e:  # binary missing or not executable right now
            last = repr(e)
        if attempt < retries:
            time.sleep(wait)
    raise RuntimeError(f"howunique failed after {retries + 1} attempts: {last}\n{cmd}")


def howunique_version(binary) -> str:
    try:
        return subprocess.run([binary, "--version"], capture_output=True, text=True).stdout.strip()
    except OSError as e:
        return f"unavailable: {e!r}"


def compare(howunique, reference, tolerance=FLOAT_TOLERANCE):
    """Return (abs_diff, match). Integers must be equal; floats within tolerance."""
    if howunique is None or reference is None:
        return None, False
    if isinstance(howunique, str) or isinstance(reference, str):
        return None, howunique == reference
    diff = abs(float(howunique) - float(reference))
    if isinstance(howunique, int) and isinstance(reference, int):
        return diff, howunique == reference
    if math.isnan(diff):
        return None, False
    return diff, diff <= tolerance


def record(rows, *, dataset, qi_set, qi, metric, howunique, reference, reference_impl,
           sensitive=None, note=None, tolerance=FLOAT_TOLERANCE):
    diff, match = compare(howunique, reference, tolerance)
    row = {
        "dataset": dataset, "qi_set": qi_set, "qi": list(qi), "sensitive": sensitive,
        "metric": metric, "reference_impl": reference_impl,
        "howunique": howunique, "reference": reference, "abs_diff": diff, "match": match,
    }
    if note:
        row["note"] = note
    rows.append(row)
    return row


def fmt(v):
    if v is None:
        return "-"
    if isinstance(v, bool):
        return str(v)
    if isinstance(v, float):
        return f"{v:.12g}"
    return str(v)


def print_table(rows, columns):
    cells = [[fmt(r.get(c)) for c in columns] for r in rows]
    widths = [max(len(c), *(len(x[i]) for x in cells)) if cells else len(c)
              for i, c in enumerate(columns)]
    print("  ".join(c.ljust(w) for c, w in zip(columns, widths)))
    print("  ".join("-" * w for w in widths))
    for x in cells:
        print("  ".join(v.ljust(w) for v, w in zip(x, widths)))
