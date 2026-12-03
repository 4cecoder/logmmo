//! Thin HTTP client for LogMMO online co-op. Talks only to the public gateway (HTTP, no
//! WebSockets) and knows nothing about game state: payloads are opaque co-op JSON lines.

use std::fmt;

pub mod auth;

pub const DEFAULT_GATEWAY: &str = "https://logmmo-gw.seridian.dev";
pub const DEFAULT_DATABASE: &str = "logmmo";

#[derive(Debug)]
pub enum OnlineError {
    Unimplemented,
    Http(String),
    Server(String),
    Parse(String),
}

impl fmt::Display for OnlineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for OnlineError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomSummary {
    pub join_code: String,
    pub host_name: String,
    pub room_name: String,
    pub max_players: u8,
    pub member_count: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxMessage {
    pub seq: u64,
    pub from_slot: u8,
    pub to_slot: u8,
    pub payload: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloudSave {
    pub revision: u64,
    pub eeprom: Vec<u8>,
    pub device_label: String,
}

fn decode_hex(h: &str) -> Vec<u8> {
    let h = h.trim_start_matches("0x");
    (0..h.len() / 2)
        .filter_map(|i| u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).ok())
        .collect()
}

/// The app's persistent server identity (stored in the app data dir, never in the cloud).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredSession {
    pub identity: String,
    pub token: String,
    pub discord_verified: bool,
    pub display_name: String,
}

impl StoredSession {
    pub fn load(path: &std::path::Path) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
        Some(Self {
            identity: v.get("identity")?.as_str()?.to_string(),
            token: v.get("token")?.as_str()?.to_string(),
            discord_verified: v.get("discord_verified").and_then(|b| b.as_bool()).unwrap_or(false),
            display_name: v.get("display_name").and_then(|s| s.as_str()).unwrap_or("").to_string(),
        })
    }

    pub fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let body = serde_json::json!({
            "identity": self.identity,
            "token": self.token,
            "discord_verified": self.discord_verified,
            "display_name": self.display_name,
        });
        std::fs::write(path, body.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }
}

pub struct Client {
    base: String,
    db: String,
    token: String,
    identity: String,
    agent: ureq::Agent,
}

fn map_err(e: ureq::Error) -> OnlineError {
    match e {
        ureq::Error::Status(code, resp) => {
            let body = resp.into_string().unwrap_or_default();
            OnlineError::Server(format!("HTTP {code}: {}", body.trim()))
        }
        other => OnlineError::Http(other.to_string()),
    }
}

type Rows = Vec<Vec<serde_json::Value>>;

