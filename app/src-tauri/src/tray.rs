//! Menu bar (macOS) / system tray (Windows, Linux) icon, launch at login, and
//! keeping the app running when its window is closed.
//!
//! The tray menu shows what's running and can start or stop it. Starting is
//! handed to the window (the `tray-start` event), because the frontend owns
//! the settings, their validation and the Pro checks.

use auto_launch::{AutoLaunch, AutoLaunchBuilder};
use automau5::{Action, Event, JobConfig};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Emitter, Manager};

/// Asks the window to start a job with its current settings.
const TRAY_START_EVENT: &str = "tray-start";
/// Passed to the app when the OS starts it at login (where it can pass
/// arguments: not with SMAppService on macOS 13+, see [`launched_at_login`]).
const AUTOSTART_ARG: &str = "--autostart";
const TRAY_ID: &str = "main";
/// Fast jobs would otherwise update the menu many times a second.
const STATUS_THROTTLE: Duration = Duration::from_millis(250);

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Prefs {
    /// Closing the window hides it; the app keeps running in the tray.
    keep_running: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { keep_running: true }
    }
}

struct TrayState {
    status: MenuItem<tauri::Wry>,
    toggle: MenuItem<tauri::Wry>,
    login: CheckMenuItem<tauri::Wry>,
    keep_running: CheckMenuItem<tauri::Wry>,
    last_status: Mutex<Option<Instant>>,
}

/// Whether closing the window keeps the app running. False without a tray,
/// since there'd be no way back to the window.
struct KeepRunning(AtomicBool);

fn prefs_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok().map(|dir| dir.join("prefs.json"))
}

fn load_prefs(app: &AppHandle) -> Prefs {
    prefs_path(app)
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_prefs(app: &AppHandle, prefs: &Prefs) {
    let Some(path) = prefs_path(app) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_vec_pretty(prefs) {
        let _ = std::fs::write(path, json);
    }
}

/// Builds the OS login-item manager. On macOS 13+ this is SMAppService, the
/// only option inside the App Store sandbox; older macOS gets a LaunchAgent.
fn auto_launch(app: &AppHandle) -> Result<AutoLaunch, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut builder = AutoLaunchBuilder::new();
    builder.set_app_name(&app.package_info().name).set_args(&[AUTOSTART_ARG]);

    #[cfg(target_os = "macos")]
    {
        use auto_launch::MacOSLaunchMode;
        let mode = if objc2::available!(macos = 13) {
            MacOSLaunchMode::SMAppService
        } else {
            MacOSLaunchMode::LaunchAgent
        };
        builder.set_macos_launch_mode(mode);
        builder.set_app_path(&exe.display().to_string());
    }
    #[cfg(windows)]
    {
        builder.set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser);
        builder.set_app_path(&exe.display().to_string());
    }
    #[cfg(target_os = "linux")]
    {
        let path = app.env().appimage.map(PathBuf::from).unwrap_or(exe);
        builder.set_app_path(&path.display().to_string());
    }
    builder.build().map_err(|e| e.to_string())
}

fn login_enabled(app: &AppHandle) -> bool {
    #[cfg(windows)]
    if crate::startup_task::is_packaged() {
        return crate::startup_task::is_enabled().unwrap_or(false);
    }
    auto_launch(app).and_then(|al| al.is_enabled().map_err(|e| e.to_string())).unwrap_or(false)
}

fn set_login(app: &AppHandle, enable: bool) -> Result<(), String> {
    #[cfg(windows)]
    if crate::startup_task::is_packaged() {
        return crate::startup_task::set_enabled(enable);
    }
    let al = auto_launch(app)?;
    if enable { al.enable() } else { al.disable() }.map_err(|e| e.to_string())
}

/// Makes the OS match the menu's check mark, or puts the mark back if it can't.
fn apply_login(app: &AppHandle, want: bool) {
    if let Err(e) = set_login(app, want) {
        eprintln!("launch at login: {e}");
    }
    if let Some(tray) = app.try_state::<TrayState>() {
        let _ = tray.login.set_checked(login_enabled(app));
    }
}

