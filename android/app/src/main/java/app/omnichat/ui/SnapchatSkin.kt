package app.omnichat.ui

import androidx.compose.animation.core.animate
import androidx.compose.animation.core.spring
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.ui.layout.ContentScale
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Bookmark
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material.icons.outlined.Call
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Download
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.RadioButtonChecked
import androidx.compose.material.icons.outlined.Screenshot
import androidx.compose.material.icons.outlined.PhotoCamera
import androidx.compose.material.icons.outlined.Videocam
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.omnichat.Message
import app.omnichat.Repo
import app.omnichat.Room
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.launch

/*
 * Snapchat's authentic look: red/blue/purple status marks (New Snap, New Chat, Delivered,
 * Opened, Received), Bitmoji 3D avatars, and vertical-bar chat messages with Snaps, media,
 * voice notes, replies, and reactions.
 */

private val SnapPurple = Color(0xFF9B55A0)

/** The small mark before a status: a square for what came in, an arrow for what went out. */
private enum class SnapMark { SQUARE, ARROW }

/** "New Chat · 2 min", "Delivered · 15 min", "Opened · 3 min", "Received · 1 mo"... */
private data class SnapStatus(val mark: SnapMark?, val filled: Boolean, val color: Color, val label: String, val strong: Boolean)

private fun snapStatus(room: Room, dim: Color): SnapStatus {
    // Snaps are counted on their own (each one is opened when watched), chats apart.
    val chats = if (room.markedUnread && room.chatsNew == 0 && room.snapsNew == 0) 1 else room.chatsNew
    val snapColor = if (room.snapAudio) SnapPurple else SnapRed
    val isSnap = room.preview.equals("Snap", ignoreCase = true) || room.preview.startsWith("📷") || room.preview.startsWith("🎥")
    val incomingColor = if (isSnap) SnapRed else SnapBlue
    val notice = isSnapNotice(room.preview)
    return when {
        room.previewMine && room.previewStatus == "failed" -> SnapStatus(SnapMark.ARROW, false, SnapRed, tr("Failed to send"), true)
        room.previewMine && room.previewStatus == "pending" -> SnapStatus(SnapMark.ARROW, false, dim, tr("Sending…"), false)
        room.snapsNew > 0 && chats > 0 -> SnapStatus(SnapMark.SQUARE, true, snapColor, tr("New Snaps and Chats"), true)
        room.snapsNew > 1 -> SnapStatus(SnapMark.SQUARE, true, snapColor, tr("%1\$s new Snaps", room.snapsNew), true)
        room.snapsNew > 0 -> SnapStatus(SnapMark.SQUARE, true, snapColor, tr("New Snap"), true)
        room.snapsPhone > 0 -> SnapStatus(SnapMark.SQUARE, true, SnapRed, tr("New Snap on your phone"), true)
        chats > 9 -> SnapStatus(SnapMark.SQUARE, true, SnapBlue, tr("9+ new Chats"), true)
        chats > 1 -> SnapStatus(SnapMark.SQUARE, true, SnapBlue, tr("%1\$s new Chats", chats), true)
        chats > 0 -> SnapStatus(SnapMark.SQUARE, true, SnapBlue, tr("New Chat"), true)
        // A screenshot, a missed call: something that happened, not a message sent or received.
        notice -> SnapStatus(null, false, dim, snapNoticeText(room.preview, room.previewMine, room.previewFrom.ifEmpty { if (room.isDm) room.name else "" }), false)
        room.previewMine && room.previewRead -> SnapStatus(SnapMark.ARROW, false, incomingColor, tr("Opened"), false)
        room.previewMine -> SnapStatus(SnapMark.ARROW, true, incomingColor, tr("Delivered"), false)
        room.preview.isNotEmpty() -> SnapStatus(SnapMark.SQUARE, false, incomingColor, tr("Received"), false)
        else -> SnapStatus(null, false, dim, tr("Tap to chat"), false)
    }
}

/** Snaps playing from the list. Held above the list, so a row leaving its filter (its last Snap
 *  seen, in "Unread") does not close the player. */
internal val snapsPlaying = mutableStateOf<Pair<Room, List<Message>>?>(null)

/** The player for Snaps opened from the list; placed once in the inbox. */
@Composable
fun SnapListPlayer(repo: Repo, openRoom: (String) -> Unit) {
    val (room, snaps) = snapsPlaying.value ?: return
    SnapPlayer(
        repo = repo, roomId = room.id, name = room.name, avatar = room.avatar, snaps = snaps,
        onOpenChat = { snapsPlaying.value = null; openRoom(room.id) },
        onClose = { snapsPlaying.value = null },
    )
}

/** Plays a chat's new Snaps one after the other, oldest first; false when none can be watched here. */
suspend fun playSnaps(repo: Repo, room: Room): Boolean {
    val snaps = unopenedSnaps(runCatching { repo.timeline(room.id, 0, 300) }.getOrDefault(emptyList()))
    if (snaps.isEmpty()) return false
    snapsPlaying.value = room to snaps
    return true
}

