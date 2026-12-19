package app.omnichat.ui

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.GallerySaver
import app.omnichat.Message
import app.omnichat.Repo
import app.omnichat.tr
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * A Snap that stays in the chat (saved there by someone, or sent to be kept) with its media here:
 * an ordinary photo or video, whatever its "opened" mark says.
 */
fun Message.snapKept(): Boolean {
    val snap = content.optJSONObject("com.omnichat.snap") ?: return false
    return mediaUrl.isNotEmpty() && (snap.optBoolean("saved") || snap.optInt("save_policy") == 2)
}

/**
 * View once media ("com.omnichat.view_once" in the content):
 * - "phone_only": the network never gives it to linked devices or the web;
 * - "viewed" / "replayed": a disappearing photo, video, or Snap we can open (and replay 1x);
 * - "opened": already opened (unless Ghost Mode view-once kept it openable);
 * - "sent" / true: one we sent.
 */
fun Message.viewOnce(): String? = if (snapKept()) null else when (val v = content.opt("com.omnichat.view_once")) {
    is String -> v.ifEmpty { null }
    true -> "sent"
    else -> null
}

@Composable
fun ViewOnceMessage(repo: Repo, roomId: String, msg: Message) {
    val kind = msg.viewOnce() ?: return
    val scope = rememberCoroutineScope()
    val snapMeta = msg.content.optJSONObject("com.omnichat.snap")
    val isSnap = snapMeta != null
    var playingSnap by remember(msg.id) { mutableStateOf<Message?>(null) }
    playingSnap?.let { snap ->
        SnapPlayer(repo, roomId, snap.senderName, "", listOf(snap), null) { playingSnap = null }
    }
    val what = if (msg.msgType == "m.video") tr("video") else if (msg.msgType == "m.audio") tr("voice message") else tr("photo")

    var usedUp by remember(msg.id) { mutableStateOf(false) }
    var canReplay by remember(msg.id) { mutableStateOf(snapMeta?.optBoolean("can_replay") == true) }
    var consumeOnClose by remember(msg.id) { mutableStateOf(false) }
    var markReplayableOnClose by remember(msg.id) { mutableStateOf(false) }
    var loading by remember(msg.id) { mutableStateOf(false) }
    var loadError by remember(msg.id) { mutableStateOf<String?>(null) }
    var showing by remember(msg.id) { mutableStateOf<String?>(null) }
    var showingVideo by remember(msg.id) { mutableStateOf(msg.msgType == "m.video") }

    Row(verticalAlignment = Alignment.CenterVertically) {
        if (loading) {
            CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
            Spacer(Modifier.width(8.dp))
        } else {
            Text(if (canReplay) "↻ " else "◎ ", style = MaterialTheme.typography.titleMedium, color = MaterialTheme.colorScheme.primary)
        }
        Column {
            when {
                kind == "phone_only" -> {
                    Text(tr("View once message"), style = MaterialTheme.typography.bodyMedium)
                    Text(tr("Open it on your phone: it is never sent to linked devices."), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
                // A Snap we sent: Snapchat calls it a Snap, with where it is and its timer (∞
                // when it has no time limit), never "view once".
                kind == "sent" && isSnap -> {
                    val state = when {
                        msg.status == "pending" -> tr("Sending…")
                        msg.status == "failed" -> tr("Failed to send")
                        snapMeta?.optBoolean("opened") == true -> tr("Opened")
                        else -> tr("Delivered")
                    }
                    Text(listOf(tr("Snap"), state, snapTimerLabel(snapMeta)).filter { it.isNotEmpty() }.joinToString(" · "), style = MaterialTheme.typography.bodyMedium)
                }
                kind == "sent" -> Text(tr("View once %1\$s", what), style = MaterialTheme.typography.bodyMedium)
                // Opened, but kept here by the chat's "Keep photos, videos & Snaps": shown again
                // from this phone, telling no one.
                (kind == "opened" || usedUp) && msg.content.optBoolean("com.omnichat.kept_here") -> Text(
                    tr("Opened · kept here, tap to view"),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.clickable(interactionSource = null, indication = null, enabled = !loading) {
                        loading = true
                        scope.launch {
                            val opened = runCatching { repo.viewOnceOpen(roomId, msg.id) }.getOrNull()
                            loading = false
                            if (opened != null) {
                                showingVideo = msg.msgType == "m.video" || opened.first.endsWith(".mp4", ignoreCase = true)
                                consumeOnClose = false
                                markReplayableOnClose = false
                                showing = opened.first
                            }
                        }
                    },
                )
                kind == "opened" || usedUp -> Text(tr("Opened"), style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                else -> {
                    val label = when {
                        loading -> tr("Loading…")
                        loadError != null -> tr("Couldn't open · tap to retry")
                        !isSnap && (canReplay || msg.content.optBoolean("com.omnichat.ig_replay_left")) -> tr("Tap to replay")
                        isSnap && canReplay -> tr("Tap to replay Snap")
                        isSnap -> tr("Tap to view Snap")
                        else -> tr("View once %1\$s · tap to open", what) + if (kind == "replayed") tr(" (replay allowed)") else ""
                    }
                    Text(
                        label,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = if (isSnap) FontWeight.SemiBold else FontWeight.Normal,
                        color = if (loadError != null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface,
                        modifier = Modifier.clickable(interactionSource = null, indication = null, enabled = !loading) {
                            if (isSnap && msg.mediaUrl.isNotEmpty()) {
                                playingSnap = msg
                                return@clickable
                            }
                            loading = true
                            loadError = null
                            scope.launch {
                                val started = android.os.SystemClock.elapsedRealtime()
                                val res = runCatching { repo.viewOnceOpen(roomId, msg.id) }
                                // From the tap to the file (the engine's "snap open" line says
                                // whether it was here already or fetched now).
                                android.util.Log.i("Mosaik", "snap open (chat): engine ${android.os.SystemClock.elapsedRealtime() - started} ms${if (res.isFailure) ", failed" else ""}")
                                loading = false
                                val opened = res.getOrNull()
                                if (opened == null) {
                                    val err = res.exceptionOrNull()?.message.orEmpty()
                                    if (err.contains("already opened", ignoreCase = true)) {
                                        usedUp = true
                                    } else {
                                        loadError = err.ifEmpty { tr("Couldn't open") }
                                    }
                                    return@launch
                                }
                                val path = opened.first
                                showingVideo = msg.msgType == "m.video" || path.endsWith(".mp4", ignoreCase = true) || path.endsWith(".mov", ignoreCase = true)
                                consumeOnClose = opened.second == 0
                                markReplayableOnClose = opened.second == 1
                                showing = path
                            }
                        },
                    )
                    // Opened without the sender knowing: Premium's ghost mode, offered here.
                    if (!msg.mine && !loading) PremiumHint(Upsell.Perk.GHOST, tr("Open it without them knowing"))
                }
            }
        }
    }

    val path = showing
    if (path != null) {
        SnapFullscreenDialog(
            path = path,
            initialIsVideo = showingVideo,
            onClose = {
                showing = null
                if (consumeOnClose) usedUp = true
                if (markReplayableOnClose) canReplay = true
                scope.launch { repo.viewOnceClosed(roomId, msg.id) }
            },
        )
    }
}

/**
 * Reusable full-screen Snap / View-Once viewer (photo or video), used both from inside a chat
 * and when tapping an unread Snap directly in Snapchat's chat list. Includes Premium silent Save.
 */
@Composable
fun SnapFullscreenDialog(
    path: String,
    initialIsVideo: Boolean,
    onClose: () -> Unit,
) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var isVideo by remember(path) { mutableStateOf(initialIsVideo) }
    var bitmap by remember(path) { mutableStateOf<ImageBitmap?>(null) }
    var showSaveUpsell by remember(path) { mutableStateOf(false) }

    LaunchedEffect(path, initialIsVideo) {
        if (!initialIsVideo) {
            val started = android.os.SystemClock.elapsedRealtime()
            val bmp = loadBitmap(path, 2048)
            if (bmp != null) bitmap = bmp else isVideo = true
            android.util.Log.i("Mosaik", "snap open (chat): decode ${android.os.SystemClock.elapsedRealtime() - started} ms")
        }
    }

    Dialog(onDismissRequest = onClose, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(
            Modifier.fillMaxSize().background(Color.Black).clickable(interactionSource = null, indication = null) { if (!showSaveUpsell) onClose() },
            contentAlignment = Alignment.Center,
        ) {
            val bmp = bitmap
            if (isVideo) {
                androidx.compose.ui.viewinterop.AndroidView(
                    factory = { context ->
                        android.widget.VideoView(context).apply {
                            setVideoPath(path)
                            setOnPreparedListener { mp -> mp.isLooping = true; start() }
                            setOnErrorListener { _, _, _ ->
                                Banner.error(tr("Couldn't play video"))
                                true
                            }
                        }
                    },
                    modifier = Modifier.fillMaxSize(),
                )
            } else if (bmp != null) {
                Image(bmp, contentDescription = null, modifier = Modifier.fillMaxSize(), contentScale = ContentScale.Fit)
            } else {
                CircularProgressIndicator(color = Color.White)
            }

            // Top bar: Silent Save (Premium) on the left, Close on the right.
            Row(
                Modifier
                    .align(Alignment.TopStart)
                    .systemBarsPadding()
                    .padding(16.dp)
                    .clip(RoundedCornerShape(24.dp))
                    .background(Color.Black.copy(alpha = 0.55f))
                    .clickable {
                        if (!Upsell.has(Upsell.Perk.SAVE_MEDIA)) {
                            showSaveUpsell = true
                            return@clickable
                        }
                        scope.launch {
                            val ok = runCatching {
                                withContext(Dispatchers.IO) {
                                    val file = File(path)
                                    val mime = if (isVideo) "video/mp4" else "image/jpeg"
                                    val name = "mosaik-${System.currentTimeMillis()}.${if (isVideo) "mp4" else "jpg"}"
                                    GallerySaver.save(ctx, file, mime, name)
                                }
                            }.isSuccess
                            if (ok) Banner.done(tr("Saved to gallery")) else Banner.error(tr("Couldn't save"))
                        }
                    }
                    .padding(horizontal = 14.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    if (Upsell.has(Upsell.Perk.SAVE_MEDIA)) Icons.Default.Download else Icons.Default.Lock,
                    contentDescription = tr("Save"),
                    tint = Color.White,
                    modifier = Modifier.size(18.dp),
                )
                Text(tr("Save"), color = Color.White, style = MaterialTheme.typography.labelLarge)
            }

            TextButton(
                onClick = onClose,
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .systemBarsPadding()
                    .padding(16.dp)
                    .clip(RoundedCornerShape(24.dp))
                    .background(Color.Black.copy(alpha = 0.55f)),
            ) {
                Text(tr("Close"), color = Color.White)
            }

            if (showSaveUpsell) {
                Surface(
                    shape = RoundedCornerShape(20.dp),
                    tonalElevation = 6.dp,
                    modifier = Modifier.align(Alignment.BottomCenter).padding(20.dp),
                ) {
                    Column(Modifier.padding(18.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(tr("Save silently with Premium"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                        Text(
                            tr("Save Snaps, view-once photos and videos to your gallery without notifying the sender."),
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(onClick = {
                                onClose()
                                Upsell.ask(Upsell.Perk.SAVE_MEDIA)
                            }) {
                                Text(tr("See plans"))
                            }
                            TextButton(onClick = { showSaveUpsell = false }) {
                                Text(tr("Keep viewing"))
                            }
                        }
                    }
                }
            }
            // This full-screen window covers the app's own banner: it shows here too.
            Box(Modifier.align(Alignment.TopCenter)) { BannerHost() }
        }
    }
}