/// Whether the OS started the app at login.
fn launched_at_login() -> bool {
    if std::env::args().any(|arg| arg == AUTOSTART_ARG) {
        return true;
    }
    #[cfg(windows)]
    if crate::startup_task::launched_by_task() {
        return true;
    }
    // SMAppService can't pass arguments, but the launch Apple Event says so.
    // Only valid while the app finishes launching, which is when setup runs.
    #[cfg(target_os = "macos")]
    {
        use objc2_foundation::NSAppleEventManager;
        const K_AE_OPEN_APPLICATION: u32 = u32::from_be_bytes(*b"oapp");
        const KEY_AE_PROP_DATA: u32 = u32::from_be_bytes(*b"prdt");
        const KEY_AE_LAUNCHED_AS_LOGIN_ITEM: u32 = u32::from_be_bytes(*b"lgit");
        let event = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent();
        if let Some(event) = event {
            if event.eventID() == K_AE_OPEN_APPLICATION {
                if let Some(param) = event.paramDescriptorForKeyword(KEY_AE_PROP_DATA) {
                    return param.enumCodeValue() == KEY_AE_LAUNCHED_AS_LOGIN_ITEM;
                }
            }
        }
    }
    false
}

/// The tray icon crate loads libappindicator at runtime and panics (which
/// aborts in release builds) if it's missing, so check for it first.
#[cfg(target_os = "linux")]
fn tray_supported() -> bool {
    ["libayatana-appindicator3.so.1", "libappindicator3.so.1"]
        .iter()
        // Safe: these libraries run no code of ours on load.
        .any(|name| unsafe { libloading::Library::new(name) }.is_ok())
}

#[cfg(not(target_os = "linux"))]
fn tray_supported() -> bool {
    true
}

pub fn show_window(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn hide_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    // Menu bar only: no Dock icon or app switcher entry while hidden.
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
}

/// Called when the window's close button is pressed. Returns true if the
/// close was turned into a hide.
pub fn close_to_tray(app: &AppHandle) -> bool {
    let keep = app.try_state::<KeepRunning>().is_some_and(|k| k.0.load(Ordering::Relaxed));
    if keep {
        hide_window(app);
    }
    keep
}

/// Creates the tray icon and shows the window, unless the app was started at
/// login and can live in the tray. The window starts hidden (see
/// tauri.conf.json) so it never flashes up first.
pub fn setup(app: &App) -> tauri::Result<()> {
    let handle = app.handle().clone();
    let prefs = load_prefs(&handle);
    let tray = tray_supported();
    app.manage(KeepRunning(AtomicBool::new(tray && prefs.keep_running)));

    if tray {
        if let Err(e) = build_tray(app, &prefs) {
            eprintln!("tray icon unavailable: {e}");
            app.state::<KeepRunning>().0.store(false, Ordering::Relaxed);
        }
    }

    let keep = app.state::<KeepRunning>().0.load(Ordering::Relaxed);
    if keep && launched_at_login() {
        hide_window(&handle);
    } else {
        show_window(&handle);
    }
    Ok(())
}

fn build_tray(app: &App, prefs: &Prefs) -> tauri::Result<()> {
    let handle = app.handle();
    let name = &app.package_info().name;
    let status = MenuItem::with_id(app, "status", "Not running", false, None::<&str>)?;
    let toggle = MenuItem::with_id(app, "toggle", "Start", true, None::<&str>)?;
    let show = MenuItem::with_id(app, "show", format!("Show {name}"), true, None::<&str>)?;
    let login = CheckMenuItem::with_id(app, "login", "Launch at Login", true, login_enabled(handle), None::<&str>)?;
    let keep_label = if cfg!(target_os = "macos") {
        "Keep in Menu Bar When Closed"
    } else {
        "Keep in Tray When Closed"
    };
    let keep_running = CheckMenuItem::with_id(app, "keep", keep_label, true, prefs.keep_running, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", format!("Quit {name}"), true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &status,
            &toggle,
            &PredefinedMenuItem::separator(app)?,
            &show,
            &PredefinedMenuItem::separator(app)?,
            &login,
            &keep_running,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;

    // macOS tints a black template image to suit the menu bar; elsewhere the
    // full-colour app icon reads better on both light and dark taskbars.
    let icon = if cfg!(target_os = "macos") {
        Some(tauri::image::Image::from_bytes(include_bytes!("../icons/tray-template.png"))?)
    } else {
        app.default_window_icon().cloned()
    };
    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(name.as_str())
        .icon_as_template(cfg!(target_os = "macos"))
        // macOS menu bar icons open their menu on click; on Windows and Linux
        // a left click opens the window and a right click the menu.
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(on_menu_event)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                if !cfg!(target_os = "macos") {
                    show_window(tray.app_handle());
                }
            }
        });
    if let Some(icon) = icon {
        builder = builder.icon(icon);
    }
    builder.build(app)?;

    app.manage(TrayState {
        status,
        toggle,
        login,
        keep_running,
        last_status: Mutex::new(None),
    });
    Ok(())
}

