package app.omnichat

import android.app.ActivityManager
import android.content.Context
import android.media.AudioFormat
import android.media.MediaCodec
import android.media.MediaExtractor
import android.media.MediaFormat
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.BufferedOutputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.security.MessageDigest

/**
 * Voice messages to text, entirely on the phone: the model is downloaded once, when the user
 * asks for it, and then neither the sound nor the text goes anywhere.
 */
object Transcriber {
    /** A model the user may choose; [ram]: the phone's memory (GB) it is comfortable with. */
    enum class Model(val label: String, val text: String, val file: String, val size: Long, val sha256: String, val ram: Double) {
        TINY("Very light", "The fastest, makes mistakes.", "ggml-tiny-q5_1.bin", 32_152_673, "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7", 0.0),
        BASE("Light model", "Quick, fine for clear voices.", "ggml-base-q5_1.bin", 59_707_625, "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898", 2.5),
        SMALL("Balanced", "Accurate, a few seconds per message.", "ggml-small-q5_1.bin", 190_085_487, "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb", 5.0),
        TURBO("Maximum", "The most accurate, slower and heavier.", "ggml-large-v3-turbo-q5_0.bin", 574_041_195, "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2", 9.0),
        ;
        val megabytes get() = size / 1_000_000
    }

    private const val SOURCE = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/"

    /** Which model is being downloaded, and how far (0..1). */
    val downloading = MutableStateFlow<Pair<Model, Float>?>(null)
    val error = MutableStateFlow<String?>(null)
    /** Grows when a model is downloaded, chosen or removed. */
    val version = MutableStateFlow(0)
    /** How far each transcription is (0..100), by message. */
    val progress = MutableStateFlow<Map<String, Int>>(emptyMap())
    private var job: Job? = null
    private val one = Mutex()

    private fun prefs(context: Context) = context.getSharedPreferences("transcripts", Context.MODE_PRIVATE)
    private fun dir(context: Context) = File(context.filesDir, "models").apply { mkdirs() }
    fun file(context: Context, m: Model) = File(dir(context), m.file)
    fun has(context: Context, m: Model) = file(context, m).length() == m.size

    fun ramGb(context: Context): Double {
        val info = ActivityManager.MemoryInfo()
        context.getSystemService(ActivityManager::class.java).getMemoryInfo(info)
        return info.totalMem / 1_073_741_824.0
    }

    fun recommended(context: Context): Model = Model.entries.last { it.ram <= ramGb(context) }

    /** The model in use (null: none downloaded). */
    fun chosen(context: Context): Model? {
        val want = prefs(context).getString("model", null)?.let { n -> Model.entries.firstOrNull { it.name == n } }
        return want?.takeIf { has(context, it) } ?: Model.entries.lastOrNull { has(context, it) }
    }

    fun choose(context: Context, m: Model) {
        prefs(context).edit().putString("model", m.name).apply()
        version.value++
    }

    fun remove(context: Context, m: Model) {
        file(context, m).delete()
        OmniApp.instance.scope.launch(Dispatchers.IO) { runCatching { (OmniApp.instance.core() as? app.omnichat.engine.RustEngine)?.engine?.transcribeRelease() } }
        version.value++
    }

    fun cancelDownload() { job?.cancel() }

    /** Downloads a model (from where it stopped last time), checks it, and uses it. */
    fun download(context: Context, m: Model) {
        if (downloading.value != null) return
        val app = context.applicationContext
        error.value = null
        downloading.value = m to 0f
        job = OmniApp.instance.scope.launch(Dispatchers.IO) {
            val part = File(dir(app), m.file + ".part")
            try {
                if (part.length() > m.size) part.delete()
                if (part.length() < m.size) {
                    val c = URL(SOURCE + m.file).openConnection() as HttpURLConnection
                    c.connectTimeout = 15_000; c.readTimeout = 30_000
                    if (part.length() > 0) c.setRequestProperty("Range", "bytes=${part.length()}-")
                    if (c.responseCode !in 200..299) throw java.io.IOException("HTTP ${c.responseCode}")
                    val append = c.responseCode == 206
                    var done = if (append) part.length() else 0L
                    c.inputStream.use { input ->
                        java.io.FileOutputStream(part, append).use { out ->
                            val buf = ByteArray(1 shl 16)
                            var told = 0L
                            while (true) {
                                ensureActive()
                                val n = input.read(buf)
                                if (n < 0) break
                                out.write(buf, 0, n)
                                done += n
                                if (done - told > 400_000) { told = done; downloading.value = m to done.toFloat() / m.size }
                            }
                        }
                    }
                }
                val sum = MessageDigest.getInstance("SHA-256")
                part.inputStream().use { s -> val b = ByteArray(1 shl 16); while (true) { val n = s.read(b); if (n < 0) break; sum.update(b, 0, n) } }
                if (sum.digest().joinToString("") { "%02x".format(it) } != m.sha256) {
                    part.delete()
                    throw java.io.IOException(tr("The file arrived damaged."))
                }
                part.renameTo(file(app, m))
                choose(app, m)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                error.value = tr("The model could not be downloaded.") + " " + (e.shown ?: "")
            } finally {
                downloading.value = null
                version.value++
            }
        }
    }

