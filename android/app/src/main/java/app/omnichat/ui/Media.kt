package app.omnichat.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.material3.LocalContentColor
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import app.omnichat.tr
import android.content.Context
import android.content.Intent
import android.media.MediaPlayer
import android.net.Uri
import android.widget.MediaController
import android.widget.VideoView
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.content.FileProvider
import app.omnichat.Message
import app.omnichat.Repo
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.io.File

private fun formatDuration(ms: Int): String {
    val s = (ms / 1000).coerceAtLeast(0)
    return "%d:%02d".format(s / 60, s % 60)
}

/**
 * The speed voice notes and audio files play at (1×, 1.5×, 2×): one for the whole app, kept
 * across launches, as WhatsApp and Telegram do. The pitch stays the voice's own.
 */
object PlaybackSpeed {
    private const val FILE = "playback"
    private var loaded = false
    private val state = mutableFloatStateOf(1f)

    fun current(context: android.content.Context): Float {
        if (!loaded) {
            loaded = true
            state.floatValue = context.getSharedPreferences(FILE, android.content.Context.MODE_PRIVATE).getFloat("speed", 1f).takeIf { it in STEPS } ?: 1f
        }
        return state.floatValue
    }

    fun next(context: android.content.Context): Float {
        val to = STEPS[(STEPS.indexOf(current(context)) + 1) % STEPS.size]
        state.floatValue = to
        context.getSharedPreferences(FILE, android.content.Context.MODE_PRIVATE).edit().putFloat("speed", to).apply()
        return to
    }

    /** Sets [speed] on [p] keeping the pitch. Setting it on a paused player would start it. */
    fun apply(p: MediaPlayer, speed: Float) {
        runCatching { p.playbackParams = p.playbackParams.setSpeed(speed).setPitch(1f) }
    }

    fun label(speed: Float) = (if (speed == 1f) "1" else if (speed == 1.5f) "1,5" else "2") + "×"

    private val STEPS = listOf(1f, 1.5f, 2f)
}

/**
 * Voice messages and audio files, in Mosaik's own look in every chat: a round play button, the
 * waveform filled as it plays (tap or drag to jump), the time and the speed (1×, 1.5×, 2×) under
 * it. A voice note's width follows its length; an audio file shows its name with a progress line
 * instead of a waveform.
 */
