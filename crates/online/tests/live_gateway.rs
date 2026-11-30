//! Live tests: macOS (this machine) -> public gateway -> beasty SpacetimeDB.
//! Runs against the `logmmo-test` database (has the test-only `dev_fake_verify` reducer).
//! Skipped unless LOGMMO_LIVE=1. Override with LOGMMO_GW / LOGMMO_TEST_DB.

use logmmo_online::{Client, DEFAULT_DATABASE, DEFAULT_GATEWAY};
use serde_json::json;
use std::time::{Duration, Instant};

fn live() -> bool {
    std::env::var("LOGMMO_LIVE").is_ok_and(|v| v == "1")
}
fn gw() -> String {
    std::env::var("LOGMMO_GW").unwrap_or_else(|_| DEFAULT_GATEWAY.to_string())
}
fn db() -> String {
    std::env::var("LOGMMO_TEST_DB").unwrap_or_else(|_| "logmmo-test".to_string())
}
fn uniq(tag: &str) -> String {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{tag}{}", t % 1_000_000_000_000)
}
fn verified(name: &str) -> Client {
    let c = Client::connect(&gw(), &db()).expect("connect");
    c.call("dev_fake_verify", json!([uniq("d"), name])).expect("fake verify");
    c
}
fn poll(c: &Client, since: u64, want: usize) -> Vec<logmmo_online::InboxMessage> {
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        let msgs = c.inbox_since(since).expect("inbox");
        if msgs.len() >= want || Instant::now() > end {
            return msgs;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

#[test]
fn connect_creates_a_persistent_identity() {
    if !live() { return; }
    let a = Client::connect(&gw(), &db()).expect("connect a");
    let b = Client::connect(&gw(), &db()).expect("connect b");
    assert_eq!(a.identity().len(), 64, "hex identity");
    assert_ne!(a.identity(), b.identity());
}

#[test]
fn anonymous_cannot_read_private_tables() {
    if !live() { return; }
    let c = Client::connect(&gw(), &db()).unwrap();
    assert!(c.sql_anonymous("SELECT * FROM coop_relay").is_err());
    assert!(c.sql_anonymous("SELECT * FROM verified_session").is_err());
    assert!(c.sql_anonymous("SELECT * FROM cloud_save").is_err());
}

#[test]
fn unverified_identity_cannot_host() {
    if !live() { return; }
    let c = Client::connect(&gw(), &db()).unwrap();
    assert!(c.host_room("Nope", true, 4).is_err());
}

#[test]
fn hosted_public_room_is_listed_then_removed_on_leave() {
    if !live() { return; }
    let host = verified("Goku");
    let name = uniq("Room");
    host.host_room(&name, true, 4).expect("host");
    let rooms = host.public_rooms().expect("list");
    assert!(rooms.iter().any(|r| r.room_name == name.chars().take(32).collect::<String>() && r.member_count == 1));
    host.heartbeat().expect("heartbeat");
    host.leave_room().expect("leave");
    let rooms = host.public_rooms().expect("list");
    assert!(!rooms.iter().any(|r| r.room_name.starts_with("Room") && r.room_name == name));
}

#[test]
fn private_room_is_not_listed_but_joinable_by_code() {
    if !live() { return; }
    let host = verified("Vegeta");
    let name = uniq("Priv");
    host.host_room(&name, false, 2).expect("host");
    assert!(!host.public_rooms().unwrap().iter().any(|r| r.room_name == name));
    // join code is only visible to members, via the active-room view
    let rows = host.sql_authed("SELECT * FROM my_active_room").expect("my room");
    let code = rows[0][0].as_str().expect("code").to_string();
    let guest = verified("Gohan");
    guest.join_room(&code).expect("join");
    host.leave_room().ok();
}

#[test]
fn relay_round_trip_direct_and_broadcast() {
    if !live() { return; }
    let host = verified("Piccolo");
    host.host_room(&uniq("Relay"), false, 3).expect("host");
    let code = host.sql_authed("SELECT * FROM my_active_room").unwrap()[0][0].as_str().unwrap().to_string();
    let guest = verified("Trunks");
    guest.join_room(&code).expect("join");

    // guest -> host (host is slot 1)
    guest.relay_send(1, r#"{"t":"hello"}"#).expect("send");
    let got = poll(&host, 0, 1);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].payload, r#"{"t":"hello"}"#);
    assert_eq!(got[0].from_slot, 2);
    let after_hello = got[0].seq;

    // host -> guest direct
    host.relay_send(2, r#"{"t":"welcome"}"#).expect("send");
    let got = poll(&guest, 0, 1);
    assert!(got.iter().any(|m| m.payload == r#"{"t":"welcome"}"#));

    // host broadcast reaches guest but not host itself
    host.relay_send(0, r#"{"t":"all"}"#).expect("bcast");
    let got = poll(&guest, 0, 2);
    assert!(got.iter().any(|m| m.payload == r#"{"t":"all"}"#));
    let host_view = host.inbox_since(after_hello).unwrap();
    assert!(!host_view.iter().any(|m| m.payload == r#"{"t":"all"}"#), "no echo to sender");
    host.leave_room().ok();
}

#[test]
fn rooms_are_isolated_from_each_other() {
    if !live() { return; }
    let a = verified("A");
    let b = verified("B");
    a.host_room(&uniq("IsoA"), false, 2).unwrap();
    b.host_room(&uniq("IsoB"), false, 2).unwrap();
    a.relay_send(0, r#"{"secret":"a"}"#).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(b.inbox_since(0).unwrap().iter().all(|m| !m.payload.contains("secret")));
    a.leave_room().ok();
    b.leave_room().ok();
}

#[test]
fn oversized_and_orphan_relay_is_rejected() {
    if !live() { return; }
    let lone = verified("Lone");
    assert!(lone.relay_send(0, "x").is_err(), "not in a room");
    lone.host_room(&uniq("Big"), false, 2).unwrap();
    assert!(lone.relay_send(0, &"x".repeat(5000)).is_err(), "payload cap");
    lone.leave_room().ok();
}

#[test]
fn reap_is_callable_without_auth() {
    if !live() { return; }
    let c = Client::connect(&gw(), &db()).unwrap();
    c.reap().expect("reap");
    let _ = DEFAULT_DATABASE;
}

#[test]
fn relay_latency_budget_macos_to_beasty() {
    if !live() { return; }
    let host = verified("LatHost");
    host.host_room(&uniq("Lat"), false, 2).unwrap();
    let code = host.sql_authed("SELECT * FROM my_active_room").unwrap()[0][0].as_str().unwrap().to_string();
    let guest = verified("LatGuest");
    guest.join_room(&code).unwrap();
    let mut samples = Vec::new();
    let mut seen = 0u64;
    for i in 0..10 {
        let t = Instant::now();
        guest.relay_send(1, &format!("{{\"i\":{i}}}")).unwrap();
        loop {
            let m = host.inbox_since(seen).unwrap();
            if let Some(last) = m.last() {
                seen = last.seq;
                break;
            }
            assert!(t.elapsed() < Duration::from_secs(5), "message lost");
        }
        samples.push(t.elapsed().as_millis());
    }
    samples.sort();
    let p50 = samples[samples.len() / 2];
    let p90 = samples[samples.len() * 9 / 10];
    eprintln!("relay one-way incl. poll: p50={p50}ms p90={p90}ms samples={samples:?}");
    assert!(p50 < 800, "median relay latency {p50}ms too slow for presence sync");
    host.leave_room().ok();
}

/// Slow (50s): a host that vanishes without leaving is reaped and delisted.
#[test]
fn abandoned_room_is_reaped_after_stale_window() {
    if !live() || std::env::var("LOGMMO_SLOW").is_ok_and(|v| v != "1") || std::env::var("LOGMMO_SLOW").is_err() { return; }
    let host = verified("Ghost");
    let name = uniq("Gone");
    host.host_room(&name, true, 2).unwrap();
    assert!(host.public_rooms().unwrap().iter().any(|r| r.room_name == name));
    std::thread::sleep(Duration::from_secs(50));
    let observer = Client::connect(&gw(), &db()).unwrap();
    assert!(!observer.public_rooms().unwrap().iter().any(|r| r.room_name == name));
}


#[test]
fn cloud_save_round_trip_revision_guard_and_size_check() {
    if !live() { return; }
    let c = verified("Saver");
    assert!(c.my_cloud_save().unwrap().is_none(), "fresh account has no cloud save");
    let mut save = vec![0u8; 8192];
    for (i, b) in save.iter_mut().enumerate() { *b = (i % 251) as u8; }

    assert!(c.upload_cloud_save(&save[..100], "test", "t", 0).is_err(), "wrong size rejected");
    c.upload_cloud_save(&save, "Mac test", "0.1.0-test", 0).expect("first upload");
    let got = c.my_cloud_save().unwrap().expect("save present");
    assert_eq!(got.eeprom, save, "bytes round-trip exactly");
    assert_eq!(got.revision, 1);
    assert_eq!(got.device_label, "Mac test");

    std::thread::sleep(Duration::from_millis(3200));
    save[0] = 0xAA;
    c.upload_cloud_save(&save, "Mac test", "0.1.0-test", 1).expect("second upload");
    assert_eq!(c.my_cloud_save().unwrap().unwrap().revision, 2);

    std::thread::sleep(Duration::from_millis(3200));
    let stale = c.upload_cloud_save(&vec![0u8; 8192], "old phone", "0.1.0-test", 1);
    assert!(stale.is_err(), "stale device must not overwrite newer progress");
    assert_eq!(c.my_cloud_save().unwrap().unwrap().eeprom[0], 0xAA);
}

#[test]
fn verified_flag_reflects_server_binding() {
    if !live() { return; }
    let fresh = Client::connect(&gw(), &db()).unwrap();
    assert!(!fresh.is_verified().unwrap());
    let v = verified("Bound");
    assert!(v.is_verified().unwrap());
}

#[test]
fn stored_session_survives_restart_and_resumes_same_identity() {
    if !live() { return; }
    let v = verified("Resume");
    let path = std::env::temp_dir().join(format!("logmmo-session-{}.json", uniq("s")));
    logmmo_online::StoredSession {
        identity: v.identity().to_string(),
        token: v.token().to_string(),
        discord_verified: true,
        display_name: "Resume".into(),
    }
    .save(&path)
    .unwrap();
    let loaded = logmmo_online::StoredSession::load(&path).expect("load");
    let again = Client::from_parts(&gw(), &db(), &loaded.identity, &loaded.token).unwrap();
    assert!(again.is_verified().unwrap(), "resumed identity is still verified server-side");
    let _ = std::fs::remove_file(&path);
}


#[test]
fn web_to_app_device_link_binds_app_to_same_account_and_shares_cloud_save() {
    if !live() { return; }
    // "web" is already Discord-verified; "app" is a fresh install with its own identity.
    let web = verified("WebUser");
    let app = Client::connect(&gw(), &db()).unwrap();
    assert!(!app.is_verified().unwrap());
    assert!(app.claim_device_link("ZZZZZZZZ").is_err(), "garbage code rejected");
    assert!(app.create_device_link().is_err(), "unverified identity cannot mint links");

    let code = web.create_device_link().expect("web mints a code");
    assert_eq!(code.len(), 8);
    app.claim_device_link(&code.to_lowercase()).expect("app redeems (case-insensitive)");
    assert!(app.is_verified().unwrap(), "app is now verified server-side");
    assert!(app.claim_device_link(&code).is_err(), "single use");

    // Same account on both devices: a save uploaded by web-side identity is visible to the app.
    let mut save = vec![7u8; 8192];
    save[1] = 42;
    web.upload_cloud_save(&save, "web test", "t", 0).unwrap();
    let seen = app.my_cloud_save().unwrap().expect("app sees the account save");
    assert_eq!(seen.eeprom, save);

    // The app can now host a room (needs a verified identity).
    app.host_room(&uniq("Linked"), false, 2).expect("linked app can host");
    app.leave_room().ok();
}

#[test]
fn new_device_link_replaces_the_previous_one() {
    if !live() { return; }
    let web = verified("Relinker");
    let first = web.create_device_link().unwrap();
    let second = web.create_device_link().unwrap();
    assert_ne!(first, second);
    let app = Client::connect(&gw(), &db()).unwrap();
    assert!(app.claim_device_link(&first).is_err(), "old code revoked");
    app.claim_device_link(&second).expect("new code works");
}
