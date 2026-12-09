use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{RwLock, broadcast, mpsc};
use tokio::task::JoinHandle;
use tracing::{debug, error, info, warn};
use whatsapp_rust::UploadOptions;
use whatsapp_rust::media::{self, DocumentOptions, ImageOptions};
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore::download::MediaType;
use whatsapp_rust::wacore::store::DevicePropsOverride;
use whatsapp_rust::wacore::types::presence::{ChatActivity, PresenceStatus, ReceiptType};
use whatsapp_rust::wacore_binary::JidExt as _;
use whatsapp_rust::waproto::protobuf::MessageField;
use whatsapp_rust::waproto::whatsapp as wa;

use crate::db::Database;
use crate::events::{AuthSnapshot, ClientCommand, MessagePayload, ServerEvent};

const SUBSCRIBED_EVENTS: &[EventKind] = &[
    EventKind::PairingQrCode,
    EventKind::PairingQrCodesExhausted,
    EventKind::PairSuccess,
    EventKind::PairError,
    EventKind::Connected,
    EventKind::Disconnected,
    EventKind::LoggedOut,
    EventKind::ConnectFailure,
    EventKind::StreamReplaced,
    EventKind::StreamError,
    EventKind::SelfPushNameUpdated,
    EventKind::Messages,
    EventKind::HistorySync,
    EventKind::Receipt,
    EventKind::ServerAck,
    EventKind::ChatPresence,
    EventKind::Presence,
    EventKind::ContactUpdate,
];

