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
  - Runs exclusively through [`trycua/cua`](https://github.com/trycua/cua)'s MIT-licensed `cua-driver` (`v0.76.8+` compatible, with legacy schema fallback) via a persistent stdio MCP sidecar (`cua-driver mcp`).
  - Delivers clicks, typing (including element-token targeted `type_text`), `set_value_a11y`, `invoke_menu`, hotkeys, drags, scrolling, screenshots, and bounded/queried OS Accessibility Trees (`a11y_query`, `a11y_max_elements`, `a11y_max_depth`, `a11y_tree_format`) in the background without stealing your physical mouse cursor or window focus.
  - Windows release installers (NSIS / MSI) and CLI zips automatically bundle `cua-driver.exe` and `agent-browser.exe` right next to `rcua.exe` out of the box.
- **Dual-Engine Web & CDP Testing (`agent-browser` Sidecar)**:
  - Optionally integrates [`vercel-labs/agent-browser`](https://github.com/vercel-labs/agent-browser) (Apache-2.0 native Rust CLI + persistent `mcp --tools core,network,state,debug,tabs` sidecar) for isolated web testing and interactive Tauri 2 WebView2 / Electron / Wails CDP debugging.
  - Exposes 5 high-cohesion MCP tools (`web_open`, `web_observe`, `web_act_and_observe`, `web_inspect`, `web_close`) with `@eN` interactive snapshots, annotated screenshots, Console/Runtime errors, and HTTP 4xx/5xx network inspection — protected by `web_policy` (`allowed_origins`, `file://` workspace jail, and `ManagedAppOnly` CDP attach checks).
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

#### Request diagnostics and screenshots

Use **App settings → Client credentials** to issue one named bearer token per trusted agent. Copy the secret when issued. Revoking the alias or rotating the main token invalidates it. These are powerful credentials for MCP and tool calls, including scripts and peer forwarding. They cannot administer the console. Application labels from MCP initialization, SDK headers and recognized user agents are self-reported. The socket IP identifies the immediate connection. The same trace ID links both sides of a peer call.

**Request logs** shows server processing time, nearest-rank P95, HTTP body byte counts and image statistics. Image bytes are measured before Base64 encoding. Response bytes include the encoded image and JSON envelope. Totals exclude headers, transport overhead and monitor traffic. Old rows have no size measurements. Monitor throughput is a five-second average of frame message payloads. Static previews back off and identical images are suppressed by default. Preview capture uses a separate session and shares recent frames across viewers.

**App settings → Screenshots and performance** configures the node defaults. The optional `image` object works with `gui_observe`, `gui_act_and_observe` and `app_launch` over REST and MCP. The Python and TypeScript SDKs accept the same object. The initial profiles are shown below.

| Profile | Long edge | Encoding |
| --- | --- | --- |
| `auto` | 1600 px | JPEG Q85, retry at Q75 above 200 KiB |
| `economy` | 1280 px | JPEG Q70 |
| `hd` | 1920 px | JPEG Q92 |
| `original` | Native | PNG |

The target is a soft budget. Explicit `image.profile="auto"` allows one more resize attempt when the quality floor is insufficient and the grid is off. Legacy requests keep the driver pixel space. Pass `image.max_dimension` or legacy `max_width` to override the edge. The driver must support native capture for full-resolution crops.

```python
observation = client.observe(window_id="42", image={
    "profile": "hd", "region": [100, 80, 600, 400]
})
result = client.act_and_observe(
    [{"type": "click", "x": 120, "y": 90}],
    window_id="42", frame_id=observation["image_info"]["frame_id"]
)
```

A region uses native capture pixels in the order x, y, width, height. Pass the latest `image_info.frame_id` with screenshot coordinates (`frameId` in TypeScript), especially for cropped or rescaled images. rcua maps the points back to driver pixels. Observe again after a stale frame error. For text-only window reads use `include_screenshot=false` and optionally `since="latest"` for an accessibility diff. Older drivers may return a full tree or still capture internally. Actions can still capture internally for visual settling even without an output image.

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
- `crates/rcua-gui` — `GuiDriver` trait, schema-adaptive `cua-driver mcp` background adapter (`v0.76+`), visual diff, flight recorder
- `crates/rcua-web` — Persistent `agent-browser mcp` Web/CDP sidecar adapter (`web_open`, `web_observe`, `web_act_and_observe`, `web_inspect`, `web_close`)
- `crates/rcua-server` — Axum HTTP/WS server, MCP Streamable HTTP gateway, `rust-embed` Web UI
- `crates/rcua-cli` — `rcua` CLI (`serve`, `mcp-proxy`, `sync`)
- `apps/rcua-desktop` — Tauri 2 desktop window, system tray, and global emergency shortcut
- `web/` — Unified React 19 + TypeScript + Vite 6 + Tailwind CSS v4 management UI

## License

MIT
