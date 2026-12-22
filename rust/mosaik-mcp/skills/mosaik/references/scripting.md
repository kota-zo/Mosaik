# Scripts: many calls, one answer

`run_script` (MCP Agent) runs a [Rhai](https://rhai.rs) script next to the engine and returns only what the
script returns (its last expression) plus what it `print`s. Use it whenever you would otherwise
make more than ~3 tool calls in a row: the data stays out of your context.

The same scripts run from a terminal or a cron job: `mosaik-mcp script file.rhai`.

## Functions

| Function | Returns |
|---|---|
| `chats(limit)`, `chats(network, limit)` | `[{chat_id, name, network, kind, unread, last, preview, muted, pinned…}]` |
| `messages(chat_id, limit)` | `[{id, from, time, ts, text, media, reply_to, reactions…}]`, oldest → newest; `from` is `"me"` for the user |
| `find(name)` | chats whose name matches: `[{chat_id, name, network}]` |
| `search(words)` | messages containing them: `[{chat_id, chat, message_id, from, time, text}]` |
| `send(chat_id, text)` | the sent message |
| `api(method, #{arg: value, …})` | any engine method (see `explore`); JSON answers come back as maps/arrays |
| `wait(seconds)` | new message refs `[{chat_id, message_id, network}]` (empty after the timeout) |
| `explore(path)` | the catalog node, as in the tool |
| `sleep(ms)`, `now()`, `time(ms)`, `to_json(x)`, `print(x)` | |

Calls, deletions and public posts are refused in a script, and so is the same text, file or
forwarded message to more than 3 chats: use `mosaik_call` and `broadcast`, which ask the user.

Errors throw; catch them with `try { … } catch (e) { print(e) }`. Missing map fields are `()`,
so test with `c.unread != () && c.unread > 0`.

## Rhai in 30 seconds

```rhai
let x = 5;                      // variables
let m = #{ name: "Ana", n: 2 }; // object map; m.name, m["name"]
let a = [1, 2, 3]; a.push(4);   // arrays; a.len()
for c in chats(20) { … }        // loops; also while, loop, break, continue
if x > 3 { … } else { … }
fn short(t) { if t.len() > 80 { t.sub_string(0, 80) + "…" } else { t } }
`Hello ${m.name}`               // string interpolation (backticks)
a.filter(|v| v > 1).map(|v| v * 2)
```

## Examples

**Unread digest** (instead of list_chats + one read_messages per chat):

```rhai
let out = [];
for c in chats(100) {
    if c.unread == () { continue; }
    let msgs = messages(c.chat_id, 8).filter(|m| m.from != "me");
    out.push(#{ chat: c.name, network: c.network, chat_id: c.chat_id,
                last: msgs.map(|m| `${m.from}: ${m.text}`) });
}
out
```

**Who is waiting for my answer** (last message not from me, in a direct chat, under 3 days):

```rhai
let since = now() - 3 * 86400000;
let waiting = [];
for c in chats(150) {
    if c.kind != "direct" { continue; }
    let last = messages(c.chat_id, 1);
    if last.len() == 1 && last[0].from != "me" && last[0].ts > since {
        waiting.push(#{ chat: c.name, chat_id: c.chat_id, said: last[0].text, at: last[0].time });
    }
}
waiting
```

**Mute every WhatsApp group** (a feature with no tool of its own: `explore("set_muted")`):

```rhai
let n = 0;
for c in chats("whatsapp", 200) {
    if c.kind == "group" && c.muted == () {
        api("set_muted", #{ room_id: c.chat_id, until: -1 });
        n += 1;
    }
}
`${n} groups muted`
```

**Send the same reminder to a few people, at a human pace** (only when the user asked):

```rhai
for name in ["Ana", "Marc"] {
    let hits = find(name);
    if hits.len() == 0 { print(`no chat for ${name}`); continue; }
    send(hits[0].chat_id, "Reminder: dinner at 8 tonight 🙂");
    sleep(3000);
}
"done"
```

**Answer bot for a few minutes** (watching; stop with the timeout):

```rhai
let end = now() + 5 * 60000;
while now() < end {
    for r in wait(60) {
        let m = messages(r.chat_id, 1);
        if m.len() == 1 && m[0].from != "me" && m[0].text.contains("ping") {
            send(r.chat_id, "pong");
        }
    }
}
```

Keep results small: return names, ids and short texts, not whole objects.
