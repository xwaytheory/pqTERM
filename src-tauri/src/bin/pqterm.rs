//! Native `pqterm` CLI + MCP stdio server (`pqterm mcp`).
//! Talks HTTP to the per-instance loopback bridge using `PQ_BRIDGE` + `PQ_TOKEN`.

use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

struct Env {
    base: String,
    token: String,
}

fn env() -> Result<Env, String> {
    let base = std::env::var("PQ_BRIDGE")
        .unwrap_or_default()
        .trim()
        .trim_end_matches('/')
        .to_string();
    let token = std::env::var("PQ_TOKEN").unwrap_or_default();
    if base.is_empty() || token.trim().is_empty() {
        return Err("brak PQ_BRIDGE lub PQ_TOKEN w środowisku (uruchom w oknie pqTERM)".into());
    }
    Ok(Env { base, token })
}

fn parse_base(base: &str) -> Result<(String, u16, String), String> {
    let rest = base
        .strip_prefix("http://")
        .ok_or_else(|| "PQ_BRIDGE musi mieć schemat http://".to_string())?;
    let (authority, prefix) = match rest.split_once('/') {
        Some((a, p)) => (a, format!("/{p}")),
        None => (rest, String::new()),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse::<u16>().map_err(|_| "zły port w PQ_BRIDGE".to_string())?,
        ),
        None => (authority.to_string(), 80u16),
    };
    if host != "127.0.0.1" && host != "localhost" {
        return Err("PQ_BRIDGE musi wskazywać loopback".into());
    }
    Ok((host, port, prefix))
}

struct Reply {
    status: u16,
    body: Value,
}

fn http(method: &str, path: &str, body: Option<&Value>) -> Result<Reply, String> {
    let e = env()?;
    let (host, port, prefix) = parse_base(&e.base)?;
    let payload = match body {
        Some(v) => v.to_string(),
        None => String::new(),
    };
    let mut stream = TcpStream::connect((host.as_str(), port))
        .map_err(|err| format!("nie można połączyć z PQ_BRIDGE: {err}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(150)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let req = format!(
        "{method} {prefix}{path} HTTP/1.1\r\nHost: {host}:{port}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        e.token,
        payload.as_bytes().len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|err| format!("błąd zapisu: {err}"))?;
    let mut raw: Vec<u8> = Vec::new();
    std::io::Read::read_to_end(&mut stream, &mut raw)
        .map_err(|err| format!("błąd odczytu: {err}"))?;
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "nieprawidłowa odpowiedź HTTP".to_string())?;
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let body_bytes = &raw[split + 4..];
    let body_text = String::from_utf8_lossy(body_bytes).to_string();
    let body = serde_json::from_str::<Value>(&body_text).unwrap_or(Value::String(body_text));
    Ok(Reply { status, body })
}

fn print_reply(r: Reply, print_text_field: Option<&str>) -> i32 {
    if r.status >= 400 {
        let msg = r
            .body
            .get("error")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| r.body.to_string());
        eprintln!("pqterm: HTTP {}: {msg}", r.status);
        return 1;
    }
    if let Some(field) = print_text_field {
        if let Some(s) = r.body.get(field).and_then(|v| v.as_str()) {
            println!("{s}");
            return 0;
        }
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&r.body).unwrap_or_else(|_| r.body.to_string())
    );
    0
}

fn take_flag(args: &[String], name: &str) -> Option<String> {
    let idx = args.iter().position(|a| a == name)?;
    args.get(idx + 1).cloned()
}

pub(crate) const MAX_TEXT_BYTES: usize = 64 * 1024;

fn read_limited<R: Read>(mut r: R) -> Result<String, String> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let n = r.read(&mut chunk).map_err(|e| format!("błąd odczytu: {e}"))?;
        if n == 0 {
            break;
        }
        if buf.len() + n > MAX_TEXT_BYTES {
            return Err("treść przekracza limit 64 KB".to_string());
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    String::from_utf8(buf).map_err(|_| "treść nie jest UTF-8".to_string())
}