/// Spawns the native `whatsapp-rust` engine in an independent Tokio task, wiring
/// QR/pairing events, live messages, history sync, receipts, presence, media uploads,
/// logout/re-pairing, and outbound `ClientCommand` dispatch against SQLite and Tauri IPC.
pub fn spawn_wa_engine(
    db: Database,
    session_db_path: PathBuf,
    event_tx: broadcast::Sender<ServerEvent>,
    mut cmd_rx: mpsc::Receiver<ClientCommand>,
    auth_state: Arc<RwLock<AuthSnapshot>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        if let Some(parent) = session_db_path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(err) = std::fs::create_dir_all(parent) {
                    error!(
                        error = %err,
                        path = %parent.display(),
                        "Failed to create directory for WhatsApp session store"
                    );
                    let _ = event_tx.send(ServerEvent::ConnectionState {
                        status: "error".to_string(),
                        detail: Some(format!("Failed to create session directory: {err}")),
                    });
                    return;
                }
            }
        }

        let session_db_str = session_db_path.to_string_lossy().into_owned();

        let _ = event_tx.send(ServerEvent::ConnectionState {
            status: "connecting".to_string(),
            detail: Some("Opening WhatsApp session store...".to_string()),
        });

        let mut store = match SqliteStore::open(&session_db_str).await {
            Ok(store) => store,
            Err(err) => {
                error!(
                    error = %err,
                    path = %session_db_str,
                    "Failed to open WhatsApp SQLite session store"
                );
                let _ = event_tx.send(ServerEvent::ConnectionState {
                    status: "error".to_string(),
                    detail: Some(format!("Session store error: {err}")),
                });
                return;
            }
        };
        info!(path = %session_db_str, "WhatsApp SQLite session store ready");

        'session: loop {
            let db_for_events = db.clone();
            let tx_for_events = event_tx.clone();
            let auth_for_events = Arc::clone(&auth_state);

            let device_props = DevicePropsOverride::new()
                .with_os("Windows")
                .with_platform_type(wa::device_props::PlatformType::CHROME);

            let bot = match Bot::builder()
                .with_backend(store.clone())
                .with_device_props(device_props)
                .with_event_delivery(EventDelivery::Ordered { capacity: 512 })
                .on_event_for(SUBSCRIBED_EVENTS, move |event, client| {
                    let db = db_for_events.clone();
                    let event_tx = tx_for_events.clone();
                    let auth_state = Arc::clone(&auth_for_events);
                    async move {
                        handle_wa_event(event, client, &db, &event_tx, &auth_state).await;
                    }
                })
                .build()
                .await
            {
                Ok(bot) => bot,
                Err(err) => {
                    error!(error = %err, "Failed to build whatsapp-rust Bot");
                    let _ = event_tx.send(ServerEvent::ConnectionState {
                        status: "error".to_string(),
                        detail: Some(format!("Failed to build WhatsApp engine: {err}")),
                    });
                    return;
                }
            };

            let mut bot_handle = bot.spawn();
            let client = bot_handle.client();
            info!("WhatsApp engine background task started");

            loop {
                tokio::select! {
                    outcome = &mut bot_handle => {
                        info!(?outcome, "WhatsApp engine run loop terminated");
                        let _ = event_tx.send(ServerEvent::ConnectionState {
                            status: "offline".to_string(),
                            detail: Some(format!("Engine stopped: {outcome:?}")),
                        });

                        // Keep command channel alive and auto-restart session after a short backoff
                        // (e.g., if pairing QR codes expired or a remote disconnect finished the run).
                        tokio::select! {
                            () = tokio::time::sleep(Duration::from_secs(3)) => {
                                continue 'session;
                            }
                            maybe_cmd = cmd_rx.recv() => {
                                match maybe_cmd {
                                    Some(ClientCommand::Logout) => {
                                        reset_session_store(&mut store).await;
                                        *auth_state.write().await = AuthSnapshot::Connecting;
                                        let _ = event_tx.send(ServerEvent::ConnectionState {
                                            status: "logged_out".to_string(),
                                            detail: Some("Logged out by user".to_string()),
                                        });
                                        continue 'session;
                                    }
                                    Some(_) => {
                                        let _ = event_tx.send(ServerEvent::ConnectionState {
                                            status: "offline".to_string(),
                                            detail: Some("WhatsApp engine is restarting...".to_string()),
                                        });
                                        continue 'session;
                                    }
                                    None => {
                                        info!("ClientCommand channel closed while engine offline; exiting");
                                        break 'session;
                                    }
                                }
                            }
                        }
                    }
                    maybe_cmd = cmd_rx.recv() => {
                        match maybe_cmd {
                            Some(ClientCommand::Logout) => {
                                info!("Processing user logout command...");
                                let logout_report = client.logout().await;
                                info!(
                                    deregistration = ?logout_report.deregistration,
                                    "WhatsApp client logout finished"
                                );
                                let _ = tokio::time::timeout(Duration::from_secs(5), &mut bot_handle).await;

                                reset_session_store(&mut store).await;
                                *auth_state.write().await = AuthSnapshot::Connecting;
                                let _ = event_tx.send(ServerEvent::ConnectionState {
                                    status: "logged_out".to_string(),
                                    detail: Some("Logged out by user".to_string()),
                                });
                                continue 'session;
                            }
                            Some(cmd) => {
                                handle_client_command(cmd, &client, &db, &event_tx).await;
                            }
                            None => {
                                info!("ClientCommand channel closed; shutting down WhatsApp engine gracefully...");
                                let report = bot_handle.shutdown().await;
                                info!(is_clean = report.is_clean(), "WhatsApp engine shutdown complete");
                                break 'session;
                            }
                        }
                    }
                }
            }
        }
    })
}

async fn reset_session_store(store: &mut SqliteStore) {
    match store.database().reset_device(store.device_id()).await {
        Ok(fresh_store) => {
            *store = fresh_store;
            info!("Reset WhatsApp session store credentials for fresh pairing");
        }
        Err(err) => {
            debug!(
                error = %err,
                "Session store reset_device returned (device may not be provisioned yet)"
            );
        }
    }
}

