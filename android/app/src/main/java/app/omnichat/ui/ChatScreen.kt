package app.omnichat.ui

import androidx.compose.animation.animateContentSize
import androidx.compose.material.icons.outlined.Person
import androidx.compose.material.icons.outlined.Call
import androidx.compose.material.icons.outlined.Notes
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.Videocam
import androidx.compose.material.icons.outlined.Headset
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.runtime.collectAsState
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.ui.unit.sp
import androidx.compose.ui.focus.focusRequester
import androidx.compose.material.icons.outlined.Keyboard
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.shadow
import androidx.compose.material.icons.automirrored.filled.Forward
import androidx.compose.material.icons.automirrored.outlined.Undo
import androidx.compose.material.icons.automirrored.outlined.Send
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.outlined.Delete
import androidx.compose.material.icons.outlined.Download
import androidx.compose.material.icons.outlined.Alarm
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.Bookmark
import androidx.compose.material.icons.filled.BookmarkRemove
import androidx.compose.material.icons.outlined.BookmarkBorder
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material.icons.outlined.PushPin
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.Edit
import app.omnichat.shown
import app.omnichat.tr
import app.omnichat.systemNotice
import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.ui.graphics.Brush
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.material.icons.filled.Tag
import androidx.compose.material.icons.outlined.Campaign
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.draw.drawBehind
import androidx.compose.material3.LocalContentColor
import androidx.compose.material.icons.automirrored.filled.Reply
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitHorizontalTouchSlopOrCancellation
import androidx.compose.foundation.gestures.horizontalDrag
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.content.hasMediaType
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.ime
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.border
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowBackIos
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.outlined.PhotoCamera
import androidx.compose.material.icons.outlined.AddCircleOutline
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.LocationOn
import androidx.compose.material.icons.outlined.Poll
import androidx.compose.material.icons.outlined.Event
import androidx.compose.material.icons.outlined.LocationOff
import androidx.compose.material.icons.outlined.MyLocation
import androidx.compose.material.icons.outlined.GroupAdd
import androidx.compose.material.icons.outlined.VisibilityOff
import androidx.compose.material.icons.outlined.EmojiEmotions
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.Message
import app.omnichat.Networks
import app.omnichat.Prefs
import app.omnichat.Notifier
import app.omnichat.OmniApp
import app.omnichat.Repo
import app.omnichat.LiveShare
import app.omnichat.Room
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.delay
import org.json.JSONObject
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import app.omnichat.batched
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.Dispatchers
import java.io.File


@OptIn(ExperimentalMaterial3Api::class, FlowPreview::class)
private const val MY_MXID = "@me:omni.local"

private fun snapchatTextShare(text: String) = android.content.Intent(android.content.Intent.ACTION_SEND)
    .setPackage("com.snapchat.android")
    .setType("text/plain")
    .putExtra(android.content.Intent.EXTRA_TEXT, text)

/**
 * What a chat showed when it was left, for the last few chats: going back to it (from its
 * profile, a photo, another chat) shows it at once as it was, instead of rebuilding it under
 * the back gesture (empty, then messages and pictures popping in).
 */
internal object ChatMemory {
    data class Shown(
        val room: Room?, val messages: List<Message>, val limit: Long,
        val members: List<app.omnichat.Member>, val memberAvatars: Map<String, String>,
        val roomNetwork: String, val dmAvatar: String, val caps: app.omnichat.Caps?, val pinned: List<String>,
    )
    private val chats = object : LinkedHashMap<String, Shown>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Shown>?) = size > 16
    }
    @Synchronized fun get(roomId: String): Shown? = chats[roomId]
    @Synchronized fun put(roomId: String, shown: Shown) { chats[roomId] = shown }
    @Synchronized fun trim() { chats.keys.toList().dropLast(3).forEach { chats.remove(it) } }
    /** Forgets these chats (the private space closed). */
    @Synchronized fun forget(ids: Collection<String>) { ids.forEach { chats.remove(it); siblings.remove(it); canSend.remove(it) } }

    /** Whether texts can be sent in a chat, once known: the composer is there from the first frame. */
    /** The same person's chats on the other networks, as last found (the bar is there at once). */
    val siblings = java.util.concurrent.ConcurrentHashMap<String, List<Room>>()
    val canSend = java.util.concurrent.ConcurrentHashMap<String, Boolean>()

    /** Reads a chat's last messages ahead (only what is on the phone), so it opens already drawn. */
    suspend fun warm(repo: Repo, room: Room) {
        val have = get(room.id)
        if (have != null && have.room?.lastTs == room.lastTs) return
        // Under 20, the engine answers from the database alone (it asks the network for nothing).
        val messages = runCatching { repo.timeline(room.id, 0, 19) }.getOrNull() ?: return
        val info = runCatching { repo.roomInfo(room.id) }.getOrNull()
        put(
            room.id,
            Shown(
                room, if (have != null && have.messages.size > messages.size && have.messages.lastOrNull()?.id == messages.lastOrNull()?.id) have.messages else messages,
                have?.limit ?: 50L, info?.members.orEmpty(), info?.members.orEmpty().associate { it.userId to it.avatar },
                info?.network ?: room.network, info?.other?.avatar.orEmpty(), have?.caps, have?.pinned.orEmpty(),
            ),
        )
    }
}