/// Read text from `--stdin`, `--file <path>` or remaining positional words.
/// Value flags listed in `skip_value_flags` are ignored (with their value).
fn load_text_input(rest: &[String], skip_value_flags: &[&str]) -> Result<String, String> {
    let mut use_stdin = false;
    let mut file: Option<String> = None;
    let mut positional: Vec<String> = Vec::new();
    let mut i = 0;
    while i < rest.len() {
        let a = &rest[i];
        if a == "--stdin" {
            use_stdin = true;
            i += 1;
            continue;
        }
        if a == "--file" {
            let Some(p) = rest.get(i + 1) else {
                return Err("brak ścieżki po --file".to_string());
            };
            file = Some(p.clone());
            i += 2;
            continue;
        }
        if skip_value_flags.contains(&a.as_str()) {
            i += 2;
            continue;
        }
        if a.starts_with("--") {
            i += 1;
            continue;
        }
        positional.push(a.clone());
        i += 1;
    }
    if use_stdin && file.is_some() {
        return Err("użyj --stdin albo --file, nie obu".to_string());
    }
    if use_stdin {
        return read_limited(std::io::stdin().lock());
    }
    if let Some(p) = file {
        let f = std::fs::File::open(&p)
            .map_err(|e| format!("nie można otworzyć pliku {p}: {e}"))?;
        return read_limited(f);
    }
    Ok(positional.join(" "))
}

fn placeholders(rest: &[String], skip_flags: &[&str]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut skip_next = false;
    for a in rest {
        if skip_next {
            skip_next = false;
            continue;
        }
        if skip_flags.contains(&a.as_str()) {
            skip_next = true;
            continue;
        }
        if a.starts_with("--") {
            continue;
        }
        out.push(a.clone());
    }
    out.join(" ")
}