/** "New Snap", "3 new Snaps"... for a Snapchat chat in the other looks; null when no Snap waits. */
fun newSnapsLabel(room: Room): String? {
    val chats = room.chatsNew
    return when {
        room.snapsNew > 0 && chats > 0 -> tr("New Snaps and Chats")
        room.snapsNew > 1 -> tr("%1\$s new Snaps", room.snapsNew)
        room.snapsNew > 0 -> tr("New Snap")
        room.snapsPhone > 0 -> tr("New Snap on your phone")
        else -> null
    }
}

/** The colour of a new Snap: red, purple when it has sound. */
fun newSnapsColor(room: Room): Color = if (room.snapAudio) SnapPurple else SnapRed

/** Marks of a received Snap that can be watched here ("viewed": written by an older version). */
private val watchableSnap = setOf("replayed", "viewed")

/** Incoming Snaps not opened yet that can be watched here, oldest first (Snapchat's order). */
fun unopenedSnaps(messages: List<Message>): List<Message> = messages
    .filter { m ->
        val meta = m.content.optJSONObject("com.omnichat.snap")
        !m.mine && !m.redacted && m.viewOnce() in watchableSnap && m.mediaUrl.isNotEmpty() && meta?.optBoolean("opened") != true
    }
    .sortedBy { it.ts }

@Composable
private fun SnapMarkIcon(mark: SnapMark, filled: Boolean, color: Color) {
    Canvas(Modifier.size(13.dp)) {
        val stroke = Stroke(width = 1.6.dp.toPx())
        when (mark) {
            SnapMark.SQUARE -> {
                val r = androidx.compose.ui.geometry.CornerRadius(2.dp.toPx())
                if (filled) drawRoundRect(color, cornerRadius = r)
                else drawRoundRect(
                    color,
                    topLeft = androidx.compose.ui.geometry.Offset(stroke.width / 2, stroke.width / 2),
                    size = androidx.compose.ui.geometry.Size(size.width - stroke.width, size.height - stroke.width),
                    cornerRadius = r,
                    style = stroke,
                )
            }
            SnapMark.ARROW -> {
                val w = size.width; val h = size.height; val i = if (filled) 0f else stroke.width / 2
                val p = Path().apply {
                    moveTo(i, i); lineTo(w - i, h / 2); lineTo(i, h - i); lineTo(w * 0.28f, h / 2); close()
                }
                if (filled) drawPath(p, color) else drawPath(p, color, style = stroke)
            }
        }
    }
}

/** "just now", "5 min", "3 h", "2 d", "4 w", "2 mo": how Snapchat dates its chats. */
fun snapAgo(ts: Long): String {
    if (ts <= 0) return ""
    val min = (System.currentTimeMillis() - ts) / 60_000
    return when {
        min < 1 -> tr("just now")
        min < 60 -> tr("%1\$s min", min)
        min < 24 * 60 -> tr("%1\$s h", min / 60)
        min < 7 * 24 * 60 -> tr("%1\$s d", min / (24 * 60))
        min < 30 * 24 * 60 -> tr("%1\$s w", min / (7 * 24 * 60))
        min < 365 * 24 * 60 -> tr("%1\$s mo", min / (30 * 24 * 60))
        else -> tr("%1\$s y", min / (365 * 24 * 60))
    }
}

