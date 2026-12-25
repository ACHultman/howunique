# howunique

[![CI](https://github.com/ACHultman/howunique/actions/workflows/ci.yml/badge.svg)](https://github.com/ACHultman/howunique/actions/workflows/ci.yml)

How identifying is this dataset, before I share it?

`howunique` reads a CSV or Parquet file and tells you what share of its rows are one of a kind, which columns
do the damage, what the picture looks like in the population the file was drawn from, and what it would cost to
fix. It runs locally and sends nothing anywhere. It is a Rust command-line tool, an MCP server, and a
[page you can try in a browser](https://achultman.github.io/howunique/) without your file leaving the tab.

```sh
cargo install --git https://github.com/ACHultman/howunique howunique
howunique audit adult.csv --qi age,sex,race,marital_status,education,native_country,workclass,occupation --sensitive income
```

That is the [UCI Adult](https://archive.ics.uci.edu/dataset/2/adult) census extract, 32,561 rows. The output,
with the per-column table cut:

```text
howunique 0.1.1  adult.csv  32,561 rows, 15 columns

  47.5% of rows are unique  (15,480 of 32,561)
  on 8 quasi-identifier columns: age, workclass, education, marital_status, occupation, race, sex, native_country
  k = 1. 73.4% of rows are in groups smaller than 5. The median row shares its combination with 1 other.

  That is the population figure only if this file is everyone. If it is a sample, estimated population uniqueness is:
    50.0% sample    39.6%  (Zayatz)
    10.0% sample    25.1%  (Pitman model)
    1.00% sample    13.0%  (Pitman model)
  Pass --sampling-fraction or --population to state which.

GROUP SIZES ON THE QUASI-IDENTIFIERS
       1  ##############................    47.5%  15,480 rows in 15,480 groups
       2  ####..........................    13.3%  4,346 rows in 2,173 groups
     3-4  ####..........................    12.5%  4,079 rows in 1,227 groups
     5-9  ####..........................    12.0%  3,914 rows in 618 groups
   10-19  ###...........................    9.78%  3,184 rows in 248 groups
   20-49  #.............................    4.78%  1,558 rows in 59 groups

SENSITIVE COLUMN: income
  l-diversity: distinct l = 1, entropy l = 1.00. 78.7% of rows sit in a group where everyone has the same value (10,141 of them in groups of two or more).
  t-closeness: t = 0.759 (largest group distance), 0.317 on average, equal ground distance.
```

Nearly half the rows are unique on eight ordinary demographic columns. Then ask what it takes to fix:

```text
$ howunique fix adult.csv --qi age,sex,race,marital_status,education,native_country -k 5

Now: k = 1, 17.2% of rows unique, 31.1% in groups smaller than 5.

CHEAPEST PLAN FOUND (proven cheapest in the lattice)
  age            bins of width 10                                     loss 0.123
  education      drop the column                                      loss 1.000
  race           merge values with fewer than 1000 rows into "Other"  loss 0.004
  native_country merge values with fewer than 1000 rows into "Other"  loss 0.084
  then suppress 564 rows (1.73%) still in groups smaller than 5
  Result: k = 5. Information loss 0.216 on a 0 to 1 scale (generalisation 0.202).
  Searched 1,777 of 4,536 lattice nodes.
```

Add `--write out.csv` and it produces the file. Auditing that file gives k = 5 and exit code 0 under
`--min-k 5`; the original gives exit code 1.

What it found on Adult and on the City of Vancouver's 3-1-1 service requests (1.36 million rows, where one
timestamp column makes 83% of rows unique) is in [docs/findings.md](docs/findings.md).

## Commands

| Command | What it does |
|---|---|
| `audit FILE` | The report above. `--format json`, `--html report.html`, and policy flags that set the exit code. |
| `fix FILE` | Measures every generalisation on its own, then searches for the cheapest combination that reaches `-k`. `--write` produces the transformed file. |
| `link FILE --aux OTHER --on cols` | Counts how many rows match exactly one record of a file an attacker might hold. Produces counts, never joined rows. |
| `cells TABLE --count col` | Checks a table of counts for small cells, suppressed cells that can be recomputed from totals, and, with `--compare`, differencing against a second table. |
| `release FILE --by cols --epsilon e` | Releases counts with differential privacy. Discrete Laplace noise, exact sampling, a ledger that refuses to overspend. |
| `mcp --allow DIR` | An MCP server on stdio. Read-only. Returns statistics and column names, never cell values. |
| `synth` | Synthetic demo data. |

Input is CSV or TSV (delimiter sniffed, or `--delimiter`), Parquet, or CSV on stdin as `-`.

### As a CI gate

```sh
howunique audit export.csv --qi age,postcode,sex --sensitive diagnosis \
  --min-k 5 --max-population-unique 0.01 --no-direct-identifiers --min-l 2
```

Exit code 0 if every threshold holds, 1 if one is violated, 2 for bad usage or unreadable input. The violated
thresholds are listed at the end of the report and in the JSON under `policy`.

## What each number means, and what it does not

**Unique rows.** A row is unique if no other row has the same values on the quasi-identifier columns.
Quasi-identifiers are the columns someone else could already know about a person: age, postcode, job. If you do
not say which columns those are, I assume all of them except the ones you mark sensitive and the ones that
identify a row on their own. That is the cautious reading and it usually produces an alarming number. Narrowing
the list is a claim about what an attacker knows. Make it deliberately.

**k.** The size of the smallest group of rows sharing quasi-identifier values. k = 1 means at least one row is
unique. The report also gives the share of rows in groups below 2, 3, 5, 10 and 20, which says more than the
minimum does. *k-anonymity is not a privacy guarantee.* It is a property of one table and one choice of
columns. It bounds one attack: matching on exactly those columns. It says nothing about a second release, an
attacker who knows one more column, or what the values inside a group reveal.

**l-diversity and t-closeness.** For each sensitive column: how many distinct values the least diverse group
has (distinct l), the same idea weighted by frequency (entropy l), and how far a group's distribution of the
sensitive value can be from the table's (t). A group of twenty people who all have the same diagnosis is
20-anonymous and discloses the diagnosis of all twenty. That is the row "sit in a group where everyone has the
same value".

**Population uniqueness.** A row that is unique in your file may not be unique in the world. If the file is a
1% sample, most of its unique rows have lookalikes among the other 99%. Population uniqueness is the estimated
share of people in the *population* who are unique on these columns, and it is the number that matters when
the attacker does not know who is in the file. It is an extrapolation by a statistical model from the pattern
of group sizes in the sample. It can be badly wrong, in ways I have measured: see
[validation](#validation). When the two estimators disagree the report says so.

**Skinner-Elliot match probability.** If someone links a population register to the unique rows of your file
and gets a unique match, the probability that the match is the right person.

**Smallest identifying sets.** The search reports the smallest combinations of columns that make at least a
threshold share of rows unique (default half). These are the columns to generalise or drop first.

**Differential privacy.** `release` gives a mathematical guarantee: the released counts would have had nearly
the same distribution had any one person been left out, where "nearly" is the epsilon you chose. *That
guarantee covers the released table and nothing else.* It does not make the input file safe. It does not cover
a second table from the same data unless that release is charged to the same ledger. It holds only if the
contribution bound you state is true.

The [explainer](docs/explainer.md) works through population uniqueness and differencing attacks with numbers.

## Estimators and methods

| What | Method | Source |
|---|---|---|
| Population uniques, small sampling fractions | Pitman sampling model, maximum likelihood on the group-size counts, exact expectation of population uniques | Hoshino (2001) |
| Population uniques, larger fractions | Zayatz's estimator (hypergeometric) | Zayatz (1991) |
| Which of the two | Sampling fraction at most 0.1: Pitman if the fit converges, otherwise Zayatz. Above 0.1: Zayatz | Dankar et al. (2012), as ARX applies it, without their SNB branch |
| Match probability | theta = pi n1 / (pi n1 + 2 (1 - pi) n2), with its variance | Skinner and Elliot (2002) |
| l-diversity | Distinct and entropy | Machanavajjhala et al. (2007) |
| t-closeness | Ordered-distance EMD for numbers and dates, equal distance (total variation) otherwise | Li, Li and Venkatasubramanian (2007) |
| Quasi-identifier search | Levelwise over the subset lattice. Supersets of a result are pruned; a set is skipped when its parent's group count times the new column's cardinality cannot reach the threshold; above 2^20 rows a random sample screens candidates first | Motwani and Xu (2007) for the framing |
| Remediation | Full-domain generalisation lattice, uniform-cost branch and bound, loss = normalised certainty penalty plus suppressed share | Samarati (2001); Xu et al. (2006) |
| DP noise | Discrete Laplace (two-sided geometric), sampled exactly with integer arithmetic | Ghosh, Roughgarden and Sundararajan (2009); Canonne, Kamath and Steinke (2020), Algorithms 1 and 2 |
| DP accounting | Basic sequential composition | Dwork and Roth (2014), Theorem 3.16 |

**Exact or sketched.** Group counts in the final report are exact. Columns with up to 2^22 distinct values are
dictionary encoded; combinations whose key space fits 64 bits are grouped on exact keys. Wider combinations are
grouped on 64-bit hashes and the report prints a bound on the collision probability (2.9e-11 for all 14
columns of Adult). The sample screen in the search only ever *skips* a candidate, on a one-sided test three
standard errors below the threshold; every set it reports was counted on the full table. The report says how
many sets were counted, pruned and screened.

**Why no SNB estimator.** ARX and Dankar et al. also use the shifted negative binomial model of Chen and
Keller-McNulty (1998). When I checked ARX's implementation against the paper I found it departs from the
paper's equations in two places, so the published reference numbers and the published formula disagree and I
had nothing sound to validate against. I left it out rather than ship an estimator I could not check.

**Differential privacy details.** Floating-point Laplace samplers leak through the gaps between representable
numbers (Mironov 2012). The sampler here never touches a float: epsilon is parsed as an exact fraction, and
noise is built from uniform integers by rejection, using the operating system's generator. Sensitivity is the
number of rows one person may contribute (`--max-contribution`, enforced per contributor when you give
`--user`). When the set of cells is not public knowledge, releasing only the non-empty ones would leak who is
present, so `--delta` adds a threshold below which noisy counts are withheld, and the guarantee becomes
(epsilon, delta). The threshold formula for the discrete mechanism is my own derivation by a union bound, in
the code with its proof sketch; the continuous analogue is in Korolova et al. (2009) and Wilson et al. (2020).
The sampler is not constant time. [docs/threat-model.md](docs/threat-model.md) says why that matters and when.

## Validation

Every statistic is checked against something independent. Scripts and raw results are in
[validation/](validation/); the full write-up is [docs/validation.md](docs/validation.md).

| What | Reference | Result |
|---|---|---|
| Group counts, k, shares below k, mean risk (34 metrics, 13 runs on two Adult files) | pandas | 442 of 442 identical to the last bit |
| k, distinct l, t-closeness (39 runs) | pyCANON 1.3.7 | All agree; t to 6e-16 |
| Entropy l | pyCANON 1.3.7 | pyCANON truncates to an integer. `floor` of mine equals theirs in 39 of 39; an independent numpy computation matches mine to 5e-14 |
| Sample uniqueness, average risk | ARX's own test constants | Identical to 16 digits |
| Zayatz estimate | ARX test constants | Agree to 7e-12 |
| Pitman estimate (asymptotic form) | ARX test constants | Agree to 2e-8 |
| Pitman expected uniques | Hoshino (2001), Tables 3 to 6 | Seven cases within 1e-5 |
| Zayatz worked example | Zayatz (1991) | Reproduced |
| DP noise through the CLI, 400,000 draws, six settings | Exact discrete Laplace pmf, chi-square | p from 0.13 to 0.81; means within two standard errors |
| Lattice search, group maths, remediation search, linkage | Brute force, by property tests | Pass |

Then the part that is not flattering. I took files as whole populations, drew random samples, and compared the
estimated population uniqueness with the truth:

| Population | Truth | 1% sample | 5% | 10% | 20% | 50% |
|---|---|---|---|---|---|---|
| Adult, 8 columns | 47.5% | 68.3% | 48.0% | 47.4% | 55.3% | 48.7% |
| Adult, 6 columns | 31.2% | 58.7% | 31.1% | 30.4% | 38.9% | 32.0% |
| Adult, 4 columns | 1.73% | 2.53% | 2.55% | 2.59% | 2.19% | 1.79% |
| Synthetic, age + sex + postcode | 58.1% | 75.1% | 73.8% | 71.2% | 76.1% | 63.4% |
| Synthetic, birth date + sex | 1.65% | 82.1% | 35.2% | 16.8% | 4.71% | 1.38% |

On real census data at 5% and 10% the Pitman model lands within a point or two. A 1% sample of 32,561 is 326
rows, which is too few. The published selection rule switches to Zayatz above 10%, and Zayatz overestimates
until the sample is large. On synthetic data whose group sizes do not follow the model's shape, both are
far off, and the last row is the warning: a population that is 1.65% unique estimated at 82% from a 1% sample.
The errors are mostly on the cautious side, but not always. Read the estimate as an order of magnitude, look at
both estimators, and prefer real knowledge of the population when you have it.

## Performance

Synthetic patient records, nine columns, about 100 bytes a row. Apple M5 Pro, 18 cores, 48 GB. Wall time and
peak resident memory from `/usr/bin/time -l`, one run each.

| Rows | File | Full audit (search over 6 columns) | Three named columns, no search |
|---|---|---|---|
| 10,000 | 1 MB | 0.01 s, 17 MB | 0.01 s, 17 MB |
| 100,000 | 10 MB | 0.05 s, 46 MB | 0.05 s, 37 MB |
| 1,000,000 | 100 MB | 0.60 s, 270 MB | 0.54 s, 171 MB |
| 10,000,000 | 1.0 GB | 5.6 s, 1.1 GB | 4.7 s, 0.9 GB |
| 50,000,000 | 5.0 GB | 25.9 s, 2.7 GB | 14.8 s, 2.5 GB |

The same 10 million rows as zstd Parquet (332 MB): 7.0 s, 1.1 GB. `fix` on 10 million rows with four columns:
8.4 s with `--max-evals 400`.

The approach: one streaming pass, each column dictionary-encoded into 1, 2 or 4 byte codes as it arrives. A
column that passes 2^22 distinct values (an ID, a timestamp) stops growing a dictionary and switches to 8 bytes
a row. So memory is linear in rows, between 1 and 8 bytes per cell plus dictionaries, and does not depend on
how wide the text is. That is bounded by the row count, not constant: 50 million rows of nine columns need
2.7 GB, and a billion rows will not fit on a laptop. CSV parsing is single-threaded and is the bottleneck;
encoding, grouping and the search use all cores.

## MCP server

```sh
howunique mcp --allow /path/to/data
```

```json
{ "mcpServers": { "howunique": { "command": "howunique", "args": ["mcp", "--allow", "/path/to/data"] } } }
```

Five read-only tools: `list_allowed_directories`, `audit_dataset`, `suggest_remediation`,
`estimate_linkage_risk`, `check_count_table`. It speaks protocol revisions 2025-11-25 (and earlier, with the
handshake) and 2026-07-28 (stateless), hand-written on `serde_json` with no async runtime.
[mcp-pedant](https://github.com/ACHultman/mcp-pedant) v0.3.0 scores it 100/100 with no findings at any level,
in both protocol eras; CI runs that check.

The point of the server is that a model can assess a file without reading it. Results carry column names,
counts and statistics. They never carry a cell value. Paths are resolved and must land inside an allowed
directory. It cannot write, and it does not expose `release`, because spending privacy budget is a decision for
a person. What still leaks through column names and small counts is written down in [docs/mcp.md](docs/mcp.md).

## Browser demo

<https://achultman.github.io/howunique/> runs the same core compiled to WebAssembly. Drop a CSV and get the
report. The page is a single HTML file whose Content Security Policy is `default-src 'none'` with no
`connect-src` and no URL sources at all: only the inlined script and stylesheet may run, pinned by hash. A
Playwright test records every request at the browser and at the server and fails if one appears after the
document loads. It works with the network off, and from a saved copy.

## Prior art

Good tools exist. None of them is this shape.

- **[ARX](https://arx.deidentifier.org/)** (Java) is the most complete: the same population models, a much
  richer anonymisation engine, DP. It is a desktop application and a Java library. I found no command line and no
  CI gate.
- **[sdcMicro](https://cran.r-project.org/package=sdcMicro)** (R) is the statistical-agency standard for
  disclosure control. No DP. Needs R.
- **[pyCANON](https://github.com/IFCA-Advanced-Computing/pycanon)** (Python) measures k, l and t and several
  variants I do not. Sample measures only, no population estimate, no gate.
- **[Presidio](https://github.com/microsoft/presidio)** finds personal data in free text. It does not measure
  how identifying a table is.
- **[OpenDP](https://opendp.org/)**, Tumult Analytics and Google's DP libraries are differential privacy
  frameworks, far broader than my one mechanism. They do not audit microdata.
- **Triplex**, **SKALD** and **deidproof** are the nearest in form. Triplex is a Rust binary with a `risk`
  command for sample k, l and t; SKALD is a Rust k-anonymiser; deidproof is a Python CLI that gates CI on
  sample k and l. None estimates population uniqueness or checks count tables.
- **Amnesia** and **mu-ARGUS** are anonymisation tools with graphical front ends. I have not verified their
  current feature sets, so I make no claim about them beyond that.

What I could not find in one place: population uniqueness, measured remediation, count-table checks and a DP
release in a single fast binary that exits non-zero, plus a way for an AI model to ask the question without
seeing the data. That is the gap this fills. If you need a full anonymisation workbench, use ARX. If you need
DP for anything beyond counts, use OpenDP. [docs/prior-art.md](docs/prior-art.md) has the detail.

## Limits

- **Identifier detection is pattern matching.** It catches emails, phone numbers, UUIDs, SIN, SSN, NINO, card
  numbers, IBANs, IP and MAC addresses, coordinates, timestamps to the second, free text and near-unique
  columns. It catches accidents, not disguise.
- **Quasi-identifiers are your call.** The tool cannot know what an attacker knows.
- **The population estimate is a model.** See the table above.
- **Sampling is assumed simple and random.** A file of everyone who visited one clinic is not a random sample
  of a city.
- **One row per person is assumed** by the k-anonymity arithmetic. With several rows per person, k overstates
  protection. `release --user` handles this for counts; `audit` does not.
- **Generalisation is per column and global.** No local recoding, no microaggregation, no custom hierarchies
  yet. ARX does all three.
- **Recursive (c, l)-diversity and hierarchical t-closeness** are not implemented.
- **Differencing checks compare two tables.** Attacks across many tables are not searched for.
- **DP covers counts.** No sums, means or quantiles. Composition is basic and sequential: correct, and looser
  than advanced accounting.
- **Linkage is an exact join.** Numbers and dates are normalised; text is compared as written.
- **Parquet nested types** are rendered to text, which works and is not elegant.

## Building and testing

Rust 1.88 or later. `#![forbid(unsafe_code)]` across the workspace. Clippy pedantic is clean; the lints
I allow, and why, are listed in `Cargo.toml`.

```sh
cargo test --workspace --release      # unit, property and published-number tests
cargo clippy --workspace --all-targets
cargo deny check && cargo audit
./web/build.sh && (cd web && npm ci && npx playwright test)
```

Fuzzing is in [fuzz/](fuzz/README.md): five targets, 13.7 million executions in the last run, no crashes. It
did find that `12:00:60` was accepted as a time, which is now limited to the leap-second position.
`cargo audit` reports no vulnerabilities and one warning: `chrono`, which arrives through the Parquet reader,
is flagged unmaintained.

Prebuilt binaries are on the [releases page](https://github.com/ACHultman/howunique/releases).

## References

- Canonne, Kamath, Steinke (2020). The Discrete Gaussian for Differential Privacy. NeurIPS. arXiv:2004.00010.
- Chen, Keller-McNulty (1998). Estimation of identification disclosure risk in microdata. J. Official Statistics 14(1).
- Dankar, El Emam, Neisa, Roffey (2012). Estimating the re-identification risk of clinical data sets. BMC Med. Inform. Decis. Mak. 12:66.
- Dwork, Roth (2014). The Algorithmic Foundations of Differential Privacy.
- Ghosh, Roughgarden, Sundararajan (2009). Universally utility-maximizing privacy mechanisms. STOC.
- Hoshino (2001). Applying Pitman's sampling formula to microdata disclosure risk assessment. J. Official Statistics 17(4):499-520.
- Jin, McMurtry, Rubinstein, Ohrimenko (2022). Are we there yet? Timing and floating-point attacks on differential privacy systems. IEEE S&P.
- Korolova, Kenthapadi, Mishra, Ntoulas (2009). Releasing search queries and clicks privately. WWW.
- Li, Li, Venkatasubramanian (2007). t-Closeness: privacy beyond k-anonymity and l-diversity. ICDE.
- Machanavajjhala, Kifer, Gehrke, Venkitasubramaniam (2007). l-Diversity: privacy beyond k-anonymity. ACM TKDD 1(1).
- Mironov (2012). On significance of the least significant bits for differential privacy. CCS.
- Motwani, Xu (2007). Efficient algorithms for masking and finding quasi-identifiers. VLDB.
- Samarati (2001). Protecting respondents' identities in microdata release. IEEE TKDE 13(6).
- Skinner, Elliot (2002). A measure of disclosure risk for microdata. JRSS B 64(4):855-867.
- Sweeney (2002). k-Anonymity: a model for protecting privacy. IJUFKS 10(5).
- Wilson, Zhang, Lam, Desfontaines, Simmons-Marengo, Gipson (2020). Differentially private SQL with bounded user contribution. PoPETs.
- Xu, Wang, Pei, Wang, Shi, Fu (2006). Utility-based anonymization using local recoding. KDD.
- Zayatz (1991). Estimation of the percent of unique population elements on a microdata file using the sample. US Census Bureau SRD RR-91/08.

## Licence

MIT or Apache-2.0, at your option. Copyright Adam Hultman.
