//! Terminal output coalescer for the remote (phone) WebSocket — faithful port
//! of Electron `src/main/ws-coalesce.ts`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Transport abstraction (Electron `CoalesceSink`).
pub trait CoalesceSink: Send {
    fn send(&mut self, msg: serde_json::Value);
    /// bytes the transport still has queued (for `ws` that is `bufferedAmount`)
    fn buffered_amount(&self) -> usize;
}

/// Electron `CoalesceOpts`: batching window, pending-char cap, transport backlog cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoalesceOpts {
    pub flush_ms: u64,
    pub max_bytes: usize,
    pub max_buffered: usize,
}

impl Default for CoalesceOpts {
    fn default() -> Self {
        CoalesceOpts {
            flush_ms: 16,
            max_bytes: 1_000_000,
            max_buffered: 4_000_000,
        }
    }
}

struct Inner {
    entries: Vec<(String, String)>,
    bytes: usize,
    timer: bool,
    disposed: bool,
    dropped: usize,
    sink: Box<dyn CoalesceSink + Send>,
}

/// Batches all chunks of a pane into one frame per ~16 ms window and drops the
/// pending window when the peer stops draining instead of stacking frames.
#[derive(Clone)]
pub struct TermCoalescer {
    inner: Arc<Mutex<Inner>>,
    opts: CoalesceOpts,
}

impl TermCoalescer {
    pub fn new(sink: Box<dyn CoalesceSink + Send>, opts: CoalesceOpts) -> Self {
        TermCoalescer {
            inner: Arc::new(Mutex::new(Inner {
                entries: Vec::new(),
                bytes: 0,
                timer: false,
                disposed: false,
                dropped: 0,
                sink,
            })),
            opts,
        }
    }

