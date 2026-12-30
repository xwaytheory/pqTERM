//! Auto-title adoption — faithful port of Electron `src/main/pane-title.ts`.

use crate::osc::{is_cli_brand_only, strip_cli_prefix, CliIdentity};
use crate::store::PaneState;

/// True when a CLI-provided title looks like a filesystem path (not a session title).
pub fn looks_like_path_title(title: &str) -> bool {
    let t = title.trim();
    if t.is_empty() {
        return false;
    }
    let bytes = t.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
    {
        return true;
    }
    if t.contains('/') || t.contains('\\') {
        let lower = t.to_lowercase();
        const EXTS: &[&str] = &[".exe", ".cmd", ".bat", ".js", ".mjs", ".dll"];
        if EXTS.iter().any(|e| lower.ends_with(e)) {
            return true;
        }
    }
    false
}

/// Adopt a CLI-generated title only while the pane is in automatic-title mode.
/// Returns `None` when the pane stays unchanged.
pub fn adopt_auto_title(
    pane: &PaneState,
    title: &str,
    cli: &CliIdentity,
    engine_name: &str,
) -> Option<PaneState> {
    if pane.title_locked == Some(true) || pane.engine.is_none() {
        return None;
    }
    let next_title = strip_cli_prefix(title, cli);
    let next_title = next_title.trim();

    if is_cli_brand_only(title, cli) {
        if pane.title == engine_name {
            return None;
        }
        let mut next = pane.clone();
        next.title = engine_name.to_string();
        return Some(next);
    }
    if next_title.is_empty()
        || looks_like_path_title(next_title)
        || next_title == pane.title
    {
        return None;
    }
    let mut next = pane.clone();
    next.title = next_title.to_string();
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engines::EngineId;
    use crate::store::PaneState;

    fn pane(title: &str, locked: Option<bool>) -> PaneState {
        let mut p: PaneState = serde_json::from_value(serde_json::json!({
            "id": "pane",
            "engine": "omp",
            "title": title,
            "titleLocked": locked
        }))
        .unwrap();
        p.engine = Some(EngineId::Omp);
        p
    }

    fn cli() -> CliIdentity {
        CliIdentity::from_parts("omp", "Omp", None)
    }

    #[test]
    fn cli_title_adopted_only_in_auto_mode() {
        let unlocked = pane("Omp", Some(false));
        let next = adopt_auto_title(&unlocked, "omp: session", &cli(), "Omp").unwrap();
        assert_eq!(next.title, "session");
        let locked = pane("Własny tytuł", Some(true));
        assert!(adopt_auto_title(&locked, "omp: session", &cli(), "Omp").is_none());
    }

    #[test]
    fn brand_only_resets_to_engine_name() {
        let unlocked = pane("stary tytuł", Some(false));
        let next = adopt_auto_title(&unlocked, "π", &cli(), "Omp").unwrap();
        assert_eq!(next.title, "Omp");
        let already = pane("Omp", Some(false));
        assert!(adopt_auto_title(&already, "Omp:", &cli(), "Omp").is_none());
    }

    #[test]
    fn rejects_empty_paths_and_no_engine() {
        let unlocked = pane("Omp", Some(false));
        assert!(adopt_auto_title(&unlocked, "", &cli(), "Omp").is_none());
        assert!(adopt_auto_title(&unlocked, r"C:\Users\pq\proj", &cli(), "Omp").is_none());
        assert!(adopt_auto_title(&unlocked, "src/app.js", &cli(), "Omp").is_none());
        let mut no_engine = unlocked.clone();
        no_engine.engine = None;
        assert!(adopt_auto_title(&no_engine, "omp: session", &cli(), "Omp").is_none());
    }

    #[test]
    fn title_locked_missing_false_or_none_follows_cli() {
        let p = pane("Omp", None);
        assert_eq!(adopt_auto_title(&p, "omp: x", &cli(), "Omp").unwrap().title, "x");
        let p = pane("Omp", Some(false));
        assert_eq!(adopt_auto_title(&p, "omp: x", &cli(), "Omp").unwrap().title, "x");
    }
}