/**
 * One chat in Snapchat's list: Bitmoji avatar, name, status line, a chat button on the right.
 * Snapchat 1:1 gestures:
 * - Tap when a New Snap is waiting -> opens the Snap directly fullscreen without entering the chat.
 * - Tap when no Snap is waiting, OR swipe left-to-right, OR tap the chat icon -> opens the chat.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SnapRoomRow(
    repo: Repo,
    room: Room,
    showNetwork: Boolean,
    account: String,
    draft: String = "",
    onClick: () -> Unit,
    onLongClick: () -> Unit,
) {
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    val status = snapStatus(room, skin.textDim)

    // Snaps play right from the list, oldest first, without entering the chat (as on Snapchat).
    var loadingSnap by remember(room.id) { mutableStateOf(false) }

    // Swipe left-to-right on the row opens the chat directly, just like Snapchat.
    var swipeDx by remember(room.id) { mutableFloatStateOf(0f) }
    var settleJob by remember(room.id) { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    val density = androidx.compose.ui.platform.LocalDensity.current
    val maxDrag = with(density) { 72.dp.toPx() }
    val openDrag = with(density) { 32.dp.toPx() }
    val openSpeed = with(density) { 300.dp.toPx() }

    // The new Snaps are looked up as soon as the row shows and the oldest one downloads, so a
    // tap plays it at once, without reading the chat again (the file only: Snapchat hears of
    // it when it is watched). A short pause first, so a fast scroll doesn't fetch every row.
    var readySnaps by remember(room.id, room.snapsNew) { mutableStateOf<List<Message>?>(null) }
    androidx.compose.runtime.LaunchedEffect(room.id, room.snapsNew) {
        if (room.snapsNew <= 0) return@LaunchedEffect
        kotlinx.coroutines.delay(150)
        val found = unopenedSnaps(runCatching { repo.timeline(room.id, 0, 300) }.getOrDefault(emptyList()))
        readySnaps = found
        found.firstOrNull()?.let { first ->
            val p = runCatching { repo.mediaPath(first.mediaUrl, ahead = true) }.getOrNull()
            if (p != null && first.msgType != "m.video" && !p.endsWith(".mp4", true) && !p.endsWith(".mov", true)) loadBitmap(p, 2048)
        }
    }

    fun openSnapsOrChat() {
        if (room.snapsNew <= 0 || loadingSnap) {
            onClick()
            return
        }
        readySnaps?.takeIf { it.isNotEmpty() }?.let {
            snapsPlaying.value = room to it
            return
        }
        loadingSnap = true
        scope.launch {
            val played = playSnaps(repo, room)
            loadingSnap = false
            if (!played) onClick()
        }
    }

    // With the app's navigation, the chat itself comes in under the finger (Snapchat's swipe);
    // without it (previews), the row moves and opens the chat once let go.
    val navSeek = app.omnichat.LocalNavSeek.current
    val width = with(density) { androidx.compose.ui.platform.LocalConfiguration.current.screenWidthDp.dp.toPx().coerceAtLeast(1f) }
    var pulled by remember(room.id) { mutableFloatStateOf(0f) }
    var pulling by remember(room.id) { mutableStateOf(false) }
    val target = app.omnichat.Screen.Chat(room.id)
    Row(
        Modifier.fillMaxWidth()
            .graphicsLayer { translationX = swipeDx }
            .draggable(
                orientation = Orientation.Horizontal,
                state = rememberDraggableState { delta ->
                    if (navSeek != null) {
                        pulled = (pulled + delta).coerceAtLeast(0f)
                        if (pulled > 0f) pulling = true
                        if (pulling) navSeek.drag(target, pulled / width)
                    } else {
                        settleJob?.cancel()
                        swipeDx = (swipeDx + delta * 0.65f).coerceIn(0f, maxDrag)
                    }
                },
                onDragStarted = { pulled = 0f; pulling = false },
                onDragStopped = { velocity ->
                    if (navSeek != null) {
                        val open = pulled > width * 0.3f || (velocity > openSpeed && pulled > openDrag / 2)
                        if (pulling) navSeek.release(target, open)
                        pulled = 0f
                        pulling = false
                    } else {
                        val open = swipeDx > openDrag || velocity > openSpeed
                        settleJob?.cancel()
                        settleJob = scope.launch {
                            animate(swipeDx, 0f, animationSpec = spring(dampingRatio = 0.82f, stiffness = 550f)) { v, _ -> swipeDx = v }
                        }
                        if (open) onClick()
                    }
                },
            )
            .combinedClickable(
                interactionSource = null, indication = null,
                onClick = { openSnapsOrChat() },
                onLongClick = onLongClick,
            )
            .padding(start = 14.dp, end = 10.dp, top = 9.dp, bottom = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Avatar(repo, room.name, room.avatar, if (showNetwork) room.network else "", 54.dp)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    room.name.ifEmpty { tr("Unnamed chat") }, style = MaterialTheme.typography.titleMedium,
                    fontWeight = if (status.strong) FontWeight.Bold else FontWeight.Medium,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
                if (room.muted) Icon(Icons.Default.NotificationsOff, contentDescription = tr("Muted"), Modifier.padding(start = 4.dp).size(15.dp), tint = skin.textDim)
                if (room.ghost) Text("👻", fontSize = 13.sp, modifier = Modifier.padding(start = 4.dp))
                if (account.isNotEmpty()) Text(
                    account, style = MaterialTheme.typography.labelSmall, color = skin.textDim, maxLines = 1,
                    modifier = Modifier.padding(start = 6.dp).clip(RoundedCornerShape(6.dp)).background(skin.textDim.copy(alpha = 0.12f)).padding(horizontal = 5.dp, vertical = 1.dp),
                )
            }
            // A locked chat's unsent text stays out of the list, as its messages do.
            if (draft.isNotBlank() && !app.omnichat.Shield.isLocked(androidx.compose.ui.platform.LocalContext.current, room.id)) {
                Text(
                    tr("Draft: %1\$s", draft),
                    style = MaterialTheme.typography.bodyMedium,
                    color = SnapRed,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(top = 2.dp),
                )
            } else {
                Row(Modifier.padding(top = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (status.mark != null) {
                        SnapMarkIcon(status.mark, status.filled, status.color)
                        Spacer(Modifier.width(6.dp))
                    }
                    Text(
                        if (loadingSnap) tr("Loading…") else status.label,
                        style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        color = if (status.strong) status.color else skin.textDim,
                        fontWeight = if (status.strong) FontWeight.SemiBold else FontWeight.Normal,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    val ago = snapAgo(room.lastTs)
                    if (ago.isNotEmpty()) Text(" · $ago", style = MaterialTheme.typography.bodyMedium, color = skin.textDim, maxLines = 1)
                }
            }
        }
        if (room.pinned) Text("📌", fontSize = 18.sp, modifier = Modifier.padding(horizontal = 6.dp))
        // Authentic Snapchat row right icon: Chat bubble when a New Snap is waiting (opens chat
        // directly without opening the Snap), Camera icon otherwise (matching stock Snapchat).
        Icon(
            if (room.snapsNew > 0) Icons.Outlined.ChatBubbleOutline else Icons.Outlined.PhotoCamera,
            contentDescription = if (room.snapsNew > 0) tr("Chat") else tr("Snap"),
            tint = skin.text.copy(alpha = 0.85f),
            modifier = Modifier
                .clip(RoundedCornerShape(12.dp))
                .clickable(interactionSource = null, indication = null, onClick = onClick)
                .padding(horizontal = 8.dp, vertical = 6.dp)
                .size(24.dp),
        )
    }

}

/** A day in the chat: "TODAY", "YESTERDAY", a date; small capitals, no pill. */
@Composable
fun SnapDayHeader(label: String) {
    val skin = LocalSkin.current
    Text(
        label.uppercase(), style = MaterialTheme.typography.labelMedium, color = skin.textDim,
        fontWeight = FontWeight.Medium, letterSpacing = 0.6.sp, textAlign = TextAlign.Center,
        modifier = Modifier.fillMaxWidth().padding(top = 14.dp, bottom = 4.dp),
    )
}

