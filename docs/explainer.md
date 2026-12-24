# Two ideas worth understanding: population uniqueness and differencing

Most of what this tool reports is counting. Two parts are not obvious, and both are places where a careful
person gets the wrong answer by doing the natural thing. This page works through each with numbers you can
reproduce.

## Part 1: unique in the file is not unique in the world

### The question

You hold a file of 3,256 people. On six ordinary columns (age, education, occupation, relationship, sex,
native country), 2,228 of them are the only row with their combination. That is 68.4%.

Is 68.4% the risk?

It depends what the attacker knows.

- If they know their target **is in your file**, then yes. A unique row is that person. This is the
  "prosecutor" attacker, and sample uniqueness is the right number.
- If they only know their target is **somewhere in the population** the file was drawn from, then a unique row
  in the file might be one of several lookalikes in the population. The attacker finds one matching row and
  cannot tell whether it is their target or a stranger who happens to share six attributes. This is the
  "journalist" attacker, and for them the number that matters is how many people are unique in the
  *population*.

The second case is common. A survey, a research extract, a 10% sample of users: the attacker does not know who
was sampled.

### The worked example

I can show the truth here because I built the example backwards. The 3,256 rows are a random 10% sample of the
32,561-row UCI Adult file, which stands in for the population. So the answer is known:

| Quantity | Truth |
|---|---|
| People in the population who are unique on the six columns | 10,154 of 32,561, **31.2%** |
| Rows unique in the sample | 2,228 of 3,256, 68.4% |
| Of those 2,228, how many are also unique in the population | 982, which is 44.1% |

So more than half of the rows that look unique in the sample are not unique at all. They have lookalikes among
the 29,305 people who were not sampled. Sampling makes a file look more identifying than it is, and the
smaller the sample the larger the illusion.

The difficulty is that you normally have only the sample. You cannot count lookalikes you did not collect.

### How an estimator sees what is not there

The sample does carry evidence. Look at how its groups are distributed: 2,228 groups of one, 296 groups of two,
and so on down. A population made of large groups would, when sampled at 10%, throw up few singletons and many
pairs and triples. A population of true singletons would throw up almost nothing but singletons. The ratio of
pairs to singletons tells you which world you are in.

**Skinner and Elliot's measure** uses exactly that ratio and nothing else. If an attacker links a population
register to your sample-unique rows, the probability that a unique match is correct is estimated as

```
theta = pi * n1 / (pi * n1 + 2 * (1 - pi) * n2)
```

where `pi` is the sampling fraction, `n1` the number of sample uniques and `n2` the number of sample pairs.
Here:

```
theta = 0.1 * 2228 / (0.1 * 2228 + 2 * 0.9 * 296) = 222.8 / 755.6 = 0.295
```

The true value, computed from the population, is 0.312. The tool printed 0.295 +/- 0.029. No model of the
population was needed, only the assumption that sampling was random.

**The Pitman model** goes further. It assumes group sizes in the population follow a two-parameter family of
partitions (the same family behind the Chinese restaurant process), fits the two parameters to the whole
pattern of sample group sizes by maximum likelihood, and then computes how many singletons a population of
that shape and size would contain (Hoshino 2001).

**Zayatz's estimator** assumes less. It estimates the chance that a sample-unique row is population-unique by
asking what population group sizes could have produced the observed sample group sizes under hypergeometric
sampling, taking the sample's own distribution as the population's (Zayatz 1991). That last step biases it
upward when the sample is small.

Run it:

```text
$ howunique audit adult_sample10.csv --qi age,education,occupation,relationship,sex,native_country --population 32561

  68.4% of rows are unique  (2,228 of 3,256)
  on 6 quasi-identifier columns: age, education, occupation, relationship, sex, native_country
  k = 1. 97.9% of rows are in groups smaller than 5. The median row shares its combination with 0 others.

  As a 10.00% sample of 32,561 people: an estimated 27.1% of the population is unique on these columns (Pitman model).
  About 39.7% of this file's unique rows are unique in the population too.
  The two estimators: Pitman 27.1%, Zayatz 49.3%. They disagree: read this as a range, not a number.
  A unique match on these columns is the right person with probability 0.295 +/- 0.029 (Skinner-Elliot).
```

| Quantity | Truth | Pitman | Zayatz |
|---|---|---|---|
| Population uniqueness | 31.2% | 27.1% | 49.3% |
| Sample uniques that are population unique | 44.1% | 39.7% | |

Three numbers for the same question: 68.4% if you ignore sampling, 49.3% and 27.1% from two estimators, and a
truth of 31.2%. Pitman is close here. It is not always: on data whose group sizes do not follow its family it
can be off by a large factor in either direction, and [validation.md](validation.md) has cases where it is.

### What to take from it

1. Sample uniqueness is the right number only against an attacker who knows the target is in the file.
2. Against anyone else it overstates the risk, by more the smaller the sampling fraction.
3. The correction is a statistical estimate with real error. The tool prints both estimators and says when
   they disagree. Treat the pair as a range.
4. Do not use a hopeful sampling fraction to make a number look better. If the people in your file are
   distinguishable from the population by being in it (everyone who attended one clinic), the file is the
   population and the first number stands.

## Part 2: two safe tables make an unsafe one

### The setup

