package app.omnichat.ui

import androidx.compose.foundation.*
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.Member
import app.omnichat.Message
import app.omnichat.Reaction
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.launch

internal val LocalParticipants = compositionLocalOf<Map<String, Member>> { emptyMap() }
internal val LocalShowMember = compositionLocalOf<((String, String) -> Unit)?> { null }

private fun isSelf(id: String, member: Member?, me: Boolean) =
    me || member?.me == true || id == "@me:omni.local" || id == "me"

private fun String.isPlaceholder() =
    isBlank() || this == "null" || this == tr("Someone") || this == tr("Unknown") || endsWith(":omni.local")

// An event can carry a name the roster hasn't received yet. Never display a bridge ID as a name.
internal fun participantLabel(id: String, member: Member?, fallback: String, me: Boolean): String {
    if (isSelf(id, member, me)) return tr("You")
    return sequenceOf(member?.name.orEmpty(), fallback).map { it.trim() }
        .firstOrNull { !it.isPlaceholder() && it != id }
        ?: member?.identifiers?.firstNotNullOfOrNull(::displayIdentifier)
        ?: tr("Unknown")
}

private fun displayIdentifier(raw: String): String? = raw.trim()
    .takeUnless { it.isPlaceholder() || it.substringAfter(':').isBlank() }
    ?.let(::prettyIdentifier)?.trim()?.takeUnless { it.isPlaceholder() }

internal fun canOpenParticipant(id: String, member: Member?, label: String, me: Boolean): Boolean =
    id.isNotBlank() && id != "null" && !isSelf(id, member, me) && (!label.isPlaceholder() || !member?.avatar.isNullOrBlank())

internal fun recentMemberMessages(messages: List<Message>, id: String): List<Message> {
    if (id.isBlank()) return emptyList()
    return messages.asSequence().filter {
        it.id.isNotBlank() && it.sender == id && !it.redacted && !it.deleted &&
            it.msgType == "m.text" && it.viewOnce() == null && it.body.isNotBlank()
    }.sortedByDescending { it.ts }.take(5).toList()
}

@Composable
internal fun ParticipantRow(repo: Repo, id: String, fallback: String, me: Boolean, close: () -> Unit) {
    val member = LocalParticipants.current[id]
    val label = participantLabel(id, member, fallback, me)
    val show = LocalShowMember.current?.takeIf { canOpenParticipant(id, member, label, me) }
    val action = if (show == null) Modifier else Modifier.clickable(role = Role.Button, onClickLabel = tr("View profile")) {
        close()
        show(id, label)
    }
    Row(Modifier.fillMaxWidth().then(action).heightIn(min = 48.dp).padding(vertical = 7.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.clearAndSetSemantics {}) { Avatar(repo, label, member?.avatar.orEmpty(), "", 34.dp) }
        Text(label, Modifier.weight(1f).padding(start = 12.dp), color = LocalSkin.current.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (show != null) Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, contentDescription = null, tint = LocalSkin.current.textDim)
    }
}

@Composable
internal fun ReactionMembers(repo: Repo, reactions: List<Reaction>, close: () -> Unit) {
    MosaikSheet(title = tr("Reactions"), onDismiss = close) {
        SheetCard {
            LazyColumn(Modifier.heightIn(max = 480.dp), contentPadding = PaddingValues(16.dp)) {
                reactions.forEach { reaction ->
                    item {
                        Row(Modifier.semantics(mergeDescendants = true) { heading() }, verticalAlignment = Alignment.CenterVertically) {
                            ReactionEmoji(repo, reaction.key, 24.dp, 20f)
                            Text("${reaction.count}", Modifier.padding(start = 8.dp), color = LocalSkin.current.textDim)
                        }
                    }
                    itemsIndexed(reaction.senders) { index, id ->
                        val mine = reaction.mine && reaction.myEvent.isNotBlank() && reaction.events.getOrNull(index) == reaction.myEvent
                        ParticipantRow(repo, id, "", mine, close)
                    }
                }
            }
        }
    }
}