@Composable
fun ChatScreen(repo: Repo, roomId: String, back: () -> Unit, openInfo: () -> Unit = {}, openRoom: (String) -> Unit = {}) {
    // The chat takes its network's look (WhatsApp green, Instagram gradient bubbles...).
    var network by remember(roomId) { mutableStateOf(repo.knownNetwork(roomId)) }
    LaunchedEffect(roomId) { if (network == null) network = repo.roomNetwork(roomId) }
    val n = network ?: return
    // An Instagram chat's posts, profiles and stories act as the chat's own account.
    var igLogin by remember(roomId) { mutableStateOf(ChatMemory.get(roomId)?.room?.loginId.orEmpty()) }
    LaunchedEffect(roomId, n) {
        if (n == "instagram" && igLogin.isEmpty()) igLogin = runCatching { repo.room(roomId)?.loginId }.getOrNull().orEmpty()
    }
    val igRepo = if (n == "instagram") repo.asIgAccount(igLogin) else repo
    SkinTheme(n) { ChatLockGate(roomId, back) { ChatThemed(repo, roomId, n) { InstagramLinksInApp(igRepo) { key(roomId) { androidx.compose.runtime.CompositionLocalProvider(LocalOpenRoom provides openRoom, LocalChatNetwork provides n, LocalIgRepo provides igRepo) { ChatScreenContent(repo, roomId, n, back, openInfo, openRoom) } } } } } }
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class, FlowPreview::class)
@Composable
private fun ChatScreenContent(repo: Repo, roomId: String, network: String, back: () -> Unit, openInfo: () -> Unit, openRoom: (String) -> Unit) {
    val skin = LocalSkin.current
    val snapchat = network == "snapchat"
    // SMS have no reactions, edits, replies or unsending: only what a text message can do.
    val sms = network == "sms"
    // Whose plain text carries formatting markers (RichText.markersIn).
    RichText.networks[roomId] = network
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val haptics = rememberHaptics()
    val shown = remember(roomId) { ChatMemory.get(roomId) }
    var room by remember { mutableStateOf(shown?.room) }
    var messages by remember { mutableStateOf(shown?.messages.orEmpty()) }
    LaunchedEffect(messages.isNotEmpty()) {
        if (messages.isNotEmpty()) app.omnichat.Analytics.milestone("first_message_viewed")
    }
    var limit by remember { mutableStateOf(shown?.limit ?: 50L) }
    var typing by remember { mutableStateOf<String?>(null) }
    var typingUntil by remember { mutableStateOf(0L) }
    var presence by remember { mutableStateOf<String?>(null) }
    // The composer's text. A TextFieldState (not a String) so the keyboard can also insert
    // GIFs and stickers (Gboard and others), received by contentReceiver below.
    val draftState = androidx.compose.foundation.text.input.rememberTextFieldState()
    val draft = draftState.text.toString()
    fun setDraft(text: String) = draftState.setTextAndPlaceCursorAtEnd(text)
    // People picked from the mention suggestions (user ID → name), sent as mentions while
    // their "@Name" is still in the text.
    var mentionPicks by remember(roomId) { mutableStateOf(mapOf<String, String>()) }
    var scheduling by remember { mutableStateOf(false) }
    var remindAbout by remember { mutableStateOf<Message?>(null) }
    var scheduledHere by remember { mutableStateOf<List<app.omnichat.Repo.ScheduledMessage>>(emptyList()) }
    var showScheduled by remember { mutableStateOf(false) }
    var editingScheduled by remember { mutableStateOf<app.omnichat.Repo.ScheduledMessage?>(null) }
    // The text the typing signal below starts from: what was in the box once the saved draft
    // was put back (null until then), so putting it back never says "typing".
    val typingFrom = remember(roomId) { mutableStateOf<String?>(null) }
    // The unsent text is kept per chat, as the official apps do.
    LaunchedEffect(roomId) {
        val saved = app.omnichat.Drafts.get(context, roomId).ifBlank { runCatching { repo.draft(roomId) }.getOrDefault("") }
        // Not over what the user started typing while the engine's copy was being read.
        if (draftState.text.isEmpty()) setDraft(saved)
        typingFrom.value = draftState.text.toString()
        if (saved.isNotBlank()) app.omnichat.Drafts.set(context, roomId, saved)
        scheduledHere = runCatching { repo.scheduled(roomId) }.getOrDefault(emptyList())
        app.omnichat.OmniApp.instance.changes.filter { it.kind == "scheduled" }.collect {
            scheduledHere = runCatching { repo.scheduled(roomId) }.getOrDefault(scheduledHere)
        }
    }
    // Kept on the phone a moment after typing stops (not on every key: each write also
    // redraws the inbox's draft lines). Leaving the chat writes it at once (below).
    LaunchedEffect(roomId, draft) {
        delay(600)
        app.omnichat.Drafts.set(context, roomId, draft)
    }
    val latestDraft = androidx.compose.runtime.rememberUpdatedState(draft)
    androidx.compose.runtime.DisposableEffect(roomId) {
        onDispose {
            val text = latestDraft.value
            app.omnichat.Drafts.set(context, roomId, text)
            app.omnichat.OmniApp.instance.scope.launch { runCatching { repo.setDraft(roomId, text) } }
        }
    }
    var replyTo by remember { mutableStateOf<Message?>(null) }
    var editing by remember { mutableStateOf<Message?>(null) }
    var menuFor by remember { mutableStateOf<Message?>(null) }
    var moreFor by remember { mutableStateOf<Message?>(null) }
    var reactingFor by remember { mutableStateOf<Message?>(null) }
    var deleting by remember { mutableStateOf<Message?>(null) }
    var forwarding by remember { mutableStateOf<Message?>(null) }
    var infoOf by remember { mutableStateOf<Message?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val listState = rememberLazyListState()
    // What this chat offers (room_info's caps): anything the engine doesn't do there is hidden.
    var caps by remember { mutableStateOf(shown?.caps) }
    // The network's own (new chats).
    var netCaps by remember { mutableStateOf<app.omnichat.Caps?>(null) }
    var canSendText by remember { mutableStateOf<Boolean?>(ChatMemory.canSend[roomId] ?: true) }
    var canShareToSnapchat by remember { mutableStateOf(false) }
    if (snapchat) {
        LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
            canShareToSnapchat = snapchatTextShare("").resolveActivity(context.packageManager) != null
        }
    }
    LaunchedEffect(roomId, network) {
        runCatching { repo.canSendText(roomId, network) }.onSuccess { canSendText = it; ChatMemory.canSend[roomId] = it }
    }
    var attachMenu by remember { mutableStateOf(false) }
    var quickPicker by remember { mutableStateOf(false) }
    // Discord: its voice channels and stickers (dialogs), its bots' commands (DiscordExtras.kt).
    var dcVoice by remember { mutableStateOf(false) }
    var dcStickers by remember { mutableStateOf(false) }
    val dcCommands = remember(roomId) { DiscordCommands() }
    var pollDialog by remember { mutableStateOf(false) }
    var eventDialog by remember { mutableStateOf(false) }
    var inviteDialog by remember { mutableStateOf(false) }
    // Instagram pinned messages (event IDs, newest pin first).
    var pinned by remember { mutableStateOf(shown?.pinned.orEmpty()) }
    // Instagram story opened from a story reply or share: (account, story item, preview image).
    var storyRef by remember { mutableStateOf<Triple<String, String, String>?>(null) }
    // Members' photos (sender pictures in groups) and the contact's photo for a DM header.
    var memberAvatars by remember { mutableStateOf(shown?.memberAvatars.orEmpty()) }
    var members by remember { mutableStateOf(shown?.members.orEmpty()) }
    var roomNetwork by remember { mutableStateOf(shown?.roomNetwork.orEmpty()) }
    var dmAvatar by remember { mutableStateOf(shown?.dmAvatar.orEmpty()) }
    androidx.compose.runtime.SideEffect {
        if (room != null) ChatMemory.put(roomId, ChatMemory.Shown(room, messages, limit, members, memberAvatars, roomNetwork, dmAvatar, caps, pinned))
    }
    // A group member tapped (photo or name), and a photo opened full screen.
    var senderSheet by remember { mutableStateOf<Pair<String, String>?>(null) }
    var photo by remember { mutableStateOf<String?>(null) }
    // Asking before a group call: true for video, false for voice.
    var groupCall by remember { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(roomId) {
        suspend fun loadInfo() {
            runCatching { repo.roomInfo(roomId) }.getOrNull()?.let { info ->
                members = info.members
                roomNetwork = info.network
                caps = info.caps
                info.caps.sendText?.let { if (it != canSendText) { canSendText = it; ChatMemory.canSend[roomId] = it } }
                memberAvatars = info.members.associate { it.userId to it.avatar }
                dmAvatar = info.other?.avatar.orEmpty()
            }
        }
        loadInfo()
        // Members' pictures arrive after the chat opens (asked one at a time): show them as they come.
        app.omnichat.OmniApp.instance.chatChanges
            .filter { it.kind == "profile" }
            .batched()
            .collect { loadInfo(); kotlinx.coroutines.delay(1500) }
    }
    val recorder = remember { VoiceRecorder(context) }
    var recording by remember { mutableStateOf(false) }
    var recordedMs by remember { mutableStateOf(0L) }
    LaunchedEffect(room?.network) { room?.network?.let { n -> netCaps = runCatching { repo.capabilities(n) }.getOrNull() } }
    var liveLevels by remember { mutableStateOf(emptyList<Float>()) }
    LaunchedEffect(recording) {
        liveLevels = emptyList()
        while (recording) {
            recorder.sample()
            recordedMs = recorder.elapsedMs()
            liveLevels = recorder.recent(40)
            delay(100)
        }
    }
    // A locked recording stopped to be listened to before it is sent.
    var voicePreview by remember { mutableStateOf<Triple<java.io.File, Int, List<Int>>?>(null) }
    var recordStopping by remember { mutableStateOf(false) }
    androidx.compose.runtime.DisposableEffect(Unit) { onDispose { recorder.cancel(); voicePreview?.first?.delete() } }
    var recordLocked by remember { mutableStateOf(false) }
    var recordSlide by remember { mutableStateOf(0f) }
    var holdHint by remember { mutableStateOf(false) }
    var emojiPanel by remember { mutableStateOf(false) }
    val fieldFocus = remember { androidx.compose.ui.focus.FocusRequester() }
    val keyboard = androidx.compose.ui.platform.LocalSoftwareKeyboardController.current
    // Choosing to reply to (or edit) a message opens the keyboard on the field, as the networks'
    // own apps do. A short wait lets the reply bar appear first, so the field is laid out.
    LaunchedEffect(replyTo?.id, editing?.id) {
        if (replyTo == null && editing == null) return@LaunchedEffect
        kotlinx.coroutines.delay(120)
        runCatching { fieldFocus.requestFocus() }
        keyboard?.show()
    }
    // The keyboard opening closes the emoji panel; the panel takes the keyboard's last height.
    val density = androidx.compose.ui.platform.LocalDensity.current
    val imeBottom = androidx.compose.foundation.layout.WindowInsets.ime.getBottom(density)
    val navBottom = androidx.compose.foundation.layout.WindowInsets.navigationBars.getBottom(density)
    var panelHeight by remember { mutableStateOf(300.dp) }
    LaunchedEffect(imeBottom) {
        if (imeBottom > navBottom) {
            emojiPanel = false
            with(density) { (imeBottom - navBottom).toDp() }.takeIf { it > 200.dp }?.let { panelHeight = it }
        }
    }
    androidx.activity.compose.BackHandler(enabled = emojiPanel) { emojiPanel = false }
    fun startRecording(aac: Boolean): Boolean =
        if (recordStopping || voicePreview != null) false else runCatching { recorder.start(aac) }.onSuccess { recording = true; recordLocked = false }
            .onFailure { error = tr("Can't record: %1\$s", it.shown) }.isSuccess
    fun sendVoice(result: Triple<java.io.File, Int, List<Int>>) {
        haptics.confirm()
        scope.launch {
            runCatching { repo.sendVoice(roomId, result.first.absolutePath, result.second, result.third) }
                .onFailure { error = it.shown }
        }
    }
    /** Ends the recording: dropped, sent, or kept to be listened to first ([preview]). */
    fun finishRecording(send: Boolean, preview: Boolean = false) {
        if (!recording) return
        recording = false; recordLocked = false; recordSlide = 0f
        if (!send) { recorder.cancel(); return }
        recordStopping = true
        scope.launch {
            // Stopping waits for the last quarter second and the file's end: off the main thread.
            val result = withContext(kotlinx.coroutines.Dispatchers.IO) { recorder.stop() }
            recordStopping = false
            when {
                result == null -> holdHint = true
                preview -> voicePreview = result
                else -> sendVoice(result)
            }
        }
    }
    @Composable
    fun VoiceBar() {
        val p = voicePreview
        if (p != null) VoicePreviewBar(
            p.first, p.second, p.third,
            discard = { voicePreview = null; p.first.delete() },
            send = { voicePreview = null; sendVoice(p) },
        ) else LockedRecordingBar(
            recordedMs, liveLevels,
            cancel = { finishRecording(false) },
            preview = { finishRecording(true, preview = true) },
            send = { finishRecording(true) },
        )
    }
    val askMic = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        // Allowed: the next hold records (a hold can't resume after the system dialog).
        if (granted) holdHint = true else error = tr("Allow the microphone to record voice messages.")
    }

    // Until the list is first moved by hand, the chat stays on its newest message: what loads
    // after it opened (newer messages, the composer, pictures) never shows as a jump.
    var touched by remember(roomId) { mutableStateOf(false) }
    LaunchedEffect(listState) {
        listState.interactionSource.interactions.first { it is androidx.compose.foundation.interaction.DragInteraction.Start }
        touched = true
    }
    var unreadJump by remember(roomId) { mutableStateOf(false) }
    // Messages slide into place only when one arrives or leaves in a chat already in place. What
    // settles while it opens (newer messages, a picture's size, "Seen") must not be seen moving.
    var settled by remember(roomId) { mutableStateOf(false) }
    var listMoves by remember(roomId) { mutableStateOf(0) }
    LaunchedEffect(roomId) { delay(1200); settled = true }
    LaunchedEffect(listMoves) { if (listMoves > 0) { delay(700); listMoves = 0 } }
    // The other person's "typing…" bubble is not an item of the list: it lies under the newest
    // message and the list makes room for it with a growing margin, so the messages glide up
    // (an item put in at the bottom needs a scroll to stay in view, and any scroll the code
    // asks for drops the list's moves: everything jumped by the bubble's height at once).
    fun showTyping(text: String?) { typing = text }
    // clearTyping: a message from the person came in, so their bubble gives way to it in the
    // same frame (not gone first and the message a moment later: two jumps).
    suspend fun reload(clearTyping: Boolean = false) {
        val loaded = runCatching { repo.timeline(roomId, 0, limit) }.getOrDefault(messages)
        if (clearTyping) showTyping(null)
        if (settled && (loaded.lastOrNull()?.id != messages.lastOrNull()?.id || loaded.size < messages.size)) listMoves++
        // At the bottom, the list's first item is the anchor under the newest message (see the
        // list): a new message goes in above it and the list stays where it is, so nothing needs
        // a scroll (a scroll the code asks for drops the list's moves: everything jumped at once).
        // Only a chat not touched yet and not at the bottom is brought down to the new message.
        if (loaded.lastOrNull()?.id != messages.lastOrNull()?.id) {
            val bottom = listState.firstVisibleItemIndex == 0
            if (!unreadJump && !bottom && !touched) listState.requestScrollToItem(0)
        }
        // The list is keyed by ID: a message twice in an answer must not crash it.
        messages = loaded.distinctBy { it.id }
    }
    // Where the unread messages started when the chat opened: shown from there, under a
    // "New messages" line, as Discord does (not at the bottom).
    var unreadFrom by remember(roomId) { mutableStateOf("") }
    var jumping by remember(roomId) { mutableStateOf(false) }
    // A chat that opens on its first unread message is shown once the list is there.
    var placed by remember(roomId) { mutableStateOf(snapchat || InboxMemory.unreadOf(roomId) < 3) }
    LaunchedEffect(roomId) { delay(350); placed = true }

    androidx.compose.runtime.DisposableEffect(roomId) {
        if (network == "discord") DiscordNav.lastRoom.value = roomId
        Notifier.openRoom = roomId
        Preloader.opened(context, roomId)
        onDispose { if (Notifier.openRoom == roomId) Notifier.openRoom = null }
    }
    // Opening the chat reads it, as on the networks; a request only here (its sender isn't told).
    // With read receipts hidden (ghost mode), nothing: it stays unread, here too, as if not opened.
    suspend fun readOnOpen() {
        runCatching {
            when {
                room?.request == true -> repo.markReadHere(roomId)
                Prefs.readReceipts(context) || room?.network == "discord" -> repo.markRead(roomId)
                else -> Unit
            }
        }
    }
    // Opened from a search: that message on screen (a few pages back at most).
    val jumpTo = ChatJump.pending.collectAsState().value[roomId]
    LaunchedEffect(jumpTo, placed) {
        if (jumpTo == null || !placed) return@LaunchedEffect
        ChatJump.take(roomId)
        kotlinx.coroutines.withTimeoutOrNull(5_000) { androidx.compose.runtime.snapshotFlow { messages.isNotEmpty() }.first { it } }
        jumping = true
        while (messages.none { it.id == jumpTo } && limit < 1000 && messages.size >= limit) { limit += 150; reload() }
        val i = messages.asReversed().indexOfFirst { it.id == jumpTo }
        if (i >= 0) listState.scrollToItem(i + 1)
        jumping = false
    }
    val navSeek = app.omnichat.LocalNavSeek.current
    LaunchedEffect(roomId) {
        room = runCatching { repo.room(roomId) }.getOrNull()
        val first = room?.firstUnread.orEmpty()
        if (!snapchat && room?.network != "snapchat" && first.isNotEmpty()) { unreadFrom = first; jumping = true; unreadJump = true }
        reload()
        if (!snapchat && room?.network != "snapchat" && first.isNotEmpty()) {
            // Older than what is loaded: load more, a few pages at most.
            while (messages.none { it.id == first } && limit < 400 && messages.size >= limit) { limit += 100; reload() }
            val i = messages.asReversed().indexOfFirst { it.id == first } + 1
            // Only worth it with more unread than the bottom of the screen shows.
            if (i >= 4) {
                listState.scrollToItem(i)
                // In the reversed list the item sits at the bottom: bring it near the top.
                val info = listState.layoutInfo
                val size = info.visibleItemsInfo.firstOrNull { it.index == i }?.size ?: 0
                val up = (info.viewportEndOffset - info.viewportStartOffset) - size - 48
                if (up > 0) listState.scrollBy(-up.toFloat())
            }
            jumping = false
        }
        placed = true
        if (room?.network == "instagram" || room?.network == "whatsapp") launch { pinned = runCatching { repo.igPinned(roomId) }.getOrDefault(emptyList()) }
        // Pulled in by a swipe and not let go yet: only read once it is really open.
        navSeek?.let { seek -> androidx.compose.runtime.snapshotFlow { seek.peeking }.first { it != app.omnichat.Screen.Chat(roomId) } }
        Notifier.clear(context, roomId)
        // A request stays unanswered until accepted: reading it must not tell the sender.
        readOnOpen()
        if (room?.isDm == true) launch { presence = presenceText(repo.presence(roomId)) }
        OmniApp.instance.chatChanges
            .filter { it.roomId == roomId }
            .batched()
            .collect { batch ->
                batch.lastOrNull { it.kind == "presence" }?.let { presence = presenceText(it.data) }
                batch.lastOrNull { it.kind == "typing" && !it.data.contains(MY_MXID) }?.let { change ->
                    val d = runCatching { JSONObject(change.data) }.getOrNull()
                    val timeout = d?.optLong("timeout_ms") ?: 0L
                    showTyping(if (timeout <= 0L) null else {
                        val who = d?.optString("user_id").orEmpty()
                        val name = messages.lastOrNull { it.sender == who }?.senderName
                        val verb = if (d?.optString("type") == "recording_media") tr("recording audio…") else tr("typing…")
                        if (room?.isDm == false && !name.isNullOrEmpty()) tr("%1\$s is %2\$s", name, verb) else verb
                    })
                    typingUntil = System.currentTimeMillis() + timeout
                }
                if (batch.any { it.kind == "room" }) room = runCatching { repo.room(roomId) }.getOrDefault(room)
                if (batch.any { it.kind != "typing" && it.kind != "room" && it.kind != "presence" && it.kind != "activity" }) {
                    reload(clearTyping = batch.any { it.kind == "event" })
                    if (batch.any { it.kind == "event" }) {
                        // Only read when the chat is in front of the user: left open behind another
                        // app or a locked screen, new messages stay unread and notify (read on return).
                        if (Notifier.mainShown) {
                            Notifier.clear(context, roomId)
                            // A request stays unanswered until accepted: reading it must not tell the sender.
                            readOnOpen()
                        }
                    }
                }
            }
    }
    // Older messages load by themselves when scrolling up to the oldest one shown. With fewer
    // than asked for, the engine fetches the page before them from the network and
    // the list grows when they arrive.
    LaunchedEffect(listState) {
        androidx.compose.runtime.snapshotFlow {
            if (messages.isEmpty()) false
            else (listState.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0) >= messages.size - 3
        }
            .distinctUntilChanged()
            .collect { atTop ->
                if (!atTop) return@collect
                if (messages.size >= limit) limit += 50
                reload()
            }
    }
    // Follow the newest message: always after sending, and for incoming ones when already at the
    // bottom. Keyed on the newest id, not the count: the list is capped, so its size stops changing.
    val newest = messages.lastOrNull()
    LaunchedEffect(newest?.id) {
        if (newest == null || listState.firstVisibleItemIndex == 0) return@LaunchedEffect
        if (touched && (newest.mine || (!jumping && listState.firstVisibleItemIndex <= 2))) listState.animateScrollToItem(0)
        else if (newest.mine && newest.status == "pending") listState.animateScrollToItem(0)
    }
    // "typing…" goes away on its own when the network's timeout runs out without a stop.
    LaunchedEffect(typingUntil) {
        val wait = typingUntil - System.currentTimeMillis()
        if (typing != null && wait > 0) {
            delay(wait + 500)
            if (System.currentTimeMillis() >= typingUntil) showTyping(null)
        }
    }
    // Tell the networks this chat is on screen (WhatsApp sends typing and online status only
    // then), every 5 s while the app is visible, and stop when leaving the chat.
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    // Back in front with the chat open: what came meanwhile is read now.
    LaunchedEffect(roomId) {
        var first = true
        lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.RESUMED) {
            if (first) { first = false; return@repeatOnLifecycle }
            Notifier.clear(context, roomId)
            readOnOpen()
        }
    }
    LaunchedEffect(roomId) {
        lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.STARTED) {
            try {
                while (true) {
                    runCatching { repo.setViewing(roomId) }
                    delay(5000)
                }
            } finally {
                OmniApp.instance.scope.launch { runCatching { repo.setViewing("") } }
            }
        }
    }
    // "Typing…" only when the person really types: not for a draft put back when the chat opens,
    // and at most once every 8 seconds, as the networks' own apps do (Discord shows it for 10 s;
    // one signal per letter got the account rate-limited and told people "typing" for nothing).
    val typingSentAt = remember(roomId) { mutableStateOf(0L) }
    LaunchedEffect(draft) {
        if (typingFrom.value == null || draft.isEmpty() || draft == typingFrom.value) return@LaunchedEffect
        val now = System.currentTimeMillis()
        if (now - typingSentAt.value >= 8000 && Prefs.typingIndicator(context)) {
            typingSentAt.value = now
            runCatching { repo.setTyping(roomId, true) }
        }
        delay(4000)
        // "Stopped typing" only after a "typing" really went out.
        if (typingSentAt.value != 0L) {
            typingSentAt.value = 0L
            if (!snapchat) runCatching { repo.setTyping(roomId, false) }
        }
    }

    var snapDraftFile by remember { mutableStateOf<java.io.File?>(null) }
    // Sends started here go on when the chat is left (the screen's scope would cancel them:
    // the rest of several picked files was silently dropped).
    val sendScope = remember { kotlinx.coroutines.CoroutineScope(app.omnichat.OmniApp.instance.scope.coroutineContext + kotlinx.coroutines.Dispatchers.Main) }
    var snapCaptureMenu by remember { mutableStateOf(false) }
    val pickSnap = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) scope.launch {
            runCatching { copyToCache(context, uri) }
                .onSuccess { snapDraftFile = it }
                .onFailure { error = it.shown }
        }
    }
    val pickViewOnce = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) sendScope.launch {
            try {
                repo.sendViewOnce(roomId, copyToCache(context, uri).absolutePath)
            } catch (e: Exception) {
                error = e.shown
            }
        }
    }
    var photoFile by remember { mutableStateOf<java.io.File?>(null) }
    val takePhoto = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { ok ->
        val f = photoFile
        if (ok && f != null && f.length() > 0) {
            if (snapchat) {
                snapDraftFile = f
            } else sendScope.launch {
                try { repo.sendFile(roomId, f.absolutePath) } catch (e: Exception) { error = e.shown }
            }
        }
    }
    fun launchCamera() {
        val dir = java.io.File(context.cacheDir, "camera").apply { mkdirs() }
        val f = java.io.File(dir, "photo-${System.currentTimeMillis()}.jpg")
        photoFile = f
        takePhoto.launch(androidx.core.content.FileProvider.getUriForFile(context, context.packageName + ".files", f))
    }
    val askCamera = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) launchCamera() else error = tr("Allow the camera to take photos.")
    }
    // Telegram: a live location for the time chosen, its position following the phone's.
    var liveDialog by remember { mutableStateOf(false) }
    fun shareLive(minutes: Int) = scope.launch {
        val here = currentLocation(context)
        if (here == null) { error = tr("Your position is not available (is location on?)."); return@launch }
        try {
            val ev = repo.sendLiveLocation(roomId, here.latitude, here.longitude, minutes)
            LiveShare.start(context.applicationContext, repo, roomId, ev, System.currentTimeMillis() + minutes * 60_000L)
        } catch (e: Exception) { error = e.shown }
    }
    fun shareLocation() = scope.launch {
        val here = currentLocation(context)
        if (here == null) { error = tr("Your position is not available (is location on?)."); return@launch }
        try { repo.sendLocation(roomId, here.latitude, here.longitude) } catch (e: Exception) { error = e.shown }
    }
    // A contact of the phone, sent as a card (WhatsApp).
    val pickContact = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { res ->
        val uri = res.data?.data ?: return@rememberLauncherForActivityResult
        val (name, number) = pickedContact(context, uri) ?: return@rememberLauncherForActivityResult
        sendScope.launch { try { repo.sendContact(roomId, name, listOf(number)) } catch (e: Exception) { error = e.shown } }
    }
    val askLocation = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { granted ->
        if (granted.values.any { it }) shareLocation() else error = tr("Allow location to share where you are.")
    }
    // Several at once, sent in the order they were picked.
    val pickFile = rememberLauncherForActivityResult(PickFiles()) { uris ->
        // Snapchat: one photo or video goes as a Snap (its timer chosen), as the app does with
        // the camera roll; "Send in chat" stays offered in the same window.
        val single = uris.singleOrNull()
        val mime = single?.let { context.contentResolver.getType(it) }.orEmpty()
        if (snapchat && single != null && (mime.startsWith("image/") || mime.startsWith("video/"))) {
            scope.launch {
                runCatching { copyToCache(context, single) }
                    .onSuccess { snapDraftFile = it }
                    .onFailure { error = it.shown }
            }
            return@rememberLauncherForActivityResult
        }
        if (uris.isNotEmpty()) sendScope.launch {
            for (uri in uris.take(30)) try {
                val file = copyToCache(context, uri)
                repo.sendFile(roomId, file.absolutePath)
            } catch (e: Exception) {
                error = e.shown
            }
        }
    }

    /** Sends a sticker seen before (its address here), in the form the chat's network takes. */
    fun sendSticker(uri: String) {
        haptics.confirm()
        scope.launch {
            runCatching {
                val path = repo.mediaPath(uri) ?: throw IllegalStateException(tr("Can't read this sticker."))
                repo.sendSticker(roomId, StickerOut.ready(context, path, network).absolutePath)
            }.onFailure { error = it.shown }
        }
    }

    fun keepStickerPack(msg: Message) {
        scope.launch {
            Banner.show(tr("Getting the sticker pack…"))
            runCatching { repo.importStickerPack(roomId, msg.id) }
                .onSuccess { Banner.done(tr("Sticker pack added to your stickers")) }
                .onFailure { error = it.shown }
        }
    }

    fun reactTo(msg: Message, emoji: String) = scope.launch {
        haptics.tick()
        val mine = msg.reactions.firstOrNull { it.key == emoji && it.mine }
        runCatching {
            if (network == "discord") {
                // Discord toggles one emoji at a time without disturbing the user's other reactions.
                repo.react(roomId, msg.id, emoji)
            } else if (mine != null) {
                repo.redact(roomId, mine.myEvent)
            } else {
                repo.react(roomId, msg.id, emoji)
            }
        }.onFailure { error = it.shown }
    }
    fun messageActions(msg: Message): List<MsgAction> {
        val ig = skin.list == ListStyle.INSTAGRAM
        val out = mutableListOf<MsgAction>()
        val live = !msg.redacted
        if (caps?.reply == true && canSendText == true) out += MsgAction(tr("Reply"), Icons.AutoMirrored.Filled.Reply, waBar = true) { replyTo = msg; editing = null }
        val stickerPack = msg.content.has("com.omnichat.sticker_pack")
        if (caps?.edit == true && msg.mine && live && msg.msgType == "m.text" && !stickerPack) out += MsgAction(tr("Edit"), Icons.Outlined.Edit) { editing = msg; replyTo = null; setDraft(msg.body); typingFrom.value = msg.body }
        // A sticker pack sent on WhatsApp: kept whole for the sticker tray.
        if (live && stickerPack) out += MsgAction(tr("Add the sticker pack"), Icons.Outlined.Add) { keepStickerPack(msg) }
        // A photo's, video's or file's caption, where the network lets it be changed.
        if (msg.mine && live && caps?.editCaption == true && captionEditable(msg)) out += MsgAction(tr("Edit caption"), Icons.Outlined.Edit) {
            val cap = captionOf(msg); editing = msg; replyTo = null; setDraft(cap); typingFrom.value = cap
        }
        if (live && msg.mine && caps?.msgInfo == true) out += MsgAction(tr("Info"), Icons.Outlined.Info) { infoOf = msg }
        // View once is never forwarded, whatever the network.
        if (live && !msg.isPoll() && msg.viewOnce() == null) out += MsgAction(tr("Forward"), if (ig) Icons.AutoMirrored.Outlined.Send else Icons.AutoMirrored.Filled.Forward, waBar = true) { forwarding = msg }
        if (live && msg.body.isNotEmpty() && msg.msgType in setOf("m.text", "m.notice", "m.emote")) out += MsgAction(tr("Copy"), Icons.Outlined.ContentCopy) {
            context.getSystemService(android.content.ClipboardManager::class.java)?.setPrimaryClip(android.content.ClipData.newPlainText("message", msg.body))
        }
        val voiceNote = msg.content.has("org.matrix.msc3245.voice") || msg.content.has("org.matrix.msc1767.audio")
        if (live && voiceNote && msg.mediaUrl.isNotEmpty() && msg.viewOnce() == null && app.omnichat.Transcriber.known(context, msg.id).isNullOrEmpty()) {
            out += MsgAction(tr("Transcribe"), Icons.Outlined.Notes) { LiveTranscripts.of(msg.id)?.request(context) }
        }
        // Snapchat keeps a message in the chat for whoever saves it (both people see it saved);
        // a Snap not watched yet (or one we sent), a notice or a message still sending can't be.
        val snapMeta = msg.content.optJSONObject("com.omnichat.snap")
        val snapSavable = snapchat && live && msg.status !in setOf("pending", "failed") && !msg.isSnapNotice() &&
            snapMeta?.optString("kind") != "encrypted" && msg.viewOnce().let { it == null || (!msg.mine && snapMeta?.optBoolean("opened") == true) }
        if (snapSavable) {
            val isSaved = snapMeta?.optBoolean("saved_me") == true
            out += MsgAction(
                if (isSaved) tr("Unsave from chat") else tr("Save in chat"),
                if (isSaved) Icons.Filled.BookmarkRemove else Icons.Outlined.BookmarkBorder,
            ) {
                scope.launch {
                    runCatching { repo.snapSaveMessage(roomId, msg.id, !isSaved) }
                        .onSuccess { reload() }
                        .onFailure { error = it.shown }
                }
            }
        }
        if (msg.mine && LiveShare.active(msg.id)) {
            out += MsgAction(tr("Stop sharing"), Icons.Outlined.LocationOff) { LiveShare.stop(context.applicationContext, repo, msg.id) }
        }
        if ((room?.network == "instagram" || room?.network == "whatsapp") && caps?.pin == true && live) {
            val isPinned = msg.id in pinned
            out += MsgAction(if (isPinned) tr("Unpin") else tr("Pin"), Icons.Outlined.PushPin) {
                scope.launch {
                    runCatching { repo.igPinMessage(roomId, msg.id, !isPinned) }
                        .onSuccess { pinned = if (isPinned) pinned - msg.id else listOf(msg.id) + pinned }
                        .onFailure { error = it.shown }
                }
            }
        }
        if (live) out += MsgAction(if (msg.starred) tr("Unstar") else tr("Star"), if (msg.starred) Icons.Filled.Star else Icons.Outlined.StarOutline, waBar = true) {
            scope.launch { runCatching { repo.setStarred(roomId, msg.id, !msg.starred) }.onSuccess { reload() } }
        }
        if (live) out += MsgAction(tr("Remind me"), Icons.Outlined.Alarm) {
            if (!Upsell.has(Upsell.Perk.REMINDERS)) { Upsell.ask(Upsell.Perk.REMINDERS); return@MsgAction }
            remindAbout = msg
        }
        if (live && msg.viewOnce() == null && msg.msgType in setOf("m.image", "m.video", "m.audio", "m.file")) out += MsgAction(tr("Save to phone"), Icons.Outlined.Download) {
            if (!Upsell.has(Upsell.Perk.SAVE_MEDIA)) { Upsell.ask(Upsell.Perk.SAVE_MEDIA); return@MsgAction }
            scope.launch {
                runCatching { repo.saveMessageMedia(context, msg) }
                    .onSuccess { Banner.done(tr("Saved to your phone")) }
                    .onFailure { error = it.shown }
            }
        }
        if (ig || snapchat || sms) {
            // Instagram names them apart: "Unsend" for yours, "Delete for you" for any.
            if (ig && msg.mine && live && caps?.unsend == true) out += MsgAction(tr("Unsend"), Icons.AutoMirrored.Outlined.Undo, danger = true) {
                scope.launch { runCatching { repo.redact(roomId, msg.id) }.onFailure { error = it.shown } }
            }
            out += MsgAction(tr("Delete for you"), Icons.Outlined.Delete, danger = true) {
                scope.launch { runCatching { repo.hideMessage(roomId, msg.id) }.onSuccess { reload() } }
            }
        } else out += MsgAction(tr("Delete"), Icons.Outlined.Delete, danger = skin.id != "whatsapp", waBar = true) { deleting = msg }
        return out
    }

    // Discord: swipe left-to-right across the chat body to slide back to the channel/server list;
    // Snapchat: swipe right-to-left. Strict directional pointerInput ignores the outer 28.dp
    // screen edges so it never fights Android's system PredictiveBackHandler or swipe-to-reply.
    val isDiscordChat = skin.chat == ChatStyle.DISCORD
    var backDrag by remember { androidx.compose.runtime.mutableFloatStateOf(0f) }
    var backSettle by remember { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    val screenWidthPx = with(density) { androidx.compose.ui.platform.LocalConfiguration.current.screenWidthDp.dp.toPx().coerceAtLeast(1f) }
    val edgeMarginPx = with(density) { 28.dp.toPx() }
    val backSeek = app.omnichat.LocalNavSeek.current
    val backUpdated = androidx.compose.runtime.rememberUpdatedState(back)
    val backSeekUpdated = androidx.compose.runtime.rememberUpdatedState(backSeek)
    var backPulling by remember { mutableStateOf(false) }
    // Discord leaves a chat pulled to the right; Snapchat, whose chat comes in from the left,
    // one pulled to the left (a message pulled to the right is answered there).
    val backSign = if (snapchat) -1f else 1f
    val discordBackModifier = if ((isDiscordChat || snapchat) && menuFor == null) {
        Modifier
            // With the app's navigation the list slides in under the chat as it follows the
            // finger; without it (previews) the chat alone moves.
            .graphicsLayer { translationX = if (backSeek == null) backSign * backDrag else 0f }
            .pointerInput(isDiscordChat, snapchat, screenWidthPx, edgeMarginPx) {
                val velocityTracker = VelocityTracker()
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    val startX = down.position.x
                    if (startX < edgeMarginPx || startX > size.width - edgeMarginPx) return@awaitEachGesture
                    velocityTracker.resetTracking()
                    velocityTracker.addPosition(down.uptimeMillis, down.position)
                    var started = false
                    val start = awaitHorizontalTouchSlopOrCancellation(down.id) { change, over ->
                        val matchesDir = if (snapchat) over < 0f else over > 0f
                        if (matchesDir) {
                            change.consume()
                            started = true
                            backSettle?.cancel()
                            backDrag = (backSign * over).coerceAtLeast(0f)
                            velocityTracker.addPosition(change.uptimeMillis, change.position)
                            val seek = backSeekUpdated.value
                            if (seek != null && backDrag > 0f) {
                                backPulling = true
                                app.omnichat.SnapPop.toRight = !snapchat
                                seek.drag(app.omnichat.Screen.Inbox, backDrag / screenWidthPx)
                            }
                        }
                    } ?: return@awaitEachGesture
                    if (!started) return@awaitEachGesture
                    val completed = horizontalDrag(start.id) { change ->
                        val dx = change.positionChange().x
                        change.consume()
                        velocityTracker.addPosition(change.uptimeMillis, change.position)
                        backDrag = (backDrag + backSign * dx).coerceAtLeast(0f)
                        val seek = backSeekUpdated.value
                        if (seek != null) {
                            if (backDrag > 0f) backPulling = true
                            if (backPulling) {
                                app.omnichat.SnapPop.toRight = !snapchat
                                seek.drag(app.omnichat.Screen.Inbox, backDrag / screenWidthPx)
                            }
                        }
                    }
                    val vx = velocityTracker.calculateVelocity().x
                    val leave = completed && (backDrag > screenWidthPx * 0.24f || backSign * vx > 850f)
                    val seek = backSeekUpdated.value
                    if (seek != null) {
                        if (backPulling) seek.release(app.omnichat.Screen.Inbox, leave)
                        backPulling = false
                        backDrag = 0f
                    } else if (leave) {
                        backSettle?.cancel()
                        backSettle = scope.launch {
                            androidx.compose.animation.core.animate(
                                backDrag, screenWidthPx,
                                animationSpec = androidx.compose.animation.core.tween(160, easing = androidx.compose.animation.core.FastOutSlowInEasing),
                            ) { v, _ -> backDrag = v }
                            backUpdated.value()
                        }
                    } else {
                        backSettle?.cancel()
                        backSettle = scope.launch {
                            androidx.compose.animation.core.animate(
                                backDrag, 0f,
                                animationSpec = androidx.compose.animation.core.spring(dampingRatio = 0.85f, stiffness = 550f),
                            ) { v, _ -> backDrag = v }
                        }
                    }
                }
            }
    } else Modifier

    if (dcVoice) DiscordVoiceSheet(repo, roomId, skin) { dcVoice = false }
    if (network == "discord") DiscordModalHost(repo, roomId, skin)
    if (dcStickers) DiscordStickerSheet(repo, roomId, skin, close = { dcStickers = false }, failed = { error = it })
    groupCall?.let { video ->
        val others = members.count { !it.me }
        ConfirmSheet(
            title = if (video) tr("Video call the group?") else tr("Call the group?"),
            message = if (others > 0) tr("It will ring for %1\$s people.", others) else tr("It will ring for everyone in the group."),
            confirm = tr("Call"),
            onConfirm = { app.omnichat.CallActivity.dial(context, roomId, video = video, network = network, name = room?.name.orEmpty()) },
            onDismiss = { groupCall = null },
            destructive = false,
        )
    }
    Scaffold(
        modifier = discordBackModifier,
        containerColor = skin.wallpaper,
        topBar = {
            val selected = menuFor
            Column {
            if (selected != null && skin.id == "whatsapp") TopAppBar(
                expandedHeight = 56.dp,
                colors = androidx.compose.material3.TopAppBarDefaults.topAppBarColors(containerColor = skin.surface),
                navigationIcon = { IconButton(onClick = { menuFor = null }) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back")) } },
                title = { Text("1") },
                actions = {
                    messageActions(selected).filter { it.waBar }.sortedBy { listOf(Icons.AutoMirrored.Filled.Reply, Icons.Filled.Star, Icons.Outlined.StarOutline, Icons.Outlined.Delete, Icons.AutoMirrored.Filled.Forward).indexOf(it.icon) }.forEach { a ->
                        IconButton(onClick = { menuFor = null; a.run() }) { Icon(a.icon, contentDescription = a.label) }
                    }
                    Box {
                        IconButton(onClick = { moreFor = selected }) { Icon(Icons.Default.MoreVert, contentDescription = tr("More")) }
                        if (moreFor == selected) androidx.compose.material3.DropdownMenu(expanded = true, onDismissRequest = { moreFor = null }) {
                            messageActions(selected).filter { !it.waBar }.forEach { a ->
                                androidx.compose.material3.DropdownMenuItem(text = { Text(a.label) }, onClick = { moreFor = null; menuFor = null; a.run() })
                            }
                        }
                    }
                },
            ) else TopAppBar(
                expandedHeight = if (skin.id.isEmpty()) 64.dp else 56.dp,
                colors = androidx.compose.material3.TopAppBarDefaults.topAppBarColors(
                    containerColor = if (skin.id.isEmpty()) AppleColors.glassFill(skin.dark) else skin.surface,
                ),
                navigationIcon = {
                    if (skin.id.isEmpty()) LiquidGlassCircleButton(back, Modifier.padding(start = 6.dp), size = 44.dp) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBackIos, tr("Back"), Modifier.size(19.dp), tint = skin.text)
                    } else IconButton(onClick = back) {
                        Icon(
                            if (snapchat) Icons.AutoMirrored.Filled.ArrowBackIos else Icons.AutoMirrored.Filled.ArrowBack,
                            contentDescription = tr("Back"),
                            tint = skin.text,
                        )
                    }
                },
                title = {
                    val r = room
                    val isDcServerChan = r != null && r.network == "discord" && r.server.isNotEmpty()
                    val customAlias = remember(roomId, app.omnichat.Prefs.uiVersion.collectAsState().value) {
                        app.omnichat.Prefs.customChatName(context, roomId)
                    }
                    val groupMembersLine = remember(members, r?.isDm) {
                        if (r?.isDm == false && r.network != "discord" && members.isNotEmpty()) {
                            members.filter { !it.me }.mapNotNull { it.name.ifEmpty { null } }.take(6).joinToString(", ")
                        } else ""
                    }
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.clickable(onClick = openInfo)) {
                        if (isDcServerChan) {
                            when (r.channelType) {
                                5 -> Icon(Icons.Outlined.Campaign, contentDescription = null, tint = skin.textDim, modifier = Modifier.size(22.dp))
                                11, 12 -> Icon(Icons.Outlined.Forum, contentDescription = null, tint = skin.textDim, modifier = Modifier.size(22.dp))
                                else -> Icon(Icons.Default.Tag, contentDescription = null, tint = skin.textDim, modifier = Modifier.size(22.dp))
                            }
                        } else if (r != null) {
                            Avatar(repo, customAlias.ifEmpty { r.name }, r.avatar.ifEmpty { dmAvatar }, if (skin.chat == ChatStyle.SNAPCHAT || skin.chat == ChatStyle.DISCORD) "" else r.network, if (skin.id.isEmpty()) 40.dp else 36.dp)
                        }
                        Column(Modifier.padding(start = 10.dp)) {
                            Text(
                                customAlias.ifEmpty {
                                    if (isDcServerChan) r.channel.ifEmpty { r.name.substringBefore(" · ").removePrefix("#") } else (r?.name ?: "")
                                },
                                style = if (skin.id.isEmpty()) MaterialTheme.typography.titleMedium.copy(fontSize = 17.sp, letterSpacing = (-0.3).sp) else androidx.compose.material3.LocalTextStyle.current,
                                fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis,
                            )
                            val sub = when {
                                typing != null -> typing!!
                                isDcServerChan -> r.server
                                r?.isDm == true && presence != null -> presence!!
                                groupMembersLine.isNotEmpty() -> groupMembersLine
                                // Snapchat shows the name alone when in Snapchat skin.
                                skin.chat == ChatStyle.SNAPCHAT -> ""
                                else -> Networks.name(r?.network ?: "")
                            }
                            if (sub.isNotEmpty()) Text(
                                sub,
                                style = MaterialTheme.typography.labelMedium,
                                color = if (typing != null || presence?.contains("online", true) == true || presence?.contains("en ligne", true) == true) AppleColors.iosGreen(skin.dark) else skin.textDim,
                                maxLines = 1, overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                },
                actions = {
                    val r = room
                    // Only where the engine carries the call (the chat's caps).
                    val callable = r != null && caps?.call == true && r.network in app.omnichat.callNetworks
                    val videoOk = r != null && caps?.videoCall == true && r.network in app.omnichat.videoNetworks
                    val actionTint = if (skin.id.isEmpty()) skin.accent else skin.text
                    // A group call rings everyone in the group: asked first, as on WhatsApp.
                    fun call(video: Boolean) {
                        if (r!!.isDm) app.omnichat.CallActivity.dial(context, roomId, video = video, network = r.network, name = r.name)
                        else groupCall = video
                    }
                    @Composable
                    fun VideoBtn() = IconButton(onClick = { call(video = true) }) {
                        Icon(Icons.Outlined.Videocam, contentDescription = tr("Video call"), tint = actionTint)
                    }
                    @Composable
                    fun VoiceBtn() = IconButton(onClick = { call(video = false) }) {
                        Icon(Icons.Outlined.Call, contentDescription = tr("Voice call"), tint = actionTint)
                    }
                    if (skin.id.isEmpty() && (videoOk || callable)) {
                        LiquidGlassCapsule(Modifier.padding(end = 6.dp)) {
                            Row {
                                if (videoOk) VideoBtn()
                                if (callable) VoiceBtn()
                            }
                        }
                    } else if (skin.list == ListStyle.INSTAGRAM) { if (callable) VoiceBtn(); if (videoOk) VideoBtn() }
                    else { if (videoOk) VideoBtn(); if (callable) VoiceBtn() }
                    // A Discord server's channel: its voice channels (who is in, joining one).
                    if (r != null && r.network == "discord" && !r.isDm) IconButton(onClick = { dcVoice = true }) {
                        Icon(Icons.Outlined.Headset, contentDescription = tr("Voice channels"), tint = actionTint)
                    }
                },
            )
            if (skin.id in setOf("whatsapp", "snapchat", "discord")) {
                Box(Modifier.fillMaxWidth().height(0.5.dp).background(AppleColors.separator(skin.dark)))
            }
            }
        },
    ) { pad ->
        val unifiedVer by app.omnichat.UnifiedContacts.version.collectAsState()
        var siblings by remember(roomId) { mutableStateOf(ChatMemory.siblings[roomId].orEmpty()) }
        LaunchedEffect(roomId, room?.name, unifiedVer) {
            val cur = room ?: return@LaunchedEffect
            val allRooms = runCatching { repo.rooms() }.getOrDefault(emptyList())
            siblings = app.omnichat.UnifiedContacts.siblingsFor(context, cur, allRooms)
            ChatMemory.siblings[roomId] = siblings
        }
        // Under the messages and the field, down to the edge of the screen.
        Box(Modifier.padding(top = pad.calculateTopPadding()).fillMaxSize()) { ChatBackgroundLayer(repo, roomId) }
        Column(Modifier.padding(pad).fillMaxSize().imePadding()) {
            if (siblings.isNotEmpty()) {
                Row(
                    Modifier.fillMaxWidth().background(skin.surface)
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 12.dp, vertical = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(tr("Also on:"), style = MaterialTheme.typography.labelSmall, color = skin.textDim)
                    siblings.forEach { sib ->
                        Row(
                            Modifier.clip(RoundedCornerShape(50))
                                .background(skin.surfaceHigh)
                                .clickable { openRoom(sib.id) }
                                .padding(horizontal = 10.dp, vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            NetworkIcon(sib.network, 16.dp)
                            Spacer(Modifier.width(6.dp))
                            Text(Networks.name(sib.network), style = MaterialTheme.typography.labelMedium, color = skin.text)
                            if (sib.unread > 0) {
                                Spacer(Modifier.width(4.dp))
                                Box(Modifier.size(7.dp).clip(CircleShape).background(skin.badge))
                            }
                        }
                    }
                }
            }
            val pinnedMsgs = pinned.mapNotNull { id -> messages.firstOrNull { it.id == id } }
            if (pinnedMsgs.isNotEmpty()) PinnedBar(
                pinnedMsgs,
                open = { m -> val i = messages.asReversed().indexOfFirst { it.id == m.id }; if (i >= 0) scope.launch { listState.animateScrollToItem(i + 1) } },
                unpin = { m ->
                    scope.launch {
                        runCatching { repo.igPinMessage(roomId, m.id, false) }.onSuccess { pinned = pinned - m.id }.onFailure { error = it.shown }
                    }
                },
            )
            Box(Modifier.weight(1f).fillMaxWidth()) {
            val latestOutgoingId = remember(messages) { messages.lastOrNull { it.mine && !it.redacted && !it.isSnapNotice() }?.id }
            // Always on once the chat has settled: the list follows every message only while
            // they animate, so turned on at the change itself it had no earlier place to move from.
            // When a message comes in, the older ones move up by its height with this spring, and
            // the new one rises from just under them with the very same spring (see `enter` below):
            // the whole list moves as one block and nothing overlaps on the way. No fade-in.
            val moving = settled
            fun androidx.compose.foundation.lazy.LazyItemScope.motion() =
                if (moving) Modifier.animateItem(
                    fadeInSpec = null,
                    placementSpec = androidx.compose.animation.core.spring<androidx.compose.ui.unit.IntOffset>(dampingRatio = LIST_DAMPING, stiffness = LIST_STIFFNESS),
                    fadeOutSpec = androidx.compose.animation.core.tween(160),
                ) else Modifier.animateItem(fadeInSpec = null, placementSpec = null, fadeOutSpec = null)
            LazyColumn(
                Modifier.fillMaxSize().graphicsLayer { alpha = if (placed) 1f else 0f },
                state = listState,
                reverseLayout = true,
            ) {
                // Snapchat drops a Snap from the chat once it is watched (unless saved): only
                // the ones still to open or to replay show.
                val newestFirst = (if (snapchat) messages.filterNot { snapGoneFromChat(it) } else messages).asReversed()
                // The anchor: always the list's first item, under the newest message. At the bottom
                // the list holds on to it, so a new message goes in above it in place and the others
                // glide up (held on to the newest message instead, the list kept it in view and put
                // the new one out of sight until a scroll). One pixel high at least: an empty item
                // is never the one the list holds on to. The other person typing grows it with a
                // bubble of moving dots, and the messages glide up over it the same way.
                item(key = "bottom") {
                    Box(Modifier.fillMaxWidth().heightIn(min = 1.dp)) {
                        androidx.compose.animation.AnimatedVisibility(
                            visible = typing != null,
                            enter = androidx.compose.animation.expandVertically(androidx.compose.animation.core.tween(220), expandFrom = Alignment.Top) +
                                androidx.compose.animation.fadeIn(androidx.compose.animation.core.tween(220, delayMillis = 60)),
                            exit = androidx.compose.animation.fadeOut(androidx.compose.animation.core.tween(120)) +
                                androidx.compose.animation.shrinkVertically(androidx.compose.animation.core.tween(200), shrinkTowards = Alignment.Top),
                        ) {
                            Row(Modifier.padding(start = if (skin.list == ListStyle.INSTAGRAM) 44.dp else 10.dp, top = 4.dp, bottom = 2.dp)) {
                                if (skin.id == "whatsapp") TypingBubble(skin.theirs, Color(0xFF959394), whatsapp = true)
                                else TypingBubble(skin.theirs, skin.onTheirs.copy(alpha = 0.7f))
                            }
                        }
                    }
                }
                items(newestFirst.size, key = { newestFirst[it].id }) { i ->
                    val msg = newestFirst[i]
                    val group = room?.isDm == false
                    val older = newestFirst.getOrNull(i + 1)
                    val newer = newestFirst.getOrNull(i - 1)
                    // A run: messages of one sender close in time, drawn as one block of bubbles.
                    val first = !sameRun(older, msg)
                    val last = !sameRun(newer, msg)
                    val ig = skin.list == ListStyle.INSTAGRAM
                    // One column: in a reversed list, an item's own children would be reversed too.
                    // Snapchat: no gap inside a sender's run, so its bar reads as one line.
                    // A message that has just arrived or been sent starts one own height lower, right
                    // under the previous one, and rises with the list's spring: it stays glued to
                    // the messages above it. Messages already there when the chat opened don't move.
                    val enter = remember(msg.id) {
                        androidx.compose.animation.core.Animatable(if (settled && moving && System.currentTimeMillis() - msg.ts < 4000) 0f else 1f)
                    }
                    LaunchedEffect(msg.id) {
                        if (enter.value < 1f) enter.animateTo(1f, androidx.compose.animation.core.spring(dampingRatio = LIST_DAMPING, stiffness = LIST_STIFFNESS))
                    }
                    Column(motion().graphicsLayer {
                        val p = enter.value
                        if (p < 1f) translationY = (1f - p) * size.height
                    }.padding(top = if (first && !snapchat) (if (isDiscordChat) 10.dp else 6.dp) else 0.dp)) {
                        if (ig) {
                            // Instagram: the time centred above a block after a pause, no time in bubbles.
                            if (older == null || msg.ts - older.ts > 60 * 60_000L || !sameDay(older.ts, msg.ts)) {
                                Text(
                                    igTimeLabel(msg.ts), style = MaterialTheme.typography.labelMedium, color = skin.textDim,
                                    textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                                    modifier = Modifier.fillMaxWidth().padding(vertical = 12.dp),
                                )
                            }
                        } else if ((older == null || !sameDay(older.ts, msg.ts)) && snapchat) {
                            SnapDayHeader(dayLabel(msg.ts))
                        } else if ((older == null || !sameDay(older.ts, msg.ts)) && isDiscordChat) {
                            Row(
                                Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Box(Modifier.weight(1f).height(1.dp).background(skin.surfaceHigh))
                                Text(
                                    dayLabel(msg.ts),
                                    style = MaterialTheme.typography.labelSmall,
                                    fontWeight = FontWeight.SemiBold,
                                    color = skin.textDim,
                                    modifier = Modifier.padding(horizontal = 10.dp),
                                )
                                Box(Modifier.weight(1f).height(1.dp).background(skin.surfaceHigh))
                            }
                        } else if (older == null || !sameDay(older.ts, msg.ts)) {
                            Box(Modifier.fillMaxWidth().padding(vertical = 8.dp), contentAlignment = Alignment.Center) {
                                Text(
                                    dayLabel(msg.ts), style = MaterialTheme.typography.labelMedium, color = skin.textDim,
                                    modifier = if (skin.id.isEmpty()) Modifier.clip(CircleShape).background(AppleColors.glassFill(skin.dark))
                                        .border(0.5.dp, AppleColors.glassBorder(skin.dark), CircleShape).padding(horizontal = 13.dp, vertical = 5.dp)
                                    else Modifier.clip(RoundedCornerShape(8.dp)).background(skin.surfaceHigh).padding(horizontal = 10.dp, vertical = 3.dp),
                                )
                            }
                        }
                        if (!msg.mine && unreadFrom.isNotEmpty() && msg.id == unreadFrom && messages.lastOrNull()?.mine != true) NewMessagesLine()
                        // Instagram shows the other person's photo by their messages even in a 1:1 chat,
                        // at the bottom of each block; the others only in groups, at its top.
                        // A pin or unpin: a centred line, as WhatsApp shows "X pinned a message".
                        // WhatsApp's "kept" (a message kept in a disappearing chat) is drawn the same way.
                        // A group's system line (someone added, a call, a new name): a centred
                        // sentence naming who did it, as the network's app writes it.
                        val sysNotice = msg.systemNotice
                        if (sysNotice != null) {
                            Box(Modifier.fillMaxWidth().padding(vertical = 6.dp), contentAlignment = Alignment.Center) {
                                Text(
                                    app.omnichat.noticeSentence(sysNotice, msg.mine, msg.senderName),
                                    style = MaterialTheme.typography.labelMedium, color = skin.textDim,
                                    textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                                    modifier = Modifier.padding(horizontal = 24.dp).clip(RoundedCornerShape(8.dp)).background(skin.surfaceHigh)
                                        .padding(horizontal = 10.dp, vertical = 4.dp),
                                )
                            }
                            return@Column
                        }
                        val pinLine = msg.msgType == "m.notice" && msg.body in setOf("Pinned a message", "Unpinned a message", "Kept a message", "Unkept a message")
                        if (pinLine) {
                            val who = if (msg.mine) tr("You") else msg.senderName
                            val pinnedIt = msg.body.startsWith("Pinned")
                            val keep = msg.body.endsWith("ept a message")
                            Box(Modifier.fillMaxWidth().padding(vertical = 6.dp), contentAlignment = Alignment.Center) {
                                Row(
                                    Modifier.clip(RoundedCornerShape(8.dp)).background(skin.surfaceHigh)
                                        .clickable {
                                            val i = newestFirst.indexOfFirst { it.id == msg.replyTo }
                                            if (i >= 0) scope.launch { listState.animateScrollToItem(i + 1) }
                                        }
                                        .padding(horizontal = 10.dp, vertical = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Icon(Icons.Outlined.PushPin, contentDescription = null, tint = skin.textDim, modifier = Modifier.size(14.dp))
                                    Text(
                                        when {
                                            keep && msg.mine -> if (msg.body.startsWith("Kept")) tr("You kept a message") else tr("You unkept a message")
                                            keep -> if (msg.body.startsWith("Kept")) tr("%1\$s kept a message", who) else tr("%1\$s unkept a message", who)
                                            msg.mine && pinnedIt -> tr("You pinned a message")
                                            msg.mine -> tr("You unpinned a message")
                                            pinnedIt -> tr("%1\$s pinned a message", who)
                                            else -> tr("%1\$s unpinned a message", who)
                                        },
                                        style = MaterialTheme.typography.labelMedium, color = skin.textDim, modifier = Modifier.padding(start = 4.dp),
                                    )
                                }
                            }
                            return@Column
                        }
                        if (msg.isSnapNotice() && skin.chat != ChatStyle.SNAPCHAT) {
                            SnapNoticeLine(msg)
                            return@Column
                        }
                        if (skin.chat == ChatStyle.SNAPCHAT) {
                            // "ME" or the friend's name again after a change of sender, a new day or an hour's pause.
                            val label = older == null || older.sender != msg.sender || !sameDay(older.ts, msg.ts) || msg.ts - older.ts > 60 * 60_000L
                            // Snapchat answers a message pulled to the right, as in its own chat.
                            SwipeToReply(enabled = caps?.reply == true && canSendText == true && !msg.redacted && menuFor == null, onReply = { replyTo = msg; editing = null }) {
                                SnapMessage(
                                    repo, msg, label, roomId = roomId, all = messages,
                                    onOpenImage = { photo = it },
                                    onReact = { key -> reactTo(msg, key) },
                                    onReplySnap = if (canSendText == true) ({ snapCaptureMenu = true }) else null,
                                    onSavedChanged = { scope.launch { reload() } },
                                ) { menuFor = msg }
                            }
                            return@Column
                        }
                        if (isDiscordChat) {
                            // As in Discord: a message pulled to the left is answered; pulled to the
                            // right, the whole chat slides back to the channels (discordBackModifier).
                            val canReply = caps?.reply == true && canSendText == true && !msg.redacted &&
                                msg.status != "pending" && msg.status != "failed" && menuFor == null
                            val reply: () -> Unit = { replyTo = msg; editing = null }
                            SwipeLeftToReply(enabled = canReply, onReply = reply) {
                                DiscordMessageRow(
                                    onReply = if (canReply) reply else null, latestOutgoing = msg.id == latestOutgoingId,
                                    repo = repo, msg = msg, all = messages, roomId = roomId,
                                    senderAvatar = memberAvatars[msg.sender].orEmpty().ifEmpty { if (msg.mine) "" else dmAvatar },
                                    first = first || msg.replyTo.isNotEmpty(),
                                    onLongPress = { menuFor = msg },
                                    onOpenSender = if (!msg.mine) ({ senderSheet = msg.sender to msg.senderName }) else null,
                                    onOpenImage = { photo = it },
                                    onReact = { key -> reactTo(msg, key) },
                                )
                            }
                            return@Column
                        }
                        val showPhoto = !msg.mine && (group || ig)
                        val picked = skin.id == "whatsapp" && menuFor?.id == msg.id
                        if (picked && caps?.react == true) WhatsAppReactions(reactionsFor("whatsapp"), msg, mine = msg.mine, react = { e -> menuFor = null; reactTo(msg, e) }) {
                            menuFor = null; reactingFor = msg
                        }
                        Box(if (picked) Modifier.background(skin.accent.copy(alpha = 0.18f)) else Modifier) {
                        // Telegram answers a message pulled to the left; WhatsApp, Instagram and
                        // Signal one pulled to the right.
                        val swipeReply: @Composable (@Composable () -> Unit) -> Unit = { bubble ->
                            if (skin.id == "telegram") SwipeLeftToReply(enabled = caps?.reply == true && canSendText == true && !msg.redacted && menuFor == null, onReply = { replyTo = msg; editing = null }, content = bubble)
                            else SwipeToReply(enabled = caps?.reply == true && canSendText == true && !msg.redacted && menuFor == null, onReply = { replyTo = msg; editing = null }, content = bubble)
                        }
                        swipeReply {
                            MessageBubble(
                                repo, msg, messages, isGroup = group, onLongPress = { menuFor = msg }, roomId = roomId,
                                senderAvatar = if (showPhoto) memberAvatars[msg.sender].orEmpty().ifEmpty { if (group) "" else dmAvatar } else null,
                                showAvatar = if (ig) last else first,
                                first = first, last = last,
                                onOpenStory = { user, item, image -> storyRef = Triple(user, item, image) },
                                onOpenSender = if (group && !msg.mine) ({ senderSheet = msg.sender to msg.senderName }) else null,
                                onOpenImage = { photo = it },
                            ) { key -> reactTo(msg, key) }
                        }
                        }
                        if (skin.id.isEmpty() && msg.mine && !msg.redacted && msg.id == latestOutgoingId) {
                            val (statusLabel, statusColor) = when {
                                msg.status == "pending" -> tr("Sending…") to skin.textDim
                                msg.status == "failed" -> tr("Failed to send") to AppleColors.iosRed(skin.dark)
                                network == "discord" -> tr("Sent") to skin.textDim
                                msg.read -> tr("Seen") to skin.textDim
                                else -> tr("Delivered") to skin.textDim
                            }
                            Row(
                                Modifier.fillMaxWidth().padding(end = 14.dp, top = 2.dp, bottom = 2.dp),
                                horizontalArrangement = Arrangement.End,
                            ) {
                                Text(
                                    statusLabel,
                                    style = MaterialTheme.typography.labelSmall,
                                    fontWeight = FontWeight.Medium,
                                    color = statusColor,
                                )
                            }
                        }
                    }
                }
                item {
                    if (messages.size >= limit) {
                        TextButton(onClick = { limit += 50; scope.launch { reload() } }, modifier = Modifier.fillMaxWidth()) {
                            Text(tr("Load older messages"))
                        }
                    } else if (room?.historyStart == true && room?.isDm == true && messages.isNotEmpty()) {
                        // The very first message is shown: say so above it, as Discord does, rather
                        // than leaving a short chat under an empty space that looks unloaded.
                        val r = room!!
                        Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 24.dp, bottom = 20.dp)) {
                            Avatar(repo, r.name, r.avatar.ifEmpty { dmAvatar }, "", 80.dp)
                            Text(r.name, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.padding(top = 10.dp))
                            Text(
                                tr("This is the beginning of your direct message history with %1\$s.", r.name),
                                style = MaterialTheme.typography.bodyMedium, color = skin.textDim, modifier = Modifier.padding(top = 4.dp),
                            )
                        }
                    }
                }
            }
            }
            if (room?.request == true) Column(
                Modifier.fillMaxWidth().background(skin.surface).padding(horizontal = 16.dp, vertical = 10.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Text(
                    tr("Message request. %1\$s won't know you've seen it until you accept or reply.", room?.name.orEmpty()),
                    style = MaterialTheme.typography.bodySmall, color = skin.textDim,
                    textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                )
                Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    AccentOutlinedButton(onClick = {
                        scope.launch { runCatching { repo.deleteChat(roomId, false) }.onSuccess { back() }.onFailure { error = it.shown } }
                    }) { Text(tr("Delete"), color = MaterialTheme.colorScheme.error) }
                    // Signal: a request can be blocked too (blocked, then gone from the list).
                    if (room?.network == "signal") AccentOutlinedButton(onClick = {
                        scope.launch { runCatching { repo.setBlocked(roomId, true); repo.deleteChat(roomId, false) }.onSuccess { back() }.onFailure { error = it.shown } }
                    }) { Text(tr("Block"), color = MaterialTheme.colorScheme.error) }
                    androidx.compose.material3.Button(onClick = {
                        scope.launch { runCatching { repo.acceptRequest(roomId) }.onSuccess { room = repo.room(roomId) }.onFailure { error = it.shown } }
                    }) { Text(tr("Accept")) }
                }
            }
            if (scheduledHere.isNotEmpty()) {
                Row(
                    Modifier.fillMaxWidth().clickable { showScheduled = true }.padding(horizontal = 16.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Default.Schedule, contentDescription = null, tint = skin.accent, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                    Text(
                        if (scheduledHere.size == 1) tr("1 message scheduled · ") + whenText(scheduledHere[0].sendAt)
                        else tr("%1\$s messages scheduled", scheduledHere.size),
                        color = skin.accent, style = MaterialTheme.typography.labelLarge,
                    )
                }
            }
            val shareSnapchatDraft = snapchat && canSendText == false && canShareToSnapchat
            if (canSendText != true && !shareSnapchatDraft) {
                if (canSendText == false) {
                    Text(tr("This conversation is read-only."), style = MaterialTheme.typography.bodyMedium,
                        color = skin.textDim, modifier = Modifier.fillMaxWidth().padding(16.dp))
                }
                return@Column
            }
            val quoting = replyTo ?: editing
            val ig = skin.list == ListStyle.INSTAGRAM
            val net = room?.network.orEmpty()
            fun sendNow() {
                val text = draft.trim()
                if (text.isEmpty()) return
                haptics.confirm()
                val reply = replyTo
                val edit = editing
                val picks = mentionPicks.filterValues { text.contains("@$it") }
                // Discord: "/name …" runs a bot's command when one has that name.
                val command = if (network == "discord" && edit == null && reply == null) dcCommands.typed(text) else null
                setDraft(""); replyTo = null; editing = null; mentionPicks = emptyMap(); unreadFrom = ""
                // The app's scope: leaving the chat right after tapping send (its scope ends) must
                // not drop the message before it reaches the engine.
                app.omnichat.OmniApp.instance.scope.launch(kotlinx.coroutines.Dispatchers.Main) {
                    try {
                        if (command != null) repo.discordRunCommand(roomId, command.first.id, command.second)
                        else if (edit != null) repo.edit(roomId, edit.id, text)
                        else if (picks.isNotEmpty()) repo.sendTextMentions(roomId, text, reply?.id ?: "", picks)
                        else repo.sendText(roomId, text, reply?.id ?: "")
                        if (!snapchat) repo.setTyping(roomId, false)
                        repo.setDraft(roomId, "")
                    } catch (e: Exception) {
                        // A failed edit has nothing in the chat to retry from: its text goes back
                        // in the box, still editing (unless something new was typed meanwhile).
                        if (edit != null && command == null && draftState.text.isBlank()) {
                            setDraft(text); editing = edit; replyTo = null
                            app.omnichat.Drafts.set(context, roomId, text)
                        }
                        if (e !is kotlinx.coroutines.CancellationException) error = e.shown
                    }
                }
            }
            fun camera() {
                if (androidx.core.content.ContextCompat.checkSelfPermission(context, android.Manifest.permission.CAMERA) == android.content.pm.PackageManager.PERMISSION_GRANTED) launchCamera()
                else askCamera.launch(android.Manifest.permission.CAMERA)
            }
            // Voice notes as in the apps: hold the microphone, let go to send; slide left to
            // cancel, slide up to keep recording hands-free.
            val rec = RecordControls(
                canRecord = {
                    val ok = androidx.core.content.ContextCompat.checkSelfPermission(context, android.Manifest.permission.RECORD_AUDIO) ==
                        android.content.pm.PackageManager.PERMISSION_GRANTED
                    if (!ok) askMic.launch(android.Manifest.permission.RECORD_AUDIO)
                    ok
                },
                start = { startRecording(aac = net in setOf("instagram", "messenger", "facebook", "snapchat", "signal", "linkedin")) },
                finish = { send -> finishRecording(send) },
                lock = { recordLocked = true },
                slide = { recordSlide = it },
                tooShort = { holdHint = true },
            )
            @Composable
            fun Mic(round: Boolean) { if (caps?.sendVoice == true) HoldToRecord(rec, allowLock = !ig) { pressed ->
                if (round) Box(
                    Modifier.size(if (pressed) 60.dp else 48.dp).clip(CircleShape).background(skin.accent),
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Default.Mic, contentDescription = tr("Hold to record, release to send"), tint = skin.onAccent) }
                else Box(
                    Modifier.size(44.dp).clip(CircleShape).background(if (pressed) skin.accent else Color.Transparent),
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Default.Mic, contentDescription = tr("Hold to record, release to send"), tint = if (pressed) skin.onAccent else skin.text) }
            } }
            if (quickPicker) QuickReplyPicker({ t ->
                quickPicker = false
                val said = app.omnichat.personalise(t, app.omnichat.Prefs.customChatName(context, roomId).ifEmpty { room?.name.orEmpty() })
                setDraft(if (draft.isBlank()) said else draft.trimEnd() + "\n" + said)
            }) { quickPicker = false }
            if (attachMenu) {
                val options = buildList {
                    if (caps?.sendFile == true) add(AttachOption(tr("Photo, video or file"), Icons.Outlined.Image, skin.accent) {
                        attachMenu = false; pickFile.launch(ANY_FILE)
                    }) else if (caps?.sendMedia == true) add(AttachOption(tr("Photo or video"), Icons.Outlined.Image, skin.accent) {
                        attachMenu = false; pickFile.launch(PHOTO_OR_VIDEO)
                    })
                    if (caps?.sendMedia == true) add(AttachOption(tr("Take a photo"), Icons.Outlined.PhotoCamera, AppleColors.iosOrange(skin.dark)) {
                        attachMenu = false; camera()
                    })
                    if (caps?.location == true) {
                        add(AttachOption(tr("Location"), Icons.Outlined.LocationOn, AppleColors.iosGreen(skin.dark)) {
                            attachMenu = false
                            val perms = arrayOf(android.Manifest.permission.ACCESS_FINE_LOCATION, android.Manifest.permission.ACCESS_COARSE_LOCATION)
                            if (perms.any { androidx.core.content.ContextCompat.checkSelfPermission(context, it) == android.content.pm.PackageManager.PERMISSION_GRANTED }) shareLocation()
                            else askLocation.launch(perms)
                        })
                    }
                    if (caps?.location == true && net == "telegram") {
                        add(AttachOption(tr("Live location"), Icons.Outlined.MyLocation, AppleColors.iosGreen(skin.dark)) {
                            attachMenu = false
                            val perms = arrayOf(android.Manifest.permission.ACCESS_FINE_LOCATION, android.Manifest.permission.ACCESS_COARSE_LOCATION)
                            if (perms.any { androidx.core.content.ContextCompat.checkSelfPermission(context, it) == android.content.pm.PackageManager.PERMISSION_GRANTED }) liveDialog = true
                            else askLocation.launch(perms)
                        })
                    }
                    if (caps?.contact == true) {
                        add(AttachOption(tr("Contact"), Icons.Outlined.Person, AppleColors.iosBlue(skin.dark)) {
                            attachMenu = false
                            runCatching { pickContact.launch(android.content.Intent(android.content.Intent.ACTION_PICK, android.provider.ContactsContract.CommonDataKinds.Phone.CONTENT_URI)) }
                        })
                    }
                    if (caps?.viewOnce == true) {
                        add(AttachOption(tr("View once photo or video"), Icons.Outlined.VisibilityOff, AppleColors.iosPurple(skin.dark)) {
                            attachMenu = false
                            pickViewOnce.launch(androidx.activity.result.PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                        })
                    }
                    if (net == "discord" && caps?.sendSticker == true) {
                        add(AttachOption(tr("Discord stickers"), androidx.compose.material.icons.Icons.Outlined.EmojiEmotions, AppleColors.iosPurple(skin.dark)) {
                            attachMenu = false; dcStickers = true
                        })
                    }
                    add(AttachOption(tr("Quick reply"), Icons.Filled.Bolt, AppleColors.iosYellow(skin.dark)) {
                        attachMenu = false
                        Upsell.gate(Upsell.Perk.QUICK_REPLIES) { quickPicker = true }
                    })
                    // Only where the chat takes them (Telegram: groups and channels; Messenger: chats
                    // that aren't end-to-end encrypted; Signal: one-to-one chats; Discord; Instagram
                    // groups once its calls are known). The dialog offers what the network allows.
                    if (caps?.polls == true && caps?.poll?.create != false) {
                        add(AttachOption(tr("Create a poll"), Icons.Outlined.Poll, AppleColors.iosIndigo(skin.dark)) {
                            attachMenu = false; pollDialog = true
                        })
                    }
                    // WhatsApp: an event, and an invite to one of the user's groups.
                    if (caps?.events == true) {
                        add(AttachOption(tr("Event"), Icons.Outlined.Event, AppleColors.iosRed(skin.dark)) {
                            attachMenu = false; eventDialog = true
                        })
                    }
                    if (caps?.groupInvite == true) {
                        add(AttachOption(tr("Invite to a group"), Icons.Outlined.GroupAdd, AppleColors.iosGreen(skin.dark)) {
                            attachMenu = false; inviteDialog = true
                        })
                    }
                }
                ModalBottomSheet(
                    onDismissRequest = { attachMenu = false },
                    sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
                    containerColor = AppleColors.groupedBg(skin.dark),
                ) {
                    Column(
                        Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 20.dp, vertical = 4.dp),
                    ) {
                        Text(
                            tr("Attach"),
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.SemiBold,
                            color = skin.text,
                            modifier = Modifier.padding(start = 4.dp, bottom = 12.dp),
                        )
                        IosGroupedCard(dark = skin.dark) {
                            options.forEachIndexed { idx, opt ->
                                Row(
                                    Modifier.fillMaxWidth()
                                        .clickable(onClick = opt.onClick)
                                        .padding(horizontal = 16.dp, vertical = 13.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    IosIconSquircle(opt.icon, opt.color, size = 32.dp)
                                    Spacer(Modifier.width(14.dp))
                                    Text(
                                        opt.label,
                                        style = MaterialTheme.typography.bodyLarge,
                                        color = skin.text,
                                        modifier = Modifier.weight(1f),
                                    )
                                }
                                if (idx < options.lastIndex) IosInsetDivider(startIndent = 62.dp, dark = skin.dark)
                            }
                        }
                        Spacer(Modifier.height(10.dp))
                        IosGroupedCard(dark = skin.dark) {
                            Box(
                                Modifier.fillMaxWidth()
                                    .clickable { attachMenu = false }
                                    .padding(vertical = 14.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(tr("Cancel"), color = skin.accent, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold)
                            }
                        }
                        Spacer(Modifier.height(14.dp))
                    }
                }
            }
            @Composable
            fun AttachButton(icon: androidx.compose.ui.graphics.vector.ImageVector, tint: Color = skin.textDim) =
                IconButton(onClick = { attachMenu = true }) { Icon(icon, contentDescription = tr("Attach"), tint = tint) }
            @Composable
            fun EmojiButton() = IconButton(onClick = {
                // As in WhatsApp: the emoji panel takes the keyboard's place, and back.
                if (emojiPanel) { emojiPanel = false; fieldFocus.requestFocus(); keyboard?.show() }
                else { keyboard?.hide(); emojiPanel = true }
            }) {
                Icon(
                    if (emojiPanel) Icons.Outlined.Keyboard else Icons.Outlined.EmojiEmotions,
                    contentDescription = tr("Emoji"), tint = skin.textDim,
                )
            }
            @Composable
            fun Field(modifier: Modifier) = androidx.compose.material3.TextField(
                state = draftState,
                lineLimits = androidx.compose.foundation.text.input.TextFieldLineLimits.MultiLine(maxHeightInLines = 6),
                keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(
                    capitalization = androidx.compose.ui.text.input.KeyboardCapitalization.Sentences,
                ),
                // An explicit minimum replaces Material's 56 dp, too tall next to the apps' bars.
                modifier = modifier.heightIn(min = 40.dp, max = 160.dp).focusRequester(fieldFocus).contentReceiver { content ->
                    // A GIF or sticker from the keyboard: sent at once, as in the official apps
                    // (where the chat takes them).
                    if (caps?.sendSticker != true) return@contentReceiver content
                    if (!content.hasMediaType(androidx.compose.foundation.content.MediaType.Image) &&
                        !content.hasMediaType(androidx.compose.foundation.content.MediaType("video/*"))
                    ) return@contentReceiver content
                    val clip = content.clipEntry.clipData
                    val uris = (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
                    if (uris.isEmpty()) return@contentReceiver content
                    scope.launch {
                        uris.forEach { uri ->
                            runCatching {
                                val f = copyToCache(context, uri)
                                val mime = context.contentResolver.getType(uri).orEmpty()
                                if (mime == "image/gif" || mime.startsWith("video/") || f.extension.lowercase() in setOf("gif", "mp4")) {
                                    // Snapchat has no GIFs: its picture goes as a sticker.
                                    if (net == "snapchat" && !mime.startsWith("video/")) repo.sendSticker(roomId, StickerOut.ready(context, f.absolutePath, net).absolutePath)
                                    else repo.sendGif(roomId, net, f.absolutePath)
                                } else repo.sendSticker(roomId, StickerOut.ready(context, f.absolutePath, net).absolutePath)
                            }.onFailure { error = it.shown }
                        }
                    }
                    null
                },
                placeholder = {
                    val hint = when {
                        snapchat -> tr("Send a Chat")
                        isDiscordChat -> if (room?.server?.isNotEmpty() == true) {
                            val ch = room!!.channel.ifEmpty { room!!.name.substringBefore(" · ").removePrefix("#") }
                            tr("Send a message in #%1\$s", ch)
                        } else tr("Send a message…")
                        ig -> tr("Message…")
                        else -> tr("Message")
                    }
                    Text(hint, color = skin.textDim, maxLines = 1, overflow = TextOverflow.Ellipsis)
                },
                // The text starts right after the emoji or camera button, as in the apps.
                contentPadding = androidx.compose.foundation.layout.PaddingValues(start = if (ig || isDiscordChat) 12.dp else 0.dp, end = 6.dp, top = 9.dp, bottom = 9.dp),
                colors = androidx.compose.material3.TextFieldDefaults.colors(
                    focusedContainerColor = Color.Transparent, unfocusedContainerColor = Color.Transparent,
                    focusedIndicatorColor = Color.Transparent, unfocusedIndicatorColor = Color.Transparent,
                    cursorColor = skin.accent,
                ),
            )
            if (snapchat) {
                snapDraftFile?.let { f ->
                    SnapSendDialog(
                        file = f,
                        onDismiss = { snapDraftFile = null },
                        onSendSnap = { secs ->
                            snapDraftFile = null
                            scope.launch {
                                runCatching { repo.sendSnap(roomId, f.absolutePath, secs) }
                                    .onFailure { error = it.shown }
                            }
                        },
                        onSendInChat = {
                            snapDraftFile = null
                            scope.launch {
                                runCatching { repo.sendFile(roomId, f.absolutePath) }
                                    .onFailure { error = it.shown }
                            }
                        },
                    )
                }
                if (snapCaptureMenu) {
                    ModalBottomSheet(
                        onDismissRequest = { snapCaptureMenu = false },
                        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
                        containerColor = AppleColors.groupedBg(skin.dark),
                    ) {
                        Column(
                            Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 20.dp, vertical = 4.dp),
                        ) {
                            Text(
                                tr("Send a Snap"),
                                style = MaterialTheme.typography.titleMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = skin.text,
                                modifier = Modifier.padding(start = 4.dp, bottom = 12.dp),
                            )
                            IosGroupedCard(dark = skin.dark) {
                                Row(
                                    Modifier.fillMaxWidth()
                                        .clickable { snapCaptureMenu = false; camera() }
                                        .padding(horizontal = 16.dp, vertical = 13.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    IosIconSquircle(Icons.Outlined.PhotoCamera, SnapRed, size = 32.dp)
                                    Spacer(Modifier.width(14.dp))
                                    Text(tr("Take a photo"), style = MaterialTheme.typography.bodyLarge, color = skin.text)
                                }
                                IosInsetDivider(startIndent = 62.dp, dark = skin.dark)
                                Row(
                                    Modifier.fillMaxWidth()
                                        .clickable {
                                            snapCaptureMenu = false
                                            pickSnap.launch(androidx.activity.result.PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo))
                                        }
                                        .padding(horizontal = 16.dp, vertical = 13.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    IosIconSquircle(Icons.Outlined.Image, SnapBlue, size = 32.dp)
                                    Spacer(Modifier.width(14.dp))
                                    Text(tr("Choose from gallery"), style = MaterialTheme.typography.bodyLarge, color = skin.text)
                                }
                            }
                            Spacer(Modifier.height(10.dp))
                            IosGroupedCard(dark = skin.dark) {
                                Box(
                                    Modifier.fillMaxWidth()
                                        .clickable { snapCaptureMenu = false }
                                        .padding(vertical = 14.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(tr("Cancel"), color = skin.accent, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold)
                                }
                            }
                            Spacer(Modifier.height(14.dp))
                        }
                    }
                }
                if ((recording && recordLocked) || voicePreview != null) {
                    VoiceBar()
                    return@Column
                }
                if (holdHint) {
                    LaunchedEffect(Unit) { delay(2500); holdHint = false }
                    Text(
                        tr("Hold to record, release to send"), color = skin.text, style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.align(Alignment.End).padding(end = 12.dp, bottom = 2.dp).clip(RoundedCornerShape(10.dp))
                            .background(skin.surfaceHigh).padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                }
                SnapComposer(
                    shareDraft = shareSnapchatDraft,
                    quoting = quoting,
                    canSend = draft.isNotBlank(),
                    recording = recording,
                    recordingContent = { RecordingIndicator(recordedMs, recordSlide, Modifier.weight(1f), liveLevels) },
                    field = { m -> Field(m) },
                    mic = { Mic(round = false) },
                    emoji = { EmojiButton() },
                    onCamera = { snapCaptureMenu = true },
                    onGallery = { pickFile.launch("image/*") },
                    closeQuote = { replyTo = null; editing = null },
                    share = {
                        try {
                            context.startActivity(snapchatTextShare(draft))
                        } catch (_: android.content.ActivityNotFoundException) {
                            canShareToSnapchat = false
                            error = tr("Snapchat is unavailable.")
                        }
                    },
                    send = { sendNow() },
                    schedule = { if (editing == null && draft.isNotBlank()) Upsell.gate(Upsell.Perk.SCHEDULED) { scheduling = true } },
                )
                if (emojiPanel && !recording) ExpressionPanel(
                    repo, Modifier.fillMaxWidth().height(panelHeight).background(skin.surface),
                    pickEmoji = { e -> draftState.edit { replace(selection.min, selection.max, e) } },
                    pickSticker = if (caps?.sendSticker == true) ({ sendSticker(it) }) else null,
                )
                return@Column
            }
            if (holdHint) {
                LaunchedEffect(Unit) { delay(2500); holdHint = false }
                Text(
                    tr("Hold to record, release to send"), color = skin.text, style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.align(Alignment.End).padding(end = 12.dp, bottom = 2.dp).clip(RoundedCornerShape(10.dp))
                        .background(skin.surfaceHigh).padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
            // Mentions in groups (and Discord's DMs): "@" and the start of a name suggest the members.
            val mention = if ((room?.isDm == false || isDiscordChat) && editing == null && !recording) mentionAt(draft, draftState.selection.min) else null
            // WhatsApp groups: "@all" mentions everyone, as in WhatsApp.
            val everyone = mention != null && net == "whatsapp" && room?.isDm == false &&
                (mentionMatches("all", mention.second) || mentionMatches(tr("Everyone"), mention.second)) && "all" !in mentionPicks.values
            val suggestions = mention?.takeUnless { (_, q) -> q.endsWith(' ') && q.trimEnd() in mentionPicks.values }?.let { (_, q) ->
                members.filter { !it.me && it.membership == "join" && it.name.isNotBlank() && mentionMatches(it.name, q) }.distinctBy { it.userId }.take(6)
            }.orEmpty()
            if (mention != null && (suggestions.isNotEmpty() || everyone)) Column(
                Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 2.dp).clip(RoundedCornerShape(14.dp)).background(skin.surfaceHigh),
            ) {
                if (everyone) Row(
                    Modifier.fillMaxWidth().clickable {
                        val start = mention.first
                        val end = draftState.selection.min.coerceAtLeast(start)
                        draftState.edit {
                            replace(start, end, "@all ")
                            selection = androidx.compose.ui.text.TextRange(start + 5)
                        }
                        mentionPicks = mentionPicks + ("@all" to "all")
                    }.padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("@all", color = skin.text, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold)
                    Text("  " + tr("Mention everyone"), color = skin.textDim, style = MaterialTheme.typography.bodyMedium, maxLines = 1)
                }
                suggestions.forEach { m ->
                    Text(
                        m.name, color = skin.text, style = MaterialTheme.typography.bodyLarge, maxLines = 1,
                        modifier = Modifier.fillMaxWidth().clickable {
                            val start = mention.first
                            val end = draftState.selection.min.coerceAtLeast(start)
                            val inserted = "@${m.name} "
                            draftState.edit {
                                replace(start, end, inserted)
                                selection = androidx.compose.ui.text.TextRange(start + inserted.length)
                            }
                            mentionPicks = mentionPicks + (m.userId to m.name)
                        }.padding(horizontal = 16.dp, vertical = 10.dp),
                    )
                }
            }
            // Quick replies: "/" and the start of a shortcut.
            val quick = if (editing == null && !recording && draft.startsWith("/") && !isDiscordChat) app.omnichat.QuickReplies.matching(context, draft) else emptyList()
            if (quick.isNotEmpty()) Column(
                Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 2.dp).clip(RoundedCornerShape(14.dp)).background(skin.surfaceHigh),
            ) {
                quick.forEach { q ->
                    Column(Modifier.fillMaxWidth().clickable {
                        Upsell.gate(Upsell.Perk.QUICK_REPLIES) { setDraft(app.omnichat.personalise(q.text, app.omnichat.Prefs.customChatName(context, roomId).ifEmpty { room?.name.orEmpty() })) }
                    }.padding(horizontal = 16.dp, vertical = 8.dp)) {
                        Text("/" + q.shortcut, color = skin.accent, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                        Text(q.text, color = skin.text, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
            // Text selected: the formatting this network has, as markers.
            if (!sms && !recording) FormatBar(draftState, skin, network)
            if (network == "discord" && editing == null && replyTo == null && !recording) DiscordCommandBar(repo, roomId, draft, dcCommands, skin) { setDraft(it) }
            // Discord: its own composer ("+", a pill field, the send button), after the
            // mention suggestions it shares with the other apps.
            if (isDiscordChat) {
                val blankDc = draft.isBlank() && editing == null
                Column(Modifier.fillMaxWidth().background(skin.surface).padding(horizontal = 8.dp, vertical = 6.dp)) {
                    if (quoting != null && !recording) QuoteInComposer(
                        title = if (editing != null) tr("Edit message") else if (quoting.mine) tr("You") else quoting.senderName,
                        text = quoting.preview(),
                        close = { replyTo = null; if (editing != null) setDraft(""); editing = null },
                    )
                    if ((recording && recordLocked) || voicePreview != null) VoiceBar() else Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom) {
                        Box(
                            Modifier.size(42.dp).clip(CircleShape).background(skin.surfaceHigh).clickable { attachMenu = true },
                            contentAlignment = Alignment.Center,
                        ) { Icon(Icons.Default.Add, contentDescription = tr("Attach"), tint = skin.textDim) }
                        Spacer(Modifier.width(8.dp))
                        Row(
                            Modifier.weight(1f).clip(RoundedCornerShape(24.dp)).background(skin.surfaceHigh),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (recording) RecordingIndicator(recordedMs, recordSlide, Modifier.weight(1f), liveLevels)
                            else {
                                Field(Modifier.weight(1f))
                                EmojiButton()
                            }
                        }
                        Spacer(Modifier.width(8.dp))
                        if (blankDc) Mic(round = true)
                        else Box(
                            Modifier.size(42.dp).clip(CircleShape).background(skin.accent).combinedClickable(
                                onClick = { sendNow() },
                                onLongClick = { if (editing == null && draft.isNotBlank()) Upsell.gate(Upsell.Perk.SCHEDULED) { scheduling = true } },
                            ),
                            contentAlignment = Alignment.Center,
                        ) { Icon(Icons.AutoMirrored.Filled.Send, contentDescription = tr("Send (hold to send later)"), tint = Color.White, modifier = Modifier.size(20.dp)) }
                    }
                }
                if (emojiPanel && !recording) ExpressionPanel(
                    repo, Modifier.fillMaxWidth().height(panelHeight).background(skin.surface),
                    pickEmoji = { e -> draftState.edit { replace(selection.min, selection.max, e) } },
                    pickSticker = if (caps?.sendSticker == true) ({ sendSticker(it) }) else null,
                )
                return@Column
            }
            val blank = draft.isBlank() && editing == null
            if ((recording && recordLocked) || voicePreview != null) VoiceBar() else if (skin.id.isEmpty()) Row(
                Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                // Apple A · Cupertino Liquid Glass composer: detached circular "+" button + Liquid Glass pill.
                LiquidGlassCircleButton(onClick = { attachMenu = true }, size = 48.dp, dark = skin.dark) {
                    Icon(Icons.Default.Add, contentDescription = tr("Attach"), tint = skin.text, modifier = Modifier.size(24.dp))
                }
                Column(
                    Modifier.weight(1f)
                        .shadow(9.dp, RoundedCornerShape(24.dp), spotColor = Color.Black.copy(alpha = 0.18f))
                        .clip(RoundedCornerShape(24.dp))
                        .background(AppleColors.glassFill(skin.dark))
                        .background(Brush.verticalGradient(listOf(AppleColors.glassHighlight(skin.dark), Color.Transparent)))
                        .border(0.75.dp, AppleColors.glassBorder(skin.dark), RoundedCornerShape(24.dp))
                        .animateContentSize(),
                ) {
                    if (quoting != null && !recording) QuoteInComposer(
                        title = if (editing != null) tr("Edit message") else if (quoting.mine) tr("You") else quoting.senderName,
                        text = quoting.preview(),
                        close = { replyTo = null; if (editing != null) setDraft(""); editing = null },
                    )
                    Row(Modifier.heightIn(min = 48.dp).padding(start = 4.dp, end = 0.dp), verticalAlignment = Alignment.CenterVertically) {
                        if (recording) RecordingIndicator(recordedMs, recordSlide, Modifier.weight(1f), liveLevels)
                        else {
                            EmojiButton()
                            Field(Modifier.weight(1f))
                        }
                        if (blank) {
                            Mic(round = false)
                        } else if (!recording) {
                            Box(
                                Modifier.size(48.dp).clip(CircleShape).combinedClickable(
                                    onClick = { sendNow() },
                                    onLongClick = { if (editing == null && draft.isNotBlank()) Upsell.gate(Upsell.Perk.SCHEDULED) { scheduling = true } },
                                ),
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    Icons.Filled.ArrowUpward,
                                    contentDescription = tr("Send (hold to send later)"),
                                    tint = skin.onAccent,
                                    modifier = Modifier.size(36.dp).background(skin.accent, CircleShape).padding(6.dp),
                                )
                            }
                        }
                    }
                }
            } else Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp, vertical = 4.dp), verticalAlignment = Alignment.Bottom) {
                // The field and what is being answered, in one rounded card (as WhatsApp and Instagram do).
                Column(Modifier.weight(1f).clip(RoundedCornerShape(26.dp)).background(skin.surfaceHigh).animateContentSize()) {
                    if (quoting != null && !recording) QuoteInComposer(
                        title = if (editing != null) tr("Edit message") else if (quoting.mine) tr("You") else quoting.senderName,
                        text = quoting.preview(),
                        close = { replyTo = null; if (editing != null) setDraft(""); editing = null },
                    )
                    Row(Modifier.heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically) {
                        if (recording) RecordingIndicator(recordedMs, recordSlide, Modifier.weight(1f), liveLevels)
                        else {
                            if (ig && caps?.sendMedia == true) Box(
                                // Instagram: the round camera button inside the field.
                                Modifier.padding(start = 6.dp).size(40.dp).clip(CircleShape).background(skin.accent).clickable { camera() },
                                contentAlignment = Alignment.Center,
                            ) { Icon(Icons.Default.PhotoCamera, contentDescription = tr("Take a photo"), tint = Color.White) }
                            else if (!ig) EmojiButton()
                            Field(Modifier.weight(1f))
                        }
                        // The microphone stays in place while it is held (the gesture lives on it).
                        if ((ig || net == "signal") && blank) Mic(round = false)
                        if (!recording) when {
                            ig && blank -> {
                                if (caps?.sendMedia == true) IconButton(onClick = { pickFile.launch(PHOTO_OR_VIDEO) }) { Icon(Icons.Outlined.Image, contentDescription = tr("Photo or video"), tint = skin.text) }
                                AttachButton(Icons.Outlined.AddCircleOutline, skin.text)
                            }
                            ig -> Text(
                                if (editing != null) tr("Save") else tr("Send"), color = skin.accent, fontWeight = FontWeight.SemiBold,
                                modifier = Modifier.padding(horizontal = 14.dp).combinedClickable(
                                    onClick = { sendNow() },
                                    onLongClick = {
                                    if (editing == null && draft.isNotBlank()) {
                                        Upsell.gate(Upsell.Perk.SCHEDULED) { scheduling = true }
                                    }
                                },
                                ),
                            )
                            net == "signal" -> if (blank && caps?.sendMedia == true) IconButton(onClick = { camera() }) { Icon(Icons.Outlined.PhotoCamera, contentDescription = tr("Take a photo"), tint = skin.textDim) }
                            else -> {
                                AttachButton(Icons.Default.AttachFile)
                                if (blank && caps?.sendMedia == true) IconButton(onClick = { camera() }) { Icon(Icons.Outlined.PhotoCamera, contentDescription = tr("Take a photo"), tint = skin.textDim) }
                            }
                        }
                    }
                }
                if (!ig) {
                    Spacer(Modifier.width(6.dp))
                    when {
                        // WhatsApp, Telegram: the round button is the microphone until there is text.
                        blank && net != "signal" && caps?.sendVoice == true -> Mic(round = true)
                        // Signal: a round "+" for attachments until there is text.
                        blank -> Box(
                            Modifier.size(48.dp).clip(CircleShape).background(skin.accent).clickable { attachMenu = true },
                            contentAlignment = Alignment.Center,
                        ) { Icon(Icons.Default.Add, contentDescription = tr("Attach"), tint = skin.onAccent) }
                        else -> Box(
                            // Tap sends; hold to send later.
                            Modifier.size(48.dp).clip(CircleShape).background(skin.accent).combinedClickable(
                                onClick = { sendNow() },
                                onLongClick = {
                                    if (editing == null && draft.isNotBlank()) {
                                        Upsell.gate(Upsell.Perk.SCHEDULED) { scheduling = true }
                                    }
                                },
                            ),
                            contentAlignment = Alignment.Center,
                        ) { Icon(Icons.AutoMirrored.Filled.Send, contentDescription = tr("Send (hold to send later)"), tint = skin.onAccent) }
                    }
                }
            }
            if (emojiPanel && !recording) ExpressionPanel(
                repo, Modifier.fillMaxWidth().height(panelHeight).background(skin.surface),
                pickEmoji = { e -> draftState.edit { replace(selection.min, selection.max, e) } },
                pickSticker = if (caps?.sendSticker == true) ({ sendSticker(it) }) else null,
            )
        }
    }

    remindAbout?.let { m ->
        SchedulePicker(title = tr("Remind me"), close = { remindAbout = null }, preview = m.preview()) { at ->
            remindAbout = null
            val who = if (m.mine) tr("You") else m.senderName
            scope.launch {
                runCatching { app.omnichat.Reminders.add(context, roomId, room?.name.orEmpty(), "$who: ${m.preview()}", at) }
                    .onSuccess { Banner.done(tr("Reminder set: ") + whenText(at)) }
                    .onFailure { error = it.shown }
            }
        }
    }
    if (scheduling) SchedulePicker(close = { scheduling = false }, to = room?.name.orEmpty(), preview = draft) { at ->
        scheduling = false
        val text = draft.trim()
        val reply = replyTo
        scope.launch {
            runCatching { repo.scheduleMessage(roomId, text, at, replyTo = reply?.id ?: "") }
                .onSuccess { id ->
                    setDraft(""); replyTo = null
                    runCatching { repo.setDraft(roomId, "") }
                    haptics.confirm()
                    // Undo cancels the scheduled message and puts its text back in the box.
                    Banner.done(tr("Scheduled: ") + whenText(at), undo = {
                        app.omnichat.OmniApp.instance.scope.launch(kotlinx.coroutines.Dispatchers.Main) {
                            runCatching { repo.cancelScheduled(id) }.onSuccess {
                                if (draftState.text.isEmpty()) setDraft(text)
                                if (replyTo == null) replyTo = reply
                            }.onFailure { e -> e.shown?.let { Banner.error(it) } }
                        }
                    })
                }
                .onFailure { error = it.shown }
        }
    }
    if (showScheduled) MosaikSheet(title = tr("Scheduled in this chat"), onDismiss = { showScheduled = false }) {
        Column(Modifier.heightIn(max = 520.dp).verticalScroll(rememberScrollState())) {
            SheetCard {
                scheduledHere.forEachIndexed { i, s ->
                    if (i > 0) IosInsetDivider(startIndent = 16.dp)
                    ScheduledBubbleRow(s) { haptics.tick(); editingScheduled = s }
                }
            }
        }
    }
    editingScheduled?.let { s -> EditScheduledDialog(repo, s) { editingScheduled = null } }

    photo?.let { p ->
        val m = messages.lastOrNull { it.mediaUrl == p }
        if (m?.isSticker() == true) StickerDialog(
            repo, p, close = { photo = null }, send = if (canSendText == true && caps?.sendSticker == true) ({ sendSticker(p) }) else null,
            // A Telegram sticker's whole set can be kept for the sticker tray.
            addPack = if (network == "telegram") ({ keepStickerPack(m) }) else null,
        )
        else PhotoViewer(repo, p) { photo = null }
    }
    senderSheet?.let { (userId, name) ->
        val m = members.firstOrNull { it.userId == userId }
        MosaikSheet(title = "", onDismiss = { senderSheet = null }) { sheet ->
            Row(Modifier.fillMaxWidth().padding(start = 22.dp, end = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.clip(CircleShape).clickable(enabled = m?.avatar.orEmpty().isNotEmpty()) { photo = m?.avatar; senderSheet = null }) {
                    Avatar(repo, m?.name ?: name, m?.avatar.orEmpty(), "", 56.dp)
                }
                Column(Modifier.weight(1f).padding(start = 14.dp)) {
                    Text(
                        m?.name?.ifEmpty { null } ?: name, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold,
                        color = skin.text, maxLines = 2, overflow = TextOverflow.Ellipsis,
                    )
                    m?.identifiers?.forEach { Text(prettyIdentifier(it), style = MaterialTheme.typography.bodyMedium, color = skin.textDim) }
                }
                SheetCloseButton { sheet.close() }
            }
            if (!snapchat || netCaps?.startChat == true) SheetCard {
                IosSettingsRow(
                    title = tr("Message %1\$s", m?.name ?: name), icon = Icons.AutoMirrored.Outlined.Send,
                    iconColor = AppleColors.iosBlue(skin.dark), showChevron = false,
                    onClick = {
                        sheet.close {
                            scope.launch { runCatching { repo.startChatFrom(roomId, roomNetwork, userId) }.onSuccess(openRoom).onFailure { error = it.shown } }
                        }
                    },
                )
            }
        }
    }
    storyRef?.let { (user, item, image) ->
        val g = app.omnichat.StatusGroup("", user, "@$user", "", "instagram", false, 0, emptyList())
        StoryViewer(LocalIgRepo.current ?: repo, listOf(g), 0, startItem = item.removePrefix("gone:"), fallbackImage = image, gone = item.startsWith("gone:")) { storyRef = null }
    }
    if (pollDialog) PollDialog(caps?.poll ?: app.omnichat.PollLimits(), close = { pollDialog = false }) { spec ->
        scope.launch { runCatching { repo.createPoll(roomId, spec) }.onFailure { error = it.shown } }
    }
    if (liveDialog) MosaikSheet(title = tr("Live location"), onDismiss = { liveDialog = false }) { sheet ->
        SheetText(tr("The chat sees where you are as you move, for the time you choose."))
        Spacer(Modifier.height(12.dp))
        for ((label, minutes) in listOf(tr("15 minutes") to 15, tr("1 hour") to 60, tr("8 hours") to 480)) {
            SheetButton(label, primary = minutes == 60, onClick = { sheet.close { shareLive(minutes) } })
            Spacer(Modifier.height(8.dp))
        }
    }
    if (eventDialog) EventDialog(close = { eventDialog = false }) { e ->
        scope.launch { runCatching { repo.waSendEvent(roomId, e.name, e.description, e.startMs, e.endMs, e.place, e.call) }.onFailure { error = it.shown } }
    }
    if (inviteDialog) GroupInviteDialog(repo, room?.loginId.orEmpty(), close = { inviteDialog = false }) { g ->
        scope.launch { runCatching { repo.waSendGroupInvite(roomId, g.id) }.onFailure { error = it.shown } }
    }

    // Long press on a message, as each app does it: WhatsApp selects it (actions in the top
    // bar, reactions above it); Instagram, Signal and the others dim the chat and show the
    // message with the reactions above and a menu below.
    val waSelect = skin.id == "whatsapp"
    menuFor?.let { msg ->
        androidx.activity.compose.BackHandler { menuFor = null }
        val acts = messageActions(msg)
        if (!waSelect) MessageMenu(
            msg = msg, actions = acts, reactions = if (caps?.react != true) emptyList() else reactionsFor(skin.id),
            note = if (snapchat) snapSavedBy(msg, messages) else null,
            react = { e -> menuFor = null; reactTo(msg, e) },
            more = { menuFor = null; reactingFor = msg },
            dismiss = { menuFor = null },
        ) {
            when {
                snapchat -> SnapMessage(repo, msg, showLabel = true, roomId = "", all = messages, onOpenImage = {}, onReact = {}) {}
                isDiscordChat -> DiscordMessageRow(repo, msg, messages, roomId = roomId, senderAvatar = memberAvatars[msg.sender].orEmpty(), first = true, onLongPress = {}, onReply = null, latestOutgoing = false, onOpenSender = null, onOpenImage = {}, onReact = {})
                else -> MessageBubble(repo, msg, messages, isGroup = room?.isDm == false, onLongPress = {}, roomId = roomId) {}
            }
        }
    }
    reactingFor?.let { msg ->
        androidx.compose.ui.window.Dialog(onDismissRequest = { reactingFor = null }) {
            EmojiGrid(Modifier.fillMaxWidth().height(320.dp).clip(RoundedCornerShape(20.dp)).background(skin.surfaceHigh)) { e ->
                reactingFor = null
                reactTo(msg, e)
            }
        }
    }
    deleting?.let { msg ->
        fun forEveryone() {
            scope.launch { runCatching { repo.redact(roomId, msg.id) }.onFailure { error = it.shown } }
        }
        fun forMe() {
            scope.launch { runCatching { repo.hideMessage(roomId, msg.id) }.onSuccess { reload() } }
        }
        if (msg.mine && !msg.redacted && caps?.unsend == true) MosaikSheet(title = tr("Delete message?"), onDismiss = { deleting = null }) { sheet ->
            SheetCard {
                IosSettingsRow(
                    title = tr("Delete for everyone"), icon = Icons.Outlined.Delete, iconColor = AppleColors.iosRed(skin.dark), showChevron = false,
                    onClick = { haptics.confirm(); sheet.close { forEveryone() } },
                )
                IosInsetDivider(startIndent = 55.dp)
                IosSettingsRow(
                    title = tr("Delete for me"), icon = Icons.Outlined.VisibilityOff, iconColor = AppleColors.iosOrange(skin.dark), showChevron = false,
                    onClick = { haptics.confirm(); sheet.close { forMe() } },
                )
            }
            SheetButton(tr("Cancel"), onClick = { sheet.close() }, primary = false)
        } else ConfirmSheet(
            title = tr("Delete message?"), confirm = tr("Delete for me"),
            onConfirm = { forMe() }, onDismiss = { deleting = null },
        )
    }
    infoOf?.let { msg -> MessageInfoDialog(repo, roomId, msg, isGroup = room?.isDm == false) { infoOf = null } }
    forwarding?.let { msg ->
        ForwardDialog(repo, close = { forwarding = null }) { target ->
            forwarding = null
            scope.launch { runCatching { repo.forward(msg.id, target) }.onFailure { error = it.shown } }
        }
    }
    error?.let { e ->
        MosaikSheet(title = tr("Couldn't send"), onDismiss = { error = null }) { sheet ->
            SheetText(e)
            SheetButton(tr("OK"), onClick = { sheet.close() })
        }
    }
}

/** A scheduled message in the chat's list: the message in its bubble, when it goes, tap to change it. */
@Composable
private fun ScheduledBubbleRow(s: app.omnichat.Repo.ScheduledMessage, edit: () -> Unit) {
    val skin = LocalSkin.current
    val failed = s.state == "failed"
    Column(
        Modifier.fillMaxWidth().clickable(onClick = edit).padding(horizontal = 14.dp, vertical = 10.dp),
        horizontalAlignment = Alignment.End,
    ) {
        Row(
            Modifier.padding(start = 40.dp).clip(RoundedCornerShape(18.dp)).background(skin.mineBrush)
                .padding(horizontal = 14.dp, vertical = 9.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (s.kind == "file") {
                Icon(Icons.Default.AttachFile, contentDescription = null, tint = skin.onMine, modifier = Modifier.size(16.dp))
                Spacer(Modifier.width(4.dp))
            }
            Text(s.body.ifEmpty { tr("File") }, color = skin.onMine, maxLines = 4, overflow = TextOverflow.Ellipsis)
        }
        Row(Modifier.padding(top = 4.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            val tint = if (failed) AppleColors.iosRed(skin.dark) else skin.textDim
            if (!failed) {
                Icon(Icons.Default.Schedule, contentDescription = null, tint = tint, modifier = Modifier.size(14.dp))
                Spacer(Modifier.width(4.dp))
            }
            Text(
                if (failed) tr("Not sent: %1\$s", s.error) else whenText(s.sendAt),
                style = MaterialTheme.typography.labelMedium, color = tint,
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun MessageBubble(
    repo: Repo, msg: Message, all: List<Message>, isGroup: Boolean,
    onLongPress: () -> Unit, roomId: String = "",
    senderAvatar: String? = null, showAvatar: Boolean = false,
    first: Boolean = true, last: Boolean = true,
    onOpenStory: (String, String, String) -> Unit = { _, _, _ -> },
    onOpenSender: (() -> Unit)? = null,
    onOpenImage: (String) -> Unit = {},
    onReact: (String) -> Unit,
) {
    val skin = LocalSkin.current
    val ig = skin.list == ListStyle.INSTAGRAM
    val mine = msg.mine
    val haptics = rememberHaptics()
    val target = if (msg.replyTo.isNotEmpty()) all.firstOrNull { it.id == msg.replyTo } else null
    Column(
        Modifier.fillMaxWidth().padding(horizontal = 10.dp, vertical = 1.dp),
        horizontalAlignment = if (mine) Alignment.End else Alignment.Start,
    ) {
        // Instagram: who answered whom, then the answered message, faded, above the bubble.
        if (ig && msg.replyTo.isNotEmpty()) {
            Text(
                when {
                    mine -> tr("You replied")
                    target?.mine == true -> tr("%1\$s replied to you", msg.senderName)
                    else -> tr("%1\$s replied", msg.senderName)
                },
                style = MaterialTheme.typography.labelMedium, color = skin.textDim,
                modifier = Modifier.padding(start = if (senderAvatar != null) 40.dp else 4.dp, end = 4.dp, top = 6.dp, bottom = 2.dp),
            )
            Row(Modifier.padding(start = if (senderAvatar != null) 34.dp else 0.dp).height(IntrinsicSize.Min)) {
                if (!mine) Box(Modifier.padding(end = 6.dp).width(3.dp).fillMaxHeight().clip(RoundedCornerShape(2.dp)).background(skin.surfaceHigh))
                Text(
                    target?.preview() ?: tr("Message"), maxLines = 2, overflow = TextOverflow.Ellipsis,
                    style = MaterialTheme.typography.bodyMedium, color = skin.text.copy(alpha = 0.75f),
                    modifier = Modifier.widthIn(max = 260.dp).clip(RoundedCornerShape(18.dp))
                        .background(if (target?.mine == true) skin.mineSolid.copy(alpha = 0.45f) else skin.theirs.copy(alpha = 0.7f))
                        .padding(horizontal = 14.dp, vertical = 8.dp),
                )
                if (mine) Box(Modifier.padding(start = 6.dp).width(3.dp).fillMaxHeight().clip(RoundedCornerShape(2.dp)).background(skin.surfaceHigh))
            }
            Spacer(Modifier.height(3.dp))
        }
      Row(verticalAlignment = if (ig) Alignment.Bottom else Alignment.Top) {
        if (senderAvatar != null) {
            if (showAvatar) Box(Modifier.clip(CircleShape).then(if (onOpenSender != null) Modifier.clickable(onClick = onOpenSender) else Modifier)) {
                Avatar(repo, msg.senderName, senderAvatar, "", 28.dp)
            } else Spacer(Modifier.width(28.dp))
            Spacer(Modifier.width(6.dp))
        }
        val r = if (skin.id.isEmpty()) 22.dp else skin.bubbleRadius
        // Bubbles of a block join: the corners between them are small. Apps with a "tail"
        // (WhatsApp, Telegram) only have it on the first bubble of a block.
        val joint = 5.dp
        val waTail = skin.id == "whatsapp"
        // Mosaik's own look: joined bubbles, a soft tail on the last of a block.
        val softTail = skin.id.isEmpty()
        val shape = if (waTail) TailBubbleShape(mine, r, first)
        else if (softTail) SoftTailShape(mine, r, first, last)
        else if (skin.tail) {
            val t = if (first) 2.dp else r
            if (mine) RoundedCornerShape(r, t, r, r) else RoundedCornerShape(t, r, r, r)
        } else {
            val top = if (first) r else joint
            val bottom = if (last) r else joint
            if (mine) RoundedCornerShape(r, top, bottom, r) else RoundedCornerShape(top, r, r, bottom)
        }
        // Instagram's gradient belongs to the screen, not the bubble: purple at the top, blue
        // at the bottom, so a bubble's colour follows where it is.
        val windowTop = remember { androidx.compose.runtime.mutableFloatStateOf(0f) }
        val screenH = with(androidx.compose.ui.platform.LocalDensity.current) { androidx.compose.ui.platform.LocalConfiguration.current.screenHeightDp.dp.toPx() }
        val media = msg.msgType in setOf("m.image", "m.video") || msg.content.optString("type") == "m.sticker"
        // Instagram shows photos and shared posts without a bubble.
        val bare = msg.isSticker() && msg.replyTo.isEmpty() || ig && (media || msg.igPostRef() != null || msg.igStoryRef() != null || msg.igProfileRef() != null) && msg.replyTo.isEmpty() && !msg.redacted
        // Discord: a message for the user (named, their role, @everyone, a reply to them) is
        // highlighted with a gold bar and a warm tint, as in the app.
        val forMe = !mine && msg.content.optJSONObject("com.omnichat.discord")?.optBoolean("for_me") == true
        val gold = Color(0xFFF0B232)
        Surface(
            color = if (mine || bare) Color.Transparent else if (forMe) androidx.compose.ui.graphics.lerp(skin.theirs, gold, 0.14f) else skin.theirs,
            contentColor = if (mine && !bare) skin.onMine else skin.onTheirs,
            shape = shape,
            modifier = Modifier.widthIn(max = 300.dp).clip(shape)
                .then(
                    if (mine && !bare) {
                        if (softTail && skin.mine.size == 1) Modifier.background(remember(skin.mineSolid) {
                            Brush.verticalGradient(listOf(skin.mineSolid, androidx.compose.ui.graphics.lerp(skin.mineSolid, Color.Black, 0.10f)))
                        })
                        else if (skin.mine.size > 1) Modifier
                            .onGloballyPositioned { windowTop.floatValue = it.positionInWindow().y }
                            .drawBehind {
                                val y = windowTop.floatValue
                                drawRect(androidx.compose.ui.graphics.Brush.verticalGradient(skin.mine, startY = -y, endY = screenH - y))
                            }
                        else Modifier.background(skin.mineSolid)
                    } else Modifier,
                )
                // Instagram: a double tap likes the message (once; the heart is removed from its menu).
                // iOS bubbles don't flash when touched (and a Snap already opened does nothing).
                .combinedClickable(
                    interactionSource = null,
                    indication = null,
                    // A photo opens full screen (videos, posts and stories handle their own tap).
                    onClick = { if (!msg.redacted && msg.viewOnce() == null && (msg.msgType == "m.image" || msg.content.optString("type") == "m.sticker") && msg.mediaUrl.isNotEmpty()) onOpenImage(msg.mediaUrl) },
                    // Mosaik's own long-press vibration (the built-in one is turned off).
                    onLongClick = { haptics.longPress(); onLongPress() },
                    hapticFeedbackEnabled = false,
                    onDoubleClick = if (ig && !msg.redacted) ({ if (msg.reactions.none { it.key == "❤️" && it.mine }) onReact("❤️") }) else null,
                )
                .then(if (forMe) Modifier.drawBehind { drawRect(gold, size = androidx.compose.ui.geometry.Size(3.dp.toPx(), size.height)) } else Modifier),
        ) {
            val side = if (bare) 0.dp else if (waTail) 10.dp else if (softTail) 14.dp else 12.dp
            val tailRoom = if (waTail) TailBubbleShape.TAIL_WIDTH else if (softTail && !bare) SoftTailShape.TAIL_WIDTH else 0.dp
            Column(Modifier.padding(
                start = side + if (!mine) tailRoom else 0.dp, end = side + if (mine) tailRoom else 0.dp,
                top = if (bare) 0.dp else if (ig || softTail) 9.dp else 6.dp, bottom = if (bare) 0.dp else if (ig || softTail) 9.dp else 6.dp,
            )) {
                if (isGroup && !mine && first && !ig) {
                    Text(
                        msg.senderName, style = MaterialTheme.typography.labelMedium, color = roleColor(msg) ?: senderColor(msg.sender), fontWeight = FontWeight.SemiBold,
                        modifier = if (onOpenSender != null) Modifier.clickable(onClick = onOpenSender) else Modifier,
                    )
                }
                // WhatsApp and the others: the answered message inside the bubble, with a bar.
                if (!ig && msg.replyTo.isNotEmpty()) {
                    Row(
                        Modifier.padding(top = 2.dp, bottom = 5.dp).clip(RoundedCornerShape(12.dp))
                            .background(if (mine) Color.Black.copy(alpha = 0.14f) else skin.text.copy(alpha = 0.07f)).height(IntrinsicSize.Min),
                    ) {
                        Box(Modifier.width(4.dp).fillMaxHeight().background(if (mine) skin.onMine else if (target?.mine == true) skin.accent else senderColor(target?.sender.orEmpty())))
                        Column(Modifier.padding(horizontal = 8.dp, vertical = 5.dp)) {
                            // Discord: "@name" in blue, as its reply line shows it.
                            val discord = msg.sender.startsWith("@discord_") || msg.content.has("com.omnichat.discord")
                            Text(
                                if (target == null) tr("Reply") else if (discord) "@" + (if (target.mine) tr("You") else target.senderName)
                                else if (target.mine) tr("You") else target.senderName,
                                style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold,
                                color = if (mine) skin.onMine else if (discord) Color(0xFF5B8DEF) else if (target?.mine == true) skin.accent else senderColor(target?.sender.orEmpty()),
                            )
                            if (target != null) Text(
                                target.preview(), style = MaterialTheme.typography.bodySmall, maxLines = 2, overflow = TextOverflow.Ellipsis,
                                color = LocalContentColor.current.copy(alpha = 0.75f),
                            )
                        }
                    }
                }
                val story = msg.igStoryRef()
                val post = if (story == null) msg.igPostRef() else null
                val profile = if (story == null && post == null) msg.igProfileRef() else null
                val tiktokShare = if (story == null && post == null && profile == null && !msg.redacted) msg.tiktokShare() else null
                val pendingOrFailed = msg.status == "pending" || msg.status == "failed"
                // Snapchat: kept in the chat by someone (it stays), a small bookmark by the time.
                val snapSaved = msg.snapSaved() && !msg.redacted
                val showMeta = !ig || pendingOrFailed || msg.edited || msg.starred || msg.deleted || snapSaved
                val meta: @Composable () -> Unit = {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        val dim = LocalContentColor.current.copy(alpha = 0.6f)
                        val small = MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp)
                        if (msg.content.optJSONObject("com.beeper.disappearing_timer")?.optString("type").orEmpty().isNotEmpty()) Icon(
                            Icons.Default.Schedule, contentDescription = null, tint = dim,
                            modifier = Modifier.padding(end = 3.dp).size(12.dp),
                        )
                        if (msg.starred) Text("★ ", style = small, color = dim)
                        if (snapSaved) Icon(
                            Icons.Filled.Bookmark, contentDescription = tr("Saved in chat"), tint = dim,
                            modifier = Modifier.padding(end = 3.dp).size(12.dp),
                        )
                        // Deleted by its sender (kept with premium): a small bin at the bottom.
                        if (msg.deleted) Icon(
                            Icons.Outlined.Delete, contentDescription = tr("Deleted"),
                            tint = MaterialTheme.colorScheme.error.copy(alpha = 0.85f),
                            modifier = Modifier.padding(end = 4.dp).size(14.dp),
                        )
                        if (msg.edited) Text(tr("Edited") + " ", style = small, color = dim)
                        if (!ig) Text(clockTime(msg.ts), style = small, color = dim)
                        if (mine) {
                            when {
                                msg.status == "failed" -> if (skin.id.isNotEmpty()) Text(tr(" · failed"), style = small, color = MaterialTheme.colorScheme.error)
                                ig -> if (msg.status == "pending") Text(tr(" · sending"), style = small, color = dim)
                                // Mosaik's look: the ticks of the networks that tell delivered and read
                                // (WhatsApp, Signal), in its accent once read; others keep the line under
                                // the last message only.
                                skin.id.isEmpty() -> LocalChatNetwork.current.takeIf { it == "whatsapp" || it == "signal" }?.let {
                                    DeliveryMark(it, msg.status, msg.read, dim, skin.readTick, Modifier.padding(start = 3.dp))
                                }
                                // The mark changes in place (clock, one tick, two, blue), animated.
                                else -> DeliveryMark(skin.id, msg.status, msg.read, dim, skin.readTick, Modifier.padding(start = 3.dp))
                            }
                        }
                    }
                }
                val plainText = !msg.redacted && msg.viewOnce() == null && !msg.isPoll() && story == null && post == null && profile == null && tiktokShare == null && !msg.isWhatsAppCard() &&
                    msg.msgType !in setOf("m.image", "m.location", "m.audio", "m.video", "m.file") && msg.content.optString("type") != "m.sticker"
                val textWithMeta = plainText && showMeta
                when {
                    msg.redacted -> Column {
                        Text(tr("Message deleted"), fontStyle = FontStyle.Italic)
                        if (!msg.mine && System.currentTimeMillis() - msg.ts < 7 * 86_400_000L) PremiumHint(Upsell.Perk.KEEP_DELETED, tr("Premium keeps the messages others delete"))
                    }
                    msg.viewOnce() != null -> ViewOnceMessage(repo, roomId, msg)
                    msg.isPoll() -> PollMessage(repo, roomId, msg)
                    story != null -> {
                        // Stories last a day. Once gone, Instagram shows "Story unavailable";
                        // premium keeps the picture the chat received.
                        val gone = System.currentTimeMillis() - msg.ts > 24 * 3600_000L
                        val keep = app.omnichat.Premium.has(LocalContext.current, app.omnichat.Premium.Feature.KEEP_REPLIED_STORIES)
                        StoryCard(repo, msg, story.first, gone = gone, keep = keep) {
                            onOpenStory(story.first, (if (gone) "gone:" else "") + story.second, if (msg.msgType == "m.image" && (!gone || keep)) msg.mediaUrl else "")
                        }
                    }
                    post != null -> PostCard(LocalIgRepo.current ?: repo, msg, post)
                    profile != null -> ProfileShareCard(LocalIgRepo.current ?: repo, msg, profile)
                    tiktokShare != null -> TikTokShareCard(repo, msg, tiktokShare)
                    msg.isSticker() -> StickerMessage(repo, msg)
                    msg.msgType == "m.image" -> {
                        SpoilerCover(msg) { MessagePicture(repo, msg, 260.dp, RoundedCornerShape(if (bare) 18.dp else 10.dp)) }
                        if (msg.content.has("filename") && msg.body != msg.content.optString("filename")) Text(msg.body)
                    }
                    msg.msgType == "m.location" -> LocationMessage(msg)
                    msg.msgType == "m.audio" -> AudioMessage(repo, msg)
                    msg.msgType == "m.video" -> {
                        SpoilerCover(msg) { VideoMessage(repo, msg) }
                        if (msg.content.has("filename") && msg.body != msg.content.optString("filename")) Text(msg.body)
                    }
                    msg.msgType == "m.file" -> FileMessage(repo, msg)
                    msg.isWhatsAppCard() -> WhatsAppCard(repo, roomId, msg)
                    else -> {
                        val linkColor = if (mine) LocalContentColor.current else skin.accent
                        val shownText = messageText(msg, linkColor, skin.dark, RichText.markersIn(roomId, msg))
                        val emojis = RichText.emojiContent(repo, shownText)
                        // A bot's message with only embeds or a layout: shown by DiscordExtras.
                        if (discordBodyIsSummary(msg)) { if (textWithMeta) meta() }
                        else if (textWithMeta) TextWithMeta(shownText, MaterialTheme.typography.bodyLarge, emojis, meta)
                        else LinkText(shownText, MaterialTheme.typography.bodyLarge, emojis)
                        DiscordExtras(repo, roomId, msg)
                        LinkPreviews(repo, msg.content)
                        if (LocalChatNetwork.current == "whatsapp" && !mine) InviteLinkJoin(repo, roomId, msg)
                    }
                }
                // The time and ticks: inside the bubble, except on Instagram (time between blocks,
                // "Seen" under the last message) where only what needs attention shows. After a
                // text they sit at the end of its last line when there is room, as in WhatsApp.
                if (!textWithMeta && showMeta) Box(Modifier.align(Alignment.End).padding(end = if (msg.isSticker() && bare) 10.dp else 0.dp, bottom = if (msg.isSticker() && bare) 4.dp else 0.dp)) { meta() }
                if (msg.status == "failed" && msg.statusMsg.isNotEmpty()) {
                    Text(msg.statusMsg, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.error)
                }
                // A text that couldn't be sent: sent again, as the same message.
                if (msg.status == "failed" && mine && msg.content.optString("msgtype") == "m.text") {
                    val scope = rememberCoroutineScope()
                    TextButton(onClick = {
                        scope.launch {
                            runCatching { repo.resend(msg.id) }
                                .onFailure { Banner.error(it.shown ?: tr("Couldn't send")) }
                        }
                    }, modifier = Modifier.align(Alignment.End).height(34.dp), contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 10.dp)) {
                        // The bubble's own text colour: the theme's blue vanished on a blue bubble.
                        Icon(androidx.compose.material.icons.Icons.Default.Refresh, contentDescription = null, tint = LocalContentColor.current, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(4.dp))
                        Text(tr("Resend"), color = LocalContentColor.current, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.labelLarge)
                    }
                }
            }
        }
      }
        // Reactions: one small pill tucked under the bubble's corner, as WhatsApp and Instagram
        // show them (the emojis, then the count when more than one person reacted).
        if (msg.reactions.isNotEmpty()) {
            Box(
                Modifier.fillMaxWidth().offset(y = (-7).dp)
                    .padding(start = if (senderAvatar != null) 48.dp else 14.dp, end = 14.dp),
                contentAlignment = if (mine) Alignment.CenterEnd else Alignment.CenterStart,
            ) { ReactionPill(repo, msg.reactions, skin, onReact) }
        }
        if (ig && mine && msg.read && all.lastOrNull { it.mine && it.read }?.id == msg.id) {
            Text(tr("Seen"), style = MaterialTheme.typography.labelMedium, color = skin.textDim, modifier = Modifier.padding(top = 2.dp, end = 6.dp))
        }
    }
}

/**
 * Discord flat chat row: NO bubbles, left 38 dp avatar + role-coloured username + muted clock time,
 * mention pills, gold highlight bar when mentioning the user, curved reply header, and individual
 * clickable reaction pills (including Discord custom emojis `name:id`).
 */
@OptIn(ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
private fun DiscordMessageRow(
    repo: Repo, msg: Message, all: List<Message>, roomId: String,
    senderAvatar: String, first: Boolean,
    onLongPress: () -> Unit,
    onReply: (() -> Unit)?, latestOutgoing: Boolean,
    onOpenSender: (() -> Unit)?,
    onOpenImage: (String) -> Unit,
    onReact: (String) -> Unit,
) {
    val skin = LocalSkin.current
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val haptics = rememberHaptics()
    val target = if (msg.replyTo.isNotEmpty()) all.firstOrNull { it.id == msg.replyTo } else null
    val forMe = !msg.mine && msg.content.optJSONObject("com.omnichat.discord")?.optBoolean("for_me") == true
    val gold = Color(0xFFF0B232)
    val rowBg = if (forMe) gold.copy(alpha = 0.11f) else Color.Transparent
    val caption = msg.content.optString("caption")
    Column(
        Modifier.fillMaxWidth()
            .background(rowBg)
            .then(if (forMe) Modifier.drawBehind { drawRect(gold, size = androidx.compose.ui.geometry.Size(3.dp.toPx(), size.height)) } else Modifier)
            .combinedClickable(
                onClick = {
                    if (!msg.redacted && msg.viewOnce() == null && (msg.msgType == "m.image" || msg.content.optString("type") == "m.sticker") && msg.mediaUrl.isNotEmpty()) {
                        onOpenImage(msg.mediaUrl)
                    }
                },
                onLongClick = { haptics.longPress(); onLongPress() },
                hapticFeedbackEnabled = false,
            )
            .padding(horizontal = 14.dp, vertical = 2.dp),
    ) {
        if (msg.replyTo.isNotEmpty()) {
            Row(
                Modifier.fillMaxWidth().padding(start = 18.dp, bottom = 3.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(
                    Modifier.width(22.dp).height(11.dp)
                        .border(1.5.dp, skin.textDim.copy(alpha = 0.45f), RoundedCornerShape(topStart = 6.dp)),
                )
                Spacer(Modifier.width(6.dp))
                Text(
                    if (target == null) tr("Reply") else "@" + (if (target.mine) tr("You") else target.senderName),
                    style = MaterialTheme.typography.labelSmall,
                    fontWeight = FontWeight.SemiBold,
                    color = Color(0xFF5B8DEF),
                )
                if (target != null) {
                    Spacer(Modifier.width(6.dp))
                    Text(
                        target.preview(),
                        style = MaterialTheme.typography.bodySmall,
                        color = skin.textDim,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top) {
            if (first) {
                Box(Modifier.padding(top = 2.dp).clip(CircleShape).then(if (onOpenSender != null) Modifier.clickable(onClick = onOpenSender) else Modifier)) {
                    Avatar(repo, msg.senderName.ifEmpty { if (msg.mine) tr("You") else "?" }, senderAvatar, "", 38.dp)
                }
            } else {
                Spacer(Modifier.width(38.dp))
            }
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                if (first) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(
                            msg.senderName.ifEmpty { if (msg.mine) tr("You") else tr("Unknown") },
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                            color = roleColor(msg) ?: if (msg.mine) skin.text else senderColor(msg.sender),
                            modifier = if (onOpenSender != null) Modifier.clickable(onClick = onOpenSender) else Modifier,
                        )
                        Spacer(Modifier.width(8.dp))
                        Text(clockTime(msg.ts), style = MaterialTheme.typography.labelSmall, color = skin.textDim)
                        if (msg.edited) Text(" · " + tr("Edited"), style = MaterialTheme.typography.labelSmall, color = skin.textDim)
                    }
                }
                when {
                    msg.redacted -> Column {
                        Text(tr("Message deleted"), fontStyle = FontStyle.Italic, color = skin.textDim)
                        if (!msg.mine && System.currentTimeMillis() - msg.ts < 7 * 86_400_000L) PremiumHint(Upsell.Perk.KEEP_DELETED, tr("Premium keeps the messages others delete"))
                    }
                    msg.viewOnce() != null -> ViewOnceMessage(repo, roomId, msg)
                    msg.isPoll() -> PollMessage(repo, roomId, msg)
                    msg.isSticker() -> StickerMessage(repo, msg)
                    msg.msgType == "m.image" -> {
                        if (caption.isNotEmpty()) {
                            LinkText(messageText(msg.copy(content = JSONObject(msg.content.toString()).put("body", caption)), Color(0xFF00A8FC), skin.dark), MaterialTheme.typography.bodyLarge.copy(color = skin.text))
                            Spacer(Modifier.height(4.dp))
                        }
                        SpoilerCover(msg) { MessagePicture(repo, msg, 280.dp, RoundedCornerShape(10.dp)) }
                    }
                    msg.msgType == "m.video" -> {
                        if (caption.isNotEmpty()) Text(caption, color = skin.text, modifier = Modifier.padding(bottom = 4.dp))
                        SpoilerCover(msg) { VideoMessage(repo, msg) }
                    }
                    msg.msgType == "m.audio" -> AudioMessage(repo, msg)
                    msg.msgType == "m.location" -> LocationMessage(msg)
                    msg.msgType == "m.file" -> FileMessage(repo, msg)
                    else -> {
                        val shownText = messageText(msg, Color(0xFF00A8FC), skin.dark, RichText.markersIn(roomId, msg))
                        if (!discordBodyIsSummary(msg)) LinkText(shownText, MaterialTheme.typography.bodyLarge.copy(color = skin.text), RichText.emojiContent(repo, shownText))
                        DiscordExtras(repo, roomId, msg)
                        LinkPreviews(repo, msg.content)
                    }
                }
                if (msg.status == "pending") {
                    Text(tr("Sending…"), style = MaterialTheme.typography.labelSmall, color = skin.textDim)
                } else if (msg.status == "failed") {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(msg.statusMsg.ifEmpty { tr("Couldn't send") }, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.error)
                        if (msg.mine && msg.msgType == "m.text") {
                            TextButton(onClick = {
                                scope.launch {
                                    runCatching { repo.resend(msg.id) }
                                        .onFailure { Banner.error(it.shown ?: tr("Couldn't send")) }
                                }
                            }) { Text(tr("Resend")) }
                        }
                    }
                }
                if (latestOutgoing && msg.status !in setOf("pending", "failed")) {
                    Text(tr("Sent"), style = MaterialTheme.typography.labelSmall, color = skin.textDim)
                }
                if (msg.reactions.isNotEmpty()) {
                    FlowRow(
                        Modifier.padding(top = 5.dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        msg.reactions.forEach { r ->
                            val customId = r.key.substringAfter(':', "").takeIf { ':' in r.key && it.all(Char::isDigit) }
                            // One height for every pill (an emoji's line is taller than a picture's).
                            Row(
                                Modifier.heightIn(min = 30.dp).clip(RoundedCornerShape(8.dp))
                                    .background(if (r.mine) skin.accent.copy(alpha = 0.25f) else skin.surfaceHigh)
                                    .border(1.dp, if (r.mine) skin.accent else Color.Transparent, RoundedCornerShape(8.dp))
                                    .clickable { onReact(r.key) }
                                    .padding(horizontal = 8.dp, vertical = 3.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                if (customId != null) {
                                    val url = "https://cdn.discordapp.com/emojis/$customId.webp?size=48"
                                    val shown = MediaImage(repo, url, 64, Modifier.size(18.dp), ContentScale.Fit)
                                    if (!shown) Text(":${r.key.substringBefore(':')}:", style = MaterialTheme.typography.labelSmall, color = skin.text, maxLines = 1)
                                } else {
                                    Text(r.key, fontSize = 16.dp.fixedSp(), lineHeight = 18.dp.fixedSp(), maxLines = 1)
                                }
                                Spacer(Modifier.width(5.dp))
                                Text(
                                    "${r.count}",
                                    style = MaterialTheme.typography.labelMedium,
                                    fontWeight = FontWeight.SemiBold,
                                    color = if (r.mine) Color(0xFFC9CDFB) else skin.textDim,
                                )
                            }
                        }
                    }
                }
            }
            if (onReply != null) IconButton(onClick = onReply) {
                Icon(Icons.AutoMirrored.Filled.Reply, tr("Reply"), Modifier.size(19.dp), tint = skin.textDim)
            }
        }
    }
}

/** Whether two messages belong to one block: same sender, same day, a few minutes apart. */
private fun sameRun(other: Message?, msg: Message): Boolean =
    other != null && other.sender == msg.sender && !other.isSnapNotice() && !msg.isSnapNotice() && other.systemNotice == null && msg.systemNotice == null && sameDay(other.ts, msg.ts) && kotlin.math.abs(other.ts - msg.ts) < 10 * 60_000L

/** Instagram's time between blocks: "15:14", "SUN. 23:11", "4 NOV., 21:17". */
private fun igTimeLabel(ts: Long): String {
    val loc = java.util.Locale.getDefault()
    val time = java.text.DateFormat.getTimeInstance(java.text.DateFormat.SHORT).format(java.util.Date(ts))
    val days = (System.currentTimeMillis() - ts) / 86_400_000L
    return when {
        sameDay(ts, System.currentTimeMillis()) -> time
        days < 7 -> java.text.SimpleDateFormat("EEE", loc).format(java.util.Date(ts)).uppercase(loc) + " " + time
        else -> java.text.SimpleDateFormat("d MMM", loc).format(java.util.Date(ts)).uppercase(loc) + ", " + time
    }
}

/** A colour per group member, as WhatsApp gives each sender's name its own colour. */
/** Where the unread messages start: a red line with "New messages", as in Discord. */
@Composable
private fun NewMessagesLine() {
    val red = Color(0xFFF23F43)
    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.weight(1f).height(1.dp).background(red))
        Text(tr("New messages").uppercase(), color = red, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 8.dp))
        Box(Modifier.weight(1f).height(1.dp).background(red))
    }
}

/** Discord: the author's role colour, when the server gives one. */
private fun roleColor(msg: Message): Color? =
    msg.content.optJSONObject("com.omnichat.discord")?.optString("color")?.takeIf { it.startsWith("#") }
        ?.let { runCatching { Color(android.graphics.Color.parseColor(it)) }.getOrNull() }

private fun senderColor(id: String): Color {
    val palette = listOf(0xFF53BDEB, 0xFFFF8A65, 0xFF06CF9C, 0xFFE98AF6, 0xFFFFD279, 0xFF7F66FF, 0xFFF15C6D, 0xFF5EC4C4)
    return Color(palette[(id.hashCode() and 0x7fffffff) % palette.size])
}

/** The message being answered (or edited), at the top of the composer, with a bar and a close button. */
@Composable
private fun QuoteInComposer(title: String, text: String, close: () -> Unit) {
    val skin = LocalSkin.current
    Row(
        Modifier.fillMaxWidth().padding(start = 8.dp, end = 4.dp, top = 8.dp).clip(RoundedCornerShape(14.dp))
            .background(skin.accent.copy(alpha = 0.09f)).height(IntrinsicSize.Min),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.width(4.dp).fillMaxHeight().background(skin.accent))
        Column(Modifier.weight(1f).padding(horizontal = 10.dp, vertical = 6.dp)) {
            Text(title, color = skin.accent, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.labelLarge)
            Text(text, color = skin.textDim, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
        }
        IconButton(onClick = close) { Icon(Icons.Default.Close, contentDescription = tr("Cancel"), tint = skin.textDim) }
    }
}

/**
 * Pull a message to the right to answer it: strict directional gesture (`over > 0f`) so it never
 * fights vertical scrolling, swipe-back gestures or LazyColumn recompositions. Uses rubber-band
 * resistance and a permanently composed reply badge driven purely by graphicsLayer.
 */
@Composable
private fun SwipeToReply(enabled: Boolean, onReply: () -> Unit, content: @Composable () -> Unit) {
    val skin = LocalSkin.current
    val haptic = androidx.compose.ui.platform.LocalHapticFeedback.current
    val scope = rememberCoroutineScope()
    val reply = androidx.compose.runtime.rememberUpdatedState(onReply)
    val dx = remember { androidx.compose.runtime.mutableFloatStateOf(0f) }
    var settle by remember { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    val limit = with(androidx.compose.ui.platform.LocalDensity.current) { 54.dp.toPx() }
    val maxPull = limit * 1.4f

    fun springBack() {
        settle?.cancel()
        settle = scope.launch {
            androidx.compose.animation.core.animate(
                initialValue = dx.floatValue,
                targetValue = 0f,
                animationSpec = androidx.compose.animation.core.spring(dampingRatio = 0.76f, stiffness = 520f),
            ) { v, _ -> dx.floatValue = v }
            dx.floatValue = 0f
        }
    }

    LaunchedEffect(enabled) { if (!enabled && dx.floatValue != 0f) springBack() }

    Box(
        Modifier.fillMaxWidth().pointerInput(enabled) {
            if (!enabled) return@pointerInput
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                var armed = false
                val start = awaitHorizontalTouchSlopOrCancellation(down.id) { change, over ->
                    if (over > 0f) {
                        change.consume()
                        settle?.cancel()
                        dx.floatValue = (over * 0.72f).coerceIn(0f, maxPull)
                    }
                } ?: return@awaitEachGesture
                if (dx.floatValue <= 0f) return@awaitEachGesture
                horizontalDrag(start.id) { change ->
                    val rawDelta = change.positionChange().x
                    val resistance = if (dx.floatValue > limit) 0.28f else 0.75f
                    val next = (dx.floatValue + rawDelta * resistance).coerceIn(0f, maxPull)
                    change.consume()
                    dx.floatValue = next
                    val over = next >= limit
                    if (over && !armed) haptic.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress)
                    armed = over
                }
                if (armed) reply.value()
                springBack()
            }
        },
    ) {
        val progress = (dx.floatValue / limit).coerceIn(0f, 1f)
        Box(
            Modifier.align(Alignment.CenterStart).padding(start = 12.dp).size(32.dp)
                .graphicsLayer {
                    alpha = progress
                    val sc = 0.55f + 0.45f * progress
                    scaleX = sc; scaleY = sc
                    translationX = (dx.floatValue - limit * 0.65f).coerceAtLeast(0f) * 0.25f
                }
                .clip(CircleShape).background(if (progress >= 1f) skin.accent else skin.surfaceHigh),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.AutoMirrored.Filled.Reply, contentDescription = null,
                tint = if (progress >= 1f) skin.onAccent else skin.text,
                modifier = Modifier.size(17.dp),
            )
        }
        Box(Modifier.graphicsLayer { translationX = dx.floatValue }) { content() }
    }
}

/**
 * Discord & Telegram: pull a message to the left to answer it (an arrow appears on the right).
 * Only a leftward pull is taken: a rightward one is left to the chat's own swipe back.
 */
@Composable
private fun SwipeLeftToReply(enabled: Boolean, onReply: () -> Unit, content: @Composable () -> Unit) {
    val skin = LocalSkin.current
    val haptic = androidx.compose.ui.platform.LocalHapticFeedback.current
    val scope = rememberCoroutineScope()
    val reply = androidx.compose.runtime.rememberUpdatedState(onReply)
    val dx = remember { androidx.compose.runtime.mutableFloatStateOf(0f) }
    var settle by remember { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    val limit = with(androidx.compose.ui.platform.LocalDensity.current) { 54.dp.toPx() }
    val maxPull = limit * 1.4f
    fun springBack() {
        settle?.cancel()
        settle = scope.launch {
            androidx.compose.animation.core.animate(
                dx.floatValue, 0f,
                animationSpec = androidx.compose.animation.core.spring(dampingRatio = 0.76f, stiffness = 520f),
            ) { v, _ -> dx.floatValue = v }
            dx.floatValue = 0f
        }
    }
    LaunchedEffect(enabled) { if (!enabled && dx.floatValue != 0f) springBack() }
    Box(
        Modifier.fillMaxWidth().pointerInput(enabled) {
            if (!enabled) return@pointerInput
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                var armed = false
                // Only a pull to the left starts it; anything else is not consumed here.
                val start = awaitHorizontalTouchSlopOrCancellation(down.id) { change, over ->
                    if (over < 0f) {
                        change.consume()
                        settle?.cancel()
                        dx.floatValue = (over * 0.72f).coerceIn(-maxPull, 0f)
                    }
                } ?: return@awaitEachGesture
                if (dx.floatValue >= 0f) return@awaitEachGesture
                horizontalDrag(start.id) { change ->
                    val rawDelta = change.positionChange().x
                    val resistance = if (dx.floatValue < -limit) 0.28f else 0.75f
                    val next = (dx.floatValue + rawDelta * resistance).coerceIn(-maxPull, 0f)
                    change.consume()
                    dx.floatValue = next
                    val over = next <= -limit
                    if (over && !armed) haptic.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress)
                    armed = over
                }
                if (armed) reply.value()
                springBack()
            }
        },
    ) {
        val progress = (-dx.floatValue / limit).coerceIn(0f, 1f)
        Box(
            Modifier.align(Alignment.CenterEnd).padding(end = 12.dp).size(32.dp)
                .graphicsLayer {
                    alpha = progress
                    val sc = 0.55f + 0.45f * progress
                    scaleX = sc; scaleY = sc
                }
                .clip(CircleShape).background(if (progress >= 1f) skin.accent else skin.surfaceHigh),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                Icons.AutoMirrored.Filled.Reply, contentDescription = null,
                tint = if (progress >= 1f) skin.onAccent else skin.text,
                modifier = Modifier.size(17.dp),
            )
        }
        Box(Modifier.graphicsLayer { translationX = dx.floatValue }) { content() }
    }
}

internal suspend fun copyToCache(context: Context, uri: Uri): File = withContext(Dispatchers.IO) {
    var name = "file"
    context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
        if (c.moveToFirst()) name = c.getString(0) ?: name
    }
    // The name goes out with the file (WhatsApp, Telegram and Discord show it): only what can't
    // be in a file name is replaced, accents and other scripts are kept.
    val clean = Regex("[/\\\\:*?\"<>|\\p{Cntrl}]").replace(name, "_").trim().trimStart('.')
        .ifEmpty { "file" }
        .let { base ->
            if (base.contains('.')) base
            else {
                val ext = android.webkit.MimeTypeMap.getSingleton().getExtensionFromMimeType(context.contentResolver.getType(uri).orEmpty())
                if (ext.isNullOrEmpty()) base else "$base.$ext"
            }
        }
    // A folder of its own per file: two files of one name never overwrite each other, and the
    // name the recipient sees stays the file's own (not prefixed with a time and an ID).
    val dir = File(File(context.cacheDir, "outgoing"), "${System.currentTimeMillis()}-${java.util.UUID.randomUUID().toString().take(8)}").apply { mkdirs() }
    val out = File(dir, clean)
    context.contentResolver.openInputStream(uri)!!.use { input -> out.outputStream().use { input.copyTo(it) } }
    out
}

/** Picks the chat to forward a message to: every chat of every network, with a search. */
@Composable
private fun ForwardDialog(repo: Repo, close: () -> Unit, pick: (String) -> Unit) {
    var rooms by remember { mutableStateOf<List<app.omnichat.Room>>(emptyList()) }
    var query by remember { mutableStateOf("") }
    LaunchedEffect(Unit) { rooms = runCatching { repo.rooms(archived = false) }.getOrDefault(emptyList()) }
    MosaikSheet(title = tr("Forward to…"), onDismiss = close) { sheet ->
        SheetCard { SheetField(query, { query = it }, tr("Search")) }
        val shown = rooms.filter { query.isBlank() || it.name.contains(query.trim(), ignoreCase = true) }
        if (shown.isNotEmpty()) SheetCard {
            androidx.compose.foundation.lazy.LazyColumn(Modifier.heightIn(max = 420.dp)) {
                items(shown.size, key = { shown[it].id }) { i ->
                    val r = shown[i]
                    Column {
                        if (i > 0) IosInsetDivider(startIndent = 62.dp)
                        IosSettingsRow(
                            title = r.name, subtitle = Networks.name(r.network),
                            leading = { Avatar(repo, r.name, r.avatar, r.network, 36.dp) },
                            showChevron = false, titleMaxLines = 1, subtitleMaxLines = 1,
                            onClick = { sheet.close { pick(r.id) } },
                        )
                    }
                }
            }
        }
    }
}


/** "online", "last seen today at 14:05", "last seen yesterday at ...", or null when unknown. */
internal fun presenceText(json: String): String? {
    val o = runCatching { org.json.JSONObject(json) }.getOrNull() ?: return null
    if (!o.has("online")) return null
    if (o.optBoolean("online")) return tr("online")
    val ts = o.optLong("last_seen")
    if (ts <= 0) return null
    val then = java.util.Calendar.getInstance().apply { timeInMillis = ts }
    val now = java.util.Calendar.getInstance()
    val time = java.text.DateFormat.getTimeInstance(java.text.DateFormat.SHORT).format(java.util.Date(ts))
    val days = ((now.timeInMillis - ts) / 86_400_000L).toInt()
    val sameDay = now.get(java.util.Calendar.YEAR) == then.get(java.util.Calendar.YEAR) && now.get(java.util.Calendar.DAY_OF_YEAR) == then.get(java.util.Calendar.DAY_OF_YEAR)
    return when {
        sameDay -> tr("last seen today at %1\$s", time)
        days <= 1 -> tr("last seen yesterday at %1\$s", time)
        days < 7 -> tr("last seen %1\$s at %2\$s", java.text.SimpleDateFormat("EEEE", java.util.Locale.getDefault()).format(java.util.Date(ts)), time)
        else -> tr("last seen %1\$s", java.text.DateFormat.getDateInstance(java.text.DateFormat.MEDIUM).format(java.util.Date(ts)))
    }
}

/** One option in the chat attachment bottom sheet. */
private data class AttachOption(
    val label: String,
    val icon: androidx.compose.ui.graphics.vector.ImageVector,
    val color: Color,
    val onClick: () -> Unit,
)

/** One entry of a message's long-press menu; [waBar]: an icon in WhatsApp's selection bar. */
class MsgAction(
    val label: String, val icon: androidx.compose.ui.graphics.vector.ImageVector,
    val danger: Boolean = false, val waBar: Boolean = false, val run: () -> Unit,
)

/** Each app's quick reactions, in its order. */
private fun reactionsFor(app: String) = when (app) {
    "whatsapp" -> listOf("👍", "❤️", "😂", "😮", "😢", "🙏")
    "instagram" -> listOf("❤️", "😂", "😮", "😢", "😡", "👍")
    "signal" -> listOf("❤️", "👍", "👎", "😂", "😮", "😢")
    "telegram" -> listOf("👍", "❤️", "🔥", "🥰", "👏", "😁")
    // Snapchat's own quick reactions (Snapchat Web shows these first).
    "snapchat" -> listOf("❤️", "😂", "🔥", "👍", "👎")
    "discord" -> listOf("👍", "❤️", "😂", "🔥", "😮", "😢")
    else -> listOf("❤️", "😂", "👍", "😮", "😢", "🙏")
}

/** The row of reactions, with the one already given ringed, and "+" for any emoji. */
@Composable
private fun ReactionPill(emoji: List<String>, msg: Message, react: (String) -> Unit, more: () -> Unit) {
    val skin = LocalSkin.current
    Row(
        Modifier.shadow(8.dp, RoundedCornerShape(50)).clip(RoundedCornerShape(50)).background(skin.surfaceHigh).padding(horizontal = 6.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        emoji.forEach { e ->
            val given = msg.reactions.any { it.key == e && it.mine }
            Box(
                Modifier.size(46.dp).clip(CircleShape).background(if (given) skin.textDim.copy(alpha = 0.3f) else Color.Transparent).clickable { react(e) },
                contentAlignment = Alignment.Center,
            ) { Text(e, fontSize = 26.sp) }
        }
        Box(Modifier.size(46.dp).clip(CircleShape).clickable(onClick = more), contentAlignment = Alignment.Center) {
            if (skin.id == "signal") Text("•••", color = skin.text, fontWeight = FontWeight.Bold)
            else Icon(Icons.Default.Add, contentDescription = tr("More reactions"), tint = skin.textDim)
        }
    }
}

/** WhatsApp: the reactions float above the selected message. */
@Composable
private fun WhatsAppReactions(emoji: List<String>, msg: Message, mine: Boolean, react: (String) -> Unit, more: () -> Unit) {
    Box(Modifier.fillMaxWidth().height(0.dp)) {
        androidx.compose.ui.window.Popup(
            alignment = if (mine) Alignment.TopEnd else Alignment.TopStart,
            offset = androidx.compose.ui.unit.IntOffset(0, with(androidx.compose.ui.platform.LocalDensity.current) { (-58).dp.roundToPx() }),
        ) {
            Box(Modifier.padding(horizontal = 10.dp)) { ReactionPill(emoji, msg, react, more) }
        }
    }
}

/**
 * Instagram, Signal and the others: the chat dims, the message stays in view with the
 * reactions above it and the menu below (the time on top, then each action with its icon).
 */
@Composable
private fun MessageMenu(
    msg: Message, actions: List<MsgAction>, reactions: List<String>,
    react: (String) -> Unit, more: () -> Unit, dismiss: () -> Unit,
    /** A line about the message above its actions (Snapchat: who saved it in the chat). */
    note: String? = null,
    bubble: @Composable () -> Unit,
) {
    val skin = LocalSkin.current
    androidx.compose.ui.window.Dialog(
        onDismissRequest = dismiss,
        properties = androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        Box(
            Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.55f))
                .clickable(interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() }, indication = null, onClick = dismiss)
                .systemBarsPadding().padding(horizontal = 8.dp),
            contentAlignment = Alignment.Center,
        ) {
            Column(
                Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
                horizontalAlignment = if (msg.mine) Alignment.End else Alignment.Start,
            ) {
                if (reactions.isNotEmpty()) {
                    Box(Modifier.padding(horizontal = 4.dp)) { ReactionPill(reactions, msg, react, more) }
                    Spacer(Modifier.height(10.dp))
                }
                Box(Modifier.heightIn(max = 260.dp).clipToBounds()) { bubble() }
                Spacer(Modifier.height(10.dp))
                if (skin.id.isEmpty()) {
                    Box(Modifier.padding(horizontal = 10.dp).width(260.dp)) {
                        IosGroupedCard(
                            modifier = Modifier
                                .shadow(14.dp, RoundedCornerShape(16.dp), ambientColor = Color.Black.copy(alpha = 0.3f), spotColor = Color.Black.copy(alpha = 0.3f))
                                .border(0.5.dp, AppleColors.glassBorder(skin.dark), RoundedCornerShape(16.dp)),
                            dark = skin.dark,
                            cornerRadius = 16.dp,
                        ) {
                            if (note != null) {
                                MenuNote(note, skin.textDim, Modifier.padding(horizontal = 16.dp, vertical = 10.dp))
                                IosInsetDivider(startIndent = 16.dp, dark = skin.dark)
                            }
                            actions.forEachIndexed { idx, a ->
                                val tint = if (a.danger) AppleColors.iosRed(skin.dark) else skin.text
                                Row(
                                    Modifier.fillMaxWidth()
                                        .clickable { dismiss(); a.run() }
                                        .padding(horizontal = 16.dp, vertical = 12.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Text(a.label, color = tint, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
                                    Spacer(Modifier.width(12.dp))
                                    Icon(a.icon, contentDescription = null, tint = tint, modifier = Modifier.size(20.dp))
                                }
                                if (idx < actions.lastIndex) IosInsetDivider(startIndent = 16.dp, dark = skin.dark)
                            }
                        }
                    }
                } else {
                    Column(
                        Modifier.padding(horizontal = 10.dp).width(260.dp).shadow(8.dp, RoundedCornerShape(22.dp))
                            .clip(RoundedCornerShape(22.dp)).background(if (skin.dark) Color(0xFF26282C) else Color.White).padding(vertical = 8.dp),
                    ) {
                        if (skin.list == ListStyle.INSTAGRAM) Text(
                            igTimeLabel(msg.ts), color = skin.textDim, style = MaterialTheme.typography.labelLarge,
                            modifier = Modifier.padding(horizontal = 22.dp, vertical = 8.dp),
                        )
                        if (note != null) MenuNote(note, skin.textDim, Modifier.padding(horizontal = 22.dp, vertical = 8.dp))
                        actions.forEach { a ->
                            val tint = if (a.danger) Color(0xFFED4956) else skin.text
                            Row(
                                Modifier.fillMaxWidth().clickable { dismiss(); a.run() }.padding(horizontal = 20.dp, vertical = 13.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Icon(a.icon, contentDescription = null, tint = tint, modifier = Modifier.size(24.dp))
                                Spacer(Modifier.width(16.dp))
                                Text(a.label, color = tint, style = MaterialTheme.typography.bodyLarge)
                            }
                        }
                    }
                }
            }
        }
    }
}

/** A small grey line with a bookmark at the top of a message's menu ("Saved by Emma"). */
@Composable
private fun MenuNote(text: String, color: Color, modifier: Modifier) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Filled.Bookmark, contentDescription = null, tint = color, modifier = Modifier.size(14.dp))
        Spacer(Modifier.width(6.dp))
        Text(text, color = color, style = MaterialTheme.typography.labelLarge)
    }
}

/** The mention being typed before the cursor: where its "@" is and the letters after it. */
internal fun mentionAt(text: String, cursor: Int): Pair<Int, String>? {
    if (cursor < 1 || cursor > text.length) return null
    val at = text.lastIndexOf('@', cursor - 1)
    if (at < 0 || (at > 0 && !text[at - 1].isWhitespace())) return null
    val q = text.substring(at + 1, cursor)
    if (q.length > 30 || q.startsWith(" ") || q.contains('\n') || q.contains("  ") || q.contains('@')) return null
    return at to q
}

/** Whether a name answers what was typed after "@" (any word's start, accents ignored). */
internal fun mentionMatches(name: String, typed: String): Boolean {
    if (typed.isEmpty()) return true
    fun plain(s: String) = java.text.Normalizer.normalize(s, java.text.Normalizer.Form.NFD).replace(Regex("\\p{Mn}+"), "").lowercase()
    val n = plain(name)
    val q = plain(typed)
    return n.startsWith(q) || n.split(' ', '_', '-', '.').any { it.startsWith(q) }
}

/**
 * Snapchat's authentic composer (matching stock Snapchat):
 * - Left: white circular Camera button to take/pick and send a Snap (with timer selector)
 * - Middle: outlined "Send a Chat" pill with embedded hold-to-record voice note mic
 * - Right: Emoji + Gallery (inline chat photo/video), or Snap-blue Send button (hold to schedule).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SnapComposer(
    shareDraft: Boolean,
    quoting: Message?,
    canSend: Boolean,
    recording: Boolean,
    recordingContent: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit,
    field: @Composable (Modifier) -> Unit,
    mic: @Composable () -> Unit,
    emoji: @Composable () -> Unit,
    onCamera: () -> Unit,
    onGallery: () -> Unit,
    closeQuote: () -> Unit,
    share: () -> Unit,
    send: () -> Unit,
    schedule: () -> Unit,
) {
    val skin = LocalSkin.current
    Column {
        if (shareDraft) {
            Text(tr("Choose the recipient and send your draft in Snapchat."),
                style = MaterialTheme.typography.bodySmall, color = skin.textDim,
                modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 6.dp))
        }
        if (quoting != null && !recording) Box(Modifier.padding(horizontal = 8.dp)) {
            QuoteInComposer(
                title = if (quoting.mine) tr("ME") else quoting.senderName.ifEmpty { tr("Unknown") }.uppercase(),
                text = quoting.preview(),
                close = closeQuote,
            )
        }
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            if (!shareDraft && !recording) {
                Box(
                    Modifier.size(40.dp).clip(CircleShape).background(Color.White)
                        .clickable(onClick = onCamera),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Outlined.PhotoCamera, contentDescription = tr("Send a Snap"), tint = Color.Black, modifier = Modifier.size(22.dp))
                }
            }
            Row(
                Modifier.weight(1f)
                    .clip(RoundedCornerShape(50))
                    .border(1.dp, skin.textDim.copy(alpha = 0.65f), RoundedCornerShape(50))
                    .padding(start = 14.dp, end = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (recording) recordingContent()
                else field(Modifier.weight(1f))
                if (!shareDraft && !canSend) mic()
            }
            if (shareDraft) {
                TextButton(enabled = canSend, onClick = share) { Text(tr("Continue in Snapchat")) }
            } else if (canSend) {
                Box(
                    Modifier.size(40.dp).clip(CircleShape).background(SnapBlue)
                        .combinedClickable(onClick = send, onLongClick = schedule),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.AutoMirrored.Filled.Send, contentDescription = tr("Send"), tint = Color.White, modifier = Modifier.size(20.dp))
                }
            } else if (!recording) {
                emoji()
                IconButton(onClick = onGallery, modifier = Modifier.size(40.dp)) {
                    Icon(Icons.Outlined.Image, contentDescription = tr("Gallery"), tint = skin.text)
                }
            }
        }
    }
}

/** Preview and timer picker before sending a Snapchat Snap (`0` = unlimited, `1..10` = seconds). */
@Composable
private fun SnapSendDialog(
    file: java.io.File,
    onDismiss: () -> Unit,
    onSendSnap: (Int) -> Unit,
    onSendInChat: () -> Unit,
) {
    val isVideo = file.extension.lowercase() in setOf("mp4", "mov", "3gp", "webm", "m4v")
    var timer by remember(file) { mutableStateOf(0) } // 0 = unlimited
    var preview by remember(file) { mutableStateOf<androidx.compose.ui.graphics.ImageBitmap?>(null) }
    LaunchedEffect(file) {
        if (!isVideo) preview = loadBitmap(file.absolutePath, 1024)
    }
    val skin = LocalSkin.current
    val haptics = rememberHaptics()
    MosaikSheet(title = tr("Send a Snap"), onDismiss = onDismiss) { sheet ->
        Column(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(top = 14.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp), horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            preview?.let { bmp ->
                androidx.compose.foundation.Image(
                    bmp, contentDescription = null,
                    modifier = Modifier.fillMaxWidth().heightIn(max = 260.dp).clip(RoundedCornerShape(14.dp)),
                    contentScale = ContentScale.Crop,
                )
            } ?: Row(verticalAlignment = Alignment.CenterVertically) {
                Icon(
                    if (isVideo) Icons.Default.Videocam else Icons.Default.PhotoCamera, contentDescription = null,
                    tint = skin.text, modifier = Modifier.size(16.dp),
                )
                Spacer(Modifier.width(6.dp))
                Text(file.name, style = MaterialTheme.typography.bodyMedium, color = skin.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (!isVideo) {
                Text(tr("Timer"), style = MaterialTheme.typography.labelMedium, color = skin.textDim)
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    listOf(0, 1, 3, 5, 7, 10).forEach { secs ->
                        val selected = timer == secs
                        Box(
                            Modifier.weight(1f).clip(RoundedCornerShape(10.dp))
                                .background(if (selected) SnapBlue else AppleColors.card(skin.dark))
                                .clickable { haptics.tick(); timer = secs }
                                .padding(vertical = 8.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                if (secs == 0) "∞" else "${secs}s",
                                color = if (selected) Color.White else skin.text,
                                fontWeight = if (selected) FontWeight.Bold else FontWeight.Medium,
                                style = MaterialTheme.typography.labelMedium,
                            )
                        }
                    }
                }
            }
        }
        Box(
            Modifier.fillMaxWidth().padding(horizontal = 16.dp).padding(top = 16.dp).height(50.dp)
                .clip(RoundedCornerShape(14.dp)).background(SnapBlue)
                .clickable { haptics.confirm(); sheet.close { onSendSnap(timer) } },
            contentAlignment = Alignment.Center,
        ) { Text(tr("Send Snap"), color = Color.White, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyLarge) }
        SheetButton(tr("Send in chat"), onClick = { sheet.close { onSendInChat() } }, primary = false)
    }
}

/**
 * A sent message's info (WhatsApp): when it was read and received, per person in a group,
 * as in WhatsApp's own "Info".
 */
@Composable
private fun MessageInfoDialog(repo: Repo, roomId: String, msg: Message, isGroup: Boolean, close: () -> Unit) {
    val skin = LocalSkin.current
    var info by remember(msg.id) { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(msg.id) { info = runCatching { repo.messageInfo(roomId, msg.id) }.getOrNull() ?: JSONObject() }
    fun whenOf(ts: Long): String {
        if (ts <= 0) return ""
        val day = java.text.DateFormat.getDateInstance(java.text.DateFormat.MEDIUM).format(java.util.Date(ts))
        return if (formatTime(ts) == clockTime(ts)) clockTime(ts) else tr("%1\$s at %2\$s", day, clockTime(ts))
    }
    MosaikSheet(title = tr("Message info"), onDismiss = close) { sheet ->
        val o = info
        if (o == null) {
            SheetCard { SkeletonRows(rows = 3, avatar = 0.dp) }
        } else SheetCard {
            val rows = o.optJSONArray("receipts")?.let { a -> (0 until a.length()).map { a.getJSONObject(it) } }.orEmpty()
            Column(
                Modifier.heightIn(max = 480.dp).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                listOf("played" to tr("Played"), "read" to tr("Read"), "delivered" to tr("Delivered")).forEach { (kind, label) ->
                    val ofKind = rows.filter { it.optString("kind") == kind }
                    if (kind == "played" && ofKind.isEmpty()) return@forEach
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(label, color = skin.text, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.titleSmall)
                        if (ofKind.isEmpty()) {
                            val known = (kind == "read" && msg.read) || (kind == "delivered" && (msg.read || msg.status in setOf("delivered", "read")))
                            Text(if (known) tr("Yes (time not known: sent before this version)") else "—", color = skin.textDim, style = MaterialTheme.typography.bodyMedium)
                        } else if (!isGroup) {
                            Text(whenOf(ofKind.first().optLong("ts")), color = skin.textDim, style = MaterialTheme.typography.bodyMedium)
                        } else ofKind.forEach { r ->
                            Row(Modifier.fillMaxWidth()) {
                                Text(r.optString("name").ifEmpty { tr("Someone") }, color = skin.text, style = MaterialTheme.typography.bodyMedium,
                                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                Text(whenOf(r.optLong("ts")), color = skin.textDim, style = MaterialTheme.typography.bodyMedium)
                            }
                        }
                    }
                }
                val sent = o.optLong("sent")
                if (sent > 0) Text(tr("Sent %1\$s", whenOf(sent)), color = skin.textDim, style = MaterialTheme.typography.bodySmall)
            }
        }
        SheetButton(tr("OK"), onClick = { sheet.close() })
    }
}

/** [PickFiles]' input: any file, or photos and videos only (a chat that takes no files). */
private const val ANY_FILE = "*/*"
private const val PHOTO_OR_VIDEO = "image/*|video/*"

/** Picks files; with [PHOTO_OR_VIDEO], photos and videos only. */
private class PickFiles : ActivityResultContracts.GetMultipleContents() {
    override fun createIntent(context: android.content.Context, input: String): android.content.Intent {
        if (input != PHOTO_OR_VIDEO) return super.createIntent(context, input)
        return super.createIntent(context, "*/*").putExtra(android.content.Intent.EXTRA_MIME_TYPES, arrayOf("image/*", "video/*"))
    }
}

/** The spring the chat's messages move with when one comes in (placement and entrance alike). */
private const val LIST_DAMPING = 0.88f
private const val LIST_STIFFNESS = 380f