This example uses synthetic records shaped like the contribution format planned for a crowd-sourced noise map
of Vancouver ([noise-log](https://github.com/ACHultman/noise-log)): one row per report, with a date, hour, one
of 22 local areas and a category. Generate them with `howunique synth --kind noise --rows 20000 --seed 2`.

The row-level file is not publishable. On four columns it is mostly unique:

```text
$ howunique audit noise.csv --qi date,hour,area,category
  74.9% of rows are unique  (14,972 of 20,000)
  k = 1. 98.1% of rows are in groups smaller than 5.
```

So publish aggregates instead: a count of reports per area and category. The usual rule is a minimum cell
size. Nothing below 5 goes out.

### The attack

Publish the table on 29 April. Publish it again on 30 April with one more day of reports. Each table passes the
rule comfortably; the smallest cell in either is 23.

```text
$ howunique cells to_apr29.csv --count reports --compare to_apr30.csv

176 cells over area, category; count column reports

  0 published cells are below 5 (0 people in them). Smallest non-zero count: 23.
  Suppressed cells: 0. Zero cells: 0.

DIFFERENCING against the second table, on area, category
  76 of 176 shared cells differ by 1 to 4; 46 differ by exactly 1.
  0 small cells appear in only one of the two tables.
```

Subtract one table from the other and you have a third table that nobody approved: reports per area and
category *on 30 April alone*. 76 of its cells are below 5, and 46 are exactly 1. Each of those 46 says that one
person in a named area reported a named kind of noise on a named day. If you know your neighbour files noise
reports, you now know what they reported.

The threshold was applied to each release. The leak is in the difference, which no threshold looked at.

The same thing happens inside a single table. Suppress the small cells but publish the row totals, and each
suppressed cell that is alone in its row is the total minus the rest:

```text
$ howunique cells night_counts.csv --count reports
  Suppressed cells: 56. Zero cells: 1.
  Totals are published along category. 2 suppressed cells can be recomputed exactly by subtraction; 2 of those are below 5.
```

And it happens across overlapping groups: publish "aged 18 and over" and "aged 19 and over" and the difference
is the 18-year-olds.

### Why thresholds cannot fix this

A minimum cell size is a rule about one number at a time. An attacker is free to combine numbers. Every pair
of releases that differ by a few people is a small cell you did not check, and the number of pairs grows with
every table you publish. Statistical agencies handle this with complementary suppression and controlled
rounding, by hand, and with a list of every table already published.

### What does fix it

Make each published count slightly wrong, at random, by an amount calibrated to how much one person can change
it. Then a difference of 1 between two releases is as likely to be noise as a person.

```text
$ howunique release noise.csv --by area,category --epsilon 0.5 --public-domain --ledger ledger.json --budget 1

Released 176 of 176 cells with epsilon = 1/2 differential privacy.
Noise: discrete Laplace with scale 2 (sensitivity 1 divided by epsilon 1/2), standard deviation 2.80; 95% of counts are within +/-6 of the truth.
Ledger ledger.json: spent epsilon 1/2 of 1 over 1 release(s), total delta 0e0; epsilon 1/2 remains.
Assumed, not verified: No person contributes more than 1 row(s). Without --user the tool cannot check or enforce this.
Assumed, not verified: The values of each grouping column are public knowledge. Every combination is released, zeros included.
```

Counts in the hundreds, off by at most 6 nineteen times in twenty. The map looks the same. The difference
between two such releases is noise of standard deviation about 4 around the true difference, so "exactly 1"
stops meaning anything.

Three things in that output deserve attention.

**The ledger.** Noise averages out. Release the same table a hundred times with fresh noise and the mean
converges on the truth. Differential privacy accounts for this honestly: each release spends epsilon, and the
epsilons add. The ledger records what has been spent and refuses the release that would exceed the budget:

```text
$ howunique release noise.csv --by area --epsilon 1/10 --public-domain --ledger ledger.json
howunique: privacy budget exceeded: this release needs epsilon 1/10, 0 remains
```

A daily map is a daily release. Either the budget is split across days, or each day's table covers only that
day's reports so that one report affects one release. Decide that before the first release, not after.

**"No person contributes more than 1 row."** The guarantee is per row unless you say otherwise. Someone who
files forty reports is protected forty times less. Give the tool a contributor column and a cap, and it keeps
at most that many rows per person and scales the noise to match:

```sh
howunique release reports.csv --by area,category --user contributor_id --max-contribution 3 --epsilon 1/2 --public-domain
```

**"The values of each grouping column are public knowledge."** If you release only the cells that have
reports, the *existence* of a cell says someone is in it. With `--public-domain` every combination of area and
category is released, including zeros with noise added, so presence leaks nothing. When the set of possible
cells is not public or is too large to enumerate, use `--delta` instead: noisy counts below a threshold are
withheld, and the guarantee weakens from epsilon to (epsilon, delta).

### What to take from it

1. A minimum cell size protects one table. It does not protect the difference between two.
2. `howunique cells --compare` finds the differences between two tables you already have. It cannot find
   differences against tables you have not shown it.
3. Noise calibrated to one person's contribution is the fix that survives arbitrary combinations. That
   property is what "differential privacy" names.
4. The guarantee is for the released counts. The row-level file is exactly as sensitive as it was.

## References

- Hoshino (2001). Applying Pitman's sampling formula to microdata disclosure risk assessment. J. Official Statistics 17(4).
- Skinner, Elliot (2002). A measure of disclosure risk for microdata. JRSS B 64(4).
- Zayatz (1991). Estimation of the percent of unique population elements on a microdata file using the sample. US Census Bureau.
- Dwork, McSherry, Nissim, Smith (2006). Calibrating noise to sensitivity in private data analysis. TCC.
- Dwork, Roth (2014). The Algorithmic Foundations of Differential Privacy.
