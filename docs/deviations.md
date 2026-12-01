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

## D-012: embedded `%f`/`%u` with several arguments runs one instance per argument

- **Python:** with 2+ arguments, a field inside a longer argument (`--file=%f`) is passed literally, once.
- **Rust:** one instance per argument, with the field replaced (`%u` through `path2url`).
- **Why:** that's what `%f`/`%u` mean; the literal `%f` reaches the app.
- **Test:** `entry::exec::tests::gen_args_fixtures_match` (cases tagged `D-012`).

## D-013: relative paths become absolute `file://` URLs

- **Python:** `path2url("rel.txt")` gives `file://rel.txt`, which names host `rel.txt`.
- **Rust:** the path is joined to the current directory first: `file:///cwd/rel.txt`.
- **Why:** the Python URL is broken for every app.
- **Test:** `entry::exec::tests::path2url_fixtures_match`, `gen_args_fixtures_match` (cases tagged `D-013`).

## D-014: action lookup keeps a `[KDE Desktop Entry]` default group

- **Python:** `entry_action_keys` resets the default group to `Desktop Entry`, so afterwards a `[KDE Desktop Entry]` file reads as empty and `app` fails with `does not have action`.
- **Rust:** the entry is never mutated.
- **Why:** the reset is a bug that breaks valid KDE-style entries.
- **Test:** `entry::exec::tests::action_keys_fixtures_match` (cases tagged `D-014`).

## D-015: non-UTF-8 arguments

- **Python:** non-UTF-8 arguments raise `UnicodeEncodeError` in `quote()` or when printed.
- **Rust:** bytes are percent-encoded in URLs and passed unchanged for `%f`/`%F`; messages show them lossily.
- **Why:** arguments are `OsString`s; file names need not be UTF-8.
- **Tests:** `entry::exec::tests::path2url_percent_encodes_non_utf8_d015`, `gen_args_keeps_non_utf8_file_arg_d015`.

## D-016: `path2url` doesn't validate the netloc

- **Python:** `urlparse` raises `Invalid IPv6 URL` for arguments like `http://[x` and `app` aborts.
- **Rust:** an argument with a scheme is passed on as is; one without becomes a `file://` URL (`//[x` gives `file:////%5Bx`).
- **Why:** uwsm only needs the scheme; validating the URL is the app's job.
- **Test:** `entry::exec::tests::path2url_fixtures_match` (cases tagged `D-016`).

## D-017: entries with `Implements=` are accepted

- **Python:** pyxdg 0.28 doesn't know the spec key `Implements` and uwsm's exemption list misses it, so such entries fail validation and are rejected.
- **Rust:** `Invalid key: Implements` is exempt like `DBusActivatable`.
- **Why:** `Implements` is a valid desktop entry key.
- **Test:** `entry::check::tests::check_basic_fixtures_match` (cases tagged `D-017`).

## D-018: validator warnings are not computed

- **Python:** `check_entry_basic`'s debug text lists pyxdg's validation errors and warnings.
- **Rust:** it lists errors only, and says `all clear` when there are none.
- **Why:** the spec rules warnings out; they never affect acceptance.
- **Test:** `entry::check::tests::basic_debug_text_lists_errors_only_d018`.

## D-019: an entry with bad Exec quoting is skipped while scanning

- **Python:** the tokenizer's `ValueError` isn't caught by the scanning parsers, so one broken session or terminal entry aborts `select` and the terminal search.
- **Rust:** the scanning parsers drop such an entry like one that failed its checks. Looking an entry up by ID still reports the error.
- **Why:** one bad entry in a data dir shouldn't break the whole menu or search.
- **Test:** `entry::find::tests::find_fixtures_match` (case `badexec`, tagged `D-019`).

## D-020: a broken `.desktop` symlink doesn't break the terminal search

- **Python:** the terminal search calls `os.path.getmtime` on a broken `.desktop` symlink to cache it, which raises `FileNotFoundError`, so `app -T` fails.
- **Rust:** an entry whose mtime can't be read is not cached and not rejected; the search goes on.
- **Why:** one dangling symlink in a data dir shouldn't make every terminal launch fail.
- **Test:** `entry::terminal::tests::terminal_fixtures_match` (case `broken-link`, tagged `D-020`).

## D-021: symlink loops in data dirs are not walked again

