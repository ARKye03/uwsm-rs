//! Shared test helpers: corpus trees and the entries fixture.

use std::fs::{self, File, Permissions};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use serde_json::Value;

static FIXTURE: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../tests/parity/fixtures/entries.json")).unwrap()
});

pub(crate) fn fixture() -> &'static Value {
    &FIXTURE
}

pub(crate) fn sub_root(s: &str, root: &Path) -> String {
    s.replace("$ROOT", root.to_str().unwrap())
}

/// Materializes a tree spec like `upstream.build_tree`.
pub(crate) fn build_tree(root: &Path, tree: &Value) {
    let mut modes = Vec::new();
    for e in tree.as_array().unwrap() {
        let p = root.join(e["path"].as_str().unwrap());
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        match e["kind"].as_str().unwrap() {
            "dir" => fs::create_dir_all(&p).unwrap(),
            "symlink" => symlink(sub_root(e["target"].as_str().unwrap(), root), &p).unwrap(),
            _ => {
                let bytes: Vec<u8> = match e.get("bytes") {
                    Some(b) => b
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|x| u8::try_from(x.as_u64().unwrap()).unwrap())
                        .collect(),
                    None => e
                        .get("content")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .as_bytes()
                        .to_vec(),
                };
                fs::write(&p, bytes).unwrap();
                let mtime = e
                    .get("mtime")
                    .and_then(Value::as_f64)
                    .unwrap_or(1_700_000_000.0);
                File::options()
                    .write(true)
                    .open(&p)
                    .unwrap()
                    .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs_f64(mtime))
                    .unwrap();
                let mode = e.get("mode").and_then(Value::as_u64).unwrap_or(0o644);
                modes.push((p, u32::try_from(mode).unwrap()));
            }
        }
    }
    for (p, mode) in modes {
        fs::set_permissions(p, Permissions::from_mode(mode)).unwrap();
    }
}