fn on_menu_event(app: &AppHandle, event: tauri::menu::MenuEvent) {
    let Some(tray) = app.try_state::<TrayState>() else { return };
    match event.id().as_ref() {
        "toggle" => {
            if crate::job_running(app) {
                crate::stop_running_job(app);
            } else {
                // The window may refuse (invalid settings, needs Pro) and then
                // shows itself to explain why.
                let _ = app.emit(TRAY_START_EVENT, ());
            }
        }
        "show" => show_window(app),
        "login" => {
            // The check mark has already flipped; make the OS match it.
            let want = tray.login.is_checked().unwrap_or(false);
            if cfg!(windows) {
                // Windows may need the UI thread free to answer.
                let app = app.clone();
                std::thread::spawn(move || apply_login(&app, want));
            } else {
                apply_login(app, want);
            }
        }
        "keep" => {
            let keep = tray.keep_running.is_checked().unwrap_or(true);
            app.state::<KeepRunning>().0.store(keep, Ordering::Relaxed);
            save_prefs(app, &Prefs { keep_running: keep });
        }
        "quit" => app.exit(0),
        _ => {}
    }
}

/// "Move", "Click", …: the action as the menu shows it.
fn action_label(action: Action) -> &'static str {
    match action {
        Action::Move => "Move",
        Action::Click => "Click",
        Action::Type => "Type",
        Action::KeepAwake => "Keep awake",
    }
}

/// Keeps the tray menu and tooltip in step with a running job. Called from
/// the job's thread for every event.
pub fn job_event(app: &AppHandle, config: &JobConfig, event: &Event) {
    let Some(tray) = app.try_state::<TrayState>() else { return };
    let label = action_label(config.action);
    let (text, running, force) = match event {
        Event::Started { .. } => (format!("{label} · starting"), true, true),
        Event::Performed { iteration, count, .. } | Event::Failed { iteration, count, .. } => {
            let text = match (config.action, count) {
                (Action::KeepAwake, _) => "Keeping awake".to_string(),
                (_, Some(count)) => format!("{label} · {iteration} of {count}"),
                (_, None) => format!("{label} · {iteration} done"),
            };
            (text, true, false)
        }
        Event::Paused { .. } => (format!("{label} · paused, screen locked"), true, true),
        Event::Resumed { .. } => (format!("{label} · running"), true, true),
        Event::Finished { .. } | Event::Stopped { .. } => ("Not running".to_string(), false, true),
        Event::LowBattery { percent, .. } => (format!("Stopped: battery at {percent}%"), false, true),
    };
    {
        let mut last = tray.last_status.lock().unwrap();
        if !force && last.is_some_and(|t| t.elapsed() < STATUS_THROTTLE) {
            return;
        }
        *last = Some(Instant::now());
    }
    let _ = tray.status.set_text(&text);
    let _ = tray.toggle.set_text(if running { "Stop" } else { "Start" });
    if let Some(icon) = app.tray_by_id(TRAY_ID) {
        let name = &app.package_info().name;
        let tooltip = if running { format!("{name}: {text}") } else { name.clone() };
        let _ = icon.set_tooltip(Some(tooltip));
    }
}
