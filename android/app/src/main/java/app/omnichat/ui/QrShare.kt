package app.omnichat.ui

import app.omnichat.Qr
import java.net.Inet4Address
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.io.BufferedInputStream
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.URLDecoder
import java.security.SecureRandom
import java.util.concurrent.Semaphore
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread

/**
 * Shows a login QR code on another screen of the same Wi-Fi: a tiny web page served by the
 * phone at a short address (`192.168.1.42:8080`), which asks for a 6-digit code shown on the
 * phone and then follows the QR code as it changes. Needed when the network's app runs on this
 * very phone and can only scan a QR code (Signal's linked devices).
 *
 * The page is plain http on the local network, so it is kept narrow: the code lets in one
 * browser only (the session is tied to its address, and a new code is drawn as soon as it is
 * used); five wrong codes in all and the page closes for good (it is started again from the
 * phone); the page closes by itself after [LIFETIME_MS] and when the login screen goes away.
 * A few browsers at a time, short requests only: anything else on the network is turned away.
 */
class QrShareServer {
    @Volatile var data: String = ""

    /** The code to type on the page, shown on the phone. Drawn again once used. */
    @Volatile var pin: String = newPin()
        private set
    private var server: ServerSocket? = null

    /** Why the page closed by itself ("locked": too many wrong codes, "expired"), or "". */
    @Volatile var closed: String = ""
        private set

    // Given to the browser once the code is right, for its address only: the picture is served
    // only with it.
    @Volatile private var session = ""
    @Volatile private var sessionFrom: java.net.InetAddress? = null
    @Volatile private var openUntil = 0L
    private val wrong = AtomicInteger()
    private val slots = Semaphore(MAX_CLIENTS)

    /** Starts serving and returns the address to type (no scheme), or null without a Wi-Fi address. */
    fun start(): String? {
        val ip = wifiAddress() ?: return null
        val s = PORTS.firstNotNullOfOrNull { port ->
            runCatching { ServerSocket().apply { reuseAddress = true; bind(InetSocketAddress(ip, port)) } }.getOrNull()
        } ?: return null
        server = s
        closed = ""
        wrong.set(0)
        session = ""
        sessionFrom = null
        pin = newPin()
        openUntil = System.currentTimeMillis() + LIFETIME_MS
        thread(name = "qr-share", isDaemon = true) {
            while (!s.isClosed) {
                if (System.currentTimeMillis() > openUntil) { closeFor("expired"); break }
                val c = runCatching { s.accept() }.getOrNull() ?: break
                if (!slots.tryAcquire()) { runCatching { c.close() }; continue }
                thread(isDaemon = true) {
                    try { runCatching { serve(c) }; runCatching { c.close() } } finally { slots.release() }
                }
            }
        }
        return "${ip.hostAddress}:${s.localPort}"
    }

    fun stop() {
        runCatching { server?.close() }
        server = null
        session = ""
        sessionFrom = null
    }

    private fun closeFor(why: String) { closed = why; stop() }

    /** Closes the page once its time is up (called by the screen every second). */
    fun tick() { if (server != null && System.currentTimeMillis() > openUntil) closeFor("expired") }

    private fun newPin() = "%06d".format(SecureRandom().nextInt(1_000_000))

    private fun newSession() = ByteArray(16).also { SecureRandom().nextBytes(it) }.joinToString("") { "%02x".format(it) }

    private class Request(val method: String, val path: String, val query: Map<String, String>, val form: Map<String, String>)

    private fun params(s: String): Map<String, String> = if (s.isEmpty()) emptyMap() else s.split("&").associate {
        it.substringBefore("=") to runCatching { URLDecoder.decode(it.substringAfter("=", ""), "UTF-8") }.getOrDefault("")
    }

    /** The request, read within bounds (line length, header count, body size, time), or null. */
    private fun read(input: InputStream): Request? {
        val deadline = System.currentTimeMillis() + 10_000
        fun line(): String? {
            val b = ByteArrayOutputStream()
            while (true) {
                if (System.currentTimeMillis() > deadline) return null
                val x = input.read()
                if (x < 0) return null
                if (x == '\n'.code) return b.toString("ISO-8859-1").trimEnd('\r')
                if (b.size() >= MAX_LINE) return null
                b.write(x)
            }
        }
        val first = line() ?: return null
        var length = 0
        for (i in 0..MAX_HEADERS) {
            val h = line() ?: return null
            if (h.isEmpty()) break
            if (i == MAX_HEADERS) return null
            if (h.substringBefore(':').trim().equals("content-length", true)) length = h.substringAfter(':').trim().toIntOrNull() ?: return null
        }
        if (length !in 0..MAX_BODY) return null
        val body = ByteArray(length)
        var got = 0
        while (got < length) {
            if (System.currentTimeMillis() > deadline) return null
            val n = input.read(body, got, length - got)
            if (n < 0) return null
            got += n
        }
        val parts = first.split(" ")
        val target = parts.getOrNull(1).orEmpty()
        return Request(
            parts.getOrNull(0).orEmpty().uppercase(), target.substringBefore("?"),
            params(target.substringAfter("?", "")), params(String(body, Charsets.ISO_8859_1)),
        )
    }

