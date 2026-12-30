use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::Rng as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, WebviewWindowBuilder};

use crate::shared::{AuthProvider, GoogleOAuthConfig, UserSession, millis};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

fn b64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn pkce_pair() -> (String, String) {
    let mut rng = rand::thread_rng();
    let verifier: Vec<u8> = (0..64).map(|_| rng.gen_range(b'A'..=b'Z')).collect();
    let verifier = String::from_utf8(verifier).unwrap();
    let digest = Sha256::digest(verifier.as_bytes());
    (verifier, b64url(&digest))
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GoogleAuthParams {
    pub provider_id: String,
    pub client_id: Option<String>,
    pub scopes: Vec<String>,
    pub hint: Option<String>,
}

pub struct AuthManager {
    pub app: AppHandle,
    pub cfg: std::sync::Mutex<GoogleOAuthConfig>,
}

impl AuthManager {
    pub fn new(app: AppHandle, cfg: GoogleOAuthConfig) -> Self {
        AuthManager { app, cfg: std::sync::Mutex::new(cfg) }
    }

    pub fn set_config(&self, cfg: GoogleOAuthConfig) {
        *self.cfg.lock().unwrap() = cfg;
    }

    pub fn get_config(&self) -> GoogleOAuthConfig {
        self.cfg.lock().unwrap().clone()
    }

    fn auth_url(&self, params: &GoogleAuthParams) -> String {
        let cfg = self.cfg.lock().unwrap();
        let client_id = params
            .client_id
            .clone()
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| cfg.client_id.clone());
        let (verifier, challenge) = pkce_pair();
        let _ = verifier;
        let mut u = format!(
            "https://accounts.google.com/o/oauth2/v2/auth?client_id={client_id}&redirect_uri=urn:ietf:wg:oauth:2.0:oob&response_type=code&scope={}",
            params.scopes.join("+")
        );
        u.push_str(&format!("&code_challenge={challenge}&code_challenge_method=S256&access_type=offline&include_granted_scopes=true"));
        if let Some(h) = &params.hint {
            u.push_str(&format!("&login_hint={}", urlencode(h)));
            u.push_str("&prompt=select_account");
        }
        u
    }

    /// open popup, poll `document.title` for a `__pq__` prefix payload
    async fn popup_and_poll(&self, url: &str, init_script: &str, timeout_ms: u64) -> Result<String, String> {
        let label = format!("pq-oauth-{}", millis());
        let parsed_url = tauri::Url::parse(url).map_err(|e| e.to_string())?;
        let popup = WebviewWindowBuilder::new(
            &self.app,
            &label,
            tauri::WebviewUrl::External(parsed_url),
        )
        .title("Sign in with Google")
        .inner_size(460.0, 620.0)
        .initialization_script(init_script)
        .build()
        .map_err(|e| e.to_string())?;

        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(timeout_ms);
        while std::time::Instant::now() < deadline {
            // WebviewWindow can be closed by the user
            let title = match popup.title() {
                Ok(t) => t,
                Err(_) => {
                    return Err("window closed".into());
                }
            };
            if title.starts_with("__pq__") {
                let payload = title.trim_start_matches("__pq__").to_string();
                let _ = popup.close();
                return Ok(payload);
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        let _ = popup.close();
        Err("timed out".into())
    }

    /// fetch the AccountChooser identity list (no clientId needed)
    pub async fn list_accounts(&self, hint: Option<&str>) -> Result<Vec<String>, String> {
        let mut url = "https://accounts.google.com/ListAccounts".to_string();
        if let Some(h) = hint {
            url.push_str(&format!("?hl={}", urlencode(h)));
        }
        let script = r#"
(function(){
  function grab(){
    var emails=[];
    try{
      var gaia=window.gaia_odos||window.gaia_odcl||{};
      for(var k in gaia){ emails.push(k); }
    }catch(e){}
    if(!emails.length){
      var boxes=document.querySelectorAll('ul.KaVR3d li div');
      for(var i=0;i<boxes.length;i++){ emails.push(boxes[i].innerText.trim()); }
    }
    document.title="__pq__"+JSON.stringify({emails:emails});
  }
  if(document.readyState==="complete"){ grab(); } else { window.addEventListener("load",grab); }
  setTimeout(grab,3000);
})();
"#;
        let payload = self.popup_and_poll(&url, script, 30_000).await?;
        let json = serde_json::from_str::<serde_json::Value>(&payload).unwrap_or_default();
        let emails = json
            .get("emails")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
            .unwrap_or_default();
        Ok(emails)
    }

    /// Google sign-in (PKCE + loopback redirect): exchanges the code for an
    /// access token and reads the userinfo endpoint into a `UserSession`.
    pub async fn google_sign_in(&self) -> Result<UserSession, String> {
        let cfg = self.get_config();
        let client_id = cfg.client_id.trim().to_string();
        let client_secret = cfg.client_secret.trim().to_string();
        if client_id.is_empty() || client_secret.is_empty() {
            return Err("najpierw zapisz konfigurację Google OAuth".to_string());
        }
        let (verifier, challenge) = pkce_pair();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| format!("nie udało się otworzyć portu OAuth: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| e.to_string())?
            .port();
        let redirect_uri = format!("http://127.0.0.1:{port}/callback");
        let (code_tx, mut code_rx) = tokio::sync::oneshot::channel::<Result<String, String>>();
        tauri::async_runtime::spawn(async move {
            let accept = tokio::time::timeout(std::time::Duration::from_secs(120), listener.accept()).await;
            let Ok(Ok((mut stream, _))) = accept else {
                return;
            };
            let mut buf = vec![0u8; 8192];
            let n = tokio::time::timeout(std::time::Duration::from_secs(2), stream.read(&mut buf))
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let target = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/")
                .to_string();
            let query = target
                .split_once('?')
                .map(|(_, q)| q.to_string())
                .unwrap_or_default();
            let code = query_param(&query, "code");
            let err = query_param(&query, "error");
            let (html, result) = if let Some(c) = code.clone() {
                (
                    "<html><body style=\"background:#07080a;color:#39ffb6;font-family:Cascadia Mono,Consolas,monospace;padding:40px\"><h2>pq</h2><p>zalogowano. możesz wrócić do aplikacji.</p></body></html>",
                    Ok(c),
                )
            } else {
                (
                    "<html><body style=\"background:#07080a;color:#c8d0dc;font-family:Cascadia Mono,Consolas,monospace;padding:40px\"><h2>pq</h2><p>logowanie przerwane.</p></body></html>",
                    Err(err.unwrap_or_else(|| "brak kodu OAuth".to_string())),
                )
            };
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
                html.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
            let _ = stream.shutdown().await;
            let _ = code_tx.send(result);
        });
        let auth_url = format!(
            "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&code_challenge={}&code_challenge_method=S256&access_type=offline&prompt=select_account",
            urlencode(&client_id),
            urlencode(&redirect_uri),
            urlencode("openid email profile"),
            urlencode(&challenge)
        );
        let label = format!("pq-google-{}", millis());
        let parsed = tauri::Url::parse(&auth_url).map_err(|e| e.to_string())?;
        let popup = WebviewWindowBuilder::new(
            &self.app,
            &label,
            tauri::WebviewUrl::External(parsed),
        )
        .title("pq — Google")
        .inner_size(520.0, 740.0)
        .build()
        .map_err(|e| e.to_string())?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
        let code = loop {
            tokio::select! {
                res = &mut code_rx => {
                    match res {
                        Ok(Ok(code)) => break code,
                        Ok(Err(e)) => {
                            let _ = popup.close();
                            return Err(e);
                        }
                        Err(_) => {
                            let _ = popup.close();
                            return Err("logowanie Google wygasło".to_string());
                        }
                    }
                }
                _ = tokio::time::sleep(std::time::Duration::from_millis(500)) => {
                    if popup.title().is_err() {
                        let _ = popup.close();
                        return Err("okno logowania Google zostało zamknięte".to_string());
                    }
                    if std::time::Instant::now() > deadline {
                        let _ = popup.close();
                        return Err("logowanie Google wygasło (5 min)".to_string());
                    }
                }
            }
        };
        let _ = popup.close();
        let body = format!(
            "client_id={}&code={}&code_verifier={}&grant_type=authorization_code&redirect_uri={}&client_secret={}",
            urlencode(&client_id),
            urlencode(&code),
            urlencode(&verifier),
            urlencode(&redirect_uri),
            urlencode(&client_secret)
        );
        let client = reqwest::Client::new();
        let tok_resp = client
            .post("https://oauth2.googleapis.com/token")
            .header("content-type", "application/x-www-form-urlencoded")
            .body(body)
            .send()
            .await
            .map_err(|e| format!("Google OAuth: {e}"))?;
        let tok_text = tok_resp.text().await.map_err(|e| e.to_string())?;
        let tok_json: serde_json::Value = serde_json::from_str(&tok_text)
            .unwrap_or_else(|_| serde_json::json!({ "raw": tok_text.clone() }));
        let Some(access) = tok_json.get("access_token").and_then(|v| v.as_str()) else {
            let msg = tok_json
                .get("error_description")
                .or_else(|| tok_json.get("error"))
                .and_then(|v| v.as_str())
                .unwrap_or(&tok_text);
            return Err(format!("Google OAuth: {msg}"));
        };
        let info_resp = client
            .get("https://www.googleapis.com/oauth2/v3/userinfo")
            .header("authorization", format!("Bearer {access}"))
            .send()
            .await
            .map_err(|e| format!("Google userinfo: {e}"))?;
        let info_text = info_resp.text().await.map_err(|e| e.to_string())?;
        let info: serde_json::Value = serde_json::from_str(&info_text)
            .map_err(|_| "Google: niepoprawna odpowiedź userinfo".to_string())?;
        let email = info
            .get("email")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if email.is_empty() {
            return Err("Google nie zwrócił adresu e-mail".to_string());
        }
        let name = info
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&email)
            .to_string();
        let picture = info
            .get("picture")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        Ok(UserSession {
            email,
            name,
            picture,
            provider: AuthProvider::Google,
            signed_in_at: millis(),
        })
    }

    /// full OAuth code flow; returns whatever the popup captured
    pub async fn oauth_flow(&self, params: &GoogleAuthParams) -> Result<serde_json::Value, String> {
        let url = self.auth_url(params);
        let script = r#"
(function(){
  function grab(){
    var href=location.href;
    var code=null;
    try{ var m=href.match(/[?&]code=([^&]+)/); if(m){ code=m[1]; } }catch(e){}
    var err=null;
    try{ var e=href.match(/[?&]error=([^&]+)/); if(e){ err=e[1]; } }catch(e2){}
    if(code||err){
      document.title="__pq__"+JSON.stringify({code:code,error:err,url:href});
    }
  }
  if(document.readyState==="complete"){ grab(); } else { window.addEventListener("load",grab); }
  setInterval(grab,500);
})();
"#;
        let payload = self.popup_and_poll(&url, script, 10 * 60 * 1000).await?;
        Ok(serde_json::from_str(&payload).unwrap_or_default())
    }
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(
                percent_encoding::percent_decode_str(v)
                    .decode_utf8_lossy()
                    .to_string(),
            );
        }
    }
    None
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// build a fresh UserSession placeholder (renderer fills the rest)
#[allow(dead_code)]
pub fn blank_session(email: &str) -> UserSession {
    UserSession {
        email: email.to_string(),
        name: email.to_string(),
        picture: None,
        provider: crate::shared::AuthProvider::Google,
        signed_in_at: millis(),
    }
}