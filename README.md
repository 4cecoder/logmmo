<p align="center">
  <img src="branding/discord_banner_960x540.png" alt="LogMMO Banner" width="760" />
</p>

<h1 align="center">LogMMO</h1>

<p align="center">
  <strong>Cross-Platform 16:9 HD Remaster & Online Engine for Legacy of Goku / Buu's Fury</strong><br />
  Play natively at 60 FPS on <strong>macOS</strong>, <strong>Windows</strong>, <strong>Linux / Steam Deck</strong>, and <strong>Android</strong> with Co-Op, Retina HUD art, and built-in auto-updates.
</p>

<p align="center">
  <a href="https://github.com/4cecoder/logmmo/releases/latest">
    <img src="https://img.shields.io/github/v/release/4cecoder/logmmo?include_prereleases&style=for-the-badge&color=f59e0b&label=Download" alt="Latest Release" />
  </a>
  <a href="https://github.com/4cecoder/logmmo/actions/workflows/ci.yml">
    <img src="https://img.shields.io/github/actions/workflow/status/4cecoder/logmmo/ci.yml?style=for-the-badge&label=CI" alt="CI Status" />
  </a>
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20Windows%20%7C%20Linux%20%7C%20Android-2563eb?style=for-the-badge" alt="Platforms" />
  <img src="https://img.shields.io/badge/Engine-Pure%20Rust%20%2B%20Bevy-ea580c?style=for-the-badge" alt="Rust + Bevy" />
</p>

---

## Why Play LogMMO?

- **True 16:9 HD Widescreen at 60 FPS:** Native Rust + Bevy engine (not an emulator wrapper) with crisp Retina HUD assets (`assets_hd/`), metallic GBA Scouter, and live Dragon Radar.
- **1:1 GBA Campaign Accuracy:** Decoded ROM script VM, all 23 playable techniques (Super Saiyan, SSJ3, Great Saiyaman, Fusion Dance, Kamehameha, Big Bang Attack, and more), and full Saga 1 to 9 progression.
- **Cross-Platform Co-Op & MMO Roadmap:** Host or join co-op sessions across macOS, Windows, and Android today, with our **100s-of-Players World Hub**, **Anti-Grief Instanced Story Co-Op**, and **Spatial Proximity Voice Chat** actively in development.
- **One-Click Auto-Updates:** LogMMO automatically checks GitHub Releases (`latest.json`) on startup and notifies you in-game when a new build drops (`F10` to update).
- **In-Game Bug Reporter (`F2`):** Press `F2` anytime to snap a screenshot + live telemetry straight to our Bug Hub so fixes ship fast.

---

## Download & Play in 2 Minutes

| Platform | Download | Notes |
| --- | --- | --- |
| **macOS (Apple Silicon)** | [`LogMMO-macOS-arm64.dmg`](https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-macOS-arm64.dmg) | Drag `LogMMO.app` to Applications. First launch: right-click -> Open. |
| **Windows (64-bit)** | [`LogMMO-Windows-x86_64.zip`](https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-Windows-x86_64.zip) | Extract and run `LogMMO.exe`. |
| **Linux (x86_64 / Steam Deck)** | [`LogMMO-Linux-x86_64.tar.gz`](https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-Linux-x86_64.tar.gz) | Extract and run `./logmmo`. Works on Ubuntu, Arch, Fedora, SteamOS. |
| **Android (arm64-v8a)** | [`LogMMO-Android-arm64.apk`](https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-Android-arm64.apk) | Enable "Install unknown apps" to sideload. Full touch + gamepad support. |

### Bring Your Own ROM (BYOR)

LogMMO ships **zero copyrighted ROM files or Nintendo/Bandai Namco assets**. You supply your own legally dumped US GBA ROM (`DBZBUUSFURY\0BG3E`, SHA-1 `f1c4b07554d2a3b1ad2f325307051e775ce68087`) once:

```bash
# Extract your legally owned ROM locally into ./assets
cargo run --release -p buus-tools -- extract /path/to/dbz.gba ./assets

# Launch LogMMO
cargo run --release -p buus-fury-pc --bin buus-fury-pc -- --assets ./assets
```

---

## Controls

| Action | Keyboard | Gamepad |
| --- | --- | --- |
| Move | Arrow Keys / WASD | D-Pad / Left Stick |
| Attack / Confirm (A) | `Z` / `J` / `Enter` | `A` (South) |
| Energy / Cancel (B) | `X` / `K` / `Backspace` | `B` (East) |
| Cycle Technique (L / R) | `Q` / `E` | `LB` / `RB` |
| Transform / Scouter | `Tab` / `C` | `Select` |
| Pause / Status Menu | `Escape` / `Enter` | `Start` |
| Fullscreen / Aspect Ratio | `F11` / `F9` | - |
| Report a Bug / View Queue | `F2` / `F3` | - |
| Check / Open Update | `F10` | - |

---

## Online Co-Op Quickstart

Host a room and share your IP/port with friends:

```bash
# Host a co-op world
buus-fury-pc --assets ./assets --host 0.0.0.0:7777 --name Goku

# Join a friend's world
buus-fury-pc --assets ./assets --join <HOST_IP>:7777 --name Vegeta
```

---

## Roadmap

- [x] **v0.1.0-alpha.1:** Native 16:9 HD engine, 1:1 ROM bytecode VM, all 23 techniques, macOS/Windows/Android CI builds, and GitHub Releases auto-updater.
- [ ] **v0.1.0-alpha.2:** Retina Nano Banana HUD & Scouter overlay, `egui` Dev Studio + headless `libmgba` oracle, and 159-case E2E parity verification.
- [ ] **v0.2.0-alpha.1:** LogMMO Online Alpha: Discord/GitHub OAuth2 accounts, 100s-of-players sharded World Hub, Host-Authoritative Anti-Grief Co-Op Story, server-authoritative anti-cheat, and LiveKit spatial proximity voice chat.

---

## Architecture

- `crates/formats/`: Pure-Rust GBA ROM format parsers, 1:1 bytecode script VM, techniques, story state, audio synth, and collision math.
- `crates/game/`: Bevy 16:9 HD client, hybrid metallic HUD, Scouter/Dragon Radar, co-op netcode, in-game `F2` Bug Reporter, and GitHub Releases auto-updater.
- `crates/tools/`: Deterministic BYOR ROM asset extractor and inspection utilities.
- `crates/android-jni/` + `android/`: Native `arm64-v8a` JNI bridge + Jetpack Compose Android launcher and touch controls.
- `services/bug-hub/`: Bun + SQLite Central Bug Hub with auto-deduplication and Discord webhook sync.
- `branding/` & `assets_hd/`: 100% original app icons, Discord banner, and Retina HUD artwork.

---

## Legal & Disclaimer

LogMMO is an independent, non-commercial fan engineering and preservation project. It contains **no copyrighted game ROMs, sprites, maps, text, or audio**. Users must provide their own legally obtained copy of the original GBA cartridge. Dragon Ball Z and related trademarks belong to Bird Studio / Shueisha / Toei Animation / Bandai Namco Entertainment.
