package app.omnichat

import android.content.ContentValues
import android.content.Context
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.MediaMuxer
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import java.io.File

/**
 * Records a call: both sides (our microphone and the other person's voice, as the call's
 * audio loop hands them over) mixed into one AAC file, saved in the phone's
 * Recordings/Mosaik folder when the recording stops.
 */
object CallRecorder {
    private const val RATE = 16000
    /** Whether a call is being recorded now (the call screen's button follows it). */
    val recording = MutableStateFlow(false)
    @Volatile private var enc: Encoder? = null

    @Synchronized
    fun start(context: Context, name: String) {
        if (enc != null) return
        val file = File(context.cacheDir, "call-${System.currentTimeMillis()}.m4a")
        enc = runCatching { Encoder(file, name) }.onFailure { Log.w("Omnichat", "Call recording couldn't start: ${it.message}") }.getOrNull()
        recording.value = enc != null
    }

    /** One 20 ms frame of each side (16 kHz, 16-bit mono); [mic] null when muted. */
    fun feed(mic: ByteArray?, micLen: Int, peer: ByteArray?) {
        val e = enc ?: return
        val n = maxOf(if (mic != null) micLen else 0, peer?.size ?: 0)
        if (n <= 0) return
        val mixed = ByteArray(n - n % 2)
        var i = 0
        while (i + 1 < mixed.size) {
            val a = if (mic != null && i + 1 < micLen) ((mic[i + 1].toInt() shl 8) or (mic[i].toInt() and 0xff)) else 0
            val b = if (peer != null && i + 1 < peer.size) ((peer[i + 1].toInt() shl 8) or (peer[i].toInt() and 0xff)) else 0
            val s = (a + b).coerceIn(-32768, 32767)
            mixed[i] = s.toByte()
            mixed[i + 1] = (s shr 8).toByte()
            i += 2
        }
        runCatching { e.write(mixed) }.onFailure { Log.w("Omnichat", "Call recording frame lost: ${it.message}") }
    }

    /** Ends the recording and saves it; returns where (for a short note), or null. */
    fun stop(context: Context): String? {
        val e = synchronized(this) { enc.also { enc = null } } ?: return null
        recording.value = false
        return runCatching {
            e.finish()
            save(context, e.file, e.title)
        }.onFailure { Log.w("Omnichat", "Call recording couldn't be saved: ${it.message}") }.getOrNull().also { e.file.delete() }
    }

    private fun save(context: Context, file: File, title: String): String {
        val stamp = java.text.SimpleDateFormat("yyyy-MM-dd HH-mm", java.util.Locale.ROOT).format(java.util.Date())
        val safe = title.replace(Regex("[\\\\/:*?\"<>|]"), "").trim().take(40).ifEmpty { "Call" }
        val folder = (if (Build.VERSION.SDK_INT >= 31) Environment.DIRECTORY_RECORDINGS else Environment.DIRECTORY_MUSIC) + "/Mosaik"
        val values = ContentValues().apply {
            put(MediaStore.Audio.Media.DISPLAY_NAME, "$safe $stamp.m4a")
            put(MediaStore.Audio.Media.MIME_TYPE, "audio/mp4")
            put(MediaStore.Audio.Media.RELATIVE_PATH, folder)
            put(MediaStore.Audio.Media.IS_PENDING, 1)
        }
        val resolver = context.contentResolver
        val uri = resolver.insert(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, values) ?: error("no place to save")
        resolver.openOutputStream(uri)?.use { out -> file.inputStream().use { it.copyTo(out) } } ?: error("can't write")
        values.clear()
        values.put(MediaStore.Audio.Media.IS_PENDING, 0)
        resolver.update(uri, values, null, null)
        return folder
    }

    /** PCM in, AAC in an MP4 file out. */
    private class Encoder(val file: File, val title: String) {
        private val codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_AAC)
        private val muxer = MediaMuxer(file.path, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
        private var track = -1
        private var samples = 0L
        private val info = MediaCodec.BufferInfo()

        init {
            val format = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_AAC, RATE, 1).apply {
                setInteger(MediaFormat.KEY_AAC_PROFILE, MediaCodecInfo.CodecProfileLevel.AACObjectLC)
                setInteger(MediaFormat.KEY_BIT_RATE, 48_000)
                setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, 16_384)
            }
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            codec.start()
        }

        @Synchronized
        fun write(pcm: ByteArray) {
            var off = 0
            while (off < pcm.size) {
                val idx = codec.dequeueInputBuffer(10_000)
                if (idx < 0) { drain(false); continue }
                val buf = codec.getInputBuffer(idx) ?: return
                buf.clear()
                val n = minOf(buf.remaining(), pcm.size - off)
                buf.put(pcm, off, n)
                codec.queueInputBuffer(idx, 0, n, samples * 1_000_000L / RATE, 0)
                samples += n / 2
                off += n
                drain(false)
            }
        }

        @Synchronized
        fun finish() {
            val idx = codec.dequeueInputBuffer(100_000)
            if (idx >= 0) codec.queueInputBuffer(idx, 0, 0, samples * 1_000_000L / RATE, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
            drain(true)
            runCatching { codec.stop() }
            codec.release()
            if (track >= 0) runCatching { muxer.stop() }
            muxer.release()
            if (track < 0) error("nothing recorded")
        }

        private fun drain(end: Boolean) {
            var waits = 0
            while (true) {
                val idx = codec.dequeueOutputBuffer(info, if (end) 10_000 else 0)
                when {
                    idx == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> { track = muxer.addTrack(codec.outputFormat); muxer.start() }
                    // At the end, give the encoder half a second at most to hand back the rest.
                    idx == MediaCodec.INFO_TRY_AGAIN_LATER -> if (!end || ++waits > 50) return
                    idx >= 0 -> {
                        val out = codec.getOutputBuffer(idx)
                        if (out != null && info.size > 0 && track >= 0 && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG == 0) {
                            out.position(info.offset); out.limit(info.offset + info.size)
                            muxer.writeSampleData(track, out, info)
                        }
                        codec.releaseOutputBuffer(idx, false)
                        if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) return
                    }
                }
            }
        }
    }
}
