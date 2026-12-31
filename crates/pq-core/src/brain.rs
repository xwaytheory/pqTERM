//! WebOrchestrator core logic (pure, no I/O): brain sites, directive parsing,
//! loop safety state, action permissions and report formatting.

use crate::browser::AccessDecision;
use crate::store::{AgentMode, BrowserAccess};

pub const PQ_ORCHESTRATOR_ENV: &str = "PQ_ORCHESTRATOR";
pub const BRAIN_DEFAULT_MAX_ROUNDS: u32 = 25;
pub const BRAIN_MAX_ROUNDS_LIMIT: u32 = 50;
pub const BRAIN_MAX_REPEATED_ERRORS: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrainSite {
    AiStudio,
    ChatGpt,
    Claude,
    Gemini,
    Generic,
}

pub fn detect_brain_site(url: &str) -> BrainSite {
    let lower = url.trim().to_ascii_lowercase();
    if lower.contains("aistudio.google.com") {
        BrainSite::AiStudio
    } else if lower.contains("chatgpt.com") || lower.contains("chat.openai.com") {
        BrainSite::ChatGpt
    } else if lower.contains("claude.ai") {
        BrainSite::Claude
    } else if lower.contains("gemini.google.com") {
        BrainSite::Gemini
    } else {
        BrainSite::Generic
    }
}

