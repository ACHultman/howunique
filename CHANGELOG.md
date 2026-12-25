# Changelog

Notable changes to this project. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and the project uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.1] - 2026-12-24

No change to any number the tool reports. This release exists so the tag, the binaries and the demo are built
from the same commit.

### Fixed

- The demo page's Content Security Policy no longer carries `webrtc 'block'`. The Chromium I tested does not
  recognise the directive and logged a console error for it. The threat model now says that WebRTC is not
  governed by the policy.
- A closure in the Skinner and Elliot estimator that clippy 1.101 rejects. Same result.

## [0.1.0] - 2026-12-24

First release.

### Added

- `howunique audit`: sample uniqueness, k-anonymity and the group-size distribution on a set of
  quasi-identifiers; a levelwise search for the smallest column sets that make rows unique; l-diversity and
  t-closeness for nominated sensitive columns; population uniqueness by the Pitman model (Hoshino 2001) and
  Zayatz (1991), chosen by the rule of Dankar et al. (2012), with the Skinner and Elliot (2002) match
  probability; detection of direct identifiers by pattern, name and cardinality.
- `howunique fix`: generalisation ladders per column, each measured, and a branch-and-bound search for the
  cheapest combination that reaches a target k within a suppression budget. `--write` produces the file.
- `howunique link`: counts of rows that match one record of an auxiliary file.
- `howunique cells`: small cells, suppressed cells recoverable from totals, and differencing between two tables.
- `howunique release`: counts with discrete Laplace noise sampled exactly (Canonne, Kamath and Steinke 2020),
  contribution bounding, thresholding for unknown domains, and a ledger that refuses to exceed a budget.
- `howunique mcp`: a read-only MCP server on stdio for protocol revisions 2025-11-25 and 2026-07-28.
- Text, JSON and self-contained HTML reports; policy flags with exit code 1 on violation.
- CSV, TSV and Parquet input; CSV on stdin.
- A WebAssembly build and a single-file browser demo.

[0.1.1]: https://github.com/ACHultman/howunique/releases/tag/v0.1.1
[0.1.0]: https://github.com/ACHultman/howunique/releases/tag/v0.1.0