async fn handle_wa_event(
    event: Arc<Event>,
    client: Arc<Client>,
    db: &Database,
    event_tx: &broadcast::Sender<ServerEvent>,
    auth_state: &Arc<RwLock<AuthSnapshot>>,
) {
    match &*event {
        Event::PairingQrCode(qr) => {
            let timeout = qr.timeout.as_secs().max(1);
            let qr_data = qr.code.clone();
            info!(timeout_secs = timeout, "WhatsApp pairing QR code generated");

            *auth_state.write().await = AuthSnapshot::Qr {
                qr_data: qr_data.clone(),
                timeout,
            };

            let _ = event_tx.send(ServerEvent::AuthQr { qr_data, timeout });
            let _ = event_tx.send(ServerEvent::ConnectionState {
                status: "qr_ready".to_string(),
                detail: None,
            });
        }

        Event::PairingQrCodesExhausted(_) => {
            warn!("WhatsApp pairing QR codes exhausted; awaiting fresh connection");
            let _ = event_tx.send(ServerEvent::ConnectionState {
                status: "reconnecting".to_string(),
                detail: Some("QR code expired; refreshing pairing session...".to_string()),
            });
        }

        Event::PairSuccess(pair) => {
            let phone = pair.id.user.to_string();
            let push_name = resolve_push_name(&client, Some(pair.business_name.as_str()));
            info!(phone = %phone, push_name = %push_name, "WhatsApp device pairing succeeded");

            *auth_state.write().await = AuthSnapshot::Ready {
                phone: phone.clone(),
                push_name: push_name.clone(),
            };

            let _ = event_tx.send(ServerEvent::AuthReady { phone, push_name });
            let _ = event_tx.send(ServerEvent::ConnectionState {
                status: "connected".to_string(),
                detail: Some("Device paired".to_string()),
            });
        }

        Event::PairError(err) => {
            error!(error = %err.error, "WhatsApp pairing error");
            let _ = event_tx.send(ServerEvent::ConnectionState {
                status: "pairing_error".to_string(),
                detail: Some(err.error.clone()),
            });
        }

        Event::Connected(_) => {
            let phone = resolve_account_phone(&client);
            let push_name = resolve_push_name(&client, None);
            info!(phone = %phone, push_name = %push_name, "WhatsApp session connected and authenticated");

            *auth_state.write().await = AuthSnapshot::Ready {
                phone: phone.clone(),
                push_name: push_name.clone(),
            };

            let _ = event_tx.send(ServerEvent::AuthReady { phone, push_name });
            let _ = event_tx.send(ServerEvent::ConnectionState {
                status: "connected".to_string(),
                detail: None,
            });
        }

        Event::SelfPushNameUpdated(update) => {
            let phone = resolve_account_phone(&client);
            let push_name = if update.new_name.trim().is_empty() {
                resolve_push_name(&client, None)
            } else {
                update.new_name.clone()
            };
            if client.is_logged_in() {
                *auth_state.write().await = AuthSnapshot::Ready {
                    phone: phone.clone(),
                    push_name: push_name.clone(),
                };
                let _ = event_tx.send(ServerEvent::AuthReady { phone, push_name });
            }
        }

        Event::Disconnected(disc) => {
            debug!(reason = ?disc.reason, "WhatsApp transport disconnected");
            if !client.is_logged_in() {
                *auth_state.write().await = AuthSnapshot::Connecting;
            }
            let _ = event_tx.send(ServerEvent::ConnectionState {
                status: "reconnecting".to_string(),
                detail: Some(format!("{:?}", disc.reason)),
            });
        }

        Event::LoggedOut(info) => {
            warn!(reason = ?info.reason, "WhatsApp session was logged out");
            *auth_state.write().await = AuthSnapshot::Connecting;
            let _ = event_tx.send(ServerEvent::ConnectionState {
                status: "logged_out".to_string(),
                detail: Some(format!("{:?}", info.reason)),
            });
        }

        Event::ConnectFailure(fail) => {
            warn!(reason = ?fail.reason, message = ?fail.message, "WhatsApp connection failure");
            let detail = fail
                .message
                .clone()
                .unwrap_or_else(|| format!("{:?}", fail.reason));
            let _ = event_tx.send(ServerEvent::ConnectionState {
                status: "reconnecting".to_string(),
                detail: Some(detail),
            });
        }

        Event::StreamReplaced(_) => {
            warn!("WhatsApp stream replaced by another session");
            let _ = event_tx.send(ServerEvent::ConnectionState {
                status: "stream_replaced".to_string(),
                detail: Some("Session opened in another window/client".to_string()),
            });
        }

        Event::StreamError(err) => {
            warn!(code = %err.code, "WhatsApp stream error");
            let _ = event_tx.send(ServerEvent::ConnectionState {
                status: "reconnecting".to_string(),
                detail: Some(format!("Stream error {}", err.code)),
            });
        }

        Event::Messages(batch) => {
            for inbound in batch.iter() {
                process_inbound_message(inbound, db, event_tx).await;
            }
        }

        Event::HistorySync(lazy_sync) => {
            let sync_clone = (**lazy_sync).clone();
            let db_clone = db.clone();
            let tx_clone = event_tx.clone();
            let own_phone = resolve_account_phone(&client);
            tokio::spawn(async move {
                ingest_history_sync(sync_clone, own_phone, db_clone, tx_clone).await;
            });
        }

        Event::Receipt(receipt) => {
            if let Some(status) = map_receipt_status(&receipt.r#type) {
                for msg_id in &receipt.message_ids {
                    if let Err(err) = db.update_message_status(msg_id.as_str(), status).await {
                        warn!(error = %err, msg_id = %msg_id, "Failed to update receipt status in DB");
                    }
                    let _ = event_tx.send(ServerEvent::MessageAck {
                        msg_id: msg_id.to_string(),
                        status: status.to_string(),
                    });
                }
            }
        }

        Event::ServerAck(ack) => {
            if ack.class.as_deref() == Some("message") {
                let status = if ack.error.is_some() { "failed" } else { "sent" };
                if ack.error.is_some() {
                    let _ = db.update_message_status(&ack.id, status).await;
                }
                let _ = event_tx.send(ServerEvent::MessageAck {
                    msg_id: ack.id.clone(),
                    status: status.to_string(),
                });
            }
        }

        Event::ChatPresence(cp) => {
            if cp.source.chat.is_status_broadcast() {
                return;
            }
            let chat_id = cp.source.chat.to_non_ad_string();
            let state = match cp.state {
                ChatActivity::Typing => "composing",
                ChatActivity::RecordingAudio => "recording",
                ChatActivity::Idle => "paused",
                _ => "paused",
            };
            let _ = event_tx.send(ServerEvent::ChatPresence {
                chat_id,
                state: state.to_string(),
            });
        }

        Event::Presence(p) => {
            if p.from.is_status_broadcast() {
                return;
            }
            let chat_id = p.from.to_non_ad_string();
            let state = match p.status {
                PresenceStatus::Available => "online",
                PresenceStatus::Unavailable => "offline",
                _ => "offline",
            };
            let _ = event_tx.send(ServerEvent::ChatPresence {
                chat_id,
                state: state.to_string(),
            });
        }

        Event::ContactUpdate(contact_upd) => {
            if contact_upd.jid.is_status_broadcast() {
                return;
            }
            let name = contact_upd
                .action
                .full_name
                .as_deref()
                .or(contact_upd.action.first_name.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let Some(contact_name) = name {
                let chat_id = contact_upd.jid.to_non_ad_string();
                let _ = db.upsert_chat(&chat_id, contact_name, None, 0, false).await;
            }
        }

        _ => {}
    }
}

async fn process_inbound_message(
    inbound: &InboundMessage,
    db: &Database,
    event_tx: &broadcast::Sender<ServerEvent>,
) {
    let info = &inbound.info;
    if info.is_status_stanza || info.source.chat.is_status_broadcast() {
        return;
    }

    let Some((msg_type, body, reply_to_id)) = extract_message_content(&inbound.message) else {
        debug!(id = %info.id, "Skipping non-displayable protocol/empty message");
        return;
    };

    let chat_id = info.source.chat.to_non_ad_string();
    let sender_id = info.source.sender.to_non_ad_string();
    let from_me = info.source.is_from_me;
    let sender_name = (!info.push_name.trim().is_empty()).then(|| info.push_name.to_string());
    let timestamp = info.timestamp.as_secs();
    let status = if from_me { "sent" } else { "delivered" }.to_string();

    let chat_name = if !from_me && !info.source.is_group && !info.source.chat.is_group() {
        sender_name.as_deref().unwrap_or(&chat_id)
    } else {
        &chat_id
    };

    if let Err(err) = db
        .upsert_chat(&chat_id, chat_name, Some(&body), timestamp, !from_me)
        .await
    {
        error!(error = %err, chat_id = %chat_id, "Failed to upsert chat for inbound message");
    }

    let payload = MessagePayload {
        id: info.id.to_string(),
        chat_id: chat_id.clone(),
        sender_id,
        sender_name,
        from_me,
        body,
        timestamp,
        status,
    };

    if let Err(err) = db
        .insert_message(&payload, msg_type, reply_to_id.as_deref())
        .await
    {
        error!(error = %err, msg_id = %payload.id, "Failed to persist inbound message");
    }

    let _ = event_tx.send(ServerEvent::MessageNew {
        chat_id,
        msg: payload,
    });
}

async fn ingest_history_sync(
    lazy_sync: whatsapp_rust::wacore::types::events::LazyHistorySync,
    own_phone: String,
    db: Database,
    event_tx: broadcast::Sender<ServerEvent>,
) {
    let parsed = tokio::task::spawn_blocking(move || {
        let mut stream = lazy_sync.stream();
        let mut conversations = Vec::new();
        loop {
            match stream.next_conversation() {
                Ok(Some(conv)) => conversations.push(conv),
                Ok(None) => break,
                Err(err) => {
                    warn!(error = %err, "HistorySync stream stopped early");
                    break;
                }
            }
        }
        let pushnames = stream
            .remainder()
            .ok()
            .map(|rem| rem.pushnames)
            .unwrap_or_default();
        (conversations, pushnames)
    })
    .await;

    let Ok((conversations, pushnames)) = parsed else {
        return;
    };

    for pn_entry in &pushnames {
        let Some(raw_id) = pn_entry.id.as_deref() else {
            continue;
        };
        if let Some(name) = pn_entry
            .pushname
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let jid_str = normalize_jid_string(raw_id);
            if !jid_str.is_empty() && jid_str != "status@broadcast" {
                let _ = db.upsert_chat(&jid_str, name, None, 0, false).await;
            }
        }
    }

    let mut imported_chats = 0usize;
    let mut imported_msgs = 0usize;

    for conv in conversations {
        let chat_id = normalize_jid_string(&conv.id);
        if chat_id.is_empty() || chat_id == "status@broadcast" {
            continue;
        }

        let conv_name = conv
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&chat_id);
        let conv_ts = conv
            .last_msg_timestamp
            .or(conv.conversation_timestamp)
            .map(|t| t as i64)
            .unwrap_or(0);

        let mut latest_preview: Option<String> = None;
        let mut latest_ts: i64 = conv_ts;

        // Import up to the 30 most recent messages per conversation for fast initial UX.
        for hist_msg in conv.messages.iter().take(30) {
            let Some(web_msg) = hist_msg.message.as_option() else {
                continue;
            };
            let Some(proto_msg) = web_msg.message.as_option() else {
                continue;
            };
            let Some((msg_type, body, reply_to_id)) = extract_message_content(proto_msg) else {
                continue;
            };
            let Some(key) = web_msg.key.as_option() else {
                continue;
            };
            let Some(msg_id) = key.id.as_deref().filter(|s| !s.is_empty()) else {
                continue;
            };

            let from_me = key.from_me.unwrap_or(false);
            let ts = web_msg
                .message_timestamp
                .map(|t| t as i64)
                .unwrap_or(conv_ts);

            if ts >= latest_ts || latest_preview.is_none() {
                latest_ts = latest_ts.max(ts);
                latest_preview = Some(body.clone());
            }

            let sender_id = if from_me {
                if own_phone.is_empty() {
                    "me".to_string()
                } else {
                    format!("{own_phone}@s.whatsapp.net")
                }
            } else {
                key.participant
                    .as_deref()
                    .or(web_msg.participant.as_deref())
                    .map(normalize_jid_string)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| chat_id.clone())
            };

            let sender_name = web_msg
                .push_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);

            let payload = MessagePayload {
                id: msg_id.to_string(),
                chat_id: chat_id.clone(),
                sender_id,
                sender_name,
                from_me,
                body,
                timestamp: ts,
                status: if from_me { "read" } else { "delivered" }.to_string(),
            };

            if db
                .insert_message(&payload, msg_type, reply_to_id.as_deref())
                .await
                .is_ok()
            {
                imported_msgs += 1;
            }
        }

        if db
            .upsert_chat(
                &chat_id,
                conv_name,
                latest_preview.as_deref(),
                latest_ts,
                false,
            )
            .await
            .is_ok()
        {
            imported_chats += 1;
        }
    }

    if imported_chats > 0 {
        info!(
            imported_chats,
            imported_msgs, "Imported WhatsApp history sync chunk into SQLite"
        );
        // Emit ConnectionState so connected Tauri UI views refresh chats.
        let _ = event_tx.send(ServerEvent::ConnectionState {
            status: "connected".to_string(),
            detail: Some(format!("Synced {imported_chats} chats")),
        });
    }
}

