//! Native zero-dependency Discord Rich Presence IPC client.
//!
//! Speaks Discord's local IPC binary protocol directly over a Unix domain socket
//! (`discord-ipc-0`..`discord-ipc-9`) or Windows named pipe (`\\?\pipe\discord-ipc-0`..`9`)
//! using only `std` and `serde_json`.
//!
//! Frame layout (little-endian):
//! - `opcode: u32` (0 = Handshake, 1 = Frame, 2 = Close, 3 = Ping, 4 = Pong)
//! - `length: u32` (UTF-8 JSON payload byte length)
//! - `payload: [u8; length]`

use std::fmt;
use std::io::{self, Read, Write};
use std::sync::Mutex;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::{DISABLE_DISCORD_RPC_ENV, resolve_app_id};

pub const PLAY_IN_BROWSER_URL: &str = "https://4cecoder.github.io/logmmo/play/";
pub const DOWNLOAD_LOGMMO_URL: &str = "https://4cecoder.github.io/logmmo/download/";

pub const DEFAULT_LARGE_IMAGE: &str = "logmmo_logo";
pub const DEFAULT_LARGE_TEXT: &str = "LogMMO · Buu's Fury Remaster";

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;

pub const RECONNECT_INTERVAL: Duration = Duration::from_secs(15);
pub const MIN_UPDATE_INTERVAL: Duration = Duration::from_secs(4);

const MAX_IPC_PAYLOAD_BYTES: usize = 64 * 1024;
const PIPE_SLOTS: usize = 10;

/// Errors produced when decoding a Discord IPC binary frame.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum IpcFrameError {
    TruncatedHeader { actual: usize },
    TruncatedPayload { expected: usize, actual: usize },
    PayloadTooLarge { length: usize },
    InvalidUtf8,
}

impl fmt::Display for IpcFrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TruncatedHeader { actual } => {
                write!(f, "IPC frame header truncated ({actual} < 8 bytes)")
            }
            Self::TruncatedPayload { expected, actual } => {
                write!(f, "IPC frame payload truncated ({actual} < {expected} bytes)")
            }
            Self::PayloadTooLarge { length } => {
                write!(f, "IPC frame payload too large ({length} bytes)")
            }
            Self::InvalidUtf8 => write!(f, "IPC frame payload is not valid UTF-8"),
        }
    }
}

impl std::error::Error for IpcFrameError {}

/// Live Rich Presence snapshot sent from the game loop to the IPC worker thread.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PresenceUpdate {
    pub details: String,
    pub state: String,
    pub large_image: String,
    pub large_text: String,
}

impl PresenceUpdate {
    /// Presence shown on the Title, Save Select, or BYOR Cartridge Setup screen.
    pub fn title_or_setup() -> Self {
        Self {
            details: "Title / Cartridge Setup".to_string(),
            state: "Ready to Play · Bring Your Own ROM".to_string(),
            large_image: DEFAULT_LARGE_IMAGE.to_string(),
            large_text: DEFAULT_LARGE_TEXT.to_string(),
        }
    }

    /// Presence shown while playing in the field, cutscenes, or pause menu.
    pub fn in_game(character: &str, is_ssj: bool, level: u8, area_name: &str) -> Self {
        let details = if is_ssj {
            format!("{character} (SSJ) · Lv. {level}")
        } else {
            format!("{character} · Lv. {level}")
        };
        Self {
            details,
            state: area_name.to_string(),
            large_image: DEFAULT_LARGE_IMAGE.to_string(),
            large_text: DEFAULT_LARGE_TEXT.to_string(),
        }
    }
}

