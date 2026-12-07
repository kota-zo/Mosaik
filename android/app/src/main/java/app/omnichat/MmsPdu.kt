package app.omnichat

import java.io.ByteArrayOutputStream

/**
 * The MMS messages Mosaik reads and writes as the phone's SMS app, in their binary form
 * (OMA-WAP-MMS-ENC 1.2 headers, WSP values and multipart). Only what an SMS app needs:
 *
 * - reading the notice of a new MMS (m-notification-ind: where to download it from);
 * - reading a downloaded MMS (m-retrieve-conf: who, when, subject and its parts);
 * - writing the "received" answer (m-acknowledge-ind) and a text to a group (m-send-req).
 */
object MmsPdu {
    const val TYPE_SEND_REQ = 0x80
    const val TYPE_NOTIFICATION_IND = 0x82
    const val TYPE_RETRIEVE_CONF = 0x84
    const val TYPE_ACKNOWLEDGE_IND = 0x85

    private const val H_BCC = 0x81
    private const val H_CC = 0x82
    private const val H_CONTENT_LOCATION = 0x83
    private const val H_CONTENT_TYPE = 0x84
    private const val H_DATE = 0x85
    private const val H_FROM = 0x89
    private const val H_MESSAGE_ID = 0x8B
    private const val H_MESSAGE_TYPE = 0x8C
    private const val H_MMS_VERSION = 0x8D
    private const val H_SUBJECT = 0x96
    private const val H_TO = 0x97
    private const val H_TRANSACTION_ID = 0x98

    /** The WSP media types an MMS uses most, by their well-known number. */
    private val media = mapOf(
        0x00 to "*/*", 0x01 to "text/*", 0x02 to "text/html", 0x03 to "text/plain", 0x08 to "text/x-vCalendar",
        0x09 to "text/x-vCard", 0x1D to "image/gif", 0x1E to "image/jpeg", 0x1F to "image/tiff", 0x20 to "image/png",
        0x21 to "image/vnd.wap.wbmp", 0x22 to "application/vnd.wap.multipart.*", 0x23 to "application/vnd.wap.multipart.mixed",
        0x26 to "application/vnd.wap.multipart.alternative", 0x27 to "application/xml", 0x28 to "text/xml",
        0x33 to "application/vnd.wap.multipart.related",
    )
    /** Charsets by their IANA MIBenum. */
    private val charsets = mapOf(3 to "US-ASCII", 4 to "ISO-8859-1", 106 to "UTF-8", 1000 to "ISO-10646-UCS-2", 1015 to "UTF-16")

    class Part(val contentType: String, val charset: Int, val name: String, val contentId: String, val location: String, val data: ByteArray) {
        val text: String? get() = if (contentType.startsWith("text/") && contentType != "text/x-vCard") runCatching {
            String(data, charset(charsets[charset] ?: "UTF-8"))
        }.getOrNull() else null
    }

    class Message(
        val type: Int,
        val transactionId: String,
        val contentLocation: String,
        val messageId: String,
        val from: String,
        val to: List<String>,
        val cc: List<String>,
        val dateSeconds: Long,
        val subject: String,
        val contentType: String,
        val parts: List<Part>,
    )

    class ParseException(message: String) : Exception(message)

    private class Reader(val b: ByteArray, var at: Int = 0, val end: Int = b.size) {
        fun more() = at < end
        fun peek(): Int = if (at < end) b[at].toInt() and 0xFF else throw ParseException("MMS ends too early")
        fun byte(): Int = peek().also { at++ }
        fun bytes(n: Int): ByteArray {
            if (n < 0 || at + n > end) throw ParseException("MMS part longer than the message")
            return b.copyOfRange(at, at + n).also { at += n }
        }
        fun uintvar(): Long {
            var v = 0L
            repeat(5) {
                val c = byte()
                v = (v shl 7) or (c and 0x7F).toLong()
                if (c and 0x80 == 0) return v
            }
            throw ParseException("bad uintvar")
        }
        /** Value-length: 0..30 itself, 31 then a uintvar. */
        fun valueLength(): Int {
            val c = byte()
            return when {
                c < 31 -> c
                c == 31 -> uintvar().toInt()
                else -> throw ParseException("bad value length")
            }
        }
        fun text(): String {
            if (peek() == 0x7F) at++ // quote before a text starting with a high byte
            if (peek() == 0x22) at++ // quoted-string
            val start = at
            while (at < end && b[at].toInt() != 0) at++
            val s = String(b, start, at - start, Charsets.UTF_8)
            if (at < end) at++
            return s
        }
        fun longInteger(): Long {
            val n = byte()
            if (n > 30) throw ParseException("bad long integer")
            var v = 0L
            repeat(n) { v = (v shl 8) or byte().toLong() }
            return v
        }
        /** Integer-value: a short integer (high bit set) or a long one. */
        fun integer(): Long = if (peek() and 0x80 != 0) (byte() and 0x7F).toLong() else longInteger()

