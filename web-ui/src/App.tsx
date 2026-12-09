import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertCircle,
  ArrowLeft,
  Check,
  CheckCheck,
  Clock,
  Loader2,
  Lock,
  LogOut,
  MessageSquare,
  Paperclip,
  Plus,
  RefreshCw,
  Reply,
  Search,
  SendHorizontal,
  Server,
  Smartphone,
  Wifi,
  WifiOff,
  X,
} from 'lucide-react';
import { QRCodeSVG } from 'qrcode.react';
import { useWhatsAppSocket } from './hooks/useWhatsAppSocket';
import type { ChatSummary, MessagePayload, ReplyTarget, WsStatus } from './types';

function formatPhone(phone: string): string {
  const bare = phone.split('@')[0]?.trim() ?? phone;
  if (!bare) return '';
  return bare.startsWith('+') ? bare : `+${bare}`;
}

function getInitials(label: string): string {
  const cleaned = label.replace(/^\+/, '').trim();
  if (!cleaned) return '?';
  const parts = cleaned.split(/\s+/).filter(Boolean);
  if (parts.length >= 2) {
    return `${parts[0][0]}${parts[1][0]}`.toUpperCase();
  }
  return cleaned.slice(0, 2).toUpperCase();
}

function formatMessageTime(tsSeconds: number): string {
  const date = new Date(tsSeconds * 1000);
  if (Number.isNaN(date.getTime())) return '';
  return date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
}

function formatChatListTime(tsSeconds: number | null): string {
  if (!tsSeconds) return '';
  const date = new Date(tsSeconds * 1000);
  if (Number.isNaN(date.getTime())) return '';
  const now = new Date();
  const isSameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();

  if (isSameDay) {
    return date.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
  }

  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  const isYesterday =
    date.getFullYear() === yesterday.getFullYear() &&
    date.getMonth() === yesterday.getMonth() &&
    date.getDate() === yesterday.getDate();

  if (isYesterday) return 'Yesterday';
  return date.toLocaleDateString([], { month: 'short', day: 'numeric' });
}

function formatDateHeading(tsSeconds: number): string {
  const date = new Date(tsSeconds * 1000);
  if (Number.isNaN(date.getTime())) return '';
  const now = new Date();
  if (date.toDateString() === now.toDateString()) return 'Today';

  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (date.toDateString() === yesterday.toDateString()) return 'Yesterday';

  return date.toLocaleDateString([], {
    weekday: 'short',
    month: 'short',
    day: 'numeric',
    year: date.getFullYear() === now.getFullYear() ? undefined : 'numeric',
  });
}

function formatPresenceLabel(state: string | undefined): string | null {
  if (!state) return null;
  switch (state) {
    case 'composing':
      return 'typing...';
    case 'recording':
      return 'recording audio...';
    case 'available':
    case 'online':
      return 'online';
    case 'paused':
      return null;
    default:
      return state;
  }
}

function wsStatusLabel(status: WsStatus): string {
  switch (status) {
    case 'connected':
      return 'Connected';
    case 'connecting':
      return 'Connecting';
    case 'reconnecting':
      return 'Reconnecting';
    case 'offline':
      return 'Offline';
  }
}

function DeliveryTick({ status }: { status?: string | null }) {
  if (!status) return null;
  if (status === 'sending') {
    return <Clock size={13} aria-label="Sending" />;
  }
  if (status === 'sent') {
    return <Check size={14} aria-label="Sent" />;
  }
  if (status === 'delivered') {
    return <CheckCheck size={14} aria-label="Delivered" />;
  }
  if (status === 'read' || status === 'played') {
    return (
      <CheckCheck
        size={14}
        style={{ color: 'var(--tick-read)' }}
        aria-label="Read"
      />
    );
  }
  if (status === 'failed') {
    return (
      <AlertCircle
        size={13}
        style={{ color: 'var(--status-err)' }}
        aria-label="Failed"
      />
    );
  }
  return <Check size={14} aria-label={status} />;
}

