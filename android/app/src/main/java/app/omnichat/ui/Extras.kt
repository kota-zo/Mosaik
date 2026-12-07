package app.omnichat.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.Icon
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.animation.core.animateFloat
import app.omnichat.tr
import android.content.Context
import android.media.MediaRecorder
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.unit.dp
import app.omnichat.Message
import app.omnichat.OmniApp
import app.omnichat.Repo
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.File

// --- Polls ---

fun Message.isPoll(): Boolean = content.has("org.matrix.msc3381.poll.start")

// --- Captions ---

/** A photo, video or file that can carry a caption (not a sticker or a voice message). */
fun captionEditable(msg: Message): Boolean =
    msg.msgType in setOf("m.image", "m.video", "m.file") && msg.content.optString("type") != "m.sticker" &&
        !msg.content.has("org.matrix.msc3245.voice") && msg.viewOnce() == null

/** A media message's caption: its own field, else the body when it isn't the file's name. */
fun captionOf(msg: Message): String = msg.content.optString("caption").ifEmpty {
    if (msg.content.has("filename") && msg.body != msg.content.optString("filename")) msg.body else ""
}

// --- Voice messages ---

/**
 * Records a voice message as Ogg/Opus (what WhatsApp, Signal and Telegram use for voice
 * notes) or AAC in MP4 (Meta's apps), keeping a waveform for the networks that show one.
 *
 * The microphone is read directly (48 kHz mono for Opus, 44.1 kHz for AAC) with the phone's
 * noise suppression, gain control and echo canceller when it has them, and encoded as it comes:
 * the recording starts at once (no word cut at the start), goes on a quarter of a second after
 * the finger is lifted (none cut at the end), and its length is the sound's own. A phone
 * without the encoder falls back to the system recorder.
 */
class VoiceRecorder(private val context: Context) {
    private var fallback: MediaRecorder? = null
    private var worker: Thread? = null
    @Volatile private var stopAtSamples = Long.MAX_VALUE
    @Volatile private var aborted = false
    @Volatile private var samples = 0L
    @Volatile private var failure: Throwable? = null
    private var rate = 48_000
    private var startedAt = 0L
    private val lock = Any()
    /** Loudness every 100 ms, 0..32767. */
    val levels = mutableListOf<Int>()
    var file: File? = null
        private set

    /** [aac]: AAC in MP4, what Instagram and Messenger use for their voice notes (they refuse Ogg). */
    fun start(aac: Boolean = false) {
        cancel()
        val out = File(context.cacheDir, "voice-${System.currentTimeMillis()}." + if (aac) "m4a" else "ogg")
        synchronized(lock) { levels.clear() }
        samples = 0; stopAtSamples = Long.MAX_VALUE; aborted = false; failure = null
        file = out
        startedAt = System.currentTimeMillis()
        val direct = runCatching { startDirect(aac, out) }
        if (direct.isFailure) {
            android.util.Log.w("omni-voice", "direct recording unavailable, system recorder used: ${direct.exceptionOrNull()?.message}")
            startFallback(aac, out)
        }
    }

