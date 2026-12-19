use anyhow::Result;
use rcua_protocol::{
    DisplayInfo, PermissionItem, PermissionReport, PermissionState, ToolchainInfo,
};
use std::ffi::OsStr;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Child;
use std::process::{Command, Stdio};

/// Windows process creation flag (`CREATE_NO_WINDOW`) that prevents console-subsystem
/// child processes (including `.cmd`/`.bat` wrappers via `cmd.exe`) from flashing a
/// visible terminal window when spawned from a GUI application.
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Create a `std::process::Command` configured to never flash a console window on Windows.
pub fn new_hidden_command<S: AsRef<OsStr>>(program: S) -> Command {
    let mut cmd = Command::new(program);
    configure_command_hidden(&mut cmd);
    cmd
}

/// Apply `CREATE_NO_WINDOW` to an existing `std::process::Command` on Windows.
pub fn configure_command_hidden(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Discover likely LAN IPv4 addresses for displaying in the Web UI / tray menu.
pub fn detect_lan_addresses() -> Vec<String> {
    let mut addrs = Vec::new();
    // Primary outbound LAN IP via non-blocking UDP connect trick (no packets sent)
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(local) = sock.local_addr() {
                let ip = local.ip().to_string();
                if !ip.starts_with("127.") && ip != "0.0.0.0" {
                    addrs.push(ip);
                }
            }
        }
    }
    if addrs.is_empty() {
        addrs.push("127.0.0.1".to_string());
    }
    addrs
}

