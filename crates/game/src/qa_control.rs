//! Headed E2E QA control server (`--qa-control 127.0.0.1:7890`).
//!
//! Pure-`std` localhost TCP line protocol (zero extra dependencies) so `tools/qa_ctl.py` can
//! drive a live headed `buus-fury-pc` window: inject button presses, inspect live state as JSON,
//! dump the rendered framebuffer to a PNG for visual inspection, and quit cleanly.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};

use bevy::app::AppExit;
use bevy::prelude::*;

use crate::display::DisplayViewport;
use crate::field_screen::FieldScene;
use crate::gameplay::GameImage;
use crate::input::GameButton;
use crate::screen::Screen;

/// Button bits injected by the QA controller for the current tick.
#[derive(Resource, Default, Clone, Copy, Debug)]
pub struct QaInputOverride {
    pub bits: u16,
    pub remaining_frames: u32,
}

struct PendingWait {
    stream: TcpStream,
    remaining_frames: u32,
}

/// Non-blocking localhost TCP controller for headed QA playtesting.
#[derive(Resource, Default)]
pub struct QaControlServer {
    listener: Option<TcpListener>,
    waiting: Vec<PendingWait>,
}

impl QaControlServer {
    /// Binds a non-blocking TCP QA control listener on `addr` (e.g. `127.0.0.1:7890`).
    ///
    /// # Errors
    /// Fails if binding the TCP socket fails.
    pub fn bind(addr: &str) -> Result<Self, std::io::Error> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener: Some(listener),
            waiting: Vec::new(),
        })
    }
}

fn parse_button(name: &str) -> Option<GameButton> {
    match name.to_ascii_lowercase().as_str() {
        "a" => Some(GameButton::A),
        "b" => Some(GameButton::B),
        "start" => Some(GameButton::Start),
        "select" => Some(GameButton::Select),
        "up" => Some(GameButton::Up),
        "down" => Some(GameButton::Down),
        "left" => Some(GameButton::Left),
        "right" => Some(GameButton::Right),
        "l" => Some(GameButton::L),
        "r" => Some(GameButton::R),
        _ => None,
    }
}

fn send_json(stream: &mut TcpStream, json: &str) {
    let _ = stream.write_all(json.as_bytes());
    let _ = stream.write_all(b"\n");
    let _ = stream.flush();
}

/// Minimal uncompressed true-color RGBA PNG encoder (zero extra dependencies).
fn write_rgba_png(path: &str, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    if rgba.len() != (width as usize) * (height as usize) * 4 {
        return Err(format!(
            "buffer length {} does not match {}x{}x4",
            rgba.len(),
            width,
            height
        ));
    }
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }
    fn adler32(bytes: &[u8]) -> u32 {
        let mut a = 1u32;
        let mut b = 0u32;
        for &byte in bytes {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }
    fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let crc_start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[crc_start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    let mut raw = Vec::with_capacity((height as usize) * (1 + (width as usize) * 4));
    let stride = (width as usize) * 4;
    for row in 0..(height as usize) {
        raw.push(0);
        raw.extend_from_slice(&rgba[row * stride..(row + 1) * stride]);
    }
    let mut zlib = Vec::with_capacity(raw.len() + 64);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut offset = 0usize;
    while offset < raw.len() {
        let len = (raw.len() - offset).min(65535);
        let is_final = offset + len >= raw.len();
        zlib.push(if is_final { 1 } else { 0 });
        let len16 = len as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + len]);
        offset += len;
    }
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 64);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &zlib);
    push_chunk(&mut png, b"IEND", &[]);
    std::fs::write(path, png).map_err(|e| e.to_string())
}