    @android.annotation.SuppressLint("MissingPermission") // asked before the hold starts
    private fun startDirect(aac: Boolean, out: File) {
        rate = if (aac) 44_100 else 48_000
        val mime = if (aac) android.media.MediaFormat.MIMETYPE_AUDIO_AAC else android.media.MediaFormat.MIMETYPE_AUDIO_OPUS
        val format = android.media.MediaFormat.createAudioFormat(mime, rate, 1).apply {
            setInteger(android.media.MediaFormat.KEY_BIT_RATE, if (aac) 64_000 else 48_000)
            if (aac) setInteger(android.media.MediaFormat.KEY_AAC_PROFILE, android.media.MediaCodecInfo.CodecProfileLevel.AACObjectLC)
            setInteger(android.media.MediaFormat.KEY_MAX_INPUT_SIZE, 16_384)
        }
        val codec = android.media.MediaCodec.createEncoderByType(mime)
        try {
            codec.configure(format, null, null, android.media.MediaCodec.CONFIGURE_FLAG_ENCODE)
        } catch (e: Throwable) {
            codec.release(); throw e
        }
        val minBuf = android.media.AudioRecord.getMinBufferSize(rate, android.media.AudioFormat.CHANNEL_IN_MONO, android.media.AudioFormat.ENCODING_PCM_16BIT)
        val rec = android.media.AudioRecord(MediaRecorder.AudioSource.MIC, rate, android.media.AudioFormat.CHANNEL_IN_MONO, android.media.AudioFormat.ENCODING_PCM_16BIT, maxOf(minBuf * 2, rate / 5 * 2))
        if (rec.state != android.media.AudioRecord.STATE_INITIALIZED) {
            rec.release(); codec.release(); error("microphone not available")
        }
        val effects = listOfNotNull(
            if (android.media.audiofx.NoiseSuppressor.isAvailable()) runCatching { android.media.audiofx.NoiseSuppressor.create(rec.audioSessionId) }.getOrNull() else null,
            if (android.media.audiofx.AutomaticGainControl.isAvailable()) runCatching { android.media.audiofx.AutomaticGainControl.create(rec.audioSessionId) }.getOrNull() else null,
            if (android.media.audiofx.AcousticEchoCanceler.isAvailable()) runCatching { android.media.audiofx.AcousticEchoCanceler.create(rec.audioSessionId) }.getOrNull() else null,
        ).onEach { runCatching { it.enabled = true } }
        val muxer = try {
            android.media.MediaMuxer(out.absolutePath, if (aac) android.media.MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4 else android.media.MediaMuxer.OutputFormat.MUXER_OUTPUT_OGG)
        } catch (e: Throwable) {
            effects.forEach { it.release() }; rec.release(); codec.release(); throw e
        }
        codec.start()
        rec.startRecording()
        val rate = rate
        worker = Thread({
            try {
                encode(rec, codec, muxer, rate)
            } catch (e: Throwable) {
                failure = e
                android.util.Log.w("omni-voice", "recording failed: ${e.message}")
            } finally {
                runCatching { rec.stop() }
                rec.release()
                effects.forEach { runCatching { it.release() } }
                runCatching { codec.stop() }
                codec.release()
                runCatching { muxer.release() }
            }
        }, "voice-recorder").apply { priority = Thread.MAX_PRIORITY; start() }
    }

    private fun encode(rec: android.media.AudioRecord, codec: android.media.MediaCodec, muxer: android.media.MediaMuxer, rate: Int) {
        val frame = rate / 50 // 20 ms
        val pcm = ShortArray(frame)
        val bytes = java.nio.ByteBuffer.allocate(frame * 2).order(java.nio.ByteOrder.LITTLE_ENDIAN)
        val info = android.media.MediaCodec.BufferInfo()
        var track = -1
        var inputDone = false
        var peak = 0
        var inWindow = 0
        val window = rate / 10
        while (true) {
            if (!inputDone) {
                val idx = codec.dequeueInputBuffer(10_000)
                if (idx >= 0) {
                    val last = aborted || samples >= stopAtSamples
                    var n = 0
                    if (!last) {
                        n = rec.read(pcm, 0, frame)
                        if (n < 0) error("microphone read failed ($n)")
                    }
                    bytes.clear()
                    for (i in 0 until n) {
                        bytes.putShort(pcm[i])
                        val a = kotlin.math.abs(pcm[i].toInt())
                        if (a > peak) peak = a
                    }
                    val input = codec.getInputBuffer(idx)!!
                    input.clear()
                    bytes.flip()
                    input.put(bytes)
                    val pts = samples * 1_000_000L / rate
                    samples += n
                    inWindow += n
                    if (inWindow >= window) {
                        synchronized(lock) { levels.add(peak) }
                        peak = 0; inWindow = 0
                    }
                    codec.queueInputBuffer(idx, 0, n * 2, pts, if (last) android.media.MediaCodec.BUFFER_FLAG_END_OF_STREAM else 0)
                    if (last) inputDone = true
                }
            }
            while (true) {
                val o = codec.dequeueOutputBuffer(info, if (inputDone) 10_000 else 0)
                if (o == android.media.MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                    track = muxer.addTrack(codec.outputFormat)
                    muxer.start()
                } else if (o >= 0) {
                    val data = codec.getOutputBuffer(o)!!
                    val config = info.flags and android.media.MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0
                    if (!config && info.size > 0 && track >= 0 && !aborted) {
                        data.position(info.offset); data.limit(info.offset + info.size)
                        muxer.writeSampleData(track, data, info)
                    }
                    codec.releaseOutputBuffer(o, false)
                    if (info.flags and android.media.MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) {
                        if (track >= 0) muxer.stop()
                        return
                    }
                } else if (o == android.media.MediaCodec.INFO_TRY_AGAIN_LATER) {
                    break
                }
            }
        }
    }

