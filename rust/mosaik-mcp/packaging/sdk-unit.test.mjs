import assert from "node:assert/strict";
import test from "node:test";
import { Mosaik, MosaikError } from "./sdk-node/index.js";

const fixture = fetch => new Mosaik({ token: "fixture", fetch, retries: 2 });
const page = (chats, before_ts) => Response.json({ data: { chats }, ...(before_ts ? { next: { before_ts } } : {}) });

test("an interrupted response body retries a GET", async () => {
  let calls = 0;
  const api = fixture(async () => ++calls === 1
    ? new Response(new ReadableStream({ start(controller) { controller.error(new TypeError("socket closed")); } }))
    : Response.json({ data: { chats: [] } }));
  assert.deepEqual((await api.chats.list()).data.chats, []);
  assert.equal(calls, 2);
});

test("an interrupted response body never retries an unkeyed write", async () => {
  let calls = 0;
  const api = fixture(async () => {
    calls++;
    return new Response(new ReadableStream({ start(controller) { controller.error(new TypeError("socket closed")); } }));
  });
  await assert.rejects(api.messages.send("test-chat", "fixture-only"), /socket closed/);
  assert.equal(calls, 1);
});

test("a keyed write reuses the exact idempotency key after an interrupted body", async () => {
  const keys = [];
  const api = fixture(async (_url, init) => {
    keys.push(init.headers["idempotency-key"]);
    return keys.length === 1
      ? new Response(new ReadableStream({ start(controller) { controller.error(new TypeError("socket closed")); } }))
      : Response.json({ data: { id: "fixture-event" } });
  });
  assert.equal((await api.messages.send("test-chat", "fixture-only", { idempotencyKey: true })).data.id, "fixture-event");
  assert.equal(keys.length, 2);
  assert.ok(keys[0]);
  assert.equal(keys[0], keys[1]);
});

test("HTML with a success status is reported as a protocol error", async () => {
  const api = fixture(async () => new Response("<html>service unavailable</html>"));
  await assert.rejects(api.chats.list(), e => e instanceof MosaikError && e.code === "invalid_response");
});

test("a permanent conflict is not retried", async () => {
  let calls = 0;
  const api = fixture(async () => {
    calls++;
    return Response.json({ error: { code: "idempotency_mismatch" } }, { status: 409 });
  });
  await assert.rejects(api.messages.send("test-chat", "fixture-only", { idempotencyKey: "fixture-key" }), e => e.code === "idempotency_mismatch");
  assert.equal(calls, 1);
});

test("an unknown write outcome is surfaced immediately without a new request", async () => {
  let calls = 0;
  const api = fixture(async () => {
    calls++;
    return Response.json({ error: { code: "outcome_unknown" } }, { status: 409, headers: { "retry-after": "0.001" } });
  });
  await assert.rejects(api.messages.send("test-chat", "fixture-only", { idempotencyKey: "fixture-key" }), e => e.code === "outcome_unknown");
  assert.equal(calls, 1);
});

test("repeated pagination cursor stops before yielding duplicate entries", async () => {
  let calls = 0;
  const api = fixture(async () => { calls++; return page(["a"], 100); });
  const it = api.chats.all();
  assert.equal((await it.next()).value, "a");
  await assert.rejects(it.next(), e => e.code === "invalid_response");
  assert.equal(calls, 2);
});

test("a progressing cursor works to the final page", async () => {
  const api = fixture(async url => url.searchParams.get("before_ts") ? page(["b"], null) : page(["a"], 100));
  const entries = [];
  for await (const chat of api.chats.all()) entries.push(chat);
  assert.deepEqual(entries, ["a", "b"]);
});

test("chats page with the cursor when the server gives one", async () => {
  const seen = [];
  const api = fixture(async url => {
    seen.push([url.searchParams.get("cursor"), url.searchParams.get("before_ts")]);
    const c = url.searchParams.get("cursor");
    if (!c) return Response.json({ data: { chats: ["a"] }, next: { cursor: "0:100:x", before_ts: 100 } });
    if (c === "0:100:x") return Response.json({ data: { chats: ["b"] }, next: { cursor: "0:100:w", before_ts: 100 } });
    return Response.json({ data: { chats: ["c"] } });
  });
  const entries = [];
  for await (const chat of api.chats.all()) entries.push(chat);
  assert.deepEqual(entries, ["a", "b", "c"], "two chats of the same time are both read");
  assert.deepEqual(seen, [[null, null], ["0:100:x", null], ["0:100:w", null]]);
});

test("the events stream can abort an outstanding request without retrying", async () => {
  const ctrl = new AbortController();
  let calls = 0, forwarded;
  let started;
  const seen = new Promise(resolve => { started = resolve; });
  const api = fixture(async (_url, init) => {
    calls++;
    forwarded = init.signal;
    started();
    await new Promise((resolve, reject) => init.signal?.addEventListener("abort", () => reject(init.signal.reason), { once: true }));
  });
  const pending = api.events.stream({ after: 0, signal: ctrl.signal }).next();
  await seen;
  assert.equal(forwarded, ctrl.signal);
  ctrl.abort();
  await assert.rejects(pending, e => e.name === "AbortError");
  assert.equal(calls, 1);
});

test("an abort interrupts response backoff before any retry", async () => {
  const ctrl = new AbortController();
  let calls = 0;
  const api = fixture(async () => {
    calls++;
    setTimeout(() => ctrl.abort(), 10);
    return Response.json({ error: { code: "rate_limited" } }, { status: 429, headers: { "retry-after": "60" } });
  });
  await assert.rejects(api.request("GET", "/v1/chats", { signal: ctrl.signal }), e => e.name === "AbortError");
  assert.equal(calls, 1);
});