    private fun serve(c: Socket) {
        c.soTimeout = 5000
        val req = read(BufferedInputStream(c.getInputStream())) ?: return
        val out = c.getOutputStream()
        fun reply(status: String, type: String, body: ByteArray, extra: String = "") {
            out.write("HTTP/1.1 $status\r\nContent-Type: $type\r\nContent-Length: ${body.size}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n${extra}Connection: close\r\n\r\n".toByteArray())
            out.write(body)
            out.flush()
        }
        fun html(body: String) = reply("200 OK", "text/html; charset=utf-8", page(body).toByteArray())
        if (System.currentTimeMillis() > openUntil) { closeFor("expired"); reply("410 Gone", "text/plain", "Closed".toByteArray()); return }
        // The session only for the browser that typed the code.
        val s = session.takeIf { it.isNotEmpty() && c.inetAddress == sessionFrom }
        val let = s != null && req.query["s"] == s
        when (req.path) {
            "/", "" -> when {
                // The code is sent in the form's body, then the page is asked again with the
                // session (reloading it doesn't send the code again).
                req.method == "POST" -> when (val code = req.form["code"].orEmpty()) {
                    "" -> html(FORM)
                    pin -> {
                        // One use: the next browser needs the next code (shown on the phone).
                        val fresh = newSession()
                        session = fresh
                        sessionFrom = c.inetAddress
                        pin = newPin()
                        reply("303 See Other", "text/plain", ByteArray(0), "Location: /?s=$fresh\r\n")
                    }
                    else -> {
                        val n = wrong.incrementAndGet()
                        Thread.sleep(n.coerceAtMost(5) * 400L)
                        if (n >= MAX_WRONG) { closeFor("locked"); reply("410 Gone", "text/plain", "Closed".toByteArray()) }
                        else html("<p class=\"err\">Wrong code.</p>$FORM")
                    }
                }
                let -> html(qrBody(s!!))
                else -> html(FORM)
            }
            // Which code is shown now: the page only reloads the picture when this changes.
            "/v" -> when {
                !let -> reply("403 Forbidden", "text/plain", "Forbidden".toByteArray())
                else -> reply("200 OK", "text/plain", data.hashCode().toString(16).toByteArray())
            }
            "/qr.png" -> when {
                !let -> reply("403 Forbidden", "text/plain", "Forbidden".toByteArray())
                data.isEmpty() -> reply("204 No Content", "image/png", ByteArray(0))
                else -> reply("200 OK", "image/png", Qr.png(data, 720))
            }
            else -> reply("404 Not Found", "text/plain", "Not found".toByteArray())
        }
    }

    private fun wifiAddress(): Inet4Address? = runCatching {
        NetworkInterface.getNetworkInterfaces().toList()
            .filter { it.isUp && !it.isLoopback && !it.isVirtual }
            .sortedBy { if (it.name.startsWith("wlan")) 0 else 1 }
            .flatMap { it.inetAddresses.toList() }
            .filterIsInstance<Inet4Address>()
            .firstOrNull { it.isSiteLocalAddress }
    }.getOrNull()

    private companion object {
        // Short and easy to type first; any free port as a last resort.
        val PORTS = listOf(8080, 8000, 8888, 8081, 0)
        const val MAX_CLIENTS = 4
        const val MAX_LINE = 4096
        const val MAX_HEADERS = 40
        const val MAX_BODY = 256
        const val MAX_WRONG = 5
        const val LIFETIME_MS = 10 * 60_000L

        fun page(body: String) = """<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Mosaik · login code</title><style>
html,body{height:100%;margin:0}body{display:flex;flex-direction:column;align-items:center;justify-content:center;gap:18px;font-family:system-ui,sans-serif;background:#f2f2f7;color:#111;text-align:center;padding:16px;box-sizing:border-box}
h1,h2{font-size:20px;margin:0}p{margin:0;color:#555;font-size:14px;max-width:380px;line-height:1.4}
.box{width:340px;height:340px;max-width:80vw;max-height:80vw;background:#fff;border-radius:22px;box-shadow:0 8px 30px rgba(0,0,0,.12);padding:18px;box-sizing:content-box;display:flex;align-items:center;justify-content:center}
.box img{width:100%;height:100%;image-rendering:pixelated;display:block}.wait{color:#999;font-size:14px}
input{font-size:32px;width:5em;text-align:center;letter-spacing:.3em;padding:8px;border-radius:12px;border:1px solid #ccc}
button{font-size:18px;padding:10px 24px;margin-top:16px;border-radius:12px;border:0;background:#007aff;color:#fff}.err{color:#c00}
</style></head><body>$body</body></html>"""

        const val FORM = """<h2>Type the code shown in Mosaik on your phone</h2>
<form method="post" action="/"><input name="code" inputmode="numeric" maxlength="6" autofocus autocomplete="off"><br><button>Show the QR code</button></form>
<p>Only on a network you trust, such as your home Wi-Fi.</p>"""

        // The page asks every 2 s which code is shown and swaps the picture only once a new one
        // has fully loaded, in a box of fixed size: nothing moves or blinks.
        fun qrBody(session: String) = """<h1>Scan with Signal on your phone</h1>
<div class="box"><img id="q" alt="QR code" hidden><span class="wait" id="w">…</span></div>
<p>Signal → Settings → Linked devices → Link a new device</p>
<script>
const q=document.getElementById('q'),w=document.getElementById('w');let v='';
async function r(){try{const x=await fetch('/v?s=$session',{cache:'no-store'});if(x.status===403){location.replace('/');return}const n=await x.text();if(n===v)return;
const i=new Image();i.onload=()=>{q.src=i.src;q.hidden=false;w.hidden=true;v=n};i.src='/qr.png?s=$session&v='+n}catch(e){}}
r();setInterval(r,2000);
</script>"""
    }
}