fn run_cli(args: &[String]) -> i32 {
    let joined = |r: Result<Reply, String>| match r {
        Ok(x) => x,
        Err(e) => {
            eprintln!("pqterm: {e}");
            return Reply {
                status: 500,
                body: json!({"error": e}),
            };
        }
    };
    match args.first().map(String::as_str) {
        Some("list") => print_reply(joined(http("GET", "/panes", None)), None),
        Some("read") => {
            let Some(slot) = args.get(1).and_then(|s| s.parse::<u64>().ok()) else {
                eprintln!("użycie: pqterm read <slot>");
                return 2;
            };
            print_reply(
                joined(http("POST", "/panes/read_tail", Some(&json!({"slot": slot})))),
                Some("text"),
            )
        }
        Some("spawn") => {
            let (Some(slot), Some(engine)) = (
                args.get(1).and_then(|s| s.parse::<u64>().ok()),
                args.get(2),
            ) else {
                eprintln!("użycie: pqterm spawn <slot> <engine>");
                return 2;
            };
            print_reply(
                joined(http("POST", "/panes/spawn", Some(&json!({"slot": slot, "engine": engine})))),
                None,
            )
        }
        Some("send") => {
            let Some(slot) = args.get(1).and_then(|s| s.parse::<u64>().ok()) else {
                eprintln!("użycie: pqterm send <slot> <text>");
                return 2;
            };
            let text = args.get(2..).unwrap_or(&[]).join(" ");
            print_reply(
                joined(http("POST", "/panes/send", Some(&json!({"slot": slot, "text": text})))),
                None,
            )
        }
        Some("handoff") => {
            let (Some(slot), Some(engine)) = (
                args.get(1).and_then(|s| s.parse::<u64>().ok()),
                args.get(2),
            ) else {
                eprintln!("użycie: pqterm handoff <slot> <engine> [--no-context]");
                return 2;
            };
            let with_context = !args.iter().any(|a| a == "--no-context");
            print_reply(
                joined(http(
                    "POST",
                    "/panes/handoff",
                    Some(&json!({"slot": slot, "engine": engine, "with_context": with_context})),
                )),
                None,
            )
        }
        Some("memory") => match args.get(1).map(String::as_str) {
            Some("search") => {
                let rest = args.get(2..).unwrap_or(&[]);
                let query = placeholders(rest, &["--limit"]);
                if query.is_empty() {
                    eprintln!("użycie: pqterm memory search <query> [--limit N]");
                    return 2;
                }
                let mut body = json!({"query": query});
                if let Some(l) = take_flag(rest, "--limit").and_then(|s| s.parse::<u64>().ok()) {
                    body["limit"] = json!(l);
                }
                print_reply(joined(http("POST", "/memory/search", Some(&body))), None)
            }
            Some("window") => {
                let rest = args.get(2..).unwrap_or(&[]);
                let Some(event_id) = rest.first().and_then(|s| s.parse::<i64>().ok()) else {
                    eprintln!("użycie: pqterm memory window <event_id> [--radius N]");
                    return 2;
                };
                let mut body = json!({"event_id": event_id});
                if let Some(r) = take_flag(rest, "--radius").and_then(|s| s.parse::<u64>().ok()) {
                    body["radius"] = json!(r);
                }
                print_reply(joined(http("POST", "/memory/window", Some(&body))), None)
            }
            _ => {
                eprintln!("użycie: pqterm memory search|window ...");
                2
            }
        },
        Some("brief") => match args.get(1).map(String::as_str) {
            Some("get") => print_reply(joined(http("GET", "/brief", None)), None),
            Some("update") => {
                let rest = args.get(2..).unwrap_or(&[]);
                let mut body = json!({});
                for (flag, key) in [
                    ("--goal", "goal"),
                    ("--decisions", "decisions"),
                    ("--todos", "todos"),
                    ("--failed-attempts", "failed_attempts"),
                    ("--changed-files", "changed_files"),
                    ("--plan-path", "plan_path"),
                ] {
                    if let Some(v) = take_flag(rest, flag) {
                        body[key] = json!(v);
                    }
                }
                if body.as_object().map(|o| o.is_empty()).unwrap_or(true) {
                    eprintln!("użycie: pqterm brief update --goal ... [--decisions ... --todos ... --failed-attempts ... --changed-files ... --plan-path ...]");
                    return 2;
                }
                print_reply(joined(http("POST", "/brief", Some(&body))), None)
            }
            _ => {
                eprintln!("użycie: pqterm brief get|update ...");
                2
            }
        },
        Some("mode") => match args.get(1).map(String::as_str) {
            Some("get") => print_reply(joined(http("GET", "/mode", None)), None),
            Some("set") => {
                let Some(mode) = args.get(2) else {
                    eprintln!("użycie: pqterm mode set <plan|build>");
                    return 2;
                };
                print_reply(
                    joined(http("POST", "/mode", Some(&json!({"mode": mode})))),
                    None,
                )
            }
            _ => {
                eprintln!("użycie: pqterm mode get|set <plan|build>");
                2
            }
        },
        Some("browser") => {
            let action = args.get(1).map(String::as_str).unwrap_or("");
            let rest = args.get(2..).unwrap_or(&[]);
            let (path, body) = match action {
                "status" => ("/browser/status", json!({})),
                "open" => {
                    let Some(url) = rest.first() else {
                        eprintln!("użycie: pqterm browser open <url>");
                        return 2;
                    };
                    ("/browser/open", json!({"url": url}))
                }
                "snapshot" => ("/browser/snapshot", json!({})),
                "click" => {
                    let Some(r) = rest.first() else {
                        eprintln!("użycie: pqterm browser click <ref>");
                        return 2;
                    };
                    ("/browser/click", json!({"ref": r}))
                }
                "type" => {
                    let Some(r) = rest.first() else {
                        eprintln!("użycie: pqterm browser type <ref> [--stdin | --file <path> | <text>]");
                        return 2;
                    };
                    let tail = rest.get(1..).unwrap_or(&[]);
                    let has_source = tail
                        .iter()
                        .any(|a| a == "--stdin" || a == "--file");
                    if !has_source && tail.is_empty() {
                        eprintln!("użycie: pqterm browser type <ref> [--stdin | --file <path> | <text>]");
                        return 2;
                    }
                    let text = match load_text_input(tail, &[]) {
                        Ok(t) => t,
                        Err(e) => {
                            eprintln!("pqterm: {e}");
                            return 2;
                        }
                    };
                    ("/browser/type", json!({"ref": r, "text": text}))
                }
                "press" => {
                    if rest.is_empty() {
                        eprintln!("użycie: pqterm browser press <Enter|Ctrl+Enter|...>");
                        return 2;
                    }
                    let k = rest.join("+");
                    ("/browser/press", json!({"key": k}))
                }
                "wait-text" => {
                    let text = rest.join(" ");
                    if text.is_empty() {
                        eprintln!("użycie: pqterm browser wait-text <text>");
                        return 2;
                    }
                    ("/browser/wait_text", json!({"text": text}))
                }
                "eval" => {
                    let js = rest.join(" ");
                    if js.is_empty() {
                        eprintln!("użycie: pqterm browser eval <js>");
                        return 2;
                    }
                    ("/browser/eval", json!({"js": js}))
                }
                "screenshot" => ("/browser/screenshot", json!({})),
                "unlock" => ("/browser/unlock", json!({})),
                _ => {
                    eprintln!("użycie: pqterm browser status|open|snapshot|click|type|press|wait-text|eval|screenshot|unlock ...");
                    return 2;
                }
            };
            if action == "snapshot" {
                print_reply(joined(http("POST", path, Some(&body))), Some("snapshot"))
            } else {
                print_reply(joined(http("POST", path, Some(&body))), None)
            }
        }
        Some("brain") => match args.get(1).map(String::as_str) {
            Some("ask") => {
                let rest = args.get(2..).unwrap_or(&[]);
                let text = match load_text_input(rest, &[]) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("pqterm: {e}");
                        return 2;
                    }
                };
                if text.trim().is_empty() {
                    eprintln!("użycie: pqterm brain ask [--stdin | --file <path> | <text>]");
                    return 2;
                }
                print_reply(
                    joined(http("POST", "/brain/ask", Some(&json!({"text": text})))),
                    Some("reply"),
                )
            }
            Some("report") => {
                let rest = args.get(2..).unwrap_or(&[]);
                let error_sig = take_flag(rest, "--error-sig");
                let text = match load_text_input(rest, &["--error-sig"]) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("pqterm: {e}");
                        return 2;
                    }
                };
                if text.trim().is_empty() {
                    eprintln!("użycie: pqterm brain report [--stdin | --file <path> | <text>] [--error-sig <sig>]");
                    return 2;
                }
                let mut body = json!({"text": text});
                if let Some(sig) = error_sig {
                    body["errorSig"] = json!(sig);
                }
                print_reply(
                    joined(http("POST", "/brain/report", Some(&body))),
                    Some("reply"),
                )
            }
            Some("state") => print_reply(joined(http("GET", "/brain/state", None)), None),
            Some("stop") => print_reply(
                joined(http("POST", "/brain/stop", Some(&json!({})))),
                None,
            ),
            _ => {
                eprintln!("użycie: pqterm brain ask|report|state|stop ...");
                2
            }
        },
        Some("mcp") => run_mcp(),
        _ => {
            eprintln!(
                "pqterm — mostek agenta pqTERM\n\
                 użycie: pqterm list | read <slot> | spawn <slot> <engine> | send <slot> <text> | handoff <slot> <engine> [--no-context]\n\
                 \x20      pqterm memory search <query> [--limit N] | memory window <event_id> [--radius N]\n\
                 \x20      pqterm brief get | brief update --goal ...\n\
                 \x20      pqterm mode get | mode set <plan|build>\n\
                 \x20      pqterm browser status|open|snapshot|click|type <ref> [--stdin|--file <path>|<text>]|press <Enter|Ctrl+Enter|...>|wait-text|eval|screenshot|unlock ...\n\
                 \x20      pqterm brain ask|report [--stdin|--file <path>|<text>] [--error-sig <sig>] | brain state | brain stop\n\
                 \x20      pqterm mcp  (MCP JSON-RPC 2.0 po stdio)"
            );
            2
        }
    }
}

