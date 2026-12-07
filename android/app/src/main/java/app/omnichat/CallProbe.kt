package app.omnichat

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.File
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.abs

/** One DUMP-protected test call. Peer selectors and call IDs stay in memory. */
internal object CallProbe {
    private val handler = Handler(Looper.getMainLooper())
    private val networks = setOf("whatsapp", "signal", "telegram", "instagram")
    private const val RATE = 16000
    private const val MAX_BYTES = RATE * 2 * 60
    @Volatile private var active: Trial? = null

    private class Trial(val network: String, val peer: String?, val tone: Boolean, val dir: File, val startedMs: Long, val logOffset: Long) {
        val outgoing = peer == null
        var id: String? = null
        var connected = false
        var reason = "unspecified"
        var toneFrames = 0
        var audioFailed = false
        var micSamples = 0L
        var micPeak = 0
        var videoShown = 0
        var videoSent = 0
        var pcmBytes = 0
        var wavFailed = false
        var file: RandomAccessFile? = null

        fun status(event: String) {
            runCatching {
                File(dir, "status.tmp").apply {
                    writeText("run_ms=$startedMs\nlog_offset=$logOffset\nreason=$reason\nnetwork=$network\noutgoing=$outgoing\nevent=$event\ntone=$tone\ntone_frames=$toneFrames\nconnected=$connected\nmic_samples=$micSamples\nmic_peak=$micPeak\nreceived_samples=${pcmBytes / 2}\nwav_error=$wavFailed\nvideo_frames_shown=$videoShown\nvideo_frames_sent=$videoSent\n")
                    check(renameTo(File(dir, "status.txt")))
                }
            }.onFailure { Log.w("Omnichat", "Could not write call probe status") }
        }

        fun header() {
            val bytes = ByteBuffer.allocate(44).order(ByteOrder.LITTLE_ENDIAN)
            bytes.put("RIFF".toByteArray()).putInt(36 + pcmBytes).put("WAVEfmt ".toByteArray())
                .putInt(16).putShort(1).putShort(1).putInt(RATE).putInt(2 * RATE)
                .putShort(2).putShort(16).put("data".toByteArray()).putInt(pcmBytes)
            file?.seek(0)
            file?.write(bytes.array())
        }
    }

    @Synchronized
    fun arm(context: Context, network: String, peer: String?, room: String?, tone: Boolean, startedMs: Long, video: Boolean = false): Boolean {
        if (!GoSide.callTestLogging() || active != null || network !in networks ||
            (peer.isNullOrBlank() == room.isNullOrBlank()) || Calls.current.value?.state in setOf("ringing", "connecting", "connected")) {
            Log.w("Omnichat", "Could not arm call probe (build, selector or active call)")
            return false
        }
        val base = context.getExternalFilesDir(null) ?: return false
        val t = Trial(network, peer?.takeIf { it.isNotBlank() }, tone, File(base, "call-probe"), startedMs, File(context.filesDir, "core/logs/call-test.log").length())
        try {
            t.dir.mkdirs()
            t.file = RandomAccessFile(File(t.dir, "received.wav"), "rw")
            t.file!!.setLength(0)
            t.header()
        } catch (_: java.io.IOException) {
            runCatching { t.file?.close() }
            t.wavFailed = true
            t.status("recording_open_failed")
            return false
        }
        context.getSharedPreferences("test", Context.MODE_PRIVATE).edit().remove("autoanswer_until").apply()
        active = t
        t.status("armed")
        handler.postDelayed({ expire(t) }, 90_000)
        if (!room.isNullOrBlank()) OmniApp.instance.scope.launch {
            runCatching {
                val core = OmniApp.instance.core()
                val details = JSONObject(core.roomInfo(room))
                if (details.optString("network") != network || !details.optBoolean("is_dm")) {
                    synchronized(this@CallProbe) { if (active === t) finish(t, "wrong_room_or_network") }
                    return@launch
                }
                if (active !== t) return@launch
                if (video) core.startVideoCall(room) else core.startCall(room)
            }
                .onSuccess { bindOutgoing(t, it) }
                .onFailure {
                    synchronized(this@CallProbe) {
                        if (active === t) {
                            t.reason = reason(it.message)
                            finish(t, "dial_failed")
                        }
                    }
                }
        }
        return true
    }

    @Synchronized
    private fun bindOutgoing(t: Trial, id: String) {
        if (active !== t) {
            hangup(id)
            return
        }
        t.id = id
        Calls.current.value?.takeIf { it.id == id }?.let { onState(it, "") }
    }