// A short sheet has no partial anchor. Observe a deliberate upward swipe even on the handle,
// without consuming taps or taking the drag away from Material's scrolling and dismissal.
private fun Modifier.onProfileSwipe(open: () -> Unit) = pointerInput(Unit) {
    val threshold = maxOf(32.dp.toPx(), viewConfiguration.touchSlop * 2)
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
        var dx = 0f
        var dy = 0f
        while (true) {
            val change = awaitPointerEvent(PointerEventPass.Initial).changes.singleOrNull() ?: break
            if (change.id != down.id || !change.pressed) break
            val movement = change.position - change.previousPosition
            dx += movement.x
            dy += movement.y
            if (dy > viewConfiguration.touchSlop || kotlin.math.abs(dx) > threshold) break
            if (dy <= -threshold) {
                open()
                break
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun MemberSheet(
    repo: Repo, roomId: String, network: String, member: Member, openRoom: (String) -> Unit, close: () -> Unit,
    canMessage: Boolean = true, remove: (() -> Unit)? = null, messages: List<Message> = emptyList(), jump: ((String) -> Unit)? = null,
): Unit = key(roomId, member.userId) {
    val skin = LocalSkin.current
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = false)
    val scope = rememberCoroutineScope()
    var photo by remember { mutableStateOf(false) }
    var full by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val label = participantLabel(member.userId, member, "", member.me)
    val canAct = !label.isPlaceholder() && canOpenParticipant(member.userId, member, label, member.me)
    val ig = instagramUsername(member.identifiers).takeIf { network == "instagram" }
    val tt = tiktokUsername(member.identifiers).takeIf { network == "tiktok" }
    val hasProfile = !ig.isNullOrBlank() || !tt.isNullOrBlank()
    var expanded by remember { mutableStateOf(false) }
    LaunchedEffect(expanded) { if (expanded) state.expand() }
    val recent = remember(messages, member.userId) { recentMemberMessages(messages, member.userId) }
    ModalBottomSheet(
        onDismissRequest = close, sheetState = state, containerColor = skin.surface,
        modifier = if (hasProfile && !expanded) Modifier.onProfileSwipe { expanded = true } else Modifier,
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 22.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                val photoAction = if (member.avatar.isBlank()) Modifier.clearAndSetSemantics {} else Modifier
                    .clickable(role = Role.Button) { photo = true }
                    .clearAndSetSemantics { contentDescription = tr("View profile photo") }
                Box(photoAction) { Avatar(repo, label, member.avatar, "", 72.dp) }
                Column(Modifier.weight(1f).padding(start = 16.dp)) {
                    Text(label, Modifier.semantics { heading() }, style = MaterialTheme.typography.titleLarge, color = skin.text, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    Text(app.omnichat.Networks.name(network), color = skin.textDim)
                }
                SheetCloseButton { close() }
            }
            if (canMessage && canAct) {
                Button(modifier = Modifier.fillMaxWidth(), enabled = !busy, onClick = {
                    busy = true
                    error = null
                    scope.launch {
                        runCatching { repo.startChatFrom(roomId, network, member.userId) }
                            .onSuccess { close(); openRoom(it) }
                            .onFailure { error = it.shown ?: tr("It didn't work") }
                        busy = false
                    }
                }) {
                    if (busy) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                    else Text(tr("Message %1\$s", label), maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            member.identifiers.mapNotNull(::displayIdentifier).distinct().filterNot { it == label }.forEach { Text(it, color = skin.text) }
            if (hasProfile) {
                if (!expanded) {
                    TextButton(onClick = { expanded = true }, modifier = Modifier.fillMaxWidth()) {
                        Icon(Icons.Filled.KeyboardArrowUp, contentDescription = null)
                        Text(tr("View profile"))
                    }
                } else if (!ig.isNullOrBlank()) {
                    val login by produceState<String?>(null, roomId) { value = runCatching { repo.room(roomId)?.loginId }.getOrNull().orEmpty() }
                    when {
                        login == null -> Text(tr("Loading…"), color = skin.textDim)
                        login.isNullOrBlank() -> Text(tr("It didn't work"), color = skin.textDim)
                        else -> InstagramProfileSection(repo.asIgAccount(login.orEmpty()), ig) { full = it }
                    }
                } else if (!tt.isNullOrBlank()) TikTokProfileSection(repo, tt) { full = it }
            }
            if (recent.isNotEmpty() && jump != null) {
                Text(tr("Recent messages"), style = MaterialTheme.typography.titleSmall, color = skin.textDim)
                recent.forEach { message ->
                    Column(Modifier.fillMaxWidth().clickable(role = Role.Button) { close(); jump(message.id) }.heightIn(min = 48.dp).padding(vertical = 6.dp)) {
                        Text(message.body, color = skin.text, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        Text(formatTime(message.ts), color = skin.textDim, style = MaterialTheme.typography.labelSmall)
                    }
                }
            }
            if (remove != null && canAct) TextButton(onClick = { close(); remove() }) {
                Text(tr("Remove from group"), color = MaterialTheme.colorScheme.error)
            }
        }
    }
    if (photo) ProfilePhotoViewer(repo, ProfilePhoto(member.avatar, network, roomId, member.takeIf { it.userId.isNotBlank() })) { photo = false }
    full?.let { PhotoViewer(repo, it) { full = null } }
}