    private fun startFallback(aac: Boolean, out: File) {
        // MediaRecorder(Context) is Android 12+; the plain constructor still works before.
        val r = if (android.os.Build.VERSION.SDK_INT >= 31) MediaRecorder(context) else @Suppress("DEPRECATION") MediaRecorder()
        r.setAudioSource(MediaRecorder.AudioSource.MIC)
        if (aac) {
            r.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4)
            r.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
            r.setAudioSamplingRate(44_100)
            r.setAudioEncodingBitRate(64_000)
        } else {
            r.setOutputFormat(MediaRecorder.OutputFormat.OGG)
            r.setAudioEncoder(MediaRecorder.AudioEncoder.OPUS)
            r.setAudioSamplingRate(48_000)
            r.setAudioEncodingBitRate(48_000)
        }
        r.setAudioChannels(1)
        r.setOutputFile(out.absolutePath)
        r.prepare()
        r.start()
        fallback = r
    }

    /** Call every ~100 ms while recording (the system recorder's loudness; the direct one keeps its own). */
    fun sample() {
        fallback?.let { r -> runCatching { r.maxAmplitude }.getOrNull()?.let { synchronized(lock) { levels.add(it) } } }
    }

    fun elapsedMs(): Long = when {
        worker != null -> samples * 1000 / rate
        fallback != null -> System.currentTimeMillis() - startedAt
        else -> 0
    }

    /** The last [n] loudness values, 0..1, for the live waveform. */
    fun recent(n: Int): List<Float> = synchronized(lock) { levels.takeLast(n) }.map { kotlin.math.sqrt(it / 32_767f).coerceIn(0f, 1f) }

    /** Stops (a quarter of a second later, not to cut the last word) and returns (file,
     *  duration ms, waveform 0..1024 in at most 64 points), or null if too short. Blocks: call
     *  it off the main thread. */
    fun stop(): Triple<File, Int, List<Int>>? {
        val f = file ?: return null
        val duration: Int
        val w = worker
        val r = fallback
        when {
            w != null -> {
                stopAtSamples = samples + rate / 4
                w.join(5_000)
                worker = null
                duration = (samples * 1000 / rate).toInt()
                if (failure != null) { f.delete(); return null }
            }
            r != null -> {
                duration = elapsedMs().toInt()
                fallback = null
                runCatching { r.stop() }
                r.release()
            }
            else -> return null
        }
        if (duration < 700 || !f.exists() || f.length() == 0L) { f.delete(); return null }
        if (f.extension == "ogg") OggOpus.normalize(f)
        return Triple(f, duration, waveform())
    }

    private fun waveform(): List<Int> {
        val all = synchronized(lock) { levels.toList() }
        if (all.isEmpty()) return emptyList()
        val max = all.max().coerceAtLeast(1)
        val step = (all.size / 64.0).coerceAtLeast(1.0)
        // The loudest of each slice, so a short word still shows.
        return (0 until minOf(64, all.size)).map { i ->
            val from = (i * step).toInt().coerceAtMost(all.lastIndex)
            val to = ((i + 1) * step).toInt().coerceIn(from + 1, all.size)
            all.subList(from, to).max() * 1024 / max
        }
    }

    fun cancel() {
        worker?.let { w ->
            aborted = true
            w.join(2_000)
            worker = null
            file?.delete()
        }
        fallback?.let { r ->
            fallback = null
            runCatching { r.stop() }
            r.release()
            file?.delete()
        }
    }
}

/** The bar shown instead of the text field while recording. */
/** What the microphone button does during a hold; see [HoldToRecord]. */
class RecordControls(
    val canRecord: () -> Boolean,
    val start: () -> Boolean,
    val finish: (send: Boolean) -> Unit,
    val lock: () -> Unit,
    val slide: (Float) -> Unit,
    val tooShort: () -> Unit,
)

/**
 * The microphone of WhatsApp, Instagram, Signal and Telegram: recording while it is held,
 * sent when let go. Sliding left cancels; sliding up (where the app allows it) locks the
 * recording so the finger can be lifted. A tap only says how it works.
 */