export function App() {
  const {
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
    ensureChat,
    sendMessage,
    uploadMedia,
    logout,
    reconnectNow,
    clearError,
  } = useWhatsAppSocket();

  const [selectedChatId, setSelectedChatId] = useState<string | null>(null);
  const [searchQuery, setSearchQuery] = useState<string>('');
  const [draft, setDraft] = useState<string>('');
  const [replyTarget, setReplyTarget] = useState<ReplyTarget | null>(null);
  const [showNewChat, setShowNewChat] = useState<boolean>(false);
  const [newChatInput, setNewChatInput] = useState<string>('');
  const [loggingOut, setLoggingOut] = useState<boolean>(false);
  const [uploadingMedia, setUploadingMedia] = useState<boolean>(false);

  const threadEndRef = useRef<HTMLDivElement | null>(null);
  const composerRef = useRef<HTMLTextAreaElement | null>(null);
  const fileInputRef = useRef<HTMLInputElement | null>(null);

  const activeChat: ChatSummary | null = useMemo(
    () => chats.find((c) => c.id === selectedChatId) ?? null,
    [chats, selectedChatId],
  );

  const filteredChats = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return chats;
    return chats.filter(
      (c) =>
        c.name.toLowerCase().includes(q) ||
        c.id.toLowerCase().includes(q) ||
        (c.last_message?.toLowerCase().includes(q) ?? false),
    );
  }, [chats, searchQuery]);

  const activeMessages: MessagePayload[] = useMemo(
    () => (selectedChatId ? messagesByChat[selectedChatId] ?? [] : []),
    [messagesByChat, selectedChatId],
  );

  const selectChat = (chatId: string | null) => {
    setSelectedChatId(chatId);
    setReplyTarget(null);
    setActiveChatTracking(chatId);
  };

  useEffect(() => {
    threadEndRef.current?.scrollIntoView({ behavior: 'smooth' });
  }, [activeMessages.length, selectedChatId]);

  const handleSend = () => {
    if (!selectedChatId) return;
    const ok = sendMessage(selectedChatId, draft, replyTarget?.id ?? null);
    if (ok) {
      setDraft('');
      setReplyTarget(null);
      if (composerRef.current) {
        composerRef.current.style.height = 'auto';
      }
    }
  };

  const handleCreateChat = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = newChatInput.trim();
    if (!trimmed) return;
    const normalizedId = trimmed.includes('@')
      ? trimmed
      : `${trimmed.replace(/[^\d]/g, '')}@s.whatsapp.net`;
    if (normalizedId.startsWith('@')) return;
    ensureChat(normalizedId);
    setNewChatInput('');
    setShowNewChat(false);
    selectChat(normalizedId);
  };

  const handleLogout = async () => {
    if (loggingOut) return;
    setLoggingOut(true);
    try {
      await logout();
      setSelectedChatId(null);
      setReplyTarget(null);
      setDraft('');
      setShowNewChat(false);
    } finally {
      setLoggingOut(false);
    }
  };

  const handleMediaSelect = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = '';
    if (!file || !activeChat || uploadingMedia) return;
    const caption = draft.trim() || null;
    setUploadingMedia(true);
    try {
      const ok = await uploadMedia(activeChat.id, file, caption);
      if (ok && caption) {
        setDraft('');
        if (composerRef.current) {
          composerRef.current.style.height = 'auto';
        }
      }
    } finally {
      setUploadingMedia(false);
    }
  };

  const qrProgressPct =
    qrState && qrState.timeout > 0
      ? Math.max(0, Math.min(100, (qrSecondsLeft / qrState.timeout) * 100))
      : 0;

  const statusText = wsStatusLabel(wsStatus);
  const dotClass =
    wsStatus === 'connected'
      ? 'status-dot--ok'
      : wsStatus === 'offline'
        ? 'status-dot--err'
        : 'status-dot--warn';

  return (
    <div className="app-shell">
      {/* Persistent Connection Status & Backend Health Header */}
      <header className="status-bar">
        <div className="status-bar-brand">
          <div className="brand-mark" aria-hidden="true">
            <MessageSquare size={16} strokeWidth={2.3} />
          </div>
          <span className="brand-title">WhatsApp Rust Client</span>
          <span className="brand-badge">native core</span>
        </div>

        <div className="status-bar-indicators">
          <div
            className="status-pill"
            title={
              backendHealth?.detail ??
              `Tauri IPC core health: ${backendHealth?.status ?? 'checking'}`
            }
          >
            <Server
              size={13}
              style={{
                color: backendHealth?.ok
                  ? 'var(--status-ok)'
                  : backendHealth === null
                    ? 'var(--status-warn)'
                    : 'var(--status-err)',
              }}
            />
            <span>
              {backendHealth === null
                ? 'Checking IPC...'
                : backendHealth.ok
                  ? 'IPC Healthy'
                  : 'IPC Offline'}
            </span>
          </div>

          {engineStatus.status && (
            <div
              className="status-pill"
              title={engineStatus.detail ?? `Engine state: ${engineStatus.status}`}
            >
              <Smartphone size={13} style={{ color: 'var(--text-secondary)' }} />
              <span>Engine: {engineStatus.status}</span>
            </div>
          )}

          <div
            className={`status-pill status-pill--${wsStatus}`}
            role="status"
            aria-live="polite"
          >
            <span className={`status-dot ${dotClass}`} />
            {wsStatus === 'connected' ? (
              <Wifi size={13} />
            ) : wsStatus === 'offline' ? (
              <WifiOff size={13} />
            ) : (
              <Loader2 size={13} className="spin" />
            )}
            <span>
              {statusText}
              {wsStatus === 'reconnecting' && reconnectAttempt > 0
                ? ` (#${reconnectAttempt})`
                : ''}
            </span>
          </div>

          {wsStatus !== 'connected' && (
            <button
              type="button"
              className="retry-btn"
              onClick={reconnectNow}
              title="Retry Tauri IPC connection"
            >
              <RefreshCw size={11} />
              Retry
            </button>
          )}
        </div>
      </header>

      {lastError && (
        <div className="error-toast" role="alert">
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
            <AlertCircle size={15} />
            {lastError}
          </span>
          <button
            type="button"
            className="error-toast-close"
            onClick={clearError}
            aria-label="Dismiss error"
          >
            <X size={15} />
          </button>
        </div>
      )}

      {/* Main Content: Pairing Screen vs Authenticated Workspace */}
      {!authReady ? (
        <main className="pairing-viewport">
          <section className="pairing-card" aria-label="Link WhatsApp device">
            <div className="pairing-accent-bar" />
            <div className="pairing-content">
              <div>
                <h1 className="pairing-heading">Link your WhatsApp account</h1>
                <p className="pairing-subtitle">
                  Pair this native Rust client with your phone to start messaging with
                  end-to-end encryption.
                </p>

                <ol className="pairing-steps">
                  <li className="pairing-step">
                    <span className="pairing-step-num">1</span>
                    <span>
                      Open <strong>WhatsApp</strong> on your phone
                    </span>
                  </li>
                  <li className="pairing-step">
                    <span className="pairing-step-num">2</span>
                    <span>
                      Tap <strong>Settings</strong> (iPhone) or{' '}
                      <strong>Menu &rarr; Linked Devices</strong> (Android)
                    </span>
                  </li>
                  <li className="pairing-step">
                    <span className="pairing-step-num">3</span>
                    <span>
                      Tap <strong>Link a Device</strong>
                    </span>
                  </li>
                  <li className="pairing-step">
                    <span className="pairing-step-num">4</span>
                    <span>Point your phone camera at the QR code to scan</span>
                  </li>
                </ol>

                <div className="pairing-security-note">
                  <Lock size={15} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                  <span>
                    Keys and session history remain locally on your machine in SQLite.
                  </span>
                </div>
              </div>

              <div className="pairing-qr-column">
                {qrState ? (
                  <>
                    <div
                      className={`qr-card ${qrSecondsLeft === 0 ? 'qr-card--expired' : ''}`}
                    >
                      <QRCodeSVG
                        value={qrState.qr_data}
                        size={240}
                        level="M"
                        includeMargin
                      />
                      {qrSecondsLeft === 0 && (
                        <div className="qr-expired-overlay">
                          <Loader2 size={22} className="spin" />
                          <span>QR code expired. Waiting for next code...</span>
                        </div>
                      )}
                    </div>

                    <div className="qr-countdown">
                      <div className="qr-countdown-row">
                        <span>QR code expiration</span>
                        <span
                          className={`qr-countdown-time ${
                            qrSecondsLeft <= 10 ? 'qr-countdown-time--urgent' : ''
                          }`}
                        >
                          {qrSecondsLeft > 0 ? `${qrSecondsLeft}s` : 'Refreshing...'}
                        </span>
                      </div>
                      <div className="qr-progress-track">
                        <div
                          className="qr-progress-fill"
                          style={{ width: `${qrProgressPct}%` }}
                        />
                      </div>
                    </div>
                  </>
                ) : (
                  <div className="qr-waiting-box">
                    <Loader2
                      size={32}
                      className="spin"
                      style={{ color: 'var(--accent)' }}
                    />
                    <div className="qr-waiting-text">
                      Waiting for QR code from WhatsApp engine...
                    </div>
                    <div className="qr-waiting-sub">
                      {wsStatus !== 'connected'
                        ? 'Connecting to native Tauri IPC backend...'
                        : `Engine status: ${engineStatus.status}`}
                    </div>
                  </div>
                )}
              </div>
            </div>
          </section>
        </main>
      ) : (
        <main className="workspace">
          {/* Sidebar */}
          <aside
            className={`sidebar ${selectedChatId ? 'sidebar--hidden-mobile' : ''}`}
            aria-label="Conversations"
          >
            <div className="sidebar-header">
              <div className="account-chip">
                <div className="avatar" title={authReady.phone}>
                  {getInitials(authReady.push_name || authReady.phone)}
                </div>
                <div className="account-meta">
                  <span className="account-name">
                    {authReady.push_name || 'WhatsApp User'}
                  </span>
                  <span className="account-phone">{formatPhone(authReady.phone)}</span>
                </div>
              </div>

              <div className="sidebar-header-actions">
                <button
                  type="button"
                  className={`icon-btn ${showNewChat ? 'icon-btn--active' : ''}`}
                  onClick={() => setShowNewChat((prev) => !prev)}
                  title="Start chat by phone number or JID"
                  aria-label="Start new chat"
                >
                  {showNewChat ? <X size={18} /> : <Plus size={18} />}
                </button>
                <button
                  type="button"
                  className="icon-btn icon-btn--danger"
                  onClick={() => void handleLogout()}
                  disabled={loggingOut}
                  title="Log out"
                  aria-label="Log out"
                >
                  {loggingOut ? <Loader2 size={17} className="spin" /> : <LogOut size={17} />}
                </button>
              </div>
            </div>

            {showNewChat && (
              <form className="new-chat-panel" onSubmit={handleCreateChat}>
                <input
                  type="text"
                  className="new-chat-input"
                  value={newChatInput}
                  onChange={(e) => setNewChatInput(e.target.value)}
                  placeholder="Phone (e.g. 521555...) or JID"
                  autoFocus
                />
                <button type="submit" className="new-chat-submit">
                  Open
                </button>
              </form>
            )}

            <div className="search-wrapper">
              <div className="search-box">
                <Search size={15} />
                <input
                  type="text"
                  className="search-input"
                  value={searchQuery}
                  onChange={(e) => setSearchQuery(e.target.value)}
                  placeholder="Search chats or messages"
                  aria-label="Search chats"
                />
                {searchQuery && (
                  <button
                    type="button"
                    className="error-toast-close"
                    onClick={() => setSearchQuery('')}
                    aria-label="Clear search"
                  >
                    <X size={14} />
                  </button>
                )}
              </div>
            </div>

            <div className="chat-list">
              {loadingChats && chats.length === 0 ? (
                <div className="sidebar-empty">
                  <Loader2 size={22} className="spin" style={{ color: 'var(--accent)' }} />
                  <span>Loading chats...</span>
                </div>
              ) : filteredChats.length === 0 ? (
                <div className="sidebar-empty">
                  <MessageSquare size={26} style={{ opacity: 0.45 }} />
                  <span>
                    {searchQuery
                      ? 'No chats match your filter.'
                      : 'No conversations yet. Incoming messages or synced chats will appear here.'}
                  </span>
                </div>
              ) : (
                filteredChats.map((chat) => {
                  const isActive = chat.id === selectedChatId;
                  const presence = formatPresenceLabel(presenceByChat[chat.id]);
                  const isTyping = presence === 'typing...' || presence === 'recording audio...';

                  return (
                    <button
                      key={chat.id}
                      type="button"
                      className={`chat-row ${isActive ? 'chat-row--active' : ''}`}
                      onClick={() => selectChat(chat.id)}
                    >
                      <div className="avatar avatar--muted">
                        {getInitials(chat.name)}
                      </div>
                      <div className="chat-row-body">
                        <div className="chat-row-top">
                          <span className="chat-row-name">{chat.name}</span>
                          <span
                            className={`chat-row-time ${
                              chat.unread_count > 0 ? 'chat-row-time--unread' : ''
                            }`}
                          >
                            {formatChatListTime(chat.last_timestamp)}
                          </span>
                        </div>
                        <div className="chat-row-bottom">
                          <div className="chat-row-preview">
                            {!isTyping && chat.last_from_me && (
                              <DeliveryTick status={chat.last_status} />
                            )}
                            <span
                              className={`chat-row-preview-text ${
                                isTyping ? 'chat-row-typing' : ''
                              }`}
                            >
                              {isTyping
                                ? presence
                                : chat.last_message ?? 'No messages yet'}
                            </span>
                          </div>
                          {chat.unread_count > 0 && (
                            <span className="unread-badge">{chat.unread_count}</span>
                          )}
                        </div>
                      </div>
                    </button>
                  );
                })
              )}
            </div>
          </aside>

          {/* Active Chat Pane */}
          <section
            className={`chat-pane ${!selectedChatId ? 'chat-pane--hidden-mobile' : ''}`}
            aria-label="Active conversation"
          >
            {activeChat ? (
              <>
                <div className="chat-header">
                  <div className="chat-header-info">
                    <button
                      type="button"
                      className="icon-btn"
                      onClick={() => selectChat(null)}
                      title="Back to chat list"
                      aria-label="Back to chat list"
                    >
                      <ArrowLeft size={18} />
                    </button>
                    <div className="avatar avatar--muted">
                      {getInitials(activeChat.name)}
                    </div>
                    <div className="chat-header-text">
                      <div className="chat-header-title">{activeChat.name}</div>
                      <div
                        className={`chat-header-sub ${
                          presenceByChat[activeChat.id] ? 'chat-header-sub--active' : ''
                        }`}
                      >
                        {formatPresenceLabel(presenceByChat[activeChat.id]) ?? activeChat.id}
                      </div>
                    </div>
                  </div>
                </div>

                <div className="message-thread">
                  {loadingMessagesFor === activeChat.id && activeMessages.length === 0 ? (
                    <div className="sidebar-empty">
                      <Loader2
                        size={22}
                        className="spin"
                        style={{ color: 'var(--accent)' }}
                      />
                      <span>Loading message history...</span>
                    </div>
                  ) : activeMessages.length === 0 ? (
                    <div className="sidebar-empty">
                      <span>No messages in this conversation yet. Say hello below!</span>
                    </div>
                  ) : (
                    activeMessages.map((msg, index) => {
                      const prev = index > 0 ? activeMessages[index - 1] : null;
                      const currDay = formatDateHeading(msg.timestamp);
                      const prevDay = prev ? formatDateHeading(prev.timestamp) : null;
                      const showDayDivider = currDay !== prevDay;
                      const isGroupChat = activeChat.id.endsWith('@g.us');

                      return (
                        <div key={msg.id} style={{ display: 'contents' }}>
                          {showDayDivider && (
                            <div className="date-divider">{currDay}</div>
                          )}
                          <div
                            className={`message-row ${
                              msg.from_me ? 'message-row--out' : 'message-row--in'
                            }`}
                          >
                            <div
                              className={`message-bubble ${
                                msg.from_me
                                  ? 'message-bubble--out'
                                  : 'message-bubble--in'
                              }`}
                            >
                              {!msg.from_me && isGroupChat && (
                                <div className="message-sender">
                                  {msg.sender_name || msg.sender_id}
                                </div>
                              )}
                              <div className="message-body">{msg.body}</div>
                              <div className="message-meta">
                                <button
                                  type="button"
                                  className="message-reply-trigger"
                                  onClick={() => {
                                    setReplyTarget({
                                      id: msg.id,
                                      sender: msg.from_me
                                        ? 'You'
                                        : msg.sender_name || activeChat.name,
                                      body: msg.body,
                                    });
                                    composerRef.current?.focus();
                                  }}
                                  title="Reply to message"
                                  aria-label="Reply to message"
                                >
                                  <Reply size={13} />
                                </button>
                                <span>{formatMessageTime(msg.timestamp)}</span>
                                {msg.from_me && <DeliveryTick status={msg.status} />}
                              </div>
                            </div>
                          </div>
                        </div>
                      );
                    })
                  )}
                  <div ref={threadEndRef} />
                </div>

                <div className="composer-wrapper">
                  {replyTarget && (
                    <div className="reply-banner">
                      <div className="reply-banner-content">
                        <div className="reply-banner-sender">{replyTarget.sender}</div>
                        <div className="reply-banner-body">{replyTarget.body}</div>
                      </div>
                      <button
                        type="button"
                        className="icon-btn"
                        onClick={() => setReplyTarget(null)}
                        aria-label="Cancel reply"
                      >
                        <X size={16} />
                      </button>
                    </div>
                  )}

                  <form
                    className="composer-form"
                    onSubmit={(e) => {
                      e.preventDefault();
                      handleSend();
                    }}
                  >
                    <input
                      ref={fileInputRef}
                      type="file"
                      accept="image/*,.pdf,.doc,.docx,.zip,.txt"
                      style={{ display: 'none' }}
                      onChange={(e) => void handleMediaSelect(e)}
                    />
                    <button
                      type="button"
                      className="attach-btn"
                      onClick={() => fileInputRef.current?.click()}
                      disabled={wsStatus !== 'connected' || uploadingMedia}
                      title="Attach media"
                      aria-label="Attach media"
                    >
                      {uploadingMedia ? (
                        <Loader2 size={18} className="spin" />
                      ) : (
                        <Paperclip size={18} />
                      )}
                    </button>
                    <textarea
                      ref={composerRef}
                      rows={1}
                      className="composer-input"
                      value={draft}
                      onChange={(e) => {
                        setDraft(e.target.value);
                        e.target.style.height = 'auto';
                        e.target.style.height = `${Math.min(e.target.scrollHeight, 132)}px`;
                      }}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' && !e.shiftKey) {
                          e.preventDefault();
                          handleSend();
                        }
                      }}
                      placeholder={
                        wsStatus === 'connected'
                          ? `Message ${activeChat.name}...`
                          : 'Waiting for native IPC connection...'
                      }
                      aria-label="Message input"
                    />
                    <button
                      type="submit"
                      className="send-btn"
                      disabled={!draft.trim() || wsStatus !== 'connected'}
                      title="Send message"
                      aria-label="Send message"
                    >
                      <SendHorizontal size={18} />
                    </button>
                  </form>
                </div>
              </>
            ) : (
              <div className="chat-splash">
                <div className="chat-splash-icon">
                  <MessageSquare size={34} />
                </div>
                <h2>WhatsApp Rust Client</h2>
                <p>
                  Signed in as <strong>{authReady.push_name || authReady.phone}</strong> (
                  {formatPhone(authReady.phone)}). Select a conversation on the left or click{' '}
                  <strong>+</strong> to start messaging.
                </p>
                <div className="chat-splash-footer">
                  <Lock size={13} />
                  <span>End-to-end encrypted via native whatsapp-rust core</span>
                </div>
              </div>
            )}
          </section>
        </main>
      )}
    </div>
  );
}

export default App;
