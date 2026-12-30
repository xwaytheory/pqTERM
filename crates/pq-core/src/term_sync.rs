//! Output stream safety for the desktop `term:data` bridge.
//!
//! The renderer runs xterm.js 5.5.0, which does **not** implement DEC mode 2026
//! (Synchronized Output). Modern TUIs wrap each frame in `ESC[?2026h ... ESC[?2026l`;
//! without buffering the renderer paints half-written frames (missing glyphs,
//! flicker/stutter). We buffer the frame on the Rust side until the close marker,
//! keep a hard size/time safety valve, coalesce small reads (~10 ms / 64 KB), and
//! never split a multi-byte UTF-8 character across emitted packets.

pub const COALESCE_WINDOW_MS: u64 = 10;
pub const COALESCE_MAX_BYTES: usize = 64 * 1024;
pub const SYNC_MAX_BYTES: usize = 256 * 1024;
pub const SYNC_TIMEOUT_MS: u64 = 120;

const SYNC_START: &[u8] = b"\x1b[?2026h";
const SYNC_END: &[u8] = b"\x1b[?2026l";

/// Length of the longest prefix of `buf` that does not end inside a UTF-8
/// sequence (a trailing incomplete char stays for the next packet).
fn utf8_safe_prefix_len(buf: &[u8]) -> usize {
    if buf.is_empty() {
        return 0;
    }
    let mut first_cont = buf.len();
    while first_cont > 0 && (buf[first_cont - 1] & 0xC0) == 0x80 {
        first_cont -= 1;
    }
    if first_cont == 0 {
        // only continuation bytes — malformed, pass through as-is
        return buf.len();
    }
    let lead_idx = first_cont - 1;
    let lead = buf[lead_idx];
    let need = if lead >= 0xF0 {
        4
    } else if lead >= 0xE0 {
        3
    } else if lead >= 0xC0 {
        2
    } else {
        1
    };
    if buf.len() - lead_idx < need {
        lead_idx
    } else {
        buf.len()
    }
}

/// Combined byte-stream coalescer + DEC 2026 Synchronized Output frame buffer.
pub struct TermSync {
    in_sync: bool,
    frame: Vec<u8>,
    frame_started_ms: u64,
    ready: Vec<u8>,
    ready_since_ms: Option<u64>,
    esc_pending: Vec<u8>,
}

impl Default for TermSync {
    fn default() -> Self {
        Self::new()
    }
}

impl TermSync {
    pub fn new() -> Self {
        Self {
            in_sync: false,
            frame: Vec::new(),
            frame_started_ms: 0,
            ready: Vec::new(),
            ready_since_ms: None,
            esc_pending: Vec::new(),
        }
    }

    pub fn in_sync(&self) -> bool {
        self.in_sync
    }

    pub fn pending_len(&self) -> usize {
        self.frame.len() + self.ready.len() + self.esc_pending.len()
    }

    fn push_ready(&mut self, bytes: &[u8], now_ms: u64) {
        if bytes.is_empty() {
            return;
        }
        if self.ready.is_empty() {
            self.ready_since_ms = Some(now_ms);
        }
        self.ready.extend_from_slice(bytes);
    }

    fn append_target(&mut self, bytes: &[u8], now_ms: u64) {
        if bytes.is_empty() {
            return;
        }
        if self.in_sync {
            self.frame.extend_from_slice(bytes);
        } else {
            self.push_ready(bytes, now_ms);
        }
    }

    fn start_sync(&mut self, now_ms: u64) {
        if self.in_sync {
            return;
        }
        self.in_sync = true;
        self.frame.clear();
        self.frame_started_ms = now_ms;
    }

    fn end_sync(&mut self, now_ms: u64) {
        if !self.in_sync {
            return;
        }
        self.in_sync = false;
        let frame = std::mem::take(&mut self.frame);
        self.push_ready(&frame, now_ms);
    }