@Composable
fun HoldToRecord(c: RecordControls, allowLock: Boolean, content: @Composable (pressed: Boolean) -> Unit) {
    val controls = androidx.compose.runtime.rememberUpdatedState(c)
    val haptic = androidx.compose.ui.platform.LocalHapticFeedback.current
    var pressed by remember { mutableStateOf(false) }
    var lift by remember { mutableStateOf(0f) }
    Box(
        Modifier.pointerInput(allowLock) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                val k = controls.value
                if (!k.canRecord() || !k.start()) return@awaitEachGesture
                down.consume()
                pressed = true
                haptic.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress)
                val t0 = down.uptimeMillis
                val cancelAt = 120.dp.toPx()
                val lockAt = 90.dp.toPx()
                var outcome = "send"
                var last = t0
                while (true) {
                    val ev = awaitPointerEvent()
                    val ch = ev.changes.firstOrNull { it.id == down.id } ?: break
                    last = ch.uptimeMillis
                    if (!ch.pressed) break
                    ch.consume()
                    val dx = ch.position.x - down.position.x
                    val dy = ch.position.y - down.position.y
                    k.slide(dx.coerceAtMost(0f) / cancelAt)
                    lift = if (allowLock) (-dy / lockAt).coerceIn(0f, 1f) else 0f
                    if (dx < -cancelAt) { outcome = "cancel"; break }
                    if (allowLock && dy < -lockAt) { outcome = "lock"; break }
                }
                pressed = false; lift = 0f
                k.slide(0f)
                when {
                    outcome == "lock" -> { haptic.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress); k.lock() }
                    outcome == "cancel" -> k.finish(false)
                    last - t0 < 400 -> { k.finish(false); k.tooShort() }
                    else -> k.finish(true)
                }
            }
        },
        contentAlignment = Alignment.Center,
    ) {
        content(pressed)
        if (pressed && allowLock) androidx.compose.ui.window.Popup(
            alignment = Alignment.TopCenter,
            offset = androidx.compose.ui.unit.IntOffset(0, with(androidx.compose.ui.platform.LocalDensity.current) { (-150).dp.roundToPx() }),
        ) {
            val skin = LocalSkin.current
            Column(
                Modifier.clip(RoundedCornerShape(24.dp)).background(skin.surfaceHigh).padding(horizontal = 12.dp, vertical = 14.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Icon(
                    if (lift > 0.9f) androidx.compose.material.icons.Icons.Filled.Lock else androidx.compose.material.icons.Icons.Outlined.Lock,
                    contentDescription = tr("Slide up to lock"), tint = skin.text,
                )
                Icon(
                    androidx.compose.material.icons.Icons.Filled.KeyboardArrowUp, contentDescription = null,
                    tint = skin.textDim, modifier = Modifier.padding(top = (8 * (1 - lift)).dp),
                )
            }
        }
    }
}

/** The microphone's loudness as it records: bars, newest on the right. */
@Composable
fun LiveLevels(levels: List<Float>, color: Color, modifier: Modifier, count: Int = 32) {
    androidx.compose.foundation.Canvas(modifier) {
        val step = size.width / count
        val bar = step * 0.55f
        val shown = levels.takeLast(count)
        val pad = count - shown.size
        for (i in 0 until count) {
            val v = if (i < pad) 0f else shown[i - pad]
            val h = (size.height * (0.12f + 0.88f * v)).coerceAtLeast(bar)
            drawRoundRect(
                color, topLeft = androidx.compose.ui.geometry.Offset(i * step + (step - bar) / 2, (size.height - h) / 2),
                size = androidx.compose.ui.geometry.Size(bar, h), cornerRadius = androidx.compose.ui.geometry.CornerRadius(bar / 2),
            )
        }
    }
}