- **Python:** `os.walk(followlinks=True)` follows a symlink back to an ancestor until the kernel's `ELOOP` limit, listing junk IDs like `loop-loop-a.desktop`; two such links make the walk effectively never end.
- **Rust:** a directory that is already being walked higher up (same device and inode) is skipped.
- **Why:** a stray `-> .` or `-> ..` link in `applications` must not hang `select`, `app` or the terminal search.
- **Tests:** `entry::find::tests::find_fixtures_match` (case `loop`, tagged `D-021`), `branching_symlink_loops_end_d021`.

## D-022: drop-ins with multi-line compositor arguments

- **Python:** `generate_dropins` dedents the `[Service]` block after inserting the shlex-joined command line, so an argument containing a newline stops the dedent and leaves 16-space indents in the drop-in.
- **Rust:** the block is written unindented.
- **Why:** cosmetic. systemd strips leading whitespace, so both files parse the same way, and in both the newline inside the quoted argument still breaks the `ExecStart=` line.
- **Test:** `units::tests::ops_fixtures_match` (comp `newline_arg`, tagged `D-022`).

## D-023: missing parents of the unit dir are created

- **Python:** creates `<rung>/systemd/user` with a single `mkdir`, so `uwsm start -U home` fails with `FileNotFoundError` on an account that has no `~/.config/systemd`.
- **Rust:** creates the missing parents. The message stays `Created dir "…/systemd/user/"`.
- **Why:** a fresh account should be able to use `-U home`.
- **Test:** `units::tests::tree_fixtures_match` (case `home_without_systemd_dir`, tagged `D-023`).

## D-024: `extract_wm_id` returns the compositor ID

- **Python:** overwrites the extracted specifier with the unescaped full unit name, so finalize says "Declaring unit for wayland-wm@sway.service ready…", and decodes `\xNN` as Latin-1 code points.
- **Rust:** returns the unescaped specifier (`sway`, `foo-bar`, `é`). The conflict check compares two values built the same way, so its outcome is unchanged.
- **Why:** the function is meant to return the ID.
- **Test:** `units::tests::extract_wm_id_fixtures_match` (rows tagged `D-024`).

## D-025: several active compositor units warn instead of crashing

- **Python:** the warning joins D-Bus structs and raises `TypeError`, so `finalize` exits with "sequence item 0: expected str instance, Struct found".
- **Rust:** prints the intended warning with the unit names and goes on with the first unit.
- **Why:** the warning was the intent.
- **Test:** `units::tests::bus_fixtures_match` (case `active_wm_two`, tagged `D-025`).

## D-026: logind session lookup matches the login UID

- **Python:** compares each session's user name with `os.getlogin()`.
- **Rust:** reads `/proc/self/loginuid` and compares the session's UID.
- **Why:** resolving a user name needs NSS (a new dependency or `unsafe`). Same result unless two user names share a UID.
- **Test:** `cmd::login::tests::session_by_vt_fixtures_match_d026`.

## D-027: non-UTF-8 compositor arguments are rejected

- **Python:** accepts them, then fails later with `UnicodeEncodeError` when it writes drop-ins or prints.
- **Rust:** fails at once with `Compositor argument "…" is not valid UTF-8!`.
- **Why:** drop-in content is text; failing before any unit is written is cleaner.
- **Test:** `comp::tests::resolve_rejects_non_utf8_arg_d027`.

## D-028: `aux waitenv` uses the unit's start timeout

- **Python:** reads `TimeoutStartUSec` through a variable that doesn't exist in that branch, swallows the `NameError` and always falls back to `UWSM_WAIT_VARNAMES_TIMEOUT` (30 s).
- **Rust:** reads the property of `wayland-session-waitenv.service` as the code intends, so `systemctl edit` overrides take effect; the generated drop-in already sets it to the same value.
- **Why:** the property read is the intended behavior.
- **Test:** `cmd::waitenv::tests::waitenv_unit_timeout_used_d028`.

## D-029: the foreground VT number appears in the session lookup error

- **Python:** the message lacks the `f` prefix and prints `Could not determine session on foreground VT {v_term}` literally.
- **Rust:** prints the VT number.
- **Why:** the literal placeholder is a bug.
- **Test:** `cmd::prepare_env::tests::prepare_no_session_prints_vt_number_d029`.

