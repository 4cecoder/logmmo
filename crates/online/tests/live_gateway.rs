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