/**
 * One message as Snapchat shows it: no bubble, "ME" in red or the friend's name in blue above a
 * run of messages, and a vertical colour bar beside each, supporting text, Snaps, media, voice
 * notes, replies, and reactions.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun SnapMessage(
    repo: Repo,
    msg: Message,
    showLabel: Boolean,
    roomId: String = "",
    all: List<Message> = emptyList(),
    onOpenImage: (String) -> Unit = {},
    onReact: (String) -> Unit = {},
    onReplySnap: (() -> Unit)? = null,
    onSavedChanged: () -> Unit = {},
    onLongPress: () -> Unit,
) {
    val skin = LocalSkin.current
    val color = if (msg.mine) skin.mineSolid else skin.theirs
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val snapMeta = msg.content.optJSONObject("com.omnichat.snap")
    val snapKind = snapMeta?.optString("kind").orEmpty()
    val snapSaved = snapMeta?.optBoolean("saved") == true
    val hasWho = snapMeta?.has("saved_me") == true || snapMeta?.has("saved_other") == true
    val serverSavedMe = snapMeta?.optBoolean("saved_me") == true
    val serverSavedOther = snapMeta?.optBoolean("saved_other") == true
    var localSavedMe by remember(msg.id, serverSavedMe) { mutableStateOf(serverSavedMe) }
    val effectiveSavedOther = if (hasWho) serverSavedOther else (snapSaved && !msg.mine)
    val effectiveSavedMe = if (hasWho) localSavedMe else (localSavedMe || (snapSaved && msg.mine))
    val effectiveSaved = effectiveSavedMe || effectiveSavedOther
    val haptic = androidx.compose.ui.platform.LocalHapticFeedback.current
    val quoted = if (msg.replyTo.isNotEmpty()) all.firstOrNull { it.id == msg.replyTo } else null
    val isEphemeralSnap = !effectiveSaved && (snapKind == "photo" || snapKind == "video" || msg.viewOnce() != null)
    val canTapSave = !msg.redacted && roomId.isNotEmpty() && snapKind != "encrypted" && !isEphemeralSnap

    // Snapchat system/status notices (screenshots, screen recordings, calls, saved to camera roll):
    // rendered centered in bold uppercase like Snapchat, without a vertical sender bar.
    if (msg.msgType == "m.notice" && snapKind != "encrypted" && !msg.redacted) {
        // Written as Snapchat writes it, one sentence in grey capitals: "YOU TOOK A SCREENSHOT
        // OF CHAT!", "ATHINA SAVED A SNAP IN CHAT!".
        Text(
            snapNotice(msg).uppercase(),
            style = MaterialTheme.typography.labelMedium,
            fontWeight = FontWeight.Medium,
            letterSpacing = 1.sp,
            color = skin.textDim,
            textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
        )
        return
    }

    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp)) {
        if (showLabel) Text(
            if (msg.mine) tr("ME") else msg.senderName.ifEmpty { tr("Unknown") }.uppercase(),
            color = color, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Bold,
            modifier = Modifier.padding(top = 6.dp, bottom = 2.dp),
        )
        // Saved in the chat, as on Snapchat: the message sits on a light grey band (both people
        // see it) with a small bookmark at its end; who saved it is in its menu. Unsaved
        // messages stay plain: they go once both have seen them.
        val savedMedia = effectiveSaved && !msg.redacted && !msg.isSticker() && (msg.msgType == "m.image" || msg.msgType == "m.video" || snapKind == "photo" || snapKind == "video")
        val rowBg = if (effectiveSaved && !msg.redacted) {
            if (skin.dark) Color(0xFF262629) else Color(0xFFEAEAEF)
        } else Color.Transparent
        Row(
            Modifier.fillMaxWidth()
                .clip(RoundedCornerShape(topStart = 2.dp, bottomStart = 2.dp, topEnd = 9.dp, bottomEnd = 9.dp))
                .background(rowBg)
                .height(IntrinsicSize.Min)
                // Snapchat's messages don't flash when touched.
                .combinedClickable(
                    interactionSource = null,
                    indication = null,
                    onClick = {
                        if (canTapSave) {
                            val next = !effectiveSavedMe
                            localSavedMe = next
                            haptic.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.TextHandleMove)
                            scope.launch {
                                runCatching { repo.snapSaveMessage(roomId, msg.id, next) }
                                    .onSuccess { onSavedChanged() }
                                    .onFailure {
                                        localSavedMe = !next
                                        Banner.error(it.shown ?: tr("Snapchat refused the change."))
                                    }
                            }
                        }
                    },
                    onLongClick = onLongPress,
                ),
        ) {
            // The sender's colour beside each message, saved or not.
            Box(Modifier.width(2.5.dp).fillMaxHeight().background(color))
            Column(Modifier.padding(start = 10.dp, end = if (effectiveSaved) 10.dp else 4.dp, top = if (effectiveSaved) 5.dp else 2.dp, bottom = if (effectiveSaved) 5.dp else 3.dp).weight(1f)) {
                if (quoted != null && !msg.redacted) {
                    Row(
                        Modifier.padding(bottom = 4.dp).clip(RoundedCornerShape(8.dp))
                            .background(skin.surfaceHigh.copy(alpha = 0.7f))
                            .padding(horizontal = 8.dp, vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Column {
                            Text(
                                if (quoted.mine) tr("ME") else quoted.senderName.ifEmpty { tr("Unknown") },
                                style = MaterialTheme.typography.labelSmall,
                                fontWeight = FontWeight.Bold,
                                color = if (quoted.mine) skin.mineSolid else skin.theirs,
                                maxLines = 1,
                            )
                            Text(
                                if (quoted.content.optJSONObject("com.omnichat.snap")?.optString("kind") == "encrypted") tr("Encrypted message (open on Snapchat)") else quoted.preview(),
                                style = MaterialTheme.typography.bodySmall,
                                color = skin.textDim,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
                when {
                    msg.redacted -> Column {
                        Text(
                            tr("This message was deleted"),
                            style = MaterialTheme.typography.bodyLarge,
                            color = skin.textDim,
                        )
                        if (!msg.mine && System.currentTimeMillis() - msg.ts < 7 * 86_400_000L) PremiumHint(Upsell.Perk.KEEP_DELETED, tr("Premium keeps the messages others delete"))
                    }
                    snapKind == "encrypted" -> Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(Icons.Default.Lock, contentDescription = null, tint = skin.textDim, modifier = Modifier.size(15.dp))
                        Spacer(Modifier.width(6.dp))
                        Text(tr("Encrypted for your phone. Open Snapchat on your phone, then reopen this chat to read it here."), style = MaterialTheme.typography.bodyMedium, color = skin.textDim)
                    }
                    // Saved Snaps in chat (or any photo/video without view_once) render directly inline!
                    !effectiveSaved && (msg.viewOnce() != null || ((snapKind == "photo" || snapKind == "video") && msg.mediaUrl.isEmpty())) -> {
                        SnapInChat(
                            repo, roomId, msg, all,
                            accentSound = snapMeta?.optBoolean("has_audio") == true || snapKind == "video",
                            onReplySnap = onReplySnap,
                            onSavedChanged = onSavedChanged,
                        )
                    }
                    msg.isSticker() -> Box(Modifier.clickable(interactionSource = null, indication = null) { onOpenImage(msg.mediaUrl) }) { StickerMessage(repo, msg, 130.dp) }
                    // Snapchat keeps a photo narrow (about a third of the screen), its corners rounded.
                    (msg.msgType == "m.image" || snapKind == "photo") && msg.mediaUrl.isNotEmpty() -> Box(
                        Modifier.widthIn(min = 100.dp, max = 140.dp).heightIn(min = 100.dp, max = 250.dp)
                            .clip(RoundedCornerShape(12.dp)).clickable(interactionSource = null, indication = null) { onOpenImage(msg.mediaUrl) },
                    ) {
                        MediaImage(repo, msg.mediaUrl, 1080, Modifier.fillMaxWidth(), ContentScale.Crop)
                    }
                    (msg.msgType == "m.video" || snapKind == "video") && msg.mediaUrl.isNotEmpty() -> VideoMessage(repo, msg)
                    effectiveSaved && (msg.msgType in setOf("m.image", "m.video") || snapKind == "photo" || snapKind == "video") -> Row(
                        Modifier
                            .clip(RoundedCornerShape(10.dp))
                            .background(skin.surfaceHigh.copy(alpha = 0.7f))
                            .padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        val isVid = msg.msgType == "m.video" || snapKind == "video"
                        Icon(
                            if (isVid) Icons.Outlined.Videocam else Icons.Outlined.PhotoCamera,
                            contentDescription = null,
                            tint = if (isVid) SnapPurple else SnapRed,
                            modifier = Modifier.size(18.dp),
                        )
                        Text(
                            if (isVid) tr("Saved video") else tr("Saved photo"),
                            style = MaterialTheme.typography.bodyMedium,
                            fontWeight = FontWeight.Medium,
                            color = skin.text,
                        )
                    }
                    msg.msgType == "m.audio" && msg.mediaUrl.isNotEmpty() -> AudioMessage(repo, msg)
                    else -> Text(
                        msg.body,
                        style = MaterialTheme.typography.bodyLarge,
                        color = if (msg.status == "pending") skin.textDim else skin.text,
                    )
                }
                if (msg.deleted) {
                    Text(
                        tr("Deleted by sender · kept"),
                        style = MaterialTheme.typography.labelSmall,
                        color = skin.textDim,
                        modifier = Modifier.padding(top = 2.dp),
                    )
                }
                if (msg.reactions.isNotEmpty() && !msg.redacted) {
                    Row(
                        Modifier.padding(top = 4.dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        msg.reactions.forEach { r ->
                            Row(
                                Modifier.clip(RoundedCornerShape(12.dp))
                                    .background(if (r.mine) SnapBlue.copy(alpha = 0.2f) else skin.surfaceHigh)
                                    .clickable { onReact(r.key) }
                                    .padding(horizontal = 7.dp, vertical = 2.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                ReactionEmoji(repo, r.key, 15.dp, 13f)
                                if (r.count > 1) Text(
                                    " ${r.count}",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = skin.text,
                                )
                            }
                        }
                    }
                }
                when (msg.status) {
                    "pending" -> Text(tr("Sending…"), style = MaterialTheme.typography.labelSmall, color = skin.textDim)
                    "failed" -> Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            tr(msg.statusMsg.ifEmpty { "Failed to send" }), style = MaterialTheme.typography.labelSmall,
                            color = SnapRed, modifier = Modifier.weight(1f, fill = false),
                        )
                        if (msg.mine && msg.msgType == "m.text") Text(
                            tr("Resend"), style = MaterialTheme.typography.labelMedium, color = SnapBlue, fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.padding(start = 10.dp).combinedClickable(onClick = {
                                scope.launch {
                                    runCatching { repo.resend(msg.id) }.onFailure {
                                        Banner.error(it.shown ?: tr("Couldn't send"))
                                    }
                                }
                            }),
                        )
                    }
                }
            }
            if (effectiveSaved && !msg.redacted) Icon(
                Icons.Filled.Bookmark, contentDescription = tr("Saved in chat"), tint = skin.textDim.copy(alpha = 0.75f),
                modifier = Modifier.padding(top = 6.dp, end = 8.dp).size(12.dp),
            )
        }
        // A Snap kept in the chat: who kept it, centred under it as Snapchat writes it.
        if (savedMedia) {
            val other = if (msg.mine) all.firstOrNull { !it.mine }?.senderName.orEmpty() else msg.senderName
            val lines = buildList {
                if (effectiveSavedMe) add(tr("You saved a Snap in Chat!"))
                if (effectiveSavedOther) {
                    add(tr("%1\$s saved a Snap in Chat!", other.ifEmpty { tr("Someone") }))
                }
            }
            lines.forEach { line ->
                Text(
                    line.uppercase(), style = MaterialTheme.typography.labelMedium, color = skin.textDim,
                    letterSpacing = 0.6.sp, textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(top = 8.dp, bottom = 2.dp),
                )
            }
        }
    }
}

/** What Snapchat's notices say in the database (see the engine's `decode_status_message`). */
private val snapNotices = setOf(
    "Took a screenshot of chat!", "Took a screenshot of a Snap!", "Screen recorded chat!", "Screen recorded a Snap!",
    "Saved to camera roll", "Missed video call", "Missed voice call", "Video call ended", "Voice call ended",
    "Started a video call", "Started a voice call", "Updated group members", "Renamed the group", "Deleted a message", "Created the group",
)