/// Encodes a Discord IPC binary frame: `[opcode: u32 LE][length: u32 LE][utf8 payload]`.
pub fn encode_ipc_frame(opcode: u32, payload: &str) -> Vec<u8> {
    let payload_bytes = payload.as_bytes();
    let len = payload_bytes.len() as u32;
    let mut frame = Vec::with_capacity(8 + payload_bytes.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(payload_bytes);
    frame
}

/// Decodes a single Discord IPC binary frame, returning `(opcode, payload_json, bytes_consumed)`.
pub fn decode_ipc_frame(bytes: &[u8]) -> Result<(u32, String, usize), IpcFrameError> {
    if bytes.len() < 8 {
        return Err(IpcFrameError::TruncatedHeader {
            actual: bytes.len(),
        });
    }
    let opcode = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    let length = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if length > MAX_IPC_PAYLOAD_BYTES {
        return Err(IpcFrameError::PayloadTooLarge { length });
    }
    let total = 8 + length;
    if bytes.len() < total {
        return Err(IpcFrameError::TruncatedPayload {
            expected: length,
            actual: bytes.len() - 8,
        });
    }
    let payload = std::str::from_utf8(&bytes[8..total])
        .map_err(|_| IpcFrameError::InvalidUtf8)?
        .to_string();
    Ok((opcode, payload, total))
}

/// Builds the Op 0 Handshake JSON payload (`{"v":1,"client_id":"..."}`).
pub fn build_handshake_payload(app_id: &str) -> String {
    json!({
        "v": 1,
        "client_id": app_id,
    })
    .to_string()
}

/// Builds the Op 1 `SET_ACTIVITY` JSON payload with timestamps, assets, and action buttons.
pub fn build_set_activity_payload(
    pid: u32,
    start_unix_secs: u64,
    update: &PresenceUpdate,
    nonce: &str,
) -> String {
    let payload: Value = json!({
        "cmd": "SET_ACTIVITY",
        "args": {
            "pid": pid,
            "activity": {
                "details": update.details,
                "state": update.state,
                "timestamps": {
                    "start": start_unix_secs
                },
                "assets": {
                    "large_image": update.large_image,
                    "large_text": update.large_text
                },
                "buttons": [
                    {
                        "label": "Play in Browser",
                        "url": PLAY_IN_BROWSER_URL
                    },
                    {
                        "label": "Download LogMMO",
                        "url": DOWNLOAD_LOGMMO_URL
                    }
                ]
            }
        },
        "nonce": nonce
    });
    payload.to_string()
}

/// Maps a Buu's Fury `(group, area_id)` pair to a readable area name for Rich Presence.
pub fn area_display_name(group: u8, area_id: u8) -> String {
    match (group, area_id) {
        (0, 4) | (1, 4) => "Yemma's Office".to_string(),
        (1, 1) | (1, 10) => "Grand Kai's Planet".to_string(),
        (1, 3) => "World Tournament Grounds".to_string(),
        (1, 15) => "Other World Cavern".to_string(),
        (1, 17) => "Other World Trail".to_string(),
        (1, 20) => "Other World Tournament".to_string(),
        (2, 1) => "Gohan's House".to_string(),
        (3, 4) => "Hell · Janemba's Domain".to_string(),
        (4, 20) => "Capsule Corp · West City".to_string(),
        (8, 1) => "Babidi's Spaceship".to_string(),
        (8, 70) => "Wastelands".to_string(),
        (20, 8) => "Sacred World of the Kais".to_string(),
        (0, _) => "Yemma's Office".to_string(),
        (1, _) => "The Other World".to_string(),
        (2, _) => "Mount Paozu".to_string(),
        (3, _) => "Hell".to_string(),
        (4, _) => "West City".to_string(),
        (5, _) => "Satan City".to_string(),
        (6, _) => "Kami's Lookout".to_string(),
        (7, _) => "World Tournament".to_string(),
        (8, _) => "Babidi's Spaceship".to_string(),
        (20, _) => "Sacred World of the Kais".to_string(),
        _ => format!("Dragon World ({group}-{area_id})"),
    }
}

/// Returns true when the worker should transmit `pending` given the previous send state.
///
/// Sends immediately if the presence state changed, or if at least [`MIN_UPDATE_INTERVAL`]
/// has elapsed since the previous send.
pub fn should_send_update(
    pending: &PresenceUpdate,
    last_sent: Option<&PresenceUpdate>,
    last_sent_at: Option<Instant>,
    now: Instant,
) -> bool {
    match (last_sent, last_sent_at) {
        (None, _) => true,
        (Some(prev), _) if prev != pending => true,
        (Some(_), Some(prev_at)) => now.saturating_duration_since(prev_at) >= MIN_UPDATE_INTERVAL,
        (Some(_), None) => true,
    }
}

/// Non-blocking Discord Rich Presence client handle backed by a detached IPC thread.
pub struct DiscordRpcClient {
    tx: Option<Mutex<Sender<PresenceUpdate>>>,
    last_dispatched: Option<PresenceUpdate>,
}

impl Default for DiscordRpcClient {
    fn default() -> Self {
        Self::spawn()
    }
}

impl DiscordRpcClient {
    /// Creates a disabled client that performs no background I/O (for tests/headless runs).
    pub fn disabled() -> Self {
        Self {
            tx: None,
            last_dispatched: None,
        }
    }

    /// Spawns the non-blocking Discord IPC background thread (unless disabled by env var).
    pub fn spawn() -> Self {
        if std::env::var(DISABLE_DISCORD_RPC_ENV)
            .ok()
            .as_deref()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        {
            return Self::disabled();
        }

        let app_id = resolve_app_id();
        let (tx, rx) = mpsc::channel::<PresenceUpdate>();
        let initial = PresenceUpdate::title_or_setup();
        let _ = tx.send(initial.clone());

        let _ = thread::Builder::new()
            .name("logmmo-discord-rpc".to_string())
            .spawn(move || worker_loop(app_id, rx));

        Self {
            tx: Some(Mutex::new(tx)),
            last_dispatched: Some(initial),
        }
    }

    /// Enqueues a presence update if it differs from the most recently dispatched state.
    pub fn set_presence(&mut self, update: PresenceUpdate) {
        if self.last_dispatched.as_ref() == Some(&update) {
            return;
        }
        if let Some(tx) = self.tx.as_ref()
            && let Ok(guard) = tx.lock()
        {
            let _ = guard.send(update.clone());
        }
        self.last_dispatched = Some(update);
    }
}

fn unix_timestamp_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn worker_loop(app_id: String, rx: mpsc::Receiver<PresenceUpdate>) {
    let pid = std::process::id();
    let start_unix_secs = unix_timestamp_secs();
    let mut nonce_counter: u64 = 1;
    let mut conn: Option<DiscordIpcStream> = None;
    let mut last_connect_attempt: Option<Instant> = None;
    let mut pending = PresenceUpdate::title_or_setup();
    let mut last_sent: Option<PresenceUpdate> = None;
    let mut last_sent_at: Option<Instant> = None;

    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(update) => {
                pending = update;
                while let Ok(newer) = rx.try_recv() {
                    pending = newer;
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        let now = Instant::now();
        if conn.is_none() {
            let can_retry = last_connect_attempt
                .is_none_or(|prev| now.saturating_duration_since(prev) >= RECONNECT_INTERVAL);
            if can_retry {
                last_connect_attempt = Some(now);
                if let Some(mut stream) = connect_and_handshake(&app_id) {
                    let nonce = format!("logmmo-{pid}-{nonce_counter}");
                    nonce_counter = nonce_counter.wrapping_add(1);
                    let payload =
                        build_set_activity_payload(pid, start_unix_secs, &pending, &nonce);
                    if write_frame(&mut stream, OP_FRAME, &payload).is_ok() {
                        let _ = drain_incoming_frame(&mut stream);
                        last_sent = Some(pending.clone());
                        last_sent_at = Some(Instant::now());
                        conn = Some(stream);
                    }
                }
            }
            continue;
        }

        let state_changed = last_sent.as_ref() != Some(&pending);
        if state_changed
            && should_send_update(&pending, last_sent.as_ref(), last_sent_at, now)
            && let Some(stream) = conn.as_mut()
        {
            let nonce = format!("logmmo-{pid}-{nonce_counter}");
            nonce_counter = nonce_counter.wrapping_add(1);
            let payload = build_set_activity_payload(pid, start_unix_secs, &pending, &nonce);
            if write_frame(stream, OP_FRAME, &payload).is_ok() {
                let _ = drain_incoming_frame(stream);
                last_sent = Some(pending.clone());
                last_sent_at = Some(Instant::now());
            } else {
                conn = None;
                last_sent = None;
                last_connect_attempt = Some(now);
            }
        }
    }
}

fn write_frame<W: Write>(stream: &mut W, opcode: u32, payload: &str) -> io::Result<()> {
    let bytes = encode_ipc_frame(opcode, payload);
    stream.write_all(&bytes)?;
    stream.flush()
}

fn read_frame<R: Read>(stream: &mut R) -> io::Result<(u32, String)> {
    let mut header = [0u8; 8];
    stream.read_exact(&mut header)?;
    let opcode = u32::from_le_bytes([header[0], header[1], header[2], header[3]]);
    let len = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as usize;
    if len > MAX_IPC_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Discord IPC frame exceeds size limit",
        ));
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body)?;
    let text = String::from_utf8(body)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8"))?;
    Ok((opcode, text))
}

