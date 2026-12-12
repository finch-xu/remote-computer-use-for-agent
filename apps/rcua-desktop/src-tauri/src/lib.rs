use rcua_protocol::RuntimeControlState;
use rcua_server::{config::load_or_init_config, start_server, AppState};
use serde::{Deserialize, Serialize};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, State, WindowEvent};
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
}

struct DesktopRuntime {
    app_state: AppState,
    bound_port: u16,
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
        )
        .map_err(|e| e.to_string())?;
        tray.set_menu(Some(menu)).map_err(|e| e.to_string())?;
        let _ = tray.set_tooltip(Some(labels.tooltip));
    }
    Ok(())
}

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info".into()),
        )
        .init();

    let (cfg, cfg_path) = load_or_init_config(None).expect("failed to load rcua config");
    let app_state = AppState::from_config(cfg, cfg_path);
    let server_state = app_state.clone();

    let (bound_addr, _server_handle) = tauri::async_runtime::block_on(async move {
        start_server(server_state)
            .await
            .expect("failed to bind rcua HTTP/MCP server")
    });
    tracing::info!("rcua embedded server listening on http://{bound_addr}");

    let runtime = DesktopRuntime {
        app_state: app_state.clone(),
        bound_port: bound_addr.port(),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |_app, shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        tracing::warn!("Global emergency kill shortcut triggered: {shortcut:?}");
                        app_state.set_control_state(RuntimeControlState::Killed);
                    }
                })
                .build(),
        )
        .manage(runtime)
        .invoke_handler(tauri::generate_handler![
            get_local_bootstrap,
            sync_tray_locale
        ])
        .setup(|app| {
            setup_tray(app)?;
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
                    .app_state
                    .config
                    .read()
                    .minimize_to_tray;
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
) -> tauri::Result<Menu<tauri::Wry>> {
    let open_item = MenuItem::with_id(app, "open", open_label, true, None::<&str>)?;
    let pause_item = MenuItem::with_id(app, "pause", pause_label, true, None::<&str>)?;
    let kill_item = MenuItem::with_id(app, "kill", kill_label, true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", quit_label, true, None::<&str>)?;
    Menu::with_items(app, &[&open_item, &pause_item, &kill_item, &quit_item])
}

fn setup_tray(app: &tauri::App) -> tauri::Result<()> {
    // Default language is English ("en"); frontend dynamically syncs zh-CN when switched.
    let menu = build_tray_menu(
        app.handle(),
        "Open Settings Window",
        "Pause / Resume Agent",
        "Emergency Kill Switch",
        "Quit rcua",
    )?;

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip("rcua — Remote Computer Use for Agent")
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => {
                if let Some(win) = app.get_webview_window("main") {
                    let _ = win.show();
                    let _ = win.set_focus();
                }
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
