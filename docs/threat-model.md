# Threat model

Two different things need a threat model here. One is the attacker the *numbers* are about: the person who
gets your released file and tries to work out who is in it. The other is the attacker of the *tool*: a hostile
input file, or a model on the other end of the MCP server.

## The attacker the numbers describe

Each statistic assumes a particular attacker. If yours is different, the number means something different.

| Statistic | Attacker assumed | What it does not cover |
|---|---|---|
| Unique rows, k, group sizes | Knows the target's values on the quasi-identifier columns, exactly as recorded, and knows the target is in the file (the "prosecutor"). | An attacker who knows a column you did not list. Columns recorded differently in their source. |
| Population uniqueness | Knows the quasi-identifiers of someone in the population but not whether they are in the file (the "journalist" or "marketer"). The file is a simple random sample at the fraction you state. | Non-random samples. A wrong sampling fraction. The estimate is a model's extrapolation, with real error: see [validation.md](validation.md). |
| Skinner-Elliot match probability | Links a population register to the file's unique rows and asks how often a unique match is correct. | Same sampling assumption (Poisson or simple random sampling). |
| l-diversity, t-closeness | Can place the target in a group and wants the sensitive value. | Background knowledge that rules values out. Similar but distinct values ("gastric ulcer", "stomach cancer"). |
| Linkage counts | Holds exactly the auxiliary file you supplied. | A better auxiliary file. Fuzzy matching: the join is exact. |
| Small cells, differencing | Sees the count tables you supplied and subtracts. | Tables you did not supply. Attacks across more than two tables. |
| Differential privacy | Anything. Knows every row but one, has unlimited auxiliary data and computation. | Statistics other than the released one. Releases not entered in the ledger. A person who contributes more rows than the bound you stated. |

Two consequences are worth stating flatly.

**k-anonymity is not a privacy guarantee.** It is a property of one table and one choice of columns. It says
nothing about what the released values reveal (hence l-diversity), nothing about a second release of the same
data, and nothing about an attacker who knows one more column. A file with k = 50 can still disclose that
everyone in a group has the same diagnosis. I report it because it is a useful measurement and a common
contractual requirement, not because reaching it makes a file safe.

**Differential privacy is a guarantee, for the released statistic only.** `howunique release` gives a
mathematical bound on how much the released counts can depend on any one person. It does not make the input
file safe, it does not cover a different table computed from the same data unless that release is charged to
the same ledger, and it holds only if the contribution bound you state is true.

What quasi-identifiers are is your call. The default (every column that is not sensitive, excluded, constant or
a direct identifier) is the cautious choice: it assumes the attacker knows everything else. It usually produces
an alarming number. That is the honest starting point; narrowing the list is a claim about the attacker that
you should be able to defend.

## Attacks on the tool

### What it promises

1. **No network.** The binary opens the files you name and writes the outputs you ask for. It links no HTTP,
   TLS or socket library, and has no telemetry and no update check. You can check with `cargo tree`, or run it
   under a sandbox that denies network access.
2. **No data in errors.** Error messages name files, columns and positions. They do not quote cell values.
3. **Bounded behaviour on bad input.** A malformed CSV produces an error or a report, not a crash. The parsers
   are fuzzed ([fuzz/README.md](../fuzz/README.md)). `#![forbid(unsafe_code)]` is set for every crate in the
   workspace, so memory safety rests on the compiler and on dependencies.
4. **The MCP server reads only what it was allowed to, and returns no cell values.** See [mcp.md](mcp.md).
5. **The demo page makes no request after it loads.** See below.

### Hostile input files

Someone may hand you a file built to mislead or break the tool.

- *Resource exhaustion.* Memory is linear in rows: one to eight bytes per cell plus dictionaries, which are
  capped at 2^22 distinct values per column before the column switches to fixed-width storage. There is a row
  limit of 2^32 - 2. A single enormous field is held in memory once. I have not built a hard memory cap; run
  under `ulimit` if the file is untrusted and large.
- *Collisions.* Columns with more distinct values than the dictionary cap are stored as 64-bit fingerprints
  with a key drawn from the OS at startup, so collisions cannot be precomputed. Wide groupings use 64-bit
  hashed keys; the report says when and bounds the collision probability. A collision merges two groups, which
  *understates* risk slightly. That is the wrong direction, which is why the bound is printed.
- *Misleading headers.* Column names are attacker-controlled text. The HTML report escapes them and carries a
  Content Security Policy with no script source. The terminal report prints them as they are, so a file with
  escape sequences in its header can scribble on your terminal; pipe through `cat -v` if that worries you. The
  MCP server strips control characters and caps names at 64 characters.
- *Detection evasion.* Identifier detection is pattern matching. A column of emails with a character
  transposed in each is not flagged as email. It will still be flagged as near-unique. The patterns catch
  accidents, not adversaries.

### The differential-privacy sampler

- Noise is drawn by the exact integer algorithms of Canonne, Kamath and Steinke (2020), using only integer
  arithmetic and uniform integers from the operating system's CSPRNG. There is no floating-point arithmetic on
  the path from randomness to released value, which is what the attack of Mironov (2012) needs.
- Epsilon is parsed as an exact rational. `0.1` is 1/10, not the nearest double.
- The sampler is **not constant time.** Its running time depends on the noise drawn, through the rejection and
  geometric loops (Jin et al. 2022 measure this class of leak). If an attacker can time your release process
  precisely, they learn something about the noise. For a batch job on your own machine that is not a realistic
  channel. Do not put this sampler behind a network API that answers queries on demand.
- Clamping negative counts to zero is post-processing and costs no privacy. It does bias small counts upward.
- The ledger is a file. It stops accidents, not a person who deletes it.

### The demo page

The page is one HTML file. Its policy is:

```
default-src 'none'; script-src 'sha256-…' 'wasm-unsafe-eval'; style-src 'sha256-…';
img-src data:; base-uri 'none'; form-action 'none'
```

There is no `connect-src`, and no source expression that names a URL or `'self'`. The browser will run the one
inline script and the one inline stylesheet whose hashes are listed, and nothing else. A Playwright test
(`web/tests/demo.spec.js`) records every request at the browser and at the server, drops a file, exercises the
controls, and fails if any request appears. It also tries fetch, XHR, beacon, WebSocket, image, script,
stylesheet, font, frame, worker, dynamic import and form post from inside the page and checks that none
reaches the server.

Limits of that argument, stated plainly:

- A Content Security Policy does not stop **navigation**: script on the page could send the tab to another URL
  with data in the query string, or open a new window. The page's code does neither, and the test asserts the
  URL does not change. You would also see it happen.
- **WebRTC** is not governed by this policy. CSP has a `webrtc` directive for it, but the Chromium I tested
  does not recognise it, so I left it out. A page can open a peer connection to a STUN server without any
  `connect-src`. The page's code does not use WebRTC, and the test would not see it if it did.
- `<link rel="dns-prefetch">` has historically not been covered by CSP in every browser. The page does not use
  it. I have not tested DNS-level leaks.
- The first load fetches the page from GitHub Pages. You are trusting that what was served is what is in the
  repository. If that matters, build `web/dist/index.html` yourself and open it from disk; it works from a
  `file://` URL.
- Browser extensions run outside the page's policy and can read anything in the tab.
- I tested Chromium. The policy uses only standard directives, but I have not run the request-recording test in
  Firefox or Safari.

## Out of scope

- An attacker with access to your machine or your process memory.
- Side channels other than the timing note above.
- Whether sharing the data is lawful. This tool measures; it does not give legal advice, and "the tool said
  k = 5" is not a legal standard anywhere I know of.
