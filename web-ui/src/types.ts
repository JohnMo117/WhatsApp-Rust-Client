export type WsStatus = 'connecting' | 'connected' | 'reconnecting' | 'offline';

export interface AuthQrPayload {
  qr_data: string;
  timeout: number;
}

export interface AuthReadyPayload {
  phone: string;
  push_name: string;
}

export type MessageDeliveryStatus =
  | 'sending'
  | 'sent'
  | 'delivered'
  | 'read'
  | 'failed'
  | (string & {});

export interface MessagePayload {
  id: string;
  chat_id: string;
  sender_id: string;
  sender_name?: string | null;
  from_me: boolean;
  body: string;
  timestamp: number;
  status: MessageDeliveryStatus;
}

export interface MessageNewPayload {
  chat_id: string;
  msg: MessagePayload;
}

export interface MessageAckPayload {
  msg_id: string;
  status: string;
}

export interface ChatPresencePayload {
  chat_id: string;
  state: string;
}

export interface ConnectionStatePayload {
  status: string;
  detail?: string | null;
}

export type ServerEvent =
  | { event: 'auth.qr'; payload: AuthQrPayload }
  | { event: 'auth.ready'; payload: AuthReadyPayload }
  | { event: 'message.new'; payload: MessageNewPayload }
  | { event: 'message.ack'; payload: MessageAckPayload }
  | { event: 'chat.presence'; payload: ChatPresencePayload }
  | { event: 'connection.state'; payload: ConnectionStatePayload };

export interface MessageSendPayload {
  chat_id: string;
  text: string;
  reply_to: string | null;
}

export type ClientCommand = {
  event: 'message.send';
  payload: MessageSendPayload;
};

export interface QrState {
  qr_data: string;
  timeout: number;
  receivedAt: number;
}

export interface BackendHealth {
  ok: boolean;
  status: string;
  checkedAt: number;
  detail?: string | null;
}

export interface HealthResponse {
  status: string;
  mode: string;
}

export type AuthSnapshot =
  | { status: 'connecting' }
  | { status: 'qr'; qr_data: string; timeout: number }
  | { status: 'ready'; phone: string; push_name: string };

export interface ChatSummary {
  id: string;
  name: string;
  last_message: string | null;
  last_timestamp: number | null;
  unread_count: number;
  last_from_me?: boolean;
  last_status?: string | null;
}

export interface ReplyTarget {
  id: string;
  sender: string;
  body: string;
}