    // ---- Texts ----

    // Kept encrypted with the phone's data key (DataKey), like the drafts.
    fun known(context: Context, eventId: String): String? = prefs(context).getString("t:$eventId", null)?.let { DataKey.open(context, it) }

    /** A transcript, from here or from the engine (which keeps them for the search). */
    fun knownAnywhere(context: Context, core: app.omnichat.engine.EngineApi, eventId: String): String? =
        known(context, eventId) ?: runCatching { core.transcript(eventId) }.getOrNull()?.takeIf { it.isNotEmpty() }

    fun forget(context: Context) {
        val p = prefs(context)
        val e = p.edit()
        p.all.keys.filter { it.startsWith("t:") }.forEach { e.remove(it) }
        e.apply()
        OmniApp.instance.scope.launch(Dispatchers.IO) { runCatching { OmniApp.instance.core().forgetTranscripts() } }
    }

    /** Hands the transcripts made before the engine kept them over to it, once, for the search. */
    suspend fun handOver(context: Context, core: app.omnichat.engine.EngineApi) = withContext(Dispatchers.IO) {
        val p = prefs(context)
        if (p.getBoolean("handed_over", false)) return@withContext
        p.all.forEach { (k, v) -> if (k.startsWith("t:") && v is String) DataKey.open(context, v)?.let { t -> runCatching { core.setTranscript(k.removePrefix("t:"), t, "") } } }
        p.edit().putBoolean("handed_over", true).apply()
    }

    /** Transcripts older versions kept in the clear: encrypted once the data key is there. */
    fun sealAll(context: Context) = DataKey.sealPlain(context, prefs(context)) { it.startsWith("t:") }

    /** "" to find the language of each message. */
    fun language(context: Context): String = prefs(context).getString("language", "").orEmpty()
    fun setLanguage(context: Context, code: String) { prefs(context).edit().putString("language", code).apply(); version.value++ }

    suspend fun supported(): Boolean = withContext(Dispatchers.IO) {
        runCatching { (OmniApp.instance.core() as? app.omnichat.engine.RustEngine)?.engine?.transcribeSupported() }.getOrNull() == true
    }

    /** The text of a voice message (one at a time: it uses the processor fully). */
    suspend fun transcribe(context: Context, eventId: String, audio: String): String = withContext(Dispatchers.IO) {
        val model = chosen(context) ?: error("no model")
        val engine = (OmniApp.instance.core() as app.omnichat.engine.RustEngine).engine
        progress.value = progress.value + (eventId to 0)
        val follow = launch {
            OmniApp.instance.changes.collect { c ->
                if (c.kind == "transcript" && c.eventId == eventId) {
                    val n = runCatching { JSONObject(c.data).optInt("progress") }.getOrDefault(0)
                    progress.value = progress.value + (eventId to n)
                }
            }
        }
        try {
            one.withLock {
                val pcm = File(context.cacheDir, "voice-${System.nanoTime()}.f32")
                try {
                    toPcm(audio, pcm)
                    val o = JSONObject(engine.transcribe("", eventId, file(context, model).absolutePath, pcm.absolutePath, language(context)))
                    o.optString("text").also { if (it.isNotEmpty()) prefs(context).edit().putString("t:$eventId", DataKey.seal(context, it)).apply() }
                } finally {
                    pcm.delete()
                }
            }
        } finally {
            follow.cancel()
            progress.value = progress.value - eventId
        }
    }

