# rcua — Remote Computer Use for Agent

**`rcua`** is a cross-platform remote desktop & build-debug control node built with **Tauri 2 + Rust + React 19** that exposes a **universal MCP (Model Context Protocol)** interface for Coding Agents (Claude Code, Cursor, Antigravity, Codex, etc.).

Run it on any LAN desktop computer (**macOS / Windows / Linux Desktop**) to let your local AI Coding Agent safely sync code, compile & package cross-platform GUI apps (**Tauri 2**, **Rust GPUI**, **Go GUI**), launch them, inspect screenshots/accessibility trees/logs, run verification scripts (**Python / TypeScript / JavaScript**), and debug crashes end-to-end.

## Key Features

- **Unified Desktop GUI + LAN Web Console (Tauri 2 + React 19 + i18n)**: One React 19 frontend serves both the local Tauri 2 desktop window (native system tray, close-to-tray, native folder picker, global kill-switch shortcut) and the embedded LAN Web Console (`http://<target-ip>:9527`). Ships with English (`en`, default) and Simplified Chinese (`zh-CN`) synced dynamically across UI, window title, and native tray menu.
- **LAN Multi-Node Discovery & Aggregation**: Automatic mDNS (`_rcua._tcp.local.`) discovery of LAN nodes, token pairing, and `_peer` MCP forwarding so one local MCP endpoint can orchestrate Windows + macOS + Linux machines together.
- **Crash Flight Recorder & `gui_wait`**: Ring-buffer contact-sheet filmstrip (`debug_crash_summary`) + `gui_wait` (`window_ready`, `visual_stable`, `text_present`) + Rust/Go panic stack extraction.
- **Lightweight Client SDKs**: Zero-dependency Python (`sdks/python/rcua_client.py`) and TypeScript (`sdks/typescript/index.ts`) SDKs for cross-machine E2E test scripts.
- **Host Safety Guardrails**:
  - **Workspace Directory Jail (`allowed_roots`)** with symlink-escape protection and hard-blocked sensitive paths (`.ssh`, `.aws`, Keychains, browser profiles).
  - **3-Tier Command Policy**: `StrictBuild` (default), `StandardDev`, and `Unrestricted`.
  - **Window Interaction Scope Lock**: `ManagedAppOnly` vs `FullDesktop`.
  - **Instant Pause & Emergency Kill Switch** (Web UI, Tray menu, and global hotkey `Ctrl+Alt+Shift+Esc`).
- **Pure `cua-driver` Background GUI Engine (Non-Intrusive, Zero Mouse-Stealing)**:
  - Runs exclusively through [`trycua/cua`](https://github.com/trycua/cua)'s MIT-licensed `cua-driver` via a persistent stdio MCP sidecar (`cua-driver mcp`).
  - Delivers clicks, typing, hotkeys, drags, scrolling, screenshots, and OS Accessibility Trees in the background without stealing your physical mouse cursor or window focus.
  - Windows release installers (NSIS / MSI) and CLI zips automatically bundle `cua-driver.exe` right next to `rcua.exe` out of the box.
- **Universal MCP + Code-Mode Scripting**:
  - Native **MCP Streamable HTTP** at `POST /mcp` (`Authorization: Bearer <token>`).
  - `rcua mcp-proxy` stdio bridge adding transparent incremental `workspace_sync` (respects `.gitignore`, preserves remote `target/` & `node_modules/` build caches).
  - `script_run` for Agent-authored Python (`uv`/`python3`), TypeScript (`bun`/`tsx`), and JavaScript (`bun`/`node`) scripts with automatic `RCUA_LOCAL_API` Code-Mode helpers.

## Quick Start

### 1. Build the unified React 19 UI

```bash
pnpm --dir web install
pnpm --dir web build
```

### 2. Run the Desktop App (Tauri 2 + System Tray + Embedded LAN Web UI)

```bash
cd apps/rcua-desktop/src-tauri && cargo tauri dev
```

Or run in headless CLI mode:

```bash
cargo run -p rcua-cli -- serve
```

Open `http://<host-lan-ip>:9527` from any browser on your LAN (or use the desktop window directly) to configure authorized workspaces, inspect OS permissions, and copy your MCP config JSON.

- **Appearance** defaults to System. Choose Light or Dark in the sidebar to override it on this client only.
- **Live Monitor** follows the last window targeted by CUA on this node. It stops capturing after 60 seconds of inactivity. You can pin a window or explicitly select the desktop if the host policy permits it. Closing a target never switches the preview to desktop capture. Recent activity shows up to 200 requests from the last 15 minutes by default. Clearing this view leaves stored history intact.
- **Request logs** provides filters, details and JSONL/CSV exports. The server stores request metadata, client IP addresses, process/window IDs and action summaries in a SQLite database next to the node configuration (normally `config.requests.sqlite3`). Typed text is reduced to a character count. Screenshots, raw payloads, command arguments, paths and window titles are excluded. Process stdout/stderr and the existing in-memory audit feed remain separate.
- **App settings** controls preview quality, refresh interval and history retention. The default limits are 30 days and 200 MiB of live SQLite pages. Temporary WAL files can use additional space. Reducing limits can immediately remove old requests. Authenticated console users can query, export and clear the node's shared history.
- **Desktop startup** is opt-in and local to the desktop client. Login launches default to hidden and paused. Opening the app again brings the existing instance forward. Use the tray to resume, open the monitor, inspect logs or quit.
- **Environment checks** reflect the host, not the browser. Only macOS requests Accessibility and Screen Recording grants. On Windows, run in a signed-in desktop session; the reminder does not verify session access. On Linux, check the graphical session and `DISPLAY` if desktop access is unconfirmed.

### 3. Connect Your Coding Agent (MCP)

**Option A — Streamable HTTP (Direct):**

```json
{
  "mcpServers": {
    "remote-pc": {
      "type": "http",
      "url": "http://192.168.1.50:9527/mcp",
      "headers": {
        "Authorization": "Bearer rcua_your_token"
      }
    }
  }
}
```

**Option B — Local CLI Proxy (enables transparent `workspace_sync`):**

```json
{
  "mcpServers": {
    "remote-pc": {
      "command": "rcua",
      "args": ["mcp-proxy", "--url", "http://192.168.1.50:9527", "--token", "rcua_your_token"]
    }
  }
}
```

## Workspace Layout

- `crates/rcua-protocol` — Shared MCP, REST, WebSocket, and policy schemas
- `crates/rcua-policy` — Directory jail, command/script policies, window scope lock, audit log
- `crates/rcua-sync` — Incremental `blake3` + `zstd` workspace sync preserving remote build caches
- `crates/rcua-platform` — Display/DPI, toolchain/runtime probing, `cua-driver`/native permission doctor, keep-awake
- `crates/rcua-process` — Build/app runner, incremental log cursors, Rust/Go panic extraction, `script_run`
- `crates/rcua-gui` — `GuiDriver` trait, persistent `cua-driver mcp` background adapter, visual diff, flight recorder
- `crates/rcua-server` — Axum HTTP/WS server, MCP Streamable HTTP gateway, `rust-embed` Web UI
- `crates/rcua-cli` — `rcua` CLI (`serve`, `mcp-proxy`, `sync`)
- `apps/rcua-desktop` — Tauri 2 desktop window, system tray, and global emergency shortcut
- `web/` — Unified React 19 + TypeScript + Vite 6 + Tailwind CSS v4 management UI

## License

MIT