fun isSnapNotice(body: String): Boolean = body in snapNotices

/** A Snapchat notice: something that happened in the chat, sent by no one. */
fun Message.isSnapNotice(): Boolean = msgType == "m.notice" && !redacted && isSnapNotice(body)

/** A Snapchat notice as one sentence about who did it. */
fun snapNotice(msg: Message): String = snapNoticeText(msg.body, msg.mine, msg.senderName)

fun snapNoticeText(body: String, mine: Boolean, who: String): String {
    val name = who.ifEmpty { tr("Someone") }
    fun said(mineText: String, theirs: String) = if (mine) tr(mineText) else tr(theirs, name)
    return when (body) {
        "Took a screenshot of chat!" -> said("You took a screenshot of Chat!", "%1\$s took a screenshot of Chat!")
        "Took a screenshot of a Snap!" -> said("You took a screenshot of a Snap!", "%1\$s took a screenshot of a Snap!")
        "Screen recorded chat!" -> said("You screen recorded Chat!", "%1\$s screen recorded Chat!")
        "Screen recorded a Snap!" -> said("You screen recorded a Snap!", "%1\$s screen recorded a Snap!")
        "Saved to camera roll" -> said("You saved to Camera Roll!", "%1\$s saved to Camera Roll!")
        else -> (if (mine) tr("You") else name) + " · " + tr(body)
    }
}

