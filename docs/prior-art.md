# Prior art

I looked at what exists before writing this, on 24 December 2026. This is what I found and where `howunique`
differs. Where I could not check something I say so.

## The short version

| Tool | Runs as | Population uniqueness | Finds quasi-identifiers | Measured remediation | CI exit codes | MCP | DP release |
|---|---|---|---|---|---|---|---|
| [ARX](https://arx.deidentifier.org/) 3.9.3 | Java GUI and library | Yes: Pitman, Zayatz, SNB, Dankar rule | Partly | Yes, optimal lattice search | Not found | Not found | Yes, (eps, delta) on microdata |
| [sdcMicro](https://cran.r-project.org/package=sdcMicro) 5.8.2 | R package, Shiny GUI | Yes, weight and model based | Partly (LLM-assisted role classification) | Many methods, user-driven | No | Not found | Not found |
| [pyCANON](https://github.com/IFCA-Advanced-Computing/pycanon) 1.3.7 | Python library and CLI | No | No | No | Not found | Not found | No |
| [Presidio](https://github.com/microsoft/presidio) | Python packages | No | Not applicable: detects direct PII in text | No | Not found | Third-party | No |
| [OpenDP](https://github.com/opendp/opendp) 0.17.0 | Rust library, Python and R bindings | No | No | No | n/a | Not found | Yes |
| [Tumult Analytics](https://github.com/opendp/tumult-analytics) | Python on Spark | No | No | No | n/a | Not found | Yes |
| [Google DP](https://github.com/google/differential-privacy), PipelineDP | Libraries | No | No | No | n/a | Not found | Yes |
| [Anonymeter](https://github.com/statice/anonymeter) | Python library | No: attack-based risk for synthetic data | No | No | Not found | Not found | No |
| [Triplex](https://github.com/triplexanalytics/triplex) | Rust binary | Not found | Not found | Not found | For some commands | Yes, for schema contracts only | For synthetic data only |
| [SKALD](https://github.com/datakaveri/k-anonymisation) | Rust binary | No | No | Yes, OLA lattice search | 0 or 1 | Not found | No |
| deidproof | Python CLI | Not found | No | No | Yes | Unverified | No |
| **howunique** | Rust binary, MCP server, WebAssembly | Yes: Pitman, Zayatz, Dankar rule, Skinner-Elliot | Yes, lattice search | Yes, branch and bound, proven optimal when it finishes | Yes | Yes | Yes, counts only |

"Not found" means I looked in the README and documentation and did not see it. It does not mean it cannot be
done.

## Where the others are better

- **ARX** has local recoding, microaggregation, top and bottom coding, user-defined hierarchies, more privacy
  models (delta-presence among them) and a choice of utility models. If you need to *produce* an anonymised
  dataset to a standard, use ARX.
- **sdcMicro** uses survey weights in its population frequencies, has model-based risk and SUDA2, and a long
  list of utility measures. It is what statistical agencies use.
- **pyCANON** measures models I do not: (alpha, k)-anonymity, recursive (c, l)-diversity, beta-likeness,
  delta-disclosure.
- **OpenDP, Tumult and Google's libraries** are complete differential privacy frameworks: sums, means,
  quantiles, advanced composition, privacy-loss accounting across mechanisms. My `release` does one thing,
  counts with discrete Laplace noise, and uses basic composition.

## What I did not find anywhere

- An MCP server whose job is to audit a table for re-identification risk. I searched GitHub repositories for
  several phrasings. I found DP query gateways, PII redaction servers and runtime guards on query results, but
  no dataset auditor. I did not search MCP registries or package indexes, so one may exist.
- Population-uniqueness estimation outside Java and R.
- Count-table checks (recoverable suppression, differencing) in the same tool as microdata checks.

## What differs in approach

- **One binary, exit codes.** The audit is meant to sit in a pipeline next to the tests.
- **Remediation is measured, not suggested.** Every proposed change comes with the k and unique share that
  result from applying it to your file.
- **The model does not see the data.** The MCP server returns statistics and column names and nothing else.
- **I left out what I could not validate.** ARX's SNB estimator departs from the paper it cites in two places
  (the paper's equation 7 divides where the code multiplies, and there is an operator-precedence slip in the
  Shlosser term). I could not tell which was intended, so there is no SNB here.

## Unverified

I did not verify the current feature sets of Amnesia, mu-ARGUS or tau-ARGUS beyond their landing pages, and I
did not review commercial products. Star counts and release dates above were read from GitHub and package
registries on the date given and will drift.