fn drain_incoming_frame(stream: &mut DiscordIpcStream) -> io::Result<()> {
    match read_frame(stream) {
        Ok((OP_PING, payload)) => {
            let _ = write_frame(stream, OP_PONG, &payload);
            Ok(())
        }
        Ok((OP_CLOSE, _)) => Err(io::Error::new(
            io::ErrorKind::ConnectionReset,
            "Discord closed IPC session",
        )),
        Ok(_) => Ok(()),
        Err(err)
            if matches!(
                err.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
            ) =>
        {
            Ok(())
        }
        Err(err) => Err(err),
    }
}

fn connect_and_handshake(app_id: &str) -> Option<DiscordIpcStream> {
    let mut stream = DiscordIpcStream::connect()?;
    let handshake = build_handshake_payload(app_id);
    write_frame(&mut stream, OP_HANDSHAKE, &handshake).ok()?;
    let _ = read_frame(&mut stream);
    Some(stream)
}

#[cfg(unix)]
struct DiscordIpcStream(std::os::unix::net::UnixStream);

#[cfg(unix)]
impl DiscordIpcStream {
    fn connect() -> Option<Self> {
        let mut dirs: Vec<std::path::PathBuf> = Vec::new();
        for key in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
            if let Ok(val) = std::env::var(key) {
                let path = std::path::PathBuf::from(val);
                if !path.as_os_str().is_empty() && !dirs.contains(&path) {
                    dirs.push(path);
                }
            }
        }
        let tmp = std::path::PathBuf::from("/tmp");
        if !dirs.contains(&tmp) {
            dirs.push(tmp);
        }

