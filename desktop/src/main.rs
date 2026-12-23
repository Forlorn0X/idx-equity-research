//! Desktop shell: the same web dashboard, in a native window.
//!
//! The server binds an ephemeral local port and the webview loads it, so no
//! browser is opened and no console window is shown. The CLI (`idxresearch`)
//! stays a separate console binary with all its subcommands.

// Hide the console window on Windows for release builds of the window app only.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

fn main() {
    tauri::Builder::default()
        // A second launch must not start a second server or a second SQLite writer:
        // it focuses the existing window and exits.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .setup(|app| {
            let data_root = idxresearch::paths::data_root();
            idxresearch::paths::ensure_dirs(&data_root).map_err(|e| e.to_string())?;
            if idxresearch::paths::import_legacy_data(&data_root).map_err(|e| e.to_string())? {
                eprintln!(
                    "paths: imported the old data/ folder into {}",
                    data_root.display()
                );
            }

            // The UI is served by the existing Axum app on a background runtime;
            // the runtime is kept in Tauri's state so it lives as long as the app.
            let runtime = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
            let listener = runtime
                .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
                .map_err(|e| e.to_string())?;
            let port = listener.local_addr().map_err(|e| e.to_string())?.port();
            let db = idxresearch::db::Db::open().map_err(|e| e.to_string())?;
            let settings = idxresearch::config::Settings::load();
            // One random token per launch. The webview loads the startup URL
            // with ?token=..., which the server trades for an HttpOnly,
            // SameSite=Strict cookie and redirects to the clean URL, so the
            // token does not stay in the address bar or history. Other
            // processes or browser tabs on this machine cannot call the API
            // without it.
            let token = idxresearch::web::new_token();
            let state = idxresearch::web::state_with_token(db, settings, token.clone());
            runtime.spawn(async move {
                let _ = idxresearch::web::serve_on(listener, state).await;
            });

            // Land on the Workspace tab, not the Market overview: the workspace
            // is where the actual research happens. /workspace resumes the last
            // opened ticker (stored in SQLite), falling back to BBCA/IDX.
            let url = format!("http://127.0.0.1:{port}/workspace?token={token}");
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.parse()?))
                .title("IDX Equity Research")
                .inner_size(1440.0, 900.0)
                .build()?;
            app.manage(runtime);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running the desktop app");
}
