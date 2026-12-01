//! `cargo xtask bench-app`: startup latency of `uwsm app`.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};

fn time_once(bin: &str, path: &str) -> Result<Duration> {
    let start = Instant::now();
    let out = Command::new(bin)
        .args(["app", "--", "true"])
        .env("PATH", path)
        .output()?;
    let elapsed = start.elapsed();
    if !out.status.success() {
        bail!(
            "{bin} app -- true failed: {}\n{}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(elapsed)
}

fn bench(label: &str, bin: &str, path: &str, runs: u32) -> Result<f64> {
    time_once(bin, path)?;
    let mut times = Vec::new();
    for _ in 0..runs {
        times.push(time_once(bin, path)?.as_secs_f64() * 1000.0);
    }
    let mean = times.iter().sum::<f64>() / f64::from(runs);
    let min = times.iter().copied().fold(f64::INFINITY, f64::min);
    println!("{label}: mean {mean:.2} ms, min {min:.2} ms, {runs} runs");
    Ok(mean)
}

pub fn bench_app(runs: u32, compare: Option<&str>) -> Result<()> {
    if runs == 0 {
        bail!("--runs must be at least 1");
    }
    crate::cargo(&["build", "--release", "--locked", "-p", "uwsm"])?;
    let tmp = std::env::temp_dir().join(format!("uwsm-bench-{}", std::process::id()));
    let bin = tmp.join("bin");
    fs::create_dir_all(&bin)?;
    let stub = bin.join("systemd-run");
    fs::write(&stub, "#!/bin/sh\nexit 0\n")?;
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755))?;
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let release = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/release/uwsm");
    let result = (|| {
        let ours = bench("uwsm-rs", &release.to_string_lossy(), &path, runs)?;
        if let Some(cmd) = compare {
            let theirs = bench(cmd, cmd, &path, runs)?;
            println!("speedup: {:.1}x", theirs / ours);
        }
        Ok(())
    })();
    fs::remove_dir_all(&tmp)?;
    result
}