        for dir in dirs {
            for slot in 0..PIPE_SLOTS {
                let candidate = dir.join(format!("discord-ipc-{slot}"));
                if let Ok(stream) = std::os::unix::net::UnixStream::connect(&candidate) {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                    return Some(Self(stream));
                }
            }
        }
        None
    }
}

#[cfg(unix)]
impl Read for DiscordIpcStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

#[cfg(unix)]
impl Write for DiscordIpcStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(windows)]
struct DiscordIpcStream(std::fs::File);

#[cfg(windows)]
impl DiscordIpcStream {
    fn connect() -> Option<Self> {
        for slot in 0..PIPE_SLOTS {
            let pipe_path = format!(r"\\?\pipe\discord-ipc-{slot}");
            if let Ok(file) = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(&pipe_path)
            {
                return Some(Self(file));
            }
        }
        None
    }
}

#[cfg(windows)]
impl Read for DiscordIpcStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

#[cfg(windows)]
impl Write for DiscordIpcStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(not(any(unix, windows)))]
struct DiscordIpcStream;

#[cfg(not(any(unix, windows)))]
impl DiscordIpcStream {
    fn connect() -> Option<Self> {
        None
    }
}

#[cfg(not(any(unix, windows)))]
impl Read for DiscordIpcStream {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Discord IPC unsupported on this platform",
        ))
    }
}