    pub fn push(&self, pane_id: &str, data: &str) {
        let schedule = {
            let mut inner = self.inner.lock().unwrap();
            if inner.disposed || data.is_empty() {
                return;
            }
            let len = data.chars().count();
            if let Some((_, buf)) = inner.entries.iter_mut().find(|(id, _)| id == pane_id) {
                buf.push_str(data);
            } else {
                inner.entries.push((pane_id.to_string(), data.to_string()));
            }
            inner.bytes += len;
            while inner.bytes > self.opts.max_bytes {
                Self::shed_oldest(&mut inner);
            }
            if inner.timer {
                false
            } else {
                inner.timer = true;
                true
            }
        };
        if schedule {
            let this = self.clone();
            let ms = self.opts.flush_ms;
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(ms));
                this.flush();
            });
        }
    }

    /// send what is queued now — control messages flush first so ordering stays sane
    pub fn flush(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.timer = false;
        if inner.disposed || inner.entries.is_empty() {
            return;
        }
        if inner.sink.buffered_amount() > self.opts.max_buffered {
            inner.dropped += inner.entries.len();
            inner.entries.clear();
            inner.bytes = 0;
            return;
        }
        let batch = std::mem::take(&mut inner.entries);
        inner.bytes = 0;
        for (pane_id, data) in batch {
            inner.sink.send(serde_json::json!({
                "e": "term",
                "paneId": pane_id,
                "data": data
            }));
        }
    }

    /// drop pending output without sending (socket is going away)
    pub fn dispose(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.timer = false;
        inner.entries.clear();
        inner.bytes = 0;
        inner.disposed = true;
    }

    /// frames/chunks dropped because the peer could not keep up (observability)
    pub fn dropped(&self) -> usize {
        self.inner.lock().unwrap().dropped
    }

    fn shed_oldest(inner: &mut Inner) {
        if inner.entries.is_empty() {
            inner.bytes = 0;
            return;
        }
        let (_, chunk) = inner.entries.remove(0);
        inner.bytes = inner.bytes.saturating_sub(chunk.chars().count());
        inner.dropped += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TestSink {
        sent: Arc<Mutex<Vec<serde_json::Value>>>,
        buffered: Arc<AtomicUsize>,
    }

    impl CoalesceSink for TestSink {
        fn send(&mut self, msg: serde_json::Value) {
            self.sent.lock().unwrap().push(msg);
        }
        fn buffered_amount(&self) -> usize {
            self.buffered.load(Ordering::SeqCst)
        }
    }

    fn harness() -> (Arc<Mutex<Vec<serde_json::Value>>>, Arc<AtomicUsize>, Box<dyn CoalesceSink + Send>) {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let buffered = Arc::new(AtomicUsize::new(0));
        let sink = Box::new(TestSink {
            sent: sent.clone(),
            buffered: buffered.clone(),
        });
        (sent, buffered, sink)
    }

    fn pane(msg: &serde_json::Value) -> &str {
        msg.get("paneId").and_then(|v| v.as_str()).unwrap_or("")
    }
    fn data(msg: &serde_json::Value) -> &str {
        msg.get("data").and_then(|v| v.as_str()).unwrap_or("")
    }

    #[test]
    fn batches_burst_into_one_frame_per_pane() {
        let (sent, _buf, sink) = harness();
        let c = TermCoalescer::new(
            sink,
            CoalesceOpts {
                flush_ms: 1000,
                ..Default::default()
            },
        );
        let mut expected = String::new();
        for i in 0..500 {
            let chunk = format!("x{i}");
            expected.push_str(&chunk);
            c.push("p1", &chunk);
        }
        c.push("p2", "y");
        assert!(sent.lock().unwrap().is_empty(), "nothing leaves before the window closes");
        c.flush();
        let out = sent.lock().unwrap();
        assert_eq!(out.len(), 2);
        let p1 = out.iter().find(|f| pane(f) == "p1").unwrap();
        assert_eq!(p1.get("e").and_then(|v| v.as_str()), Some("term"));
        assert_eq!(data(p1), expected);
        assert_eq!(data(out.iter().find(|f| pane(f) == "p2").unwrap()), "y");
        assert_eq!(c.dropped(), 0);
    }

    #[test]
    fn flushes_itself_after_flush_ms() {
        let (sent, _buf, sink) = harness();
        let c = TermCoalescer::new(
            sink,
            CoalesceOpts {
                flush_ms: 5,
                ..Default::default()
            },
        );
        c.push("p", "a");
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(sent.lock().unwrap().len(), 1);
        c.dispose();
    }

    #[test]
    fn drops_oldest_pane_buffer_above_cap() {
        let (sent, _buf, sink) = harness();
        let c = TermCoalescer::new(
            sink,
            CoalesceOpts {
                flush_ms: 1000,
                max_bytes: 10,
                ..Default::default()
            },
        );
        c.push("old", &"x".repeat(10));
        c.push("new", "y");
        c.flush();
        let out = sent.lock().unwrap();
        assert_eq!(out.len(), 1, "only what still fits is sent");
        assert_eq!(pane(&out[0]), "new");
        assert!(c.dropped() >= 1, "the drop is counted");
    }

    #[test]
    fn skips_window_when_transport_congested() {
        let (sent, buf, sink) = harness();
        let c = TermCoalescer::new(
            sink,
            CoalesceOpts {
                flush_ms: 1000,
                max_buffered: 100,
                ..Default::default()
            },
        );
        buf.store(500, Ordering::SeqCst);
        c.push("p", "data");
        c.flush();
        assert!(sent.lock().unwrap().is_empty(), "no frame while the peer is behind");
        assert_eq!(c.dropped(), 1);
        buf.store(0, Ordering::SeqCst);
        c.push("p", "more");
        c.flush();
        let out = sent.lock().unwrap();
        assert_eq!(out.len(), 1, "sending resumes once the peer drains");
        assert_eq!(data(&out[0]), "more");
    }

    #[test]
    fn dispose_drops_pending_output_without_sending() {
        let (sent, _buf, sink) = harness();
        let c = TermCoalescer::new(
            sink,
            CoalesceOpts {
                flush_ms: 1000,
                ..Default::default()
            },
        );
        c.push("p", "data");
        c.dispose();
        assert!(sent.lock().unwrap().is_empty());
        c.push("p", "after-dispose");
        c.flush();
        assert!(sent.lock().unwrap().is_empty(), "a disposed coalescer stays quiet");
    }
}
