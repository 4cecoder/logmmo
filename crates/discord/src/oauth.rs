//! Pure-Rust Discord OAuth2 PKCE (S256) flow builder & loopback callback parser.
//!
//! Supports all three official LogMMO redirect targets:
//! - Web: `https://4cecoder.github.io/logmmo/auth/callback/`
//! - Desktop loopback: `http://127.0.0.1:42817/callback`
//! - Custom URI scheme: `logmmo://auth/callback`

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DISCORD_AUTHORIZE_URL: &str = "https://discord.com/oauth2/authorize";
pub const DISCORD_TOKEN_URL: &str = "https://discord.com/api/oauth2/token";

pub const REDIRECT_URI_WEB: &str = "https://4cecoder.github.io/logmmo/auth/callback/";
pub const REDIRECT_URI_LOOPBACK: &str = "http://127.0.0.1:42817/callback";
pub const REDIRECT_URI_CUSTOM_SCHEME: &str = "logmmo://auth/callback";

pub const OFFICIAL_REDIRECT_URIS: [&str; 3] = [
    REDIRECT_URI_WEB,
    REDIRECT_URI_LOOPBACK,
    REDIRECT_URI_CUSTOM_SCHEME,
];

pub const DEFAULT_SCOPES: [&str; 1] = ["identify"];
pub const PKCE_METHOD_S256: &str = "S256";

static VERIFIER_NONCE: AtomicU64 = AtomicU64::new(1);

/// PKCE code verifier and its RFC 7636 S256 challenge.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PkcePair {
    pub verifier: String,
    pub challenge: String,
    pub method: &'static str,
}

impl PkcePair {
    /// Derives a [`PkcePair`] from a caller-supplied RFC 7636 code verifier.
    pub fn from_verifier(verifier: impl Into<String>) -> Self {
        let verifier = verifier.into();
        let challenge = pkce_challenge_s256(&verifier);
        Self {
            verifier,
            challenge,
            method: PKCE_METHOD_S256,
        }
    }

    /// Generates a fresh 43-character URL-safe PKCE verifier + S256 challenge.
    pub fn generate() -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0u128, |d| d.as_nanos());
        let pid = std::process::id();
        let seq = VERIFIER_NONCE.fetch_add(1, Ordering::Relaxed);
        let mut seed = Vec::with_capacity(48);
        seed.extend_from_slice(&nanos.to_le_bytes());
        seed.extend_from_slice(&pid.to_le_bytes());
        seed.extend_from_slice(&seq.to_le_bytes());
        let digest = sha256(&seed);
        let verifier = base64url_no_pad(&digest);
        Self::from_verifier(verifier)
    }
}

/// Computes `BASE64URL-ENCODE(SHA256(ASCII(verifier)))` without padding (RFC 7636).
pub fn pkce_challenge_s256(verifier: &str) -> String {
    base64url_no_pad(&sha256(verifier.as_bytes()))
}

/// Builds a Discord OAuth2 PKCE authorization URL.
pub fn build_authorize_url(
    app_id: &str,
    redirect_uri: &str,
    scopes: &[&str],
    state: &str,
    pkce_challenge: &str,
) -> String {
    let scope_str = if scopes.is_empty() {
        DEFAULT_SCOPES.join(" ")
    } else {
        scopes.join(" ")
    };
    format!(
        "{DISCORD_AUTHORIZE_URL}?client_id={}&response_type=code&redirect_uri={}&scope={}&state={}&code_challenge={}&code_challenge_method={PKCE_METHOD_S256}",
        percent_encode(app_id),
        percent_encode(redirect_uri),
        percent_encode(&scope_str),
        percent_encode(state),
        percent_encode(pkce_challenge),
    )
}

/// Parsed OAuth2 authorization code callback from the loopback listener or custom URI.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OAuthCallbackResult {
    pub code: String,
    pub state: Option<String>,
}

/// Errors produced when parsing an OAuth2 callback request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OAuthError {
    MissingQuery,
    MissingCode,
    ProviderError {
        error: String,
        description: Option<String>,
    },
}