#[cfg(not(any(unix, windows)))]
impl Write for DiscordIpcStream {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Discord IPC unsupported on this platform",
        ))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DISCORD_APP_ID;

    #[test]
    fn ipc_frame_encode_and_decode_round_trip() {
        let payload = build_handshake_payload(DISCORD_APP_ID);
        let encoded = encode_ipc_frame(OP_HANDSHAKE, &payload);
        assert_eq!(&encoded[0..4], &0u32.to_le_bytes());
        assert_eq!(&encoded[4..8], &(payload.len() as u32).to_le_bytes());

        let (opcode, decoded, consumed) = decode_ipc_frame(&encoded).expect("valid IPC frame");
        assert_eq!(opcode, OP_HANDSHAKE);
        assert_eq!(decoded, payload);
        assert_eq!(consumed, encoded.len());

        assert_eq!(
            decode_ipc_frame(&encoded[..4]),
            Err(IpcFrameError::TruncatedHeader { actual: 4 })
        );
        assert_eq!(
            decode_ipc_frame(&encoded[..encoded.len() - 1]),
            Err(IpcFrameError::TruncatedPayload {
                expected: payload.len(),
                actual: payload.len() - 1,
            })
        );

        let mut bad_utf8 = encode_ipc_frame(OP_FRAME, "abc");
        bad_utf8[8] = 0xFF;
        assert_eq!(decode_ipc_frame(&bad_utf8), Err(IpcFrameError::InvalidUtf8));
    }

    #[test]
    fn handshake_and_set_activity_payloads_match_discord_schema() {
        let handshake: Value =
            serde_json::from_str(&build_handshake_payload(DISCORD_APP_ID)).expect("valid JSON");
        assert_eq!(handshake["v"], 1);
        assert_eq!(handshake["client_id"], DISCORD_APP_ID);

        let title = PresenceUpdate::title_or_setup();
        let title_json: Value = serde_json::from_str(&build_set_activity_payload(
            4242,
            1_700_000_000,
            &title,
            "nonce-1",
        ))
        .expect("valid SET_ACTIVITY JSON");
        assert_eq!(title_json["cmd"], "SET_ACTIVITY");
        assert_eq!(title_json["args"]["pid"], 4242);
        assert_eq!(title_json["nonce"], "nonce-1");
        assert_eq!(
            title_json["args"]["activity"]["state"],
            "Ready to Play · Bring Your Own ROM"
        );
        assert_eq!(
            title_json["args"]["activity"]["buttons"][0]["url"],
            PLAY_IN_BROWSER_URL
        );
        assert_eq!(
            title_json["args"]["activity"]["buttons"][1]["url"],
            DOWNLOAD_LOGMMO_URL
        );

        let ingame = PresenceUpdate::in_game("Goku", true, 75, "Other World Tournament");
        let ingame_json: Value = serde_json::from_str(&build_set_activity_payload(
            4242,
            1_700_000_000,
            &ingame,
            "nonce-2",
        ))
        .expect("valid in-game JSON");
        assert_eq!(
            ingame_json["args"]["activity"]["details"],
            "Goku (SSJ) · Lv. 75"
        );
        assert_eq!(
            ingame_json["args"]["activity"]["state"],
            "Other World Tournament"
        );
    }

    #[test]
    fn area_display_names_cover_iconic_maps_and_fallbacks() {
        assert_eq!(area_display_name(1, 20), "Other World Tournament");
        assert_eq!(area_display_name(0, 4), "Yemma's Office");
        assert_eq!(area_display_name(8, 1), "Babidi's Spaceship");
        assert_eq!(area_display_name(20, 8), "Sacred World of the Kais");
        assert_eq!(area_display_name(99, 7), "Dragon World (99-7)");
    }

    #[test]
    fn throttling_allows_immediate_state_change_and_throttles_duplicates() {
        let now = Instant::now();
        let a = PresenceUpdate::title_or_setup();
        let b = PresenceUpdate::in_game("Goku", false, 50, "Grand Kai's Planet");

        assert!(should_send_update(&a, None, None, now));
        assert!(!should_send_update(
            &a,
            Some(&a),
            Some(now),
            now + Duration::from_secs(2)
        ));
        assert!(should_send_update(
            &a,
            Some(&a),
            Some(now),
            now + MIN_UPDATE_INTERVAL
        ));
        assert!(should_send_update(
            &b,
            Some(&a),
            Some(now),
            now + Duration::from_millis(100)
        ));
    }
}
