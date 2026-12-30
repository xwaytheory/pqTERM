//! Conservative quota / rate-limit detector for PTY tails and error lines.
//!
//! Only strong provider messages count as a quota signal. Ordinary code
//! (`const limit = 10`, `rateLimit`, comments) must never trigger a handoff.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaKind {
    RateLimit,
    DailyLimit,
    QuotaExceeded,
    UsageLimit,
    Resets,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QuotaSignal {
    pub kind: QuotaKind,
    /// Canonical phrase that matched.
    pub matched: String,
    /// Trimmed source line (ANSI-free), capped to 300 chars.
    pub message: String,
}

const PATTERNS: &[(&str, QuotaKind)] = &[
    (r"(?i)\b429\b[^\n]{0,40}\btoo\s+many\s+requests\b", QuotaKind::RateLimit),
    (r"(?i)\btoo\s+many\s+requests\b", QuotaKind::RateLimit),
    (r"(?i)\brate[\s_-]*limit[\s_-]*exceeded\b", QuotaKind::RateLimit),
    (r"(?i)\bdaily[\s_-]*limit\s+reached\b", QuotaKind::DailyLimit),
    (r"(?i)\bquota[\s_-]*exceeded\b", QuotaKind::QuotaExceeded),
    (r"(?i)\busage[\s_-]*limit\s+reached\b", QuotaKind::UsageLimit),
    (r"(?i)\binsufficient[\s_-]*quota\b", QuotaKind::QuotaExceeded),
    (
        r"(?i)\byou(?:'ve| have)\s+(?:hit|reached)\b[^\n]{0,60}\blimit\b",
        QuotaKind::UsageLimit,
    ),
    (r"(?i)\byou(?:'ve| have)\s+hit\s+your\b[^\n]{0,60}\blimit\b", QuotaKind::UsageLimit),
    (r"(?i)\b(?:usage\s+)?limit\s+(?:will\s+)?resets?\b", QuotaKind::Resets),
    (
        r"(?i)\bprzekroczy(?:łeś|łaś|ł|liście)?\s+limit\b|\bprzekroczono\s+limit\b",
        QuotaKind::UsageLimit,
    ),
];

fn compiled() -> &'static Vec<(QuotaKind, String, Regex)> {
    static CACHE: OnceLock<Vec<(QuotaKind, String, Regex)>> = OnceLock::new();
    CACHE.get_or_init(|| {
        PATTERNS
            .iter()
            .filter_map(|(pat, kind)| Regex::new(pat).ok().map(|re| (*kind, (*pat).to_string(), re)))
            .collect()
    })
}

fn clip(text: &str, max: usize) -> String {
    let t = text.trim();
    if t.chars().count() > max {
        let mut s: String = t.chars().take(max).collect();
        s.push('…');
        s
    } else {
        t.to_string()
    }
}

/// Detect a strong quota / rate-limit message in the tail of a PTY stream.
/// Returns `None` for normal code, comments and variable names.
pub fn detect_quota_limit(tail: &str) -> Option<QuotaSignal> {
    if tail.trim().is_empty() {
        return None;
    }
    let clean = crate::sessions::strip_vt(tail);
    for (kind, _pat, re) in compiled() {
        if let Some(m) = re.find(&clean) {
            // The matching source line (or just the match when it spans lines).
            let line = clean
                .lines()
                .find(|l| re.is_match(l))
                .unwrap_or(m.as_str());
            return Some(QuotaSignal {
                kind: *kind,
                matched: m.as_str().trim().to_string(),
                message: clip(line, 300),
            });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positive_signals() {
        let cases = [
            ("HTTP 429 Too Many Requests", QuotaKind::RateLimit),
            ("Daily limit reached. Try again tomorrow.", QuotaKind::DailyLimit),
            ("Error: quota exceeded for this project", QuotaKind::QuotaExceeded),
            ("You've hit your usage limit. Upgrade to continue.", QuotaKind::UsageLimit),
            ("You have reached your weekly limit", QuotaKind::UsageLimit),
            ("rate limit exceeded, retry later", QuotaKind::RateLimit),
            ("usage limit reached", QuotaKind::UsageLimit),
            ("Your limit resets at 14:00", QuotaKind::Resets),
            ("Przekroczyłeś limit dzienny", QuotaKind::UsageLimit),
        ];
        for (text, kind) in cases {
            let sig = detect_quota_limit(text).unwrap_or_else(|| panic!("missed: {text}"));
            assert_eq!(sig.kind, kind, "text: {text}");
            assert!(!sig.message.is_empty());
        }
        // ANSI-wrapped message still detected.
        let sig = detect_quota_limit("\x1b[31m429 Too Many Requests\x1b[0m").unwrap();
        assert_eq!(sig.kind, QuotaKind::RateLimit);
        assert_eq!(sig.message, "429 Too Many Requests");
    }

    #[test]
    fn negative_code_samples() {
        for text in [
            "const limit = 10",
            "let max_limit = 100",
            "// rate limit helper",
            "const rateLimit = 250",
            "limit: 50",
            "function checkQuota() { return false }",
            "fn rate_limit_check() -> bool { true }",
            "reset_limit_counter();",
            "if (used > limit) throw new Error('over')",
            "quota = 5",
        ] {
            assert!(
                detect_quota_limit(text).is_none(),
                "false positive for {text:?}: {:?}",
                detect_quota_limit(text)
            );
        }
    }
}
