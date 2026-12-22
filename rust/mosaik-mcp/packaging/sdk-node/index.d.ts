export interface Answer<T = any> {
  data: T;
  /** The next page's parameters, when there are more. */
  next?: { cursor?: string; before_ts?: number; after?: number };
  /** A trial left, a pace note. */
  notes?: string[];
  images?: { mime: string; base64: string }[];
}

export type EventType =
  | "message.received" | "message.updated" | "message.reaction" | "message.status" | "message.read"
  | "call.ringing" | "call.connected" | "call.ended" | "account.status" | "chat.deleted" | "webhook.test";

export interface MosaikEvent {
  seq: number;
  type: EventType;
  time: string;
  ts: number;
  data: Record<string, any>;
}

export type ErrorCode =
  | "invalid_request" | "unauthorized" | "plan_required" | "forbidden" | "not_found" | "method_not_allowed"
  | "in_progress" | "outcome_unknown" | "idempotency_mismatch" | "invalid_response" | "failed" | "rate_limited" | "too_large";

export class MosaikError extends Error {
  status: number;
  code: ErrorCode;
  details?: any;
}

/** A key: the same request sent again within 24 h is done once. true: a new random key. */
type Write = { idempotencyKey?: string | true };

export interface Options {
  /** MOSAIK_TOKEN by default. */
  token?: string;
  /** MOSAIK_URL, or http://127.0.0.1:8765. */
  baseUrl?: string;
  retries?: number;
  fetch?: typeof fetch;
}

export class Mosaik {
  constructor(options?: Options);
  accounts: {
    list(): Promise<Answer>;
    connect(network: string, method?: string): Promise<Answer>;
    login(sessionId: string, query?: { version?: number; wait_seconds?: number }): Promise<Answer>;
    continueLogin(sessionId: string, values: Record<string, string>): Promise<Answer>;
    cancelLogin(sessionId: string): Promise<Answer>;
    disconnect(network: string, account: string): Promise<Answer>;
    connectLink(opts?: { network?: string; minutes?: number; label?: string }): Promise<Answer<{ id: string; url: string; expires: string; expires_ms: number }>>;
    connectLinks(): Promise<Answer>;
    revokeConnectLink(id: string): Promise<Answer>;
  };
  chats: {
    list(query?: { network?: string; unread_only?: boolean; archived?: boolean; limit?: number; cursor?: string; before_ts?: number }): Promise<Answer>;
    all(query?: { network?: string; unread_only?: boolean; archived?: boolean; limit?: number }): AsyncGenerator<any>;
    get(chatId: string): Promise<Answer>;
    find(query: string): Promise<Answer>;
    start(network: string, identifier: string, account?: string): Promise<Answer>;
    markRead(chatId: string, opts?: Write): Promise<Answer>;
  };
  messages: {
    list(chatId: string, query?: { limit?: number; before_ts?: number }): Promise<Answer>;
    all(chatId: string, query?: { limit?: number }): AsyncGenerator<any>;
    send(chatId: string, text: string, opts?: Write & { replyTo?: string }): Promise<Answer>;
    sendFile(chatId: string, file: { contentBase64?: string; content?: Uint8Array; fileName?: string; path?: string }, opts?: Write & { caption?: string }): Promise<Answer>;
    edit(chatId: string, messageId: string, text: string, opts?: Write): Promise<Answer>;
    delete(chatId: string, messageId: string, opts?: Write): Promise<Answer>;
    forward(chatId: string, messageId: string, toChatId: string, opts?: Write): Promise<Answer>;
    react(chatId: string, messageId: string, emoji: string, opts?: Write): Promise<Answer>;
    media(chatId: string, messageId: string, includeFile?: boolean): Promise<Answer>;
    search(query: string, opts?: { chatId?: string; limit?: number }): Promise<Answer>;
  };
  people: { search(network: string, query: string): Promise<Answer> };
  calls: {
    list(): Promise<Answer>;
    start(chatId: string, opts?: Write & { goal?: string; firstWords?: string; maxTurns?: number; language?: string; record?: boolean; video?: boolean }): Promise<Answer>;
    answer(callId: string, opts?: { goal?: string; firstWords?: string; maxTurns?: number; language?: string; record?: boolean }): Promise<Answer>;
    say(callId: string, text: string, opts?: { language?: string; noWait?: boolean }): Promise<Answer>;
    listen(callId: string, opts?: { waitSeconds?: number; silenceMs?: number; language?: string }): Promise<Answer>;
    agent(callId: string): Promise<Answer>;
    stopAgent(callId: string): Promise<Answer>;
    hangUp(callId: string): Promise<Answer>;
  };
  events: {
    list(query?: { after?: number; types?: string[]; limit?: number; wait_seconds?: number }): Promise<Answer<{ events: MosaikEvent[]; next_after: number; latest_seq: number }>>;
    stream(opts?: { after?: number; types?: string[]; wait?: number; signal?: AbortSignal }): AsyncGenerator<MosaikEvent>;
  };
  webhooks: {
    list(): Promise<Answer>;
    create(url: string, types?: string[], opts?: Write): Promise<Answer<{ id: string; url: string; secret: string }>>;
    delete(id: string): Promise<Answer>;
    test(id: string): Promise<Answer>;
  };
  tools: {
    list(): Promise<any>;
    call(name: string, args?: Record<string, any>): Promise<any>;
  };
  openapi(): Promise<any>;
  request(method: string, path: string, opts?: { query?: Record<string, any>; body?: any; idempotencyKey?: string | true; raw?: boolean; signal?: AbortSignal }): Promise<Answer>;
}

/** Checks X-Mosaik-Signature against the raw body. */
export function verifyWebhook(secret: string, header: string | undefined, body: string | Uint8Array, toleranceSeconds?: number): boolean;

export default Mosaik;