    @Synchronized
    fun onState(info: CallInfo, peer: String): Boolean {
        val t = active ?: return false
        if (info.network != t.network || info.outgoing != t.outgoing) return false
        var answer = false
        if (t.id == null && !t.outgoing && info.state == "ringing" && peer == t.peer) {
            t.id = info.id
            answer = true
        }
        if (info.id != t.id) return false
        when (info.state) {
            "ended" -> {
                t.reason = reason(info.reason)
                finish(t, result(t))
            }
            "ringing", "connecting", "connected" -> {
                if (info.state == "connected" && !t.connected) {
                    t.connected = true
                    handler.postDelayed({ expire(t) }, 30_000)
                    // A video call under test: decode without a screen, send a test pattern.
                    if (info.video && t.tone) VideoLink.startProbe(info.id)
                }
                t.status(info.state)
            }
        }
        return answer
    }

    fun isActive() = active != null

    fun videoShown(id: String) { active?.takeIf { it.id == id }?.let { synchronized(this) { it.videoShown++ } } }

    fun videoSent(id: String) { active?.takeIf { it.id == id }?.let { synchronized(this) { it.videoSent++ } } }

    @Synchronized
    fun accepts(id: String) = active?.id == id

    @Synchronized
    fun answerFailed(id: String) {
        val t = active ?: return
        if (t.id != id) return
        finish(t, "answer_failed")
        hangup(id)
    }

    // A deterministic source for unattended tests when Android silences a background mic.
    // The incoming recording still comes exclusively from the remote decoder.
    private val toneFrame = ByteBuffer.allocate(640).order(ByteOrder.LITTLE_ENDIAN).apply {
        for (i in 0 until 320) putShort((8000 * kotlin.math.sin(2 * Math.PI * 1000 * i / RATE)).toInt().toShort())
    }.array()
    private val quietFrame = ByteArray(640)

    fun tone(id: String): ByteArray? {
        if (active?.tone != true) return null
        synchronized(this) {
            val t = active ?: return null
            if (!t.tone || id != t.id) return null
            return if (t.toneFrames++ % 50 < 25) toneFrame else quietFrame
        }
    }

    @Synchronized
    fun audioFailed(id: String) {
        active?.takeIf { it.id == id }?.audioFailed = true
    }

    fun audio(id: String, mic: ByteArray, got: Int, out: ByteArray?) {
        if (active == null) return
        synchronized(this) {
            val t = active ?: return
            if (t.id != id) return
            t.micSamples += got.coerceAtLeast(0) / 2
            for (i in 0 until got - 1 step 2) {
                val sample = (mic[i].toInt() and 255) or (mic[i + 1].toInt() shl 8)
                t.micPeak = maxOf(t.micPeak, abs(sample))
            }
            if (out == null || t.wavFailed) return
            val count = minOf(out.size, MAX_BYTES - t.pcmBytes) and -2
            if (count > 0) try {
                t.file?.write(out, 0, count)
                t.pcmBytes += count
            } catch (_: java.io.IOException) {
                t.wavFailed = true
            }
        }
    }

    @Synchronized
    private fun expire(t: Trial) {
        if (active !== t) return
        val id = t.id
        finish(t, if (id == null) "no_matching_call" else result(t))
        if (id != null) hangup(id)
    }

    private fun hangup(id: String) {
        OmniApp.instance.scope.launch { runCatching { OmniApp.instance.core().declineCall(id) } }
    }

    // Arbitrary bridge errors may contain phone numbers, credentials or account IDs.
    private fun reason(message: String?): String {
        val text = message.orEmpty()
        return when {
            text in setOf("declined", "busy", "disconnected", "hung up", "no answer", "missed", "answered on another device") -> text
            text.contains("is not connected") || text.contains("not logged in") -> "account_offline"
            text.contains("a call is already in progress") -> "call_in_progress"
            text.contains("not reachable") -> "signaling_unavailable"
            text.contains("no response to JOIN") -> "join_timeout"
            text.contains("JOIN refused") -> "join_refused"
            text.contains("no usable SDP answer") -> "sdp_unavailable"
            text.contains("set SFU answer") -> "sdp_rejected"
            text.contains("chat not found") -> "room_missing"
            else -> "unspecified"
        }
    }

    private fun result(t: Trial) = when {
        !t.connected -> "never_connected"
        t.wavFailed -> "recording_failed"
        t.audioFailed -> "audio_io_failed"
        t.pcmBytes == 0 -> "no_decoded_audio"
        t.tone && t.toneFrames > 0 -> "local_pcm_with_test_tone"
        t.micSamples == 0L -> "no_microphone_input"
        t.micPeak == 0 -> "microphone_silent"
        else -> "local_pcm_observed"
    }

    private fun finish(t: Trial, event: String) {
        active = null
        t.id?.let { VideoLink.stopProbe(it) }
        runCatching { t.header() }.onFailure { t.wavFailed = true }
        runCatching { t.file?.close() }.onFailure { t.wavFailed = true }
        t.status(if (t.wavFailed) "recording_failed" else event)
    }
}
