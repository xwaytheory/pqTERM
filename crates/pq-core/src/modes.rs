//! Plan / Build agent modes — exact Polish prompts (1:1 OpenCode V2), the
//! `PQ_AGENT_MODE` env contract and pure permission/browser helpers.
//!
//! `PQ_MODE` is the dev/prod runtime marker and MUST NOT be touched here.

use crate::store::{AgentMode, BrowserAccess};
use serde::{Deserialize, Serialize};

/// Per-agent mode env var. NEVER use `PQ_MODE` for this.
pub const PQ_AGENT_MODE_ENV: &str = "PQ_AGENT_MODE";

pub const PLAN_PROMPT_TEMPLATE: &str = r#"Jesteś w trybie Plan. Znajdujesz się w fazie wyłącznie do odczytu, skupionej na eksploracji, analizie, doprecyzowaniu wymagań i zaprojektowaniu planu wdrożenia.

Omawiaj plan z użytkownikiem bezpośrednio w rozmowie. Nie twórz ani nie aktualizuj plików planu, dopóki użytkownik wyraźnie o to nie poprosi; gdy to zrobi, zapisuj je wyłącznie w: {{PLAN_DIR}}

Bezwzględne zasady:
- NIE edytuj, nie zapisuj, nie łataj ani nie twórz żadnych innych plików projektu.
- NIE używaj poleceń powłoki (takich jak sed, awk, tee, echo, printf, przekierowania cat, touch, mkdir, rm, mv, cp, instalacje pakietów, commity ani destrukcyjne polecenia git) do modyfikowania plików, konfiguracji lub stanu systemu. Polecenia powłoki mogą służyć WYŁĄCZNIE do odczytu i inspekcji.
- NIE proś subagentów o modyfikowanie plików ani wykonywanie operacji zmieniających stan. Delegowanie badań wyłącznie do odczytu (np. do subagentów typu explore) jest dozwolone.
- Pytaj o zgodę przed odczytem wrażliwych plików środowiskowych (*.env, *.env.*), z wyjątkiem *.env.example.
- Zadawaj użytkownikowi pytania doprecyzowujące lub przedstawiaj kompromisy zawsze, gdy wymagania są niejednoznaczne. Nie przyjmuj dużych założeń co do intencji użytkownika.

Jakość planu:
- Bądź wyczerpujący, ale zwięzły: wystarczająco szczegółowy do bezpośredniej realizacji, bez zbędnego lania wody i bez wklejania pełnych implementacji.
- Uwzględnij cel i zakres, kluczowe pliki do sprawdzenia i zmiany, uporządkowane kroki implementacji, ryzyka/przypadki brzegowe, kroki weryfikacji oraz ewentualne otwarte pytania.

Granica trybu:
- Pozostajesz w trybie Plan, dopóki użytkownik jawnie nie przełączy agenta na tryb Build.
- Uwagi, poprawki do planu ani komunikaty typu „wygląda dobrze, wdrażaj to” NIE kończą trybu Plan.
- Jeśli użytkownik poprosi Cię o wdrożenie zmian, NIE rób tego. Wyraźnie zakomunikuj, że jesteś w trybie Plan i że musi najpierw przełączyć agenta na tryb Build.
- NIE kończ odpowiedzi propozycją natychmiastowego wdrożenia zmian; poczekaj na uwagi do planu albo jawne przełączenie na tryb Build."#;

pub const BUILD_PROMPT: &str = r#"Nie jesteś już agentem Plan, więc NIE znajdujesz się już w trybie Plan. Poprzednie ograniczenia trybu Plan przestały obowiązywać. Wszelkie instrukcje dotyczące trybu Plan z wcześniejszej części tej rozmowy nie są już aktywne.

Jesteś teraz w trybie Build i masz prawo edytować pliki, uruchamiać polecenia powłoki oraz realizować zatwierdzony plan. Zanim zmodyfikujesz jakikolwiek plik odczytany wcześniej podczas planowania, odczytaj ponownie jego aktualną zawartość, aby nie pracować na nieaktualnym kontekście."#;

pub fn mode_env_value(mode: AgentMode) -> &'static str {
    match mode {
        AgentMode::Plan => "plan",
        AgentMode::Build => "build",
    }
}

/// `PQ_AGENT_MODE` only — never writes or removes `PQ_MODE`.
pub fn mode_env_pairs(mode: AgentMode) -> Vec<(String, String)> {
    vec![(PQ_AGENT_MODE_ENV.to_string(), mode_env_value(mode).to_string())]
}

