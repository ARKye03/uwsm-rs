//! `uwsm aux app-daemon`: serve `app` requests over FIFOs in the runtime dir.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rustix::fs::{CWD, Mode, OFlags};

use super::app::{AppHost, Launch, ProcessHost, build};
use crate::cli::{Command, parse_args};
use crate::entry::Context;
use crate::misc::shlex_quote;
use crate::output;

pub const FIFO_IN: &str = "uwsm-app-daemon-in";
pub const FIFO_OUT: &str = "uwsm-app-daemon-out";
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, thiserror::Error)]
pub enum FifoError {
    #[error("{}", .0.display())]
    Timeout(PathBuf),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Shell code for the client, and the request it answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub args: Vec<OsString>,
    pub text: Vec<u8>,
    pub stop: bool,
}

/// Ensures `runtime_dir/name` is a FIFO.
///
/// # Errors
/// Removal or `mkfifo` failures.
pub fn create_fifo(runtime_dir: &Path, name: &str) -> std::io::Result<PathBuf> {
    let p = runtime_dir.join(name);
    match std::fs::metadata(&p) {
        Ok(m) if m.file_type().is_fifo() => {
            output::debug(format_args!("fifo {} already exists.", p.display()));
            return Ok(p);
        }
        Ok(_) => {
            output::debug(format_args!("not a fifo: {}, removing.", p.display()));
            std::fs::remove_file(&p)?;
        }
        Err(_) => {}
    }
    output::debug(format_args!("creating fifo {}.", p.display()));
    rustix::fs::mkfifoat(CWD, &p, Mode::from_raw_mode(0o666))?;
    Ok(p)
}

