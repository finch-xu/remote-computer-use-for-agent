mod updates;
use rcua_protocol::RuntimeControlState;
use rcua_server::{config::load_or_init_config, start_server, AppState};
use serde::{Deserialize, Serialize};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

const TRAY_ID: &str = "rcua-tray";

#[derive(Serialize)]
struct LocalBootstrap {
    base_url: String,
    token: String,
    language: String,
}

#[derive(Deserialize)]
struct TrayLocalePayload {
    window_title: String,
    tooltip: String,
    open_window: String,
    pause_resume: String,
    kill_switch: String,
    quit: String,
    monitor: String,
    logs: String,
    settings: String,
    status: String,
    startup: String,
}

struct DesktopRuntime {
    app_state: AppState,
    bound_port: u16,
    prefs: std::sync::Mutex<Preferences>,
}

#[tauri::command]
fn get_local_bootstrap(rt: State<'_, DesktopRuntime>) -> LocalBootstrap {
    let cfg = rt.app_state.config.read();
    LocalBootstrap {
        base_url: format!("http://127.0.0.1:{}", rt.bound_port),
        token: cfg.auth_token.clone(),
        language: cfg.language.clone(),
    }
}

/// Sync native Tauri 2 System Tray menu labels, tooltip, and window title with the active i18next locale.
#[tauri::command]
fn sync_tray_locale(app: AppHandle, labels: TrayLocalePayload) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.set_title(&labels.window_title);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let menu = build_tray_menu(
            &app,
            &labels.open_window,
            &labels.pause_resume,
            &labels.kill_switch,
            &labels.quit,
            [
                &labels.monitor,
                &labels.logs,
                &labels.settings,
                &labels.status,
                &labels.startup,
            ],
        )
        .map_err(|e| e.to_string())?;
        tray.set_menu(Some(menu)).map_err(|e| e.to_string())?;
        let _ = tray.set_tooltip(Some(format!("{} · {}", labels.tooltip, labels.status)));
        if let Some(icon) = app.default_window_icon() {
            let color = match app
                .state::<DesktopRuntime>()
                .app_state
                .policy
                .control_state()
            {
                RuntimeControlState::Running => [22, 185, 120, 255],
                RuntimeControlState::Paused => [245, 165, 36, 255],
                RuntimeControlState::Killed => [231, 55, 65, 255],
            };
            let (w, h) = (icon.width(), icon.height());
            let mut rgba = icon.rgba().to_vec();
            let radius = w.min(h) / 6;
            for y in 0..2 * radius {
                for x in 0..2 * radius {
                    if x.abs_diff(radius).pow(2) + y.abs_diff(radius).pow(2) <= radius.pow(2) {
                        let offset = (((h - 1 - y) * w + w - 1 - x) * 4) as usize;
                        rgba[offset..offset + 4].copy_from_slice(&color);
                    }
                }
            }
            let _ = tray.set_icon(Some(tauri::image::Image::new_owned(rgba, w, h)));
        }
    }
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
struct Preferences {
    autostart: bool,
    hidden: bool,
    accept: bool,
    tray: bool,
}
fn show(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

#[tauri::command]
fn desktop_preferences(
    app: AppHandle,
    rt: State<'_, DesktopRuntime>,
    next: Option<Preferences>,
) -> Result<Preferences, String> {
    let mut prefs = rt.prefs.lock().map_err(|e| e.to_string())?;
    let manager = app.autolaunch();
    let enabled = manager.is_enabled().map_err(|e| e.to_string())?;
    prefs.autostart = enabled;
    if let Some(next) = next {
        let path = rt.app_state.config_path.with_extension("desktop.json");
        let save = |value: &Preferences| {
            std::fs::write(&path, serde_json::to_vec_pretty(value).unwrap())
                .map_err(|e| e.to_string())
        };
        save(&next)?;
        if enabled != next.autostart {
            if let Err(err) = if next.autostart {
                manager.enable()
            } else {
                manager.disable()
            } {
                save(&prefs)?;
                return Err(err.to_string());
            }
        }
        *prefs = next;
    }
    Ok(prefs.clone())
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|arg| arg == "--autostart") {
                show(app)
            }
        }))
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .arg("--autostart")
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |_app, shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        tracing::warn!("Global emergency kill shortcut triggered: {shortcut:?}");
                        _app.state::<DesktopRuntime>()
                            .app_state
                            .set_control_state(RuntimeControlState::Killed);
                    }
                })
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            desktop_preferences,
            updates::check_update,
            updates::install_update,
            updates::open_releases,
            get_local_bootstrap,
            sync_tray_locale
        ])
        .setup(|app| {
            let (cfg, path) = load_or_init_config(None)?;
            let auto = std::env::args().any(|arg| arg == "--autostart");
            let prefs: Preferences = std::fs::read(path.with_extension("desktop.json"))
                .ok()
                .and_then(|data| serde_json::from_slice(&data).ok())
                .unwrap_or(Preferences {
                    autostart: false,
                    hidden: true,
                    accept: false,
                    tray: cfg.minimize_to_tray,
                });
            let hidden = auto && prefs.hidden;
            let app_state = AppState::from_config(cfg, path);
            if auto && !prefs.accept {
                app_state.set_control_state(RuntimeControlState::Paused);
            }
            let (addr, _server) = tauri::async_runtime::block_on(start_server(app_state.clone()))?;
            app.manage(DesktopRuntime {
                app_state,
                bound_port: addr.port(),
                prefs: std::sync::Mutex::new(prefs),
            });
            setup_tray(app)?;
            if !hidden {
                show(app.handle());
            }
            let kill_shortcut = Shortcut::new(
                Some(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SHIFT),
                Code::Escape,
            );
            if let Err(err) = app.global_shortcut().register(kill_shortcut) {
                tracing::warn!("Could not register global kill shortcut: {err}");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let minimize = window
                    .app_handle()
                    .state::<DesktopRuntime>()
                    .prefs
                    .lock()
                    .map(|p| p.tray)
                    .unwrap_or(true);
                if minimize {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .run(tauri::generate_context!())
        .expect("error while running rcua desktop app");
}

fn build_tray_menu(
    app: &AppHandle,
    open_label: &str,
    pause_label: &str,
    kill_label: &str,
    quit_label: &str,
    [monitor, logs, settings, status, startup]: [&str; 5],
) -> tauri::Result<Menu<tauri::Wry>> {
    let open_item = MenuItem::with_id(app, "open", open_label, true, None::<&str>)?;
    let pause_item = MenuItem::with_id(app, "pause", pause_label, true, None::<&str>)?;
    let kill_item = MenuItem::with_id(app, "kill", kill_label, true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", quit_label, true, None::<&str>)?;
    let status = MenuItem::with_id(app, "status", status, false, None::<&str>)?;
    let monitor = MenuItem::with_id(app, "monitor", monitor, true, None::<&str>)?;
    let logs = MenuItem::with_id(app, "logs", logs, true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", settings, true, None::<&str>)?;
    let startup = tauri::menu::CheckMenuItem::with_id(
        app,
        "startup",
        startup,
        true,
        app.autolaunch().is_enabled().unwrap_or(false),
        None::<&str>,
    )?;
    Menu::with_items(
        app,
        &[
            &status,
            &open_item,
            &monitor,
            &logs,
            &pause_item,
            &kill_item,
            &startup,
            &settings,
            &quit_item,
        ],
    )
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    // Default language is English ("en"); frontend dynamically syncs zh-CN when switched.
    let menu = build_tray_menu(
        app.handle(),
        "Open Settings Window",
        "Pause / Resume Agent",
        "Emergency Kill Switch",
        "Quit rcua",
        ["Monitor", "Requests", "Settings", "rcua", "Launch at login"],
    )?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("rcua — Remote Computer Use for Agent")
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show(app),
            tab @ ("monitor" | "logs" | "settings") => {
                show(app);
                let _ = app.emit("navigate", tab);
            }
            "startup" => {
                let rt = app.state::<DesktopRuntime>();
                let result =
                    desktop_preferences(app.clone(), rt.clone(), None).and_then(|mut prefs| {
                        prefs.autostart = !prefs.autostart;
                        desktop_preferences(app.clone(), rt, Some(prefs))
                    });
                if let Err(e) = result {
                    tracing::warn!("Autostart: {e}");
                    show(app);
                    let _ = app.emit("navigate", "settings");
                }
                let _ = app.emit("startup-changed", ());
            }
            "pause" => {
                let rt = app.state::<DesktopRuntime>();
                let next = match rt.app_state.policy.control_state() {
                    RuntimeControlState::Running => RuntimeControlState::Paused,
                    _ => RuntimeControlState::Running,
                };
                rt.app_state.set_control_state(next);
            }
            "kill" => {
                let rt = app.state::<DesktopRuntime>();
                rt.app_state.set_control_state(RuntimeControlState::Killed);
            }
            "quit" => {
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;
    Ok(())
}
