# WhatsApp Rust Client

[![CI & Desktop Build](https://github.com/JohnMo117/WhatsApp-Rust-Client/actions/workflows/build.yml/badge.svg)](https://github.com/JohnMo117/WhatsApp-Rust-Client/actions/workflows/build.yml)
[![Rust](https://img.shields.io/badge/Rust-2024%20Edition-orange.svg)](https://www.rust-lang.org/)
[![Tauri](https://img.shields.io/badge/Tauri-v2-24C8DB.svg)](https://v2.tauri.app/)
[![React](https://img.shields.io/badge/React-19-61DAFB.svg)](https://react.dev/)

A lightweight, native WhatsApp desktop client built with **Rust**, **Tauri v2**, and **React + TypeScript**, powered by [`whatsapp-rust`](https://crates.io/crates/whatsapp-rust). Designed to eliminate external Go/Node.js runtime gateways and Electron's heavy memory footprint while keeping your keys and message history stored locally in SQLite.

---

## Downloads & Builds

### Pre-built Desktop Installers (Windows)

| Build Channel | Platform | Formats | Link |
| :--- | :--- | :--- | :--- |
| **GitHub Releases** *(tagged `v*` releases)* | Windows (x64) | `.exe` (NSIS), `.msi` | [Releases Page](https://github.com/JohnMo117/WhatsApp-Rust-Client/releases) · [Latest Release](https://github.com/JohnMo117/WhatsApp-Rust-Client/releases/latest) |
| **Latest CI Build Artifacts** *(`main` branch)* | Windows (x64) | `.exe` (NSIS), `.msi` (`whatsapp-rust-windows-installers`) | [CI & Desktop Build Workflows](https://github.com/JohnMo117/WhatsApp-Rust-Client/actions/workflows/build.yml) · [Latest Passing `main` Run](https://github.com/JohnMo117/WhatsApp-Rust-Client/actions/runs/48391276562) |

> **Notes on downloading builds:**
> - **GitHub Actions Artifacts** (such as the [`whatsapp-rust-windows-installers`](https://github.com/JohnMo117/WhatsApp-Rust-Client/actions/runs/48391276562/artifacts/16327189795) zip from the latest `main` build) require being signed in to a GitHub account to download from the Actions run page.
> - **GitHub Releases** are publicly downloadable without signing in once a `v*` tag (e.g. `v0.1.0`) is pushed. See [Publishing a Release](#publishing-a-release) below.
> - **Linux & macOS** installers are not yet packaged in CI; you can build natively on Linux or macOS by following [Building from Source](#building-from-source).

---

## Features

- **Native WhatsApp Multi-Device Core:** Connects directly to WhatsApp servers in Rust using `whatsapp-rust` (`0.8.0`) with end-to-end encryption—no separate Node.js or Go bridge process.
- **QR Code Pairing & Session Persistence:** Live QR code rendering with an expiration countdown bar and automatic session refresh. Cryptographic device keys and session state persist locally in SQLite for automatic reconnection across restarts.
- **Offline-First Local SQLite Cache:** Chats and message history are persisted via `sqlx` (SQLite in WAL mode) for fast startup and paginated history loading.
- **Real-Time Messaging & Replies:**
  - Send and receive text messages with optimistic UI updates and delivery/read receipt indicators (`sending`, `sent`, `delivered`, `read`/`played`, `failed`).
  - Quote/reply to existing messages (`reply_to`).
  - Start new conversations directly by phone number or WhatsApp JID.
  - Real-time chat search across contact names, JIDs, and latest message previews.
- **Media & Rich Message Support:**
  - Upload and send encrypted images and documents (`.png`, `.jpg`, `.webp`, `.pdf`, `.doc`, `.docx`, `.zip`, `.txt`, etc.) with optional captions.
  - Displays inbound previews for photos, videos, voice notes/audio, documents, stickers, locations, contacts, and reactions.
- **Live Presence & Desktop Notifications:**
  - Real-time `typing...`, `recording audio...`, and `online` presence indicators.
  - Native desktop notifications when the window is unfocused, with click-to-focus window restoration.
- **Status Bar & Account Management:**
  - Persistent status bar showing Tauri IPC health, engine connection state, and retry controls.
  - Clean logout that deregisters the linked device and resets local session credentials.

---

## Architecture

The application combines a native Rust backend with a local React webview over **Tauri v2 IPC** (no external localhost HTTP/WebSocket port required):

```text
┌──────────────────────────────────────────────────────────┐
│                 Tauri v2 Desktop Window                  │
│  ┌────────────────────────────────────────────────────┐  │
│  │        Frontend (web-ui: React 19 + Vite + TS)     │  │
│  │   useWhatsAppSocket ─▶ invoke() & listen("wa://*") │  │
│  └─────────────────────────▲──────────────────────────┘  │
└────────────────────────────┼─────────────────────────────┘
                             │ Tauri IPC (commands + events)
┌────────────────────────────▼─────────────────────────────┐
│                 Rust Backend (src/)                      │
│  commands.rs ──▶ ClientCommand channel ──▶ wa_engine     │
│  main.rs     ◀── ServerEvent ("wa://event") ◀──┘   │     │
│                                                    ▼     │
│  db/mod.rs (SQLite: wa_client.db)     whatsapp-rust Bot  │
│                                   (SQLite: wa_session.db)│
└──────────────────────────────────────────────────────────┘
```

### Repository Layout

```text
.
├── .devcontainer/          # Dev Container setup (Rust, Node 22, Tauri Linux deps, noVNC)
├── .github/workflows/      # GitHub Actions CI & Windows installer build workflow
├── capabilities/           # Tauri v2 window/core capability permissions
├── icons/                  # Cross-platform app icons (.ico, .icns, .png, mobile assets)
├── src/
│   ├── main.rs             # Tauri app bootstrap, SQLite init, IPC event bridge
│   ├── commands.rs         # Tauri IPC commands (health, auth, chats, messages, media, logout)
│   ├── events.rs           # Shared ServerEvent, ClientCommand, and AuthSnapshot contracts
│   ├── db/mod.rs           # SQLite schema, migrations, chat/message queries & pagination
│   └── wa_engine/mod.rs    # whatsapp-rust Bot lifecycle, sync, media upload, presence & receipts
├── web-ui/                 # React + TypeScript + Vite frontend
├── Cargo.toml              # Rust dependencies and package metadata
├── tauri.conf.json         # Tauri v2 window, build hooks, and bundle configuration
└── REQUIREMENTS.md         # Original Software Requirements Specification
```

### Local Data Storage

All session keys and cached chat history stay on your machine under the OS app local data directory (`app_local_data_dir/data`, identifier `com.whatsapprust.client`):
- `wa_client.db` — Cached chats and messages (`chats`, `messages` tables).
- `wa_session.db` — WhatsApp multi-device cryptographic keys and session state.

---

## Building from Source

### Prerequisites

- **Rust** (stable toolchain, 2024 edition) — [rustup.rs](https://rustup.rs/)
- **Node.js 22+** and **pnpm** (`corepack enable` or `npm install -g pnpm`)
- **Tauri v2 system dependencies**:
  - **Linux (Debian/Ubuntu):**
    ```bash
    sudo apt-get update
    sudo apt-get install -y --no-install-recommends \
      libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev \
      libssl-dev libayatana-appindicator3-dev librsvg2-dev pkg-config \
      libgtk-3-dev patchelf
    ```
  - **Windows:** Visual Studio C++ Build Tools and WebView2 (preinstalled on Windows 10/11).
  - **macOS:** Xcode Command Line Tools (`xcode-select --install`).

### Setup & Run in Development

1. **Clone the repository:**
   ```bash
   git clone https://github.com/JohnMo117/WhatsApp-Rust-Client.git
   cd WhatsApp-Rust-Client
   ```

2. **Install frontend dependencies:**
   ```bash
   pnpm --dir web-ui install --frozen-lockfile
   ```

3. **Launch the Tauri desktop app in dev mode** (starts Vite on `127.0.0.1:5173` and compiles the Rust backend):
   ```bash
   pnpm --dir web-ui tauri dev
   ```

### Production Build (Local Installers)

Build the optimized release binary and platform installers (`.msi`/`.exe` on Windows, `.deb`/`.AppImage` on Linux, `.dmg`/`.app` on macOS):

```bash
pnpm --dir web-ui tauri build
```

Generated bundles are written to `target/release/bundle/`.

### Linting & Tests

```bash
# Lint frontend (oxlint)
pnpm --dir web-ui lint

# Typecheck & bundle frontend
pnpm --dir web-ui build

# Run Rust unit tests
cargo test
```

### Dev Container

A preconfigured [`.devcontainer/devcontainer.json`](.devcontainer/devcontainer.json) is included with Rust, Node.js 22, `pnpm`, GitHub CLI, all Tauri Linux dependencies, and `desktop-lite` (noVNC virtual desktop on port `6080`) for running GUI builds inside containers or GitHub Codespaces.

---

## CI/CD & Publishing a Release

The [CI & Desktop Build](.github/workflows/build.yml) workflow runs on pushes to `main`, `v*` tags, pull requests, and manual `workflow_dispatch`:
1. **`check` (`ubuntu-latest`):** Installs Tauri Linux dependencies, runs `pnpm --dir web-ui lint`, `pnpm --dir web-ui build`, and `cargo test`.
2. **`build-windows` (`windows-latest`):** Builds the Tauri Windows installers (`.msi` and NSIS `.exe`) on pushes and manual runs, uploads them as the `whatsapp-rust-windows-installers` workflow artifact, and automatically publishes a GitHub Release when triggered by a `v*` tag.

To cut a new public release with downloadable Windows installers:
```bash
git tag v0.1.0
git push origin v0.1.0
```

---

## Roadmap

Planned enhancements tracked in [`REQUIREMENTS.md`](REQUIREMENTS.md):
- 8-digit phone number pairing code authentication alongside QR code linking
- Inline image lightbox, voice-note/audio scrubber with playback speed toggle (`1x`, `1.5x`, `2x`), and media downloads
- Sending emoji reactions, message editing, and "Delete for me / everyone"
- Chat pinning, muting, and archiving controls
- Automated Linux (`.deb` / `.AppImage`) and macOS (`.dmg`) CI release builds