impl fmt::Display for OAuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingQuery => write!(f, "OAuth callback URL contains no query parameters"),
            Self::MissingCode => write!(f, "OAuth callback missing required 'code' parameter"),
            Self::ProviderError { error, description } => match description {
                Some(desc) => write!(f, "Discord OAuth error '{error}': {desc}"),
                None => write!(f, "Discord OAuth error '{error}'"),
            },
        }
    }
}

impl std::error::Error for OAuthError {}

/// Parses an OAuth2 callback from either an HTTP request line
/// (`GET /callback?code=...&state=... HTTP/1.1`), a path+query (`/callback?code=...`),
/// or a full URI (`logmmo://auth/callback?code=...`).
pub fn parse_loopback_callback(input: &str) -> Result<OAuthCallbackResult, OAuthError> {
    let first_line = input.lines().next().unwrap_or(input).trim();
    let target = if let Some(rest) = first_line.strip_prefix("GET ") {
        rest.split_whitespace().next().unwrap_or("")
    } else {
        first_line
    };
    let (_, query) = target.split_once('?').ok_or(OAuthError::MissingQuery)?;
    let query = query.split('#').next().unwrap_or(query);

    let mut code: Option<String> = None;
    let mut state: Option<String> = None;
    let mut error: Option<String> = None;
    let mut error_description: Option<String> = None;

    for pair in query.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let decoded = percent_decode(v);
        match k {
            "code" if !decoded.is_empty() => code = Some(decoded),
            "state" if !decoded.is_empty() => state = Some(decoded),
            "error" if !decoded.is_empty() => error = Some(decoded),
            "error_description" if !decoded.is_empty() => error_description = Some(decoded),
            _ => {}
        }
    }

    if let Some(err) = error {
        return Err(OAuthError::ProviderError {
            error: err,
            description: error_description,
        });
    }
    let code = code.ok_or(OAuthError::MissingCode)?;
    Ok(OAuthCallbackResult { code, state })
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let is_unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if is_unreserved {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(hex_upper(byte >> 4));
            out.push(hex_upper(byte & 0x0F));
        }
    }
    out
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => '0',
    }
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn from_hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn base64url_no_pad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        }
    }
    out
}

/// Compact pure-Rust FIPS 180-4 SHA-256 for PKCE S256 (zero external dependencies).
fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, delta) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(delta);
        }
    }

    let mut out = [0u8; 32];
    for (i, word) in state.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DISCORD_APP_ID;

    #[test]
    fn pkce_s256_matches_rfc_7636_appendix_b_vector() {
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let expected = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
        assert_eq!(pkce_challenge_s256(verifier), expected);

        let pair = PkcePair::from_verifier(verifier);
        assert_eq!(pair.challenge, expected);
        assert_eq!(pair.method, "S256");

        let generated = PkcePair::generate();
        assert_eq!(generated.verifier.len(), 43);
        assert_eq!(generated.challenge.len(), 43);
    }

    #[test]
    fn authorize_url_encodes_redirect_scopes_and_pkce() {
        let url = build_authorize_url(
            DISCORD_APP_ID,
            REDIRECT_URI_LOOPBACK,
            &DEFAULT_SCOPES,
            "csrf-state-123",
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
        );
        assert!(url.starts_with(DISCORD_AUTHORIZE_URL));
        assert!(url.contains("client_id=1576004929368367124"));
        assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A42817%2Fcallback"));
        assert!(url.contains("scope=identify"));
        assert!(url.contains("code_challenge_method=S256"));
    }

    #[test]
    fn loopback_callback_parser_handles_http_lines_uris_and_errors() {
        let parsed = parse_loopback_callback("GET /callback?code=abc123&state=xyz HTTP/1.1\r\nHost: 127.0.0.1\r\n")
            .expect("valid HTTP callback");
        assert_eq!(
            parsed,
            OAuthCallbackResult {
                code: "abc123".to_string(),
                state: Some("xyz".to_string()),
            }
        );

        let custom = parse_loopback_callback("logmmo://auth/callback?code=tok_99").expect("valid URI");
        assert_eq!(custom.code, "tok_99");
        assert_eq!(custom.state, None);

        let err = parse_loopback_callback("/callback?error=access_denied&error_description=User+cancelled")
            .unwrap_err();
        assert_eq!(
            err,
            OAuthError::ProviderError {
                error: "access_denied".to_string(),
                description: Some("User cancelled".to_string()),
            }
        );
    }
}
