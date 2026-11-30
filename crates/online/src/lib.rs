//! Thin HTTP client for LogMMO online co-op. Talks only to the public gateway (HTTP, no
//! WebSockets) and knows nothing about game state: payloads are opaque co-op JSON lines.

use std::fmt;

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
        self.agent
            .post(&format!("{}/v1/database/{}/call/{reducer}", self.base, self.db))
            .set("Authorization", &format!("Bearer {}", self.token))
            .send_json(args)
            .map_err(map_err)?;
        Ok(())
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
