// Makes the signed "where" document that moves every app to another server address, with no
// app update (engine: rust/omnicore/src/server.rs).
//   SIGNING_KEY=<the licence private key, PKCS#8 base64> node tools/server-move.mjs \
//     https://new-server.example [wss://new-relay.example] > server.json
// Then publish server.json at the root of the public repository's main branch (SERVER_DIRECTORY)
// and, while the old server still runs, set it there too: wrangler secret put WHERE_DOC.
// Apps look it up about once a week and whenever the server can't be reached; they only follow
// a document signed with the licence key and newer than the one they hold. The new server must
// run the same Worker with the same SIGNING_KEY, or licences stop working.
const [server, relay = ""] = process.argv.slice(2)
if (!/^https:\/\/[^/@\s]+/.test(server || "") || (relay && !/^wss:\/\/[^/@\s]+/.test(relay))) {
  console.error("usage: SIGNING_KEY=… node tools/server-move.mjs https://server [wss://relay]")
  process.exit(1)
}
if (!process.env.SIGNING_KEY) {
  console.error("SIGNING_KEY is missing (the licence private key, as given to the Worker)")
  process.exit(1)
}
const key = await crypto.subtle.importKey("pkcs8", Buffer.from(process.env.SIGNING_KEY, "base64"), { name: "Ed25519" }, false, ["sign"])
const doc = { v: 1, kind: "server", server: server.replace(/\/+$/, ""), relay: relay.replace(/\/+$/, ""), issued: Math.floor(Date.now() / 1000) }
const body = Buffer.from(JSON.stringify(doc)).toString("base64url")
const sig = Buffer.from(await crypto.subtle.sign({ name: "Ed25519" }, key, new TextEncoder().encode(body))).toString("base64url")
console.log(`${body}.${sig}`)