    /** Decodes a voice message to what the model reads: 16 kHz, one channel, floats. */
    private fun toPcm(path: String, out: File) {
        val ex = MediaExtractor()
        var codec: MediaCodec? = null
        try {
            ex.setDataSource(path)
            val t = (0 until ex.trackCount).firstOrNull { ex.getTrackFormat(it).getString(MediaFormat.KEY_MIME).orEmpty().startsWith("audio/") } ?: error("no sound")
            ex.selectTrack(t)
            val f = ex.getTrackFormat(t)
            codec = MediaCodec.createDecoderByType(f.getString(MediaFormat.KEY_MIME)!!)
            codec.configure(f, null, null, 0)
            codec.start()
            var rate = f.getInteger(MediaFormat.KEY_SAMPLE_RATE)
            var channels = f.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
            var floats = false
            val info = MediaCodec.BufferInfo()
            var ended = false
            // Above 16 kHz: what the model can't hear (over 7 kHz) is filtered out first, else it would
            // fold back over the voice.
            var low: List<LowPass> = emptyList()
            var lowFor = 0
            var at = 0.0
            var last = 0f
            val buf = ByteBuffer.allocate(1 shl 16).order(ByteOrder.LITTLE_ENDIAN)
            BufferedOutputStream(out.outputStream(), 1 shl 16).use { o ->
                fun flush() { o.write(buf.array(), 0, buf.position()); buf.clear() }
                fun sample(raw: Float) {
                    if (lowFor != rate) {
                        lowFor = rate
                        low = if (rate > 16_000) listOf(LowPass(7000.0, rate, 0.541), LowPass(7000.0, rate, 1.307)) else emptyList()
                    }
                    var v = raw
                    for (f2 in low) v = f2.next(v)
                    val step = 16_000.0 / rate
                    at += step
                    while (at >= 1.0) {
                        at -= 1.0
                        // Between the last sample and this one, at the moment asked for.
                        val k = (1.0 - at / step).coerceIn(0.0, 1.0).toFloat()
                        if (buf.remaining() < 4) flush()
                        buf.putFloat(last + (v - last) * k)
                    }
                    last = v
                }
                while (true) {
                    if (!ended) {
                        val i = codec.dequeueInputBuffer(10_000)
                        if (i >= 0) {
                            val size = ex.readSampleData(codec.getInputBuffer(i)!!, 0)
                            if (size < 0) { codec.queueInputBuffer(i, 0, 0, 0, MediaCodec.BUFFER_FLAG_END_OF_STREAM); ended = true }
                            else { codec.queueInputBuffer(i, 0, size, ex.sampleTime, 0); ex.advance() }
                        }
                    }
                    val i = codec.dequeueOutputBuffer(info, 10_000)
                    if (i == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                        val of = codec.outputFormat
                        rate = of.getInteger(MediaFormat.KEY_SAMPLE_RATE)
                        channels = of.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
                        floats = of.containsKey(MediaFormat.KEY_PCM_ENCODING) && of.getInteger(MediaFormat.KEY_PCM_ENCODING) == AudioFormat.ENCODING_PCM_FLOAT
                    } else if (i >= 0) {
                        val b = codec.getOutputBuffer(i)!!.order(ByteOrder.nativeOrder())
                        b.position(info.offset); b.limit(info.offset + info.size)
                        if (floats) {
                            val s = b.asFloatBuffer()
                            while (s.remaining() >= channels) { var v = 0f; repeat(channels) { v += s.get() }; sample(v / channels) }
                        } else {
                            val s = b.asShortBuffer()
                            while (s.remaining() >= channels) { var v = 0f; repeat(channels) { v += s.get() / 32768f }; sample(v / channels) }
                        }
                        codec.releaseOutputBuffer(i, false)
                        if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) break
                    }
                }
                // The model wants a second at least.
                flush()
                val missing = 16_000 + 1600 - (out.length() / 4).toInt()
                if (missing > 0) o.write(ByteArray(missing * 4))
            }
        } finally {
            runCatching { codec?.stop() }
            codec?.release()
            ex.release()
        }
    }

    /** One second-order low-pass (two in a row make a fourth-order Butterworth). */
    private class LowPass(cut: Double, rate: Int, q: Double) {
        private val w = 2 * Math.PI * cut / rate
        private val alpha = Math.sin(w) / (2 * q)
        private val a0 = 1 + alpha
        private val b0 = (1 - Math.cos(w)) / 2 / a0
        private val b1 = (1 - Math.cos(w)) / a0
        private val a1 = -2 * Math.cos(w) / a0
        private val a2 = (1 - alpha) / a0
        private var x1 = 0.0; private var x2 = 0.0; private var y1 = 0.0; private var y2 = 0.0
        fun next(x: Float): Float {
            val y = b0 * x + b1 * x1 + b0 * x2 - a1 * y1 - a2 * y2
            x2 = x1; x1 = x.toDouble(); y2 = y1; y1 = y
            return y.toFloat()
        }
    }
}