/** In the field while the microphone is held: a blinking dot, the time, "‹ Slide to cancel". */
@Composable
fun RecordingIndicator(elapsedMs: Long, slide: Float, modifier: Modifier, levels: List<Float> = emptyList()) {
    val skin = LocalSkin.current
    val blink = androidx.compose.animation.core.rememberInfiniteTransition(label = "rec")
    val alpha by blink.animateFloat(
        1f, 0.2f,
        androidx.compose.animation.core.infiniteRepeatable(androidx.compose.animation.core.tween(600), androidx.compose.animation.core.RepeatMode.Reverse),
        label = "dot",
    )
    Row(modifier.padding(start = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(10.dp).graphicsLayer { this.alpha = alpha }.clip(CircleShape).background(Color(0xFFF15C6D)))
        val s = elapsedMs / 1000
        Text("%d:%02d".format(s / 60, s % 60), color = skin.text, modifier = Modifier.padding(start = 10.dp))
        if (levels.isNotEmpty()) LiveLevels(levels, skin.textDim, Modifier.padding(start = 10.dp).width(56.dp).height(18.dp), count = 14)
        Spacer(Modifier.weight(1f))
        Text(
            "‹  " + tr("Slide to cancel"), color = skin.textDim, maxLines = 1,
            modifier = Modifier.padding(end = 8.dp).graphicsLayer {
                translationX = slide * 60.dp.toPx()
                this.alpha = 1f + slide
            },
        )
    }
}

/** A locked recording: bin, time, the live waveform, a stop button to listen before sending,
 *  and a send button, as WhatsApp shows after sliding up. */
