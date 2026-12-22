// mosaik-mcp's REST API from Node 18+ (no dependencies). The server: `mosaik-mcp http`; the token:
// `mosaik-mcp token create <name> --write`. Every route is one of the MCP's tools, with the same
// plans, send limits, stop switch and confirmations.

import { createHmac, randomUUID, timingSafeEqual } from "node:crypto";
import { setTimeout as delay } from "node:timers/promises";

/** A failed request: `code` says what to do (plan_required, rate_limited, forbidden, not_found…). */
export class MosaikError extends Error {
  constructor(status, body) {
    const e = (body && body.error) || {};
    super(e.message || `HTTP ${status}`);
    this.name = "MosaikError";
    this.status = status;
    this.code = e.code || "failed";
    this.details = e.details;
  }
}

const enc = encodeURIComponent;

export class Mosaik {
  /**
   * @param {{ token?: string, baseUrl?: string, retries?: number, fetch?: typeof fetch }} [options]
   * token: MOSAIK_TOKEN by default; baseUrl: MOSAIK_URL or http://127.0.0.1:8765.
   */
  constructor(options = {}) {
    this.token = options.token ?? process.env.MOSAIK_TOKEN;
    this.baseUrl = (options.baseUrl ?? process.env.MOSAIK_URL ?? "http://127.0.0.1:8765").replace(/\/+$/, "");
    this.retries = options.retries ?? 2;
    this._fetch = options.fetch ?? globalThis.fetch;
    if (!this.token) throw new Error("mosaik: no token (MOSAIK_TOKEN, or new Mosaik({ token }))");

    const r = (m, p, o) => this.request(m, p, o);
    this.accounts = {
      list: () => r("GET", "/v1/accounts"),
      connect: (network, method) => r("POST", "/v1/accounts", { body: { network, method } }),
      login: (sessionId, query) => r("GET", `/v1/logins/${enc(sessionId)}`, { query }),
      continueLogin: (sessionId, values) => r("POST", `/v1/logins/${enc(sessionId)}`, { body: { values } }),
      cancelLogin: (sessionId) => r("DELETE", `/v1/logins/${enc(sessionId)}`),
      disconnect: (network, account) => r("DELETE", `/v1/accounts/${enc(network)}/${enc(account)}`),
      /** A page where someone connects an account, valid once (MCP Pro): data.url. */
      connectLink: (opts = {}) => r("POST", "/v1/connect-links", { body: { network: opts.network, minutes: opts.minutes, label: opts.label } }),
      connectLinks: () => r("GET", "/v1/connect-links"),
      revokeConnectLink: (id) => r("DELETE", `/v1/connect-links/${enc(id)}`),
    };
    this.chats = {
      list: (query) => r("GET", "/v1/chats", { query }),
      /** Every chat, page after page. */
      all: (query = {}) => this._pages("/v1/chats", query, (d) => d.chats),
      get: (chatId) => r("GET", `/v1/chats/${enc(chatId)}`),
      find: (query) => r("GET", "/v1/chats/search", { query: { query } }),
      start: (network, identifier, account) => r("POST", "/v1/chats", { body: { network, identifier, account } }),
      markRead: (chatId, opts) => r("POST", `/v1/chats/${enc(chatId)}/read`, opts),
    };
    this.messages = {
      list: (chatId, query) => r("GET", `/v1/chats/${enc(chatId)}/messages`, { query }),
      /** Every message of a chat, newest page first, older pages after. */
      all: (chatId, query = {}) => this._pages(`/v1/chats/${enc(chatId)}/messages`, query, (d) => (d.messages || []).slice().reverse()),
      send: (chatId, text, opts = {}) => r("POST", `/v1/chats/${enc(chatId)}/messages`, { body: { text, reply_to: opts.replyTo }, idempotencyKey: opts.idempotencyKey }),
      /** file: { contentBase64 | content (Buffer), fileName } or { path } on the mosaik-mcp computer. */
      sendFile: (chatId, file, opts = {}) =>
        r("POST", `/v1/chats/${enc(chatId)}/attachments`, {
          body: {
            content_base64: file.contentBase64 ?? (file.content ? Buffer.from(file.content).toString("base64") : undefined),
            file_name: file.fileName,
            path: file.path,
            caption: opts.caption,
          },
          idempotencyKey: opts.idempotencyKey,
        }),
      edit: (chatId, messageId, text, opts = {}) => r("PATCH", `/v1/chats/${enc(chatId)}/messages/${enc(messageId)}`, { body: { text }, ...opts }),
      delete: (chatId, messageId, opts = {}) => r("DELETE", `/v1/chats/${enc(chatId)}/messages/${enc(messageId)}`, opts),
      forward: (chatId, messageId, toChatId, opts = {}) => r("POST", `/v1/chats/${enc(chatId)}/messages/${enc(messageId)}/forward`, { body: { to_chat_id: toChatId }, ...opts }),
      react: (chatId, messageId, emoji, opts = {}) => r("POST", `/v1/chats/${enc(chatId)}/messages/${enc(messageId)}/reactions`, { body: { emoji }, ...opts }),
      media: (chatId, messageId, includeFile = false) => r("GET", `/v1/chats/${enc(chatId)}/messages/${enc(messageId)}/media`, { query: { include_file: includeFile } }),
      search: (query, opts = {}) => r("GET", "/v1/messages/search", { query: { query, chat_id: opts.chatId, limit: opts.limit } }),
    };
    this.people = { search: (network, query) => r("GET", "/v1/people/search", { query: { network, query } }) };
    this.calls = {
      list: () => r("GET", "/v1/calls"),
      start: (chatId, opts = {}) => r("POST", "/v1/calls", { body: { chat_id: chatId, goal: opts.goal, first_words: opts.firstWords, max_turns: opts.maxTurns, language: opts.language, record: opts.record, video: opts.video }, idempotencyKey: opts.idempotencyKey }),
      answer: (callId, opts = {}) => r("POST", `/v1/calls/${enc(callId)}/answer`, { body: { goal: opts.goal, first_words: opts.firstWords, max_turns: opts.maxTurns, language: opts.language, record: opts.record } }),
      say: (callId, text, opts = {}) => r("POST", `/v1/calls/${enc(callId)}/say`, { body: { text, language: opts.language, no_wait: opts.noWait } }),
      listen: (callId, opts = {}) => r("POST", `/v1/calls/${enc(callId)}/listen`, { body: { wait_seconds: opts.waitSeconds, silence_ms: opts.silenceMs, language: opts.language } }),
      agent: (callId) => r("GET", `/v1/calls/${enc(callId)}/agent`),
      stopAgent: (callId) => r("DELETE", `/v1/calls/${enc(callId)}/agent`),
      hangUp: (callId) => r("DELETE", `/v1/calls/${enc(callId)}`),
    };
    this.events = {
      list: (query) => r("GET", "/v1/events", { query }),
      /**
       * Events as they happen (long poll), from `after` (default: from now). Pass a signal to stop an in-flight poll.
       * for await (const ev of mosaik.events.stream({ types: ["message.*"] })) { … }
       */
      stream: (opts = {}) => this._stream(opts),
    };
    this.webhooks = {
      list: () => r("GET", "/v1/webhooks"),
      create: (url, types, opts = {}) => r("POST", "/v1/webhooks", { body: { url, types }, ...opts }),
      delete: (id) => r("DELETE", `/v1/webhooks/${enc(id)}`),
      test: (id) => r("POST", `/v1/webhooks/${enc(id)}/test`),
    };
    this.tools = {
      list: () => r("GET", "/v1/tools"),
      /** Any MCP tool by name, its arguments as an object. */
      call: (name, args = {}) => r("POST", `/v1/tools/${enc(name)}`, { body: args, raw: true }),
    };
  }