impl Client {
    /// Creates a fresh server identity (callers persist `token` to stay the same player).
    pub fn connect(gateway: &str, database: &str) -> Result<Client, OnlineError> {
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(12))
            .build();
        let base = gateway.trim_end_matches('/').to_string();
        let v: serde_json::Value = agent
            .post(&format!("{base}/v1/identity"))
            .call()
            .map_err(map_err)?
            .into_json()
            .map_err(|e| OnlineError::Parse(e.to_string()))?;
        Self::from_parts(
            gateway,
            database,
            v["identity"].as_str().ok_or_else(|| OnlineError::Parse("identity".into()))?,
            v["token"].as_str().ok_or_else(|| OnlineError::Parse("token".into()))?,
        )
    }

    /// Resumes a stored identity.
    pub fn from_parts(
        gateway: &str,
        database: &str,
        identity: &str,
        token: &str,
    ) -> Result<Client, OnlineError> {
        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(12))
            .build();
        Ok(Client {
            base: gateway.trim_end_matches('/').to_string(),
            db: database.to_string(),
            token: token.to_string(),
            identity: identity.to_string(),
            agent,
        })
    }

    pub fn identity(&self) -> &str {
        &self.identity
    }
    pub fn token(&self) -> &str {
        &self.token
    }

    fn sql(&self, query: &str, authed: bool) -> Result<Rows, OnlineError> {
        let mut req = self
            .agent
            .post(&format!("{}/v1/database/{}/sql", self.base, self.db))
            .set("Content-Type", "text/plain");
        if authed {
            req = req.set("Authorization", &format!("Bearer {}", self.token));
        }
        let v: serde_json::Value = req
            .send_string(query)
            .map_err(map_err)?
            .into_json()
            .map_err(|e| OnlineError::Parse(e.to_string()))?;
        let rows = v
            .get(0)
            .and_then(|t| t.get("rows"))
            .and_then(|r| r.as_array())
            .cloned()
            .unwrap_or_default();
        Ok(rows
            .into_iter()
            .map(|r| r.as_array().cloned().unwrap_or_default())
            .collect())
    }

    pub fn sql_anonymous(&self, query: &str) -> Result<Rows, OnlineError> {
        self.sql(query, false)
    }
    pub fn sql_authed(&self, query: &str) -> Result<Rows, OnlineError> {
        self.sql(query, true)
    }

    pub fn call(&self, reducer: &str, args: serde_json::Value) -> Result<(), OnlineError> {
        self.call_text(reducer, args).map(|_| ())
    }

    /// Calls a reducer or procedure and returns the raw response body (procedures return JSON).
    pub fn call_text(&self, reducer: &str, args: serde_json::Value) -> Result<String, OnlineError> {
        self.agent
            .post(&format!("{}/v1/database/{}/call/{reducer}", self.base, self.db))
            .set("Authorization", &format!("Bearer {}", self.token))
            .send_json(args)
            .map_err(map_err)?
            .into_string()
            .map_err(|e| OnlineError::Parse(e.to_string()))
    }

    /// Completes Discord OAuth2 PKCE verification server-side under THIS app's identity.
    /// Returns the Discord display name on success.
    pub fn verify_discord(
        &self,
        code: &str,
        code_verifier: &str,
        redirect_uri: &str,
    ) -> Result<String, OnlineError> {
        let body = self.call_text(
            "verify_discord_oauth",
            serde_json::json!([code, code_verifier, redirect_uri]),
        )?;
        let v: serde_json::Value =
            serde_json::from_str(&body).map_err(|e| OnlineError::Parse(e.to_string()))?;
        // The procedure returns the profile as either a JSON object or a positional array.
        let name = v
            .get("global_name")
            .or_else(|| v.get("username"))
            .and_then(|n| n.as_str())
            .or_else(|| v.get(2).and_then(|n| n.as_str()))
            .or_else(|| v.get(1).and_then(|n| n.as_str()))
            .unwrap_or("Z-Fighter");
        Ok(name.to_string())
    }

    /// True once the server has bound this identity to a Discord account.
    pub fn is_verified(&self) -> Result<bool, OnlineError> {
        Ok(!self.sql_authed("SELECT * FROM my_profile")?.is_empty())
    }

    /// Uploads the 8 KiB save image. `expected_revision` is the revision this device last saw
    /// (0 for the first upload); the server rejects stale writes so a stale device cannot wipe
    /// newer progress.
    pub fn upload_cloud_save(
        &self,
        eeprom: &[u8],
        device_label: &str,
        client_version: &str,
        expected_revision: u64,
    ) -> Result<(), OnlineError> {
        self.call(
            "upload_cloud_save",
            serde_json::json!([eeprom, device_label, client_version, expected_revision]),
        )
    }

    /// Website/verified side: mints a 5 minute single-use code and returns it.
    pub fn create_device_link(&self) -> Result<String, OnlineError> {
        self.call("create_device_link", serde_json::json!([]))?;
        let rows = self.sql_authed("SELECT * FROM my_device_link")?;
        rows.first()
            .and_then(|r| r.first())
            .and_then(|c| c.as_str())
            .map(str::to_string)
            .ok_or_else(|| OnlineError::Server("no link code returned".into()))
    }

    /// App side: redeems a link code so this app identity becomes the same Discord account.
    pub fn claim_device_link(&self, code: &str) -> Result<(), OnlineError> {
        self.call("claim_device_link", serde_json::json!([code]))
    }

    /// The caller's cloud save, if any.
    pub fn my_cloud_save(&self) -> Result<Option<CloudSave>, OnlineError> {
        let rows = self.sql_authed("SELECT * FROM my_cloud_save")?;
        let Some(r) = rows.into_iter().next() else {
            return Ok(None);
        };
        let bytes = match r.get(1) {
            Some(serde_json::Value::Array(a)) => a
                .iter()
                .map(|n| n.as_u64().unwrap_or(0) as u8)
                .collect::<Vec<u8>>(),
            Some(serde_json::Value::String(h)) => decode_hex(h),
            _ => Vec::new(),
        };
        Ok(Some(CloudSave {
            revision: r.get(2).and_then(|v| v.as_u64()).unwrap_or(0),
            eeprom: bytes,
            device_label: r.get(4).and_then(|v| v.as_str()).unwrap_or_default().to_string(),
        }))
    }

    pub fn public_rooms(&self) -> Result<Vec<RoomSummary>, OnlineError> {
        let _ = self.reap();
        Ok(self
            .sql_anonymous("SELECT * FROM public_coop_rooms")?
            .into_iter()
            .map(|r| RoomSummary {
                join_code: r.first().and_then(|v| v.as_str()).unwrap_or_default().to_string(),
                host_name: r.get(1).and_then(|v| v.as_str()).unwrap_or_default().to_string(),
                room_name: r.get(2).and_then(|v| v.as_str()).unwrap_or_default().to_string(),
                max_players: r.get(3).and_then(|v| v.as_u64()).unwrap_or(4) as u8,
                member_count: r.get(4).and_then(|v| v.as_u64()).unwrap_or(1) as u8,
            })
            .collect())
    }

    /// Hosts a relay room (all traffic goes through the gateway; no ports to open).
    pub fn host_room(&self, name: &str, public: bool, max: u8) -> Result<(), OnlineError> {
        self.call("host_coop_room", serde_json::json!([name, "relay", public, max]))
    }
    pub fn join_room(&self, code: &str) -> Result<(), OnlineError> {
        self.call("join_coop_room_by_code", serde_json::json!([code]))
    }
    pub fn heartbeat(&self) -> Result<(), OnlineError> {
        self.call("heartbeat_coop_room", serde_json::json!([]))
    }
    pub fn leave_room(&self) -> Result<(), OnlineError> {
        self.call("leave_coop_room", serde_json::json!([]))
    }
    pub fn active_room_code(&self) -> Result<Option<String>, OnlineError> {
        let rows = self.sql_authed("SELECT * FROM my_active_room")?;
        Ok(rows
            .first()
            .and_then(|r| r.first())
            .and_then(|v| v.as_str())
            .map(str::to_string))
    }
    pub fn reap(&self) -> Result<(), OnlineError> {
        self.call("reap_stale_rooms", serde_json::json!([]))
    }
    pub fn relay_send(&self, to_slot: u8, payload: &str) -> Result<(), OnlineError> {
        self.call("coop_relay_send", serde_json::json!([to_slot, payload]))
    }
    pub fn inbox_since(&self, seq: u64) -> Result<Vec<InboxMessage>, OnlineError> {
        let mut out: Vec<InboxMessage> = self
            .sql_authed("SELECT * FROM my_coop_inbox")?
            .into_iter()
            .map(|r| InboxMessage {
                seq: r.first().and_then(|v| v.as_u64()).unwrap_or(0),
                from_slot: r.get(1).and_then(|v| v.as_u64()).unwrap_or(0) as u8,
                to_slot: r.get(2).and_then(|v| v.as_u64()).unwrap_or(0) as u8,
                payload: r.get(3).and_then(|v| v.as_str()).unwrap_or_default().to_string(),
            })
            .filter(|m| m.seq > seq)
            .collect();
        out.sort_by_key(|m| m.seq);
        Ok(out)
    }
}
