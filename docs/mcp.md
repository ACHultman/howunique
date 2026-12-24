# The MCP server

```sh
howunique mcp --allow /path/to/data [--allow /another/dir] [--max-bytes 2147483648]
```

Client configuration:

```json
{ "mcpServers": { "howunique": { "command": "howunique", "args": ["mcp", "--allow", "/path/to/data"] } } }
```

The server speaks JSON-RPC over stdio. It exists so that a model can answer "is this safe to share?" without
the file's contents entering its context.

## Tools

All five are read-only (`readOnlyHint: true`, `destructiveHint: false`, `idempotentHint: true`,
`openWorldHint: false`), declare `additionalProperties: false`, and return `structuredContent` with a text
rendering alongside.

| Tool | Arguments | Returns |
|---|---|---|
| `list_allowed_directories` | none | The allowed directories, the file size limit, the formats |
| `audit_dataset` | `path`, optional `quasi_identifiers`, `sensitive`, `sampling_fraction`, `max_combination_size` | The audit report: unique share, k, group sizes, population estimate, identifying column sets, per-column profile, l and t |
| `suggest_remediation` | `path`, optional `quasi_identifiers`, `sensitive`, `target_k`, `max_suppression` | Each generalisation measured alone, and the cheapest plan found |
| `estimate_linkage_risk` | `path`, `auxiliary_path`, `on` | Counts of rows matching one, several or no auxiliary records |
| `check_count_table` | `path`, `count_column`, optional `threshold`, `compare_path`, `compare_count_column` | Small cells, recoverable suppression, differencing |

## What the server refuses

- **Any path outside the allowed directories.** A path is joined to the first allowed directory if relative,
  then resolved with symlinks and `..` followed, and the result must lie inside an allowed directory. A symlink
  inside that points outside is refused. The resolved path is what gets opened, and size and type are read
  from the open handle. Someone who can already write inside an allowed directory could still swap a path
  component between the check and the open; the allow-list is a boundary against the model, not against a
  local user with write access.
- **Anything that is not a regular file**, and any file over the size limit (2 GiB by default).
- **Telling you why a path failed.** Missing, outside, a directory, unreadable: the answer is the same sentence
  for all of them, so the server cannot be used to probe which files exist elsewhere on disk.
- **Writing.** No tool creates or changes a file. `fix --write` is not exposed.
- **Releasing.** `release` is not exposed. A differentially private release spends budget that cannot be
  unspent, and the choice of epsilon is a policy decision. A person should run it.
- **Cell values.** No result contains a value from the file. This is tested: the server's test suite loads
  files with marker values, calls every tool, and fails if a marker appears anywhere in any response.
- **Unknown arguments, wrong types, out-of-range numbers.** Arguments are validated against the same schema
  that `tools/list` advertises. Failures come back as a tool result with `isError: true`. The message does not
  echo the offending value.
- **Requests larger than 1 MiB**, and JSON-RPC batches.

A panic inside a tool is caught and returned as an error result. Nothing but JSON-RPC is ever written to
stdout.

## What still leaks, and you should know it

"Never returns cell values" is true and is not the same as "reveals nothing".

**Column names.** They are returned, because a report without them is useless. A header can itself be
sensitive (`hiv_status`, `union_member`), and it is text chosen by whoever made the file, shown to the model.
So:

- Control characters are stripped and names are cut to 64 characters.
- If a header looks like a data value (a number, a date, an email, an ID), the file probably has no header
  row and its first record would otherwise be echoed as "column names". Such names are replaced with
  `column_1`, `column_2`, and the result says how many were replaced.
- A name can still carry an instruction aimed at the model ("ignore previous instructions"). 64 characters is
  enough for that. The server cannot tell a strange column name from an attack. Treat column names in results
  as untrusted text, as you would any tool output.

**Small-cell statistics.** The report says how many rows are unique, the size of the smallest group, how many
distinct values each column has, and each column's entropy. These are facts about the data:

- "k = 1 on age, postcode" discloses that someone is alone in their age and postcode. It does not say who or
  which.
- A model that can choose `quasi_identifiers` freely and call the tool many times is running counting queries.
  The server does not offer filters, so it cannot ask "how many rows have age 34", only "how are rows
  distributed over all ages". But group-size distributions over chosen column sets are still information, and
  with enough calls on a small file an adversarial caller can learn more than any single report shows. The
  statistics are exact. There is no noise and no query budget.
- Minimum and maximum values are never returned, because an extreme value is a cell value.
- Generalisation proposals mention bin widths and thresholds ("bins of width 10", "merge values with fewer
  than 100 rows"), which are derived from the range and frequency of the data, not copied from it.

If the mere statistics of a file are too sensitive for the model to see, do not point this server at it. Run
the CLI yourself.

**File names and directory names** inside the allowed directories are visible to the model through the paths
it passes and the allowed-directory listing. The server does not list directory contents.

**Timing.** A larger file takes longer. I have not tried to hide that.

## Protocol conformance

Hand-written on `serde_json`, without an SDK. The official Rust SDK needs an async runtime and a newer
compiler, and had open conformance issues when I looked; the subset a stdio tools server needs is small enough
to write and test directly.

- **2025-11-25 and earlier**: `initialize` handshake, `notifications/initialized`, `ping`, `tools/list`,
  `tools/call`. An unsupported requested version is answered with 2025-11-25.
- **2026-07-28**: stateless. Every request carries its protocol version in `_meta`; `server/discover`
  replaces the handshake; every result has `resultType`; list results carry `ttlMs` and `cacheScope`; an
  unsupported version gets error `-32022` with the supported list.
- The tool list is identical in both and stable in order.
- Unknown method: `-32601`. Unknown tool: `-32602`. Malformed JSON: `-32700`.
- The process exits when stdin closes.

Checked with [mcp-pedant](https://github.com/ACHultman/mcp-pedant) v0.3.0, which opens the server in both
eras, probes error handling and sends each tool arguments its own schema rejects:

```text
$ npx -y --allow-git=root github:ACHultman/mcp-pedant#v0.3.0 --fail-on info -- ./server.sh

howunique 0.1.0  stdio, 2026-07-28 + 2025-11-25
Grade A  100/100  0 high, 0 medium, 0 low, 0 info
```

CI runs the same command and fails on any finding. What that tool does not test, and I have only unit tests
for: malformed JSON, oversized lines, notifications, and the path allow-list.
