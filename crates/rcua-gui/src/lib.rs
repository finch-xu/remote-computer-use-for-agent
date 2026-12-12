use anyhow::{anyhow, Result};
use async_trait::async_trait;
use base64::Engine;
use enigo::{Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use image::{imageops::FilterType, DynamicImage, ImageFormat, Rgba, RgbaImage};
use parking_lot::RwLock;
use rcua_platform::{new_hidden_command, resolve_cua_driver_binary};
use rcua_policy::PolicyEngine;
use rcua_process::ProcessManager;
use rcua_protocol::{
    GuiActAndObserveRequest, GuiActAndObserveResult, GuiAction, GuiDriverMode, GuiObserveRequest,
    GuiObserveResult, GuiWaitCondition, GuiWaitRequest, GuiWaitResult, WindowBounds, WindowInfo,
};
use std::collections::VecDeque;
use std::io::Cursor;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

const FLIGHT_RECORDER_MAX_FRAMES: usize = 6;

#[async_trait]
pub trait GuiDriver: Send + Sync {
    fn name(&self) -> &str;
    async fn list_windows(&self, filter_pid: Option<u32>) -> Result<Vec<WindowInfo>>;
    async fn capture_rgba(
        &self,
        window: Option<&WindowInfo>,
    ) -> Result<(RgbaImage, Option<WindowInfo>)>;
    async fn accessibility_tree(&self, window: Option<&WindowInfo>) -> Result<Option<String>>;
    async fn perform_action(
        &self,
        action: &GuiAction,
        window: Option<&WindowInfo>,
    ) -> Result<Option<(i32, i32)>>;
}

/// Native Rust driver powered by `xcap` (window/screen capture) + `enigo` (input injection).
/// Zero external binaries required; works immediately on macOS, Windows, and Linux X11.
#[derive(Default)]
pub struct NativeFallbackDriver;

impl NativeFallbackDriver {
    pub fn new() -> Self {
        Self
    }
}

#[async_trait]
impl GuiDriver for NativeFallbackDriver {
    fn name(&self) -> &str {
        "native-rust (xcap+enigo)"
    }

    async fn list_windows(&self, filter_pid: Option<u32>) -> Result<Vec<WindowInfo>> {
        tokio::task::spawn_blocking(move || native_list_windows(filter_pid)).await?
    }

    async fn capture_rgba(
        &self,
        window: Option<&WindowInfo>,
    ) -> Result<(RgbaImage, Option<WindowInfo>)> {
        let target = window.cloned();
        tokio::task::spawn_blocking(move || native_capture_rgba(target.as_ref())).await?
    }

    async fn accessibility_tree(&self, _window: Option<&WindowInfo>) -> Result<Option<String>> {
        Ok(Some(
            "[native-fallback] Install or bundle `cua-driver` (MIT) to enable full OS Accessibility Tree inspection (AX/UIA/AT-SPI)."
                .into(),
        ))
    }

    async fn perform_action(
        &self,
        action: &GuiAction,
        window: Option<&WindowInfo>,
    ) -> Result<Option<(i32, i32)>> {
        let action = action.clone();
        let target = window.cloned();
        tokio::task::spawn_blocking(move || native_perform_action(&action, target.as_ref()))
            .await?
    }
}

/// Adapter delegating Accessibility Tree, `ClickA11y`, and background desktop actions to
/// `trycua/cua`'s MIT-licensed `cua-driver` binary (managed as a Tauri Sidecar or system binary),
/// while reusing fast window-scoped capture for visual diffing and live monitoring.
pub struct CuaDriverAdapter {
    binary: PathBuf,
    fallback: NativeFallbackDriver,
    policy: Arc<PolicyEngine>,
}

impl CuaDriverAdapter {
    pub fn new(binary: PathBuf, policy: Arc<PolicyEngine>) -> Self {
        Self {
            binary,
            fallback: NativeFallbackDriver::new(),
            policy,
        }
    }

    /// Persist the current policy-derived bounded capability manifest for `cua-driver`.
    pub fn write_capability_manifest(&self) -> Result<PathBuf> {
        let yaml = self.policy.generate_cua_capability_manifest();
        let path = std::env::temp_dir().join("rcua-cua-capability-manifest.yaml");
        std::fs::write(&path, yaml)?;
        Ok(path)
    }
}

#[async_trait]
impl GuiDriver for CuaDriverAdapter {
    fn name(&self) -> &str {
        "cua-driver (MIT sidecar)"
    }

    async fn list_windows(&self, filter_pid: Option<u32>) -> Result<Vec<WindowInfo>> {
        self.fallback.list_windows(filter_pid).await
    }

    async fn capture_rgba(
        &self,
        window: Option<&WindowInfo>,
    ) -> Result<(RgbaImage, Option<WindowInfo>)> {
        self.fallback.capture_rgba(window).await
    }

    async fn accessibility_tree(&self, window: Option<&WindowInfo>) -> Result<Option<String>> {
        let bin = self.binary.clone();
        let target_title = window.map(|w| w.title.clone());
        let output = tokio::task::spawn_blocking(move || {
            let mut cmd = new_hidden_command(&bin);
            cmd.args(["tree", "--json"]).stdin(Stdio::null());
            if let Some(title) = target_title {
                if !title.is_empty() {
                    cmd.args(["--window", &title]);
                }
            }
            cmd.output()
        })
        .await??;

        if output.status.success() {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !text.is_empty() {
                let capped = if text.len() > 12_000 {
                    format!("{}...[truncated]", &text[..12_000])
                } else {
                    text
                };
                return Ok(Some(capped));
            }
        }
        Ok(None)
    }

    async fn perform_action(
        &self,
        action: &GuiAction,
        window: Option<&WindowInfo>,
    ) -> Result<Option<(i32, i32)>> {
        if let GuiAction::ClickA11y { a11y_id } = action {
            let _ = self.write_capability_manifest();
            let bin = self.binary.clone();
            let id = a11y_id.clone();
            let out = tokio::task::spawn_blocking(move || {
                new_hidden_command(&bin)
                    .args(["click", "--id", &id])
                    .stdin(Stdio::null())
                    .output()
            })
            .await??;
            if out.status.success() {
                return Ok(None);
            }
            return Err(anyhow!(
                "cua-driver click --id {} failed: {}",
                a11y_id,
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        self.fallback.perform_action(action, window).await
    }
}

/// High-level GUI orchestrator combining PolicyEngine, ProcessManager, Flight Recorder,
/// and pluggable GuiDriver.
#[derive(Clone)]
pub struct GuiEngine {
    policy: Arc<PolicyEngine>,
    processes: ProcessManager,
    driver: Arc<dyn GuiDriver>,
    flight_frames: Arc<RwLock<VecDeque<RgbaImage>>>,
}

impl GuiEngine {
    pub fn new(
        policy: Arc<PolicyEngine>,
        processes: ProcessManager,
        mode: GuiDriverMode,
        configured_cua_path: Option<&str>,
    ) -> Self {
        let cua_bin = resolve_cua_driver_binary(configured_cua_path);
        let driver: Arc<dyn GuiDriver> = match mode {
            GuiDriverMode::NativeFallback => Arc::new(NativeFallbackDriver::new()),
            GuiDriverMode::CuaSidecar | GuiDriverMode::Auto => {
                if let Some(bin) = cua_bin {
                    Arc::new(CuaDriverAdapter::new(bin, Arc::clone(&policy)))
                } else {
                    Arc::new(NativeFallbackDriver::new())
                }
            }
        };
        Self {
            policy,
            processes,
            driver,
            flight_frames: Arc::new(RwLock::new(VecDeque::with_capacity(
                FLIGHT_RECORDER_MAX_FRAMES,
            ))),
        }
    }

    fn record_flight_frame(&self, img: &RgbaImage) {
        let thumb = DynamicImage::ImageRgba8(img.clone())
            .resize(480, 300, FilterType::Triangle)
            .to_rgba8();
        let mut ring = self.flight_frames.write();
        if ring.len() >= FLIGHT_RECORDER_MAX_FRAMES {
            ring.pop_front();
        }
        ring.push_back(thumb);
    }

    /// Stitch recent flight-recorder keyframes into a compact contact-sheet JPEG filmstrip.
    pub fn build_flight_record_filmstrip(&self) -> (usize, Option<String>, Option<String>) {
        let frames: Vec<RgbaImage> = self.flight_frames.read().iter().cloned().collect();
        let count = frames.len();
        if count == 0 {
            return (0, None, None);
        }

        let cols = count.min(3) as u32;
        let rows = ((count as u32) + cols - 1) / cols;
        let cell_w = frames.iter().map(|f| f.width()).max().unwrap_or(480);
        let cell_h = frames.iter().map(|f| f.height()).max().unwrap_or(300);
        let pad = 6u32;
        let canvas_w = cols * cell_w + (cols + 1) * pad;
        let canvas_h = rows * cell_h + (rows + 1) * pad;

        let mut sheet = RgbaImage::from_pixel(canvas_w, canvas_h, Rgba([24, 24, 27, 255]));
        for (idx, frame) in frames.iter().enumerate() {
            let c = (idx as u32) % cols;
            let r = (idx as u32) / cols;
            let ox = pad + c * (cell_w + pad);
            let oy = pad + r * (cell_h + pad);
            image::imageops::overlay(&mut sheet, frame, ox as i64, oy as i64);
        }

        match encode_compact_image(&sheet, 1440) {
            Ok((mime, b64)) => (count, Some(mime), Some(b64)),
            Err(_) => (count, None, None),
        }
    }

    pub async fn wait_for(&self, req: GuiWaitRequest) -> Result<GuiWaitResult> {
        self.policy.ensure_active()?;
        let started = Instant::now();
        let deadline = started + Duration::from_millis(req.timeout_ms.clamp(200, 30_000));
        let mut prev_img: Option<RgbaImage> = None;
        let mut stable_streak = 0u8;

        while Instant::now() < deadline {
            self.policy.ensure_active()?;
            match req.condition {
                GuiWaitCondition::WindowReady => {
                    let win = self
                        .resolve_target_window(req.app_id.as_deref(), req.window_id.as_deref())
                        .await?;
                    if let Some(w) = win {
                        return Ok(GuiWaitResult {
                            satisfied: true,
                            elapsed_ms: started.elapsed().as_millis() as u64,
                            detail: format!("Window '{}' (id={}) is ready", w.title, w.window_id),
                            window: Some(w),
                        });
                    }
                }
                GuiWaitCondition::VisualStable => {
                    let win = self
                        .resolve_target_window(req.app_id.as_deref(), req.window_id.as_deref())
                        .await?;
                    if let Ok((img, resolved)) = self.driver.capture_rgba(win.as_ref()).await {
                        if let Some(prev) = &prev_img {
                            if compute_visual_diff_ratio(prev, &img) < 0.001 {
                                stable_streak += 1;
                                if stable_streak >= 2 {
                                    self.record_flight_frame(&img);
                                    return Ok(GuiWaitResult {
                                        satisfied: true,
                                        elapsed_ms: started.elapsed().as_millis() as u64,
                                        detail: "UI visual state stabilized".into(),
                                        window: resolved.or(win),
                                    });
                                }
                            } else {
                                stable_streak = 0;
                            }
                        }
                        prev_img = Some(img);
                    }
                }
                GuiWaitCondition::TextPresent => {
                    let needle = req.text.as_deref().unwrap_or("").to_lowercase();
                    let win = self
                        .resolve_target_window(req.app_id.as_deref(), req.window_id.as_deref())
                        .await?;
                    if let Ok(Some(tree)) = self.driver.accessibility_tree(win.as_ref()).await {
                        if !needle.is_empty() && tree.to_lowercase().contains(&needle) {
                            return Ok(GuiWaitResult {
                                satisfied: true,
                                elapsed_ms: started.elapsed().as_millis() as u64,
                                detail: format!("Found text '{needle}' in accessibility tree"),
                                window: win,
                            });
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        Ok(GuiWaitResult {
            satisfied: false,
            elapsed_ms: started.elapsed().as_millis() as u64,
            detail: format!("Timed out waiting for {:?}", req.condition),
            window: None,
        })
    }

    pub fn driver_name(&self) -> &str {
        self.driver.name()
    }

    pub async fn list_windows(&self, app_id: Option<&str>) -> Result<Vec<WindowInfo>> {
        self.policy.ensure_active()?;
        let filter_pid = app_id
            .and_then(|id| self.processes.get_process(id))
            .map(|p| p.pid);
        self.driver.list_windows(filter_pid).await
    }

    pub async fn observe(&self, req: GuiObserveRequest) -> Result<GuiObserveResult> {
        self.policy.ensure_active()?;
        let target_window = self
            .resolve_target_window(req.app_id.as_deref(), req.window_id.as_deref())
            .await?;

        let (screenshot_mime, screenshot_b64, resolved_win) = if req.include_screenshot {
            match self.driver.capture_rgba(target_window.as_ref()).await {
                Ok((mut img, win)) => {
                    self.record_flight_frame(&img);
                    if req.coordinate_grid {
                        draw_coordinate_grid(&mut img, win.as_ref().map(|w| w.bounds.scale_factor).unwrap_or(1.0));
                    }
                    let (mime, b64) = encode_compact_image(&img, req.max_width)?;
                    (Some(mime), Some(b64), win.or(target_window))
                }
                Err(err) => {
                    tracing::warn!("capture failed: {err}");
                    (None, None, target_window)
                }
            }
        } else {
            (None, None, target_window)
        };

        let a11y_tree_compact = if req.include_a11y {
            self.driver
                .accessibility_tree(resolved_win.as_ref())
                .await
                .unwrap_or(None)
        } else {
            None
        };

        let (app_alive, logs_delta, panic_summary) = match req.app_id.as_deref() {
            Some(id) => self.processes.take_observe_logs_delta(id),
            None => (None, Vec::new(), None),
        };

        Ok(GuiObserveResult {
            driver: self.driver.name().to_string(),
            app_alive,
            window: resolved_win,
            screenshot_mime,
            screenshot_b64,
            a11y_tree_compact,
            logs_delta,
            panic_summary,
        })
    }

    /// Execute one or more GUI actions, wait for visual settling, compute visual diff ratio,
    /// and return a single unified telemetry bundle (screenshot + a11y + delta logs + panic status).
    pub async fn act_and_observe(
        &self,
        req: GuiActAndObserveRequest,
    ) -> Result<GuiActAndObserveResult> {
        self.policy.ensure_active()?;
        let target_window = self
            .resolve_target_window(req.app_id.as_deref(), req.window_id.as_deref())
            .await?;

        self.policy
            .validate_gui_window_scope(target_window.as_ref())?;

        // 1. Capture pre-action baseline for visual diffing
        let before_img = self
            .driver
            .capture_rgba(target_window.as_ref())
            .await
            .ok()
            .map(|(img, _)| img);

        // 2. Execute action batch
        let mut last_highlight: Option<(i32, i32)> = None;
        for action in &req.actions {
            self.policy.ensure_active()?;
            if let GuiAction::WaitMs { ms } = action {
                tokio::time::sleep(Duration::from_millis((*ms).min(10_000))).await;
                continue;
            }
            if let Some(pt) = self
                .driver
                .perform_action(action, target_window.as_ref())
                .await?
            {
                last_highlight = Some(pt);
            }
            tokio::time::sleep(Duration::from_millis(60)).await;
        }

        self.policy.record_audit(
            "gui_act",
            &format!("Executed {} GUI action(s)", req.actions.len()),
            true,
            target_window.as_ref().map(|w| w.title.clone()),
            last_highlight,
        );

        // 3. Visual settling detection
        let settle_deadline =
            Instant::now() + Duration::from_millis(req.settle_timeout_ms.clamp(100, 5000));
        let mut prev_img: Option<RgbaImage> = None;
        let mut final_img: Option<RgbaImage> = None;
        let mut final_win = target_window.clone();

        tokio::time::sleep(Duration::from_millis(120)).await;
        while Instant::now() < settle_deadline {
            if let Ok((img, win)) = self.driver.capture_rgba(target_window.as_ref()).await {
                if let Some(prev) = &prev_img {
                    if compute_visual_diff_ratio(prev, &img) < 0.001 {
                        final_img = Some(img);
                        if win.is_some() {
                            final_win = win;
                        }
                        break;
                    }
                }
                prev_img = Some(img.clone());
                final_img = Some(img);
                if win.is_some() {
                    final_win = win;
                }
            }
            tokio::time::sleep(Duration::from_millis(180)).await;
        }

        let visual_diff_ratio = match (&before_img, &final_img) {
            (Some(a), Some(b)) => compute_visual_diff_ratio(a, b),
            _ => 0.0,
        };
        let ui_changed = visual_diff_ratio > 0.002;

        let (screenshot_mime, screenshot_b64) = if req.include_screenshot {
            if let Some(mut img) = final_img {
                self.record_flight_frame(&img);
                if req.coordinate_grid {
                    draw_coordinate_grid(
                        &mut img,
                        final_win
                            .as_ref()
                            .map(|w| w.bounds.scale_factor)
                            .unwrap_or(1.0),
                    );
                }
                let (mime, b64) = encode_compact_image(&img, 1280)?;
                (Some(mime), Some(b64))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };

        let a11y_tree_compact = if req.include_a11y {
            self.driver
                .accessibility_tree(final_win.as_ref())
                .await
                .unwrap_or(None)
        } else {
            None
        };

        let (app_alive, logs_delta, panic_summary) = match req.app_id.as_deref() {
            Some(id) => self.processes.take_observe_logs_delta(id),
            None => (None, Vec::new(), None),
        };

        Ok(GuiActAndObserveResult {
            driver: self.driver.name().to_string(),
            actions_executed: req.actions.len(),
            app_alive,
            ui_changed,
            visual_diff_ratio,
            window: final_win,
            screenshot_mime,
            screenshot_b64,
            a11y_tree_compact,
            logs_delta,
            panic_summary,
        })
    }

    /// Capture a lightweight JPEG preview frame for the LAN Web Console Live Monitor.
    pub async fn capture_monitor_preview(&self) -> Result<(String, String, u32, u32)> {
        let (img, _) = self.driver.capture_rgba(None).await?;
        self.record_flight_frame(&img);
        let (mime, b64, w, h) = encode_jpeg_preview(&img, 960)?;
        Ok((mime, b64, w, h))
    }

    async fn resolve_target_window(
        &self,
        app_id: Option<&str>,
        window_id: Option<&str>,
    ) -> Result<Option<WindowInfo>> {
        if app_id.is_none() && window_id.is_none() {
            return Ok(None);
        }
        let pid = app_id
            .and_then(|id| self.processes.get_process(id))
            .map(|p| p.pid);
        let windows = self.driver.list_windows(pid).await.unwrap_or_default();
        if let Some(wid) = window_id {
            if let Some(found) = windows.iter().find(|w| w.window_id == wid) {
                return Ok(Some(found.clone()));
            }
        }
        Ok(windows.into_iter().find(|w| !w.is_minimized))
    }
}

fn native_list_windows(filter_pid: Option<u32>) -> Result<Vec<WindowInfo>> {
    let raw = xcap::Window::all().map_err(|e| anyhow!("xcap list windows failed: {e}"))?;
    let mut out = Vec::new();
    for w in raw {
        let pid = w.pid().unwrap_or(0);
        if let Some(target_pid) = filter_pid {
            if pid != target_pid {
                continue;
            }
        }
        let width = w.width().unwrap_or(0);
        let height = w.height().unwrap_or(0);
        if width < 20 || height < 20 {
            continue;
        }
        let scale_factor = w
            .current_monitor()
            .ok()
            .and_then(|m| m.scale_factor().ok())
            .unwrap_or(1.0);
        out.push(WindowInfo {
            window_id: w.id().map(|id| id.to_string()).unwrap_or_default(),
            pid,
            app_name: w.app_name().unwrap_or_default(),
            title: w.title().unwrap_or_default(),
            bounds: WindowBounds {
                x: w.x().unwrap_or(0),
                y: w.y().unwrap_or(0),
                width,
                height,
                scale_factor,
            },
            is_focused: w.is_focused().unwrap_or(false),
            is_minimized: w.is_minimized().unwrap_or(false),
        });
    }
    Ok(out)
}

fn native_capture_rgba(target: Option<&WindowInfo>) -> Result<(RgbaImage, Option<WindowInfo>)> {
    if let Some(t) = target {
        let raw = xcap::Window::all().map_err(|e| anyhow!("xcap windows failed: {e}"))?;
        if let Some(win) = raw
            .into_iter()
            .find(|w| w.id().map(|id| id.to_string()).unwrap_or_default() == t.window_id)
        {
            let img = win
                .capture_image()
                .map_err(|e| anyhow!("window capture failed: {e}"))?;
            return Ok((img, Some(t.clone())));
        }
    }

    let monitors = xcap::Monitor::all().map_err(|e| anyhow!("xcap monitors failed: {e}"))?;
    let primary = monitors
        .into_iter()
        .find(|m| m.is_primary().unwrap_or(false))
        .ok_or_else(|| anyhow!("no active monitor found"))?;
    let img = primary
        .capture_image()
        .map_err(|e| anyhow!("monitor capture failed: {e}"))?;
    Ok((img, None))
}

fn native_perform_action(
    action: &GuiAction,
    window: Option<&WindowInfo>,
) -> Result<Option<(i32, i32)>> {
    let mut enigo =
        Enigo::new(&Settings::default()).map_err(|e| anyhow!("enigo init failed: {e}"))?;
    let (ox, oy) = window.map(|w| (w.bounds.x, w.bounds.y)).unwrap_or((0, 0));

    match action {
        GuiAction::Click {
            x,
            y,
            button,
            double,
        } => {
            let sx = ox + *x;
            let sy = oy + *y;
            let btn = match button.to_lowercase().as_str() {
                "right" => Button::Right,
                "middle" => Button::Middle,
                _ => Button::Left,
            };
            enigo
                .move_mouse(sx, sy, Coordinate::Abs)
                .map_err(|e| anyhow!("move_mouse failed: {e}"))?;
            enigo
                .button(btn, Direction::Click)
                .map_err(|e| anyhow!("click failed: {e}"))?;
            if *double {
                std::thread::sleep(Duration::from_millis(60));
                enigo
                    .button(btn, Direction::Click)
                    .map_err(|e| anyhow!("double click failed: {e}"))?;
            }
            Ok(Some((sx, sy)))
        }
        GuiAction::ClickA11y { a11y_id } => Err(anyhow!(
            "ClickA11y('{a11y_id}') requires `cua-driver` sidecar; use coordinate click or install cua-driver"
        )),
        GuiAction::Move { x, y } => {
            let sx = ox + *x;
            let sy = oy + *y;
            enigo
                .move_mouse(sx, sy, Coordinate::Abs)
                .map_err(|e| anyhow!("move_mouse failed: {e}"))?;
            Ok(Some((sx, sy)))
        }
        GuiAction::Drag {
            from_x,
            from_y,
            to_x,
            to_y,
        } => {
            let sx1 = ox + *from_x;
            let sy1 = oy + *from_y;
            let sx2 = ox + *to_x;
            let sy2 = oy + *to_y;
            enigo
                .move_mouse(sx1, sy1, Coordinate::Abs)
                .map_err(|e| anyhow!("drag start failed: {e}"))?;
            enigo
                .button(Button::Left, Direction::Press)
                .map_err(|e| anyhow!("drag press failed: {e}"))?;
            std::thread::sleep(Duration::from_millis(40));
            enigo
                .move_mouse(sx2, sy2, Coordinate::Abs)
                .map_err(|e| anyhow!("drag move failed: {e}"))?;
            std::thread::sleep(Duration::from_millis(40));
            enigo
                .button(Button::Left, Direction::Release)
                .map_err(|e| anyhow!("drag release failed: {e}"))?;
            Ok(Some((sx2, sy2)))
        }
        GuiAction::TypeText { text } => {
            enigo
                .text(text)
                .map_err(|e| anyhow!("type_text failed: {e}"))?;
            Ok(None)
        }
        GuiAction::Hotkey { keys } => {
            let parsed: Vec<Key> = keys.iter().filter_map(|k| parse_key(k)).collect();
            if parsed.is_empty() {
                return Err(anyhow!("no valid keys in hotkey: {keys:?}"));
            }
            for k in &parsed[..parsed.len() - 1] {
                enigo
                    .key(*k, Direction::Press)
                    .map_err(|e| anyhow!("hotkey press failed: {e}"))?;
            }
            enigo
                .key(*parsed.last().unwrap(), Direction::Click)
                .map_err(|e| anyhow!("hotkey tap failed: {e}"))?;
            for k in parsed[..parsed.len() - 1].iter().rev() {
                let _ = enigo.key(*k, Direction::Release);
            }
            Ok(None)
        }
        GuiAction::Scroll {
            x,
            y,
            delta_x,
            delta_y,
        } => {
            let sx = ox + *x;
            let sy = oy + *y;
            enigo
                .move_mouse(sx, sy, Coordinate::Abs)
                .map_err(|e| anyhow!("scroll move failed: {e}"))?;
            if *delta_y != 0 {
                enigo
                    .scroll(*delta_y, enigo::Axis::Vertical)
                    .map_err(|e| anyhow!("scroll vertical failed: {e}"))?;
            }
            if *delta_x != 0 {
                enigo
                    .scroll(*delta_x, enigo::Axis::Horizontal)
                    .map_err(|e| anyhow!("scroll horizontal failed: {e}"))?;
            }
            Ok(Some((sx, sy)))
        }
        GuiAction::WaitMs { .. } => Ok(None),
    }
}

fn parse_key(raw: &str) -> Option<Key> {
    match raw.to_lowercase().as_str() {
        "cmd" | "meta" | "super" | "win" | "command" => Some(Key::Meta),
        "ctrl" | "control" => Some(Key::Control),
        "alt" | "option" => Some(Key::Alt),
        "shift" => Some(Key::Shift),
        "enter" | "return" => Some(Key::Return),
        "tab" => Some(Key::Tab),
        "esc" | "escape" => Some(Key::Escape),
        "space" => Some(Key::Space),
        "backspace" => Some(Key::Backspace),
        "delete" | "del" => Some(Key::Delete),
        "up" => Some(Key::UpArrow),
        "down" => Some(Key::DownArrow),
        "left" => Some(Key::LeftArrow),
        "right" => Some(Key::RightArrow),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "pageup" => Some(Key::PageUp),
        "pagedown" => Some(Key::PageDown),
        s if s.chars().count() == 1 => s.chars().next().map(Key::Unicode),
        _ => None,
    }
}

/// Fast sampled pixel diff ratio (0.0 .. 1.0) between two RGBA screenshots.
pub fn compute_visual_diff_ratio(a: &RgbaImage, b: &RgbaImage) -> f32 {
    if a.dimensions() != b.dimensions() {
        return 1.0;
    }
    let (w, h) = a.dimensions();
    if w == 0 || h == 0 {
        return 0.0;
    }
    let step = 4usize;
    let mut changed = 0usize;
    let mut sampled = 0usize;
    for y in (0..h as usize).step_by(step) {
        for x in (0..w as usize).step_by(step) {
            let pa = a.get_pixel(x as u32, y as u32).0;
            let pb = b.get_pixel(x as u32, y as u32).0;
            let diff = (pa[0] as i32 - pb[0] as i32).abs()
                + (pa[1] as i32 - pb[1] as i32).abs()
                + (pa[2] as i32 - pb[2] as i32).abs();
            if diff > 24 {
                changed += 1;
            }
            sampled += 1;
        }
    }
    if sampled == 0 {
        0.0
    } else {
        changed as f32 / sampled as f32
    }
}

/// Overlay a subtle 100px logical grid to help VLM agents click custom-rendered GPUI/Go GUIs accurately.
fn draw_coordinate_grid(img: &mut RgbaImage, scale_factor: f32) {
    let (w, h) = img.dimensions();
    let step = (100.0 * scale_factor.max(1.0)) as u32;
    if step == 0 {
        return;
    }
    let grid_color = Rgba([255, 64, 64, 140]);
    for x in (step..w).step_by(step as usize) {
        for y in (0..h).step_by(2) {
            blend_pixel(img, x, y, grid_color);
        }
    }
    for y in (step..h).step_by(step as usize) {
        for x in (0..w).step_by(2) {
            blend_pixel(img, x, y, grid_color);
        }
    }
}

fn blend_pixel(img: &mut RgbaImage, x: u32, y: u32, overlay: Rgba<u8>) {
    let p = img.get_pixel_mut(x, y);
    let a = overlay.0[3] as f32 / 255.0;
    for c in 0..3 {
        p.0[c] = ((p.0[c] as f32 * (1.0 - a)) + (overlay.0[c] as f32 * a)) as u8;
    }
}

fn encode_compact_image(img: &RgbaImage, max_width: u32) -> Result<(String, String)> {
    let dyn_img = DynamicImage::ImageRgba8(img.clone());
    let resized = if img.width() > max_width && max_width > 0 {
        dyn_img.resize(max_width, u32::MAX, FilterType::Triangle)
    } else {
        dyn_img
    };
    let mut buf = Cursor::new(Vec::new());
    resized
        .to_rgb8()
        .write_to(&mut buf, ImageFormat::Jpeg)
        .map_err(|e| anyhow!("jpeg encode failed: {e}"))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(buf.into_inner());
    Ok(("image/jpeg".to_string(), b64))
}

fn encode_jpeg_preview(img: &RgbaImage, max_width: u32) -> Result<(String, String, u32, u32)> {
    let dyn_img = DynamicImage::ImageRgba8(img.clone());
    let resized = if img.width() > max_width && max_width > 0 {
        dyn_img.resize(max_width, u32::MAX, FilterType::Triangle)
    } else {
        dyn_img
    };
    let w = resized.width();
    let h = resized.height();
    let mut buf = Cursor::new(Vec::new());
    resized
        .to_rgb8()
        .write_to(&mut buf, ImageFormat::Jpeg)
        .map_err(|e| anyhow!("jpeg preview encode failed: {e}"))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(buf.into_inner());
    Ok(("image/jpeg".to_string(), b64, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_diff_detects_changes_accurately() {
        let a = RgbaImage::from_pixel(100, 100, Rgba([20, 20, 20, 255]));
        let mut b = a.clone();
        assert_eq!(compute_visual_diff_ratio(&a, &b), 0.0);

        for y in 0..50 {
            for x in 0..100 {
                b.put_pixel(x, y, Rgba([240, 240, 240, 255]));
            }
        }
        let ratio = compute_visual_diff_ratio(&a, &b);
        assert!(ratio > 0.45 && ratio < 0.55);
    }
}
