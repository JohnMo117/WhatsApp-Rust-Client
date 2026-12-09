# Software Requirements Specification: Native Rust Core & Web UI WhatsApp Client (`whatsapp-rust`)

## 1. System Overview & Architecture
The goal is to build a lightweight WhatsApp desktop client from scratch that eliminates external Go/Node.js gateways and avoids Electron's heavy memory footprint.

* **Core Engine (Local Backend):** Written in **Rust** using the native `whatsapp-rust` crate to handle the multi-device protocol, E2E encryption, history synchronization, and SQLite persistence.
* **Communication Layer:** Embedded local server (`Axum` + `Tokio`) exposing a minimal REST API and a bidirectional **WebSocket** channel on `localhost` for real-time event streaming.
* **Web Interface (Frontend):** Ultra-fast SPA (`React + Vite + TypeScript`) rendered locally, replicating the WhatsApp Desktop UX without heavy background processes.

---

## 2. Functional Requirements (FR)

### FR-01: Authentication & Device Linking
* **FR-01.1:** On initial startup without an active session, the Rust core must generate the QR code payload and emit it via WebSocket to the web UI for real-time rendering.
* **FR-01.2:** Support alternative linking via an **8-digit Pairing Code** by entering a phone number from the UI.
* **FR-01.3:** Persist cryptographic keys and session state in local SQLite for automatic reconnection on app restart.
* **FR-01.4:** Support logging out (`Logout`), unlinking the device from WhatsApp servers and wiping local session credentials.

### FR-02: Chat & Contact Management
* **FR-02.1:** Synchronize and list individual and group conversations sorted by the latest message timestamp.
* **FR-02.2:** Display chat metadata: profile picture (locally cached), contact/group name, last message preview, timestamp, unread badge count, and delivery status ticks (sent, delivered, read).
* **FR-02.3:** Implement instant real-time search to filter chats by contact name or indexed message content in SQLite.
* **FR-02.4:** Support quick chat actions: pin conversation, mute notifications, and archive chat.

### FR-03: Real-Time Messaging
* **FR-03.1:** Send and receive plain text messages with full emoji support and basic formatting (bold, italic, strikethrough, monospace).
* **FR-03.2:** Support **quoting/replying** to specific messages (`Reply`) referencing the original `message_id`.
* **FR-03.3:** Support **emoji reactions** on existing messages (add, update, or remove reaction).
* **FR-03.4:** Edit and delete own messages ("Delete for me" and "Delete for everyone").
* **FR-03.5:** Real-time presence indicators: "online", "last seen", "typing...", and "recording audio...".

### FR-04: Media Handling
* **FR-04.1:** Send, download, and decrypt images (JPEG, PNG, WebP) with inline thumbnail previews and a full-screen modal lightbox.
* **FR-04.2:** Built-in playback for voice notes and audio files (OGG/Opus, MP3) with a scrubber bar and playback speed toggle (`1x`, `1.5x`, `2x`).
* **FR-04.3:** Send and download documents (PDF, DOCX, ZIP, etc.) displaying file name, extension, and size.
* **FR-04.4:** Render static and animated stickers (WebP).

### FR-05: System & Notifications
* **FR-05.1:** Trigger native browser/OS notifications (`Web Notifications API`) upon incoming messages when the app window/tab is unfocused.
* **FR-05.2:** Visual connection status indicator in the sidebar (Connected, Reconnecting, Offline).

---

## 3. Non-Functional Requirements (NFR)

* **NFR-01 (Resource Footprint):** The compiled Rust binary (core + local web server + SQLite) must maintain a RAM footprint below **60 MB** at idle and under **120 MB** during heavy media usage.
* **NFR-02 (Low Latency):** Local event delivery between the WhatsApp socket (`whatsapp-rust`) and UI rendering must be under **50 ms**.
* **NFR-03 (Offline-First Local Storage):** All message history and avatar caches must be stored in **SQLite** (`sqlx` or `rusqlite`) to allow browsing past conversations offline.
* **NFR-04 (Security):** The local HTTP/WebSocket server must bind strictly to `127.0.0.1` (loopback) and enforce a startup-generated session token to prevent unauthorized local processes from accessing messages.
* **NFR-05 (Single-Binary Packaging):** Static frontend assets (`HTML/CSS/JS`) must be embeddable directly into the final Rust binary (via `rust-embed`) for portable single-executable distribution.

---

## 4. Data Architecture & Local API Contract

### 4.1 WebSocket Events (`ws://127.0.0.1:<PORT>/ws`)
| Direction | Event | Payload (JSON) | Description |
| :--- | :--- | :--- | :--- |
| `Server -> UI` | `auth.qr` | `{ "qr_data": "string", "timeout": 60 }` | Sends string payload to render QR code on canvas/SVG. |
| `Server -> UI` | `auth.ready` | `{ "phone": "521...", "push_name": "..." }` | Session authenticated and initial sync ready. |
| `Server -> UI` | `message.new` | `{ "chat_id": "...", "msg": { ... } }` | Incoming or synced message payload. |
| `Server -> UI` | `message.ack` | `{ "msg_id": "...", "status": "read" }` | Delivery/read receipt status update. |
| `Server -> UI` | `chat.presence`| `{ "chat_id": "...", "state": "composing" }` | Contact typing or online state update. |
| `UI -> Server` | `message.send` | `{ "chat_id": "...", "text": "...", "reply_to": null }` | Instructs Rust core to encrypt and dispatch message. |

### 4.2 Complementary REST Endpoints
* `GET /api/chats?limit=50&offset=0` — Fetches paginated chat list from SQLite.
* `GET /api/chats/:id/messages?before_id=...` — Loads message history for a specific chat.
* `POST /api/media/upload` — Accepts `multipart/form-data` from the UI for Rust to encrypt and upload to WhatsApp servers.
* `GET /api/media/:media_id` —