//! Online co-op relay worker & desktop Discord PKCE auth bridge (`logmmo-online`).
//!
//! Runs all HTTP gateway calls on background threads so the Bevy game loop never blocks.
//! Bridges [`RelayPipe`] to the SpacetimeDB `coop_relay_send` / `my_coop_inbox` endpoints.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use logmmo_online::auth::{begin_auth, bind_loopback, wait_for_code};
use logmmo_online::{Client, DEFAULT_DATABASE, DEFAULT_GATEWAY, OnlineError, StoredSession};

use crate::net_coop::{
    CoopUiCommand, RelayPipe, enqueue_coop_command, set_coop_status_text, set_discord_linked,
};

static AUTH_IN_PROGRESS: AtomicBool = AtomicBool::new(false);
static ONLINE_ROOM_CODE: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn gateway_url() -> String {
    std::env::var("LOGMMO_GATEWAY")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_GATEWAY.to_string())
}

fn database_name() -> String {
    std::env::var("LOGMMO_DATABASE")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_DATABASE.to_string())
}

fn session_path() -> PathBuf {
    crate::save_screen::default_save_path().with_file_name("online_session.json")
}

/// Returns the active online relay room join code, if hosting or joined via relay.
pub fn online_room_code() -> Option<String> {
    ONLINE_ROOM_CODE
        .get_or_init(|| Mutex::new(None))
        .lock()
        .ok()
        .and_then(|g| g.clone())
}

fn set_online_room_code(code: Option<String>) {
    if let Ok(mut guard) = ONLINE_ROOM_CODE.get_or_init(|| Mutex::new(None)).lock() {
        *guard = code;
    }
}

/// Loads a persisted online session or mints a new anonymous device identity.
pub fn ensure_client() -> Result<Client, OnlineError> {
    let gw = gateway_url();
    let db = database_name();
    let path = session_path();
    if let Some(stored) = StoredSession::load(&path) {
        return Client::from_parts(&gw, &db, &stored.identity, &stored.token);
    }
    let client = Client::connect(&gw, &db)?;
    let _ = StoredSession {
        identity: client.identity().to_string(),
        token: client.token().to_string(),
        discord_verified: false,
        display_name: String::new(),
    }
    .save(&path);
    Ok(client)
}

/// Probes the saved session once in the background at startup to sync `is_discord_linked()`.
pub fn spawn_session_probe() {
    std::thread::Builder::new()
        .name("logmmo-online-probe".to_string())
        .spawn(|| {
            if let Ok(client) = ensure_client()
                && client.is_verified().unwrap_or(false)
            {
                set_discord_linked(true);
            }
        })
        .ok();
}

/// Opens the system browser to complete Discord OAuth2 PKCE for this device's identity.
pub fn start_desktop_discord_auth(follow_up: Option<CoopUiCommand>) {
    if AUTH_IN_PROGRESS.swap(true, Ordering::SeqCst) {
        return;
    }
    set_coop_status_text("DISCORD AUTH...");
    std::thread::Builder::new()
        .name("logmmo-discord-pkce".to_string())
        .spawn(move || {
            let res = run_desktop_discord_auth();
            AUTH_IN_PROGRESS.store(false, Ordering::SeqCst);
            match res {
                Ok(_name) => {
                    set_discord_linked(true);
                    set_coop_status_text("DISCORD LINKED");
                    if let Some(cmd) = follow_up {
                        enqueue_coop_command(cmd);
                    }
                }
                Err(err) => {
                    set_coop_status_text(format!("AUTH ERR: {err}"));
                }
            }
        })
        .ok();
}