pub fn submit_chord(site: BrainSite) -> &'static str {
    match site {
        BrainSite::AiStudio => "Ctrl+Enter",
        BrainSite::ChatGpt | BrainSite::Claude | BrainSite::Gemini | BrainSite::Generic => "Enter",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrainDirective {
    NextTask(String),
    AskUser(String),
    Done(String),
    Plain(String),
}

const MARK_NEXT_TASK: &str = "[[NEXT_TASK]]";
const MARK_ASK_USER: &str = "[[ASK_USER]]";
const MARK_DONE: &str = "[[DONE]]";

/// Finds the last directive marker that sits at the start of a line (after
/// trim). Markers in the middle of a sentence or wrapped in backticks do not
/// count. Exact case only.
pub fn parse_brain_directive(text: &str) -> BrainDirective {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut found: Option<(&'static str, usize, &str)> = None;
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        for (kind, marker) in [
            ("next", MARK_NEXT_TASK),
            ("ask", MARK_ASK_USER),
            ("done", MARK_DONE),
        ] {
            if let Some(rest) = trimmed.strip_prefix(marker) {
                found = Some((kind, idx, rest));
            }
        }
    }
    let Some((kind, idx, rest)) = found else {
        return BrainDirective::Plain(text.trim().to_string());
    };
    match kind {
        "done" => BrainDirective::Done(rest.trim().to_string()),
        "ask" => BrainDirective::AskUser(rest.trim().to_string()),
        _ => {
            let mut body = rest.trim().to_string();
            for line in &lines[idx + 1..] {
                body.push('\n');
                body.push_str(line);
            }
            BrainDirective::NextTask(body.trim().to_string())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopDecision {
    Continue,
    StopMaxRounds,
    StopRepeatedError,
    StopPaused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrainLoopState {
    pub round: u32,
    pub max_rounds: u32,
    pub paused: bool,
    pub last_error_sig: Option<String>,
    pub repeated_error_count: u32,
    pub last_directive: Option<String>,
}

pub fn clamp_max_rounds(n: u32) -> u32 {
    n.clamp(1, BRAIN_MAX_ROUNDS_LIMIT)
}

impl BrainLoopState {
    pub fn new(max_rounds: u32) -> Self {
        Self {
            round: 0,
            max_rounds: clamp_max_rounds(max_rounds),
            paused: false,
            last_error_sig: None,
            repeated_error_count: 0,
            last_directive: None,
        }
    }

    pub fn record_round(&mut self, error_sig: Option<&str>) -> LoopDecision {
        if self.paused {
            return LoopDecision::StopPaused;
        }
        self.round = self.round.saturating_add(1);
        let normalized = error_sig.map(normalize_error_sig).filter(|s| !s.is_empty());
        match normalized {
            Some(sig) => {
                if self.last_error_sig.as_deref() == Some(sig.as_str()) {
                    self.repeated_error_count = self.repeated_error_count.saturating_add(1);
                } else {
                    self.last_error_sig = Some(sig);
                    self.repeated_error_count = 1;
                }
            }
            None => {
                self.last_error_sig = None;
                self.repeated_error_count = 0;
            }
        }
        if self.repeated_error_count >= BRAIN_MAX_REPEATED_ERRORS {
            return LoopDecision::StopRepeatedError;
        }
        if self.round >= self.max_rounds {
            return LoopDecision::StopMaxRounds;
        }
        LoopDecision::Continue
    }

    pub fn reset(&mut self) {
        self.round = 0;
        self.paused = false;
        self.last_error_sig = None;
        self.repeated_error_count = 0;
        self.last_directive = None;
    }

    pub fn stop(&mut self) {
        self.paused = true;
    }

    pub fn resume(&mut self) {
        self.paused = false;
    }
}

/// Lowercases, collapses whitespace and replaces numbers (line/column numbers,
/// timestamps, `0x...` hex values) with placeholders, so two runs of the same
/// error compare equal. Capped at 200 chars.
pub fn normalize_error_sig(raw: &str) -> String {
    let chars: Vec<char> = raw.trim().to_lowercase().chars().collect();
    let mut out = String::new();
    let mut pending_space = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            pending_space = !out.is_empty();
            i += 1;
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        if c == '0' && i + 1 < chars.len() && chars[i + 1] == 'x' {
            let mut j = i + 2;
            while j < chars.len() && chars[j].is_ascii_hexdigit() {
                j += 1;
            }
            out.push_str("0x#");
            i = if j > i + 2 { j } else { i + 2 };
            continue;
        }
        if c.is_ascii_digit() {
            while i < chars.len() && chars[i].is_ascii_digit() {
                i += 1;
            }
            out.push('#');
            continue;
        }
        out.push(c);
        i += 1;
    }
    out.chars().take(200).collect::<String>().trim().to_string()
}

pub fn check_brain_action(orchestrator: bool, configured: BrowserAccess) -> AccessDecision {
    if !orchestrator {
        return AccessDecision::Deny("WebOrchestrator jest wylaczony");
    }
    match configured {
        BrowserAccess::Off => AccessDecision::Deny("Przegladarka jest OFF - ustaw Ask lub Full"),
        BrowserAccess::ReadOnly => {
            AccessDecision::Deny("Tryb ReadOnly nie pozwala wysylac do Mozgu - ustaw Ask lub Full")
        }
        BrowserAccess::Ask => AccessDecision::AskUser,
        BrowserAccess::Full => AccessDecision::Allow,
    }
}

pub fn worker_contract(mode: AgentMode, round: u32, max_rounds: u32) -> String {
    let mode_name = match mode {
        AgentMode::Plan => "PLAN",
        AgentMode::Build => "BUILD",
    };
    format!(
        "KONTRAKT WYKONAWCY WebOrchestrator (tryb {mode_name}, runda {round}/{max_rounds}): wykonujesz tylko jedno zadanie naraz z najnowszego znacznika [[NEXT_TASK]] od Mozgu i nie planujesz samowolnie dalszych krokow. Po kazdym zadaniu wysylasz zwiezly raport przez `pqterm brain report` i czekasz na kolejne polecenie. Na [[ASK_USER]] zatrzymujesz sie natychmiast i pokazujesz pytanie uzytkownikowi. Na [[DONE]] konczysz petle i podsumowujesz wynik. Nie czytasz ani nie wysylasz sekretow."
    )
}

pub fn worker_reminder(round: u32, max_rounds: u32) -> String {
    format!(
        "Przypomnienie Wykonawcy (runda {round}/{max_rounds}): jedno zadanie naraz, po nim `pqterm brain report`, czekaj na [[NEXT_TASK]] / [[ASK_USER]] / [[DONE]]."
    )
}

pub fn format_brain_report(
    status: &str,
    changes: &str,
    results: &str,
    errors: &str,
    max_chars: usize,
) -> String {
    let raw = format!(
        "RAPORT | STATUS: {} | ZMIANY: {} | WYNIKI: {} | BŁĘDY: {}",
        status.trim(),
        changes.trim(),
        results.trim(),
        errors.trim()
    );
    truncate_utf8(&raw, max_chars)
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = 0;
    for (idx, ch) in s.char_indices() {
        let next = idx + ch.len_utf8();
        if next > max_bytes {
            break;
        }
        end = next;
    }
    s[..end].trim_end().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_all_brain_sites_and_submit_chords() {
        assert_eq!(
            detect_brain_site("https://aistudio.google.com/prompts/abc"),
            BrainSite::AiStudio
        );
        assert_eq!(submit_chord(BrainSite::AiStudio), "Ctrl+Enter");
        assert_eq!(detect_brain_site("https://chatgpt.com/c/1"), BrainSite::ChatGpt);
        assert_eq!(detect_brain_site("https://chat.openai.com/"), BrainSite::ChatGpt);
        assert_eq!(submit_chord(BrainSite::ChatGpt), "Enter");
        assert_eq!(detect_brain_site("https://claude.ai/chat/1"), BrainSite::Claude);
        assert_eq!(submit_chord(BrainSite::Claude), "Enter");
        assert_eq!(
            detect_brain_site("https://gemini.google.com/app"),
            BrainSite::Gemini
        );
        assert_eq!(submit_chord(BrainSite::Gemini), "Enter");
        assert_eq!(detect_brain_site("https://example.com/x"), BrainSite::Generic);
        assert_eq!(submit_chord(BrainSite::Generic), "Enter");
        assert_eq!(
            detect_brain_site("HTTPS://AIStudio.Google.com/x"),
            BrainSite::AiStudio
        );
    }

    #[test]
    fn parses_directives_at_line_start_and_ignores_quotes() {
        assert_eq!(
            parse_brain_directive("  zwykla odpowiedz  "),
            BrainDirective::Plain("zwykla odpowiedz".into())
        );
        let quoted = "Opis znacznika `[[NEXT_TASK]]` nie jest poleceniem.";
        assert_eq!(
            parse_brain_directive(quoted),
            BrainDirective::Plain(quoted.trim().into())
        );
        let quoted_line = "`[[NEXT_TASK]]` w klamrach";
        assert_eq!(
            parse_brain_directive(quoted_line),
            BrainDirective::Plain(quoted_line.into())
        );
        let mid = "ponizej [[DONE]] w srodku zdania";
        assert_eq!(parse_brain_directive(mid), BrainDirective::Plain(mid.into()));
        assert_eq!(
            parse_brain_directive("[[DONE]] Gotowe."),
            BrainDirective::Done("Gotowe.".into())
        );
        assert_eq!(
            parse_brain_directive("  [[ASK_USER]] Zgoda?"),
            BrainDirective::AskUser("Zgoda?".into())
        );
        let task = "Wstep\n[[NEXT_TASK]] ZADANIE #1\nlinia A\nlinia B\n";
        assert_eq!(
            parse_brain_directive(task),
            BrainDirective::NextTask("ZADANIE #1\nlinia A\nlinia B".into())
        );
        let multi = "[[NEXT_TASK]] stare\n[[DONE]] koniec";
        assert_eq!(parse_brain_directive(multi), BrainDirective::Done("koniec".into()));
        let lower = "[[next_task]] male";
        assert_eq!(parse_brain_directive(lower), BrainDirective::Plain(lower.into()));
    }

    #[test]
    fn loop_stops_on_max_rounds_repeated_errors_and_pause() {
        let mut s = BrainLoopState::new(3);
        assert_eq!(s.round, 0);
        assert_eq!(s.max_rounds, 3);
        assert_eq!(s.record_round(None), LoopDecision::Continue);
        assert_eq!(s.record_round(None), LoopDecision::Continue);
        assert_eq!(s.record_round(None), LoopDecision::StopMaxRounds);
        assert_eq!(BrainLoopState::new(0).max_rounds, 1);
        assert_eq!(BrainLoopState::new(999).max_rounds, BRAIN_MAX_ROUNDS_LIMIT);
        let mut one = BrainLoopState::new(1);
        assert_eq!(one.record_round(None), LoopDecision::StopMaxRounds);

        let mut s = BrainLoopState::new(10);
        assert_eq!(
            s.record_round(Some("Error at 12:30:01 line 42 hex 0xDEAD")),
            LoopDecision::Continue
        );
        assert_eq!(
            s.record_round(Some("error at 15:44:59 line 99 hex 0xBEEF")),
            LoopDecision::StopRepeatedError
        );
        assert_eq!(s.repeated_error_count, 2);

        let mut s = BrainLoopState::new(10);
        assert_eq!(s.record_round(Some("error A 1")), LoopDecision::Continue);
        assert_eq!(s.record_round(Some("error B 2")), LoopDecision::Continue);
        assert_eq!(s.repeated_error_count, 1);
        assert_eq!(
            s.record_round(Some("error B 3")),
            LoopDecision::StopRepeatedError
        );

        let mut s = BrainLoopState::new(10);
        assert_eq!(s.record_round(Some("boom 1")), LoopDecision::Continue);
        assert_eq!(s.record_round(None), LoopDecision::Continue);
        assert_eq!(s.repeated_error_count, 0);
        assert!(s.last_error_sig.is_none());

        let mut s = BrainLoopState::new(5);
        s.stop();
        assert!(s.paused);
        assert_eq!(s.record_round(None), LoopDecision::StopPaused);
        assert_eq!(s.round, 0);
        s.resume();
        assert!(!s.paused);
        assert_eq!(s.record_round(None), LoopDecision::Continue);
        assert_eq!(s.round, 1);
        s.stop();
        s.reset();
        assert_eq!(s.round, 0);
        assert!(!s.paused);
        assert_eq!(s.max_rounds, 5);
        assert!(s.last_error_sig.is_none());
        assert_eq!(s.repeated_error_count, 0);
        assert!(s.last_directive.is_none());

        let long = "x".repeat(500);
        assert_eq!(normalize_error_sig(&long).chars().count(), 200);
    }

    #[test]
    fn brain_action_checks_orchestrator_and_access() {
        assert!(matches!(
            check_brain_action(false, BrowserAccess::Full),
            AccessDecision::Deny(m) if m.contains("wylaczony")
        ));
        assert!(matches!(
            check_brain_action(true, BrowserAccess::Off),
            AccessDecision::Deny(m) if m.contains("OFF")
        ));
        assert!(matches!(
            check_brain_action(true, BrowserAccess::ReadOnly),
            AccessDecision::Deny(m) if m.contains("ReadOnly")
        ));
        assert_eq!(
            check_brain_action(true, BrowserAccess::Ask),
            AccessDecision::AskUser
        );
        assert_eq!(
            check_brain_action(true, BrowserAccess::Full),
            AccessDecision::Allow
        );
    }

    #[test]
    fn worker_contract_and_reminder_state_the_rules() {
        let contract = worker_contract(AgentMode::Build, 2, 5);
        assert!(contract.contains("2/5"));
        assert!(contract.contains("pqterm brain report"));
        assert!(contract.contains("[[NEXT_TASK]]"));
        assert!(contract.contains("[[ASK_USER]]"));
        assert!(contract.contains("[[DONE]]"));
        let reminder = worker_reminder(3, 5);
        assert!(reminder.contains("3/5"));
        assert!(reminder.contains("pqterm brain report"));
        assert!(reminder.contains("[[ASK_USER]]"));
        assert!(reminder.contains("[[DONE]]"));
        assert!(!reminder.contains('\n'));
    }

    #[test]
    fn format_brain_report_is_compact_and_truncates_utf8() {
        let out = format_brain_report("OK", "2 pliki", "testy 5/5", "brak", 500);
        assert!(out.starts_with("RAPORT"));
        assert!(out.contains("STATUS: OK"));
        assert!(out.contains("ZMIANY: 2 pliki"));
        assert!(out.contains("WYNIKI: testy 5/5"));
        assert!(out.contains("BŁĘDY: brak"));

        let polish = format_brain_report("OK", "ąćęłńóśźż ĄĆĘŁŃÓŚŹŻ", "wynik", "brak", 30);
        assert!(polish.len() <= 30);
        assert!(polish.is_char_boundary(polish.len()));
        assert!(!polish.contains('\u{FFFD}'));

        for limit in [0usize, 1, 2, 3, 5, 7, 11, 17, 30] {
            let s = format_brain_report("OK", "ąę", "łó", "śż", limit);
            assert!(s.len() <= limit, "limit {limit}: {s:?}");
            assert!(s.is_char_boundary(s.len()));
        }
    }
}
