//! Compositor globals (python `CompGlobals`) and their resolution from arguments and entries.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use crate::cli::{Command, StartArgs, WmMeta, parse_args};
use crate::config::BIN_NAME;
use crate::entry::{
    Context, DesktopEntry, EntryError, MainArg, check_entry_basic, entry_action_keys,
    entry_expand_str, entry_parser_by_ids, find_entries,
};
use crate::env::{EnvError, load_env};
use crate::escape::simple_systemd_escape;
use crate::misc::{py_normpath, sane_split};
use crate::output;
use crate::validate::{WM_ID_PATTERN, is_dn_colon, is_wm_id};
use crate::xdg::which_in;

/// Python `None` is `None`, `""` is `Some("")`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Compositor {
    /// Full final compositor command line.
    pub cmdline: Vec<String>,
    /// Compositor args given on the CLI (without arg 0).
    pub cli_args: Vec<String>,
    pub id: String,
    /// `simple_systemd_escape(id, false)`.
    pub id_unit_string: String,
    /// Basename of `cmdline[0]`.
    pub bin_name: String,
    pub bin_id: String,
    pub desktop_names: Vec<String>,
    pub cli_desktop_names: Vec<String>,
    pub cli_desktop_names_exclusive: bool,
    pub name: Option<String>,
    pub cli_name: Option<String>,
    pub description: Option<String>,
    pub cli_description: Option<String>,
}

pub enum ResolveMode<'a> {
    Start {
        wm_cmdline: &'a [OsString],
        meta: &'a WmMeta,
        hardcode: bool,
    },
    PrepareEnv {
        wm_id: &'a str,
        wm_cmdline: &'a [OsString],
        meta: &'a WmMeta,
        runtime_dir: &'a Path,
    },
    Exec {
        wm_id: &'a str,
        wm_cmdline: &'a [OsString],
    },
}

