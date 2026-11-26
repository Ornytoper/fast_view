mod commands;
mod protocol;
mod state;

use state::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(AppState::default())
        .register_asynchronous_uri_scheme_protocol("fastview", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let uri = request.uri().clone();
            tauri::async_runtime::spawn_blocking(move || {
                responder.respond(protocol::handle(&app, &uri));
            });
        })
        .invoke_handler(tauri::generate_handler![
            commands::initial_dir,
            commands::list_dir,
            commands::preview,
            commands::open_external
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
