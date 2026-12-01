# Deviations from Python uwsm

Intended behavior differences from upstream Python uwsm (`v0.27.2-6-gb1881e5`). Anything not listed here should behave the same.

## D-001: `aux waitenv` variable names are kept whole

- **Python:** `env_names` uses `type=list`, so `FOO` parses as `["F", "O", "O"]`. `main.py:5252` adds these lists to the list of variable names, so the extra names never match and are never waited for.
- **Rust:** each argument is one variable name.
- **Why:** waiting for the named variables is the documented purpose of the arguments.
- **Test:** `cli::tests::argv_fixtures_match` (cases marked `"deviation": "D-001"` in `tests/parity/fixtures/argv.json`).

## D-002: positional arguments may continue after options

- **Python:** argparse takes the positional command line as one block. `uwsm app firefox -a x url` fails with "unrecognized arguments: url" (exit 2).
- **Rust:** clap collects positional values on both sides of options, so this launches `firefox url` with app name `x`.
- **Why:** it only accepts command lines Python rejected, so nothing that works today changes. Matching argparse exactly would need its own argument scanner.
- **Test:** `cli::tests::interleaved_positionals_are_accepted_d002`.

## D-003: debug output header

- **Python:** `DEBUG <py file>:<line> <function>` and repr-formatted values.
- **Rust:** `DEBUG <rust file>:<line>` and `Debug`-formatted values.
- **Why:** debug output describes the implementation and can't match.
- **Test:** `output::tests::debug_text_wraps_with_location_and_markers`.

## D-004: output write errors are ignored

- **Python:** `print` raises `BrokenPipeError`/`OSError` on a closed stream and the command fails.
- **Rust:** the text is dropped and the command goes on.
- **Why:** a closed log stream shouldn't change what a command does.
- **Test:** `closed_output_streams_do_not_panic` (`tests/cli_smoke.rs`).

## D-005: `OLDPWD` is dropped like `PWD`

- **Python:** the drop list in `filter_varnames` has the typo `OLDWD`, so an env script that runs `cd` exports `OLDPWD` to the activation environment.
- **Rust:** `OLDPWD` is dropped too.
- **Why:** `OLDPWD` is shell state, like `PWD`.
- **Test:** `env::tests::filter_fixtures_match` (case marked `"deviation": "D-005"` in `tests/parity/fixtures/env.json`).

## D-006: non-UTF-8 env entries are skipped

- **Python:** `save_env("env_login")` raises `UnicodeEncodeError` on a non-UTF-8 process env entry and `start` aborts.
- **Rust:** warns `Skipping var "<name>" with non-UTF-8 name or value.` and skips the entry.
- **Why:** one odd login variable shouldn't stop the session.
- **Test:** `env::tests::env_from_os_skips_non_utf8_d006`.
