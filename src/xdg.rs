//! pyxdg `BaseDirectory` and `which`.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use rustix::fs::{Access, access};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BaseDirs {
    pub data_home: PathBuf,
    pub data_dirs: Vec<PathBuf>,
    pub config_home: PathBuf,
    pub config_dirs: Vec<PathBuf>,
    pub cache_home: PathBuf,
}

#[derive(Debug, thiserror::Error)]
pub enum XdgError {
    #[error("'XDG_RUNTIME_DIR'")]
    NoRuntimeDir,
}

fn split_colon(s: &OsStr) -> impl Iterator<Item = PathBuf> {
    s.as_bytes()
        .split(|&b| b == b':')
        .filter(|p| !p.is_empty())
        .map(|p| PathBuf::from(OsStr::from_bytes(p)))
}

impl BaseDirs {
    /// pyxdg import-time values.
    pub fn from_env(env: impl Fn(&str) -> Option<OsString>) -> Self {
        let home = match env("HOME") {
            Some(h) => {
                let b = h.as_bytes();
                let end = b.iter().rposition(|&c| c != b'/').map_or(0, |i| i + 1);
                if end == 0 {
                    PathBuf::from("/")
                } else {
                    PathBuf::from(OsStr::from_bytes(&b[..end]))
                }
            }
            None => std::env::home_dir().unwrap_or_else(|| PathBuf::from("~")),
        };
        let nonempty = |k: &str| env(k).filter(|v| !v.is_empty());
        let data_home =
            nonempty("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from);
        let config_home =
            nonempty("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
        let cache_home =
            nonempty("XDG_CACHE_HOME").map_or_else(|| home.join(".cache"), PathBuf::from);
        let data_dirs = std::iter::once(data_home.clone())
            .chain(split_colon(
                &nonempty("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into()),
            ))
            .filter(|p| !p.as_os_str().is_empty())
            .collect();
        let config_dirs = std::iter::once(config_home.clone())
            .chain(split_colon(
                &nonempty("XDG_CONFIG_DIRS").unwrap_or_else(|| "/etc/xdg".into()),
            ))
            .filter(|p| !p.as_os_str().is_empty())
            .collect();
        Self {
            data_home,
            data_dirs,
            config_home,
            config_dirs,
            cache_home,
        }
    }

    /// `config_dirs` joined with `resource`, kept if they exist.
    #[must_use]
    pub fn load_config_paths(&self, resource: &str) -> Vec<PathBuf> {
        existing(&self.config_dirs, resource)
    }

    /// `data_dirs` joined with `resource`, kept if they exist.
    #[must_use]
    pub fn load_data_paths(&self, resource: &str) -> Vec<PathBuf> {
        existing(&self.data_dirs, resource)
    }
}

fn existing(dirs: &[PathBuf], resource: &str) -> Vec<PathBuf> {
    dirs.iter()
        .map(|d| d.join(resource))
        .filter(|p| p.exists())
        .collect()
}

static BASE_DIRS: LazyLock<BaseDirs> =
    LazyLock::new(|| BaseDirs::from_env(|k| std::env::var_os(k)));

/// Base dirs from the process env, read once.
#[must_use]
pub fn base_dirs() -> &'static BaseDirs {
    &BASE_DIRS
}

/// `$XDG_RUNTIME_DIR`, read on every call. An empty value is kept.
///
/// # Errors
/// `NoRuntimeDir` when unset.
pub fn runtime_dir() -> Result<PathBuf, XdgError> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .ok_or(XdgError::NoRuntimeDir)
}

/// `shutil.which(cmd)` with the process `PATH`.
pub fn which(cmd: impl AsRef<OsStr>) -> Option<PathBuf> {
    which_in(cmd.as_ref(), std::env::var_os("PATH").as_deref())
}

fn executable(p: &Path) -> bool {
    p.exists() && access(p, Access::EXISTS | Access::EXEC_OK).is_ok() && !p.is_dir()
}

/// `shutil.which(cmd, path=path)`: unset path means `/bin:/usr/bin`, empty finds nothing.
#[must_use]
pub fn which_in(cmd: &OsStr, path: Option<&OsStr>) -> Option<PathBuf> {
    if cmd.as_bytes().contains(&b'/') {
        let p = PathBuf::from(cmd);
        return executable(&p).then_some(p);
    }
    let path = path.unwrap_or(OsStr::new("/bin:/usr/bin"));
    if path.is_empty() {
        return None;
    }
    path.as_bytes()
        .split(|&b| b == b':')
        .map(|d| Path::new(OsStr::from_bytes(d)).join(cmd))
        .find(|p| executable(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn fixture() -> Value {
        serde_json::from_str(include_str!("../tests/parity/fixtures/xdg.json")).unwrap()
    }

    fn build(root: &Path, tree: &Value) {
        for e in tree.as_array().unwrap() {
            let p = root.join(e["path"].as_str().unwrap());
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            match e["kind"].as_str().unwrap() {
                "dir" => std::fs::create_dir_all(&p).unwrap(),
                "file" => {
                    std::fs::write(&p, "").unwrap();
                    let mode = u32::try_from(e["mode"].as_u64().unwrap()).unwrap();
                    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
                }
                _ => symlink(e["target"].as_str().unwrap(), &p).unwrap(),
            }
        }
    }

    fn strs(v: &Value) -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|s| s.as_str().unwrap().to_owned())
            .collect()
    }

    fn lossy(ps: &[PathBuf]) -> Vec<String> {
        ps.iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn base_dirs_fixtures_match() {
        for case in fixture()["base_dirs"].as_array().unwrap() {
            let env = &case["env"];
            let b = BaseDirs::from_env(|k| env.get(k).map(|v| OsString::from(v.as_str().unwrap())));
            let got = (
                b.data_home.to_string_lossy().into_owned(),
                lossy(&b.data_dirs),
                b.config_home.to_string_lossy().into_owned(),
                lossy(&b.config_dirs),
                b.cache_home.to_string_lossy().into_owned(),
            );
            let want = (
                case["data_home"].as_str().unwrap().to_owned(),
                strs(&case["data_dirs"]),
                case["config_home"].as_str().unwrap().to_owned(),
                strs(&case["config_dirs"]),
                case["cache_home"].as_str().unwrap().to_owned(),
            );
            assert_eq!(got, want, "{env}");
        }
    }

    #[test]
    fn load_paths_fixtures_match() {
        let f = fixture();
        let lp = &f["load_paths"];
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        build(dir.path(), &lp["tree"]);
        let b = BaseDirs::from_env(|k| {
            lp["env"]
                .get(k)
                .map(|v| OsString::from(v.as_str().unwrap().replace("$ROOT", root)))
        });
        for c in lp["cases"].as_array().unwrap() {
            let res = c["resource"].as_str().unwrap();
            let un = |ps: Vec<PathBuf>| -> Vec<String> {
                lossy(&ps)
                    .into_iter()
                    .map(|p| p.replace(root, "$ROOT"))
                    .collect()
            };
            assert_eq!(
                un(b.load_config_paths(res)),
                strs(&c["config"]),
                "config {res}"
            );
            assert_eq!(un(b.load_data_paths(res)), strs(&c["data"]), "data {res}");
        }
    }

    #[test]
    fn which_fixtures_match() {
        let f = fixture();
        let wh = &f["which"];
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_str().unwrap();
        build(dir.path(), &wh["tree"]);
        for c in wh["cases"].as_array().unwrap() {
            let cmd = c["cmd"].as_str().unwrap().replace("$ROOT", root);
            let path = c["path"].as_str().unwrap().replace("$ROOT", root);
            let got = which_in(OsStr::new(&cmd), Some(OsStr::new(&path)))
                .map(|p| p.to_string_lossy().replace(root, "$ROOT"));
            assert_eq!(got.as_deref(), c["result"].as_str(), "{c}");
        }
    }

    #[test]
    fn which_in_unset_path_uses_cs_path() {
        assert!(which_in(OsStr::new("sh"), None).is_some());
    }

    #[test]
    fn no_runtime_dir_error_text_matches_python_keyerror() {
        assert_eq!(XdgError::NoRuntimeDir.to_string(), "'XDG_RUNTIME_DIR'");
    }
}
