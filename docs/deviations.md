# Deviations from Python uwsm

Intended behavior differences from upstream Python uwsm (`v0.27.2-6-gb1881e5`). Anything not listed here should behave the same.

## D-001: `aux waitenv` variable names are kept whole

- **Python:** `env_names` uses `type=list`, so `FOO` parses as `["F", "O", "O"]`. `main.py:5252` adds these lists to the list of variable names, so the extra names never match and are never waited for.
- **Rust:** each argument is one variable name.
- **Why:** waiting for the named variables is the documented purpose of the arguments.
- **Test:** `cli::tests::argv_fixtures_match` (cases marked `"deviation": "D-001"` in `tests/parity/fixtures/argv.json`).