        /** Encoded-string-value: a text, or a length, a charset and a text. */
        fun encodedString(): String {
            val c = peek()
            if (c in 0x20..0x7F || c == 0 || c == 0x7F) return text()
            val len = valueLength()
            val stop = at + len
            val charset = integer().toInt()
            val startText = at
            var zero = startText
            while (zero < stop && b[zero].toInt() != 0) zero++
            val s = runCatching { String(b, startText, zero - startText, charset(charsets[charset] ?: "UTF-8")) }.getOrDefault("")
            at = stop
            return s
        }

        /** Skips a value of a header this reader doesn't use (its form tells its length). */
        fun skipValue() {
            val c = peek()
            when {
                c >= 0x80 -> at++ // short integer
                // (The length is read first: "at += valueLength()" would add it to the old position.)
                c <= 31 -> { val n = valueLength(); at += n } // value-length then data
                else -> text()
            }
        }
    }

    /** "+41790000001/TYPE=PLMN" → "+41790000001". */
    private fun address(raw: String) = raw.substringBefore("/TYPE=").trim()

    /** Content-type: well-known or text media type, with its charset and name parameters. */
    private fun contentType(r: Reader): Triple<String, Int, String> {
        val c = r.peek()
        if (c >= 0x80) return Triple(media[r.byte() and 0x7F] ?: "application/octet-stream", 0, "")
        if (c >= 0x20) return Triple(r.text(), 0, "")
        val len = r.valueLength()
        val stop = r.at + len
        val type = if (r.peek() >= 0x80) media[r.byte() and 0x7F] ?: "application/octet-stream" else if (r.peek() < 0x20) {
            // A long-integer media number.
            media[r.longInteger().toInt()] ?: "application/octet-stream"
        } else r.text()
        var charset = 0
        var name = ""
        while (r.at < stop) {
            val p = r.peek()
            if (p >= 0x80) {
                when (r.byte() and 0x7F) {
                    0x01 -> charset = r.integer().toInt()
                    0x05, 0x06, 0x17, 0x18 -> name = r.text()
                    0x03 -> r.integer()
                    else -> r.skipValue()
                }
            } else {
                r.text() // untyped parameter name
                if (r.at < stop) r.skipValue()
            }
        }
        r.at = stop
        return Triple(type, charset, name)
    }

    fun parse(pdu: ByteArray): Message {
        val r = Reader(pdu)
        var type = 0
        var tid = ""
        var location = ""
        var mid = ""
        var from = ""
        val to = ArrayList<String>()
        val cc = ArrayList<String>()
        var date = 0L
        var subject = ""
        var ct = ""
        var parts: List<Part> = emptyList()
        while (r.more()) {
            val h = r.byte()
            if (h < 0x80) throw ParseException("unexpected byte in the MMS headers")
            when (h) {
                H_MESSAGE_TYPE -> type = r.byte()
                H_TRANSACTION_ID -> tid = r.text()
                H_MMS_VERSION -> r.byte()
                H_CONTENT_LOCATION -> location = r.text()
                H_MESSAGE_ID -> mid = r.text()
                H_DATE -> date = r.longInteger()
                H_SUBJECT -> subject = r.encodedString()
                H_TO -> to += address(r.encodedString())
                H_CC -> cc += address(r.encodedString())
                H_BCC -> r.encodedString()
                H_FROM -> {
                    val len = r.valueLength()
                    val stop = r.at + len
                    // 0x80: an address follows; 0x81: "insert my address" (no address).
                    if (r.byte() == 0x80) from = address(r.encodedString())
                    r.at = stop
                }
                H_CONTENT_TYPE -> {
                    ct = contentType(r).first
                    // The content type is the last header: the body follows.
                    parts = if (ct.startsWith("application/vnd.wap.multipart")) multipart(r) else listOf(Part(ct, 0, "", "", "", r.bytes(r.end - r.at)))
                    break
                }
                else -> r.skipValue()
            }
        }
        return Message(type, tid, location, mid, from, to, cc, date, subject, ct, parts)
    }