/// Fixed-update Bevy system servicing `--qa-control` TCP clients.
#[allow(clippy::too_many_arguments)]
pub fn tick_qa_control(
    mut server: ResMut<QaControlServer>,
    mut qa_input: ResMut<QaInputOverride>,
    mut screen: ResMut<Screen>,
    mut field: ResMut<FieldScene>,
    display: Option<Res<DisplayViewport>>,
    image: Res<GameImage>,
    images: Res<Assets<Image>>,
    mut exit: MessageWriter<AppExit>,
) {
    if qa_input.remaining_frames > 0 {
        qa_input.remaining_frames -= 1;
        if qa_input.remaining_frames == 0 {
            qa_input.bits = 0;
        }
    }

    let mut still_waiting = Vec::new();
    for mut waiter in server.waiting.drain(..) {
        if waiter.remaining_frames <= 1 {
            send_json(&mut waiter.stream, r#"{"ok":true,"message":"done"}"#);
        } else {
            waiter.remaining_frames -= 1;
            still_waiting.push(waiter);
        }
    }
    server.waiting = still_waiting;

    let Some(listener) = server.listener.as_ref() else {
        return;
    };
    let mut accepted = Vec::new();
    loop {
        match listener.accept() {
            Ok((stream, _)) => accepted.push(stream),
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(_) => break,
        }
    }

    for mut stream in accepted {
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(250)));
        let mut buf = [0u8; 4096];
        let Ok(n) = stream.read(&mut buf) else {
            continue;
        };
        let Ok(line) = std::str::from_utf8(&buf[..n]) else {
            continue;
        };
        let mut parts = line.split_whitespace();
        let Some(cmd) = parts.next() else {
            continue;
        };
        match cmd {
            "state" => {
                let key = field.map_key();
                let (px, py) = field.player_pixels();
                let (hp, max_hp) = field.player_hp();
                let (ki, max_ki) = field.player_ki();
                let vp = display
                    .as_deref()
                    .map_or([240, 160], |d| [d.viewport.width, d.viewport.height]);
                let reply = format!(
                    r#"{{"ok":true,"screen":"{:?}","map":[{},{},{}],"player_pixels":[{},{}],"hp":[{},{}],"ki":[{},{}],"viewport":[{},{}],"bg_visible_mask":{}}}"#,
                    *screen,
                    key.group,
                    key.area_id,
                    key.selector,
                    px,
                    py,
                    hp,
                    max_hp,
                    ki,
                    max_ki,
                    vp[0],
                    vp[1],
                    field.bg_visible_mask
                );
                send_json(&mut stream, &reply);
            }
            "warp" => {
                let g = parts.next().and_then(|s| s.parse::<u8>().ok());
                let a = parts.next().and_then(|s| s.parse::<u8>().ok());
                let sel = parts.next().and_then(|s| s.parse::<u8>().ok());
                let x = parts.next().and_then(|s| s.parse::<i32>().ok());
                let y = parts.next().and_then(|s| s.parse::<i32>().ok());
                match (g, a, sel, x, y) {
                    (Some(g), Some(a), Some(sel), Some(x), Some(y)) => {
                        match field.qa_warp(g, a, sel, (x, y)) {
                            Ok(()) => {
                                *screen = Screen::Field;
                                send_json(
                                    &mut stream,
                                    &format!(
                                        r#"{{"ok":true,"map":[{g},{a},{sel}],"player_pixels":[{x},{y}],"bg_visible_mask":{}}}"#,
                                        field.bg_visible_mask
                                    ),
                                );
                            }
                            Err(e) => {
                                send_json(&mut stream, &format!(r#"{{"ok":false,"message":"{e}"}}"#))
                            }
                        }
                    }
                    _ => send_json(
                        &mut stream,
                        r#"{"ok":false,"message":"usage: warp <group> <area> <selector> <x> <y>"}"#,
                    ),
                }
            }
            "press" => {
                let btn_name = parts.next().unwrap_or("");
                let count = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(6)
                    .max(1);
                if let Some(btn) = parse_button(btn_name) {
                    qa_input.bits = btn.mask();
                    qa_input.remaining_frames = count;
                    server.waiting.push(PendingWait {
                        stream,
                        remaining_frames: count,
                    });
                } else {
                    send_json(
                        &mut stream,
                        &format!(r#"{{"ok":false,"message":"unknown button: {btn_name}"}}"#),
                    );
                }
            }
            "wait" => {
                let count = parts
                    .next()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(30)
                    .max(1);
                server.waiting.push(PendingWait {
                    stream,
                    remaining_frames: count,
                });
            }
            "screenshot" => {
                let path = line.trim().strip_prefix("screenshot").unwrap_or("").trim();
                if path.is_empty() {
                    send_json(&mut stream, r#"{"ok":false,"message":"missing path"}"#);
                    continue;
                }
                if let Some(img) = images.get(&image.0)
                    && let Some(data) = img.data.as_deref()
                {
                    let w = img.texture_descriptor.size.width;
                    let h = img.texture_descriptor.size.height;
                    match write_rgba_png(path, w, h, data) {
                        Ok(()) => send_json(
                            &mut stream,
                            &format!(r#"{{"ok":true,"width":{w},"height":{h},"path":"{path}"}}"#),
                        ),
                        Err(e) => {
                            send_json(&mut stream, &format!(r#"{{"ok":false,"message":"{e}"}}"#))
                        }
                    }
                } else {
                    send_json(
                        &mut stream,
                        r#"{"ok":false,"message":"framebuffer not ready"}"#,
                    );
                }
            }
            "quit" => {
                send_json(&mut stream, r#"{"ok":true,"message":"quitting"}"#);
                exit.write(AppExit::Success);
            }
            _ => {
                send_json(
                    &mut stream,
                    &format!(r#"{{"ok":false,"message":"unknown cmd: {cmd}"}}"#),
                );
            }
        }
    }
}
