// Makes the Ed25519 key pair for premium licences.
//   node tools/premium-keys.mjs
// The private key goes to the licence Worker only (wrangler secret put SIGNING_KEY); the public
// key is built into the app (PREMIUM_PUBLIC_KEY). Never commit the private key.
const kp = await crypto.subtle.generateKey({ name: "Ed25519" }, true, ["sign", "verify"])
const priv = Buffer.from(await crypto.subtle.exportKey("pkcs8", kp.privateKey)).toString("base64")
const pub = Buffer.from(await crypto.subtle.exportKey("raw", kp.publicKey)).toString("base64")
console.log(`PREMIUM_PUBLIC_KEY=${pub}`)
console.error(`\nSIGNING_KEY (private, for the Worker only):\n${priv}`)