  /** The OpenAPI 3.1 document of this server. */
  openapi() {
    return this.request("GET", "/v1/openapi.json", { raw: true });
  }

  /**
   * One request. GET and requests with an idempotency key are retried on 409 in_progress, 429, 5xx
   * and network failures; a POST without a key is never sent twice.
   * @returns {Promise<{ data: any, next?: object, notes?: string[] }>}
   */
  async request(method, path, { query, body, idempotencyKey, raw, signal } = {}) {
    const url = new URL(this.baseUrl + path);
    for (const [k, v] of Object.entries(query || {})) {
      if (v === undefined || v === null) continue;
      url.searchParams.set(k, Array.isArray(v) ? v.join(",") : String(v));
    }
    const headers = { authorization: `Bearer ${this.token}`, accept: "application/json" };
    let payload;
    if (body !== undefined) {
      headers["content-type"] = "application/json";
      payload = JSON.stringify(Object.fromEntries(Object.entries(body).filter(([, v]) => v !== undefined)));
    }
    if (idempotencyKey === true) idempotencyKey = randomUUID();
    if (idempotencyKey) headers["idempotency-key"] = idempotencyKey;
    const retryable = method === "GET" || !!idempotencyKey;
    for (let attempt = 0; ; attempt++) {
      signal?.throwIfAborted();
      let res, text;
      try {
        res = await this._fetch(url, { method, headers, body: payload, signal });
        text = await res.text();
      } catch (e) {
        if (signal?.aborted || e?.name === "AbortError") throw e;
        if (retryable && attempt < this.retries) {
          await delay(500 * 2 ** attempt, undefined, { signal });
          continue;
        }
        throw e;
      }
      let json;
      try { json = JSON.parse(text); } catch { json = null; }
      const object = json !== null && typeof json === "object" && !Array.isArray(json);
      if (res.ok) {
        if (res.status === 204) return {};
        if (!object) throw new MosaikError(res.status, { error: {
          code: "invalid_response", message: "Expected a JSON object from Mosaik.",
        } });
        return json;
      }
      const conflictInProgress = res.status === 409 && json?.error?.code === "in_progress";
      if (retryable && attempt < this.retries && (res.status === 429 || conflictInProgress || res.status >= 500)) {
        const retryAfter = Number(res.headers.get("retry-after"));
        await delay(retryAfter > 0 ? retryAfter * 1000 : 1000 * 2 ** attempt, undefined, { signal });
        continue;
      }
      if (raw && object && json.ok === false) return json;
      throw new MosaikError(res.status, object ? json : { error: { code: res.status === 401 ? "unauthorized" : "failed" } });
    }
  }