@Composable
fun AudioMessage(repo: Repo, msg: Message) {
    val scope = rememberCoroutineScope()
    val skin = LocalSkin.current
    var player by remember(msg.id) { mutableStateOf<MediaPlayer?>(null) }
    var playing by remember(msg.id) { mutableStateOf(false) }
    var loading by remember(msg.id) { mutableStateOf(false) }
    var positionMs by remember(msg.id) { mutableStateOf(0) }
    var totalMs by remember(msg.id) { mutableStateOf(msg.content.optJSONObject("info")?.optInt("duration") ?: 0) }
    var failed by remember(msg.id) { mutableStateOf(false) }
    val context = androidx.compose.ui.platform.LocalContext.current
    val speed = PlaybackSpeed.current(context)
    val voice = msg.content.has("org.matrix.msc3245.voice") || msg.content.has("org.matrix.msc1767.audio")
    DisposableEffect(msg.id) {
        onDispose { player?.release() }
    }
    // Media auto-download: voice messages always come by themselves, other audio as set for the
    // connection of the moment; one waiting shows a download button and its size.
    val bytes = msg.content.optJSONObject("info")?.optLong("size") ?: 0L
    val ver = app.omnichat.AutoDownload.version.intValue
    val auto = remember(ver, msg.mediaUrl) {
        msg.mine || app.omnichat.AutoDownload.now(context, if (voice) app.omnichat.AutoDownload.Kind.VOICE else app.omnichat.AutoDownload.Kind.AUDIO, bytes)
    }
    var onPhone by remember(msg.mediaUrl) { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(msg.mediaUrl, auto) {
        if (msg.mediaUrl.isEmpty()) return@LaunchedEffect
        if (onPhone != true) onPhone = repo.mediaCached(msg.mediaUrl) != null
        if (onPhone == false && auto) {
            delay(300) // not for every note scrolled past
            if (repo.mediaPath(msg.mediaUrl) != null) onPhone = true
        }
    }
    val waiting = onPhone == false && !auto && player == null
    LaunchedEffect(playing) {
        while (playing) {
            player?.let { p ->
                runCatching { positionMs = p.currentPosition; if (p.duration > 0) totalMs = p.duration }
            }
            delay(50)
        }
    }
    fun applySpeed(p: MediaPlayer) = PlaybackSpeed.apply(p, PlaybackSpeed.current(context))
    fun open(then: (MediaPlayer) -> Unit) = scope.launch {
        if (loading) return@launch
        loading = true
        // The first play downloads the file: the button shows it is coming.
        val path = repo.mediaPath(msg.mediaUrl)
        if (path == null) { failed = true; loading = false; return@launch }
        onPhone = true
        runCatching {
            MediaPlayer().apply {
                setDataSource(path)
                setOnCompletionListener { playing = false; positionMs = 0 }
                prepare()
            }
        }.onSuccess { player = it; failed = false; if (it.duration > 0) totalMs = it.duration; then(it) }.onFailure { failed = true }
        loading = false
    }
    fun toggle() {
        val p = player
        when {
            p == null -> open { applySpeed(it); it.start(); playing = true }
            playing -> { p.pause(); playing = false }
            else -> { applySpeed(p); p.start(); playing = true }
        }
    }
    fun seek(fraction: Float) {
        val go = { p: MediaPlayer -> val to = (fraction * p.duration).toInt(); p.seekTo(to); positionMs = to }
        player?.let(go) ?: open { go(it) }
    }
    val ink = LocalContentColor.current
    // One look in every chat (Mosaik's), whatever the network; Discord keeps it in a card since
    // its messages have no bubble.
    val discord = skin.id == "discord"
    val started = playing || positionMs > 0
    val time = when {
        started -> formatDuration(positionMs)
        waiting && bytes > 0 -> android.text.format.Formatter.formatShortFileSize(context, bytes) + (if (totalMs > 0) " · " + formatDuration(totalMs) else "")
        totalMs > 0 -> formatDuration(totalMs)
        else -> ""
    }
    val fraction = if (totalMs > 0) (positionMs.toFloat() / totalMs).coerceIn(0f, 1f) else 0f
    // A short note stays short; a long one takes the bubble's width.
    val width = if (!voice) 250.dp else (176 + (totalMs / 1000).coerceIn(0, 60) * 74 / 60).dp
    val transcribable = voice && msg.mediaUrl.isNotEmpty() && msg.viewOnce() == null
    val transcript = if (transcribable) rememberTranscript(repo, msg) else null
    val card = if (discord) Modifier.clip(RoundedCornerShape(14.dp)).background(skin.surfaceHigh).padding(horizontal = 12.dp, vertical = 10.dp) else Modifier.padding(vertical = 2.dp)
    // Our notes: the button in the bubble's ink with the icon in the bubble's colour; theirs: the
    // accent with a white icon.
    val mine = msg.mine && !discord
    val buttonBg = if (mine) ink else skin.accent
    val buttonFg = if (mine) skin.mineSolid else Color.White
    Column(card) {
        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.width(width)) {
            VoiceButton(playing, loading, buttonBg, buttonFg, ::toggle, download = waiting)
            if (failed) {
                Text(tr("Can't play this audio"), style = MaterialTheme.typography.bodySmall, color = ink.copy(alpha = 0.8f), modifier = Modifier.weight(1f).padding(start = 10.dp))
                return@Row
            }
            Column(Modifier.weight(1f).padding(start = 10.dp)) {
                if (voice) {
                    val bars = remember(msg.id) { waveformOf(msg) }
                    Waveform(bars, fraction, ink, Modifier.fillMaxWidth().height(26.dp), dot = false, bar = 3f, gap = 2.5f, seek = ::seek)
                } else {
                    // An audio file (a song, a recording): its name, and how far it has played.
                    Text(msg.content.optString("filename").ifEmpty { msg.body }, style = MaterialTheme.typography.bodyMedium, color = ink, maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
                    LinearProgressIndicator(
                        progress = { fraction }, color = ink, trackColor = ink.copy(alpha = 0.25f),
                        modifier = Modifier.fillMaxWidth().padding(top = 8.dp).height(3.dp).clip(RoundedCornerShape(2.dp)),
                    )
                }
                Row(Modifier.fillMaxWidth().padding(top = 3.dp), verticalAlignment = Alignment.CenterVertically) {
                    // Figures of one width: the time doesn't wiggle as it counts.
                    Text(time, style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"), color = ink.copy(alpha = 0.72f), modifier = Modifier.weight(1f))
                    Text(
                        PlaybackSpeed.label(speed),
                        style = MaterialTheme.typography.labelSmall.copy(fontFeatureSettings = "tnum"),
                        fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold,
                        color = ink.copy(alpha = if (speed == 1f) 0.72f else 1f),
                        modifier = Modifier.clip(RoundedCornerShape(50)).background(ink.copy(alpha = if (speed == 1f) 0.12f else 0.22f))
                            .clickable(onClickLabel = tr("Playback speed")) {
                                PlaybackSpeed.next(context)
                                player?.let { if (playing) applySpeed(it) }
                            }.padding(horizontal = 7.dp, vertical = 1.dp),
                    )
                }
            }
        }
        transcript?.let { TranscriptText(it, ink, width) }
    }
}

/**
 * A recording stopped before sending: listen to it (at the app's speed), then send or delete
 * it, as WhatsApp offers after a locked recording.
 */
@Composable
fun VoicePreviewBar(file: File, durationMs: Int, wave: List<Int>, discard: () -> Unit, send: () -> Unit) {
    val skin = LocalSkin.current
    val context = androidx.compose.ui.platform.LocalContext.current
    var player by remember(file) { mutableStateOf<MediaPlayer?>(null) }
    var playing by remember(file) { mutableStateOf(false) }
    var positionMs by remember(file) { mutableStateOf(0) }
    DisposableEffect(file) { onDispose { player?.release() } }
    LaunchedEffect(playing) {
        while (playing) {
            player?.let { p -> runCatching { positionMs = p.currentPosition } }
            delay(50)
        }
    }
    fun ensure(): MediaPlayer? = player ?: runCatching {
        MediaPlayer().apply {
            setDataSource(file.absolutePath)
            setOnCompletionListener { playing = false; positionMs = 0 }
            prepare()
        }
    }.getOrNull()?.also { player = it }
    fun toggle() {
        val p = ensure() ?: return
        if (playing) { p.pause(); playing = false }
        else { PlaybackSpeed.apply(p, PlaybackSpeed.current(context)); p.start(); playing = true }
    }
    val bars = remember(wave) { wave.map { (it / 1024f).coerceIn(0.05f, 1f) }.ifEmpty { List(32) { 0.1f } } }
    val fraction = if (durationMs > 0) (positionMs.toFloat() / durationMs).coerceIn(0f, 1f) else 0f
    Row(
        Modifier.fillMaxWidth().background(skin.surface).padding(horizontal = 8.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        androidx.compose.material3.IconButton(onClick = { player?.pause(); playing = false; discard() }) {
            Icon(androidx.compose.material.icons.Icons.Outlined.Delete, contentDescription = tr("Delete"), tint = skin.textDim)
        }
        VoiceButton(playing, false, skin.accent, skin.onAccent, ::toggle)
        Waveform(
            bars, fraction, skin.text, Modifier.weight(1f).padding(horizontal = 10.dp).height(26.dp), dot = false, bar = 3f, gap = 2.5f,
            seek = { f -> ensure()?.let { p -> val to = (f * p.duration).toInt(); p.seekTo(to); positionMs = to } },
        )
        Text(formatDuration(if (playing || positionMs > 0) positionMs else durationMs), color = skin.textDim, style = MaterialTheme.typography.labelMedium.copy(fontFeatureSettings = "tnum"))
        androidx.compose.foundation.layout.Spacer(Modifier.width(8.dp))
        Box(
            Modifier.size(52.dp).clip(CircleShape).background(skin.accent).clickable { player?.pause(); playing = false; send() },
            contentAlignment = Alignment.Center,
        ) {
            Icon(androidx.compose.material.icons.Icons.AutoMirrored.Filled.Send, contentDescription = tr("Send"), tint = skin.onAccent)
        }
    }
}

/** Mosaik's play button: a full disc; play and pause cross-fade, and loading rings around it. */
@Composable
private fun VoiceButton(playing: Boolean, loading: Boolean, bg: Color, fg: Color, toggle: () -> Unit, download: Boolean = false) {
    Box(Modifier.size(40.dp), contentAlignment = Alignment.Center) {
        Box(
            Modifier.size(40.dp).clip(CircleShape).background(bg).clickable(onClick = toggle),
            contentAlignment = Alignment.Center,
        ) {
            androidx.compose.animation.Crossfade(playing, animationSpec = androidx.compose.animation.core.tween(140), label = "voiceButton") { p ->
                Icon(
                    if (p) Icons.Default.Pause else if (download) Icons.Default.Download else Icons.Default.PlayArrow,
                    contentDescription = if (p) tr("Pause") else if (download) tr("Download") else tr("Play"), tint = fg,
                    modifier = Modifier.size(24.dp),
                )
            }
        }
        if (loading) androidx.compose.material3.CircularProgressIndicator(Modifier.size(40.dp), strokeWidth = 2.dp, color = bg.copy(alpha = 0.55f))
    }
}

/**
 * A voice note's loudness, 0..1, as many values as the network sent (WhatsApp, Telegram and
 * Discord send one). Without one, a calm made-up shape of the same note each time: smoothed, so
 * it reads like speech rather than noise.
 */
private fun waveformOf(msg: Message): List<Float> {
    val raw = msg.content.optJSONObject("org.matrix.msc1767.audio")?.optJSONArray("waveform")
    val values = if (raw != null && raw.length() > 1) (0 until raw.length()).map { raw.optInt(it).toFloat() } else {
        // Speech comes in words and pauses: a few bursts of different strength, with small
        // variations inside each, quieter at the very start and end.
        val rnd = java.util.Random(msg.id.hashCode().toLong())
        val n = 64
        val out = FloatArray(n) { 0.08f }
        var i = 1
        while (i < n - 1) {
            val len = 3 + rnd.nextInt(7)
            val peak = 0.45f + rnd.nextFloat() * 0.55f
            for (k in 0 until len) {
                if (i + k >= n) break
                val shape = kotlin.math.sin(Math.PI * (k + 0.5) / len).toFloat()
                out[i + k] = (peak * shape * (0.75f + rnd.nextFloat() * 0.25f)).coerceAtLeast(0.1f)
            }
            i += len + rnd.nextInt(3)
        }
        out.indices.map { j -> out[j] * (0.55f + 0.45f * kotlin.math.sin(Math.PI * (j + 0.5) / n).toFloat()) }
    }
    val max = (values.maxOrNull() ?: 1f).coerceAtLeast(1e-3f)
    return values.map { (it / max).coerceIn(0f, 1f) }
}

/** The loudest value of each bar's share of [values]: short peaks stay visible. */
private fun resample(values: List<Float>, n: Int): List<Float> = List(n) { i ->
    val from = (i * values.size / n).coerceAtMost(values.lastIndex)
    val to = ((i + 1) * values.size / n).coerceIn(from + 1, values.size)
    values.subList(from, to).max()
}

@Composable
internal fun Waveform(bars: List<Float>, fraction: Float, color: Color, modifier: Modifier, dot: Boolean, bar: Float, gap: Float, seek: (Float) -> Unit) {
    // Played part glides between position reads (every 50 ms) instead of stepping.
    val smooth by androidx.compose.animation.core.animateFloatAsState(fraction, androidx.compose.animation.core.tween(90, easing = androidx.compose.animation.core.LinearEasing), label = "wave")
    val fraction = if (fraction == 0f) 0f else smooth
    androidx.compose.foundation.Canvas(
        modifier.pointerInput(Unit) {
            detectTapGestures { seek((it.x / size.width).coerceIn(0f, 1f)) }
        }.pointerInput(Unit) {
            detectHorizontalDragGestures { change, _ -> seek((change.position.x / size.width).coerceIn(0f, 1f)) }
        },
    ) {
        // Bars of a set thickness and gap, as many as fit: the same look at every width.
        val w = bar.dp.toPx()
        val gapPx = gap.dp.toPx()
        val n = ((size.width + gapPx) / (w + gapPx)).toInt().coerceAtLeast(8)
        val shown = resample(bars, n)
        val step = size.width / n
        shown.forEachIndexed { i, v ->
            val h = (size.height * (0.1f + 0.9f * v)).coerceAtLeast(w)
            val x = i * step + step / 2
            val played = (i + 0.5f) / n <= fraction
            drawLine(
                if (played) color else color.copy(alpha = 0.35f),
                androidx.compose.ui.geometry.Offset(x, (size.height - h) / 2),
                androidx.compose.ui.geometry.Offset(x, (size.height + h) / 2),
                strokeWidth = w, cap = androidx.compose.ui.graphics.StrokeCap.Round,
            )
        }
        if (dot) drawCircle(Color(0xFF53BDEB), radius = 6.dp.toPx(), center = androidx.compose.ui.geometry.Offset((fraction * size.width).coerceIn(6.dp.toPx(), size.width - 6.dp.toPx()), size.height / 2))
    }
}

/**
 * Video: thumbnail (when the network sent one) with a play button; tap to play full screen.
 * Media auto-download: a video that may come by itself downloads as it shows; one that may not
 * shows a download pill with its size, and a tap downloads it (a second tap plays it).
 */
@Composable
fun VideoMessage(repo: Repo, msg: Message) {
    var open by remember(msg.id) { mutableStateOf(false) }
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val info = msg.content.optJSONObject("info")
    val thumb = info?.optString("thumbnail_url").orEmpty()
    val bytes = info?.optLong("size") ?: 0L
    val ver = app.omnichat.AutoDownload.version.intValue
    val auto = remember(ver, msg.mediaUrl) { msg.mine || app.omnichat.AutoDownload.now(ctx, app.omnichat.AutoDownload.Kind.VIDEO, bytes) }
    // Links (Instagram) are streamed when played: nothing to download ahead.
    val streamed = msg.mediaUrl.startsWith("https://") || msg.mediaUrl.isEmpty()
    var onPhone by remember(msg.mediaUrl) { mutableStateOf<Boolean?>(if (streamed) true else null) }
    var loading by remember(msg.mediaUrl) { mutableStateOf(false) }
    fun download(tapped: Boolean) = scope.launch {
        if (loading) return@launch
        loading = true
        val ok = repo.mediaPath(msg.mediaUrl) != null
        loading = false
        if (ok) onPhone = true else if (tapped) Banner.error(tr("Couldn't download"))
    }
    LaunchedEffect(msg.mediaUrl, auto) {
        if (onPhone != true) onPhone = repo.mediaCached(msg.mediaUrl) != null
        if (onPhone == false && auto) { delay(300); download(tapped = false) }
    }
    val waiting = onPhone == false
    Box(
        Modifier.widthIn(min = 160.dp, max = 260.dp).heightIn(min = 120.dp, max = 320.dp)
            .clip(RoundedCornerShape(10.dp)).background(Color.Black).clickable(interactionSource = null, indication = null) {
                if (waiting) { download(tapped = true) } else { open = true }
            },
        contentAlignment = Alignment.Center,
    ) {
        if (thumb.isNotEmpty()) MediaImage(repo, thumb, 720, Modifier.widthIn(max = 260.dp), ContentScale.Fit)
        if (waiting) {
            DownloadPill(if (bytes > 0) android.text.format.Formatter.formatShortFileSize(ctx, bytes) else tr("Download"), busy = loading)
        } else {
            Box(Modifier.size(48.dp).clip(CircleShape).background(Color.Black.copy(alpha = 0.55f)), contentAlignment = Alignment.Center) {
                Icon(Icons.Default.PlayArrow, contentDescription = tr("Play video"), tint = Color.White)
            }
        }
    }
    if (open) VideoPlayerDialog(repo, msg.mediaUrl) { open = false }
}

@Composable
fun VideoPlayerDialog(repo: Repo, uri: String, close: () -> Unit) {
    var path by remember(uri) { mutableStateOf<String?>(null) }
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    // Instagram links are streamed; chat media are decrypted to a file first.
    LaunchedEffect(uri) { path = if (uri.startsWith("https://")) uri else repo.mediaPath(uri) }
    // A foldable half opened and standing (tabletop): the video plays above the fold, the
    // buttons are below it.
    val tabletop = LocalWindowLayout.current?.tabletopSplit(androidx.compose.ui.platform.LocalDensity.current)
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(Modifier.fillMaxSize().background(Color.Black).clickable(interactionSource = null, indication = null, onClick = close), contentAlignment = Alignment.Center) {
            val p = path
            if (p != null) {
                // Full screen, keeping the video's proportions (VideoView fits it in the space).
                AndroidView(
                    factory = { context ->
                        VideoView(context).apply {
                            setMediaController(MediaController(context).also { it.setAnchorView(this) })
                            if (p.startsWith("https://")) setVideoURI(android.net.Uri.parse(p)) else setVideoPath(p)
                            setOnPreparedListener { start() }
                        }
                    },
                    modifier = if (tabletop != null) Modifier.align(Alignment.TopCenter).fillMaxWidth().height(tabletop.first) else Modifier.fillMaxSize(),
                )
            }
            if (p != null) {
                androidx.compose.material3.TextButton(
                    onClick = {
                        if (!Upsell.has(Upsell.Perk.SAVE_MEDIA)) {
                            close()
                            Upsell.ask(Upsell.Perk.SAVE_MEDIA)
                            return@TextButton
                        }
                        scope.launch {
                            val ok = runCatching {
                                val local = if (p.startsWith("https://")) repo.mediaPath(p) else p
                                if (local != null) {
                                    kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                                        app.omnichat.GallerySaver.save(ctx, File(local), "video/mp4", "video-${System.currentTimeMillis()}.mp4")
                                    }
                                    true
                                } else false
                            }.getOrDefault(false)
                            if (ok) Banner.done(tr("Saved to gallery")) else Banner.error(tr("Couldn't save"))
                        }
                    },
                    modifier = Modifier.align(if (tabletop != null) Alignment.BottomStart else Alignment.TopStart).systemBarsPadding().padding(16.dp)
                        .clip(RoundedCornerShape(24.dp)).background(Color.Black.copy(alpha = 0.55f)),
                ) {
                    Text(tr("Save"), color = Color.White)
                }
            }
            androidx.compose.material3.TextButton(
                onClick = close,
                modifier = Modifier.align(if (tabletop != null) Alignment.BottomEnd else Alignment.TopEnd).systemBarsPadding().padding(16.dp)
                    .clip(RoundedCornerShape(24.dp)).background(Color.Black.copy(alpha = 0.55f)),
            ) {
                Text(tr("Close"), color = Color.White)
            }
            // This full-screen window covers the app's own banner: it shows here too.
            Box(Modifier.align(Alignment.TopCenter)) { BannerHost() }
        }
    }
}

/**
 * Other files: open them with another app. Media auto-download: a document that may come by
 * itself downloads as it shows; one that may not shows a download arrow and its size, and a
 * tap downloads and opens it.
 */
@Composable
fun FileMessage(repo: Repo, msg: Message) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val info = msg.content.optJSONObject("info")
    val bytes = info?.optLong("size") ?: 0L
    val ver = app.omnichat.AutoDownload.version.intValue
    val auto = remember(ver, msg.mediaUrl) { msg.mine || app.omnichat.AutoDownload.now(context, app.omnichat.AutoDownload.Kind.DOCUMENT, bytes) }
    var onPhone by remember(msg.mediaUrl) { mutableStateOf<Boolean?>(null) }
    var loading by remember(msg.mediaUrl) { mutableStateOf(false) }
    LaunchedEffect(msg.mediaUrl, auto) {
        if (msg.mediaUrl.isEmpty()) return@LaunchedEffect
        if (onPhone != true) onPhone = repo.mediaCached(msg.mediaUrl) != null
        if (onPhone == false && auto) {
            delay(300)
            loading = true
            if (repo.mediaPath(msg.mediaUrl) != null) onPhone = true
            loading = false
        }
    }
    val color = MaterialTheme.colorScheme.primary
    Row(
        Modifier.clickable {
            scope.launch {
                loading = true
                val path = repo.mediaPath(msg.mediaUrl)
                loading = false
                if (path != null) { onPhone = true; openFile(context, path, info?.optString("mimetype")) }
            }
        },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(22.dp), contentAlignment = Alignment.Center) {
            if (loading) androidx.compose.material3.CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = color)
            else Icon(if (onPhone == false) Icons.Default.Download else Icons.Default.Description, contentDescription = null, tint = color, modifier = Modifier.size(20.dp))
        }
        Column(Modifier.padding(start = 6.dp)) {
            Text(msg.content.optString("filename").ifEmpty { msg.body }, color = color)
            if (bytes > 0) Text(
                android.text.format.Formatter.formatShortFileSize(context, bytes),
                style = MaterialTheme.typography.labelSmall, color = LocalContentColor.current.copy(alpha = 0.7f),
            )
        }
    }
}

