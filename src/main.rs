#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![recursion_limit = "512"]

mod commands;
mod db;
mod events;
mod wa_engine;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use tauri::{Emitter, Manager};
use tokio::sync::{RwLock, broadcast, mpsc};
use tracing::{debug, info, warn};
use tracing_subscriber::EnvFilter;

use crate::commands::AppState;
use crate::db::Database;
use crate::events::{AuthSnapshot, ClientCommand, ServerEvent};

fn main() -> anyhow::Result<()> {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,whatsapp_rust_client=debug"));

    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .init();

    info!("Starting WhatsApp Rust Tauri v2 desktop application...");

    let app = tauri::Builder::default()
        .setup(|app| {
            let data_dir = app
                .path()
                .app_local_data_dir()
                .map(|dir| dir.join("data"))
                .unwrap_or_else(|_| PathBuf::from("data"));

            std::fs::create_dir_all(&data_dir).with_context(|| {
                format!(
                    "failed to create application data directory at {}",
                    data_dir.display()
                )
            })?;

            let client_db_path = data_dir.join("wa_client.db");
            let session_db_path = data_dir.join("wa_session.db");
            let client_db_str = client_db_path.to_string_lossy().into_owned();

            info!(
                data_dir = %data_dir.display(),
                "Initializing client SQLite database..."
            );
            let db = tauri::async_runtime::block_on(Database::init(&client_db_str))
                .context("failed to initialize client SQLite database")?;

            let (event_tx, _) = broadcast::channel::<ServerEvent>(512);
            let (cmd_tx, cmd_rx) = mpsc::channel::<ClientCommand>(128);
            let auth_state = Arc::new(RwLock::new(AuthSnapshot::Connecting));

            // Subscribe BEFORE spawning `wa_engine` so no early startup/QR event is missed.
            let mut event_rx = event_tx.subscribe();
            let app_handle = app.handle().clone();

            tauri::async_runtime::spawn(async move {
                loop {
                    match event_rx.recv().await {
                        Ok(evt) => {
                            let _ = app_handle.emit("wa://event", &evt);
                        }
                        Err(broadcast::error::RecvError::Lagged(skipped)) => {
                            warn!(skipped, "Tauri IPC event bridge lagged on broadcast channel");
                        }
                        Err(broadcast::error::RecvError::Closed) => {
                            debug!("ServerEvent channel closed; stopping Tauri IPC event bridge");
                            break;
                        }
                    }
                }
            });

            let db_for_engine = db.clone();
            let event_tx_for_engine = event_tx.clone();
            let auth_for_engine = Arc::clone(&auth_state);
            tauri::async_runtime::spawn(async move {
                let handle = wa_engine::spawn_wa_engine(
                    db_for_engine,
                    session_db_path,
                    event_tx_for_engine,
                    cmd_rx,
                    auth_for_engine,
                );
                let _ = handle.await;
            });

            app.manage(AppState {
                db,
                cmd_tx,
                auth_state,
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_health,
            commands::get_auth_state,
            commands::get_chats,
            commands::get_messages,
            commands::send_message,
            commands::upload_media,
            commands::logout,
        ])
        .build(tauri::generate_context!())
        .context("failed to build Tauri v2 application")?;

    app.run(|_app_handle, _event| {});
    Ok(())
}
