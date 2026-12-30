use std::path::PathBuf;

/// Delegates to `pq_core::env` (single source of truth: `PQ_MODE=dev` / non-empty
/// `ELECTRON_RENDERER_URL`; never `cfg!(debug_assertions)`).
pub fn running_dev() -> bool {
    pq_core::env::running_dev()
}

/// Product name: `pqTERM-dev` in dev, `pqTERM` otherwise.
pub fn product_name() -> &'static str {
    pq_core::env::product_name()
}

/// `%APPDATA%\pqTERM-pr` (prod) | `pqTERM-dev` (dev) | `pqTERM-test` (`PQ_EDITION=test`)
/// — userData directory (state, sessions, remote, bin).
pub fn app_data_dir() -> PathBuf {
    pq_core::env::user_data_dir()
}

pub fn home_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

/// bin dir injected into agent PATH: `<profile>\bin`
pub fn app_bin_dir() -> PathBuf {
    app_data_dir().join("bin")
}
