# Security

## Reporting a vulnerability

Report it privately through GitHub: the **Report a vulnerability** button under this repository's Security tab
(<https://github.com/ACHultman/howunique/security/advisories/new>). Please do not open a public issue for it.

I will acknowledge a report within a week. This is a one-person project, so I cannot promise a fix date, but I
will say what I plan to do and when.

## What counts

Anything that breaks a promise the tool makes:

- The MCP server reading a file outside its `--allow` directories, or returning a cell value from a file.
- Any network connection made by the binary, or any request made by the demo page after it has loaded.
- A differential-privacy release whose noise does not follow the stated distribution, or a ledger that lets
  the stated budget be exceeded.
- A crash, hang or unbounded memory use on a crafted input file.
- A statistic that is wrong in the direction of understating risk.

The threat model, including what is out of scope, is in [docs/threat-model.md](docs/threat-model.md).

## Supported versions

The latest release.
