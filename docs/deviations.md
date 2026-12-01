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

## D-007: `load_env` keeps `\r`

- **Python:** reads env files in text mode, which turns `\r` and `\r\n` inside values into `\n`.
- **Rust:** values are read byte for byte, `\r` kept.
- **Why:** the file was written by uwsm from the real values; translating newlines corrupts them.
- **Test:** `env::tests::load_fixtures_match` (case marked `"deviation": "D-007"` in `tests/parity/fixtures/env.json`).

## D-008: built-in error texts

- **Python:** messages end with `str()` of Python built-in exceptions (`[Errno …]`, codec errors, `KeyError`).
- **Rust:** messages uwsm writes itself are identical; the part that came from a Python built-in exception is Rust's own error text. Where Python would print a traceback, Rust prints the message through the error output and exits 1.
- **Why:** those texts describe the Python runtime.
- **Test:** `env::tests::load_env_non_utf8_warns_and_returns_empty`.

## D-009: env files are written in key order

- **Python:** writes `env_login` and prints per-variable messages in process-env (dict insertion) order.
- **Rust:** sorted by name.
- **Why:** env maps are `BTreeMap`s; no reader depends on the order.
- **Test:** `env::tests::save_fixtures_match`.

## D-010: `~user` paths are not expanded

- **Python:** `os.path.expanduser` looks `~user/…` up with `pwd`.
- **Rust:** `~user/…` stays literal; only `~` and `~/…` use `HOME`.
- **Why:** no NSS lookup without a new dependency.
- **Test:** `misc::tests::path_fixtures_match` (row tagged `D-010` in `tests/parity/fixtures/misc.json`).

## D-011: `FilePattern` regex syntax is not validated

- **Python:** pyxdg compiles each `FilePattern` item with Python's `re`; an invalid one is a validation error, which rejects the entry.
- **Rust:** `FilePattern` is never an error.
- **Why:** there is no Python regex engine to check against, and the key is deprecated.
- **Test:** `entry::validator::tests::validate_fixtures_match` (case `keys.desktop`, tagged `D-011` in `tests/parity/fixtures/entries.json`).
