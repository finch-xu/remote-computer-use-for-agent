use anyhow::Result;
use rcua_protocol::{
    DisplayInfo, PermissionItem, PermissionReport, PermissionState, ToolchainInfo,
};
use std::ffi::OsStr;
use std::net::UdpSocket;
use std::path::PathBuf;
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

/// Run permission diagnostics powered by `cua-driver` (pure CUA mode).
pub fn check_permissions(configured_cua_path: Option<&str>) -> PermissionReport {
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

    let mut items = Vec::new();
    let mut used_cua = false;

    if let Some(bin) = &cua_bin {
        if let Ok(out) = new_hidden_command(bin)
            .args(["permissions", "status", "--json"])
            .stdin(Stdio::null())
            .output()
        {
            if out.status.success() {
                if let Ok(json) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                    used_cua = true;
                    parse_cua_permissions_json(&json, &mut items);
                }
            }
        }
        if !used_cua {
            collect_native_permissions(&mut items, true);
        }
    } else {
        #[cfg(target_os = "windows")]
        let hint = "cua-driver.exe not found next to rcua.exe or in PATH. Reinstall the full rcua Windows bundle or run `irm https://cua.ai/driver/install.ps1 | iex`, then click Re-check.";
        #[cfg(not(target_os = "windows"))]
        let hint = "cua-driver binary not found next to rcua or in PATH. Install via `/bin/bash -c \"$(curl -fsSL https://cua.ai/driver/install.sh)\"` or set the binary path in Host Permissions.";

        items.push(PermissionItem {
            id: "cua_driver".into(),
            name: "Cua Driver Sidecar (后台无抢鼠标引擎)".into(),
            state: PermissionState::Denied,
            source: "rcua-sidecar".into(),
            hint: Some(hint.into()),
        });
        collect_native_permissions(&mut items, false);
    }

    let all_ready = cua_bin.is_some()
        && items.iter().all(|i| {
            matches!(
                i.state,
                PermissionState::Granted | PermissionState::NotRequired
            )
        });

    PermissionReport {
        platform: std::env::consts::OS.to_string(),
        all_ready,
        screen_locked: detect_screen_locked(),
        cua_driver_available: cua_bin.is_some(),
        cua_driver_version: cua_version,
        items,
    }
}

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

fn collect_native_permissions(items: &mut Vec<PermissionItem>, cua_available: bool) {
    #[cfg(target_os = "macos")]
    {
        let _ = cua_available;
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

    #[cfg(target_os = "windows")]
    {
        items.push(PermissionItem {
            id: "interactive_session".into(),
            name: "Interactive Desktop Session (UI Automation)".into(),
            state: PermissionState::Granted,
            source: if cua_available {
                "cua-driver".into()
            } else {
                "native-windows".into()
            },
            hint: Some("Windows requires no extra TCC grant; ensure rcua runs in your interactive desktop session (not Session 0).".into()),
        });
    }

    #[cfg(target_os = "linux")]
    {
        let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_else(|_| "unknown".into());
        let state = if cua_available || session_type == "x11" {
            PermissionState::Granted
        } else {
            PermissionState::Unknown
        };
        items.push(PermissionItem {
            id: "display_session".into(),
            name: format!("Desktop Session ({session_type})"),
            state,
            source: if cua_available {
                "cua-driver".into()
            } else {
                "native-linux".into()
            },
            hint: None,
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

/// Trigger OS permission prompt or `cua-driver permissions grant`.
pub fn trigger_permission_grant(
    permission_id: &str,
    configured_cua_path: Option<&str>,
) -> Result<String> {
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

    #[cfg(target_os = "macos")]
    {
        let url = match permission_id {
            "screen_recording" => {
                "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
            }
            _ => "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
        };
        let _ = Command::new("open").arg(url).spawn();
        return Ok(format!("Opened macOS System Settings for {permission_id}"));
    }

    #[cfg(not(target_os = "macos"))]
    {
        Ok(format!(
            "No interactive OS permission grant required for {permission_id} on {}",
            std::env::consts::OS
        ))
    }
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
