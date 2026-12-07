package app.omnichat.ui

import java.io.ByteArrayOutputStream
import java.io.File

/**
 * Rewrites the Ogg/Opus file Android's recorder makes into the usual layout: Android puts
 * each 20 ms packet on its own page and never marks the end of the stream, which some
 * players (WhatsApp among them) refuse. Here the header pages are kept, audio packets are
 * grouped about a second per page, and the last page carries the end-of-stream flag.
 */
object OggOpus {
    private class Page(val flags: Int, val granule: Long, val serial: Int, val packets: List<ByteArray>, val continued: Boolean)

    fun normalize(file: File): Boolean = runCatching {
        val data = file.readBytes()
        val packets = mutableListOf<ByteArray>()
        var serial = 0
        var i = 0
        val partial = ByteArrayOutputStream()
        while (i + 27 <= data.size) {
            if (data[i] != 'O'.code.toByte() || data[i + 1] != 'g'.code.toByte() || data[i + 2] != 'g'.code.toByte() || data[i + 3] != 'S'.code.toByte()) return false
            serial = le32(data, i + 14)
            val n = data[i + 26].toInt() and 0xff
            var off = i + 27 + n
            for (s in 0 until n) {
                val len = data[i + 27 + s].toInt() and 0xff
                partial.write(data, off, len)
                off += len
                if (len < 255) { packets.add(partial.toByteArray()); partial.reset() }
            }
            i = off
        }
        if (packets.size < 3 || !String(packets[0], 0, 8, Charsets.US_ASCII).startsWith("OpusHead")) return false
        val out = ByteArrayOutputStream()
        var seq = 0
        // Headers: OpusHead alone on the first page (beginning of stream), OpusTags on the next.
        writePage(out, 0x02, 0, serial, seq++, listOf(packets[0]))
        writePage(out, 0x00, 0, serial, seq++, listOf(packets[1]))
        val audio = packets.drop(2)
        var granule = 0L
        var page = mutableListOf<ByteArray>()
        var segments = 0
        audio.forEachIndexed { k, p ->
            val segs = p.size / 255 + 1
            if (page.isNotEmpty() && (segments + segs > 255 || page.size >= 50)) {
                writePage(out, 0, granule, serial, seq++, page)
                page = mutableListOf(); segments = 0
            }
            page.add(p); segments += segs
            granule += samples(p)
            if (k == audio.lastIndex) writePage(out, 0x04, granule, serial, seq++, page)
        }
        file.writeBytes(out.toByteArray())
        true
    }.getOrDefault(false)

    /** Samples (at 48 kHz) in one Opus packet, from its TOC byte (RFC 6716 §3.1). */
    private fun samples(p: ByteArray): Int {
        if (p.isEmpty()) return 0
        val toc = p[0].toInt() and 0xff
        val config = toc shr 3
        val frame = when {
            config < 12 -> intArrayOf(480, 960, 1920, 2880)[config and 3]
            config < 16 -> intArrayOf(480, 960)[config and 1]
            else -> intArrayOf(120, 240, 480, 960)[config and 3]
        }
        val count = when (toc and 3) {
            0 -> 1
            1, 2 -> 2
            else -> if (p.size > 1) p[1].toInt() and 0x3f else 1
        }
        return frame * count
    }

    private fun writePage(out: ByteArrayOutputStream, flags: Int, granule: Long, serial: Int, seq: Int, packets: List<ByteArray>) {
        val lacing = ByteArrayOutputStream()
        packets.forEach { p ->
            var left = p.size
            while (left >= 255) { lacing.write(255); left -= 255 }
            lacing.write(left)
        }
        val lace = lacing.toByteArray()
        val header = ByteArray(27)
        "OggS".toByteArray().copyInto(header)
        header[4] = 0
        header[5] = flags.toByte()
        for (b in 0 until 8) header[6 + b] = (granule shr (8 * b)).toByte()
        for (b in 0 until 4) header[14 + b] = (serial shr (8 * b)).toByte()
        for (b in 0 until 4) header[18 + b] = (seq shr (8 * b)).toByte()
        header[26] = lace.size.toByte()
        val page = ByteArrayOutputStream()
        page.write(header); page.write(lace); packets.forEach { page.write(it) }
        val bytes = page.toByteArray()
        val crc = crc(bytes)
        for (b in 0 until 4) bytes[22 + b] = (crc shr (8 * b)).toByte()
        out.write(bytes)
    }

    private fun le32(d: ByteArray, o: Int) =
        (d[o].toInt() and 0xff) or ((d[o + 1].toInt() and 0xff) shl 8) or ((d[o + 2].toInt() and 0xff) shl 16) or ((d[o + 3].toInt() and 0xff) shl 24)

    private val table = IntArray(256) { n ->
        var r = n shl 24
        repeat(8) { r = if (r and 0x80000000.toInt() != 0) (r shl 1) xor 0x04c11db7 else r shl 1 }
        r
    }

    private fun crc(d: ByteArray): Int {
        var c = 0
        for (b in d) c = (c shl 8) xor table[((c ushr 24) xor (b.toInt() and 0xff)) and 0xff]
        return c
    }
}
