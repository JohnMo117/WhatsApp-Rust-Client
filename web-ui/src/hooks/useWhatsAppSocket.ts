import { useCallback, useEffect, useRef, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import type {
  AuthReadyPayload,
  AuthSnapshot,
  BackendHealth,
  ChatSummary,
  ConnectionStatePayload,
  HealthResponse,
  MessagePayload,
  QrState,
  ServerEvent,
  WsStatus,
} from '../types';

function normalizeTimestamp(ts: unknown): number {
  if (typeof ts === 'number' && Number.isFinite(ts)) {
    // Normalize ms timestamps to seconds if needed
    return ts > 1_000_000_000_000 ? Math.floor(ts / 1000) : ts;
  }
  if (typeof ts === 'string' && ts.trim() !== '') {
    const asNum = Number(ts);
    if (Number.isFinite(asNum)) {
      return asNum > 1_000_000_000_000 ? Math.floor(asNum / 1000) : asNum;
    }
    const parsed = Date.parse(ts);
    if (!Number.isNaN(parsed)) {
      return Math.floor(parsed / 1000);
    }
  }
  return Math.floor(Date.now() / 1000);
}

function formatFallbackChatName(chatId: string): string {
  const atIndex = chatId.indexOf('@');
  const bare = atIndex > 0 ? chatId.slice(0, atIndex) : chatId;
  if (/^\d{7,15}$/.test(bare)) {
    return `+${bare}`;
  }
  return bare || chatId;
}

function normalizeChatRecord(raw: unknown): ChatSummary | null {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as Record<string, unknown>;
  const id =
    (typeof r.id === 'string' && r.id) ||
    (typeof r.chat_id === 'string' && r.chat_id) ||
    '';
  if (!id) return null;

  const name =
    (typeof r.name === 'string' && r.name.trim()) ||
    (typeof r.title === 'string' && r.title.trim()) ||
    (typeof r.push_name === 'string' && r.push_name.trim()) ||
    formatFallbackChatName(id);

  const lastMessage =
    typeof r.last_message_preview === 'string'
      ? r.last_message_preview
      : typeof r.last_message === 'string'
        ? r.last_message
        : typeof r.last_message_body === 'string'
          ? r.last_message_body
          : typeof r.preview === 'string'
            ? r.preview
            : null;

  const rawTs = r.last_message_ts ?? r.last_timestamp ?? r.updated_at ?? r.timestamp;
  const lastTimestamp = rawTs != null ? normalizeTimestamp(rawTs) : null;

  const unreadCount =
    typeof r.unread_count === 'number' && Number.isFinite(r.unread_count)
      ? r.unread_count
      : 0;

  return {
    id,
    name,
    last_message: lastMessage,
    last_timestamp: lastTimestamp,
    unread_count: unreadCount,
    last_from_me: typeof r.last_from_me === 'boolean' ? r.last_from_me : undefined,
    last_status: typeof r.last_status === 'string' ? r.last_status : null,
  };
}

function normalizeMessageRecord(raw: unknown): MessagePayload | null {
  if (!raw || typeof raw !== 'object') return null;
  const r = raw as Record<string, unknown>;
  const id = typeof r.id === 'string' ? r.id : '';
  const chat_id = typeof r.chat_id === 'string' ? r.chat_id : '';
  if (!id || !chat_id) return null;

  return {
    id,
    chat_id,
    sender_id: typeof r.sender_id === 'string' ? r.sender_id : '',
    sender_name: typeof r.sender_name === 'string' ? r.sender_name : null,
    from_me: Boolean(r.from_me),
    body: typeof r.body === 'string' ? r.body : '',
    timestamp: normalizeTimestamp(r.timestamp),
    status: typeof r.status === 'string' ? r.status : 'sent',
  };
}

function sortChats(chats: ChatSummary[]): ChatSummary[] {
  return [...chats].sort((a, b) => (b.last_timestamp ?? 0) - (a.last_timestamp ?? 0));
}

function mergeMessages(existing: MessagePayload[], incoming: MessagePayload[]): MessagePayload[] {
  const byId = new Map<string, MessagePayload>();
  for (const msg of existing) {
    byId.set(msg.id, msg);
  }
  for (const msg of incoming) {
    byId.set(msg.id, msg);
  }
  return Array.from(byId.values()).sort((a, b) => a.timestamp - b.timestamp);
}

function readFileAsBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => {
      if (typeof reader.result !== 'string') {
        reject(new Error('Failed to read file as base64.'));
        return;
      }
      const commaIdx = reader.result.indexOf(',');
      const base64 = commaIdx >= 0 ? reader.result.slice(commaIdx + 1) : reader.result;
      resolve(base64);
    };
    reader.onerror = () => {
      reject(reader.error ?? new Error('Failed to read selected file.'));
    };
    reader.readAsDataURL(file);
  });
}