#[derive(Debug, thiserror::Error)]
pub enum ResolveError {
    #[error("Compositor argument \"{0}\" is not valid UTF-8!")]
    NonUtf8(String),
    #[error("\"{id}\" does not conform to \"{pattern}\" pattern!")]
    InvalidId { id: String, pattern: &'static str },
    #[error("Aux Compositor ID argument cannot be a path")]
    AuxIdIsPath,
    #[error("Failed to parse entry \"{id}\" from \"{path}\"!")]
    ParseEntry { id: String, path: String },
    #[error("Could not find entry \"{0}\"")]
    EntryNotFound(String),
    #[error("Entry \"{id}\" uses {BIN}, but the second argument \"{second}\" is not \"start\"!", BIN = BIN_NAME)]
    SelfNotStart { id: String, second: String },
    #[error("Entry \"{0}\" uses {BIN} that points to itself!", BIN = BIN_NAME)]
    SelfLoop(String),
    #[error("Entry \"{0}\" uses {BIN} in \"dry run\" mode!", BIN = BIN_NAME)]
    SelfDryRun(String),
    #[error("Entry \"{0}\" uses {BIN} in \"only generate\" mode!", BIN = BIN_NAME)]
    SelfOnlyGenerate(String),
    #[error("Entry \"{id}\" uses {BIN} with malformed desktop names: \"{names}\"!", BIN = BIN_NAME)]
    SelfBadNames { id: String, names: String },
    #[error("Entry \"{0}\" uses {BIN} that points to another Entry that also uses {BIN}!", BIN = BIN_NAME)]
    SelfChain(String),
    #[error("{BIN} in entry \"{0}\" requests exclusive desktop names (\"-e\") but has no desktop names listed via \"-D\"!", BIN = BIN_NAME)]
    SelfExclusiveNoNames(String),
    #[error("Got malformed desktop names: \"{0}\"!")]
    BadNames(String),
    #[error(
        "Requested exclusive desktop names (\"-e\") but no desktop names were given via \"-D\"!"
    )]
    ExclusiveNoNames,
    #[error("Could not determine or parse main argument")]
    Unparseable,
    #[error("Could not parse {0} down to executable!")]
    NotExecutable(String),
    #[error("{0}")]
    NestedArgs(clap::Error),
    #[error(transparent)]
    Entry(#[from] EntryError),
    #[error(transparent)]
    Env(#[from] EnvError),
}

fn basename(s: &str) -> String {
    s.rsplit('/').next().unwrap_or_default().to_owned()
}

fn names(s: &str) -> Vec<String> {
    sane_split(s, ':').into_iter().map(str::to_owned).collect()
}

fn dedup(v: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(v.len());
    for s in v {
        if !out.contains(s) {
            out.push(s.clone());
        }
    }
    out
}

/// python `re.sub("(^[^a-zA-Z]|[^a-zA-Z0-9_])+", "_", s).lower()`
#[must_use]
pub fn bin_id(bin_name: &str) -> String {
    let mut out = String::with_capacity(bin_name.len());
    let mut in_bad = false;
    for (i, c) in bin_name.chars().enumerate() {
        let bad = (i == 0 && !c.is_ascii_alphabetic()) || !(c.is_ascii_alphanumeric() || c == '_');
        if bad {
            if !in_bad {
                out.push('_');
            }
        } else {
            out.push(c.to_ascii_lowercase());
        }
        in_bad = bad;
    }
    out
}

/// The entry a main argument names: loaded from its path or found by ID.
fn load_or_find(ctx: &Context, arg: &MainArg) -> Result<DesktopEntry, ResolveError> {
    let id = arg.entry_id.clone().unwrap_or_default();
    let action = arg.entry_action.as_deref();
    if let Some(path) = &arg.path {
        let entry = DesktopEntry::load(path, &ctx.langs).map_err(|_| ResolveError::ParseEntry {
            id: id.clone(),
            path: path.display().to_string(),
        })?;
        check_entry_basic(ctx, &entry, action)?;
        return Ok(entry);
    }
    find_entries(ctx, "wayland-sessions", None, &[], |eid, p| {
        entry_parser_by_ids(ctx, eid, p, &id, action)
    })?
    .into_iter()
    .next()
    .ok_or(ResolveError::EntryNotFound(id))
}

fn check_found(ctx: &Context, arg: &MainArg) -> Result<(), EntryError> {
    if arg.path.is_some() {
        arg.check_path(ctx)
    } else {
        arg.check_exec(ctx)
    }
}

impl Compositor {
    /// python `fill_comp_globals` (main.py:4000-4423); `env` feeds the nested `parse_args`.
    ///
    /// # Errors
    /// See `ResolveError`.
    #[expect(
        clippy::too_many_lines,
        reason = "one block per python fill_comp_globals branch"
    )]
    pub fn resolve(
        ctx: &Context,
        mode: &ResolveMode<'_>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, ResolveError> {
        let (wm_cmdline, meta) = match mode {
            ResolveMode::Start {
                wm_cmdline, meta, ..
            }
            | ResolveMode::PrepareEnv {
                wm_cmdline, meta, ..
            } => (*wm_cmdline, Some(*meta)),
            ResolveMode::Exec { wm_cmdline, .. } => (*wm_cmdline, None),
        };
        // non-UTF-8 arguments are rejected up front (D-027)
        let wm: Vec<String> = wm_cmdline
            .iter()
            .map(|a| {
                a.to_str()
                    .map(str::to_owned)
                    .ok_or_else(|| ResolveError::NonUtf8(a.to_string_lossy().into_owned()))
            })
            .collect::<Result<_, _>>()?;
        let first = wm.first().cloned().unwrap_or_default();
        let mut c = Self::default();
        let (start, exec) = (
            matches!(mode, ResolveMode::Start { .. }),
            matches!(mode, ResolveMode::Exec { .. }),
        );
        let mut hardcode = matches!(mode, ResolveMode::Start { hardcode: true, .. });
        let mut main_arg = match mode {
            ResolveMode::Start { .. } => {
                c.id = basename(&first);
                let m = MainArg::parse(ctx, Some(OsStr::new(&first)))?;
                hardcode |= m.path.is_some();
                m
            }
            ResolveMode::PrepareEnv { wm_id, .. } | ResolveMode::Exec { wm_id, .. } => {
                (*wm_id).clone_into(&mut c.id);
                let mut m = MainArg::parse(ctx, Some(OsStr::new(wm_id)))?;
                if m.path.is_some() {
                    return Err(ResolveError::AuxIdIsPath);
                }
                if !first.is_empty() {
                    m = MainArg::parse(ctx, Some(OsStr::new(&first)))?;
                    c.cmdline.clone_from(&wm);
                }
                m
            }
        };
        if !is_wm_id(&c.id) {
            return Err(ResolveError::InvalidId {
                id: c.id,
                pattern: WM_ID_PATTERN,
            });
        }
        c.id_unit_string = simple_systemd_escape(&c.id, false);
        if exec && !c.cmdline.is_empty() {
            return Ok(c);
        }
        if main_arg.path.is_some() {
            main_arg.check_path(ctx)?;
        }
        let inherited = |c: &Self| -> Result<Vec<String>, ResolveError> {
            let _ = c;
            Ok(match mode {
                ResolveMode::PrepareEnv { runtime_dir, .. } => names(
                    load_env(runtime_dir, "env_login", false)?
                        .get("XDG_CURRENT_DESKTOP")
                        .map_or("", String::as_str),
                ),
                _ => names(&ctx.current_desktop),
            })
        };
        if main_arg.entry_id.is_some() {
            let mut entry = load_or_find(ctx, &main_arg)?;
            let keys = entry_action_keys(&entry, main_arg.entry_action.as_deref())?;
            if c.cmdline.is_empty() {
                c.cmdline = keys.exec;
            }
            c.bin_name = basename(c.cmdline.first().map_or("", String::as_str));
            let mut nested: Option<StartArgs> = None;
            if c.bin_name == BIN_NAME {
                let second = c.cmdline.get(1).cloned().unwrap_or_default();
                if second != "start" {
                    return Err(ResolveError::SelfNotStart { id: c.id, second });
                }
                c.cmdline.remove(0);
                output::normal(format_args!(
                    "Entry \"{}\" uses {BIN_NAME}, reparsing args...",
                    c.id
                ));
                let parsed = parse_args(c.cmdline.iter().map(OsString::from).collect(), env)
                    .map_err(ResolveError::NestedArgs)?;
                for w in &parsed.warnings {
                    output::warning(w);
                }
                let Command::Start(n) = parsed.cli.command else {
                    return Err(ResolveError::SelfNotStart { id: c.id, second });
                };
                let nm = MainArg::parse(ctx, n.wm_cmdline.first().map(OsString::as_os_str))?;
                if nm.entry_id.is_some()
                    && (&nm.entry_id, &nm.entry_action)
                        == (&main_arg.entry_id, &main_arg.entry_action)
                {
                    return Err(ResolveError::SelfLoop(c.id));
                }
                if n.dry_run {
                    return Err(ResolveError::SelfDryRun(c.id));
                }
                if n.only_generate {
                    return Err(ResolveError::SelfOnlyGenerate(c.id));
                }
                if !n.meta.desktop_names.is_empty() && !is_dn_colon(&n.meta.desktop_names) {
                    return Err(ResolveError::SelfBadNames {
                        id: c.id,
                        names: n.meta.desktop_names.clone(),
                    });
                }
                let mut nwm: Vec<String> = n
                    .wm_cmdline
                    .iter()
                    .map(|a| a.to_string_lossy().into_owned())
                    .collect();
                if nm.entry_id.is_some() {
                    let e2 = load_or_find(ctx, &nm)?;
                    let exec2 = entry_action_keys(&e2, nm.entry_action.as_deref())?.exec;
                    if basename(exec2.first().map_or("", String::as_str)) == BIN_NAME {
                        return Err(ResolveError::SelfChain(c.id));
                    }
                    nwm = exec2.into_iter().chain(nwm.into_iter().skip(1)).collect();
                    // python rebinds `entry` to the nested one: names and comment come from it
                    entry = e2;
                }
                c.cmdline = nwm;
                c.bin_name = basename(c.cmdline.first().map_or("", String::as_str));
                nested = Some(n);
            }
            c.cmdline.extend(wm.iter().skip(1).cloned());
            if let Some(meta) = meta {
                if !meta.desktop_names.is_empty() && !is_dn_colon(&meta.desktop_names) {
                    return Err(ResolveError::BadNames(meta.desktop_names.clone()));
                }
                if meta.desktop_names_exclusive {
                    if meta.desktop_names.is_empty() {
                        return Err(ResolveError::ExclusiveNoNames);
                    }
                    c.desktop_names = names(&meta.desktop_names);
                } else if let Some(n) = nested.as_ref().filter(|n| n.meta.desktop_names_exclusive) {
                    if n.meta.desktop_names.is_empty() {
                        return Err(ResolveError::SelfExclusiveNoNames(c.id));
                    }
                    c.desktop_names = names(&n.meta.desktop_names);
                } else {
                    c.desktop_names = inherited(&c)?;
                    c.desktop_names.extend(
                        entry
                            .get_list("DesktopNames")
                            .into_iter()
                            .map(str::to_owned),
                    );
                    if let Some(n) = &nested {
                        c.desktop_names.extend(names(&n.meta.desktop_names));
                    }
                    c.desktop_names.extend(names(&meta.desktop_names));
                    if c.desktop_names.is_empty() {
                        c.desktop_names.push(c.bin_name.clone());
                    }
                }
                let nested_meta = nested.as_ref().map(|n| &n.meta);
                c.name = Some(if !meta.wm_name.is_empty() {
                    meta.wm_name.clone()
                } else if let Some(nm) = nested_meta.filter(|m| !m.wm_name.is_empty()) {
                    nm.wm_name.clone()
                } else {
                    [
                        entry_expand_str(entry.name()),
                        entry_expand_str(entry.generic_name()),
                    ]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" - ")
                });
                c.description = if !meta.wm_comment.is_empty() {
                    Some(meta.wm_comment.clone())
                } else if let Some(nm) = nested_meta.filter(|m| !m.wm_comment.is_empty()) {
                    Some(nm.wm_comment.clone())
                } else if entry.comment().is_empty() {
                    None
                } else {
                    Some(entry_expand_str(entry.comment()))
                };
                if start && nested.as_ref().is_some_and(|n| n.hardcode) {
                    hardcode = true;
                }
            }
            main_arg = MainArg::parse(ctx, c.cmdline.first().map(OsStr::new))?;
            check_found(ctx, &main_arg)?;
        } else if let Some(exe) = main_arg.executable.clone() {
            check_found(ctx, &main_arg)?;
            if c.cmdline.is_empty() {
                c.cmdline.clone_from(&wm);
            }
            let exe = exe.to_string_lossy().into_owned();
            match c.cmdline.first_mut() {
                None => c.cmdline = vec![exe],
                Some(f) if f.is_empty() => *f = exe,
                Some(_) => {}
            }
            c.bin_name = basename(&c.cmdline[0]);
            if let Some(meta) = meta {
                if meta.desktop_names_exclusive {
                    c.desktop_names = names(&meta.desktop_names);
                } else {
                    c.desktop_names = inherited(&c)?;
                    c.desktop_names.extend(names(&meta.desktop_names));
                    if c.desktop_names.is_empty() {
                        c.desktop_names.push(c.bin_name.clone());
                    }
                }
                c.name = Some(meta.wm_name.clone());
                c.description = Some(meta.wm_comment.clone());
            }
        } else {
            return Err(ResolveError::Unparseable);
        }
        if main_arg.entry_id.is_some() {
            return Err(ResolveError::NotExecutable(main_arg.to_string()));
        }
        if start && (hardcode || main_arg.path.is_some()) {
            let p = main_arg
                .path
                .clone()
                .map(std::path::PathBuf::into_os_string)
                .or_else(|| {
                    main_arg.executable.as_ref().map(|e| {
                        which_in(e, ctx.path.as_deref())
                            .map_or_else(|| e.clone(), std::path::PathBuf::into_os_string)
                    })
                });
            if let (Some(p), Some(slot)) = (p, c.cmdline.first_mut()) {
                *slot = py_normpath(ctx.cwd.join(p).as_os_str())
                    .to_string_lossy()
                    .into_owned();
            }
        }
        c.cli_args = wm.iter().skip(1).cloned().collect();
        if let Some(meta) = meta {
            c.cli_desktop_names = dedup(&names(&meta.desktop_names));
            c.cli_desktop_names_exclusive = meta.desktop_names_exclusive;
            c.cli_name = Some(meta.wm_name.clone());
            c.cli_description = Some(meta.wm_comment.clone());
            c.desktop_names = dedup(&c.desktop_names);
        }
        c.bin_id = bin_id(&c.bin_name);
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::testutil::session_fixture;
    use crate::entry::testutil::{build_tree, sub_root};
    use crate::output::capture;
    use serde_json::{Value, json};

    fn case_env(case: &Value, root: &Path) -> Vec<(String, String)> {
        let f = session_fixture();
        let mut env: Vec<(String, String)> = f["base_env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), sub_root(v.as_str().unwrap(), root)))
            .collect();
        for (k, v) in case["env"].as_object().unwrap() {
            env.push((k.clone(), sub_root(v.as_str().unwrap(), root)));
        }
        env
    }

    #[test]
    fn resolve_fixtures_match() {
        let f = session_fixture();
        let mut bad = Vec::new();
        for case in f["resolve"].as_array().unwrap() {
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path();
            build_tree(root, &f["corpus"]);
            let env = case_env(case, root);
            let lookup = |k: &str| {
                env.iter()
                    .rev()
                    .find(|(ek, _)| ek == k)
                    .map(|(_, v)| v.clone())
            };
            let ctx = Context::from_env(|k| lookup(k).map(OsString::from), root.to_owned());
            let run = root.join("run");
            if let Some(login) = case["env_login"].as_object() {
                let e: crate::env::Env = login
                    .iter()
                    .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_owned()))
                    .collect();
                crate::env::save_env(&run, "env_login", &e, '\0').unwrap();
            }
            let argv: Vec<OsString> = case["argv"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| OsString::from(sub_root(a.as_str().unwrap(), root)))
                .collect();
            let rs = root.to_str().unwrap();
            let (result, c) = capture(|| {
                let parsed = match parse_args(argv, lookup) {
                    Ok(p) => p,
                    Err(e) => return json!({"exit": e.exit_code()}),
                };
                let r = match &parsed.cli.command {
                    Command::Start(s) => Compositor::resolve(
                        &ctx,
                        &ResolveMode::Start {
                            wm_cmdline: &s.wm_cmdline,
                            meta: &s.meta,
                            hardcode: s.hardcode,
                        },
                        &lookup,
                    ),
                    Command::Aux(crate::cli::AuxCommand::PrepareEnv {
                        wm_id,
                        wm_cmdline,
                        meta,
                    }) => Compositor::resolve(
                        &ctx,
                        &ResolveMode::PrepareEnv {
                            wm_id,
                            wm_cmdline,
                            meta,
                            runtime_dir: &run,
                        },
                        &lookup,
                    ),
                    Command::Aux(crate::cli::AuxCommand::Exec { wm_id, wm_cmdline }) => {
                        Compositor::resolve(&ctx, &ResolveMode::Exec { wm_id, wm_cmdline }, &lookup)
                    }
                    _ => unreachable!(),
                };
                match r {
                    Ok(c) => json!({
                        "cmdline": c.cmdline, "cli_args": c.cli_args, "id": c.id, "id_unit_string": c.id_unit_string,
                        "bin_name": c.bin_name, "bin_id": c.bin_id, "desktop_names": c.desktop_names,
                        "cli_desktop_names": c.cli_desktop_names, "cli_desktop_names_exclusive": c.cli_desktop_names_exclusive,
                        "name": c.name, "cli_name": c.cli_name, "description": c.description, "cli_description": c.cli_description,
                    }),
                    Err(ResolveError::NestedArgs(e)) => json!({"exit": e.exit_code()}),
                    Err(e) => json!({"error": e.to_string()}),
                }
            });
            let result = Value::from(result.to_string().replace(rs, "$ROOT"));
            let result: Value = serde_json::from_str(result.as_str().unwrap()).unwrap();
            let mut want = case["result"].clone();
            if let Some(o) = want.as_object_mut() {
                o.remove("hardcode");
            }
            let ok = if case.get("builtin_error").is_some() {
                result
                    .get("error")
                    .is_some_and(|e| !e.as_str().unwrap().is_empty())
            } else {
                result == want
            };
            if !ok || c.stdout.replace(rs, "$ROOT") != case["stdout"].as_str().unwrap() {
                bad.push(format!("{}: got {result} / {:?}", case["name"], c.stdout));
            }
        }
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn bin_id_matches_python_regex() {
        for (i, o) in [
            ("sway", "sway"),
            ("Hyprland", "hyprland"),
            ("my-wm", "my_wm"),
            ("1-My.WM", "_my_wm"),
            ("_x", "_x"),
            ("a--b", "a_b"),
            ("é1", "_1"),
            ("", ""),
        ] {
            assert_eq!(bin_id(i), o, "{i}");
        }
    }

    #[test]
    fn resolve_rejects_non_utf8_arg_d027() {
        use std::os::unix::ffi::OsStrExt;
        let ctx = Context::from_env(|_| None, "/".into());
        let meta = parse_args(vec!["start".into(), "sway".into()], |_| None).unwrap();
        let Command::Start(s) = &meta.cli.command else {
            unreachable!()
        };
        let wm = [
            OsString::from("sway"),
            OsStr::from_bytes(b"\xff").to_owned(),
        ];
        let e = Compositor::resolve(
            &ctx,
            &ResolveMode::Start {
                wm_cmdline: &wm,
                meta: &s.meta,
                hardcode: false,
            },
            &|_| None,
        )
        .unwrap_err();
        assert_eq!(
            e.to_string(),
            "Compositor argument \"\u{fffd}\" is not valid UTF-8!"
        );
    }
}