async fn handle_client_command(
    cmd: ClientCommand,
    client: &Arc<Client>,
    db: &Database,
    event_tx: &broadcast::Sender<ServerEvent>,
) {
    match cmd {
        ClientCommand::MessageSend {
            chat_id,
            text,
            reply_to,
        } => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                warn!(chat_id = %chat_id, "Ignoring empty outbound message.send command");
                return;
            }

            if !client.is_logged_in() {
                warn!(
                    chat_id = %chat_id,
                    "Cannot send WhatsApp message yet: client is not logged in"
                );
                let _ = event_tx.send(ServerEvent::ConnectionState {
                    status: "unauthenticated".to_string(),
                    detail: Some("Cannot send message before pairing completes".to_string()),
                });
                return;
            }

            let Some(target_jid) = parse_target_jid(&chat_id) else {
                warn!(chat_id = %chat_id, "Invalid target JID in message.send command");
                return;
            };

            let clean_reply = reply_to
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);

            let proto_msg = if let Some(ref reply_id) = clean_reply {
                let ctx = build_reply_context(db, &target_jid, reply_id).await;
                wa::Message::text_with_context(trimmed, ctx)
            } else {
                wa::Message::text(trimmed)
            };

            send_and_persist_message(
                client,
                db,
                event_tx,
                target_jid,
                proto_msg,
                trimmed.to_string(),
                "text",
                clean_reply.as_deref(),
            )
            .await;
        }

        ClientCommand::SendMedia {
            chat_id,
            file_name,
            mime_type,
            bytes,
            caption,
        } => {
            if bytes.is_empty() {
                warn!(chat_id = %chat_id, "Ignoring empty outbound media.send command");
                return;
            }

            if !client.is_logged_in() {
                warn!(
                    chat_id = %chat_id,
                    "Cannot upload WhatsApp media yet: client is not logged in"
                );
                let _ = event_tx.send(ServerEvent::ConnectionState {
                    status: "unauthenticated".to_string(),
                    detail: Some("Cannot upload media before pairing completes".to_string()),
                });
                return;
            }

            let Some(target_jid) = parse_target_jid(&chat_id) else {
                warn!(chat_id = %chat_id, "Invalid target JID in media.send command");
                return;
            };

            let clean_caption = caption
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);

            let effective_mime = {
                let m = mime_type.trim();
                if m.is_empty() {
                    "application/octet-stream"
                } else {
                    m
                }
            };
            let effective_name = {
                let n = file_name.trim();
                if n.is_empty() { "Document" } else { n }
            };

            let is_image = effective_mime.starts_with("image/");
            let media_type = if is_image {
                MediaType::Image
            } else {
                MediaType::Document
            };

            let upload = match tokio::time::timeout(
                Duration::from_secs(60),
                client.upload(bytes, media_type, UploadOptions::default()),
            )
            .await
            {
                Ok(Ok(upload)) => upload,
                Ok(Err(err)) => {
                    error!(
                        error = %err,
                        chat_id = %chat_id,
                        file_name = %effective_name,
                        "Failed to upload media to WhatsApp CDN"
                    );
                    return;
                }
                Err(_) => {
                    error!(
                        chat_id = %chat_id,
                        file_name = %effective_name,
                        "Timed out uploading media to WhatsApp CDN after 60s"
                    );
                    return;
                }
            };

            let (proto_msg, msg_kind, display_body) =
                build_media_message_parts(upload, is_image, effective_mime, effective_name, clean_caption.as_deref());

            send_and_persist_message(
                client,
                db,
                event_tx,
                target_jid,
                proto_msg,
                display_body,
                msg_kind,
                None,
            )
            .await;
        }

        ClientCommand::Logout => {
            debug!("Logout command handled by outer session supervisor");
        }
    }
}