fn run_desktop_discord_auth() -> Result<String, String> {
    let client = ensure_client().map_err(|e| e.to_string())?;
    if client.is_verified().unwrap_or(false) {
        return Ok("Z-Fighter".to_string());
    }
    let listener = bind_loopback().map_err(|e| format!("{e:?}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| e.to_string())?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let app_id = logmmo_discord::resolve_app_id();
    let pending = begin_auth(&app_id, &redirect_uri);
    open_browser(&pending.url);
    let code = wait_for_code(&listener, &pending.state, Duration::from_secs(180))
        .map_err(|e| format!("{e:?}"))?;
    let name = client
        .verify_discord(&code, &pending.verifier, &pending.redirect)
        .map_err(|e| e.to_string())?;
    let _ = StoredSession {
        identity: client.identity().to_string(),
        token: client.token().to_string(),
        discord_verified: true,
        display_name: name.clone(),
    }
    .save(&session_path());
    Ok(name)
}

fn open_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

/// Spawns a background worker that hosts a public relay room and pumps `pipe`.
pub fn spawn_relay_host(pipe: Arc<RelayPipe>, room_name: String) {
    set_online_room_code(None);
    set_coop_status_text("HOSTING ONLINE...");
    std::thread::Builder::new()
        .name("logmmo-relay-host".to_string())
        .spawn(move || {
            if let Err(err) = run_relay_host(&pipe, &room_name) {
                set_coop_status_text(format!("ONLINE ERR: {err}"));
                pipe.close();
            }
            set_online_room_code(None);
        })
        .ok();
}

/// Spawns a background worker that joins an online relay room (by `code` or quick-join) and pumps `pipe`.
pub fn spawn_relay_join(pipe: Arc<RelayPipe>, code: Option<String>) {
    set_online_room_code(None);
    set_coop_status_text("JOINING ONLINE...");
    std::thread::Builder::new()
        .name("logmmo-relay-join".to_string())
        .spawn(move || {
            if let Err(err) = run_relay_join(&pipe, code.as_deref()) {
                set_coop_status_text(format!("ONLINE ERR: {err}"));
                pipe.close();
            }
            set_online_room_code(None);
        })
        .ok();
}

/// Quick-joins an open public room or hosts a new public room if none exist.
pub fn request_auto_online(room_name: String) {
    if !crate::net_coop::is_discord_linked() {
        start_desktop_discord_auth(Some(CoopUiCommand::AutoOnline { name: room_name }));
        return;
    }
    set_coop_status_text("FINDING ROOM...");
    std::thread::Builder::new()
        .name("logmmo-online-auto".to_string())
        .spawn(move || {
            match ensure_client() {
                Ok(client) => {
                    if !client.is_verified().unwrap_or(false) {
                        set_discord_linked(false);
                        start_desktop_discord_auth(Some(CoopUiCommand::AutoOnline {
                            name: room_name,
                        }));
                        return;
                    }
                    let open_code = client.public_rooms().ok().and_then(|rooms| {
                        rooms
                            .into_iter()
                            .find(|r| r.member_count < r.max_players)
                            .map(|r| r.join_code)
                    });
                    if let Some(code) = open_code {
                        enqueue_coop_command(CoopUiCommand::JoinOnline {
                            code: Some(code),
                            name: "Z-Fighter".to_string(),
                        });
                    } else {
                        enqueue_coop_command(CoopUiCommand::HostOnline { name: room_name });
                    }
                }
                Err(e) => {
                    set_coop_status_text(format!("ONLINE ERR: {e}"));
                }
            }
        })
        .ok();
}

fn run_relay_host(pipe: &Arc<RelayPipe>, room_name: &str) -> Result<(), String> {
    let client = ensure_client().map_err(|e| e.to_string())?;
    if !client.is_verified().unwrap_or(false) {
        return Err("LINK DISCORD FIRST".to_string());
    }
    run_relay_host_with_client(&client, pipe, room_name)
}

fn run_relay_host_with_client(
    client: &Client,
    pipe: &Arc<RelayPipe>,
    room_name: &str,
) -> Result<(), String> {
    let _ = client.reap();
    client
        .host_room(room_name, true, 4)
        .map_err(|e| e.to_string())?;
    let code = client
        .active_room_code()
        .ok()
        .flatten()
        .unwrap_or_else(|| "ONLINE".to_string());
    set_online_room_code(Some(code.clone()));
    set_coop_status_text(format!("ROOM {code}"));
    pump_relay(client, pipe, true);
    let _ = client.leave_room();
    Ok(())
}

fn run_relay_join(pipe: &Arc<RelayPipe>, code: Option<&str>) -> Result<(), String> {
    let client = ensure_client().map_err(|e| e.to_string())?;
    if !client.is_verified().unwrap_or(false) {
        return Err("LINK DISCORD FIRST".to_string());
    }
    let target_code = match code.map(str::trim).filter(|s| !s.is_empty()) {
        Some(c) => c.to_string(),
        None => client
            .public_rooms()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|r| r.member_count < r.max_players)
            .map(|r| r.join_code)
            .ok_or_else(|| "NO PUBLIC ROOMS".to_string())?,
    };
    run_relay_join_with_client(&client, pipe, &target_code)
}

fn run_relay_join_with_client(
    client: &Client,
    pipe: &Arc<RelayPipe>,
    code: &str,
) -> Result<(), String> {
    client.join_room(code).map_err(|e| e.to_string())?;
    set_online_room_code(Some(code.to_string()));
    set_coop_status_text(format!("ONLINE {code}"));
    pump_relay(client, pipe, false);
    let _ = client.leave_room();
    Ok(())
}

fn pump_relay(client: &Client, pipe: &Arc<RelayPipe>, is_host: bool) {
    let mut last_seq: u64 = 0;
    let mut last_hb = Instant::now();
    while !pipe.is_closed() {
        let mut active = false;
        for (to_slot, payload) in pipe.take_outbound() {
            if client.relay_send(to_slot, &payload).is_ok() {
                active = true;
            }
        }
        if let Ok(msgs) = client.inbox_since(last_seq) {
            for msg in msgs {
                last_seq = last_seq.max(msg.seq);
                pipe.push_inbound(msg.from_slot, &msg.payload);
                active = true;
            }
        }
        if is_host && last_hb.elapsed() >= Duration::from_secs(10) {
            let _ = client.heartbeat();
            last_hb = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(if active { 60 } else { 160 }));
    }
}