## D-030: a narrow terminal drops entry comments from the menu

- **Python:** `textwrap.shorten` raises when fewer than 5 columns are left for an entry's comment, and `select` fails.
- **Rust:** that menu item shows the entry's name alone.
- **Why:** a narrow terminal shouldn't make the menu unusable.
- **Test:** `cmd::select::tests::narrow_terminal_drops_comments_d030`.

## D-031: a session action with bad Exec quoting is left out of the menu

- **Python:** the tokenizer error aborts the menu.
- **Rust:** the action is skipped, like D-019 does for entries while scanning.
- **Why:** one broken action shouldn't hide every session.
- **Test:** `cmd::select::tests::bad_action_quoting_skips_action_d031`.

## D-032: menu comments don't break at em-dashes

- **Python:** `textwrap`'s word splitter also breaks around `--`.
- **Rust:** only breaks after hyphens. Only where a long comment is cut changes.
- **Why:** the em-dash rules are a large regex for a cosmetic difference.
- **Test:** `cmd::select::tests::em_dash_is_not_a_break_point_d032`.

## D-033: `finalize` exits 1 on errors

- **Python:** prints the error (with a notification) and falls off `main()`, so the exit code is 0.
- **Rust:** exits 1.
- **Why:** callers (compositor configs, units) should see the failure.
- **Test:** `cmd::finalize::tests::finalize_error_exits_1_d033`.

## D-034: the start banner isn't re-indented by multi-line values

- **Python:** dedents the banner after inserting values; a newline inside a value (Comment `line\nbreak`) stops the dedent and every line keeps 20–38 spaces.
- **Rust:** the banner keeps its layout; only the continuation line of the value is unindented.
- **Why:** cosmetic fix.
- **Test:** `cmd::start::tests::banner_keeps_layout_with_multiline_values_d034`.

## D-035: file descriptors 3 and 4 are set up by a shell

- **Python:** `dup2`s stdout and stderr to fds 3 and 4, then execs `systemd-cat`.
- **Rust:** execs `sh -c 'exec "$@" 3>&1 4>&2'` in front of the same `systemd-cat` command. Same PID, same fds; one extra exec. The redirects sit on the exec'd command, so every POSIX shell (ksh included) passes them on.
- **Why:** safe Rust can't target fd numbers (`unsafe_code = "forbid"`).
- **Tests:** `cmd::start::tests::start_execs_through_fd_wrapper_d035`, `fd_wrapper_hands_fds_3_and_4_to_the_command_d035`.

## D-036: programs exec'd by uwsm start with default `SIGPIPE`

