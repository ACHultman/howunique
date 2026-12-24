# Validation

A privacy tool that reports a wrong number is worse than no tool. This page lists every statistic, what it was
checked against, and how close it came. It also lists where the estimators are wrong, because they are.

Everything here can be rerun. Scripts are in [`validation/`](../validation/), raw results in
[`validation/results/`](../validation/results/), and the published-number tests run with `cargo test`.

Versions: howunique 0.1.0, pyCANON 1.3.7, pandas 2.3.3, numpy 2.2.6, ARX test constants from
`TestRiskMetrics.java`. Data: UCI Adult (`adult.data`, 32,561 rows) and ARX's cleaned Adult (30,162 rows).

## 1. Counting: groups, k, shares, risk

`validation/pandas_reference.py` recomputes with a pandas `groupby` and nothing from this project: number of
groups, unique rows, minimum group size, rows and share in groups smaller than 2, 3, 5, 10 and 20, mean of
1/group-size over rows, median group size over rows, and the eight histogram buckets.

Seven column sets on UCI Adult and six on ARX Adult, from one column to nine, including a set with missing
values. **442 comparisons, 442 identical, floats bit for bit.**

Inside the test suite, property tests compare the grouping code with a naive hash map over random tables, for
both dictionary and wide storage, and check that adding a column never merges groups.

## 2. l-diversity and t-closeness

`validation/pycanon_compare.py` runs pyCANON and this tool on 39 combinations of quasi-identifier set and
sensitive column (income and occupation as categories; age and hours per week as numbers, which exercises the
ordered distance).

| Metric | Agree | Differ |
|---|---|---|
| k | 39 | 0 |
| Distinct l | 39 | 0 |
| t-closeness (largest difference 5.6e-16) | 39 | 0 |
| Entropy l, as each tool reports it | 23 | 16 |

The 16 differences are one cause. pyCANON reports `int(exp(H))`, truncating to a whole number; I report
`exp(H)`. Taking the floor of mine gives theirs in all 39. To decide which was right for the untruncated value
the script computes it a third way, in numpy from a contingency table, and that agrees with mine to 5e-14.

Two definitional points that matter if you compare tools yourself:

- **t-closeness distance.** Both tools use the ordered-distance EMD of Li et al. on *ranks* for numeric
  columns and total variation for categories. pyCANON picks by the pandas dtype, so a numeric column loaded as
  strings silently gets the other distance. I pick by inferred type and print which was used.
- **Missing values.** I treat missing as a value of its own, in quasi-identifiers and in sensitive columns.
  pyCANON groups with pandas' default, which drops rows with a missing key: 2,399 rows of Adult vanish from
  its measures on one column set. For the comparison the missing marker was kept as an ordinary string in
  both.

The t-closeness code is also tested against the worked example in the paper (0.375 and 0.167).

## 3. Population uniqueness against published numbers

`cargo test --test published` checks:

| Source | What | Result |
|---|---|---|
| Hoshino (2001), Tables 3 to 6 | Expected population uniques under the Pitman model, seven parameter settings | Within 1e-5 relative |
| Zayatz (1991), worked example | Probability a sample unique is population unique, and the estimate | 0.73328 and 24,507.6, as printed |
| ARX `TestRiskMetrics`, Adult, 9 columns | Average risk 0.6465751607983555 | Identical |
| | Sample uniqueness 0.5142895033485844 | Identical |
| | Zayatz at sampling fraction 0.1 and 0.2 | Differ by 7e-12 and 5e-12 |
| | Pitman at 0.01 and 0.1 (asymptotic form, as ARX computes it) | Differ by 2e-8 |
| Skinner and Elliot (2002) | theta and its variance from the closed forms | Reproduced |

One difference from ARX is deliberate. ARX uses an asymptotic approximation to the Pitman expectation. I
report the exact expression (a ratio of gamma functions) as the headline and keep the asymptotic value in the
JSON for comparison. They differ by 8e-4 at a sampling fraction of 0.1 on Adult and by less at smaller
fractions.

## 4. Population uniqueness against known truth

Agreeing with another implementation shows the formula is coded correctly. It does not show the formula is
right about your data. So: take a file as the whole population, count its unique rows, draw simple random
samples, give the tool only the sample and the fraction, and compare. `validation/population_sim.py`.

Mean over repeated samples (20 for Adult, 10 for synthetic), with the range in brackets. "Chosen" is what the
decision rule picked and what the tool reports as the headline.

**UCI Adult as the population (32,561 rows)**