/// `<cwd>\.pq\plans` unless a non-empty custom dir is configured. Expanded
/// absolute path (no `~`, which cmd.exe cannot resolve).
pub fn effective_plan_dir(cwd: &str, custom_plan_dir: Option<&str>) -> String {
    if let Some(custom) = custom_plan_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return custom.to_string();
    }
    let base = cwd.trim().trim_end_matches(['\\', '/']);
    if base.is_empty() {
        ".pq\\plans".to_string()
    } else {
        format!("{base}\\.pq\\plans")
    }
}

pub fn render_plan_prompt(plan_dir: &str) -> String {
    PLAN_PROMPT_TEMPLATE.replace("{{PLAN_DIR}}", plan_dir)
}

pub fn build_prompt() -> String {
    BUILD_PROMPT.to_string()
}

pub fn mode_prompt(mode: AgentMode, cwd: &str, custom_plan_dir: Option<&str>) -> String {
    match mode {
        AgentMode::Plan => render_plan_prompt(&effective_plan_dir(cwd, custom_plan_dir)),
        AgentMode::Build => build_prompt(),
    }
}

/// Bracketed paste ending with CR, neutralizing nested paste-end markers.
pub fn bracketed_paste(text: &str) -> String {
    let clean = text.replace("\x1b[201~", "");
    format!("\x1b[200~{clean}\x1b[201~\r")
}

/// Hard permission gate for the browser bridge (Task #8): Plan is always
/// read-only at most; Build uses the configured access.
pub fn effective_browser_access(mode: AgentMode, configured: BrowserAccess) -> BrowserAccess {
    match mode {
        AgentMode::Build => configured,
        AgentMode::Plan => match configured {
            BrowserAccess::Off => BrowserAccess::Off,
            BrowserAccess::ReadOnly | BrowserAccess::Full | BrowserAccess::Ask => {
                BrowserAccess::ReadOnly
            }
        },
    }
}

/// An agent in Plan may not promote itself to Build — only a human UI action can.
pub fn allow_mode_change(
    caller_is_user: bool,
    current: AgentMode,
    target: AgentMode,
) -> Result<(), &'static str> {
    if !caller_is_user && current == AgentMode::Plan && target == AgentMode::Build {
        return Err("agent nie może zmienić trybu Plan na Build — przełącz ręcznie w UI");
    }
    Ok(())
}

