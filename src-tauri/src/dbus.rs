pub const EVENT_OPEN: &str = "open-request";
// На Linux используется D-Bus-обработчиком, на других платформах мёртв.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const EVENT_CLOSE: &str = "close-request";

#[cfg(target_os = "linux")]
mod linux {
    use std::path::Path;

    use tauri::{AppHandle, Emitter, Manager};
    use zbus::interface;

    use super::{EVENT_CLOSE, EVENT_OPEN};
    use crate::cli::OpenRequest;
    use crate::state::AppState;

    struct NautilusPreviewer {
        app: AppHandle,
    }

    #[interface(name = "org.gnome.NautilusPreviewer")]
    impl NautilusPreviewer {
        async fn show_file(&self, file_uri: String, parent_xid: i32, close_if_shown: bool) {
            let Some(request) = uri_to_request(&file_uri) else {
                return;
            };

            let should_close = self
                .app
                .state::<AppState>()
                .should_close_instead(Path::new(&request.path), close_if_shown);

            if should_close {
                if let Some(window) = self.app.get_webview_window("main") {
                    let _ = window.hide();
                }
                let _ = self.app.emit(EVENT_CLOSE, ());
                return;
            }

            let _ = self.app.emit(EVENT_OPEN, request);
            focus(&self.app);
            make_transient(&self.app, parent_xid);
        }
    }

    /// Best-effort transient-окно к Nautilus. Работает только на X11/XWayland:
    /// на чистом Wayland `parent_xid` равен нулю, и делать нечего.
    #[cfg(target_os = "linux")]
    fn make_transient(app: &AppHandle, parent_xid: i32) {
        if parent_xid <= 0 {
            return;
        }

        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            set_transient_now(&handle, parent_xid as u32);
        });
    }

    #[cfg(not(target_os = "linux"))]
    fn make_transient(_app: &AppHandle, _parent_xid: i32) {}

    #[cfg(target_os = "linux")]
    fn set_transient_now(app: &AppHandle, parent_xid: u32) {
        use gtk::prelude::*;
        use x11rb::protocol::xproto::ConnectionExt;
        use x11rb::wrapper::ConnectionExt as _;

        let Some(window) = app.get_webview_window("main") else {
            return;
        };
        let Ok(gtk_window) = window.gtk_window() else {
            return;
        };
        let Some(gdk_window) = gtk_window.window() else {
            return;
        };

        // На Wayland GDK-окно не X11 — просто выходим.
        if gdk_window
            .display()
            .downcast_ref::<gdkx11::X11Display>()
            .is_none()
        {
            return;
        }

        let Ok(x11_window) = gdk_window.clone().downcast::<gdkx11::X11Window>() else {
            return;
        };
        let our_xid = x11_window.xid() as u32;
        if our_xid == 0 {
            return;
        }

        let Ok((connection, _screen)) = x11rb::connect(None) else {
            return;
        };
        let Ok(cookie) = connection.intern_atom(false, b"WM_TRANSIENT_FOR") else {
            return;
        };
        let Ok(atom) = cookie.reply() else {
            return;
        };

        let _ = connection.change_property32(
            x11rb::protocol::xproto::PropMode::REPLACE,
            our_xid,
            atom.atom,
            x11rb::protocol::xproto::AtomEnum::WINDOW,
            &[parent_xid],
        );
        let _ = connection.sync();
    }

    fn uri_to_request(uri: &str) -> Option<OpenRequest> {
        let url = url::Url::parse(uri).ok()?;
        if url.scheme() != "file" {
            return None;
        }
        let path = url.to_file_path().ok()?;
        OpenRequest::from_path(&path, true)
    }

    fn focus(app: &AppHandle) {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.show();
            let _ = window.set_focus();
        }
    }

    /// Занимает имя `org.gnome.NautilusPreviewer`, чтобы Space в Nautilus
    /// открывал наше окно вместо Sushi.
    pub fn spawn(app: AppHandle) {
        tauri::async_runtime::spawn(async move {
            if let Err(err) = serve(app).await {
                eprintln!("fastview: D-Bus previewer service unavailable: {err}");
            }
        });
    }

    async fn serve(app: AppHandle) -> zbus::Result<()> {
        let _connection = zbus::connection::Builder::session()
            .name("org.gnome.NautilusPreviewer")
            .serve_at("/org/gnome/NautilusPreviewer", NautilusPreviewer { app })
            .build()
            .await?;

        std::future::pending::<()>().await;
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub use linux::spawn;

/// На других платформах интеграции с файловым менеджером через D-Bus нет:
/// там открытие идёт через single-instance и обычный CLI.
#[cfg(not(target_os = "linux"))]
pub fn spawn(_app: tauri::AppHandle) {}