| Columns | Truth | Fraction | Chosen | Estimate | Pitman | Zayatz |
|---|---|---|---|---|---|---|
| 8: age, sex, race, marital status, education, country, workclass, occupation | 47.5% | 0.01 | mixed | 68.3% [18.4, 95.2] | 33.6% | 94.0% |
| | | 0.05 | Pitman | 48.0% [37.1, 56.6] | 48.0% | 76.7% |
| | | 0.1 | Pitman | 47.4% [42.5, 52.4] | 47.4% | 64.6% |
| | | 0.2 | Zayatz | 55.3% [54.3, 56.6] | 48.5% | 55.3% |
| | | 0.5 | Zayatz | 48.7% [47.8, 49.4] | 48.0% | 48.7% |
| 6: age, education, occupation, relationship, sex, country | 31.2% | 0.01 | mixed | 58.7% [7.3, 94.0] | 22.2% | 90.3% |
| | | 0.05 | Pitman | 31.1% [26.4, 44.4] | 31.1% | 66.4% |
| | | 0.1 | Pitman | 30.4% [27.1, 36.5] | 30.4% | 50.8% |
| | | 0.2 | Zayatz | 38.9% [37.7, 40.4] | 30.9% | 38.9% |
| | | 0.5 | Zayatz | 32.0% [31.5, 32.6] | 31.1% | 32.0% |
| 4: age, sex, race, marital status | 1.73% | 0.01 | Pitman | 2.53% [0.50, 16.4] | 1.13% | 15.4% |
| | | 0.05 | Pitman | 2.55% [2.17, 3.11] | 2.55% | 3.84% |
| | | 0.1 | Pitman | 2.59% [2.16, 3.06] | 2.59% | 2.99% |
| | | 0.2 | Zayatz | 2.19% [1.88, 2.60] | 2.31% | 2.19% |
| | | 0.5 | Zayatz | 1.79% [1.67, 1.94] | 2.04% | 1.79% |

**Synthetic patients as the population (500,000 rows)**

| Columns | Truth | Fraction | Chosen | Estimate | Pitman | Zayatz |
|---|---|---|---|---|---|---|
| age, sex, postcode | 58.1% | 0.01 | Pitman | 75.1% [44.5, 90.3] | 75.1% | 97.8% |
| | | 0.05 | Pitman | 73.8% [71.3, 77.1] | 73.8% | 90.3% |
| | | 0.1 | Pitman | 71.2% [69.7, 73.1] | 71.2% | 84.5% |
| | | 0.2 | Zayatz | 76.1% [75.7, 76.4] | 66.7% | 76.1% |
| | | 0.5 | Zayatz | 63.4% [63.3, 63.5] | 61.3% | 63.4% |
| sex, postcode, occupation | 31.3% | 0.01 | Pitman | 62.4% [41.2, 73.3] | 62.4% | 92.3% |
| | | 0.05 | Pitman | 54.7% [51.7, 57.6] | 54.7% | 75.5% |
| | | 0.1 | Pitman | 47.4% [46.4, 48.8] | 47.4% | 63.7% |
| | | 0.2 | Zayatz | 50.5% [50.3, 50.8] | 41.5% | 50.5% |
| | | 0.5 | Zayatz | 35.9% [35.7, 36.1] | 35.3% | 35.9% |
| birth date, sex | 1.65% | 0.01 | Zayatz | 82.1% [80.5, 83.9] | 8.90% | 82.1% |
| | | 0.05 | Zayatz | 35.2% [7.94, 38.6] | 7.85% | 38.2% |
| | | 0.1 | Zayatz | 16.8% [16.4, 17.0] | 7.10% | 16.8% |
| | | 0.2 | Zayatz | 4.71% [4.64, 4.77] | 5.98% | 4.71% |
| | | 0.5 | Zayatz | 1.38% [1.34, 1.41] | 4.54% | 1.38% |

What I read from this:

1. **On real census data, Pitman at 5% to 10% is good**: within about a point of the truth on the two wide
   column sets.
2. **Zayatz overestimates at small fractions, heavily.** It assumes the sample's group-size distribution is the
   population's. At 1% it returned 82% for a population that is 1.65% unique.
3. **The published decision rule is not optimal on this data.** It switches to Zayatz above a fraction of 0.1,
   and at 0.2 Pitman was closer in four of six cases. I kept the published rule, because a rule I tuned on two
   datasets would be worse science than one validated on clinical data by its authors, and I print both
   estimates so you can see when they part.
4. **When the Pitman fit fails the fallback is Zayatz**, which is how the worst rows happen. In the birth date
   example the likelihood is maximised at the boundary of the parameter space, the fit is marked as not
   converged, and the rule falls back to Zayatz. The Pitman column there shows the unconverged value. The report names the estimator it used.
5. **Tiny samples are noise.** 1% of Adult is 326 rows; the range runs from 7% to 94%.
6. **Errors are mostly, not always, upward.** Pitman undershoots on Adult at 1% (1.13% against 1.73%) and
   Zayatz undershoots on the last row (1.38% against 1.65%). "Conservative" is not a property you can rely on.