function notifyIncomingMessage(msg: MessagePayload, chatName?: string): void {
  try {
    if (typeof document === 'undefined' || typeof Notification === 'undefined') {
      return;
    }
    if (!document.hidden && document.hasFocus()) {
      return;
    }

    const title = chatName || msg.sender_name || formatFallbackChatName(msg.chat_id);
    const body = msg.body || 'New message';

    const showNotification = () => {
      try {
        const notification = new Notification(title, {
          body,
          tag: msg.chat_id,
        });
        notification.onclick = () => {
          void (async () => {
            try {
              const appWindow = getCurrentWindow();
              await appWindow.unminimize();
              await appWindow.setFocus();
            } catch {
              // Ignore window focus errors outside Tauri webview
            }
          })();
        };
      } catch {
        // Ignore Notification errors
      }
    };

    if (Notification.permission === 'granted') {
      showNotification();
    } else if (Notification.permission === 'default') {
      void Notification.requestPermission()
        .then((permission) => {
          if (permission === 'granted') {
            showNotification();
          }
        })
        .catch(() => {
          // Ignore permission request errors
        });
    }
  } catch {
    // Ignore notification errors
  }
}

export interface UseWhatsAppSocketResult {
  wsStatus: WsStatus;
  reconnectAttempt: number;
  backendHealth: BackendHealth | null;
  engineStatus: ConnectionStatePayload;
  qrState: QrState | null;
  qrSecondsLeft: number;
  authReady: AuthReadyPayload | null;
  chats: ChatSummary[];
  messagesByChat: Record<string, MessagePayload[]>;
  presenceByChat: Record<string, string>;
  loadingChats: boolean;
  loadingMessagesFor: string | null;
  lastError: string | null;
  setActiveChatTracking: (chatId: string | null) => void;
  loadChatMessages: (chatId: string, force?: boolean, beforeId?: string) => Promise<void>;
  refreshChats: () => Promise<void>;
  ensureChat: (chatId: string, name?: string) => void;
  sendMessage: (chatId: string, text: string, replyTo?: string | null) => boolean;
  uploadMedia: (chatId: string, file: File, caption?: string | null) => Promise<boolean>;
  logout: () => Promise<void>;
  reconnectNow: () => void;
  clearError: () => void;
}