// ---------------------------------------------------------------- MCP stdio

fn mcp_tool_route(name: &str, args: &Value) -> Option<(&'static str, &'static str, Value)> {
    let a = args.clone();
    match name {
        "memory_search" => Some(("POST", "/memory/search", a)),
        "memory_window" => Some(("POST", "/memory/window", a)),
        "brief_get" => Some(("GET", "/brief", json!({}))),
        "brief_update" => Some(("POST", "/brief", a)),
        "mode_get" => Some(("GET", "/mode", json!({}))),
        "mode_set" => Some(("POST", "/mode", a)),
        "panes_list" => Some(("GET", "/panes", json!({}))),
        "panes_read" => Some(("POST", "/panes/read_tail", a)),
        "panes_spawn" => Some(("POST", "/panes/spawn", a)),
        "panes_send" => Some(("POST", "/panes/send", a)),
        "panes_handoff" => Some(("POST", "/panes/handoff", a)),
        "browser_status" => Some(("POST", "/browser/status", a)),
        "browser_open" => Some(("POST", "/browser/open", a)),
        "browser_snapshot" => Some(("POST", "/browser/snapshot", a)),
        "browser_click" => Some(("POST", "/browser/click", a)),
        "browser_type" => Some(("POST", "/browser/type", a)),
        "browser_press" => Some(("POST", "/browser/press", a)),
        "browser_wait_text" => Some(("POST", "/browser/wait_text", a)),
        "browser_eval" => Some(("POST", "/browser/eval", a)),
        "browser_screenshot" => Some(("POST", "/browser/screenshot", a)),
        "browser_unlock" => Some(("POST", "/browser/unlock", a)),
        "brain_ask" => Some(("POST", "/brain/ask", a)),
        "brain_report" => Some(("POST", "/brain/report", a)),
        _ => None,
    }
}