7. **Synthetic data is harder than real data here**, because my generator draws postcodes nearly uniformly
   and real categorical data is heavy-tailed, which is the shape the Pitman family describes.

The practical rule: the estimate is an order of magnitude. If the two estimators agree, believe it somewhat
more. If the decision turns on whether population uniqueness is 2% or 5%, the sample cannot tell you.

Also in the test suite: the exact Pitman expectation against simulation of the Chinese restaurant process;
recovery of parameters by maximum likelihood (checked by likelihood, since theta is weakly identified); and
Skinner-Elliot against simulated truth.

## 5. Search and remediation

Property tests, run on every `cargo test`:

- The lattice search returns the same minimal column sets as brute force over every subset (200 random
  tables), with pruning on.
- The remediation search returns a plan with the same loss as exhaustive search of the whole generalisation
  lattice, and the group sizes after applying the plan and its suppression really are at least k.
- Generalising a column never increases the number of unique rows.
- Linkage counts equal a nested-loop join, across storage modes.

End to end: `fix --write` on Adult to k = 5, then `audit --min-k 5` on the written file, exits 0 with k = 5.

## 6. Differential privacy noise

In the test suite, with a seeded generator: chi-square goodness of fit of the sampler against the exact
probability mass function for seven (epsilon, sensitivity) pairs at 400,000 draws each; mean and variance;
frequencies of the Bernoulli(exp(-x)) subroutine; uniformity of the rejection-sampled integers; and an
empirical check that the probability ratio between neighbouring counts stays within exp(epsilon) over a million
draws.

Through the command line, with the operating system's generator (`validation/dp_noise.py`): a table of 400,000
cells all holding the same count is released, and the noise recovered by subtraction.

| epsilon | Sensitivity | chi-square | Degrees of freedom | p | Mean (standard error) | Variance, observed / exact |
|---|---|---|---|---|---|---|
| 1 | 1 | 17.9 | 20 | 0.60 | -0.0012 (0.0021) | 1.846 / 1.841 |
| 1/2 | 1 | 40.9 | 38 | 0.35 | +0.0005 (0.0044) | 7.813 / 7.835 |
| 1/10 | 1 | 160.0 | 154 | 0.35 | -0.0004 (0.0224) | 199.98 / 199.83 |
| 2 | 1 | 7.7 | 12 | 0.81 | +0.0002 (0.0010) | 0.361 / 0.362 |
| 1 | 3 | 65.8 | 54 | 0.13 | +0.0031 (0.0067) | 17.72 / 17.83 |
| 0.3 | 2 | 119.2 | 108 | 0.22 | +0.0180 (0.0149) | 88.58 / 88.72 |

Nothing rejects. A statistical test can show a sampler is wrong; it cannot show it is right, and it says
nothing about floating-point side channels. The argument for those is structural: the sampler uses integers
only, following Canonne, Kamath and Steinke's Algorithms 1 and 2 line by line. The same algorithms are in
OpenDP (`rust/src/traits/samplers/cks20`). I have not run mine against theirs draw for draw.

## 7. Parsers

Fuzzed with cargo-fuzz: CSV reading through the full audit and both renderers, the number, date and time
parsers and the identifier classifier, the epsilon parser, the count-table checks, and the generalisation and
remediation code. Results and commands are in [`fuzz/README.md`](../fuzz/README.md). Two minutes per target is
a smoke test, not a campaign.

A property test during development found one real bug before any release: the integer -1 in a
high-cardinality column was stored as the same 64-bit pattern as the missing-value marker. Stored values are
now biased so the marker cannot collide.

## 8. What has not been validated

- **sdcMicro.** I had no R. Its individual-risk measures use sampling weights, which I do not support, so the
  comparison would be partial in any case.
- **The discrete thresholding formula** for `release --delta` is my derivation. It is a union bound; the
  argument is in the doc comment of `threshold` in `dp.rs`. I did not find the discrete case written out in a
  paper to check against.
- **The sample screen in the lattice search**, used on tables over 2^20 rows, has one test: with the screen
  forced on, a planted identifying pair is still found and counted exactly. The brute-force comparison runs
  with the screen off. I have not measured the screen's false-skip rate at scale; by construction it skips a
  qualifying set only on a three-sigma sampling event.
- **Parquet** is checked by comparing the audit of a file with the audit of its CSV twin (identical at
  100,000 rows). Nested and exotic column types are untested.
- **Skinner and Elliot's formulas** were taken from the authors' preprint, not the journal's typeset version.
- **Median group size** matched pandas in all cases, but none of the cases distinguishes a lower median from
  an averaged one.
