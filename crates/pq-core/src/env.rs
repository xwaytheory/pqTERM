//! Product mode and Windows user-data paths (Electron `env.ts` twin).
//!
//! `PQ_MODE` is the dev/prod marker (`dev` | `prod`), never the Plan/Build switch.
//! Profiles: prod → `pqTERM-pr`, dev → `pqTERM-dev`, test (`PQ_EDITION=test`) → `pqTERM-test`.
//! User data: `%APPDATA%\{pqTERM-pr|pqTERM-dev|pqTERM-test}` (AppData\Roaming on Windows).

use std::env;
use std::path::PathBuf;

/// Pure `runningDev()`: non-empty `ELECTRON_RENDERER_URL` or `PQ_MODE=dev`.
pub fn running_dev_for(pq_mode: Option<&str>, renderer_url: Option<&str>) -> bool {
    matches!(renderer_url, Some(v) if !v.is_empty()) || pq_mode == Some("dev")
}

/// True when running in the development product profile.
pub fn running_dev() -> bool {
    running_dev_for(
        env::var("PQ_MODE").ok().as_deref(),
        env::var("ELECTRON_RENDERER_URL").ok().as_deref(),
    )
}

/// Pure `productName()`: `pqTERM-dev` in dev, `pqTERM` otherwise.
pub fn product_name_for(pq_mode: Option<&str>, renderer_url: Option<&str>) -> &'static str {
    if running_dev_for(pq_mode, renderer_url) {
        "pqTERM-dev"
    } else {
        "pqTERM"
    }
}

/// Product display name (`pqTERM-dev` | `pqTERM`).
pub fn product_name() -> &'static str {
    product_name_for(
        env::var("PQ_MODE").ok().as_deref(),
        env::var("ELECTRON_RENDERER_URL").ok().as_deref(),
    )
}

/// Pure `profileDirName()`: `PQ_EDITION=test` wins, then dev, then prod.
pub fn profile_dir_name_for(
    pq_edition: Option<&str>,
    renderer_url: Option<&str>,
    pq_mode: Option<&str>,
) -> &'static str {
    if pq_edition == Some("test") {
        "pqTERM-test"
    } else if running_dev_for(pq_mode, renderer_url) {
        "pqTERM-dev"
    } else {
        "pqTERM-pr"
    }
}

/// Canonical profile directory name (`pqTERM-pr` | `pqTERM-dev` | `pqTERM-test`).
pub fn profile_dir_name() -> &'static str {
    profile_dir_name_for(
        env::var("PQ_EDITION").ok().as_deref(),
        env::var("ELECTRON_RENDERER_URL").ok().as_deref(),
        env::var("PQ_MODE").ok().as_deref(),
    )
}

/// Windows roaming AppData root (`%APPDATA%`), typically
/// `C:\Users\<user>\AppData\Roaming`.
///
/// Falls back to `{HOME|USERPROFILE}/AppData/Roaming` when `APPDATA` is unset
/// (non-Windows or stripped env — still useful for unit tests).
pub fn appdata_roaming() -> PathBuf {
    if let Ok(p) = env::var("APPDATA") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = env::var_os("HOME")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("AppData").join("Roaming")
}

/// `%APPDATA%\{profile_dir_name}` — Electron `app.getPath('userData')` twin.
pub fn user_data_dir() -> PathBuf {
    appdata_roaming().join(profile_dir_name())
}

/// `%APPDATA%\{profile}` for an explicit profile label
/// (`pqTERM-pr` | `pqTERM-dev` | `pqTERM-test`).
pub fn user_data_dir_for(product: &str) -> PathBuf {
    appdata_roaming().join(product)
}