@Composable
fun LockedRecordingBar(elapsedMs: Long, levels: List<Float>, cancel: () -> Unit, preview: () -> Unit, send: () -> Unit) {
    val skin = LocalSkin.current
    Row(
        Modifier.fillMaxWidth().background(skin.surface).padding(horizontal = 8.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        androidx.compose.material3.IconButton(onClick = cancel) {
            Icon(androidx.compose.material.icons.Icons.Outlined.Delete, contentDescription = tr("Cancel"), tint = skin.textDim)
        }
        Box(Modifier.size(10.dp).clip(CircleShape).background(Color(0xFFF15C6D)))
        val s = elapsedMs / 1000
        Text("%d:%02d".format(s / 60, s % 60), color = skin.text, modifier = Modifier.padding(start = 10.dp))
        LiveLevels(levels, skin.textDim, Modifier.padding(horizontal = 10.dp).weight(1f).height(24.dp))
        androidx.compose.material3.IconButton(onClick = preview) {
            Icon(androidx.compose.material.icons.Icons.Default.Stop, contentDescription = tr("Stop and listen"), tint = Color(0xFFF15C6D))
        }
        Box(
            Modifier.size(52.dp).clip(CircleShape).background(skin.accent).clickable(onClick = send),
            contentAlignment = Alignment.Center,
        ) {
            Icon(androidx.compose.material.icons.Icons.AutoMirrored.Filled.Send, contentDescription = tr("Send"), tint = skin.onAccent)
        }
    }
}

/** Common emoji, for the composer's emoji button and "+" in the reactions. */
val commonEmoji = listOf(
    "😀", "😂", "🤣", "😊", "😍", "🥰", "😘", "😎", "🤔", "😏", "😅", "😭", "😢", "😡", "😮", "😱",
    "🥺", "😴", "🙄", "😬", "🤯", "🥳", "😇", "🤗", "🤫", "🤭", "😈", "💀", "👻", "🤡", "💩", "🙈",
    "👍", "👎", "👏", "🙏", "💪", "👌", "✌️", "🤞", "👀", "🫶", "🤝", "👋", "❤️", "🧡", "💛", "💚",
    "💙", "💜", "🖤", "🤍", "💔", "💯", "🔥", "✨", "⭐", "🎉", "🎂", "🎁", "⚽", "🎮", "🍕", "☕",
)

/** Android's full emoji picker (every emoji, categories, skin tones, recent ones). */
@Composable
fun EmojiPanel(modifier: Modifier, pick: (String) -> Unit) {
    val current = androidx.compose.runtime.rememberUpdatedState(pick)
    androidx.compose.ui.viewinterop.AndroidView(
        factory = { ctx ->
            androidx.emoji2.emojipicker.EmojiPickerView(ctx).apply {
                emojiGridColumns = 9
                setOnEmojiPickedListener { current.value(it.emoji) }
            }
        },
        modifier = modifier,
    )
}

@Composable
fun EmojiGrid(modifier: Modifier, pick: (String) -> Unit) {
    androidx.compose.foundation.lazy.grid.LazyVerticalGrid(
        androidx.compose.foundation.lazy.grid.GridCells.Adaptive(44.dp), modifier.padding(6.dp),
    ) {
        items(commonEmoji.size) { i ->
            Box(Modifier.size(44.dp).clip(CircleShape).clickable { pick(commonEmoji[i]) }, contentAlignment = Alignment.Center) {
                Text(commonEmoji[i], style = MaterialTheme.typography.headlineSmall)
            }
        }
    }
}

// --- Instagram story replies and shares ---

private val storyUrl = Regex("""instagram\.com/stories/([^/?#\s]+)/(\d+)""")

/** (account, story item ID) when the message replies to or shares an Instagram story. */
fun Message.igStoryRef(): Pair<String, String>? {
    val url = content.optString("external_url").ifEmpty { body }
    val m = storyUrl.find(url) ?: return null
    return m.groupValues[1] to m.groupValues[2]
}

/**
 * A story reply or share as the Instagram app shows it: the story's picture (tap to watch
 * it in Omnichat) and the reply's words, without the raw link.
 */
@Composable
fun StoryCard(repo: Repo, msg: Message, account: String, gone: Boolean = false, keep: Boolean = true, open: () -> Unit) {
    val skin = LocalSkin.current
    val c = msg.content
    val kind = c.optString("com.beeper.relation_preview_type")
    val snippet = c.optString("com.beeper.relation_snippet")
    // Instagram's own wording above the story: who replied or reacted to whose story.
    val label = when {
        kind == "story_reaction" -> if (msg.mine) tr("You reacted to their story") else tr("Reacted to your story")
        kind == "story_reply" -> if (msg.mine) tr("You replied to their story") else tr("Replied to your story")
        else -> tr("@%1\$s's story", account)
    }
    val words = c.optString("com.beeper.raw_reply_text").ifEmpty { c.optString("com.beeper.raw_reaction") }.ifEmpty {
        msg.body.lines().map { it.removePrefix(">").trim() }
            .filter { it.isNotEmpty() && it != snippet && !storyUrl.containsMatchIn(it) && !it.startsWith("http") && !it.contains("story", ignoreCase = true) }
            .joinToString("\n")
    }
    Column(horizontalAlignment = if (msg.mine) Alignment.End else Alignment.Start, modifier = Modifier.widthIn(max = 260.dp).padding(top = 4.dp)) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = skin.textDim, modifier = Modifier.padding(horizontal = 4.dp, vertical = 2.dp))
        // A shared story carries its picture in its card; a reply has it as the message's photo.
        val pic = if (msg.msgType == "m.image") msg.mediaUrl else c.optJSONObject("com.omnichat.ig_share")?.optString("image").orEmpty()
        val shown = pic.isNotEmpty() && (!gone || keep) &&
            MediaImage(repo, pic, 720, Modifier.padding(top = 2.dp).width(130.dp).clip(RoundedCornerShape(14.dp)).clickable(onClick = open), androidx.compose.ui.layout.ContentScale.Fit)
        if (gone && !shown) {
            // As Instagram shows an expired story: a plain tile, nothing to open.
            Box(
                Modifier.padding(top = 2.dp).width(130.dp).height(190.dp).clip(RoundedCornerShape(14.dp)).background(skin.surfaceHigh),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    tr("Story unavailable"), color = skin.textDim, style = MaterialTheme.typography.labelMedium,
                    textAlign = androidx.compose.ui.text.style.TextAlign.Center, modifier = Modifier.padding(10.dp),
                )
            }
        } else if (!shown) {
            Box(
                Modifier.padding(top = 2.dp).clip(RoundedCornerShape(14.dp)).background(skin.surfaceHigh)
                    .clickable(onClick = open).padding(horizontal = 14.dp, vertical = 10.dp),
            ) { Text(tr("▶ Watch @%1\$s's story", account), color = skin.text) }
        }
        if (words.isNotEmpty()) {
            val emojiOnly = kind == "story_reaction" && words.length <= 8
            if (emojiOnly) Text(words, style = MaterialTheme.typography.headlineMedium, modifier = Modifier.padding(top = 2.dp))
            else Text(
                words, color = if (msg.mine) skin.onMine else skin.onTheirs, style = MaterialTheme.typography.bodyLarge,
                modifier = Modifier.padding(top = 4.dp).clip(RoundedCornerShape(22.dp))
                    .background(if (msg.mine) skin.mineSolid else skin.theirs).padding(horizontal = 14.dp, vertical = 9.dp),
            )
        }
    }
}
