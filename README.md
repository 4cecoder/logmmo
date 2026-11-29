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
  <img src="https://img.shields.io/badge/Platforms-macOS%20%7C%20Windows%20%7C%20Linux%20%7C%20Android%20%7C%20WASM-2563eb?style=for-the-badge" alt="Platforms" />
  <img src="https://img.shields.io/badge/Engine-Pure%20Rust%20%2B%20Bevy%200.20-ea580c?style=for-the-badge" alt="Rust + Bevy 0.20" />
</p>

---

## Why Play LogMMO?

- **True 16:9 HD Widescreen at 60 FPS (Bevy 0.20):** Native Rust + Bevy 0.20 engine (zero emulator wrapper) with crisp Retina HUD assets, 2.5D Earth World Map flight, metallic GBA Scouter, and live Dragon Radar.
- **100% On-Device Pure-Rust GBA Cartridge Carver:** Pick your legally dumped US `.gba` cartridge directly inside the Android, macOS, Windows, Linux, or WebAssembly app and LogMMO carves all ~14,094 maps, sprites, fonts, scripts, portraits, VFX, and audio natively in under 5 seconds with live stage-by-stage progress.
- **Cross-Platform Co-Op, Prologue Ghost Mode & Spatial Voice:** Play Co-Op right from `Pause -> Options -> CO-OP` or [4cecoder.github.io/logmmo/coop/](https://4cecoder.github.io/logmmo/coop/). Join friends even during Saga 1 Prologue as a translucent spirit ghost, reserve your Z-Fighter slot, and unlock full worldwide roaming + LiveKit room-scoped voice chat automatically when Prologue finishes.
- **Discord OAuth2, Cloud Save Sync & Scouter Leaderboard:** Sign in with Discord to sync your 8 KB `save.eep` across macOS, Android, and Web with anti-wipe & integrity guards, earn Scouter Power Level ranks (`Earthling` -> `God of Destruction`), and unlock badges at [/profile/](https://4cecoder.github.io/logmmo/profile/).
- **Silent & Manual Auto-Updates (`LMD1` Delta + SHA-256):** Automatic background checks on startup + one-tap `AUTO UPDATE` inside `Pause -> Options -> SYSTEM` (or `F10` on desktop).
- **In-Game Bug Reporter (`F2` / Android `BUG` Pill):** Snap a screenshot + live telemetry straight to the Bug Hub so fixes ship fast.

---

## Download & Play in 2 Minutes

| Platform | Download | Notes |
| --- | --- | --- |
| **macOS (Apple Silicon)** | [`LogMMO-macOS-arm64.dmg`](https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-macOS-arm64.dmg) | Drag `LogMMO.app` to Applications. First launch: right-click -> Open. |
| **Windows (64-bit)** | [`LogMMO-Windows-x86_64.zip`](https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-Windows-x86_64.zip) | Extract and run `LogMMO.exe`. |
| **Linux (x86_64 / Steam Deck)** | [`LogMMO-Linux-x86_64.tar.gz`](https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-Linux-x86_64.tar.gz) | Extract and run `./logmmo`. Works on Ubuntu, Arch, Fedora, SteamOS. |
| **Android (arm64-v8a)** | [`LogMMO-Android-arm64.apk`](https://github.com/4cecoder/logmmo/releases/latest/download/LogMMO-Android-arm64.apk) | Enable "Install unknown apps" to sideload. Full touch + gamepad support. |

### Bring Your Own ROM (BYOR)

LogMMO ships **zero copyrighted ROM files or Nintendo/Bandai Namco assets**. Just pick your legally dumped US GBA ROM (`DBZBUUSFURY\0BG3E`, SHA-1 `f1c4b07554d2a3b1ad2f325307051e775ce68087`) inside the launcher on **Android, macOS, Windows, Linux, or Web** — our pure-Rust carver extracts and verifies all ~14,094 assets natively on-device in seconds.

```bash
# Or launch from source on desktop (auto-opens the BYOR cartridge picker on first run)
cargo run --release -p buus-fury-pc --bin buus-fury-pc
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

- [x] **v0.1.0-alpha.1 to alpha.6:** Native 16:9 HD engine, 1:1 ROM bytecode VM, 2.5D World Map flight, all 23 techniques, Retina HUD, landscape Android bug reporter, consolidated Pause -> Options, LAN Co-Op, and SHA-256 auto-updater.
- [x] **v0.1.0-alpha.7 to alpha.8:** **Bevy 0.20.1**, 100% pure-Rust universal GBA ROM carver (~14,094 assets carved natively on Android/macOS/Windows/Linux/WASM with live progress), hardened SpacetimeDB Discord OAuth2 + Cloud Save Sync + Scouter Power Level Leaderboard + Co-Op Server Autofind.
- [ ] **v0.2.0-alpha.1:** 100s-of-players sharded World Hub, Host-Authoritative Anti-Grief Co-Op Story, and LiveKit spatial proximity voice chat.

---

## Architecture

- `crates/formats/`: Pure-Rust GBA ROM universal carver (`carver*.rs`), 1:1 bytecode script VM, techniques, 2.5D World Map, story state, S3M audio synth, and collision math.
- `crates/game/`: Bevy 0.20 16:9 HD client, hybrid metallic HUD, Scouter/Dragon Radar, LAN/online co-op netcode, in-game `F2` Bug Reporter, and `LMD1` delta + GitHub Releases auto-updater.
- `crates/android-jni/` & `android/`: Jetpack Compose + Material 3 Android launcher, live JNI cartridge carver progress, custom touch controls, and landscape bug reporter.
- `server/logmmo-stdb/`: Hardened SpacetimeDB 2.x Rust module for server-side Discord OAuth2 verification, private cross-device cloud saves, public/private co-op rooms, and Scouter Power Level gamification.
- `crates/android-jni/` + `android/`: Native `arm64-v8a` JNI bridge + Jetpack Compose Android launcher and touch controls.
- `services/bug-hub/`: Bun + SQLite Central Bug Hub with auto-deduplication and Discord webhook sync.
- `branding/` & `assets_hd/`: 100% original app icons, Discord banner, and Retina HUD artwork.

---

## Legal & Disclaimer

LogMMO is an independent, non-commercial fan engineering and preservation project. It contains **no copyrighted game ROMs, sprites, maps, text, or audio**. Users must provide their own legally obtained copy of the original GBA cartridge. Dragon Ball Z and related trademarks belong to Bird Studio / Shueisha / Toei Animation / Bandai Namco Entertainment.