/// Opens a FIFO for writing, waiting up to `timeout` for a reader.
///
/// # Errors
/// `Timeout` without a reader, or the open error.
pub fn open_fifo_write(path: &Path, timeout: Duration) -> Result<File, FifoError> {
    let deadline = Instant::now() + timeout;
    loop {
        match rustix::fs::open(
            path,
            OFlags::WRONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => {
                let flags = rustix::fs::fcntl_getfl(&fd).map_err(std::io::Error::from)?;
                rustix::fs::fcntl_setfl(&fd, flags - OFlags::NONBLOCK)
                    .map_err(std::io::Error::from)?;
                return Ok(File::from(fd));
            }
            Err(rustix::io::Errno::NXIO) => {
                if Instant::now() >= deadline {
                    return Err(FifoError::Timeout(path.to_owned()));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(std::io::Error::from(e).into()),
        }
    }
}

fn q(arg: &[u8]) -> Vec<u8> {
    if let Ok(s) = std::str::from_utf8(arg) {
        return shlex_quote(s).as_bytes().to_vec();
    }
    let mut out = vec![b'\''];
    for &b in arg {
        if b == b'\'' {
            out.extend_from_slice(b"'\"'\"'");
        } else {
            out.push(b);
        }
    }
    out.push(b'\'');
    out
}

fn join<S: AsRef<OsStr>>(args: &[S]) -> Vec<u8> {
    args.iter()
        .map(|a| q(a.as_ref().as_bytes()))
        .collect::<Vec<_>>()
        .join(&b' ')
}

fn invalid(args: &[OsString]) -> Vec<u8> {
    let mut msg = b"Invalid arguments: ".to_vec();
    msg.extend(join(args));
    [b"error ".as_slice(), &q(&msg), b" 2"].concat()
}

/// The shell reply for one NUL-delimited request (`main.py:3879-3962`).
pub fn handle_request(request: &[u8], ctx: &Context, host: &mut impl AppHost) -> Reply {
    let start = request
        .iter()
        .position(|&b| b != 0)
        .unwrap_or(request.len());
    let args: Vec<OsString> = request[start..]
        .split(|&b| b == 0)
        .filter(|_| start < request.len())
        .map(|a| OsString::from_vec(a.to_vec()))
        .collect();
    output::debug(format_args!("args_in {args:?}"));
    let reply = |text: Vec<u8>, stop| Reply {
        args: args.clone(),
        text,
        stop,
    };
    match args.first().map(|a| a.as_bytes()) {
        None => return reply(b"error 'No args given!' 2".to_vec(), false),
        Some(b"stop") => return reply(b"message 'Stopping app daemon.'".to_vec(), true),
        Some(b"ping") => return reply(b"pong".to_vec(), false),
        Some(b"app") => {}
        Some(_) => return reply(invalid(&args), false),
    }
    let Ok(parsed) = parse_args(args.clone(), |k| host.var(k)) else {
        return reply(invalid(&args), false);
    };
    for w in &parsed.warnings {
        output::warning(w);
    }
    let Command::App(a) = parsed.cli.command else {
        return reply(invalid(&args), false);
    };
    let text = match build(&a, a.silent, ctx, host) {
        Ok(Launch::Single(line)) => [b"exec ".as_slice(), &join(&line)].concat(),
        Ok(Launch::PerInstance(all)) => {
            let mut parts: Vec<Vec<u8>> = all
                .iter()
                .map(|i| [join(i), b" &".to_vec()].concat())
                .collect();
            parts.push(b"wait".to_vec());
            parts.join(&b' ')
        }
        Err(e) => [
            b"error ".as_slice(),
            &q(format!("Error: {e}").as_bytes()),
            b" 1",
        ]
        .concat(),
    };
    reply(text, false)
}

/// Serves requests until a `stop` request.
///
/// # Errors
/// FIFO creation, read, and write failures other than a closed client.
pub fn serve(runtime_dir: &Path, mut handle: impl FnMut(&[u8]) -> Reply) -> anyhow::Result<u8> {
    loop {
        let fifo_in = create_fifo(runtime_dir, FIFO_IN)?;
        create_fifo(runtime_dir, FIFO_OUT)?;
        output::debug("reading command...");
        let request = std::fs::read(&fifo_in)?;
        let reply = handle(&request);
        output::normal(format_args!(
            "received: {}\nsent: {}",
            String::from_utf8_lossy(&join(&reply.args)),
            String::from_utf8_lossy(&reply.text)
        ));
        let fifo_out = create_fifo(runtime_dir, FIFO_OUT)?;
        match open_fifo_write(&fifo_out, WRITE_TIMEOUT) {
            Ok(mut f) => match f.write_all(&[reply.text.as_slice(), b"\n"].concat()) {
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => {
                    output::warning(format_args!(
                        "Client closed {} before reply was written",
                        fifo_out.display()
                    ));
                }
                r => r?,
            },
            Err(FifoError::Timeout(p)) => output::warning(format_args!(
                "Timed out waiting for client to read {}, dropping reply",
                p.display()
            )),
            Err(FifoError::Io(e)) => return Err(e.into()),
        }
        if reply.stop {
            output::normal("Exiting.");
            return Ok(0);
        }
    }
}

/// Runs the daemon in `$XDG_RUNTIME_DIR` until `stop` or SIGINT/SIGTERM/SIGHUP.
///
/// # Errors
/// No runtime dir, signal registration, or `serve` failures.
pub fn run() -> anyhow::Result<u8> {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let dir = crate::xdg::runtime_dir()?;
    let mut signals = signal_hook::iterator::Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    std::thread::spawn(move || {
        if let Some(n) = signals.forever().next() {
            output::normal(format_args!("Received signal {n}, stopping app daemon..."));
            std::process::exit(0);
        }
    });
    serve(&dir, |r| {
        handle_request(r, &Context::current(), &mut ProcessHost)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::app::FakeAppHost;
    use crate::entry::testutil::{build_tree, sub_root};
    use crate::output::{Captured, capture};
    use serde_json::Value;
    use std::collections::BTreeMap;
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use std::thread::JoinHandle;
    use std::time::Instant;

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../../tests/parity/fixtures/app.json")).unwrap()
    }

    fn latin1(s: &str) -> Vec<u8> {
        s.chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap())
            .collect()
    }

    struct Daemon {
        _dir: tempfile::TempDir,
        root: PathBuf,
        ctx: Context,
        host: FakeAppHost,
    }

    fn daemon_env(list: &str) -> Daemon {
        let f = fixture();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_owned();
        build_tree(&root, &f["tree"]);
        let list_path = root.join("home/.config/xdg-terminals.list");
        std::fs::write(list_path, list).unwrap();
        std::fs::create_dir(root.join("run")).unwrap();
        let mut env: BTreeMap<String, String> = f["base_env"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), sub_root(v.as_str().unwrap(), &root)))
            .collect();
        env.insert("XDG_RUNTIME_DIR".into(), sub_root("$ROOT/run", &root));
        let ctx = Context::from_env(|k| env.get(k).map(OsString::from), root.join("cwd"));
        let host = FakeAppHost {
            env,
            streams: ("journal".into(), "inherit".into()),
        };
        Daemon {
            _dir: dir,
            root,
            ctx,
            host,
        }
    }

    fn spawn_serve(
        run: PathBuf,
        handle: impl FnMut(&[u8]) -> Reply + Send + 'static,
    ) -> JoinHandle<(anyhow::Result<u8>, Captured)> {
        std::thread::spawn(move || capture(|| serve(&run, handle)))
    }

    fn send(run: &Path, req: &[u8]) -> Vec<u8> {
        let (fin, fout) = (run.join(FIFO_IN), run.join(FIFO_OUT));
        while !(fin.exists() && fout.exists()) {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::write(&fin, req).unwrap();
        std::fs::read(&fout).unwrap()
    }

    #[test]
    fn daemon_fixtures_match() {
        let d = daemon_env("term-x.desktop\n");
        let run = d.root.join("run");
        let Daemon { ctx, mut host, .. } = d;
        let t = spawn_serve(run.clone(), move |r| handle_request(r, &ctx, &mut host));
        let mut bad = Vec::new();
        for row in fixture()["daemon"].as_array().unwrap() {
            let req = latin1(row["request"].as_str().unwrap());
            let want = latin1(&sub_root(row["reply"].as_str().unwrap(), &d.root));
            let got = send(&run, &req);
            if got != want {
                bad.push(format!("{row}: got {:?}", String::from_utf8_lossy(&got)));
            }
        }
        let (rc, _) = t.join().unwrap();
        assert_eq!(rc.unwrap(), 0);
        assert!(bad.is_empty(), "mismatches:\n{}", bad.join("\n"));
    }

    #[test]
    fn create_fifo_makes_fifo() {
        let dir = tempfile::tempdir().unwrap();
        let p = create_fifo(dir.path(), "x").unwrap();
        assert_eq!(p, dir.path().join("x"));
        assert!(std::fs::metadata(&p).unwrap().file_type().is_fifo());
    }

    #[test]
    fn create_fifo_keeps_existing_fifo() {
        let dir = tempfile::tempdir().unwrap();
        let p = create_fifo(dir.path(), "x").unwrap();
        let ino = std::fs::metadata(&p).unwrap().ino();
        create_fifo(dir.path(), "x").unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().ino(), ino);
    }

    #[test]
    fn create_fifo_replaces_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x"), "junk").unwrap();
        let p = create_fifo(dir.path(), "x").unwrap();
        assert!(std::fs::metadata(&p).unwrap().file_type().is_fifo());
    }

    #[test]
    fn open_fifo_write_times_out_without_reader() {
        let dir = tempfile::tempdir().unwrap();
        let p = create_fifo(dir.path(), "x").unwrap();
        let start = Instant::now();
        let err = open_fifo_write(&p, Duration::from_millis(200)).unwrap_err();
        assert!(start.elapsed() >= Duration::from_millis(200));
        assert!(matches!(&err, FifoError::Timeout(t) if *t == p), "{err:?}");
        assert_eq!(err.to_string(), p.display().to_string());
    }

    #[test]
    fn open_fifo_write_succeeds_with_reader() {
        let dir = tempfile::tempdir().unwrap();
        let p = create_fifo(dir.path(), "x").unwrap();
        let rp = p.clone();
        let reader = std::thread::spawn(move || std::fs::read(rp).unwrap());
        let mut f = open_fifo_write(&p, Duration::from_secs(5)).unwrap();
        f.write_all(b"hi").unwrap();
        drop(f);
        assert_eq!(reader.join().unwrap(), b"hi");
    }

    #[test]
    fn closed_client_warns_and_continues_d046() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().to_owned();
        // a reply bigger than the pipe buffer blocks until the client closes
        let t = spawn_serve(run.clone(), |r| Reply {
            args: vec![],
            text: if r == b"stop" {
                b"bye".to_vec()
            } else {
                vec![b'x'; 1 << 20]
            },
            stop: r == b"stop",
        });
        let (fin, fout) = (run.join(FIFO_IN), run.join(FIFO_OUT));
        while !(fin.exists() && fout.exists()) {
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::write(&fin, b"big").unwrap();
        drop(std::fs::File::open(&fout).unwrap());
        assert_eq!(send(&run, b"stop"), b"bye\n");
        let (rc, c) = t.join().unwrap();
        assert_eq!(rc.unwrap(), 0);
        let warn = format!("Client closed {} before reply was written", fout.display());
        assert!(c.stdout.contains(&warn), "{}", c.stdout);
    }

    #[test]
    fn received_log_shows_raw_request_d049() {
        let d = daemon_env("term-x.desktop\n");
        let run = d.root.join("run");
        let Daemon { ctx, mut host, .. } = d;
        let t = spawn_serve(run.clone(), move |r| handle_request(r, &ctx, &mut host));
        send(&run, b"\0app\0-T\0--hold\0--\0okbin");
        send(&run, b"\0stop");
        let (_, c) = t.join().unwrap();
        assert!(
            c.stdout
                .contains("received: app -T --hold -- okbin\nsent: exec "),
            "{}",
            c.stdout
        );
    }

    #[test]
    fn execarg_default_is_reread_per_request_d048() {
        let mut d = daemon_env("term-default.desktop\n/execarg_default:term-default.desktop:--a\n");
        let req = b"\0app\0-T\0--\0okbin";
        let first = handle_request(req, &d.ctx, &mut d.host);
        assert!(
            String::from_utf8_lossy(&first.text).contains("term --a okbin"),
            "{first:?}"
        );
        std::fs::write(
            d.root.join("home/.config/xdg-terminals.list"),
            "term-default.desktop\n/execarg_default:term-default.desktop:--b\n",
        )
        .unwrap();
        let second = handle_request(req, &d.ctx, &mut d.host);
        assert!(
            String::from_utf8_lossy(&second.text).contains("term --b okbin"),
            "{second:?}"
        );
    }

    #[test]
    fn non_utf8_request_gets_reply_d040() {
        let mut d = daemon_env("term-x.desktop\n");
        let r = handle_request(b"\0app\0okbin\0caf\xe9", &d.ctx, &mut d.host);
        assert!(r.text.ends_with(b" okbin 'caf\xe9'"), "{r:?}");
        assert_eq!(
            r.args,
            [
                OsStr::new("app"),
                OsStr::new("okbin"),
                OsStr::from_bytes(b"caf\xe9")
            ]
        );
    }
}