fn build_media_message_parts(
    upload: whatsapp_rust::upload::UploadResponse,
    is_image: bool,
    effective_mime: &str,
    effective_name: &str,
    caption: Option<&str>,
) -> (wa::Message, &'static str, String) {
    if is_image {
        let mut opts = ImageOptions::default().with_mimetype(effective_mime);
        if let Some(cap) = caption {
            opts = opts.with_caption(cap);
        }
        let body = match caption {
            Some(cap) => format!("📷 {cap}"),
            None => "📷 Photo".to_string(),
        };
        (media::image_message(upload, opts), "image", body)
    } else {
        let mut opts = DocumentOptions::default()
            .with_mimetype(effective_mime)
            .with_file_name(effective_name)
            .with_title(effective_name);
        if let Some(cap) = caption {
            opts = opts.with_caption(cap);
        }
        let body = match caption {
            Some(cap) => format!("📄 {effective_name} — {cap}"),
            None => format!("📄 {effective_name}"),
        };
        (media::document_message(upload, opts), "document", body)
    }
}

#[allow(clippy::too_many_arguments)]
async fn send_and_persist_message(
    client: &Arc<Client>,
    db: &Database,
    event_tx: &broadcast::Sender<ServerEvent>,
    target_jid: Jid,
    proto_msg: wa::Message,
    display_body: String,
    msg_kind: &str,
    reply_to_id: Option<&str>,
) {
    let chat_label = target_jid.to_non_ad_string();
    match tokio::time::timeout(
        Duration::from_secs(30),
        client.send_message(target_jid.clone(), proto_msg),
    )
    .await
    {
        Ok(Ok(sent)) => {
            let canonical_chat_id = target_jid.to_non_ad_string();
            let sender_id = client
                .pn()
                .map(|j| j.to_non_ad_string())
                .unwrap_or_else(|| "me".to_string());
            let push_name = client.push_name();
            let sender_name = (!push_name.trim().is_empty()).then_some(push_name);
            let timestamp = chrono::Utc::now().timestamp();

            let payload = MessagePayload {
                id: sent.message_id.to_string(),
                chat_id: canonical_chat_id.clone(),
                sender_id,
                sender_name,
                from_me: true,
                body: display_body.clone(),
                timestamp,
                status: "sent".to_string(),
            };

            if let Err(err) = db
                .upsert_chat(
                    &canonical_chat_id,
                    &canonical_chat_id,
                    Some(&display_body),
                    timestamp,
                    false,
                )
                .await
            {
                warn!(error = %err, chat_id = %canonical_chat_id, "Failed to upsert chat after send");
            }

            if let Err(err) = db.insert_message(&payload, msg_kind, reply_to_id).await {
                warn!(error = %err, msg_id = %payload.id, "Failed to persist outbound message");
            }

            let _ = event_tx.send(ServerEvent::MessageNew {
                chat_id: canonical_chat_id,
                msg: payload,
            });
        }
        Ok(Err(err)) => {
            error!(error = %err, chat_id = %chat_label, "Failed to send WhatsApp message");
        }
        Err(_) => {
            error!(chat_id = %chat_label, "Timed out sending WhatsApp message after 30s");
        }
    }
}