export function useWhatsAppSocket(): UseWhatsAppSocketResult {
  const [wsStatus, setWsStatus] = useState<WsStatus>('connecting');
  const [reconnectAttempt, setReconnectAttempt] = useState<number>(0);
  const [backendHealth, setBackendHealth] = useState<BackendHealth | null>(null);
  const [engineStatus, setEngineStatus] = useState<ConnectionStatePayload>({
    status: 'connecting',
    detail: null,
  });
  const [qrState, setQrState] = useState<QrState | null>(null);
  const [nowMs, setNowMs] = useState<number>(() => Date.now());
  const [authReady, setAuthReady] = useState<AuthReadyPayload | null>(null);
  const [chats, setChats] = useState<ChatSummary[]>([]);
  const [messagesByChat, setMessagesByChat] = useState<Record<string, MessagePayload[]>>({});
  const [presenceByChat, setPresenceByChat] = useState<Record<string, string>>({});
  const [loadingChats, setLoadingChats] = useState<boolean>(false);
  const [loadingMessagesFor, setLoadingMessagesFor] = useState<string | null>(null);
  const [lastError, setLastError] = useState<string | null>(null);

  const unmountedRef = useRef<boolean>(false);
  const wsStatusRef = useRef<WsStatus>('connecting');
  const activeChatRef = useRef<string | null>(null);
  const authReadyRef = useRef<AuthReadyPayload | null>(null);
  const chatsRef = useRef<ChatSummary[]>([]);
  const loadedChatsRef = useRef<Set<string>>(new Set());
  const presenceTimersRef = useRef<Record<string, number>>({});

  useEffect(() => {
    authReadyRef.current = authReady;
  }, [authReady]);

  useEffect(() => {
    wsStatusRef.current = wsStatus;
  }, [wsStatus]);

  useEffect(() => {
    chatsRef.current = chats;
  }, [chats]);

  const clearError = useCallback(() => {
    setLastError(null);
  }, []);

  const checkHealth = useCallback(async (): Promise<boolean> => {
    try {
      const res = await invoke<HealthResponse>('get_health');
      if (unmountedRef.current) return false;
      setBackendHealth({
        ok: true,
        status: res.status,
        checkedAt: Date.now(),
        detail: res.mode,
      });
      setWsStatus('connected');
      setReconnectAttempt(0);
      return true;
    } catch (err) {
      if (unmountedRef.current) return false;
      setBackendHealth({
        ok: false,
        status: 'unreachable',
        checkedAt: Date.now(),
        detail: err instanceof Error ? err.message : 'Tauri IPC error',
      });
      setWsStatus('offline');
      return false;
    }
  }, []);

  const refreshChats = useCallback(async () => {
    setLoadingChats(true);
    try {
      const rawList = await invoke<unknown[]>('get_chats', { limit: 50, offset: 0 });
      if (unmountedRef.current) return;

      const fetched = (Array.isArray(rawList) ? rawList : [])
        .map(normalizeChatRecord)
        .filter((c): c is ChatSummary => c !== null);

      setChats((prev) => {
        const map = new Map<string, ChatSummary>();
        for (const c of prev) {
          map.set(c.id, c);
        }
        for (const c of fetched) {
          const existing = map.get(c.id);
          if (!existing) {
            map.set(c.id, c);
          } else {
            const existingIsNewer =
              (existing.last_timestamp ?? 0) > (c.last_timestamp ?? 0);
            map.set(c.id, {
              ...c,
              name: c.name || existing.name,
              last_message: existingIsNewer ? existing.last_message : c.last_message,
              last_timestamp: existingIsNewer
                ? existing.last_timestamp
                : c.last_timestamp,
              unread_count:
                activeChatRef.current === c.id
                  ? 0
                  : Math.max(existing.unread_count, c.unread_count),
            });
          }
        }
        return sortChats(Array.from(map.values()));
      });
    } catch {
      // Backend might not be ready yet; silent until ready
    } finally {
      if (!unmountedRef.current) {
        setLoadingChats(false);
      }
    }
  }, []);

  const hydrateAuthState = useCallback(async () => {
    try {
      const snapshot = await invoke<AuthSnapshot>('get_auth_state');
      if (unmountedRef.current) return;

      if (snapshot.status === 'qr') {
        const now = Date.now();
        setNowMs(now);
        setAuthReady(null);
        setQrState({
          qr_data: snapshot.qr_data,
          timeout: snapshot.timeout > 0 ? snapshot.timeout : 60,
          receivedAt: now,
        });
        setEngineStatus((prev) =>
          prev.status === 'connected' ? prev : { status: 'qr_ready', detail: null },
        );
      } else if (snapshot.status === 'ready') {
        setAuthReady({ phone: snapshot.phone, push_name: snapshot.push_name });
        setQrState(null);
        setEngineStatus({ status: 'connected', detail: null });
        void refreshChats();
      } else {
        setEngineStatus((prev) =>
          prev.status === 'connected' ? prev : { status: 'connecting', detail: null },
        );
      }
    } catch (err) {
      if (!unmountedRef.current) {
        setLastError(
          err instanceof Error ? err.message : 'Failed to load authentication state.',
        );
      }
    }
  }, [refreshChats]);

  const loadChatMessages = useCallback(
    async (chatId: string, force = false, beforeId?: string) => {
      if (!chatId) return;
      if (!force && !beforeId && loadedChatsRef.current.has(chatId)) {
        return;
      }
      setLoadingMessagesFor(chatId);
      try {
        const args: { chatId: string; limit: number; beforeId?: string } = {
          chatId,
          limit: 50,
        };
        if (beforeId) {
          args.beforeId = beforeId;
        }
        const rawList = await invoke<unknown[]>('get_messages', args);
        if (unmountedRef.current) return;

        const fetched = (Array.isArray(rawList) ? rawList : [])
          .map(normalizeMessageRecord)
          .filter((m): m is MessagePayload => m !== null);

        loadedChatsRef.current.add(chatId);
        setMessagesByChat((prev) => ({
          ...prev,
          [chatId]: mergeMessages(prev[chatId] ?? [], fetched),
        }));
      } catch {
        // Ignore transient IPC errors
      } finally {
        if (!unmountedRef.current) {
          setLoadingMessagesFor((curr) => (curr === chatId ? null : curr));
        }
      }
    },
    [],
  );

  const setActiveChatTracking = useCallback(
    (chatId: string | null) => {
      activeChatRef.current = chatId;
      if (!chatId) return;
      setChats((prev) =>
        prev.map((c) => (c.id === chatId && c.unread_count > 0 ? { ...c, unread_count: 0 } : c)),
      );
      void loadChatMessages(chatId);
    },
    [loadChatMessages],
  );

  const ensureChat = useCallback((chatId: string, name?: string) => {
    const trimmed = chatId.trim();
    if (!trimmed) return;
    const normalizedId = trimmed.includes('@')
      ? trimmed
      : `${trimmed.replace(/[^\d]/g, '')}@s.whatsapp.net`;

    setChats((prev) => {
      if (prev.some((c) => c.id === normalizedId)) {
        return prev;
      }
      return sortChats([
        {
          id: normalizedId,
          name: name?.trim() || formatFallbackChatName(normalizedId),
          last_message: null,
          last_timestamp: Math.floor(Date.now() / 1000),
          unread_count: 0,
        },
        ...prev,
      ]);
    });
  }, []);

  const handleServerEvent = useCallback(
    (evt: ServerEvent) => {
      switch (evt.event) {
        case 'auth.qr': {
          const now = Date.now();
          setNowMs(now);
          setQrState({
            qr_data: evt.payload.qr_data,
            timeout: evt.payload.timeout > 0 ? evt.payload.timeout : 60,
            receivedAt: now,
          });
          setEngineStatus((prev) =>
            prev.status === 'connected' ? prev : { status: 'qr_ready', detail: null },
          );
          break;
        }
        case 'auth.ready': {
          setAuthReady(evt.payload);
          setQrState(null);
          setEngineStatus({ status: 'connected', detail: null });
          void refreshChats();
          break;
        }
        case 'connection.state': {
          setEngineStatus(evt.payload);
          if (
            evt.payload.status === 'logged_out' ||
            evt.payload.status === 'unauthenticated'
          ) {
            setAuthReady(null);
          }
          break;
        }
        case 'message.new': {
          const { chat_id, msg } = evt.payload;
          const normalizedTs = normalizeTimestamp(msg.timestamp);
          const cleanMsg: MessagePayload = { ...msg, timestamp: normalizedTs };

          setMessagesByChat((prev) => {
            const current = prev[chat_id] ?? [];
            if (current.some((m) => m.id === cleanMsg.id)) {
              return prev;
            }
            let filtered = current;
            if (cleanMsg.from_me) {
              const optIdx = current.findIndex(
                (m) => m.id.startsWith('optimistic-') && m.from_me && m.body === cleanMsg.body,
              );
              if (optIdx !== -1) {
                filtered = [
                  ...current.slice(0, optIdx),
                  ...current.slice(optIdx + 1),
                ];
              }
            }
            return {
              ...prev,
              [chat_id]: [...filtered, cleanMsg].sort((a, b) => a.timestamp - b.timestamp),
            };
          });

          setChats((prev) => {
            const idx = prev.findIndex((c) => c.id === chat_id);
            const isViewing = activeChatRef.current === chat_id;
            const displayName =
              !cleanMsg.from_me && cleanMsg.sender_name && !chat_id.endsWith('@g.us')
                ? cleanMsg.sender_name
                : undefined;

            if (idx === -1) {
              return sortChats([
                {
                  id: chat_id,
                  name: displayName || formatFallbackChatName(chat_id),
                  last_message: cleanMsg.body,
                  last_timestamp: cleanMsg.timestamp,
                  unread_count: !cleanMsg.from_me && !isViewing ? 1 : 0,
                  last_from_me: cleanMsg.from_me,
                  last_status: cleanMsg.status,
                },
                ...prev,
              ]);
            }

            const existing = prev[idx];
            const updated: ChatSummary = {
              ...existing,
              name: displayName || existing.name,
              last_message: cleanMsg.body,
              last_timestamp: Math.max(existing.last_timestamp ?? 0, cleanMsg.timestamp),
              unread_count:
                !cleanMsg.from_me && !isViewing ? existing.unread_count + 1 : existing.unread_count,
              last_from_me: cleanMsg.from_me,
              last_status: cleanMsg.status,
            };
            const next = [...prev];
            next[idx] = updated;
            return sortChats(next);
          });

          if (!cleanMsg.from_me) {
            setPresenceByChat((prev) => {
              if (!prev[chat_id]) return prev;
              const copy = { ...prev };
              delete copy[chat_id];
              return copy;
            });

            const existingChat = chatsRef.current.find((c) => c.id === chat_id);
            notifyIncomingMessage(cleanMsg, existingChat?.name);
          }
          break;
        }
        case 'message.ack': {
          const { msg_id, status } = evt.payload;
          setMessagesByChat((prev) => {
            let changed = false;
            const next: Record<string, MessagePayload[]> = {};
            for (const [cid, list] of Object.entries(prev)) {
              let listChanged = false;
              const updatedList = list.map((m) => {
                if (m.id === msg_id && m.status !== status) {
                  listChanged = true;
                  changed = true;
                  return { ...m, status };
                }
                return m;
              });
              next[cid] = listChanged ? updatedList : list;
            }
            return changed ? next : prev;
          });
          break;
        }
        case 'chat.presence': {
          const { chat_id, state } = evt.payload;
          if (presenceTimersRef.current[chat_id]) {
            window.clearTimeout(presenceTimersRef.current[chat_id]);
            delete presenceTimersRef.current[chat_id];
          }
          setPresenceByChat((prev) => ({ ...prev, [chat_id]: state }));
          if (state === 'composing' || state === 'recording') {
            presenceTimersRef.current[chat_id] = window.setTimeout(() => {
              setPresenceByChat((prev) => {
                const copy = { ...prev };
                delete copy[chat_id];
                return copy;
              });
            }, 6000);
          }
          break;
        }
      }
    },
    [refreshChats],
  );

  const reconnectNow = useCallback(() => {
    setWsStatus('connecting');
    setReconnectAttempt((prev) => prev + 1);
    setLastError(null);
    void (async () => {
      const healthy = await checkHealth();
      if (healthy && !unmountedRef.current) {
        await hydrateAuthState();
      }
    })();
  }, [checkHealth, hydrateAuthState]);

  useEffect(() => {
    unmountedRef.current = false;
    let cancelled = false;
    let unlisten: UnlistenFn | null = null;
    const presenceTimers = presenceTimersRef.current;

    const initIpc = async () => {
      try {
        const fn = await listen<ServerEvent>('wa://event', (event) => {
          if (cancelled || unmountedRef.current) return;
          handleServerEvent(event.payload);
        });
        if (cancelled || unmountedRef.current) {
          fn();
          return;
        }
        unlisten = fn;
      } catch (err) {
        if (!cancelled && !unmountedRef.current) {
          setWsStatus('offline');
          setLastError(
            err instanceof Error ? err.message : 'Failed to subscribe to Tauri IPC events.',
          );
        }
        return;
      }

      if (cancelled || unmountedRef.current) return;
      const healthy = await checkHealth();
      if (!healthy || cancelled || unmountedRef.current) return;
      await hydrateAuthState();
    };

    void initIpc();

    const healthInterval = window.setInterval(() => {
      void checkHealth();
    }, 15000);

    return () => {
      cancelled = true;
      unmountedRef.current = true;
      window.clearInterval(healthInterval);
      if (unlisten) {
        unlisten();
        unlisten = null;
      }
      for (const timer of Object.values(presenceTimers)) {
        window.clearTimeout(timer);
      }
    };
  }, [checkHealth, handleServerEvent, hydrateAuthState]);

  // Live QR expiration countdown ticker
  useEffect(() => {
    if (!qrState) return;
    const timer = window.setInterval(() => {
      setNowMs(Date.now());
    }, 500);
    return () => window.clearInterval(timer);
  }, [qrState]);

  const qrSecondsLeft = qrState
    ? Math.max(0, Math.ceil(qrState.timeout - (nowMs - qrState.receivedAt) / 1000))
    : 0;

  const sendMessage = useCallback(
    (chatId: string, text: string, replyTo: string | null = null): boolean => {
      const trimmed = text.trim();
      if (!trimmed || !chatId) return false;

      if (wsStatusRef.current !== 'connected') {
        setLastError('Cannot send message while Tauri IPC is disconnected.');
        return false;
      }

      const nowSec = Math.floor(Date.now() / 1000);
      const optimisticId = `optimistic-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
      const optimisticMsg: MessagePayload = {
        id: optimisticId,
        chat_id: chatId,
        sender_id: authReadyRef.current?.phone ?? 'me',
        sender_name: authReadyRef.current?.push_name ?? null,
        from_me: true,
        body: trimmed,
        timestamp: nowSec,
        status: 'sending',
      };

      setMessagesByChat((prev) => ({
        ...prev,
        [chatId]: [...(prev[chatId] ?? []), optimisticMsg],
      }));

      setChats((prev) => {
        const idx = prev.findIndex((c) => c.id === chatId);
        if (idx === -1) {
          return sortChats([
            {
              id: chatId,
              name: formatFallbackChatName(chatId),
              last_message: trimmed,
              last_timestamp: nowSec,
              unread_count: 0,
              last_from_me: true,
              last_status: 'sending',
            },
            ...prev,
          ]);
        }
        const next = [...prev];
        next[idx] = {
          ...next[idx],
          last_message: trimmed,
          last_timestamp: Math.max(next[idx].last_timestamp ?? 0, nowSec),
          last_from_me: true,
          last_status: 'sending',
        };
        return sortChats(next);
      });

      void invoke<void>('send_message', {
        chatId,
        text: trimmed,
        replyTo,
      }).catch((err: unknown) => {
        setLastError(err instanceof Error ? err.message : 'Failed to send message.');
        setMessagesByChat((prev) => {
          const list = prev[chatId];
          if (!list) return prev;
          return {
            ...prev,
            [chatId]: list.map((m) =>
              m.id === optimisticId ? { ...m, status: 'failed' } : m,
            ),
          };
        });
      });

      return true;
    },
    [],
  );

  const uploadMedia = useCallback(
    async (
      chatId: string,
      file: File,
      caption: string | null = null,
    ): Promise<boolean> => {
      if (!chatId || !file) return false;
      if (wsStatusRef.current !== 'connected') {
        setLastError('Cannot upload media while Tauri IPC is disconnected.');
        return false;
      }

      try {
        const dataBase64 = await readFileAsBase64(file);
        await invoke<void>('upload_media', {
          chatId,
          fileName: file.name,
          mimeType: file.type || 'application/octet-stream',
          dataBase64,
          caption,
        });
        return true;
      } catch (err) {
        setLastError(err instanceof Error ? err.message : 'Failed to upload media.');
        return false;
      }
    },
    [],
  );

  const logout = useCallback(async (): Promise<void> => {
    try {
      await invoke<void>('logout');
      activeChatRef.current = null;
      loadedChatsRef.current.clear();
      setAuthReady(null);
      setChats([]);
      setMessagesByChat({});
      setPresenceByChat({});
      setQrState(null);
      setEngineStatus({ status: 'logged_out', detail: null });
    } catch (err) {
      setLastError(err instanceof Error ? err.message : 'Failed to log out.');
    }
  }, []);

  return {
    wsStatus,
    reconnectAttempt,
    backendHealth,
    engineStatus,
    qrState,
    qrSecondsLeft,
    authReady,
    chats,
    messagesByChat,
    presenceByChat,
    loadingChats,
    loadingMessagesFor,
    lastError,
    setActiveChatTracking,
    loadChatMessages,
    refreshChats,
    ensureChat,
    sendMessage,
    uploadMedia,
    logout,
    reconnectNow,
    clearError,
  };
}
