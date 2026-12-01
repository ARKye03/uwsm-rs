//! Build-time configuration baked in by `cargo xtask install`.

macro_rules! env_or {
    ($name:literal, $default:literal) => {
        match option_env!($name) {
            Some(v) => v,
            None => $default,
        }
    };
}

pub const PROJECT_NAME: &str = "uwsm";
pub const PROJECT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const BIN_NAME: &str = "uwsm";
pub const BIN_PATH: &str = env_or!("UWSM_BIN_PATH", "/usr/bin/uwsm");
pub const SH_BIN: &str = env_or!("UWSM_SH_BIN", "sh");
pub const WAITPID_BIN: &str = env_or!("UWSM_WAITPID_BIN", "waitpid");
pub const WHIPTAIL_BIN: &str = env_or!("UWSM_WHIPTAIL_BIN", "whiptail");
pub const PKG_LIBEXEC_DIR: &str = env_or!("UWSM_PKG_LIBEXEC_DIR", "/usr/libexec/uwsm");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bin_path_defaults_to_usr_bin_uwsm_when_env_unset() {
        // only meaningful when built without UWSM_BIN_PATH, as cargo test is
        if option_env!("UWSM_BIN_PATH").is_none() {
            assert_eq!(BIN_PATH, "/usr/bin/uwsm");
        }
    }

    #[test]
    fn project_version_matches_cargo_version() {
        assert_eq!(PROJECT_VERSION, "0.28.0");
    }
}
