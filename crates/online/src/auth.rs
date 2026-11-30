//! Native Discord OAuth2 (PKCE) for the app itself: the game opens the system browser, catches
//! the redirect on loopback (desktop) or the `logmmo://` link (Android), and verifies the code
//! server-side under the app's own identity. Nothing depends on the website.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

use logmmo_discord::oauth::{
    PkcePair, REDIRECT_URI_LOOPBACK, build_authorize_url, parse_loopback_callback,
};

/// A started sign-in: open `url` in the browser, then wait for the redirect.
#[derive(Clone, Debug)]
pub struct PendingAuth {
    pub url: String,
    pub verifier: String,
    pub state: String,
    pub redirect: String,
}

/// Builds a PKCE authorize URL for `redirect` (desktop: loopback, Android: `logmmo://auth/callback`).
pub fn begin_auth(app_id: &str, redirect: &str) -> PendingAuth {
    let pkce = PkcePair::generate();
    let state = PkcePair::generate().challenge;
    let url = build_authorize_url(app_id, redirect, &[], &state, &pkce.challenge);
    PendingAuth {
        url,
        verifier: pkce.verifier,
        state,
        redirect: redirect.to_string(),
    }
}

pub fn begin_desktop_auth(app_id: &str) -> PendingAuth {
    begin_auth(app_id, REDIRECT_URI_LOOPBACK)
}

#[derive(Debug, PartialEq, Eq)]
pub enum AuthWaitError {
    Timeout,
    Bind(String),
    BadCallback(String),
    StateMismatch,
}

const DONE_PAGE: &str = "<!doctype html><meta charset=utf-8><title>LogMMO</title>\
<body style=\"font-family:sans-serif;background:#0b0b14;color:#fff;text-align:center;padding-top:20vh\">\
<h2>Signed in</h2><p>You can close this tab and return to LogMMO.</p></body>";

/// Waits on an already-bound loopback listener for the OAuth redirect and returns the code.
pub fn wait_for_code(
    listener: &TcpListener,
    expected_state: &str,
    timeout: Duration,
) -> Result<String, AuthWaitError> {
    listener
        .set_nonblocking(true)
        .map_err(|e| AuthWaitError::Bind(e.to_string()))?;
    let end = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let parsed = parse_loopback_callback(&req);
                let body = DONE_PAGE;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                match parsed {
                    Ok(cb) => {
                        if cb.state.as_deref() != Some(expected_state) {
                            return Err(AuthWaitError::StateMismatch);
                        }
                        return Ok(cb.code);
                    }
                    // favicon and other stray requests: keep waiting
                    Err(logmmo_discord::oauth::OAuthError::MissingQuery) => {}
                    Err(e) => return Err(AuthWaitError::BadCallback(e.to_string())),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if Instant::now() > end {
                    return Err(AuthWaitError::Timeout);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => return Err(AuthWaitError::Bind(e.to_string())),
        }
    }
}

/// Binds the fixed loopback port the Discord app has registered.
pub fn bind_loopback() -> Result<TcpListener, AuthWaitError> {
    TcpListener::bind("127.0.0.1:42817").map_err(|e| AuthWaitError::Bind(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpStream;

    #[test]
    fn authorize_url_carries_pkce_challenge_redirect_and_state() {
        let p = begin_desktop_auth("123456789012345678");
        assert!(p.url.starts_with("https://discord.com/oauth2/authorize?"));
        assert!(p.url.contains("client_id=123456789012345678"));
        assert!(p.url.contains("code_challenge_method=S256"));
        assert!(p.url.contains("127.0.0.1%3A42817"));
        assert!(p.url.contains(&format!("state={}", p.state)));
        assert!(p.verifier.len() >= 43 && p.verifier.len() <= 128);
    }

    #[test]
    fn loopback_returns_code_and_checks_state() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET /callback?code=abc123&state=good HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        });
        let code = wait_for_code(&l, "good", Duration::from_secs(5)).unwrap();
        assert_eq!(code, "abc123");
        assert!(t.join().unwrap().contains("Signed in"));
    }

    #[test]
    fn loopback_rejects_wrong_state_and_times_out() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(s, "GET /callback?code=abc&state=evil HTTP/1.1\r\n\r\n").unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
        });
        assert_eq!(
            wait_for_code(&l, "good", Duration::from_secs(5)),
            Err(AuthWaitError::StateMismatch)
        );
        let l2 = TcpListener::bind("127.0.0.1:0").unwrap();
        assert_eq!(
            wait_for_code(&l2, "x", Duration::from_millis(200)),
            Err(AuthWaitError::Timeout)
        );
    }
}