- **Python:** ignores `SIGPIPE`, and `os.exec*` hands that on to the compositor, the `systemd-cat` chain and `systemd-notify`.
- **Rust:** `std::process` resets it to default before exec.
- **Why:** keeping it ignored needs `unsafe`. Default `SIGPIPE` is what programs normally start with.
- **Test:** `cmd::tests::children_start_with_default_sigpipe_d036` (plan 7's checklist also checks the live compositor).

## D-037: `check may-start` reports failed checks

- **Python:** every error branch of `check_may_start` calls `set.update(str, exception)`, which raises `TypeError`, so `may-start` dies with a traceback instead of printing `Got errors while checking if may start compositor:`.
- **Rust:** prints that header, the failed check and the error. Exit code 1 either way.
- **Why:** the report was the intent.
- **Test:** `cmd::may_start::tests::failed_check_reports_error_d037`.

## D-038: carriage returns in the env preloader's output are kept

- **Python:** runs the shell with `text=True`, which turns `\r\n` and `\r` in its output into `\n`, so a variable value containing a CR is exported changed.
- **Rust:** reads the output as bytes and exports values unchanged.
- **Why:** same as D-007: translating newlines corrupts values.
- **Test:** `cmd::prepare_env::tests::dump_keeps_carriage_returns_d038`.

## D-039: empty `XDG_CURRENT_DESKTOP` names app units after `uwsm`

- **Python:** indexes an empty split, and `app` fails with `list index out of range`.
- **Rust:** an empty value is treated like an unset one: `app-uwsm-….scope`.
- **Why:** the fallback was the intent.
- **Test:** `cmd::app::tests::app_basic_fixtures_match` (case `xcd_empty`, tagged `D-039`).

## D-040: non-UTF-8 app arguments

- **Python:** can't escape them into unit names, and its daemon dies on them.
- **Rust:** builds the unit name and description from lossy text, passes the raw bytes to the command, and the daemon quotes bytes. Field-code expansion of such args is D-015.
- **Why:** file names need not be UTF-8.
- **Tests:** `cmd::app::tests::non_utf8_command_gets_lossy_unit_name_d040`, `cmd::app_daemon::tests::non_utf8_request_gets_reply_d040`.

## D-041: app instances don't re-read `DESKTOP_ENTRY_*`

- **Python:** re-enters `app()` per instance and appends `SourcePath=$DESKTOP_ENTRY_PATH` to a shared list, so instance n carries n extra `SourcePath=` properties.
- **Rust:** every instance gets the entry's own properties once.
- **Why:** the repeated properties are a side effect of recursion, not intent.
- **Test:** `cmd::app::tests::app_entry_fixtures_match` (case `multi_entry_env`, tagged `D-041`).

## D-042: terminal entries with `TerminalArg*` keys are accepted

- **Python:** `app` reads `TerminalArgExec`/`AppId`/`Title`/`Dir`/`Hold`, but `check_entry_basic` rejects any entry that has them, because pyxdg reports them as invalid keys. Only the `X-` variants ever work.
- **Rust:** the five `Invalid key: TerminalArg*` errors are exempt, like `ExecArg`.
- **Why:** these are the xdg-terminal-exec keys uwsm supports.
- **Test:** `cmd::app::tests::app_terminal_fixtures_match` (case `term_opts_keys`, tagged `D-042`).

## D-043: `-S` silences every instance scope

- **Python:** redirects stdio only on its exec path, so scopes launched per instance keep printing.
- **Rust:** `-S` silences each instance scope too.
- **Why:** the flag means the same for one launch or many.
- **Test:** `tests/app_cli.rs::instances_scopes_are_silenced_d043`.

## D-044: daemon parse errors reply at once

- **Python:** exits on most argparse errors (systemd restarts it and the new process replies from a flag file), replies with argparse's own text for unrecognized options, and dies without a restart on `-h`.
- **Rust:** replies `error 'Invalid arguments: <request>' 2` for every parse error, the text Python sends after a restart, and keeps no flag file.
- **Why:** one reply per request, without a crash and restart.
- **Test:** `cmd::app_daemon::tests::daemon_fixtures_match` (row tagged `D-044`).

## D-045: the daemon honors `-S` for services

- **Python:** drops `-S` in daemon requests.
- **Rust:** passes it to the service properties. Scopes can't be silenced through a reply the client execs.
- **Why:** `uwsm-app -S` should mean what `uwsm app -S` means.
- **Test:** `cmd::app_daemon::tests::daemon_fixtures_match` (row tagged `D-045`).

## D-046: a client that closed the reply FIFO gets a warning

- **Python:** its buffered write fails at close, outside its `except BrokenPipeError`, and the daemon crashes.
- **Rust:** warns `Client closed <fifo> before reply was written` and serves the next request.
- **Why:** one impatient client shouldn't restart the daemon.
- **Test:** `cmd::app_daemon::tests::closed_client_warns_and_continues_d046`.

## D-047: carriage returns in arguments are kept

- **Python:** reads the FIFO in text mode, turning `\r\n` and `\r` into `\n`.
- **Rust:** reads bytes; arguments arrive unchanged.
- **Why:** arguments are data.
- **Test:** `cmd::app_daemon::tests::daemon_fixtures_match` (row tagged `D-047`).

## D-048: `/execarg_default` is re-read per request

- **Python:** keeps the first value per terminal ID for the daemon's lifetime.
- **Rust:** every request reads `xdg-terminals.list` afresh.
- **Why:** edits to the list apply without restarting the daemon.
- **Test:** `cmd::app_daemon::tests::execarg_default_is_reread_per_request_d048`.

## D-049: the daemon log shows the request as received

- **Python:** logs the args after its `-T` pre-filter removed terminal options.
- **Rust:** logs the request as the client sent it.
- **Why:** the log is for debugging what clients send.
- **Test:** `cmd::app_daemon::tests::received_log_shows_raw_request_d049`.