async fn build_reply_context(db: &Database, target_jid: &Jid, reply_id: &str) -> wa::ContextInfo {
    let mut ctx = wa::ContextInfo::default();
    ctx.stanza_id = Some(reply_id.to_string());

    if let Ok(Some((sender_id, body))) = sqlx::query_as::<_, (String, String)>(
        "SELECT sender_id, body FROM messages WHERE id = ?1 LIMIT 1",
    )
    .bind(reply_id)
    .fetch_optional(db.pool())
    .await
    {
        if !sender_id.is_empty() && sender_id != "me" {
            ctx.participant = Some(sender_id);
        } else if target_jid.is_group() {
            // Leave participant unset if unknown for self in group; stanza_id still links quote.
        }
        ctx.quoted_message = MessageField::some(wa::Message::text(body));
    }

    ctx
}

fn extract_message_content(msg: &wa::Message) -> Option<(&'static str, String, Option<String>)> {
    let base = msg.get_base_message();
    let reply_to_id = base
        .context_info()
        .and_then(|ctx| ctx.stanza_id.as_deref())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    if let Some(text) = base.text_content() {
        return Some(("text", text.to_string(), reply_to_id));
    }

    if let Some(img) = base.image_message.as_option() {
        let body = img
            .caption
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|c| format!("📷 {c}"))
            .unwrap_or_else(|| "📷 Photo".to_string());
        return Some(("image", body, reply_to_id));
    }

    if let Some(vid) = base.video_message.as_option() {
        let body = vid
            .caption
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|c| format!("🎥 {c}"))
            .unwrap_or_else(|| "🎥 Video".to_string());
        return Some(("video", body, reply_to_id));
    }

    if let Some(aud) = base.audio_message.as_option() {
        let is_ptt = aud.ptt.unwrap_or(false);
        let secs = aud.seconds.unwrap_or(0);
        let body = if is_ptt {
            if secs > 0 {
                format!("🎤 Voice message ({secs}s)")
            } else {
                "🎤 Voice message".to_string()
            }
        } else {
            "🎵 Audio".to_string()
        };
        return Some((if is_ptt { "ptt" } else { "audio" }, body, reply_to_id));
    }

    if let Some(doc) = base.document_message.as_option() {
        let name = doc
            .file_name
            .as_deref()
            .or(doc.title.as_deref())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Document");
        let body = match doc.caption.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(caption) => format!("📄 {name} — {caption}"),
            None => format!("📄 {name}"),
        };
        return Some(("document", body, reply_to_id));
    }

    if base.sticker_message.is_set() {
        return Some(("sticker", "💟 Sticker".to_string(), reply_to_id));
    }

    if let Some(loc) = base.location_message.as_option() {
        let label = loc
            .name
            .as_deref()
            .or(loc.address.as_deref())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Location");
        return Some(("location", format!("📍 {label}"), reply_to_id));
    }

    if let Some(contact) = base.contact_message.as_option() {
        let name = contact
            .display_name
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Contact");
        return Some(("contact", format!("👤 {name}"), reply_to_id));
    }

    if let Some(react) = base.reaction_message.as_option() {
        let emoji = react.text.as_deref().unwrap_or("").trim();
        if !emoji.is_empty() {
            let target = react
                .key
                .as_option()
                .and_then(|k| k.id.clone())
                .or(reply_to_id);
            return Some(("reaction", format!("Reacted {emoji}"), target));
        }
    }

    None
}