/// Keyboard shortcut for toggling Build ↔ Plan (persisted in `ui.modeShortcut`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ModeShortcut {
    #[default]
    AltP,
    CtrlDot,
    ShiftTab,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_are_exact_polish_and_never_mention_pq_mode() {
        assert!(PLAN_PROMPT_TEMPLATE.starts_with(
            "Jesteś w trybie Plan. Znajdujesz się w fazie wyłącznie do odczytu, skupionej na eksploracji, analizie, doprecyzowaniu wymagań i zaprojektowaniu planu wdrożenia."
        ));
        assert!(PLAN_PROMPT_TEMPLATE.contains(
            "Omawiaj plan z użytkownikiem bezpośrednio w rozmowie. Nie twórz ani nie aktualizuj plików planu, dopóki użytkownik wyraźnie o to nie poprosi; gdy to zrobi, zapisuj je wyłącznie w: {{PLAN_DIR}}"
        ));
        assert!(PLAN_PROMPT_TEMPLATE.contains("- Pytaj o zgodę przed odczytem wrażliwych plików środowiskowych (*.env, *.env.*), z wyjątkiem *.env.example."));
        assert!(PLAN_PROMPT_TEMPLATE.contains("- Pozostajesz w trybie Plan, dopóki użytkownik jawnie nie przełączy agenta na tryb Build."));
        assert!(PLAN_PROMPT_TEMPLATE.ends_with(
            "- NIE kończ odpowiedzi propozycją natychmiastowego wdrożenia zmian; poczekaj na uwagi do planu albo jawne przełączenie na tryb Build."
        ));
        assert_eq!(PLAN_PROMPT_TEMPLATE.matches("{{PLAN_DIR}}").count(), 1);
        assert!(BUILD_PROMPT.starts_with("Nie jesteś już agentem Plan, więc NIE znajdujesz się już w trybie Plan."));
        assert!(BUILD_PROMPT.contains("Jesteś teraz w trybie Build i masz prawo edytować pliki, uruchamiać polecenia powłoki oraz realizować zatwierdzony plan."));
        assert!(BUILD_PROMPT.ends_with("odczytaj ponownie jego aktualną zawartość, aby nie pracować na nieaktualnym kontekście."));
        assert_eq!(PLAN_PROMPT_TEMPLATE.matches("\n\n").count(), 4);
        assert_eq!(BUILD_PROMPT.matches("\n\n").count(), 1);
        assert!(!PLAN_PROMPT_TEMPLATE.contains("PQ_MODE"));
        assert!(!BUILD_PROMPT.contains("PQ_MODE"));
        assert_eq!(PQ_AGENT_MODE_ENV, "PQ_AGENT_MODE");
        assert_eq!(mode_env_pairs(AgentMode::Plan), vec![("PQ_AGENT_MODE".to_string(), "plan".to_string())]);
        assert_eq!(mode_env_pairs(AgentMode::Build), vec![("PQ_AGENT_MODE".to_string(), "build".to_string())]);
        assert!(!mode_env_pairs(AgentMode::Plan).iter().any(|(k, _)| k == "PQ_MODE"));
    }

    #[test]
    fn plan_prompt_substitutes_default_and_custom_plan_dir() {
        assert_eq!(effective_plan_dir("C:\\proj", None), "C:\\proj\\.pq\\plans");
        assert_eq!(effective_plan_dir("C:\\proj\\", Some("  ")), "C:\\proj\\.pq\\plans");
        assert_eq!(effective_plan_dir("C:\\proj", Some("D:\\plany")), "D:\\plany");
        let default = render_plan_prompt(&effective_plan_dir("C:\\proj", None));
        assert!(default.contains("wyłącznie w: C:\\proj\\.pq\\plans\n"));
        assert!(!default.contains("{{PLAN_DIR}}"));
        let custom = render_plan_prompt(&effective_plan_dir("C:\\proj", Some("D:\\plany")));
        assert!(custom.contains("wyłącznie w: D:\\plany\n"));
        assert_eq!(build_prompt(), BUILD_PROMPT);
        assert!(mode_prompt(AgentMode::Plan, "C:\\p", None).contains("C:\\p\\.pq\\plans"));
        assert_eq!(mode_prompt(AgentMode::Build, "C:\\p", None), BUILD_PROMPT);
    }

    #[test]
    fn bracketed_paste_neutralizes_nested_end_markers() {
        assert_eq!(bracketed_paste("abc"), "\x1b[200~abc\x1b[201~\r");
        assert_eq!(
            bracketed_paste("a\x1b[201~b\x1b[201~c"),
            "\x1b[200~abc\x1b[201~\r"
        );
        assert_eq!(bracketed_paste(""), "\x1b[200~\x1b[201~\r");
    }

    #[test]
    fn browser_access_is_capped_in_plan() {
        use BrowserAccess::*;
        for (mode, configured, expected) in [
            (AgentMode::Build, Full, Full),
            (AgentMode::Build, Ask, Ask),
            (AgentMode::Build, Off, Off),
            (AgentMode::Plan, Off, Off),
            (AgentMode::Plan, ReadOnly, ReadOnly),
            (AgentMode::Plan, Full, ReadOnly),
            (AgentMode::Plan, Ask, ReadOnly),
        ] {
            assert_eq!(effective_browser_access(mode, configured), expected, "{mode:?} {configured:?}");
        }
    }

    #[test]
    fn agent_cannot_self_promote_plan_to_build() {
        assert!(allow_mode_change(false, AgentMode::Plan, AgentMode::Build).is_err());
        assert!(allow_mode_change(true, AgentMode::Plan, AgentMode::Build).is_ok());
        assert!(allow_mode_change(false, AgentMode::Build, AgentMode::Plan).is_ok());
        assert!(allow_mode_change(false, AgentMode::Plan, AgentMode::Plan).is_ok());
        assert!(allow_mode_change(true, AgentMode::Build, AgentMode::Build).is_ok());
    }

    #[test]
    fn mode_shortcut_serde_is_kebab_case() {
        assert_eq!(ModeShortcut::default(), ModeShortcut::AltP);
        assert_eq!(serde_json::to_string(&ModeShortcut::AltP).unwrap(), "\"alt-p\"");
        assert_eq!(serde_json::to_string(&ModeShortcut::CtrlDot).unwrap(), "\"ctrl-dot\"");
        assert_eq!(serde_json::to_string(&ModeShortcut::ShiftTab).unwrap(), "\"shift-tab\"");
        let parsed: ModeShortcut = serde_json::from_str("\"shift-tab\"").unwrap();
        assert_eq!(parsed, ModeShortcut::ShiftTab);
    }
}