    fn push_byte(&mut self, b: u8, now_ms: u64) {
        if !self.esc_pending.is_empty() {
            self.esc_pending.push(b);
            if SYNC_START.starts_with(&self.esc_pending) || SYNC_END.starts_with(&self.esc_pending) {
                if self.esc_pending == SYNC_START {
                    self.esc_pending.clear();
                    self.start_sync(now_ms);
                    return;
                }
                if self.esc_pending == SYNC_END {
                    self.esc_pending.clear();
                    self.end_sync(now_ms);
                    return;
                }
                return;
            }
            // Not a marker prefix any more: flush the held bytes (including this
            // byte) as normal output once, never re-process `b`.
            let pending = std::mem::take(&mut self.esc_pending);
            self.append_target(&pending, now_ms);
            return;
        }
        if b == 0x1b {
            self.esc_pending.push(b);
        } else {
            self.append_target(&[b], now_ms);
        }
    }

    /// Feed raw PTY bytes (may split markers or UTF-8 characters anywhere).
    pub fn push(&mut self, data: &[u8], now_ms: u64) {
        for &b in data {
            self.push_byte(b, now_ms);
        }
        // Hard size safety: a TUI that opened 2026h and never closes it must not
        // grow the held frame unbounded.
        if self.in_sync && self.frame.len() >= SYNC_MAX_BYTES {
            let frame = std::mem::take(&mut self.frame);
            self.in_sync = false;
            self.push_ready(&frame, now_ms);
        }
    }

    fn take_ready_bytes(&mut self, now_ms: u64, force: bool) -> Option<Vec<u8>> {
        if self.ready.is_empty() {
            return None;
        }
        let due = force
            || self.ready.len() >= COALESCE_MAX_BYTES
            || now_ms.saturating_sub(self.ready_since_ms.unwrap_or(now_ms)) >= COALESCE_WINDOW_MS;
        if !due {
            return None;
        }
        let cut = if force {
            self.ready.len()
        } else {
            utf8_safe_prefix_len(&self.ready)
        };
        if cut == 0 {
            return None;
        }
        let out: Vec<u8> = self.ready.drain(..cut).collect();
        if self.ready.is_empty() {
            self.ready_since_ms = None;
        } else if self.ready_since_ms.is_none() {
            self.ready_since_ms = Some(now_ms);
        }
        Some(out)
    }

    /// Pop bytes ready to send as one `term:data` packet, honouring coalescing,
    /// 64 KB limit and DEC 2026 close / 120 ms / 256 KB safety valves.
    pub fn take_ready(&mut self, now_ms: u64, force: bool) -> Option<Vec<u8>> {
        if self.in_sync {
            let over = self.frame.len() >= SYNC_MAX_BYTES;
            let timed_out = now_ms.saturating_sub(self.frame_started_ms) >= SYNC_TIMEOUT_MS;
            if force || over || timed_out {
                let frame = std::mem::take(&mut self.frame);
                self.in_sync = false;
                self.push_ready(&frame, now_ms);
                return self.take_ready_bytes(now_ms, true);
            }
            return None;
        }
        self.take_ready_bytes(now_ms, force)
    }

    /// Next time `take_ready` wants to be called even without new input.
    pub fn next_deadline_ms(&self, now_ms: u64) -> Option<u64> {
        let mut d: Option<u64> = None;
        if self.in_sync {
            let dl = self.frame_started_ms.saturating_add(SYNC_TIMEOUT_MS);
            if self.frame.len() >= SYNC_MAX_BYTES {
                return Some(now_ms);
            }
            d = Some(d.map_or(dl, |x| x.min(dl)));
        } else if self.ready.len() >= COALESCE_MAX_BYTES {
            return Some(now_ms);
        }
        if !self.ready.is_empty() {
            let dl = self
                .ready_since_ms
                .unwrap_or(now_ms)
                .saturating_add(COALESCE_WINDOW_MS);
            d = Some(d.map_or(dl, |x| x.min(dl)));
        }
        d
    }

