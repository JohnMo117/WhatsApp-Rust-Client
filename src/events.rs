use serde::{Deserialize, Serialize};

/// Canonical message representation shared across SQLite persistence, Tauri IPC commands,
/// and live `message.new` events (`wa://event`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePayload {
    pub id: String,
    pub chat_id: String,
    pub sender_id: String,
    pub sender_name: Option<String>,
    pub from_me: bool,
    pub body: String,
    pub timestamp: i64,
    pub status: String,
}

/// Outbound events emitted from the Rust backend to the Tauri webview (`wa://event`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload")]
pub enum ServerEvent {
    #[serde(rename = "auth.qr")]
    AuthQr { qr_data: String, timeout: u64 },

    #[serde(rename = "auth.ready")]
    AuthReady { phone: String, push_name: String },

    #[serde(rename = "message.new")]
    MessageNew {
        chat_id: String,
        msg: MessagePayload,
    },

    #[serde(rename = "message.ack")]
    MessageAck { msg_id: String, status: String },

    #[serde(rename = "chat.presence")]
    ChatPresence { chat_id: String, state: String },

    #[serde(rename = "connection.state")]
    ConnectionState {
        status: String,
        detail: Option<String>,
    },
}

/// Internal commands dispatched from Tauri IPC handlers to the WhatsApp engine task.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", content = "payload")]
pub enum ClientCommand {
    #[serde(rename = "message.send")]
    MessageSend {
        chat_id: String,
        text: String,
        #[serde(default)]
        reply_to: Option<String>,
    },

    #[serde(rename = "media.send")]
    SendMedia {
        chat_id: String,
        file_name: String,
        mime_type: String,
        bytes: Vec<u8>,
        #[serde(default)]
        caption: Option<String>,
    },

    #[serde(rename = "auth.logout")]
    Logout,
}

/// Live authentication snapshot cached in shared application state so the Tauri UI
/// can immediately hydrate QR or authenticated session info on startup/reload.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AuthSnapshot {
    #[default]
    Connecting,
    Qr {
        qr_data: String,
        timeout: u64,
    },
    Ready {
        phone: String,
        push_name: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_event_and_command_contracts_roundtrip_cleanly() {
        let qr = ServerEvent::AuthQr {
            qr_data: "2@abc".to_string(),
            timeout: 60,
        };
        let json = serde_json::to_value(&qr).expect("serialize qr");
        assert_eq!(
            json,
            serde_json::json!({
                "event": "auth.qr",
                "payload": { "qr_data": "2@abc", "timeout": 60 }
            })
        );

        let snap = AuthSnapshot::Ready {
            phone: "5215512345678".to_string(),
            push_name: "Tester".to_string(),
        };
        assert_eq!(
            serde_json::to_value(&snap).expect("serialize snapshot"),
            serde_json::json!({
                "status": "ready",
                "phone": "5215512345678",
                "push_name": "Tester"
            })
        );

        let cmd_json = r#"{"event":"message.send","payload":{"chat_id":"52155@s.whatsapp.net","text":"Hola","reply_to":null}}"#;
        let cmd: ClientCommand = serde_json::from_str(cmd_json).expect("deserialize cmd");
        assert_eq!(
            cmd,
            ClientCommand::MessageSend {
                chat_id: "52155@s.whatsapp.net".to_string(),
                text: "Hola".to_string(),
                reply_to: None,
            }
        );

        let media_cmd = ClientCommand::SendMedia {
            chat_id: "52155@s.whatsapp.net".to_string(),
            file_name: "photo.png".to_string(),
            mime_type: "image/png".to_string(),
            bytes: vec![1, 2, 3],
            caption: Some("Look!".to_string()),
        };
        let roundtrip: ClientCommand =
            serde_json::from_value(serde_json::to_value(&media_cmd).expect("serialize media"))
                .expect("deserialize media");
        assert_eq!(roundtrip, media_cmd);

        let logout_val = serde_json::to_value(ClientCommand::Logout).expect("serialize logout");
        assert_eq!(logout_val, serde_json::json!({ "event": "auth.logout" }));
    }
}
