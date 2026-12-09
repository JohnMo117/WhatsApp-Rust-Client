use std::sync::Arc;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, mpsc};

use crate::db::{ChatRow, Database, MessageRow};
use crate::events::{AuthSnapshot, ClientCommand};

/// Shared application state managed by Tauri and injected into IPC command handlers.
pub struct AppState {
    pub db: Database,
    pub cmd_tx: mpsc::Sender<ClientCommand>,
    pub auth_state: Arc<RwLock<AuthSnapshot>>,
}

/// Health response returned over native Tauri IPC (`get_health`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthStatus {
    pub status: String,
    pub mode: String,
}

#[tauri::command]
pub async fn get_health() -> HealthStatus {
    HealthStatus {
        status: "ok".to_string(),
        mode: "tauri-ipc".to_string(),
    }
}

#[tauri::command]
pub async fn get_auth_state(state: tauri::State<'_, AppState>) -> Result<AuthSnapshot, String> {
    Ok(state.auth_state.read().await.clone())
}

#[tauri::command]
pub async fn get_chats(
    state: tauri::State<'_, AppState>,
    limit: Option<i64>,
    offset: Option<i64>,
) -> Result<Vec<ChatRow>, String> {
    let limit = limit.unwrap_or(50);
    let offset = offset.unwrap_or(0);
    state
        .db
        .list_chats(limit, offset)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn get_messages(
    state: tauri::State<'_, AppState>,
    chat_id: String,
    before_id: Option<String>,
    limit: Option<i64>,
) -> Result<Vec<MessageRow>, String> {
    let limit = limit.unwrap_or(50);
    state
        .db
        .list_messages(&chat_id, before_id.as_deref(), limit)
        .await
        .map_err(|err| err.to_string())
}

#[tauri::command]
pub async fn send_message(
    state: tauri::State<'_, AppState>,
    chat_id: String,
    text: String,
    reply_to: Option<String>,
) -> Result<(), String> {
    let trimmed_chat = chat_id.trim();
    if trimmed_chat.is_empty() {
        return Err("chat_id must not be empty".to_string());
    }
    if text.trim().is_empty() {
        return Err("message text must not be empty".to_string());
    }

    state
        .cmd_tx
        .send(ClientCommand::MessageSend {
            chat_id: trimmed_chat.to_string(),
            text,
            reply_to,
        })
        .await
        .map_err(|_| "WhatsApp engine command channel is closed".to_string())
}

#[tauri::command]
pub async fn upload_media(
    state: tauri::State<'_, AppState>,
    chat_id: String,
    file_name: String,
    mime_type: String,
    data_base64: String,
    caption: Option<String>,
) -> Result<(), String> {
    let trimmed_chat = chat_id.trim();
    if trimmed_chat.is_empty() {
        return Err("chat_id must not be empty".to_string());
    }

    let raw_b64 = match data_base64.split_once(',') {
        Some((prefix, rest)) if prefix.starts_with("data:") => rest,
        _ => data_base64.as_str(),
    };

    let bytes = base64::engine::general_purpose::STANDARD
        .decode(raw_b64.trim())
        .map_err(|err| format!("invalid base64 media payload: {err}"))?;

    if bytes.is_empty() {
        return Err("media payload must not be empty".to_string());
    }

    state
        .cmd_tx
        .send(ClientCommand::SendMedia {
            chat_id: trimmed_chat.to_string(),
            file_name,
            mime_type,
            bytes,
            caption,
        })
        .await
        .map_err(|_| "WhatsApp engine command channel is closed".to_string())
}

#[tauri::command]
pub async fn logout(state: tauri::State<'_, AppState>) -> Result<(), String> {
    state
        .cmd_tx
        .send(ClientCommand::Logout)
        .await
        .map_err(|_| "WhatsApp engine command channel is closed".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn health_command_returns_tauri_ipc_mode() {
        let status = get_health().await;
        assert_eq!(
            status,
            HealthStatus {
                status: "ok".to_string(),
                mode: "tauri-ipc".to_string(),
            }
        );
    }

    #[test]
    fn base64_data_url_stripping_decodes_cleanly() {
        let input = "data:image/png;base64,aGVsbG8=";
        let raw_b64 = match input.split_once(',') {
            Some((prefix, rest)) if prefix.starts_with("data:") => rest,
            _ => input,
        };
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(raw_b64.trim())
            .expect("decode base64");
        assert_eq!(bytes, b"hello");
    }
}