fn map_receipt_status(receipt_type: &ReceiptType) -> Option<&'static str> {
    match receipt_type {
        ReceiptType::Delivered => Some("delivered"),
        ReceiptType::Read | ReceiptType::ReadSelf => Some("read"),
        ReceiptType::Played | ReceiptType::PlayedSelf => Some("played"),
        ReceiptType::Sent | ReceiptType::Sender => Some("sent"),
        ReceiptType::ServerError => Some("failed"),
        _ => None,
    }
}

fn resolve_account_phone(client: &Client) -> String {
    client
        .pn()
        .map(|j| j.user.to_string())
        .or_else(|| client.lid().map(|j| j.user.to_string()))
        .unwrap_or_default()
}

fn resolve_push_name(client: &Client, fallback_business: Option<&str>) -> String {
    let push = client.push_name();
    if !push.trim().is_empty() {
        return push;
    }
    if let Some(biz) = fallback_business.map(str::trim).filter(|s| !s.is_empty()) {
        return biz.to_string();
    }
    "WhatsApp User".to_string()
}

fn parse_target_jid(raw: &str) -> Option<Jid> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains('@') {
        trimmed.parse::<Jid>().ok().map(Jid::into_non_ad)
    } else {
        let digits: String = trimmed.chars().filter(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            None
        } else {
            Some(Jid::pn(digits))
        }
    }
}