    private fun multipart(r: Reader): List<Part> {
        val count = r.uintvar().toInt()
        val out = ArrayList<Part>()
        repeat(count) {
            val headersLength = r.uintvar().toInt()
            val dataLength = r.uintvar().toInt()
            val headersEnd = r.at + headersLength
            val (type, charset, name) = contentType(r)
            var cid = ""
            var loc = ""
            while (r.at < headersEnd) {
                val h = r.peek()
                if (h >= 0x80) {
                    r.at++
                    when (h) {
                        0xC0 -> cid = r.text().trim('<', '>') // Content-ID
                        0x8E -> loc = r.text() // Content-Location
                        else -> runCatching { r.skipValue() }.onFailure { r.at = headersEnd }
                    }
                } else {
                    r.text() // a header by name
                    if (r.at < headersEnd) r.text()
                }
            }
            r.at = headersEnd
            out += Part(type, charset, name.ifEmpty { loc }, cid, loc, r.bytes(dataLength))
        }
        return out
    }

    // ---- Writing ----

    private class Writer {
        val out = ByteArrayOutputStream()
        fun byte(b: Int) = out.write(b and 0xFF)
        fun bytes(b: ByteArray) = out.write(b)
        fun text(s: String) {
            val b = s.toByteArray(Charsets.UTF_8)
            if (b.isNotEmpty() && (b[0].toInt() and 0xFF) >= 0x80) byte(0x7F)
            bytes(b)
            byte(0)
        }
        fun uintvar(v: Long) {
            val groups = ArrayList<Int>()
            var x = v
            do { groups.add((x and 0x7F).toInt()); x = x shr 7 } while (x > 0)
            for (i in groups.indices.reversed()) byte(groups[i] or if (i > 0) 0x80 else 0)
        }
        fun valueLength(n: Int) = if (n < 31) byte(n) else { byte(31); uintvar(n.toLong()) }
        fun longInteger(v: Long) {
            val b = ArrayList<Int>()
            var x = v
            do { b.add((x and 0xFF).toInt()); x = x shr 8 } while (x > 0)
            byte(b.size)
            for (i in b.indices.reversed()) byte(b[i])
        }
        fun header(h: Int, value: Writer.() -> Unit) { byte(h); value() }
    }

    private fun Writer.common(type: Int, transactionId: String) {
        header(H_MESSAGE_TYPE) { byte(type) }
        header(H_TRANSACTION_ID) { text(transactionId) }
        header(H_MMS_VERSION) { byte(0x92) } // 1.2
    }

    /** "Received": sent once a downloaded MMS is stored, so the network stops offering it. */
    fun acknowledge(transactionId: String): ByteArray = Writer().run {
        common(TYPE_ACKNOWLEDGE_IND, transactionId)
        header(0x91) { byte(0x81) } // report allowed: no
        out.toByteArray()
    }

    /** A text to several numbers, as one MMS: a SMIL layout and the text, in UTF-8. */
    fun sendText(to: List<String>, text: String, transactionId: String): ByteArray = Writer().run {
        common(TYPE_SEND_REQ, transactionId)
        header(H_DATE) { longInteger(System.currentTimeMillis() / 1000) }
        header(H_FROM) { valueLength(1); byte(0x81) } // the network puts our number
        for (n in to) header(H_TO) { text("$n/TYPE=PLMN") }
        header(0x8A) { byte(0x80) } // message class: personal
        header(0x86) { byte(0x81) } // delivery report: no
        header(0x90) { byte(0x81) } // read report: no
        header(H_CONTENT_TYPE) {
            val body = Writer().apply {
                byte(0x80 or 0x33) // multipart.related
                byte(0x80 or 0x0A); text("<smil>") // start
                byte(0x80 or 0x09); text("application/smil") // type
            }.out.toByteArray()
            valueLength(body.size); bytes(body)
        }
        val smil = ("<smil><head><layout><root-layout/><region id=\"Text\" top=\"0\" left=\"0\" height=\"100%\" width=\"100%\"/></layout></head>" +
            "<body><par dur=\"5000ms\"><text src=\"text_0.txt\" region=\"Text\"/></par></body></smil>").toByteArray()
        uintvar(2)
        part(this, Writer().apply { text("application/smil") }.out.toByteArray(), "<smil>", "smil.xml", smil)
        part(this, Writer().apply { byte(0x80 or 0x03); byte(0x80 or 0x01); byte(0x80 or 106) }.out.toByteArray().let { p ->
            Writer().apply { valueLength(p.size); bytes(p) }.out.toByteArray()
        }, "<text_0>", "text_0.txt", text.toByteArray(Charsets.UTF_8))
        out.toByteArray()
    }

    private fun part(w: Writer, contentType: ByteArray, cid: String, location: String, data: ByteArray) {
        val headers = Writer().apply {
            bytes(contentType)
            byte(0xC0); byte(0x22); text(cid) // Content-ID, quoted
            byte(0x8E); text(location) // Content-Location
        }.out.toByteArray()
        w.uintvar(headers.size.toLong())
        w.uintvar(data.size.toLong())
        w.bytes(headers)
        w.bytes(data)
    }
}