/// Detect active displays & DPI scaling factors.
pub fn detect_displays() -> Vec<DisplayInfo> {
    match xcap::Monitor::all() {
        Ok(monitors) => monitors
            .into_iter()
            .enumerate()
            .map(|(idx, m)| DisplayInfo {
                id: m.id().unwrap_or(idx as u32),
                name: m.name().unwrap_or_else(|_| format!("Display {}", idx + 1)),
                width: m.width().unwrap_or(0),
                height: m.height().unwrap_or(0),
                scale_factor: m.scale_factor().unwrap_or(1.0),
                is_primary: m.is_primary().unwrap_or(idx == 0),
            })
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Probe installed build toolchains on this host.
pub fn detect_toolchains() -> Vec<ToolchainInfo> {
    let candidates: &[(&str, &[&str])] = &[
        ("cargo", &["--version"]),
        ("rustc", &["--version"]),
        ("cargo-tauri", &["--version"]),
        ("node", &["--version"]),
        ("pnpm", &["--version"]),
        ("npm", &["--version"]),
        ("go", &["version"]),
        ("wails", &["version"]),
        ("cmake", &["--version"]),
        ("git", &["--version"]),
        ("xcodebuild", &["-version"]),
        ("msbuild", &["-version"]),
    ];
    probe_binaries(candidates)
}

/// Probe installed script runtimes for `script_run` (Code-Mode).
pub fn detect_script_runtimes() -> Vec<ToolchainInfo> {
    let candidates: &[(&str, &[&str])] = &[
        ("uv", &["--version"]),
        ("python3", &["--version"]),
        ("python", &["--version"]),
        ("bun", &["--version"]),
        ("tsx", &["--version"]),
        ("node", &["--version"]),
        ("deno", &["--version"]),
    ];
    probe_binaries(candidates)
}

fn probe_binaries(candidates: &[(&str, &[&str])]) -> Vec<ToolchainInfo> {
    let mut found = Vec::new();
    for (name, args) in candidates {
        if let Some(path) = find_in_path(name) {
            let version = new_hidden_command(&path)
                .args(*args)
                .stdin(Stdio::null())
                .output()
                .ok()
                .and_then(|o| {
                    let s = String::from_utf8_lossy(&o.stdout);
                    let first = s.lines().next().unwrap_or("").trim().to_string();
                    if first.is_empty() {
                        let e = String::from_utf8_lossy(&o.stderr);
                        let ef = e.lines().next().unwrap_or("").trim().to_string();
                        if ef.is_empty() { None } else { Some(ef) }
                    } else {
                        Some(first)
                    }
                });
            found.push(ToolchainInfo {
                name: (*name).to_string(),
                path: path.to_string_lossy().to_string(),
                version,
            });
        }
    }
    found
}

pub fn find_in_path(bin: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    #[cfg(windows)]
    let exts: &[&str] = if std::path::Path::new(bin).extension().is_some() {
        &[""]
    } else {
        &[".exe", ".cmd", ".bat"]
    };
    #[cfg(not(windows))]
    let exts: &[&str] = &[""];

    for dir in std::env::split_paths(&path_var) {
        for ext in exts {
            let candidate = dir.join(format!("{bin}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Locate the `cua-driver` binary (configured path, `RCUA_CUA_DRIVER_PATH`, bundled sidecar next to exe,
/// official OS installation directories, or `PATH`).
pub fn resolve_cua_driver_binary(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    if let Ok(env_path) = std::env::var("RCUA_CUA_DRIVER_PATH") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            let pb = PathBuf::from(trimmed);
            if pb.is_file() {
                return Some(pb);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            #[cfg(windows)]
            let sidecar_candidates = [
                "cua-driver.exe",
                "cua-driver-x86_64-pc-windows-msvc.exe",
                "cua-driver-aarch64-pc-windows-msvc.exe",
            ];
            #[cfg(not(windows))]
            let sidecar_candidates = [
                "cua-driver",
                "cua-driver-aarch64-apple-darwin",
                "cua-driver-x86_64-apple-darwin",
                "cua-driver-x86_64-unknown-linux-gnu",
                "cua-driver-aarch64-unknown-linux-gnu",
            ];
            for name in sidecar_candidates {
                let sidecar = dir.join(name);
                if sidecar.is_file() {
                    return Some(sidecar);
                }
                let nested = dir.join("binaries").join(name);
                if nested.is_file() {
                    return Some(nested);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let mut win_candidates: Vec<PathBuf> = Vec::new();
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local_app_data);
            // Canonical v0.2.14+ Windows install layout from `https://cua.ai/driver/install.ps1`
            win_candidates.push(base.join("Programs").join("Cua").join("cua-driver").join("bin").join("cua-driver.exe"));
            // Legacy v0.2.13 and earlier install layout
            win_candidates.push(base.join("Programs").join("trycua").join("cua-driver-rs").join("bin").join("cua-driver.exe"));
        }
        if let Some(home) = dirs::home_dir() {
            win_candidates.push(home.join(".cua-driver").join("packages").join("current").join("cua-driver.exe"));
            win_candidates.push(home.join(".cua-driver-rs").join("packages").join("current").join("cua-driver.exe"));
        }
        for candidate in win_candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut mac_candidates = vec![
            PathBuf::from("/Applications/CuaDriver.app/Contents/MacOS/cua-driver"),
            PathBuf::from("/opt/homebrew/bin/cua-driver"),
            PathBuf::from("/usr/local/bin/cua-driver"),
        ];
        if let Some(home) = dirs::home_dir() {
            mac_candidates.push(home.join(".local").join("bin").join("cua-driver"));
        }
        for candidate in mac_candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        let mut linux_candidates = vec![PathBuf::from("/usr/local/bin/cua-driver")];
        if let Some(home) = dirs::home_dir() {
            linux_candidates.push(home.join(".local").join("bin").join("cua-driver"));
        }
        for candidate in linux_candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    find_in_path("cua-driver")
}

/// Locate the `agent-browser` binary (configured path, `RCUA_AGENT_BROWSER_PATH`, bundled sidecar
/// next to exe, common install locations, or `PATH`).
pub fn resolve_agent_browser_binary(configured: Option<&str>) -> Option<PathBuf> {
    if let Some(p) = configured.map(str::trim).filter(|s| !s.is_empty()) {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    if let Ok(env_path) = std::env::var("RCUA_AGENT_BROWSER_PATH") {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            let pb = PathBuf::from(trimmed);
            if pb.is_file() {
                return Some(pb);
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            #[cfg(windows)]
            let sidecar_candidates = [
                "agent-browser.exe",
                "agent-browser-x86_64-pc-windows-msvc.exe",
                "agent-browser-aarch64-pc-windows-msvc.exe",
                "agent-browser-win32-x64.exe",
            ];
            #[cfg(not(windows))]
            let sidecar_candidates = [
                "agent-browser",
                "agent-browser-aarch64-apple-darwin",
                "agent-browser-x86_64-apple-darwin",
                "agent-browser-darwin-arm64",
                "agent-browser-darwin-x64",
                "agent-browser-x86_64-unknown-linux-gnu",
                "agent-browser-aarch64-unknown-linux-gnu",
                "agent-browser-linux-x64",
                "agent-browser-linux-arm64",
            ];
            for name in sidecar_candidates {
                let sidecar = dir.join(name);
                if sidecar.is_file() {
                    return Some(sidecar);
                }
                let nested = dir.join("binaries").join(name);
                if nested.is_file() {
                    return Some(nested);
                }
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let mut candidates = Vec::new();
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local_app_data);
            candidates.push(base.join("Programs").join("agent-browser").join("agent-browser.exe"));
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            let base = PathBuf::from(appdata);
            candidates.push(base.join("npm").join("agent-browser.cmd"));
        }
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".cargo").join("bin").join("agent-browser.exe"));
        }
        for candidate in candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    #[cfg(unix)]
    {
        let mut candidates = vec![
            PathBuf::from("/opt/homebrew/bin/agent-browser"),
            PathBuf::from("/usr/local/bin/agent-browser"),
        ];
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join(".local").join("bin").join("agent-browser"));
            candidates.push(home.join(".cargo").join("bin").join("agent-browser"));
        }
        for candidate in candidates {
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    find_in_path("agent-browser")
}

/// Detect an installed Chromium-family browser (or agent-browser Chrome for Testing cache).
pub fn detect_web_browser() -> Option<(String, PathBuf)> {
    #[cfg(target_os = "macos")]
    {
        let mac_browsers = [
            ("Google Chrome", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
            ("Microsoft Edge", "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"),
            ("Chromium", "/Applications/Chromium.app/Contents/MacOS/Chromium"),
            ("Brave", "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"),
        ];
        for (name, path) in mac_browsers {
            let pb = PathBuf::from(path);
            if pb.is_file() {
                return Some((name.to_string(), pb));
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        let mut win_browsers: Vec<(&str, PathBuf)> = Vec::new();
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Ok(base) = std::env::var(env_key) {
                let root = PathBuf::from(base);
                win_browsers.push(("Google Chrome", root.join("Google\\Chrome\\Application\\chrome.exe")));
                win_browsers.push(("Microsoft Edge", root.join("Microsoft\\Edge\\Application\\msedge.exe")));
                win_browsers.push(("Brave", root.join("BraveSoftware\\Brave-Browser\\Application\\brave.exe")));
            }
        }
        for (name, pb) in win_browsers {
            if pb.is_file() {
                return Some((name.to_string(), pb));
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        for (label, bin) in [
            ("Google Chrome", "google-chrome"),
            ("Chromium", "chromium"),
            ("Chromium", "chromium-browser"),
            ("Microsoft Edge", "microsoft-edge"),
            ("Brave", "brave-browser"),
        ] {
            if let Some(pb) = find_in_path(bin) {
                return Some((label.to_string(), pb));
            }
        }
    }

    if let Some(home) = dirs::home_dir() {
        let ab_cache = home.join(".agent-browser").join("browsers");
        if ab_cache.is_dir() {
            return Some(("Chrome for Testing (agent-browser)".to_string(), ab_cache));
        }
    }

    None
}

/// Run permission diagnostics powered by `cua-driver` (pure CUA mode).
pub fn check_permissions(configured_cua_path: Option<&str>) -> PermissionReport {
    check_permissions_full(configured_cua_path, None)
}

/// Run host permission and sidecar diagnostics for both `cua-driver` and `agent-browser`.
pub fn check_permissions_full(
    configured_cua_path: Option<&str>,
    configured_ab_path: Option<&str>,
) -> PermissionReport {
    let cua_bin = resolve_cua_driver_binary(configured_cua_path);
    let cua_version = cua_bin.as_ref().and_then(|bin| {
        new_hidden_command(bin)
            .arg("--version")
            .stdin(Stdio::null())
            .output()
            .ok()
            .and_then(|o| {
                let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                if s.is_empty() { None } else { Some(s) }
            })
    });

    let mut report = host_permission_report(std::env::consts::OS, cua_bin.as_deref(), cua_version);

    let ab_bin = resolve_agent_browser_binary(configured_ab_path);
    let ab_version = ab_bin.as_ref().and_then(|bin| {
        new_hidden_command(bin)
            .arg("--version")
            .stdin(Stdio::null())
            .output()
            .ok()
            .and_then(|o| {
                let s = String::from_utf8_lossy(&o.stdout).lines().next().unwrap_or("").trim().to_string();
                if s.is_empty() { None } else { Some(s) }
            })
    });
    let browser = detect_web_browser();
    report.agent_browser_available = ab_bin.is_some();
    report.agent_browser_version = ab_version;
    report.web_browser_available = browser.is_some();
    report.web_browser_name = browser.map(|(name, _)| name);
    report
}

fn host_permission_report(
    platform: &str,
    cua_bin: Option<&Path>,
    cua_version: Option<String>,
) -> PermissionReport {
    let mut items = Vec::new();
    if cua_bin.is_none() {
        let hint = if platform == "windows" {
            "cua-driver.exe not found next to rcua.exe or in PATH. Reinstall the full rcua Windows bundle or run `irm https://cua.ai/driver/install.ps1 | iex`, then click Re-check."
        } else {
            "cua-driver binary not found next to rcua or in PATH. Install via `/bin/bash -c \"$(curl -fsSL https://cua.ai/driver/install.sh)\"` or set the binary path in Host Permissions."
        };
        items.push(PermissionItem {
            id: "cua_driver".into(),
            name: "Cua Driver Sidecar (后台无抢鼠标引擎)".into(),
            state: PermissionState::Denied,
            source: "rcua-sidecar".into(),
            hint: Some(hint.into()),
        });
    }

    match platform {
        #[cfg(target_os = "macos")]
        "macos" => collect_macos_permissions(cua_bin, &mut items),
        "windows" => items.push(PermissionItem {
            id: "interactive_session".into(),
            name: "Interactive Desktop Session (UI Automation)".into(),
            state: PermissionState::NotRequired,
            source: "native-windows".into(),
            hint: Some("No separate OS grant is required. Run rcua in the signed-in user's interactive desktop session (not Session 0). Session access is not checked.".into()),
        }),
        "linux" => {
            let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into());
            let display_found = session_type == "x11"
                && std::env::var_os("DISPLAY").is_some_and(|value| !value.is_empty())
                && xcap::Monitor::all().is_ok_and(|monitors| !monitors.is_empty());
            items.push(linux_display_session(&session_type, display_found));
        }
        _ => {}
    }

    let all_ready = cua_bin.is_some()
        && !items.is_empty()
        && items.iter().all(|i| {
            matches!(
                i.state,
                PermissionState::Granted | PermissionState::NotRequired
            )
        });

    PermissionReport {
        platform: platform.to_string(),
        all_ready,
        screen_locked: detect_screen_locked(),
        cua_driver_available: cua_bin.is_some(),
        cua_driver_version: cua_version,
        agent_browser_available: false,
        agent_browser_version: None,
        web_browser_available: false,
        web_browser_name: None,
        items,
    }
}

fn linux_display_session(session_type: &str, display_found: bool) -> PermissionItem {
    let ready = session_type == "x11" && display_found;
    PermissionItem {
        id: "display_session".into(),
        name: format!("Desktop Session ({session_type})"),
        state: if ready {
            PermissionState::Granted
        } else {
            PermissionState::Unknown
        },
        source: "native-linux".into(),
        hint: (!ready).then(|| "Desktop access could not be verified. Check the graphical session and DISPLAY; Wayland may restrict capture and input.".into()),
    }
}

#[cfg(target_os = "macos")]
fn parse_cua_permissions_json(json: &serde_json::Value, items: &mut Vec<PermissionItem>) {
    // Support both flat objects ({"accessibility": true, "screen_recording": true})
    // and nested status objects from cua-driver.
    let extract_state = |key: &str| -> PermissionState {
        match json.get(key) {
            Some(serde_json::Value::Bool(true)) => PermissionState::Granted,
            Some(serde_json::Value::Bool(false)) => PermissionState::Denied,
            Some(serde_json::Value::String(s)) => match s.to_lowercase().as_str() {
                "granted" | "ok" | "true" => PermissionState::Granted,
                "stale" => PermissionState::Stale,
                "not_required" => PermissionState::NotRequired,
                _ => PermissionState::Denied,
            },
            Some(serde_json::Value::Object(obj)) => {
                if obj.get("stale").and_then(|v| v.as_bool()).unwrap_or(false) {
                    PermissionState::Stale
                } else if obj.get("granted").and_then(|v| v.as_bool()).unwrap_or(false) {
                    PermissionState::Granted
                } else {
                    PermissionState::Denied
                }
            }
            _ => PermissionState::Unknown,
        }
    };

    for (id, label, hint) in [
        (
            "accessibility",
            "Accessibility (无障碍与键鼠操控)",
            "Grant Accessibility in OS settings or run `cua-driver permissions grant`",
        ),
        (
            "screen_recording",
            "Screen Recording (窗口截图与画面预览)",
            "Grant Screen Recording in OS settings or run `cua-driver permissions grant`",
        ),
    ] {
        let state = extract_state(id);
        items.push(PermissionItem {
            id: id.into(),
            name: label.into(),
            state,
            source: "cua-driver".into(),
            hint: if state == PermissionState::Granted {
                None
            } else {
                Some(hint.into())
            },
        });
    }
}

#[cfg(target_os = "macos")]
fn collect_macos_permissions(cua_bin: Option<&Path>, items: &mut Vec<PermissionItem>) {
    let status = cua_bin.and_then(|bin| {
        let output = new_hidden_command(bin)
            .args(["permissions", "status", "--json"])
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        serde_json::from_slice(&output.stdout).ok()
    });
    if let Some(json) = status {
        parse_cua_permissions_json(&json, items);
    } else {
        let ax_ok = macos_ax_is_trusted();
        let sc_ok = macos_screen_capture_preflight();
        items.push(PermissionItem {
            id: "accessibility".into(),
            name: "Accessibility (辅助功能)".into(),
            state: if ax_ok {
                PermissionState::Granted
            } else {
                PermissionState::Denied
            },
            source: "native-macos".into(),
            hint: if ax_ok {
                None
            } else {
                Some("System Settings -> Privacy & Security -> Accessibility: enable rcua / cua-driver".into())
            },
        });
        items.push(PermissionItem {
            id: "screen_recording".into(),
            name: "Screen Recording (屏幕录制)".into(),
            state: if sc_ok {
                PermissionState::Granted
            } else {
                PermissionState::Denied
            },
            source: "native-macos".into(),
            hint: if sc_ok {
                None
            } else {
                Some("System Settings -> Privacy & Security -> Screen & System Audio Recording: enable rcua / cua-driver".into())
            },
        });
    }
}

#[cfg(target_os = "macos")]
fn macos_ax_is_trusted() -> bool {
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
    }
    unsafe { AXIsProcessTrusted() }
}

#[cfg(target_os = "macos")]
fn macos_screen_capture_preflight() -> bool {
    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
    }
    unsafe { CGPreflightScreenCaptureAccess() }
}

pub fn supports_permission_grant(permission_id: &str) -> bool {
    cfg!(target_os = "macos") && matches!(permission_id, "accessibility" | "screen_recording")
}

/// Trigger OS permission prompt or `cua-driver permissions grant`.
pub fn trigger_permission_grant(
    permission_id: &str,
    configured_cua_path: Option<&str>,
) -> Result<String> {
    anyhow::ensure!(
        supports_permission_grant(permission_id),
        "Permission grant for {permission_id} is not supported on {}",
        std::env::consts::OS
    );

    if let Some(bin) = resolve_cua_driver_binary(configured_cua_path) {
        let out = new_hidden_command(bin)
            .args(["permissions", "grant"])
            .stdin(Stdio::null())
            .output()?;
        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        return Ok(combined.trim().to_string());
    }

    let url = match permission_id {
        "screen_recording" => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        _ => "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
    };
    let _ = Command::new("open").arg(url).spawn();
    Ok(format!("Opened macOS System Settings for {permission_id}"))
}

/// Run `cua-driver doctor` when available, or return native diagnostic hints.
pub fn run_cua_doctor(configured_cua_path: Option<&str>) -> String {
    if let Some(bin) = resolve_cua_driver_binary(configured_cua_path) {
        if let Ok(out) = new_hidden_command(bin)
            .arg("doctor")
            .stdin(Stdio::null())
            .output()
        {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            let combined = format!("{stdout}\n{stderr}").trim().to_string();
            if !combined.is_empty() {
                return combined;
            }
        }
    }
    let report = check_permissions(configured_cua_path);
    serde_json::to_string_pretty(&report).unwrap_or_else(|_| "Diagnostics unavailable".into())
}

fn detect_screen_locked() -> bool {
    // Lightweight heuristic; can be upgraded with platform-specific session query.
    false
}

/// RAII keep-awake guard to prevent remote desktop sleep/display-off during active debugging.
pub struct KeepAwakeGuard {
    #[cfg(target_os = "macos")]
    child: Option<Child>,
    #[cfg(not(target_os = "macos"))]
    _unused: (),
}

impl KeepAwakeGuard {
    pub fn start() -> Self {
        #[cfg(target_os = "macos")]
        {
            let pid = std::process::id().to_string();
            let child = Command::new("caffeinate")
                .args(["-di", "-w", &pid])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
            Self { child }
        }
        #[cfg(not(target_os = "macos"))]
        {
            Self { _unused: () }
        }
    }
}

impl Drop for KeepAwakeGuard {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Kill a process and its descendants cleanly across platforms.
pub fn kill_process_tree(pid: u32) {
    #[cfg(windows)]
    {
        let _ = new_hidden_command("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        let _ = Command::new("pkill")
            .args(["-TERM", "-P", &pid.to_string()])
            .status();
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .status();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_only_requires_driver_and_gives_session_guidance() {
        let report = host_permission_report("windows", Some(Path::new("cua-driver.exe")), None);
        assert!(report.all_ready);
        assert_eq!(report.items.len(), 1);
        let session = &report.items[0];
        assert_eq!(session.id, "interactive_session");
        assert_eq!(session.state, PermissionState::NotRequired);
        assert!(session.hint.is_some());

        let missing = host_permission_report("windows", None, None);
        assert!(!missing.all_ready);
        assert!(!missing.cua_driver_available);
        assert_eq!(missing.items[0].id, "cua_driver");
        assert_eq!(missing.items[0].state, PermissionState::Denied);
        assert!(missing.items[0]
            .hint
            .as_deref()
            .unwrap()
            .contains("cua-driver.exe"));
        assert_eq!(missing.items[1].id, "interactive_session");
    }

    #[test]
    fn linux_requires_an_observable_x11_display() {
        for (session, display_found) in [
            ("wayland", true),
            ("tty", false),
            ("unknown", false),
            ("x11", false),
        ] {
            let item = linux_display_session(session, display_found);
            assert_eq!(item.id, "display_session");
            assert_eq!(item.state, PermissionState::Unknown);
            assert!(item.hint.is_some());
        }
        assert_eq!(
            linux_display_session("x11", true).state,
            PermissionState::Granted
        );
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn macos_permissions_cannot_be_granted_on_other_hosts() {
        for id in ["accessibility", "screen_recording"] {
            assert!(!supports_permission_grant(id));
            assert!(trigger_permission_grant(id, None).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn unsupported_permission_ids_never_run_the_driver() {
        for id in [
            "interactive_session",
            "display_session",
            "cua_driver",
            "other",
        ] {
            assert!(
                trigger_permission_grant(id, Some("/usr/bin/true")).is_err(),
                "{id}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_retains_driver_permission_states() {
        assert!(supports_permission_grant("accessibility"));
        assert!(supports_permission_grant("screen_recording"));
        let mut items = Vec::new();
        parse_cua_permissions_json(
            &serde_json::json!({
                "accessibility": true,
                "screen_recording": { "granted": true, "stale": true }
            }),
            &mut items,
        );
        assert_eq!(items[0].id, "accessibility");
        assert_eq!(items[0].state, PermissionState::Granted);
        assert_eq!(items[1].id, "screen_recording");
        assert_eq!(items[1].state, PermissionState::Stale);
    }
}
