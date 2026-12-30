//! Pane activity — faithful port of Electron `src/main/attention.ts` and
//! `src/main/pane-activity.ts`.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

/// `PaneActivityKind` wire type — exact shape expected by the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaneActivityKind {
    Running,
    Quiet,
    Ready,
    Waiting,
    Attention,
    Exited,
    Error,
}

/// `PaneActivity` wire type — exact shape expected by the renderer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneActivity {
    pub kind: PaneActivityKind,
    pub at: i64,
    pub unread: bool,
}

// ------------------------------------------------------------------ attention.ts

/// Strip CSI/OSC/escape noise so the tail reads like the visible screen.
pub fn strip_controls(s: &str) -> String {
    static OSC: OnceLock<Regex> = OnceLock::new();
    static STR: OnceLock<Regex> = OnceLock::new();
    static CSI: OnceLock<Regex> = OnceLock::new();
    static CTRL: OnceLock<Regex> = OnceLock::new();
    let osc = OSC.get_or_init(|| Regex::new(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)").unwrap());
    let st = STR.get_or_init(|| Regex::new(r"\x1b[P^_X][^\x1b]*(?:\x1b\\|\x07)").unwrap());
    let csi = CSI.get_or_init(|| Regex::new(r"\x1b[\[\]()#;?][0-9;?]*[ -/]*[@-~]").unwrap());
    let ctrl = CTRL.get_or_init(|| Regex::new(r"[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]").unwrap());
    let s = osc.replace_all(s, " ");
    let s = st.replace_all(&s, " ");
    let s = csi.replace_all(&s, "");
    let s = ctrl.replace_all(&s, " ");
    s.to_string()
}

fn box_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[\s\u{2500}-\u{257f}\u{2580}-\u{259f}|]").unwrap())
}

/// Last few non-empty, control-free lines of the tail — what the user can see.
pub fn visible_lines(raw: &str, count: usize) -> Vec<String> {
    static SPLIT: OnceLock<Regex> = OnceLock::new();
    let split = SPLIT.get_or_init(|| Regex::new(r"\r?\n").unwrap());
    let stripped = strip_controls(raw);
    let lines: Vec<String> = split
        .split(&stripped)
        .map(|l| box_re().replace_all(l, " ").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    let skip = lines.len().saturating_sub(count);
    lines[skip..].to_vec()
}

fn question_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::RegexBuilder::new(
            r"\[\s*Y\s*/\s*N\s*\]|\(\s*Y\s*/\s*N\s*\)|\d\s*\.\s*(Yes|No|Tak|Nie)\b|(?:^|\s)(?:❯|›|>)\s*\d\s*\.\s*(?:Yes|No|Tak|Nie)\b|do you want|would you like|are you sure|proceed\b[^.\n]{0,40}\?|\ballow\b[^.\n]{0,40}\?|\bapprove\b[^.\n]{0,40}\?|needs? your (?:permission|approval|input|answer|response)|wants to run|czy chcesz|czy mam (?:kontynuować|uruchomić)|wybierz (?:opcję|jedną)|potrzebuje twojej zgody|zapytanie",
        )
        .case_insensitive(true)
        .build()
        .unwrap()
    })
}

/// A yes/no affordance in the last lines: the CLI is blocked on the user.
pub fn is_question(lines: &[String]) -> bool {
    let re = question_re();
    lines.iter().any(|l| re.is_match(l))
}

// ------------------------------------------------------------------ pane-activity.ts

const IDLE_MS: i64 = 30_000;
const WAITING_MS: i64 = 60_000;
const BEL_COOLDOWN_MS: i64 = 5_000;
const QUESTION_MS: i64 = 15_000;
const BEL_CONFIRM_MS: i64 = 2_500;
const RAW_TAIL: usize = 800;
const NEG: i64 = i64::MIN / 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Control {
    Osc,
    String,
}

#[derive(Debug, Clone)]
struct Entry {
    activity: PaneActivity,
    ended: bool,
    control: Option<Control>,
    escape: bool,
    last_output_at: i64,
    last_bell_at: i64,
    bell_at: i64,
    attention_at: i64,
    last_semantic: Option<PaneActivityKind>,
    waiting_announced: bool,
    asked: bool,
    saw_output: bool,
    raw: String,
    guessed: bool,
}