  async *_pages(path, query, items) {
    let q = { ...query };
    for (;;) {
      const page = await this.request("GET", path, { query: q });
      // Chats page with a cursor (no chat of the same time skipped); messages with before_ts.
      const cursor = page.next?.cursor;
      if (typeof cursor === "string" && cursor !== "") {
        if (cursor === q.cursor) {
          throw new MosaikError(200, { error: { code: "invalid_response", message: "Mosaik pagination did not advance." } });
        }
        for (const x of items(page.data) || []) yield x;
        const { before_ts, ...rest } = q;
        q = { ...rest, cursor };
        continue;
      }
      const next = page.next?.before_ts;
      if (next != null && (!Number.isFinite(next) || (q.before_ts > 0 && next >= q.before_ts))) {
        throw new MosaikError(200, { error: { code: "invalid_response", message: "Mosaik pagination did not advance." } });
      }
      for (const x of items(page.data) || []) yield x;
      if (next == null || next <= 0) return;
      q = { ...q, before_ts: next };
    }
  }

  async *_stream({ after, types, wait = 30, signal } = {}) {
    if (after === undefined) {
      const head = await this.request("GET", "/v1/events", { query: { after: Number.MAX_SAFE_INTEGER, limit: 1 }, signal });
      after = head.data.latest_seq;
    }
    for (;;) {
      const page = await this.request("GET", "/v1/events", { query: { after, types, wait_seconds: wait, limit: 100 }, signal });
      for (const ev of page.data.events) {
        signal?.throwIfAborted();
        yield ev;
      }
      after = page.data.next_after ?? after;
    }
  }
}

/**
 * Checks a webhook request: `header` is X-Mosaik-Signature, `body` the raw body (string or
 * Buffer, as received, before JSON.parse). Refuses a signature older than `toleranceSeconds`.
 */
export function verifyWebhook(secret, header, body, toleranceSeconds = 300) {
  if (!secret || !header) return false;
  const parts = Object.fromEntries(String(header).split(",").map((p) => p.trim().split("=", 2)));
  const t = Number(parts.t);
  if (!Number.isFinite(t) || Math.abs(Date.now() / 1000 - t) > toleranceSeconds || !parts.v1) return false;
  const want = createHmac("sha256", secret).update(`${t}.`).update(body).digest("hex");
  return parts.v1.length === want.length && timingSafeEqual(Buffer.from(parts.v1), Buffer.from(want));
}

export default Mosaik;