    /// On exit: dump any buffered frame/bytes (including a partial marker prefix).
    pub fn flush_all(&mut self, now_ms: u64) -> Option<Vec<u8>> {
        let pending = std::mem::take(&mut self.esc_pending);
        if !pending.is_empty() {
            self.append_target(&pending, now_ms);
        }
        if self.in_sync {
            let frame = std::mem::take(&mut self.frame);
            self.in_sync = false;
            self.push_ready(&frame, now_ms);
        }
        self.take_ready_bytes(now_ms, true)
    }
}

fn sequence_end(buf: &[u8], start: usize) -> Option<usize> {
    if start + 1 >= buf.len() {
        return None;
    }
    let kind = buf[start + 1];
    if kind == b'[' {
        let mut i = start + 2;
        while i < buf.len() {
            let c = buf[i];
            if (0x40..=0x7e).contains(&c) {
                return Some(i);
            }
            i += 1;
        }
        return None;
    }
    if matches!(kind, b']' | b'P' | b'X' | b'^' | b'_') {
        let mut i = start + 2;
        while i < buf.len() {
            let c = buf[i];
            if c == 0x07 {
                return Some(i);
            }
            if c == 0x1b && i + 1 < buf.len() && buf[i + 1] == b'\\' {
                return Some(i + 1);
            }
            i += 1;
        }
        return None;
    }
    let mut i = start + 1;
    while i < buf.len() {
        let c = buf[i];
        if (0x30..=0x7e).contains(&c) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Trim `buf` from the head to at most `max` bytes without starting in the
/// middle of a UTF-8 continuation or inside an escape sequence.
pub fn trim_tail_safe(buf: &mut Vec<u8>, max: usize) {
    if buf.len() <= max {
        return;
    }
    let mut cut = buf.len() - max;
    // 1. Never start on a UTF-8 continuation byte.
    while cut < buf.len() && (buf[cut] & 0xC0) == 0x80 {
        cut += 1;
    }
    // 2. If an escape sequence starting before `cut` spans across it, skip to
    //    the end of that sequence (so the replay never starts with `[31m...`).
    let window_start = cut.saturating_sub(256);
    if let Some(esc) = buf[window_start..cut].iter().rposition(|&b| b == 0x1b) {
        let esc = window_start + esc;
        match sequence_end(buf, esc) {
            Some(end) if end >= cut => cut = end + 1,
            None => cut = buf.len(),
            _ => {}
        }
    }
    if cut >= buf.len() {
        buf.clear();
    } else {
        buf.drain(..cut);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_and_flush_normal(data: &[u8]) -> Vec<u8> {
        let mut s = TermSync::new();
        s.push(data, 0);
        // force immediate path check via coalescing deadline
        let mut out = Vec::new();
        let mut t = 0;
        while let Some(chunk) = s.take_ready(t, false) {
            out.extend_from_slice(&chunk);
            t += COALESCE_WINDOW_MS;
        }
        out.extend(s.flush_all(1000).unwrap_or_default());
        out
    }

    #[test]
    fn normal_stream_coalesces_and_flushes_at_window_or_limit() {
        let mut s = TermSync::new();
        s.push(b"hello", 100);
        assert!(s.take_ready(105, false).is_none());
        assert_eq!(s.take_ready(110, false).unwrap(), b"hello");
        assert!(s.take_ready(120, false).is_none());

        // 64 KB forces an immediate packet even at t=0
        let big = vec![b'a'; COALESCE_MAX_BYTES];
        s.push(&big, 200);
        let out = s.take_ready(200, false).unwrap();
        assert_eq!(out.len(), COALESCE_MAX_BYTES);
        assert_eq!(out, big);
        assert!(s.pending_len() == 0);
    }

    #[test]
    fn dec_2026_frame_wait_and_close_across_three_chunks() {
        let mut s = TermSync::new();
        s.push(b"\x1b[?202", 0); // marker start split
        s.push(b"6hhello ", 1); // completes start + frame body
        assert!(s.take_ready(50, false).is_none());
        assert!(s.in_sync());
        s.push(b"world\x1b[?2026l", 2); // close marker split inside last chunk
        assert!(!s.in_sync());
        assert!(s.take_ready(11, false).is_none());
        let out = s.take_ready(12, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "hello world");
        assert!(s.pending_len() == 0);
    }

    #[test]
    fn marker_start_split_in_half_and_close_split() {
        let mut s = TermSync::new();
        s.push(b"pre\x1b[?20", 0);
        s.push(b"26hA\x1b[?", 1);
        s.push(b"2026lpost", 2);
        let out = s.take_ready(12, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "preApost");
        assert!(!s.in_sync());
    }

    #[test]
    fn dec_2026_timeout_120ms_and_size_safety_256kb() {
        let mut s = TermSync::new();
        s.push(b"\x1b[?2026habc", 100);
        assert!(s.take_ready(219, false).is_none());
        assert_eq!(s.take_ready(220, false).unwrap(), b"abc");
        assert!(!s.in_sync());

        let mut s2 = TermSync::new();
        s2.push(b"\x1b[?2026h", 0);
        let big = vec![b'x'; SYNC_MAX_BYTES];
        s2.push(&big, 1);
        let out = s2.take_ready(35, false).unwrap();
        assert_eq!(out.len(), SYNC_MAX_BYTES);
        assert!(!s2.in_sync());
        assert_eq!(s2.next_deadline_ms(35), None);
    }

    #[test]
    fn normal_ansi_passes_through_and_flushes_partial_marker_on_exit() {
        assert_eq!(push_and_flush_normal(b"\x1b[31mred\x1b[0m"), b"\x1b[31mred\x1b[0m");
        let mut s = TermSync::new();
        s.push(b"x\x1b[?202", 0);
        // ops hold, not dropped
        assert_eq!(s.flush_all(1).unwrap(), b"x\x1b[?202");
    }

    #[test]
    fn utf8_polish_never_split_or_lost_across_chunks() {
        let text = "ąęćłńóśźż".as_bytes();
        let mut s = TermSync::new();
        let mut out = Vec::new();
        // feed one byte at a time, flush attempts every byte
        let mut t = 0;
        for &b in text {
            s.push(&[b], t);
            if let Some(c) = s.take_ready(t, false) {
                out.extend_from_slice(&c);
            }
            t += 20;
        }
        while let Some(c) = s.take_ready(t, false) {
            out.extend_from_slice(&c);
            t += 20;
        }
        out.extend(s.flush_all(t).unwrap_or_default());
        assert_eq!(String::from_utf8(out).unwrap(), "ąęćłńóśźż");
        // explicit incomplete tail check: 2-byte char split across packets
        let mut s2 = TermSync::new();
        s2.push(&[0xC4], 0);
        assert!(s2.take_ready(50, false).is_none());
        s2.push(&[0x85], 51);
        let out = s2.take_ready(52, false).unwrap();
        assert_eq!(String::from_utf8(out).unwrap(), "ą");
    }

    #[test]
    fn trim_tail_safe_handles_utf8_and_ansi_cuts() {
        let mut ascii = b"abcdef".to_vec();
        trim_tail_safe(&mut ascii, 3);
        assert_eq!(ascii, b"def");

        // cut lands on UTF-8 continuation byte of ą: "abąc" -> skip to 'c'
        let mut utf = "abąc".as_bytes().to_vec();
        assert_eq!(utf, [b'a', b'b', 0xC4, 0x85, b'c']);
        trim_tail_safe(&mut utf, 2);
        assert_eq!(std::str::from_utf8(&utf).unwrap(), "c");

        // cut lands inside a CSI SGR sequence -> starts after its final byte
        let mut ansi = b"ab\x1b[31mred".to_vec();
        trim_tail_safe(&mut ansi, 6);
        assert_eq!(ansi, b"red");

        // cut lands inside an OSC sequence terminated by BEL
        let mut osc = b"xx\x1b]0;title\x07ok".to_vec();
        trim_tail_safe(&mut osc, 8);
        assert_eq!(osc, b"ok");

        let mut small = b"abc".to_vec();
        trim_tail_safe(&mut small, 10);
        assert_eq!(small, b"abc");
    }
}