fun openFile(context: Context, path: String, mime: String?) {
    val uri: Uri = FileProvider.getUriForFile(context, context.packageName + ".files", File(path))
    val intent = Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime?.takeIf { it.isNotEmpty() } ?: "*/*")
        .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
    runCatching { context.startActivity(Intent.createChooser(intent, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
}

/** Link previews the networks attach to messages (title, description, image); tap opens the link. */
@Composable
fun LinkPreviews(repo: Repo, content: org.json.JSONObject) {
    val previews = content.optJSONArray("com.beeper.linkpreviews") ?: return
    val links = androidx.compose.ui.platform.LocalUriHandler.current
    for (i in 0 until previews.length()) {
        val p = previews.optJSONObject(i) ?: continue
        val url = p.optString("matched_url").ifEmpty { p.optString("og:url") }
        val title = p.optString("og:title")
        val description = p.optString("og:description")
        val image = p.optString("og:image")
        if (title.isEmpty() && description.isEmpty() && image.isEmpty()) continue
        androidx.compose.foundation.layout.Column(
            Modifier.padding(top = 6.dp).widthIn(max = 276.dp).clip(RoundedCornerShape(12.dp))
                // A light veil of the bubble's own text colour: it reads on any bubble.
                .background(androidx.compose.material3.LocalContentColor.current.copy(alpha = 0.10f))
                // Through the chat's link handler: Instagram posts open in the app.
                .clickable(enabled = url.isNotEmpty()) { runCatching { links.openUri(url) } }
                .padding(8.dp),
        ) {
            // Extra Privacy: the picture is on someone else's server, which would learn it was seen.
            var show by remember(image) { mutableStateOf(!app.omnichat.Shield.hidesPreview(image)) }
            if (image.isNotEmpty() && !show) Text(
                tr("Show the picture"), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.primary,
                modifier = Modifier.clickable { show = true }.padding(vertical = 4.dp),
            )
            if (image.isNotEmpty() && show) {
                MediaImage(repo, image, 720, Modifier.fillMaxWidth().heightIn(max = 180.dp).clip(RoundedCornerShape(8.dp)), ContentScale.Crop)
                androidx.compose.foundation.layout.Spacer(Modifier.height(6.dp))
            }
            if (title.isNotEmpty()) Text(title, style = MaterialTheme.typography.titleSmall, fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold, maxLines = 2, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            if (description.isNotEmpty()) Text(description, style = MaterialTheme.typography.bodySmall, color = androidx.compose.material3.LocalContentColor.current.copy(alpha = 0.75f), maxLines = 3, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
        }
    }
}