pub type ActivityChange = Box<dyn FnMut(&str, Option<&PaneActivity>) + Send>;
pub type ActivityAlert = Box<dyn FnMut(&str, PaneActivityKind) + Send>;
pub type ActivityClock = Box<dyn Fn() -> i64 + Send>;

/// Pure pane-activity state: which panes are running, quiet (silence — NOT
/// completion), semantically ready/waiting (agent events), or exited.
pub struct PaneActivityTracker {
    entries: BTreeMap<String, Entry>,
    on_change: ActivityChange,
    on_alert: ActivityAlert,
    now: ActivityClock,
}

impl PaneActivityTracker {
    pub fn new(on_change: ActivityChange, on_alert: ActivityAlert, now: ActivityClock) -> Self {
        PaneActivityTracker {
            entries: BTreeMap::new(),
            on_change,
            on_alert,
            now,
        }
    }

    /// Wall-clock constructor (milliseconds since epoch).
    pub fn with_system_clock(on_change: ActivityChange, on_alert: ActivityAlert) -> Self {
        PaneActivityTracker::new(
            on_change,
            on_alert,
            Box::new(|| {
                use std::time::{SystemTime, UNIX_EPOCH};
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis() as i64)
                    .unwrap_or(0)
            }),
        )
    }

    fn fresh(&self, kind: PaneActivityKind, _agent: bool) -> Entry {
        let at = (self.now)();
        Entry {
            activity: PaneActivity {
                kind,
                at,
                unread: false,
            },
            ended: false,
            control: None,
            escape: false,
            last_output_at: at,
            last_bell_at: NEG,
            bell_at: NEG,
            attention_at: NEG,
            last_semantic: None,
            waiting_announced: false,
            asked: false,
            saw_output: false,
            raw: String::new(),
            guessed: false,
        }
    }

    pub fn start(&mut self, pane_id: &str, agent: bool) {
        let e = self.fresh(PaneActivityKind::Running, agent);
        let activity = e.activity.clone();
        self.entries.insert(pane_id.to_string(), e);
        (self.on_change)(pane_id, Some(&activity));
    }

    /// Terminal output: BEL = attention (with cooldown); OSC/DCS BELs are not bells.
    pub fn output(&mut self, pane_id: &str, data: &str) {
        let Some(e) = self.entries.get_mut(pane_id) else {
            return;
        };
        if e.ended || data.is_empty() {
            return;
        }
        let now = (self.now)();
        let was_attention = e.activity.kind == PaneActivityKind::Attention;
        e.last_output_at = now;
        e.waiting_announced = false;
        e.guessed = false;
        e.saw_output = true;
        e.raw.push_str(data);
        let raw_len = e.raw.chars().count();
        if raw_len > RAW_TAIL {
            e.raw = e.raw.chars().skip(raw_len - RAW_TAIL).collect();
        }
        let reset_running = matches!(
            e.activity.kind,
            PaneActivityKind::Quiet | PaneActivityKind::Waiting
        );
        let mut bell = false;
        for ch in data.chars() {
            if let Some(control) = e.control {
                if (control == Control::Osc && ch == '\x07') || (e.escape && ch == '\\') {
                    e.control = None;
                }
                e.escape = ch == '\x1b';
                continue;
            }
            if ch == '\x1b' {
                e.escape = true;
                continue;
            }
            if e.escape {
                e.escape = false;
                if ch == ']' {
                    e.control = Some(Control::Osc);
                } else if matches!(ch, 'P' | 'X' | '^' | '_') {
                    e.control = Some(Control::String);
                }
                if e.control.is_some() {
                    continue;
                }
            }
            if ch == '\x07' {
                bell = true;
            }
        }
        let bell_candidate = bell && e.last_bell_at + BEL_COOLDOWN_MS <= now;
        if bell_candidate {
            e.last_bell_at = now;
            e.bell_at = now;
        } else {
            e.bell_at = NEG;
        }
        let clear_attention = was_attention && !bell && e.attention_at < now;
        if clear_attention {
            e.activity.unread = false;
        }
        if reset_running {
            self.set_kind(pane_id, PaneActivityKind::Running, false);
        }
        if clear_attention {
            self.set_kind(pane_id, PaneActivityKind::Running, false);
        }
    }

    /// The CLI sent an explicit notification request (OSC 9 / 99 / 777).
    pub fn notice(&mut self, pane_id: &str, _title: &str, _body: &str) {
        let t = (self.now)();
        let Some(e) = self.entries.get_mut(pane_id) else {
            return;
        };
        if e.ended {
            return;
        }
        e.last_output_at = t;
        e.waiting_announced = false;
        e.last_semantic = Some(PaneActivityKind::Attention);
        e.attention_at = t;
        self.set_kind(pane_id, PaneActivityKind::Attention, true);
    }

    /// Semantic event from the agent/hook layer: ready | waiting | attention | error | running.
    pub fn signal(&mut self, pane_id: &str, kind: PaneActivityKind) {
        let t = (self.now)();
        let Some(e) = self.entries.get_mut(pane_id) else {
            return;
        };
        if e.ended || e.last_semantic == Some(kind) {
            return;
        }
        e.last_semantic = Some(kind);
        if kind == PaneActivityKind::Attention {
            e.attention_at = t;
        }
        self.set_kind(pane_id, kind, kind != PaneActivityKind::Running);
        if kind != PaneActivityKind::Running {
            (self.on_alert)(pane_id, kind);
        }
    }

    /// Natural process end: alert once. Intentional close: no alert, drop state.
    pub fn exit(&mut self, pane_id: &str, code: i32, intentional: bool) {
        if intentional {
            self.remove(pane_id);
            return;
        }
        let Some(e) = self.entries.get_mut(pane_id) else {
            return;
        };
        if e.ended {
            return;
        }
        e.ended = true;
        let kind = if code == 0 {
            PaneActivityKind::Exited
        } else {
            PaneActivityKind::Error
        };
        self.set_kind(pane_id, kind, true);
        (self.on_alert)(pane_id, kind);
    }

    pub fn acknowledge(&mut self, pane_id: &str) {
        let next = match self.entries.get_mut(pane_id) {
            Some(e) if e.activity.unread => {
                e.activity.unread = false;
                Some(e.activity.clone())
            }
            _ => None,
        };
        if let Some(activity) = next {
            (self.on_change)(pane_id, Some(&activity));
        }
    }

    /// Input was written to the pane's PTY (keystroke, paste, drop, bridge/board command).
    pub fn input(&mut self, pane_id: &str) {
        let t = (self.now)();
        let Some(e) = self.entries.get_mut(pane_id) else {
            return;
        };
        if e.ended {
            return;
        }
        e.last_output_at = t;
        e.waiting_announced = false;
        e.guessed = false;
        e.asked = true;
    }

    fn confirm_bell(&mut self, pane_id: &str, t: i64) {
        let promote = match self.entries.get(pane_id) {
            Some(e) => {
                if e.ended || e.bell_at == NEG {
                    false
                } else {
                    t - e.last_output_at >= BEL_CONFIRM_MS
                }
            }
            None => false,
        };
        if !promote {
            return;
        }
        if let Some(e) = self.entries.get_mut(pane_id) {
            e.bell_at = NEG;
            e.attention_at = t;
        }
        self.set_kind(pane_id, PaneActivityKind::Attention, true);
        (self.on_alert)(pane_id, PaneActivityKind::Attention);
    }

    fn guess(&mut self, pane_id: &str, t: i64) {
        let trigger = match self.entries.get(pane_id) {
            Some(e) => {
                if e.ended || e.guessed || !e.saw_output {
                    false
                } else if matches!(
                    e.activity.kind,
                    PaneActivityKind::Attention
                        | PaneActivityKind::Exited
                        | PaneActivityKind::Error
                ) {
                    false
                } else if t - e.last_output_at < QUESTION_MS {
                    false
                } else if !e.asked {
                    false
                } else {
                    is_question(&visible_lines(&e.raw, 4))
                }
            }
            None => false,
        };
        if !trigger {
            return;
        }
        if let Some(e) = self.entries.get_mut(pane_id) {
            e.guessed = true;
            e.last_semantic = None;
        }
        self.signal(pane_id, PaneActivityKind::Attention);
    }

    /// Silence after activity: 'quiet' at IDLE_MS, then 'waiting' at WAITING_MS.
    pub fn tick(&mut self) {
        let t = (self.now)();
        let ids: Vec<String> = self.entries.keys().cloned().collect();
        for id in ids {
            self.confirm_bell(&id, t);
            self.guess(&id, t);
            let need_quiet = match self.entries.get(&id) {
                Some(e) => {
                    let in_block = e.ended
                        || matches!(
                            e.activity.kind,
                            PaneActivityKind::Running | PaneActivityKind::Quiet
                        );
                    in_block
                        && e.activity.kind == PaneActivityKind::Running
                        && t - e.last_output_at >= IDLE_MS
                }
                None => false,
            };
            if need_quiet {
                self.set_kind(&id, PaneActivityKind::Quiet, false);
            }
            let need_waiting = match self.entries.get_mut(&id) {
                Some(e) => {
                    let in_block = e.ended
                        || matches!(
                            e.activity.kind,
                            PaneActivityKind::Running | PaneActivityKind::Quiet
                        );
                    let cond = in_block
                        && !e.waiting_announced
                        && t - e.last_output_at >= WAITING_MS
                        && (e.activity.kind == PaneActivityKind::Quiet
                            || (e.activity.kind == PaneActivityKind::Running
                                && t - e.last_output_at >= WAITING_MS));
                    if cond {
                        e.waiting_announced = true;
                    }
                    cond
                }
                None => false,
            };
            if need_waiting {
                self.set_kind(&id, PaneActivityKind::Waiting, false);
            }
        }
    }

    pub fn remove(&mut self, pane_id: &str) {
        if self.entries.remove(pane_id).is_some() {
            (self.on_change)(pane_id, None);
        }
    }

    pub fn get(&self) -> HashMap<String, PaneActivity> {
        self.entries
            .iter()
            .map(|(id, e)| (id.clone(), e.activity.clone()))
            .collect()
    }

    fn set_kind(&mut self, pane_id: &str, kind: PaneActivityKind, unread: bool) -> bool {
        let now = (self.now)();
        let next = match self.entries.get(pane_id) {
            Some(e) => {
                let next = PaneActivity {
                    kind,
                    at: now,
                    unread: unread || e.activity.unread,
                };
                if next.kind == e.activity.kind && next.at - e.activity.at < 50 {
                    return false;
                }
                next
            }
            None => return false,
        };
        if let Some(e) = self.entries.get_mut(pane_id) {
            e.activity = next.clone();
        }
        (self.on_change)(pane_id, Some(&next));
        true
    }

    pub fn dispose(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;

    fn strip(s: &str) -> String {
        strip_controls(s)
    }

    #[test]
    fn controls_and_box_drawing_stripped() {
        assert_eq!(strip("\x1b[2J\x1b[32mHello\x1b[0m"), "Hello");
        assert_eq!(strip("\x1b]0;title\x07text"), " text");
        assert_eq!(
            visible_lines("a\nb\n│ > │\n", 4),
            vec!["a".to_string(), "b".to_string(), ">".to_string()]
        );
    }

    #[test]
    fn question_samples_detected() {
        let samples = [
            "Do you want to proceed?\n❯ 1. Yes\n  2. No, tell Claude what to do differently\nEsc to cancel",
            "╭─────────────────────────────────────╮\n│ Do you want to run this command? │\n│ npm test                          │\n╰─────────────────────────────────────╯\n❯ 1. Yes\n  2. No\n",
            "Allow command?\n│ python build.py\n└─ yes / no",
            "Would you like to apply this patch?\n1. Yes, apply\n2. No",
            "Allow execution of: rm -rf build ? [Y/n]",
            "Do you want to proceed? (y/n)",
            "Authorize this command: [y/N]",
            "permission.asked\n│ Do you want to run `rm -rf` ?\n│ ❯ 1. Yes\n│   2. No",
            "omp wants to run Bash",
            "Hermes needs your permission to use sudo",
        ];
        for text in samples {
            assert!(is_question(&visible_lines(text, 4)), "{text}");
        }
    }

    #[test]
    fn not_questions_are_rejected() {
        let samples = [
            "I picked BFS over DFS because the graph is unweighted. Why?\n\nThe answer is in src/grid.ts.",
            "⠋ Thinking… 12s",
            "running tests\n15 passing\nDone in 4s",
            "PS C:\\Users\\pq> ",
            "+  const x = 1\n-  const y = 2",
            "streaming…\n\n│\n│ ❯ │\n│\nBuild auto · zen",
            "Answer ready\n│ ❯ │",
        ];
        for text in samples {
            assert!(!is_question(&visible_lines(text, 4)), "{text}");
        }
    }

    struct Fixture {
        tracker: PaneActivityTracker,
        now: Arc<AtomicI64>,
        alerts: Arc<std::sync::Mutex<Vec<(String, PaneActivityKind)>>>,
        changes: Arc<std::sync::Mutex<Vec<(String, Option<PaneActivity>)>>>,
    }

    fn fixture() -> Fixture {
        let now = Arc::new(AtomicI64::new(0));
        let alerts = Arc::new(std::sync::Mutex::new(Vec::new()));
        let changes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let n1 = now.clone();
        let _ = n1;
        let a1 = alerts.clone();
        let c1 = changes.clone();
        let n2 = now.clone();
        let tracker = PaneActivityTracker::new(
            Box::new(move |id, act| {
                c1.lock().unwrap().push((id.to_string(), act.cloned()));
            }),
            Box::new(move |id, kind| {
                a1.lock().unwrap().push((id.to_string(), kind));
            }),
            Box::new(move || n2.load(Ordering::SeqCst)),
        );
        Fixture {
            tracker,
            now,
            alerts,
            changes,
        }
    }

    impl Fixture {
        fn alert_ids(&self) -> Vec<String> {
            self.alerts.lock().unwrap().iter().map(|(id, _)| id.clone()).collect()
        }
        fn alert_kinds(&self) -> Vec<PaneActivityKind> {
            self.alerts.lock().unwrap().iter().map(|(_, k)| *k).collect()
        }
        fn set_now(&self, v: i64) {
            self.now.store(v, Ordering::SeqCst);
        }
    }

    #[test]
    fn bel_alerts_after_stop_per_pane_with_cooldown() {
        let mut f = fixture();
        f.tracker.start("a", false);
        f.tracker.start("b", false);
        f.tracker.output("a", "\x07");
        f.tracker.output("b", "\x07");
        assert!(f.alert_ids().is_empty());
        f.set_now(2_500);
        f.tracker.tick();
        assert_eq!(f.alert_ids(), vec!["a", "b"]);
        f.set_now(3_000);
        f.tracker.output("a", "\x07\x07");
        f.set_now(5_500);
        f.tracker.tick();
        assert_eq!(f.alert_ids(), vec!["a", "b"]);
        f.set_now(8_000);
        f.tracker.output("a", "\x07");
        f.set_now(10_500);
        f.tracker.tick();
        assert_eq!(f.alert_ids(), vec!["a", "b", "a"]);
    }

    #[test]
    fn bel_while_cli_keeps_working_never_alerts() {
        let mut f = fixture();
        f.tracker.start("p", false);
        for i in 0..20 {
            f.set_now((i + 1) * 1_000);
            f.tracker.output("p", &format!("\x07step {i} of the patch\r\n"));
            f.tracker.tick();
        }
        assert!(f.alert_kinds().is_empty());
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Running);
        assert!(!f.tracker.get()["p"].unread);
    }

    #[test]
    fn bel_attention_latches_and_new_output_clears_it() {
        let mut f = fixture();
        f.set_now(1_000);
        f.tracker.start("p", false);
        f.tracker.output("p", "\x07");
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Running);
        f.set_now(3_500);
        f.tracker.tick();
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Attention);
        assert!(f.tracker.get()["p"].unread);
        assert_eq!(f.alert_kinds(), vec![PaneActivityKind::Attention]);
        f.set_now(4_000);
        f.tracker.output("p", "the user answered and the agent kept going");
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Running);
        assert!(!f.tracker.get()["p"].unread);
        f.tracker.notice("p", "omp", "Complete");
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Attention);
        f.tracker.output("p", "\x1b]9;Complete\x07");
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Attention);
        f.set_now(5_000);
        f.tracker.tick();
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Attention);
    }

    #[test]
    fn osc_terminators_do_not_consume_bel_cooldown() {
        let mut f = fixture();
        f.set_now(10_000);
        f.tracker.start("pane", false);
        f.tracker.output("pane", "\x1b");
        f.tracker.output("pane", "]0;title");
        f.tracker.output("pane", "\x07");
        assert!(f.alert_ids().is_empty());
        f.tracker.output("pane", "\x07");
        assert!(f.alert_ids().is_empty());
    }

    #[test]
    fn silence_is_not_completion_and_exit_alerts_once() {
        let mut f = fixture();
        f.tracker.start("p", false);
        f.set_now(30_000);
        f.tracker.tick();
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Quiet);
        assert!(f.alert_kinds().is_empty());
        f.tracker.output("p", "working");
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Running);
        f.tracker.exit("p", 1, false);
        f.tracker.exit("p", 1, false);
        f.tracker.output("p", "\x07");
        f.tracker.signal("p", PaneActivityKind::Running);
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Error);
        assert_eq!(f.alert_kinds(), vec![PaneActivityKind::Error]);
        f.tracker.start("p", false);
        f.tracker.exit("p", 0, true);
        assert!(!f.tracker.get().contains_key("p"));
        assert_eq!(f.alert_kinds(), vec![PaneActivityKind::Error]);
    }

    #[test]
    fn silence_after_work_escalates_to_waiting_once() {
        let mut f = fixture();
        f.tracker.start("p", false);
        f.tracker.output("p", "working…");
        f.set_now(30_000);
        f.tracker.tick();
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Quiet);
        f.set_now(59_999);
        f.tracker.tick();
        assert!(f.alert_kinds().is_empty());
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Quiet);
        f.set_now(60_000);
        f.tracker.tick();
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Waiting);
        assert!(f.alert_kinds().is_empty());
        f.set_now(300_000);
        f.tracker.tick();
        assert!(f.alert_kinds().is_empty());
        f.tracker.output("p", "more work");
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Running);
        f.set_now(350_000);
        f.tracker.tick();
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Quiet);
        f.set_now(360_000);
        f.tracker.tick();
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Waiting);
        assert!(f.alert_kinds().is_empty());
    }

    #[test]
    fn fresh_pane_stays_quiet_silence_never_alerts() {
        let mut f = fixture();
        f.tracker.start("fresh", false);
        f.tracker.output("fresh", "freebuff v1 — start coding for free\r\n");
        f.set_now(30_000);
        f.tracker.tick();
        assert_eq!(f.tracker.get()["fresh"].kind, PaneActivityKind::Quiet);
        f.set_now(60_000);
        f.tracker.tick();
        f.set_now(3_600_000);
        f.tracker.tick();
        assert_eq!(f.tracker.get()["fresh"].kind, PaneActivityKind::Waiting);
        assert!(f.alert_kinds().is_empty());
        f.tracker.input("fresh");
        f.set_now(f.now.load(Ordering::SeqCst) + 60_000);
        f.tracker.tick();
        assert_eq!(f.tracker.get()["fresh"].kind, PaneActivityKind::Waiting);
        assert!(f.alert_kinds().is_empty());
    }

    #[test]
    fn control_string_bel_does_not_alert_before_fragmented_st() {
        for prefix in ['P', 'X', '^', '_'] {
            let mut f = fixture();
            f.set_now(10_000);
            f.tracker.start("p", false);
            f.tracker.output("p", &format!("\x1b{prefix}payload\x07"));
            f.tracker.output("p", "\x07\x1b");
            assert!(f.alert_ids().is_empty());
            f.tracker.output("p", "\\\x07");
            f.set_now(12_500);
            f.tracker.tick();
            assert_eq!(f.alert_ids(), vec!["p"]);
        }
    }

    #[test]
    fn blocked_prompt_alerts_once_and_answer_clears_it() {
        let mut f = fixture();
        f.tracker.start("q", true);
        f.tracker.output(
            "q",
            "╭──────────────────────────────╮\r\n│ Do you want to proceed? │\r\n╰──────────────────────────────╯\r\n❯ 1. Yes\r\n  2. No\r\n",
        );
        f.tracker.input("q");
        f.set_now(14_999);
        f.tracker.tick();
        assert!(f.alert_kinds().is_empty());
        f.set_now(15_000);
        f.tracker.tick();
        assert_eq!(f.alert_kinds(), vec![PaneActivityKind::Attention]);
        assert_eq!(f.tracker.get()["q"].kind, PaneActivityKind::Attention);
        assert!(f.tracker.get()["q"].unread);
        f.set_now(40_000);
        f.tracker.tick();
        assert_eq!(f.alert_kinds(), vec![PaneActivityKind::Attention]);
        f.set_now(40_001);
        f.tracker.output("q", "yes\r\n");
        assert_eq!(f.tracker.get()["q"].kind, PaneActivityKind::Running);
        assert!(!f.tracker.get()["q"].unread);
        f.tracker.output("q", "Do you want to proceed?\r\n❯ 1. Yes\r\n");
        f.tracker.input("q");
        f.set_now(60_000);
        f.tracker.tick();
        assert_eq!(
            f.alert_kinds(),
            vec![PaneActivityKind::Attention, PaneActivityKind::Attention]
        );
    }

    #[test]
    fn empty_agent_input_box_never_alerts() {
        let mut f = fixture();
        f.tracker.start("agent", true);
        f.tracker.output(
            "agent",
            "streaming…\r\n│\r\n│ ❯ │\r\n│\r\nBuild auto · zen\r\n",
        );
        f.tracker.input("agent");
        for at in [60_000, 90_000, 300_000, 900_000] {
            f.set_now(at);
            f.tracker.tick();
        }
        assert!(f.alert_kinds().is_empty());
        assert_eq!(f.tracker.get()["agent"].kind, PaneActivityKind::Waiting);
    }

    #[test]
    fn unasked_pane_and_latched_bel_are_never_guessed() {
        let mut f = fixture();
        f.tracker.start("p", true);
        f.tracker.output("p", "Do you want to proceed?\r\n❯ 1. Yes\r\n");
        f.set_now(120_000);
        f.tracker.tick();
        assert!(f.alert_kinds().is_empty());
        assert_eq!(f.tracker.get()["p"].kind, PaneActivityKind::Waiting);

        f.tracker.start("b", true);
        f.tracker.output("b", "Do you want to proceed?\r\n❯ 1. Yes\r\n");
        f.tracker.input("b");
        f.tracker.output("b", "\x07");
        f.set_now(130_000);
        f.tracker.tick();
        assert_eq!(f.alert_kinds(), vec![PaneActivityKind::Attention]);
        f.set_now(140_000);
        f.tracker.tick();
        assert_eq!(f.alert_kinds(), vec![PaneActivityKind::Attention]);
    }

    #[test]
    fn never_output_pane_is_not_guessed() {
        let mut f = fixture();
        f.tracker.start("empty", true);
        f.tracker.input("empty");
        f.set_now(500_000);
        f.tracker.tick();
        assert!(f.alert_kinds().is_empty());
        assert!(!f.tracker.get()["empty"].unread);
    }

    #[test]
    fn acknowledge_clears_unread_and_remove_emits_null() {
        let mut f = fixture();
        f.tracker.start("p", false);
        f.tracker.notice("p", "", "done");
        assert!(f.tracker.get()["p"].unread);
        f.tracker.acknowledge("p");
        assert!(!f.tracker.get()["p"].unread);
        f.tracker.remove("p");
        assert!(!f.tracker.get().contains_key("p"));
        let last = f.changes.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last.0, "p");
        assert!(last.1.is_none());
    }

    #[test]
    fn activity_json_shape_matches_renderer() {
        let a = PaneActivity {
            kind: PaneActivityKind::Attention,
            at: 42,
            unread: true,
        };
        let v = serde_json::to_value(&a).unwrap();
        assert_eq!(v, serde_json::json!({"kind": "attention", "at": 42, "unread": true}));
    }
}
