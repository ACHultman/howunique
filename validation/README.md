# Validation scripts

Each script compares `howunique` with something independent and writes its comparison to `results/`. The
write-up is [docs/validation.md](../docs/validation.md).

| Script | Compares with | Needs |
|---|---|---|
| `pandas_reference.py` | A pandas `groupby` recomputation of every counting statistic, and ARX's published test constants (`arx_expected.json`) | pandas |
| `pycanon_compare.py` | pyCANON for k, l and t, plus an independent numpy computation | `requirements.txt` |
| `population_sim.py` | Known truth: a file taken as the population, sampled repeatedly | Python standard library |
| `dp_noise.py` | The exact discrete Laplace distribution, by chi-square | Python standard library |

## Data

No data is kept in this repository. Put the files in `validation/data/` (ignored by git) or point at them with
`ADULT_CSV` and `ARX_ADULT_CSV`:

- `data/adult.csv`: `adult.data` from <https://archive.ics.uci.edu/dataset/2/adult> with this header line
  added: `age,workclass,fnlwgt,education,education_num,marital_status,occupation,relationship,race,sex,capital_gain,capital_loss,hours_per_week,native_country,income`
- `data/arx_adult.csv`: `data/adult.csv` from the [ARX repository](https://github.com/arx-deidentifier/arx),
  semicolon-delimited, 30,162 rows.

## Running

```sh
cargo build --release -p howunique
python3 -m venv .venv && .venv/bin/pip install -r validation/requirements.txt
export HOWUNIQUE_BIN=$PWD/target/release/howunique
.venv/bin/python validation/pandas_reference.py
.venv/bin/python validation/pycanon_compare.py --naive-missing      # about five minutes
python3 validation/dp_noise.py --howunique $HOWUNIQUE_BIN --out validation/results/dp_noise.json
python3 validation/population_sim.py --howunique $HOWUNIQUE_BIN --population validation/data/adult.csv \
  --qi age,sex,race,marital_status,education,native_country,workclass,occupation \
  --qi age,education,occupation,relationship,sex,native_country \
  --qi age,sex,race,marital_status \
  --out validation/results/population_adult.json
```

The synthetic population for `population_synthetic.json` is
`howunique synth --kind patients --rows 500000 --population 500000 --seed 11`, with
`--qi age,sex,postcode --qi sex,postcode,occupation --qi birth_date,sex --repeats 10`.