/// Official profile directory `%APPDATA%\pqTERM-pr`. Startup does not read old `pq`.
pub fn prod_user_data_dir() -> PathBuf {
    user_data_dir_for("pqTERM-pr")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Serialize env-mutating tests (process-global env).
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn clear_mode_vars() {
        env::remove_var("PQ_MODE");
        env::remove_var("PQ_EDITION");
        env::remove_var("ELECTRON_RENDERER_URL");
    }

    #[test]
    fn pure_profile_rules() {
        assert_eq!(profile_dir_name_for(None, None, None), "pqTERM-pr");
        assert_eq!(profile_dir_name_for(None, None, Some("prod")), "pqTERM-pr");
        assert_eq!(profile_dir_name_for(None, Some("http://localhost:5173"), None), "pqTERM-dev");
        assert_eq!(profile_dir_name_for(None, None, Some("dev")), "pqTERM-dev");
        // PQ_EDITION=test wins over dev
        assert_eq!(profile_dir_name_for(Some("test"), Some("http://localhost:5173"), Some("dev")), "pqTERM-test");
        assert_eq!(profile_dir_name_for(Some("test"), None, None), "pqTERM-test");
        // empty URL is not dev
        assert_eq!(profile_dir_name_for(None, Some(""), None), "pqTERM-pr");
    }

    #[test]
    fn product_name_prod_by_default() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_mode_vars();
        assert!(!running_dev());
        assert_eq!(product_name(), "pqTERM");
        assert_eq!(profile_dir_name(), "pqTERM-pr");
    }

    #[test]
    fn running_dev_via_pq_mode() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_mode_vars();
        env::set_var("PQ_MODE", "dev");
        assert!(running_dev());
        assert_eq!(product_name(), "pqTERM-dev");
        assert_eq!(profile_dir_name(), "pqTERM-dev");
        clear_mode_vars();
    }

    #[test]
    fn running_dev_via_electron_renderer_url() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_mode_vars();
        env::set_var("ELECTRON_RENDERER_URL", "http://localhost:5173");
        assert!(running_dev());
        assert_eq!(product_name(), "pqTERM-dev");
        assert_eq!(profile_dir_name(), "pqTERM-dev");
        clear_mode_vars();
    }

    #[test]
    fn edition_test_wins_over_dev() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_mode_vars();
        env::set_var("PQ_EDITION", "test");
        assert!(!running_dev());
        assert_eq!(profile_dir_name(), "pqTERM-test");
        env::set_var("PQ_MODE", "dev");
        assert_eq!(profile_dir_name(), "pqTERM-test");
        assert_eq!(product_name(), "pqTERM-dev");
        clear_mode_vars();
    }

    #[test]
    fn user_data_dir_respects_appdata() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_mode_vars();
        let prev = env::var_os("APPDATA");
        env::set_var("APPDATA", r"C:\Temp\FakeAppData");
        assert_eq!(
            user_data_dir(),
            PathBuf::from(r"C:\Temp\FakeAppData\pqTERM-pr")
        );
        env::set_var("PQ_MODE", "dev");
        assert_eq!(
            user_data_dir(),
            PathBuf::from(r"C:\Temp\FakeAppData\pqTERM-dev")
        );
        env::set_var("PQ_EDITION", "test");
        assert_eq!(
            user_data_dir(),
            PathBuf::from(r"C:\Temp\FakeAppData\pqTERM-test")
        );
        clear_mode_vars();
        match prev {
            Some(v) => env::set_var("APPDATA", v),
            None => env::remove_var("APPDATA"),
        }
    }

    #[test]
    fn prod_user_data_dir_ignores_dev_mode() {
        let _g = ENV_LOCK.lock().unwrap();
        clear_mode_vars();
        let prev = env::var_os("APPDATA");
        env::set_var("APPDATA", r"D:\Roaming");
        env::set_var("PQ_MODE", "dev");
        assert_eq!(prod_user_data_dir(), PathBuf::from(r"D:\Roaming\pqTERM-pr"));
        clear_mode_vars();
        match prev {
            Some(v) => env::set_var("APPDATA", v),
            None => env::remove_var("APPDATA"),
        }
    }
}
