mod cli;
mod commands;
mod dbus;
mod keys;
mod media_server;
mod media_tools;
mod network;
mod office;
mod protocol;
mod range;
mod rpgm;
mod settings;
mod state;
mod video_proxy;
mod watcher;

use state::AppState;
use tauri::{Emitter, Manager};
use watcher::DirWatcher;

/// Linux: значения GStreamer/WebKit по умолчанию, которые выставляются до
/// инициализации WebKit, если пользователь не задал свои.
#[cfg(target_os = "linux")]
fn linux_gst_defaults(
    fastview_gst_rank: Option<&std::ffi::OsStr>,
    webkit_playbin3: Option<&std::ffi::OsStr>,
) -> Vec<(&'static str, &'static str)> {
    let mut defaults = Vec::new();
    if fastview_gst_rank.is_none() {
        defaults.push((
            "GST_PLUGIN_FEATURE_RANK",
            "nvvp9dec:0,vavp9dec:0,vaapivp9dec:0",
        ));
    }
    if webkit_playbin3.is_none() {
        defaults.push(("WEBKIT_GST_USE_PLAYBIN3", "1"));
    }
    defaults
}

/// Отладочный лог, включается переменной окружения FASTVIEW_DEBUG_LOG.
pub fn debug_log(line: &str) {
    let Ok(path) = std::env::var("FASTVIEW_DEBUG_LOG") else {
        return;
    };
    // Несколько потоков (медиасервер, ffmpeg-задачи, UI) пишут в один файл:
    // без блокировки строки перемешиваются.
    static LOG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOG_LOCK.lock();
    // Переводы строк внутри сообщения ломают формат журнала.
    let line = line.replace(['\n', '\r'], " ");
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

/// Меню macOS.
///
/// Пункты Cut/Copy/Paste/Select All — свои, с ускорителями Cmd+X/C/V/A.
/// Предопределённые пункты (`paste()` и т.п.) не подходят: их эквиваленты
/// клавиш перехватываются до webview и событий не порождают, поэтому
/// вставка скопированных файлов в списке не работала. Но и пункты без
/// ускорителей не годятся: WKWebView не исполняет Cmd+V сам, если в меню
/// нет совпадения — вставка не работала в полях ввода (например, пароль
/// архива). С ускорителями на своих пунктах клавиша перехватывается меню
/// и форвардится фронтенду событием `app-menu`: там она маршрутизуется —
/// в поле ввода через команды буфера обмена (`clipboard_read`/
/// `clipboard_write`, arboard), в списке файлов — как раньше по keydown.
#[cfg(target_os = "macos")]
fn setup_macos_menu(app: &tauri::AppHandle) -> tauri::Result<()> {
    use tauri::menu::{MenuBuilder, MenuItem, SubmenuBuilder};

    let app_menu = SubmenuBuilder::new(app, "fastview")
        .about(None)
        .separator()
        .services()
        .separator()
        .hide()
        .hide_others()
        .separator()
        .quit()
        .build()?;

    let edit_menu = SubmenuBuilder::new(app, "Edit")
        // Undo/Redo предопределённые: их ускорители (Cmd+Z) приложению
        // не нужны, конфликта с обработчиками нет.
        .undo()
        .redo()
        .separator()
        .item(&MenuItem::with_id(
            app,
            "edit-cut",
            "Cut",
            true,
            Some("Cmd+X"),
        )?)
        .item(&MenuItem::with_id(
            app,
            "edit-copy",
            "Copy",
            true,
            Some("Cmd+C"),
        )?)
        .item(&MenuItem::with_id(
            app,
            "edit-paste",
            "Paste",
            true,
            Some("Cmd+V"),
        )?)
        .item(&MenuItem::with_id(
            app,
            "edit-select-all",
            "Select All",
            true,
            Some("Cmd+A"),
        )?)
        .build()?;

    let view_menu = SubmenuBuilder::new(app, "View").fullscreen().build()?;
    let window_menu = SubmenuBuilder::new(app, "Window")
        .minimize()
        .maximize()
        .separator()
        .close_window()
        .build()?;

    let menu = MenuBuilder::new(app)
        .item(&app_menu)
        .item(&edit_menu)
        .item(&view_menu)
        .item(&window_menu)
        .build()?;

    app.on_menu_event(move |app, event| {
        let action = match event.id().as_ref() {
            "edit-cut" => Some("cut"),
            "edit-copy" => Some("copy"),
            "edit-paste" => Some("paste"),
            "edit-select-all" => Some("selectAll"),
            _ => None,
        };
        if let Some(action) = action
            && let Some(window) = app.get_webview_window("main")
        {
            let _ = window.emit("app-menu", action);
        }
    });

    app.set_menu(menu)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Команды без окна выполняются до инициализации Tauri: `--unpack-unity`
    // распаковывает ресурсы Unity3D и завершает процесс.
    if let Some(command) = cli::parse_command(&std::env::args().collect::<Vec<_>>()) {
        std::process::exit(cli::execute(command));
    }

    // Ключи шифрования (HCPK, RPG Maker MV) загружаются до любых запросов
    // превью: из окружения и/или `keys.json` в каталоге настроек.
    keys::load();

    // Linux/GStreamer: (1) NVDEC VP9 на некоторых системах создаёт пайплайн,
    // но не выдаёт кадры (readyState=2, currentTime=0) — принудительно
    // используем программный декодер VP9; (2) WebKitGTK с playbin пересоздаёт
    // GStreamer-пайплайн и GL/EGL-контекст на каждый источник, и после серии
    // быстрых переключений WebM через H.264-прокси создание EGL-контекста
    // падает (EGL_BAD_CONTEXT, затем «Missing decoder: H.264») до перезапуска
    // приложения — playbin3 этого исчерпания не даёт.
    // На macOS/Windows GStreamer не используется (webview играет сам).
    #[cfg(target_os = "linux")]
    {
        let rank = std::env::var_os("FASTVIEW_GST_RANK");
        let playbin3 = std::env::var_os("WEBKIT_GST_USE_PLAYBIN3");
        for (key, value) in linux_gst_defaults(rank.as_deref(), playbin3.as_deref()) {
            // Safety: runs before any thread spawn or WebKit init.
            unsafe {
                std::env::set_var(key, value);
            }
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

            // Папки, выбранные в нативном диалоге, восстанавливаются из
            // зашифрованного блоба настроек: webview не может подделать
            // блоб, только повторно использовать сохранённый пользователем.
            for dir in settings::Settings::load().allowed_extract_dirs {
                let path = std::path::PathBuf::from(&dir);
                if path.is_dir() {
                    use tauri::Manager;
                    app.state::<state::AppState>().allow(&path);
                }
            }

            #[cfg(target_os = "macos")]
            setup_macos_menu(app.handle())?;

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
            commands::list_drives,
            commands::list_dir,
            commands::preview,
            commands::prefetch,
            commands::hex_preview,
            commands::debug_log,
            commands::video_poster,
            commands::open_external,
            commands::extract_archive,
            commands::create_dir,
            commands::allow_dialog_dir,
            commands::rename_path,
            commands::trash_paths,
            commands::cut_paths,
            commands::copy_paths,
            commands::paste_paths,
            commands::clipboard_read,
            commands::clipboard_write,
            commands::get_settings,
            commands::set_settings,
            commands::resolve_path,
            commands::network_supported_schemes,
            commands::network_mount,
            commands::network_unmount,
            commands::network_list_shares,
            commands::network_discover,
            commands::network_list_mounts
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(all(test, target_os = "linux"))]
mod gst_defaults_tests {
    use super::linux_gst_defaults;
    use std::ffi::OsStr;

    #[test]
    fn linux_defaults_include_vp9_rank_and_playbin3() {
        let got = linux_gst_defaults(None, None);
        assert!(got.contains(&(
            "GST_PLUGIN_FEATURE_RANK",
            "nvvp9dec:0,vavp9dec:0,vaapivp9dec:0"
        )));
        assert!(got.contains(&("WEBKIT_GST_USE_PLAYBIN3", "1")));
    }

    #[test]
    fn linux_defaults_respect_user_overrides() {
        assert_eq!(
            linux_gst_defaults(Some(OsStr::new("x")), None),
            vec![("WEBKIT_GST_USE_PLAYBIN3", "1")]
        );
        assert_eq!(
            linux_gst_defaults(None, Some(OsStr::new("0"))),
            vec![(
                "GST_PLUGIN_FEATURE_RANK",
                "nvvp9dec:0,vavp9dec:0,vaapivp9dec:0"
            )]
        );
        assert!(linux_gst_defaults(Some(OsStr::new("x")), Some(OsStr::new("0"))).is_empty());
    }
}