/**
 * A Snapchat notice in Mosaik's own look: no bubble and no side, a small glass capsule in the
 * middle with what happened and when.
 */
@Composable
fun SnapNoticeLine(msg: Message) {
    val skin = LocalSkin.current
    val icon = when {
        msg.body.contains("screenshot") -> Icons.Outlined.Screenshot
        msg.body.contains("recorded") -> Icons.Outlined.RadioButtonChecked
        msg.body.contains("ideo call") -> Icons.Outlined.Videocam
        msg.body.contains("oice call") -> Icons.Outlined.Call
        msg.body.contains("camera roll") -> Icons.Outlined.Download
        else -> Icons.Outlined.Info
    }
    Box(Modifier.fillMaxWidth().padding(horizontal = 28.dp, vertical = 7.dp), contentAlignment = Alignment.Center) {
        Row(
            Modifier.clip(CircleShape)
                .background(AppleColors.searchFill(skin.dark))
                .border(0.5.dp, AppleColors.separator(skin.dark), CircleShape)
                .padding(start = 9.dp, end = 12.dp, top = 5.dp, bottom = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(icon, contentDescription = null, tint = skin.textDim, modifier = Modifier.size(14.dp))
            Spacer(Modifier.width(6.dp))
            Text(
                snapNotice(msg).trimEnd('!', ' ', '\u202F', '\u00A0'),
                style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Medium, color = skin.textDim,
                maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
            )
            Text(" · " + clockTime(msg.ts), style = MaterialTheme.typography.labelMedium, color = skin.textDim.copy(alpha = 0.7f))
        }
    }
}

/** Whether someone kept this Snapchat message in the chat (it then stays, for both people). */
fun Message.snapSaved(): Boolean = content.optJSONObject("com.omnichat.snap")?.optBoolean("saved") == true

/**
 * Who kept a Snapchat message in the chat, for its menu: "Saved by you", "Saved by Emma",
 * "Saved by you and Emma"; null when no one did.
 */
fun snapSavedBy(msg: Message, all: List<Message>): String? {
    val meta = msg.content.optJSONObject("com.omnichat.snap") ?: return null
    if (!meta.optBoolean("saved")) return null
    val me = meta.optBoolean("saved_me")
    val other = meta.optBoolean("saved_other")
    val ids = meta.optJSONArray("saved_by_others")?.let { a -> (0 until a.length()).map { a.optString(it) } }.orEmpty()
    val names = ids.mapNotNull { id -> all.firstOrNull { it.sender == id && it.senderName.isNotEmpty() }?.senderName }.distinct()
        .ifEmpty {
            // A chat of two: the other person is the sender of a received message.
            if (!other) emptyList()
            else listOfNotNull((if (!msg.mine) msg.senderName else all.firstOrNull { !it.mine }?.senderName)?.takeIf { it.isNotEmpty() })
        }
    val others = if (names.isNotEmpty()) names.joinToString(", ") else if (other) tr("Someone") else ""
    return when {
        me && others.isNotEmpty() -> tr("Saved by you and %1\$s", others)
        me -> tr("Saved by you")
        others.isNotEmpty() -> tr("Saved by %1\$s", others)
        else -> tr("Saved in chat")
    }
}

/** A Snap's timer as Snapchat shows it: "∞" with no time limit, "5s", or "" when unknown. */
fun snapTimerLabel(meta: org.json.JSONObject?): String {
    if (meta == null || !meta.has("timer_secs")) return ""
    val secs = meta.optInt("timer_secs", -1)
    return when {
        secs == 0 -> "∞"
        secs > 0 -> tr("%1\$ds", secs)
        else -> ""
    }
}

/** A received Snap that Snapchat no longer shows in the chat: erased after being watched, or gone. */
fun snapGoneFromChat(m: Message): Boolean {
    if (m.mine) return false
    val meta = m.content.optJSONObject("com.omnichat.snap") ?: return false
    if (meta.optBoolean("saved")) return false
    val vo = m.viewOnce() ?: return false
    // Erased by Snapchat once watched (here it may still be kept as "deleted by the sender").
    if (m.deleted || m.redacted) return true
    val opened = meta.optBoolean("opened") || vo == "opened"
    // Not opened and nothing left to open here, nor on the phone: Snapchat no longer has it.
    return !opened && vo != "phone_only" && (vo !in watchableSnap || m.mediaUrl.isEmpty())
}

/**
 * A Snap in the chat, as Snapchat shows it: a filled square and "New Snap · Tap to view" until it
 * is opened (a tap plays it and the new Snaps after it), then "Opened" with the one Replay while it
 * is still here, or "Open it on your phone" for Snaps Snapchat keeps for the phone.
 */
@Composable
private fun SnapInChat(
    repo: Repo,
    roomId: String,
    msg: Message,
    all: List<Message>,
    accentSound: Boolean,
    onReplySnap: (() -> Unit)? = null,
    onSavedChanged: () -> Unit = {},
) {
    val skin = LocalSkin.current
    val meta = msg.content.optJSONObject("com.omnichat.snap")
    val accent = if (accentSound) SnapPurple else SnapRed
    val vo = msg.viewOnce()
    val opened = meta?.optBoolean("opened") == true || vo == "opened"
    val canReplay = !msg.mine && opened && vo in watchableSnap && meta?.optBoolean("can_replay") == true && msg.mediaUrl.isNotEmpty()
    val canView = !msg.mine && !opened && vo in watchableSnap && msg.mediaUrl.isNotEmpty() && roomId.isNotEmpty()
    var playing by remember(msg.id) { mutableStateOf<List<Message>>(emptyList()) }
    var replayUsed by remember(msg.id) { mutableStateOf(false) }

    val timer = snapTimerLabel(meta)
    val (title, sub) = when {
        msg.mine && opened -> tr("Opened") to timer
        msg.mine -> tr("Delivered") to timer
        canView -> tr("New Snap") to tr("Tap to view")
        !opened && vo == "phone_only" -> tr("New Snap") to tr("Open it on your phone")
        // Watched here and its one replay left: held, it plays again (as Snapchat offers).
        canReplay && !replayUsed -> tr("Hold to replay or save") to ""
        // Watched and no replay left (or watched on the phone): "Opened", an empty square.
        else -> tr("Opened") to ""
    }
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp))
            .background(skin.surfaceHigh.copy(alpha = 0.45f))
            .border(1.dp, skin.textDim.copy(alpha = 0.22f), RoundedCornerShape(12.dp))
            .combinedClickable(
                interactionSource = null,
                indication = null,
                enabled = canView || (canReplay && !replayUsed),
                onClick = {
                    if (canView) {
                        // This Snap, then the new ones after it, as Snapchat plays them.
                        val queue = unopenedSnaps(all).filter { it.ts >= msg.ts }
                        playing = if (queue.any { it.id == msg.id }) queue else listOf(msg)
                    }
                },
                // Watched: held, it plays again (its one replay), as on Snapchat.
                onLongClick = { if (canReplay && !replayUsed) { replayUsed = true; playing = listOf(msg) } },
            )
            .padding(horizontal = 14.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        SnapMarkIcon(
            mark = if (msg.mine) SnapMark.ARROW else SnapMark.SQUARE,
            filled = !opened,
            color = accent,
        )
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f)) {
            Text(
                title, style = if (opened && !msg.mine) MaterialTheme.typography.bodyLarge else MaterialTheme.typography.bodyMedium,
                fontWeight = if (opened && !msg.mine) FontWeight.Normal else FontWeight.SemiBold, color = if (opened) skin.text else accent,
            )
            if (sub.isNotEmpty()) Text(sub, style = MaterialTheme.typography.bodySmall, color = skin.textDim)
        }
        if (onReplySnap != null && !msg.mine) {
            Box(
                Modifier.size(34.dp).clip(CircleShape).background(Color.White.copy(alpha = 0.92f))
                    .clickable(onClick = onReplySnap),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Outlined.PhotoCamera, contentDescription = tr("Send a Snap"), tint = Color.Black, modifier = Modifier.size(19.dp))
            }
        }
    }
    if (playing.isNotEmpty()) {
        SnapPlayer(
            repo = repo, roomId = roomId, name = msg.senderName, avatar = "", snaps = playing,
            onOpenChat = null, onClose = { playing = emptyList(); onSavedChanged() },
        )
    }
}

/** A filter above Snapchat's list: plain bold words, the unread count in a white pill. */
@Composable
fun SnapChip(label: String, selected: Boolean, count: Int, onClick: () -> Unit) {
    val skin = LocalSkin.current
    Row(
        Modifier.clip(RoundedCornerShape(50)).background(if (selected) skin.surfaceHigh else Color.Transparent)
            .clickable(onClick = onClick).padding(horizontal = 12.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, color = skin.text, fontWeight = FontWeight.Bold, style = MaterialTheme.typography.titleSmall)
        if (count > 0) Text(
            if (count > 9) tr("9+") else count.toString(), color = if (skin.dark) Color.Black else Color.White,
            style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.Bold,
            modifier = Modifier.padding(start = 6.dp).clip(RoundedCornerShape(50)).background(skin.text).padding(horizontal = 7.dp, vertical = 1.dp),
        )
    }
}