fn respond(out: &mut impl Write, v: Value) {
    let _ = writeln!(out, "{}", v);
    let _ = out.flush();
}

fn mcp_error(id: Value, code: i64, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn run_mcp() -> i32 {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => {
                respond(&mut stdout, mcp_error(Value::Null, -32700, "Parse error"));
                continue;
            }
        };
        let id = req.get("id").cloned().unwrap_or(Value::Null);
        let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
        match method {
            "initialize" => {
                respond(
                    &mut stdout,
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "protocolVersion": "2024-11-05",
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "pqterm", "version": env!("CARGO_PKG_VERSION")}
                        }
                    }),
                );
            }
            "notifications/initialized" | "notifications/cancelled" | "notifications/roots/list_changed" => {}
            "ping" => respond(&mut stdout, json!({"jsonrpc":"2.0","id":id,"result":{}})),
            "tools/list" => match http("GET", "/tools", None) {
                Ok(r) if r.status == 200 => {
                    let tools = r.body.get("tools").cloned().unwrap_or_else(|| json!([]));
                    respond(&mut stdout, json!({"jsonrpc":"2.0","id":id,"result":{"tools":tools}}));
                }
                Ok(r) => {
                    let msg = r.body.get("error").and_then(|v| v.as_str()).unwrap_or("bridge error");
                    respond(&mut stdout, mcp_error(id, -32000, msg));
                }
                Err(e) => respond(&mut stdout, mcp_error(id, -32000, &e)),
            },
            "tools/call" => {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let Some((method_http, path, body)) = mcp_tool_route(name, &args) else {
                    respond(&mut stdout, mcp_error(id, -32602, &format!("nieznane narzędzie: {name}")));
                    continue;
                };
                match http(method_http, path, if method_http == "GET" { None } else { Some(&body) }) {
                    Ok(r) if r.status < 400 => {
                        let text = serde_json::to_string(&r.body).unwrap_or_else(|_| r.body.to_string());
                        respond(
                            &mut stdout,
                            json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":text}]}}),
                        );
                    }
                    Ok(r) => {
                        let msg = r
                            .body
                            .get("error")
                            .and_then(|v| v.as_str())
                            .map(|s| format!("HTTP {}: {s}", r.status))
                            .unwrap_or_else(|| format!("HTTP {}: {}", r.status, r.body));
                        respond(
                            &mut stdout,
                            json!({"jsonrpc":"2.0","id":id,"result":{"isError":true,"content":[{"type":"text","text":msg}]}}),
                        );
                    }
                    Err(e) => {
                        respond(
                            &mut stdout,
                            json!({"jsonrpc":"2.0","id":id,"result":{"isError":true,"content":[{"type":"text","text":e}]}}),
                        );
                    }
                }
            }
            _ => {
                if req.get("id").is_some() {
                    respond(&mut stdout, mcp_error(id, -32601, "Method not found"));
                }
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_limited_enforces_64kb_and_utf8() {
        let ok = format!("zażółć {}", "x".repeat(100));
        assert_eq!(read_limited(ok.as_bytes()).unwrap(), ok);
        let exact = vec![b'a'; MAX_TEXT_BYTES];
        assert_eq!(read_limited(&exact[..]).unwrap().len(), MAX_TEXT_BYTES);
        let over = vec![b'a'; MAX_TEXT_BYTES + 1];
        assert!(read_limited(&over[..]).unwrap_err().contains("64 KB"));
        assert!(read_limited(&[0xffu8, 0xfe][..]).is_err());
    }

    #[test]
    fn load_text_input_joins_words_and_skips_value_flags() {
        let args = vec![
            "RAPORT".to_string(),
            "OK".to_string(),
            "--error-sig".to_string(),
            "boom".to_string(),
            "koniec".to_string(),
        ];
        assert_eq!(
            load_text_input(&args, &["--error-sig"]).unwrap(),
            "RAPORT OK koniec"
        );
        assert_eq!(take_flag(&args, "--error-sig").as_deref(), Some("boom"));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        let _ = run_cli(&[]);
        std::process::exit(2);
    }
    let code = run_cli(&args);
    std::process::exit(code);
}
