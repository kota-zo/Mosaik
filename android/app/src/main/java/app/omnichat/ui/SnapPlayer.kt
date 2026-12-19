package app.omnichat.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Bookmark
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.outlined.BookmarkBorder
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.GallerySaver
import app.omnichat.Message
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Authentic Snapchat Snap viewer:
 * - No story progress segments or Snap queue count at the top.
 * - Tap ANYWHERE on the screen advances to the next Snap (never rewinds on left tap).
 * - Hold pauses, swipe down closes; at the bottom, save in chat; at the top right, download.
 */
@Composable
fun SnapPlayer(
    repo: Repo,
    roomId: String,
    name: String,
    avatar: String,
    snaps: List<Message>,
    onOpenChat: (() -> Unit)?,
    onClose: () -> Unit,
) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var index by remember(snaps) { mutableIntStateOf(0) }
    val frame = remember(snaps, index) { SnapFrame() }
    var path by remember(snaps, index) { mutableStateOf<String?>(null) }
    var openedId by remember(snaps) { mutableStateOf<String?>(null) }
    var isVideo by remember(snaps) { mutableStateOf(false) }
    var bitmap by remember(snaps, index) { mutableStateOf<ImageBitmap?>(null) }
    // The Snap that couldn't be shown (only that one says so; a tap goes on to the next).
    var failedId by remember(snaps) { mutableStateOf<String?>(null) }
    var dragY by remember(snaps) { mutableFloatStateOf(0f) }
    var savedInChat by remember(snaps, index) {
        mutableStateOf(snaps.getOrNull(index)?.content?.optJSONObject("com.omnichat.snap")?.optBoolean("saved_me") == true)
    }
    // Holding a finger on the Snap pauses it, as on Snapchat.
    var held by remember(snaps) { mutableStateOf(false) }
    var video by remember(snaps, index) { mutableStateOf<android.widget.VideoView?>(null) }

    LaunchedEffect(held, video) {
        val v = video ?: return@LaunchedEffect
        if (held) v.pause() else v.start()
    }
    val closeDistance = with(LocalDensity.current) { 140.dp.toPx() }

    // The Snap on screen and the next ones, ready before their turn (only their files and
    // pictures: Snapchat hears of a Snap when it shows, below).
    val window = remember(snaps) {
        SnapWindow(snaps.size) { i, full ->
            val s = snaps[i]
            val t0 = android.os.SystemClock.elapsedRealtime()
            val p = Preloader.fetchAhead(repo, s.mediaUrl) ?: error("its file couldn't be downloaded")
            var video = s.msgType == "m.video" || p.endsWith(".mp4", true) || p.endsWith(".mov", true)
            var bmp: ImageBitmap? = null
            if (full && !video) {
                bmp = loadBitmap(p, 2048)
                if (bmp == null) video = true
            }
            android.util.Log.i(
                "Mosaik",
                "snap ahead: ${i + 1}/${snaps.size} ${if (full) "ready" else "on disk"} in ${android.os.SystemClock.elapsedRealtime() - t0} ms (${if (video) "video" else "picture"}, ${File(p).length() / 1024} KB)",
            )
            SnapReady(p, video, bmp)
        }
    }
    LaunchedEffect(window) { window.run() }
    val openings = remember(snaps) {
        // The app's scope: an opening or a closing goes through even once the player is gone.
        SnapOpenings(app.omnichat.OmniApp.instance.scope, { id -> repo.viewOnceOpen(roomId, id) }, { id -> repo.viewOnceClosed(roomId, id) })
    }

    fun releaseCurrent() {
        frame.leave()
        val id = openedId ?: return
        openedId = null
        openings.close(id)
    }

    fun finish() {
        releaseCurrent()
        onClose()
    }

    fun next() {
        releaseCurrent()
        if (index + 1 < snaps.size) index += 1 else onClose()
    }

    LaunchedEffect(snaps, index) {
        val snap = snaps.getOrNull(index) ?: return@LaunchedEffect
        val started = android.os.SystemClock.elapsedRealtime()
        window.moveTo(index)
        val ahead = window.slots.value[index]
        if (ahead == null) {
            path = null
            bitmap = null
        }
        val slot = try {
            ahead ?: window.await(index)
        } catch (e: kotlinx.coroutines.CancellationException) {
            // Tapped on before it was ready: nothing to say, and Snapchat heard nothing of it.
            android.util.Log.i("Mosaik", "snap open: ${index + 1}/${snaps.size} passed before it was ready, ${android.os.SystemClock.elapsedRealtime() - started} ms (not opened)")
            throw e
        }
        when (slot) {
            is SnapWindow.Slot.Failed -> {
                android.util.Log.w("Mosaik", "snap: couldn't load ${index + 1}/${snaps.size}: ${slot.error.javaClass.simpleName}")
                path = null
                bitmap = null
                failedId = snap.id
            }
            is SnapWindow.Slot.Ready -> {
                val s = slot.value
                isVideo = s.video
                bitmap = s.bitmap
                path = s.path
                failedId = null
                // A prepared player may still fail before rendering a single frame.
                if (s.video) {
                    if (!frame.awaitRendered()) {
                        if (snaps.getOrNull(index)?.id == snap.id) {
                            path = null
                            failedId = snap.id
                        }
                        return@LaunchedEffect
                    }
                } else {
                    androidx.compose.runtime.withFrameNanos { }
                }
                if (!frame.active || snaps.getOrNull(index)?.id != snap.id) return@LaunchedEffect
                openedId = snap.id
                val opening = openings.open(snap.id)
                android.util.Log.i(
                    "Mosaik",
                    "snap open: ${index + 1}/${snaps.size} on screen ${android.os.SystemClock.elapsedRealtime() - started} ms after the tap (${if (ahead != null) "ready ahead" else "loaded now"}${if (s.video) ", video handed to the player" else ""})",
                )
                // The engine's answer (the Snap stays on screen meanwhile); a refusal is shown on it.
                opening.await().onFailure {
                    android.util.Log.w("Mosaik", "snap: couldn't open media: ${it.javaClass.simpleName}")
                    if (openedId == snap.id) openedId = null
                    path = null
                    bitmap = null
                    failedId = snap.id
                }
            }
        }
    }

    DisposableEffect(snaps, index) {
        onDispose { releaseCurrent() }
    }

    val haptic = androidx.compose.ui.platform.LocalHapticFeedback.current
    var settleDrag by remember(snaps) { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    val bgAlpha = (1f - (dragY.coerceAtLeast(0f) / (closeDistance * 2.2f))).coerceIn(0.2f, 1f)
    val currentSnap = snaps.getOrNull(index)

    Dialog(onDismissRequest = { finish() }, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(
            Modifier.fillMaxSize().background(Color.Black.copy(alpha = bgAlpha))
                .graphicsLayer {
                    translationY = dragY.coerceAtLeast(0f)
                    val f = 1f - (dragY.coerceAtLeast(0f) / (closeDistance * 4)).coerceIn(0f, 0.25f)
                    scaleX = f; scaleY = f
                },
        ) {
            val p = path
            val bmp = bitmap
            when {
                p != null && isVideo -> androidx.compose.runtime.key(frame) { AndroidView(
                    factory = { context ->
                        android.widget.VideoView(context).apply {
                            setOnPreparedListener { mp ->
                                mp.isLooping = true
                                mp.setOnInfoListener { _, what, _ ->
                                    if (what == android.media.MediaPlayer.MEDIA_INFO_VIDEO_RENDERING_START) frame.rendered()
                                    false
                                }
                                if (frame.active && !held) start()
                            }
                            setOnErrorListener { _, what, extra ->
                                // A video left behind by a tap (its file may be gone already) says nothing.
                                if (frame.active && tag == path) {
                                    frame.failed()
                                    if (openedId != null) Banner.error(tr("Couldn't play video"))
                                }
                                else android.util.Log.i("Mosaik", "snap: a video off screen stopped ($what/$extra), nothing shown")
                                true
                            }
                        }
                    },
                    update = { v -> video = v; if (v.tag != p) { v.tag = p; v.setVideoPath(p) } },
                    onRelease = { it.stopPlayback() },
                    modifier = Modifier.fillMaxSize(),
                ) }
                p != null && bmp != null -> Image(bmp, contentDescription = null, modifier = Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
                failedId != null && failedId == currentSnap?.id -> Text(tr("Couldn't open"), color = Color.White, modifier = Modifier.align(Alignment.Center))
                else -> CircularProgressIndicator(color = Color.White, modifier = Modifier.align(Alignment.Center))
            }

            // Authentic Snapchat Snap gestures: tap ANYWHERE advances to next Snap (never goes back on left tap),
            // hold pauses, swipe down dismisses.
            Box(
                Modifier.fillMaxSize()
                    .pointerInput(snaps, index) {
                        detectTapGestures(
                            onPress = { held = true; tryAwaitRelease(); held = false },
                            onTap = { next() },
                        )
                    }
                    .pointerInput(snaps, index) {
                        detectVerticalDragGestures(
                            onDragEnd = {
                                if (dragY > closeDistance) {
                                    haptic.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress)
                                    finish()
                                } else {
                                    settleDrag?.cancel()
                                    settleDrag = scope.launch {
                                        androidx.compose.animation.core.animate(
                                            dragY, 0f,
                                            animationSpec = androidx.compose.animation.core.spring(dampingRatio = 0.8f, stiffness = 600f),
                                        ) { v, _ -> dragY = v }
                                    }
                                }
                            },
                            onDragCancel = { dragY = 0f },
                            onVerticalDrag = { _, dy ->
                                settleDrag?.cancel()
                                dragY = (dragY + dy).coerceAtLeast(0f)
                            },
                        )
                    },
            )

            // Minimal top bar: sender avatar/name and download (no story bars, no queue count).
            Row(
                Modifier.fillMaxWidth().statusBarsPadding().padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Avatar(repo, name, avatar, "", 34.dp)
                Spacer(Modifier.width(8.dp))
                Column(Modifier.weight(1f)) {
                    Text(name.ifEmpty { tr("Snap") }, color = Color.White, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    currentSnap?.let { s ->
                        val ago = snapAgo(s.ts)
                        if (ago.isNotEmpty()) Text(ago, color = Color.White.copy(alpha = 0.8f), style = MaterialTheme.typography.labelSmall)
                    }
                }
                // Top right: download to the gallery (it replaces Close: swipe down or the back gesture closes).
                SaveSnapButton(path = path.takeIf { openedId == currentSnap?.id && openedId != null }, isVideo = isVideo, onUpsell = { finish(); Upsell.ask(Upsell.Perk.SAVE_MEDIA) })
            }

            // At the bottom: save in chat (the other person sees it saved, as on Snapchat), and the chat.
            Row(
                Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(16.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (currentSnap != null && openedId == currentSnap.id) Row(
                    Modifier.clip(RoundedCornerShape(50))
                        .background(if (savedInChat) SnapYellow else Color.Black.copy(alpha = 0.5f))
                        .clickable {
                            val nextSave = !savedInChat
                            savedInChat = nextSave
                            haptic.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.TextHandleMove)
                            scope.launch {
                                runCatching { repo.snapSaveMessage(roomId, currentSnap.id, nextSave) }
                                    .onFailure {
                                        savedInChat = !nextSave
                                        Banner.error(it.shown ?: tr("Snapchat refused the change."))
                                    }
                            }
                        }
                        .padding(horizontal = 18.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val ink = if (savedInChat) Color.Black else Color.White
                    Icon(if (savedInChat) Icons.Filled.Bookmark else Icons.Outlined.BookmarkBorder, contentDescription = null, tint = ink, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(if (savedInChat) tr("Saved in chat") else tr("Save in chat"), color = ink, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                }
                if (onOpenChat != null) Row(
                    Modifier.clip(RoundedCornerShape(50)).background(Color.Black.copy(alpha = 0.5f))
                        .clickable { releaseCurrent(); onOpenChat() }
                        .padding(horizontal = 18.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Outlined.ChatBubbleOutline, contentDescription = null, tint = Color.White, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text(tr("Send a chat"), color = Color.White, style = MaterialTheme.typography.labelLarge)
                }
            }
            // This full-screen window covers the app's own banner: it shows here too.
            Box(Modifier.align(Alignment.TopCenter)) { BannerHost() }
        }
    }
}

/** A Snap loaded before its turn: its file, and its picture decoded (null for a video). */
internal class SnapReady(val path: String, val video: Boolean, val bitmap: ImageBitmap?)

/** Premium: keep the Snap in the gallery, without Snapchat knowing (nothing is sent). */
@Composable
private fun SaveSnapButton(path: String?, isVideo: Boolean, onUpsell: () -> Unit) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val has = Upsell.has(Upsell.Perk.SAVE_MEDIA)
    Icon(
        if (has) Icons.Default.Download else Icons.Default.Lock, contentDescription = tr("Save"), tint = Color.White,
        modifier = Modifier.clip(CircleShape).background(Color.Black.copy(alpha = 0.38f)).clickable(enabled = path != null) {
            if (!has) {
                onUpsell()
                return@clickable
            }
            val p = path ?: return@clickable
            scope.launch {
                val ok = runCatching {
                    withContext(Dispatchers.IO) {
                        GallerySaver.save(ctx, File(p), if (isVideo) "video/mp4" else "image/jpeg", "mosaik-${System.currentTimeMillis()}.${if (isVideo) "mp4" else "jpg"}")
                    }
                }.isSuccess
                if (ok) Banner.done(tr("Saved to gallery")) else Banner.error(tr("Couldn't save"))
            }
        }.padding(8.dp).size(21.dp),
    )
}