fn normalize_jid_string(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    match trimmed.parse::<Jid>() {
        Ok(jid) => jid.to_non_ad_string(),
        Err(_) => trimmed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_jid_parsing_normalizes_phones_and_devices() {
        let from_digits = parse_target_jid("+52 1 55 1234 5678").expect("digits jid");
        assert_eq!(
            from_digits.to_non_ad_string(),
            "5215512345678@s.whatsapp.net"
        );

        let from_ad = parse_target_jid("5215512345678:12@s.whatsapp.net").expect("ad jid");
        assert_eq!(from_ad.to_non_ad_string(), "5215512345678@s.whatsapp.net");

        let group = parse_target_jid("120363000000000001@g.us").expect("group jid");
        assert_eq!(group.to_non_ad_string(), "120363000000000001@g.us");
    }

    #[test]
    fn extract_text_and_quoted_reply() {
        let mut ctx = wa::ContextInfo::default();
        ctx.stanza_id = Some("orig-msg-42".to_string());
        let msg = wa::Message::text_with_context("Hello world", ctx);

        let (kind, body, reply_to) = extract_message_content(&msg).expect("content");
        assert_eq!(kind, "text");
        assert_eq!(body, "Hello world");
        assert_eq!(reply_to.as_deref(), Some("orig-msg-42"));
    }
}
