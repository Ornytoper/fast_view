mod cli;
mod commands;
mod dbus;
mod media_server;
mod office;
mod pdf;
mod protocol;
mod range;
mod settings;
mod state;
mod video_proxy;
mod watcher;

use state::AppState;
use tauri::{Emitter, Manager};
use watcher::DirWatcher;

/// Отладочный лог, включается переменной окружения FASTVIEW_DEBUG_LOG.
pub fn debug_log(line: &str) {
    let Ok(path) = std::env::var("FASTVIEW_DEBUG_LOG") else {
        return;
    };
    // Несколько потоков (медиасервер, ffmpeg-задачи, UI) пишут в один файл:
    // без блокировки строки перемешиваются.
    static LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOG_LOCK.lock();
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };
    use std::io::Write;
    let _ = writeln!(
        file,
        "{} {}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0),
        line
    );
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // NVDEC VP9 на некоторых системах создаёт пайплайн, но не выдаёт кадры
    // (readyState=2, currentTime=0). Принудительно используем
    // программный декодер (vp9dec/libvpx или avdec_vp9).
    // На macOS/Windows GStreamer не используется (Webview играет сам).
    #[cfg(target_os = "linux")]
    if std::env::var("FASTVIEW_GST_RANK").is_err() {
        // Safety: runs before any thread spawn.
        unsafe {
            std::env::set_var(
                "GST_PLUGIN_FEATURE_RANK",
                "nvvp9dec:0,vavp9dec:0,vaapivp9dec:0",
            );
        }
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            if let Some(request) = cli::parse_target(&argv) {
                let _ = app.emit(dbus::EVENT_OPEN, request);
            }
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .manage(AppState::default())
        .manage(DirWatcher::default())
        .setup(|app| {
            dbus::spawn(app.handle().clone());

            let args: Vec<String> = std::env::args().collect();
            if cli::daemon_mode(&args)
                && let Some(window) = app.get_webview_window("main")
            {
                let _ = window.hide();
            }

            Ok(())
        })
        .register_asynchronous_uri_scheme_protocol("fastview", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(protocol::handle(&app, &request));
            });
        })
        .invoke_handler(tauri::generate_handler![
            commands::bootstrap,
            commands::list_dir,
            commands::preview,
            commands::prefetch,
            commands::hex_preview,
            commands::debug_log,
            commands::video_poster,
            commands::open_external,
            commands::extract_archive,
            commands::create_dir,
            commands::create_directory,
            commands::rename_path,
            commands::trash_paths,
            commands::paste_paths,
            commands::get_settings,
            commands::set_settings,
            commands::resolve_path
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
