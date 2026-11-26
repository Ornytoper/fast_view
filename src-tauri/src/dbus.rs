use tauri::{AppHandle, Emitter, Manager};
use zbus::interface;

use crate::cli::OpenRequest;

pub const EVENT_OPEN: &str = "open-request";

struct NautilusPreviewer {
    app: AppHandle,
}

#[interface(name = "org.gnome.NautilusPreviewer")]
impl NautilusPreviewer {
    async fn show_file(&self, file_uri: String, parent_xid: i32, close_if_shown: bool) {
        // ParentXid и CloseIfShown пока не используем: окно одно и всегда поверх.
        let _ = (parent_xid, close_if_shown);

        if let Some(request) = uri_to_request(&file_uri) {
            let _ = self.app.emit(EVENT_OPEN, request);
        }
        focus(&self.app);
    }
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
    let _connection = zbus::connection::Builder::session()?
        .name("org.gnome.NautilusPreviewer")?
        .serve_at("/org/gnome/NautilusPreviewer", NautilusPreviewer { app })?
        .build()
        .await?;

    std::future::pending::<()>().await;
    Ok(())
}
