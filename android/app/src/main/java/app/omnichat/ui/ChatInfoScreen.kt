package app.omnichat.ui

import app.omnichat.shown
import app.omnichat.tr
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.collectAsState
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import app.omnichat.calledName
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.LinkOff
import androidx.compose.material.icons.filled.ChatBubble
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Person
import androidx.compose.material.icons.filled.PersonRemove
import androidx.compose.material.icons.filled.Photo
import androidx.compose.material.icons.filled.Timer
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material.icons.filled.TimerOff
import androidx.compose.material.icons.filled.Circle
import androidx.compose.material.icons.filled.FiberManualRecord
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.PanTool
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.Member
import app.omnichat.Networks
import app.omnichat.OmniApp
import app.omnichat.Repo
import app.omnichat.RoomInfo
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch

/** "tel:+33612345678" → "+33 6 12 34 56 78"-ish readable labels for a contact's identifiers. */
fun prettyIdentifier(id: String): String = when {
    id.startsWith("tel:") -> id.removePrefix("tel:")
    id.contains(":") -> {
        val (kind, value) = id.split(":", limit = 2)
        if (kind in setOf("instagram", "facebook", "twitter", "telegram", "signal", "tiktok")) tr("@%1\$s", value) else value
    }
    else -> id
}

/**
 * The info page of a chat, like the official apps': big photo (tap to view full screen),
 * name and identifiers, description, community, members, and the actions the network
 * allows (rename, photo, add or remove people, mute, disappearing messages, block, leave,
 * delete).
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun ChatInfoScreen(
    repo: Repo, roomId: String, back: () -> Unit, openRoom: (String) -> Unit, openInfo: (String) -> Unit,
    openGallery: () -> Unit = {}, openStarred: () -> Unit = {},
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var info by remember { mutableStateOf<RoomInfo?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var viewPhoto by remember { mutableStateOf<String?>(null) }
    var editing by remember { mutableStateOf<String?>(null) } // "name" | "topic"
    var confirm by remember { mutableStateOf<Pair<String, suspend () -> Unit>?>(null) }
    var addMember by remember { mutableStateOf(false) }
    var memberMenu by remember { mutableStateOf<Member?>(null) }
    var disappearDialog by remember { mutableStateOf(false) }
    var exportDialog by remember { mutableStateOf(false) }
    var searching by remember { mutableStateOf(false) }
    var chatSettings by remember { mutableStateOf(false) }
    var muting by remember { mutableStateOf(false) }
    if (searching) ChatSearchDialog(repo, roomId, close = { searching = false }) { hit -> searching = false; ChatJump.set(roomId, hit.eventId); back() }
    var igProfile by remember { mutableStateOf<String?>(null) }
    // An Instagram chat's profiles act as the chat's own account (several accounts).
    var chatLogin by remember(roomId) { mutableStateOf<String?>(null) }
    LaunchedEffect(roomId) { chatLogin = runCatching { repo.room(roomId)?.loginId }.getOrNull().orEmpty() }
    val igRepo = if (info?.network == "instagram") repo.asIgAccount(chatLogin.orEmpty()) else repo
    var ttProfile by remember { mutableStateOf<String?>(null) }
    var linkPicker by remember { mutableStateOf(false) }
    // Telegram: a forum's new topic (its name being typed), a group's invite link.
    var newTopic by remember { mutableStateOf<String?>(null) }
    var inviteLink by remember { mutableStateOf<String?>(null) }
    var allRoomsForLink by remember { mutableStateOf<List<app.omnichat.Room>>(emptyList()) }
    val unifiedVer by app.omnichat.UnifiedContacts.version.collectAsState()
    // Accounts by network, to tell which account a chat to link is on when there are several.
    var accountNames by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    LaunchedEffect(roomId, unifiedVer) {
        allRoomsForLink = runCatching { repo.rooms() }.getOrDefault(emptyList())
        accountNames = runCatching { repo.networks() }.getOrDefault(emptyList()).filter { it.logins.size > 1 }
            .flatMap { n -> n.logins.map { "${n.id}/${it.id}" to tr(it.name).ifEmpty { it.id } } }.toMap()
    }
    fun accountLabel(r: app.omnichat.Room): String =
        accountNames["${r.network}/${r.loginId}"]?.let { tr("%1\$s · %2\$s", Networks.name(r.network), it) } ?: Networks.name(r.network)

    suspend fun reload() {
        info = runCatching { repo.roomInfo(roomId) }.onFailure { error = it.shown }.getOrNull()
    }
    fun act(block: suspend () -> Unit) {
        scope.launch { runCatching { block() }.onFailure { error = it.shown }; reload() }
    }
    LaunchedEffect(roomId) {
        reload()
        OmniApp.instance.changes.filter { it.roomId == roomId && (it.kind == "room" || it.kind == "member") }.collect { reload() }
    }
    var cropping by remember { mutableStateOf<android.net.Uri?>(null) }
    val pickPhoto = rememberLauncherForActivityResult(ActivityResultContracts.GetContent()) { uri -> cropping = uri }
    cropping?.let { uri ->
        AvatarCropDialog(uri, close = { cropping = null }) { path -> cropping = null; act { repo.setRoomAvatar(roomId, path) } }
    }

    LargeTitlePage(
        title = if (info?.isDm == true) tr("Contact info") else tr("Group info"),
        back = back,
        grouped = false,
    ) {
        val i = info
        if (i == null) {
            // Still loading: the grey outline of a profile (or what went wrong).
            item(key = "loading") {
                if (error != null) Text(error ?: "", textAlign = TextAlign.Center, modifier = Modifier.fillMaxWidth().padding(24.dp))
                else SkeletonProfile()
            }
            return@LargeTitlePage
        }
        val photo = i.other?.avatar?.ifEmpty { null } ?: i.avatar
        run {
            item {
                Column(Modifier.fillMaxWidth().padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    Box(Modifier.clickable(enabled = photo.isNotEmpty()) { viewPhoto = photo }) {
                        Avatar(repo, i.other?.name ?: i.name, photo, i.network, 120.dp)
                    }
                    Spacer(Modifier.height(12.dp))
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(i.other?.name ?: i.name, style = MaterialTheme.typography.headlineSmall, textAlign = TextAlign.Center)
                        if (!i.isDm && i.caps.rename) IconButton(onClick = { editing = "name" }) { Icon(Icons.Default.Edit, contentDescription = tr("Rename")) }
                    }
                    i.other?.identifiers?.forEach { Text(prettyIdentifier(it), style = MaterialTheme.typography.bodyLarge) }
                    Text(
                        Networks.name(i.network) + if (!i.isDm) " · " + tr("%1\$s members", i.members.count { it.membership == "join" }) else "",
                        style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    if (!i.isDm && i.caps.avatar) TextButton(onClick = { pickPhoto.launch("image/*") }) { Text(tr("Change group photo")) }
                }
            }
            val igUser = if (i.isDm) instagramUsername(i.other?.identifiers.orEmpty()) else null
            // Shown once the chat's account is known (not first read as another account).
            if (igUser != null && (i.network != "instagram" || chatLogin != null)) item { InstagramProfileSection(igRepo, igUser) { viewPhoto = it } }
            val ttUser = if (i.isDm) tiktokUsername(i.other?.identifiers.orEmpty()) else null
            if (ttUser != null) item { TikTokProfileSection(repo, ttUser) { viewPhoto = it } }
            if (!i.isDm && (i.topic.isNotEmpty() || i.caps.topic)) item {
                ListItem(
                    headlineContent = { Text(i.topic.ifEmpty { tr("Add a group description") }) },
                    supportingContent = { Text(tr("Description")) },
                    modifier = Modifier.clickable(enabled = i.caps.topic) { editing = "topic" },
                )
            }
            if (i.community.isNotEmpty()) item {
                ListItem(
                    headlineContent = { Text(i.community) },
                    supportingContent = { Text(if (i.network == "telegram") tr("Group") else tr("Community")) },
                    modifier = Modifier.clickable { openInfo(i.communityId) },
                )
            }
            if (i.caps.newTopic) {
                // A Telegram forum: its topics, and a new one.
                item {
                    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(tr("Topics"), style = MaterialTheme.typography.titleSmall, modifier = Modifier.weight(1f))
                        TextButton(onClick = { newTopic = "" }) { Text(tr("New topic")) }
                    }
                }
                items(i.children, key = { "c" + it.id }) { c ->
                    ListItem(
                        headlineContent = { Text(c.name) },
                        leadingContent = { Avatar(repo, c.name, c.avatar, c.network, 40.dp) },
                        modifier = Modifier.clickable { openRoom(c.id) },
                    )
                }
            } else if (i.children.isNotEmpty()) {
                item { SectionTitle(tr("Groups in this community")) }
                items(i.children, key = { "c" + it.id }) { c ->
                    ListItem(
                        headlineContent = { Text(c.name) },
                        leadingContent = { Avatar(repo, c.name, c.avatar, c.network, 40.dp) },
                        modifier = Modifier.clickable { openRoom(c.id) },
                    )
                }
            }
            item { HorizontalDivider() }
            item { ActivitySection(roomId, i.isDm, i.members.associate { it.userId to it.name }) }
            item { HorizontalDivider() }
            item {
                ListItem(
                    headlineContent = { Text(tr("Media, links and docs")) },
                    modifier = Modifier.clickable(onClick = openGallery),
                )
            }
            item {
                var noteRoom by remember { mutableStateOf<app.omnichat.Room?>(null) }
                LaunchedEffect(roomId) { noteRoom = runCatching { repo.room(roomId) }.getOrNull() }
                ContactNoteCard(noteRoom, roomId)
            }
            item {
                var sorting by remember { mutableStateOf(false) }
                var theRoom by remember { mutableStateOf<app.omnichat.Room?>(null) }
                LaunchedEffect(roomId) { theRoom = runCatching { repo.room(roomId) }.getOrNull() }
                val fv by app.omnichat.FolderStore.version.collectAsState()
                val ctx = androidx.compose.ui.platform.LocalContext.current
                val inFolders = remember(fv, theRoom) { theRoom?.let { r -> app.omnichat.FolderStore.folders(ctx).filter { f -> app.omnichat.FolderStore.members(ctx, f, listOf(r)).isNotEmpty() } }.orEmpty() }
                if (sorting) theRoom?.let { r -> ChatFoldersSheet(listOf(r)) { sorting = false } }
                ListItem(
                    headlineContent = { Text(tr("Folders")) },
                    supportingContent = if (inFolders.isEmpty()) null else ({ Text(inFolders.joinToString(" · ")) }),
                    modifier = Modifier.clickable { sorting = true },
                )
            }
            item {
                var choosing by remember { mutableStateOf(false) }
                if (choosing) BackgroundSheet(repo, roomId) { choosing = false }
                ListItem(
                    headlineContent = { Text(tr("Chat background")) },
                    modifier = Modifier.clickable { choosing = true },
                )
            }
            item {
                val locks by app.omnichat.Shield.version.collectAsState()
                val context = androidx.compose.ui.platform.LocalContext.current
                val on = remember(locks) { app.omnichat.Shield.isLocked(context, roomId) }
                // Locking needs Extra Privacy; taking a lock off never does (after the plan ended).
                fun lock(want: Boolean) = if (!want) app.omnichat.ui.setChatLock(context, roomId, false) else Upsell.gate(Upsell.Perk.SHIELD) { app.omnichat.ui.setChatLock(context, roomId, true) }
                ListItem(
                    headlineContent = { Text(tr("Lock this chat")) },
                    supportingContent = { Text(tr("Asks for your fingerprint; its messages don't show in the list or in notifications.")) },
                    trailingContent = { IosSwitch(on, { lock(it) }) },
                    modifier = Modifier.clickable { lock(!on) },
                )
            }
            item {
                ListItem(
                    headlineContent = { Text(tr("Starred messages")) },
                    modifier = Modifier.clickable(onClick = openStarred),
                )
            }
            item {
                ListItem(
                    headlineContent = { Text(tr("Search in this chat")) },
                    supportingContent = { Text(tr("Messages, captions and transcribed voice messages")) },
                    modifier = Modifier.clickable { searching = true },
                )
            }
            item {
                ListItem(
                    headlineContent = { Text(tr("Add to the home screen")) },
                    supportingContent = { Text(tr("A shortcut that opens this chat")) },
                    modifier = Modifier.clickable { scope.launch { app.omnichat.DirectShare.pin(context, repo, roomId).let { if (!it) error = tr("Your home screen doesn't take shortcuts.") } } },
                )
            }
            item {
                ListItem(
                    headlineContent = { Text(tr("Export chat")) },
                    supportingContent = { Text(tr("Text or ZIP with voice notes, by period or message range")) },
                    modifier = Modifier.clickable { exportDialog = true },
                )
            }
            item { HorizontalDivider() }
            item {
                // Muted for a while or for good, as WhatsApp offers it; where the network has a
                // mute of its own, its app is muted too (and a mute set there shows here).
                val net = Networks.name(i.network)
                val state = when {
                    !i.muted -> null
                    i.mutedUntil < 0 -> tr("Always")
                    else -> tr("Until %1\$s", formatTime(i.mutedUntil))
                }
                val where = if (app.omnichat.ChatMute.muteSynced(i.network)) tr("Also on %1\$s", net) else tr("In Mosaik only")
                ListItem(
                    headlineContent = { Text(tr("Mute notifications")) },
                    supportingContent = { Text(listOfNotNull(state, where).joinToString(" · ")) },
                    trailingContent = { IosSwitch(i.muted, { on -> if (on) muting = true else act { repo.setMuted(roomId, 0) } }) },
                    modifier = Modifier.clickable { muting = true },
                )
            }
            item {
                var room by remember { mutableStateOf<app.omnichat.Room?>(null) }
                LaunchedEffect(roomId, i) { room = runCatching { repo.room(roomId) }.getOrNull() }
                room?.let { r ->
                    val where = if (app.omnichat.ChatMute.archiveSynced(r.network)) tr("Also on %1\$s", Networks.name(r.network)) else tr("In Mosaik only")
                    ListItem(
                        headlineContent = { Text(if (r.archived) tr("Unarchive chat") else tr("Archive chat")) },
                        supportingContent = { Text(where) },
                        modifier = Modifier.clickable {
                            act {
                                repo.setArchived(roomId, !r.archived)
                                Banner.done(if (r.archived) tr("Chat unarchived") else tr("Chat archived"))
                            }
                        },
                    )
                }
            }
            item { ChatNotifRows(roomId, i.name) }
            item {
                ListItem(
                    headlineContent = { Text(tr("Settings for this chat")) },
                    supportingContent = { Text(tr("Notifications, ghost mode, keeping deleted messages, photos and videos")) },
                    modifier = Modifier.clickable { chatSettings = true },
                )
            }
            if (i.caps.disappear) item {
                ListItem(
                    headlineContent = { Text(tr("Disappearing messages")) },
                    supportingContent = { Text(disappearLabel(i.disappearMs)) },
                    modifier = Modifier.clickable { disappearDialog = true },
                )
            }
            if (i.caps.inviteLink) item {
                ListItem(
                    headlineContent = { Text(tr("Invite link")) },
                    supportingContent = { Text(tr("A new link that lets people join the group")) },
                    modifier = Modifier.clickable { act { inviteLink = repo.inviteLink(roomId) } },
                )
            }
            if (!i.isDm) {
                item {
                    Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text(tr("Members"), style = MaterialTheme.typography.titleSmall, modifier = Modifier.weight(1f))
                        if (i.caps.members) TextButton(onClick = { addMember = true }) { Text(tr("Add")) }
                    }
                }
                items(i.members, key = { "m" + it.userId }) { m ->
                    ListItem(
                        headlineContent = { Text(if (m.me) tr("You") else m.name) },
                        supportingContent = {
                            val sub = listOfNotNull(m.identifiers.firstOrNull()?.let(::prettyIdentifier), if (m.membership == "invite") "invited" else null)
                            if (sub.isNotEmpty()) Text(sub.joinToString(" · "))
                        },
                        leadingContent = { Avatar(repo, m.name, m.avatar, i.network, 40.dp) },
                        modifier = Modifier.combinedClickable(
                            enabled = !m.me,
                            onClick = { memberMenu = m },
                            onLongClick = { memberMenu = m },
                        ),
                    )
                }
            }
            item { HorizontalDivider() }
            if (i.isDm && i.caps.block && (i.caps.blocked || i.blocked)) item {
                ListItem(
                    headlineContent = { Text(tr("Unblock %1\$s", i.other?.name ?: "")) },
                    modifier = Modifier.clickable { act { repo.setBlocked(roomId, false) } },
                )
            } else if (i.isDm && i.caps.block) item {
                ListItem(
                    headlineContent = { Text(tr("Block %1\$s", i.other?.name ?: ""), color = MaterialTheme.colorScheme.error) },
                    modifier = Modifier.clickable { confirm = tr("Block %1\$s? They won't be able to message you.", i.other?.name) to { repo.setBlocked(roomId, true) } },
                )
            }
            if (i.isDm) {
                val curRoom = allRoomsForLink.firstOrNull { it.id == roomId }
                val linked = if (curRoom != null) app.omnichat.UnifiedContacts.siblingsFor(context, curRoom, allRoomsForLink) else emptyList()
                item {
                    HorizontalDivider(Modifier.padding(top = 8.dp))
                    SectionTitle(tr("Other networks"))
                }
                items(linked, key = { "link-${it.id}" }) { sib ->
                    ListItem(
                        leadingContent = { NetworkIcon(sib.network, 32.dp) },
                        headlineContent = { Text(sib.calledName(context).ifEmpty { tr("Unnamed chat") }) },
                        supportingContent = { Text(accountLabel(sib)) },
                        // Off this person's card (linked by hand or found by its name): not guessed again.
                        trailingContent = {
                            IconButton(onClick = { app.omnichat.UnifiedContacts.separate(context, roomId, sib.id) }) {
                                Icon(Icons.Default.LinkOff, contentDescription = tr("Unlink"), tint = MaterialTheme.colorScheme.error)
                            }
                        },
                        modifier = Modifier.clickable { openRoom(sib.id) },
                    )
                }
                item {
                    ListItem(
                        headlineContent = { Text(tr("Link another account"), color = MaterialTheme.colorScheme.primary) },
                        supportingContent = { Text(tr("Add this person's chat from any network or account")) },
                        modifier = Modifier.clickable { linkPicker = true },
                    )
                }
            }
            if (!i.isDm && (i.caps.leave || i.caps.members)) item {
                ListItem(
                    headlineContent = { Text(tr("Leave group"), color = MaterialTheme.colorScheme.error) },
                    modifier = Modifier.clickable { confirm = tr("Leave %1\$s?", i.name) to { repo.setMembership(roomId, "", "leave"); back() } },
                )
            }
            if (i.caps.delete) item {
                ListItem(
                    headlineContent = { Text(tr("Delete chat"), color = MaterialTheme.colorScheme.error) },
                    modifier = Modifier.clickable { confirm = tr("Delete this chat? Its messages are removed from your account.") to { repo.deleteChat(roomId, false); back() } },
                )
            }
            error?.let { item { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(16.dp)) } }
        }
    }

    viewPhoto?.let { PhotoViewer(repo, it) { viewPhoto = null } }
    if (chatSettings) info?.let { ChatSettingsPage(repo, roomId, it.other?.name ?: it.name) { chatSettings = false } }
    igProfile?.let { InstagramProfileDialog(igRepo, it) { igProfile = null } }
    ttProfile?.let { TikTokProfilePage(repo, it) { ttProfile = null } }
    if (exportDialog && info != null) {
        ExportChatDialog(
            repo = repo,
            roomId = roomId,
            roomName = info!!.name,
            onDismiss = { exportDialog = false },
            onExported = { res ->
                exportDialog = false
                runCatching { shareFile(context, res.file, res.mime) }
                    .onFailure { error = it.shown }
            },
            onError = { msg -> error = msg },
        )
    }
    editing?.let { field ->
        val i = info ?: return@let
        TextDialog(
            title = if (field == "name") tr("Group name") else tr("Description"),
            initial = if (field == "name") i.name else i.topic,
            close = { editing = null },
        ) { text -> act { if (field == "name") repo.setRoomName(roomId, text) else repo.setRoomTopic(roomId, text) } }
    }
    confirm?.let { (question, action) ->
        ConfirmSheet(
            title = question,
            confirm = tr("OK"),
            onConfirm = { act { action() } },
            onDismiss = { confirm = null },
        )
    }
    memberMenu?.let { m ->
        val i = info ?: return@let
        val skin = LocalSkin.current
        val haptics = rememberHaptics()
        // The member's actions, as rows of a sheet: title, icon, colour, what it does.
        class Action(val title: String, val icon: androidx.compose.ui.graphics.vector.ImageVector, val color: Color, val run: () -> Unit)
        val rows = buildList {
            if (m.avatar.isNotEmpty()) add(Action(tr("View photo"), Icons.Default.Photo, AppleColors.iosBlue(skin.dark)) { viewPhoto = m.avatar })
            instagramUsername(m.identifiers)?.let { u -> add(Action(tr("Instagram profile"), Icons.Default.Person, AppleColors.iosPink(skin.dark)) { igProfile = u }) }
            tiktokUsername(m.identifiers)?.let { u -> add(Action(tr("TikTok profile"), Icons.Default.Person, AppleColors.iosPurple(skin.dark)) { ttProfile = u }) }
            add(Action(tr("Message %1\$s", m.name), Icons.Default.ChatBubble, AppleColors.iosGreen(skin.dark)) {
                act { openRoom(repo.startChatFrom(roomId, i.network, m.userId)) }
            })
            if (i.caps.members) add(Action(tr("Remove from group"), Icons.Default.PersonRemove, AppleColors.iosRed(skin.dark)) {
                confirm = tr("Remove %1\$s from the group?", m.name) to { repo.setMembership(roomId, m.userId, "leave") }
            })
        }
        MosaikSheet(
            title = m.name,
            subtitle = m.identifiers.joinToString("\n") { prettyIdentifier(it) },
            onDismiss = { memberMenu = null },
        ) { sheet ->
            SheetCard {
                rows.forEachIndexed { n, a ->
                    if (n > 0) IosInsetDivider(startIndent = 55.dp)
                    IosSettingsRow(
                        title = a.title, icon = a.icon, iconColor = a.color, showChevron = false,
                        onClick = { haptics.tick(); sheet.close(a.run) },
                    )
                }
            }
        }
    }
    if (addMember) {
        val i = info
        if (i != null) ContactPickerDialog(repo, i.network, title = tr("Add to %1\$s", i.name), close = { addMember = false }) { contact ->
            addMember = false
            act { repo.setMembership(roomId, contact.mxid.ifEmpty { contact.id }, "invite") }
        }
    }
    if (muting) {
        val skin = LocalSkin.current
        val haptics = rememberHaptics()
        val muted = info?.muted == true
        MosaikSheet(title = tr("Mute notifications"), onDismiss = { muting = false }) { sheet ->
            SheetCard {
                app.omnichat.ChatMute.choices.forEachIndexed { n, (label, span) ->
                    if (n > 0) IosInsetDivider(startIndent = 55.dp)
                    IosSettingsRow(
                        title = tr(label),
                        icon = Icons.Default.NotificationsOff,
                        iconColor = AppleColors.iosOrange(skin.dark),
                        showChevron = false,
                        onClick = { haptics.tick(); sheet.close { act { repo.setMuted(roomId, app.omnichat.ChatMute.until(span, System.currentTimeMillis())) } } },
                    )
                }
                if (muted) {
                    IosInsetDivider(startIndent = 55.dp)
                    IosSettingsRow(
                        title = tr("Turn notifications back on"),
                        icon = Icons.Default.NotificationsActive,
                        iconColor = AppleColors.iosGreen(skin.dark),
                        showChevron = false,
                        onClick = { haptics.tick(); sheet.close { act { repo.setMuted(roomId, 0) } } },
                    )
                }
            }
        }
    }
    if (disappearDialog) {
        val options = listOf(0L to "Off", 86_400_000L to "24 hours", 7 * 86_400_000L to "7 days", 90 * 86_400_000L to "90 days")
        val skin = LocalSkin.current
        val haptics = rememberHaptics()
        val now = info?.disappearMs ?: 0L
        MosaikSheet(title = tr("Disappearing messages"), onDismiss = { disappearDialog = false }) { sheet ->
            SheetCard {
                options.forEachIndexed { n, (ms, label) ->
                    if (n > 0) IosInsetDivider(startIndent = 55.dp)
                    IosSettingsRow(
                        title = label,
                        icon = if (ms == 0L) Icons.Default.TimerOff else Icons.Default.Timer,
                        iconColor = if (ms == 0L) skin.textDim else AppleColors.iosOrange(skin.dark),
                        showChevron = false,
                        trailing = if (ms == now) ({ Icon(Icons.Default.Check, contentDescription = null, tint = skin.accent) }) else null,
                        onClick = { haptics.tick(); sheet.close { act { repo.setDisappearing(roomId, ms) } } },
                    )
                }
            }
        }
    }
    newTopic?.let { title ->
        TextSheet(
            title = tr("New topic"),
            initial = title,
            placeholder = tr("Topic name"),
            confirm = tr("Create"),
            onConfirm = { name -> act { openRoom(repo.createTopic(roomId, name.trim())) } },
            onDismiss = { newTopic = null },
        )
    }
    inviteLink?.let { link ->
        MosaikSheet(title = tr("Invite link"), onDismiss = { inviteLink = null }) { sheet ->
            SheetCard {
                Text(link, style = MaterialTheme.typography.bodyLarge, color = LocalSkin.current.text, modifier = Modifier.padding(16.dp))
            }
            SheetButton(tr("Copy"), onClick = {
                sheet.close { context.getSystemService(android.content.ClipboardManager::class.java)?.setPrimaryClip(android.content.ClipData.newPlainText("link", link)) }
            })
            SheetButton(tr("Share"), primary = false, onClick = {
                sheet.close {
                    val send = android.content.Intent(android.content.Intent.ACTION_SEND).setType("text/plain").putExtra(android.content.Intent.EXTRA_TEXT, link)
                    runCatching { context.startActivity(android.content.Intent.createChooser(send, null).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)) }
                }
            })
        }
    }
    if (linkPicker) {
        var filter by remember { mutableStateOf("") }
        val curRoom = allRoomsForLink.firstOrNull { it.id == roomId }
        val already = remember(allRoomsForLink, unifiedVer) {
            curRoom?.let { c -> app.omnichat.UnifiedContacts.siblingsFor(context, c, allRoomsForLink).map { it.id }.toSet() }.orEmpty()
        }
        // Any chat of any network and account; one-to-one chats first, then by name.
        val candidates = remember(allRoomsForLink, filter, already) {
            val q = filter.trim()
            allRoomsForLink.filter {
                it.id != roomId && it.id !in already && (q.isEmpty() || it.calledName(context).contains(q, ignoreCase = true) ||
                    it.name.contains(q, ignoreCase = true) || Networks.name(it.network).contains(q, ignoreCase = true))
            }.sortedWith(compareBy<app.omnichat.Room>({ !it.isDm }, { it.calledName(context).lowercase() })).take(60)
        }
        MosaikSheet(title = tr("Link another account"), onDismiss = { linkPicker = false }) { sheet ->
            SheetCard { SheetField(filter, { filter = it }, tr("Search contact")) }
            SheetCard {
                LazyColumn(Modifier.height(320.dp)) {
                    items(candidates, key = { it.id }) { cand ->
                        IosSettingsRow(
                            title = cand.calledName(context).ifEmpty { tr("Unnamed chat") },
                            subtitle = accountLabel(cand),
                            leading = { NetworkIcon(cand.network, 28.dp) },
                            showChevron = false,
                            onClick = { sheet.close { app.omnichat.UnifiedContacts.link(context, roomId, cand.id) } },
                        )
                    }
                }
            }
        }
    }
}

fun disappearLabel(ms: Long): String = when {
    ms <= 0 -> tr("Off")
    ms % 86_400_000L == 0L -> "${ms / 86_400_000L} days".replace("1 days", "24 hours")
    ms % 3_600_000L == 0L -> tr("%1\$s hours", ms / 3_600_000L)
    else -> tr("%1\$s seconds", ms / 1000)
}

@Composable
private fun SectionTitle(text: String) {
    Text(text, style = MaterialTheme.typography.titleSmall, modifier = Modifier.padding(start = 16.dp, top = 12.dp, bottom = 4.dp))
}

@Composable
fun TextDialog(title: String, initial: String, close: () -> Unit, save: (String) -> Unit) {
    // A description can be emptied: any text is accepted, as before.
    TextSheet(title = title, initial = initial, confirm = tr("Save"), singleLine = false, valid = { true }, onConfirm = save, onDismiss = close)
}

/** A profile, chat or group photo full screen; tap to close, or Save silently (Premium). */
@Composable
fun PhotoViewer(repo: Repo, uri: String, close: () -> Unit) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Box(Modifier.fillMaxSize().background(Color.Black), contentAlignment = Alignment.Center) {
            // Pinch or double tap to zoom; a tap closes.
            MediaImage(repo, uri, 2048, Modifier.fillMaxSize().zoomable(onTap = close), ContentScale.Fit)
            androidx.compose.material3.TextButton(
                onClick = {
                    if (!Upsell.has(Upsell.Perk.SAVE_MEDIA)) {
                        close()
                        Upsell.ask(Upsell.Perk.SAVE_MEDIA)
                        return@TextButton
                    }
                    scope.launch {
                        val ok = runCatching {
                            val local = repo.mediaPath(uri)
                            if (local != null) {
                                kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                                    // The picture's own type (PNG, WebP, GIF...), not always JPEG.
                                    val opts = android.graphics.BitmapFactory.Options().apply { inJustDecodeBounds = true }
                                    android.graphics.BitmapFactory.decodeFile(local, opts)
                                    val mime = opts.outMimeType?.takeIf { it.startsWith("image/") } ?: "image/jpeg"
                                    val ext = android.webkit.MimeTypeMap.getSingleton().getExtensionFromMimeType(mime) ?: "jpg"
                                    app.omnichat.GallerySaver.save(ctx, java.io.File(local), mime, "photo-${System.currentTimeMillis()}.$ext")
                                }
                                true
                            } else false
                        }.getOrDefault(false)
                        android.widget.Toast.makeText(
                            ctx,
                            if (ok) tr("Saved to gallery") else tr("Couldn't save"),
                            android.widget.Toast.LENGTH_SHORT,
                        ).show()
                    }
                },
                modifier = Modifier.align(Alignment.TopStart).systemBarsPadding().padding(16.dp)
                    .clip(androidx.compose.foundation.shape.RoundedCornerShape(24.dp))
                    .background(Color.Black.copy(alpha = 0.55f)),
            ) {
                Text(tr("Save"), color = Color.White)
            }
            androidx.compose.material3.TextButton(
                onClick = close,
                modifier = Modifier.align(Alignment.TopEnd).systemBarsPadding().padding(16.dp)
                    .clip(androidx.compose.foundation.shape.RoundedCornerShape(24.dp))
                    .background(Color.Black.copy(alpha = 0.55f)),
            ) {
                Text(tr("Close"), color = Color.White)
            }
        }
    }
}

/**
 * Premium: the contact's activity as this phone saw it. Who started typing or recording and
 * then sent nothing, when they were online, when they read your messages.
 */
@Composable
private fun ActivitySection(roomId: String, isDm: Boolean, names: Map<String, String>) {
    val context = LocalContext.current
    val level = app.omnichat.Premium.state.collectAsState().value.level
    val allowed = level >= app.omnichat.Premium.PREMIUM
    var entries by remember { mutableStateOf(app.omnichat.ActivityLog.of(roomId)) }
    var alerts by remember { mutableStateOf(roomId in app.omnichat.Prefs.activityAlerts(context)) }
    var typingAlerts by remember { mutableStateOf(roomId in app.omnichat.Prefs.typingAlerts(context)) }
    var expanded by remember { mutableStateOf(false) }
    LaunchedEffect(roomId) {
        OmniApp.instance.changes.filter { it.roomId == roomId && it.kind == "activity" }.collect { entries = app.omnichat.ActivityLog.of(roomId) }
    }
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(tr("Activity"), style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
            Text(
                tr("PREMIUM"), color = Color.White, style = MaterialTheme.typography.labelSmall, fontWeight = androidx.compose.ui.text.font.FontWeight.Bold,
                modifier = Modifier.clip(androidx.compose.foundation.shape.RoundedCornerShape(6.dp))
                    .background(androidx.compose.ui.graphics.Brush.linearGradient(listOf(Color(0xFF6C5CE7), Color(0xFF00C2FF))))
                    .padding(horizontal = 6.dp, vertical = 1.dp),
            )
        }
        if (!allowed) {
            Text(
                tr("See when someone starts typing then stops without sending, when they are online and when they read your messages."),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp),
            )
            androidx.compose.material3.TextButton(onClick = { Upsell.ask(Upsell.Perk.ACTIVITY) }) { Text(tr("Discover Premium")) }
            return@Column
        }
        Row(Modifier.fillMaxWidth().clickable {
            alerts = !alerts; app.omnichat.Prefs.setActivityAlert(context, roomId, alerts)
        }.padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(tr("Notify me when they hesitate"), style = MaterialTheme.typography.bodyMedium)
                Text(tr("Started typing or recording, then sent nothing"), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            IosSwitch(alerts, onCheckedChange = { alerts = it; app.omnichat.Prefs.setActivityAlert(context, roomId, it) })
        }
        Row(Modifier.fillMaxWidth().clickable {
            typingAlerts = !typingAlerts; app.omnichat.Prefs.setTypingAlert(context, roomId, typingAlerts)
        }.padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(tr("Notify me when they start typing"), style = MaterialTheme.typography.bodyMedium)
                Text(tr("As soon as they type or record, even if the chat is closed"), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            IosSwitch(typingAlerts, onCheckedChange = { typingAlerts = it; app.omnichat.Prefs.setTypingAlert(context, roomId, it) })
        }
        if (entries.isEmpty()) {
            Text(
                tr("Nothing yet. Mosaik notes what the network tells it from now on: typing, online status (while the chat is open), reads."),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp),
            )
        }
        val shown = if (expanded) entries else entries.take(8)
        shown.forEach { e ->
            val who = if (isDm || e.user.isEmpty()) "" else (names[e.user]?.ifEmpty { null } ?: tr("Someone")) + " · "
            val secs = ((e.end - e.start) / 1000).coerceAtLeast(1)
            // A small vector icon per kind, the same on every phone (the emojis were not).
            val dim = MaterialTheme.colorScheme.onSurfaceVariant
            val (icon, text) = when (e.kind) {
                "hesitated" -> (Icons.Default.PanTool to dim) to tr("Started typing, then stopped without sending (%1\$s s)", secs)
                "typed" -> (Icons.Default.Keyboard to dim) to tr("Typed for %1\$s s, then sent", secs)
                "recording_dropped" -> (Icons.Default.MicOff to dim) to tr("Recorded a voice note for %1\$s s, then dropped it", secs)
                "recorded" -> (Icons.Default.Mic to dim) to tr("Recorded a voice note (%1\$s s)", secs)
                "online" -> (Icons.Default.Circle to Color(0xFF34C759)) to tr("Online until %1\$s (%2\$s)", clockTime(e.end), duration(e.end - e.start))
                "read" -> (Icons.Default.Visibility to dim) to tr("Read your messages")
                else -> (Icons.Default.FiberManualRecord to dim) to e.kind
            }
            Row(Modifier.fillMaxWidth().padding(vertical = 5.dp), verticalAlignment = Alignment.Top) {
                Box(Modifier.width(28.dp).padding(top = 2.dp)) {
                    Icon(icon.first, contentDescription = null, tint = icon.second, modifier = Modifier.size(if (e.kind == "online") 10.dp else 16.dp).align(Alignment.CenterStart))
                }
                Column(Modifier.weight(1f)) {
                    Text(who + text, style = MaterialTheme.typography.bodyMedium)
                    Text(activityWhen(e.start), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
        if (entries.size > 8) TextButton(onClick = { expanded = !expanded }) { Text(if (expanded) tr("Show less") else tr("Show all (%1\$s)", entries.size)) }
        if (entries.isNotEmpty()) TextButton(onClick = { app.omnichat.ActivityLog.clear(roomId) }) { Text(tr("Clear this chat's activity")) }
    }
}

private fun duration(ms: Long): String {
    val m = ms / 60_000
    return if (m < 1) tr("%1\$s s", (ms / 1000).coerceAtLeast(1)) else if (m < 60) tr("%1\$s min", m) else tr("%1\$s h %2\$s min", m / 60, m % 60)
}

private fun activityWhen(ts: Long): String {
    val day = java.util.Calendar.getInstance().apply { timeInMillis = ts }
    val now = java.util.Calendar.getInstance()
    val same = day.get(java.util.Calendar.YEAR) == now.get(java.util.Calendar.YEAR) && day.get(java.util.Calendar.DAY_OF_YEAR) == now.get(java.util.Calendar.DAY_OF_YEAR)
    return if (same) tr("Today at %1\$s", clockTime(ts)) else java.text.DateFormat.getDateInstance(java.text.DateFormat.MEDIUM).format(java.util.Date(ts)) + " · " + clockTime(ts)
}

private enum class ExportScope { ALL, DAYS_7, DAYS_30, MONTHS_6, YEAR_1, CUSTOM }

@Composable
private fun ExportChatDialog(
    repo: Repo,
    roomId: String,
    roomName: String,
    onDismiss: () -> Unit,
    onExported: (Repo.ExportResult) -> Unit,
    onError: (String) -> Unit,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val skin = LocalSkin.current
    var selected by remember { mutableStateOf(ExportScope.ALL) }
    var includeVoices by remember { mutableStateOf(true) }
    var busy by remember { mutableStateOf(false) }
    var progressText by remember { mutableStateOf("") }

    // Custom message-to-message range state
    var loadingMsgs by remember { mutableStateOf(false) }
    var msgs by remember { mutableStateOf<List<app.omnichat.Message>>(emptyList()) }
    var hasMore by remember { mutableStateOf(false) }
    var search by remember { mutableStateOf("") }
    var fromId by remember { mutableStateOf<String?>(null) }
    var toId by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(selected) {
        if (selected == ExportScope.CUSTOM && msgs.isEmpty()) {
            loadingMsgs = true
            runCatching { repo.loadMessagesForExport(roomId, maxMessages = 500) }
                .onSuccess {
                    msgs = it
                    hasMore = it.size >= 500
                    if (it.isNotEmpty() && fromId == null) {
                        fromId = it.first().id
                        toId = it.last().id
                    }
                }
            loadingMsgs = false
        }
    }

    val scopeLabels = listOf(
        ExportScope.ALL to tr("All history"),
        ExportScope.DAYS_7 to tr("Last 7 days"),
        ExportScope.DAYS_30 to tr("Last 30 days"),
        ExportScope.MONTHS_6 to tr("Last 6 months"),
        ExportScope.YEAR_1 to tr("Last year"),
        ExportScope.CUSTOM to tr("Custom (message to message)"),
    )
    val shortDate = remember { java.text.SimpleDateFormat("dd/MM HH:mm", java.util.Locale.getDefault()) }

    // The export's own run: kept apart so the sheet's button can start it.
    fun export() {
        busy = true
        progressText = tr("Exporting…")
        val now = System.currentTimeMillis()
        val dayMs = 86_400_000L
        val sinceTs = when (selected) {
            ExportScope.ALL -> 0L
            ExportScope.DAYS_7 -> now - 7L * dayMs
            ExportScope.DAYS_30 -> now - 30L * dayMs
            ExportScope.MONTHS_6 -> now - 183L * dayMs
            ExportScope.YEAR_1 -> now - 365L * dayMs
            ExportScope.CUSTOM -> 0L
        }
        scope.launch {
            runCatching {
                repo.exportChatRange(
                    context = context,
                    roomId = roomId,
                    roomName = roomName,
                    sinceTs = sinceTs,
                    fromEventId = if (selected == ExportScope.CUSTOM) fromId else null,
                    toEventId = if (selected == ExportScope.CUSTOM) (toId ?: fromId) else null,
                    includeVoices = includeVoices,
                    onProgress = { done, total ->
                        scope.launch {
                            progressText = tr("Exporting voice notes (%1\$s/%2\$s)…", done, total)
                        }
                    },
                )
            }.onSuccess { res ->
                busy = false
                onExported(res)
            }.onFailure { e ->
                busy = false
                onError(e.shown ?: e.message.orEmpty())
            }
        }
    }

    MosaikSheet(title = tr("Export chat"), onDismiss = { if (!busy) onDismiss() }) { sheet ->
        SheetCard {
            Column(Modifier.fillMaxWidth().heightIn(max = 520.dp).verticalScroll(rememberScrollState()).padding(10.dp)) {
                scopeLabels.forEach { (item, label) ->
                    val active = selected == item
                    Row(
                        Modifier
                            .fillMaxWidth()
                            .clip(androidx.compose.foundation.shape.RoundedCornerShape(10.dp))
                            .background(if (active) skin.accent.copy(alpha = 0.14f) else Color.Transparent)
                            .clickable(enabled = !busy) { selected = item }
                            .padding(horizontal = 10.dp, vertical = 9.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            if (active) "●" else "○",
                            color = if (active) skin.accent else skin.textDim,
                            modifier = Modifier.width(22.dp),
                        )
                        Text(
                            label,
                            style = MaterialTheme.typography.bodyMedium,
                            color = if (active) skin.accent else skin.text,
                        )
                    }
                }

                if (selected == ExportScope.CUSTOM) {
                    Spacer(Modifier.height(8.dp))
                    OutlinedTextField(
                        value = search,
                        onValueChange = { search = it },
                        singleLine = true,
                        placeholder = { Text(tr("Search a message…")) },
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Spacer(Modifier.height(6.dp))
                    val fromIdx = fromId?.let { id -> msgs.indexOfFirst { it.id == id } } ?: -1
                    val toIdx = toId?.let { id -> msgs.indexOfFirst { it.id == id } } ?: -1
                    val rangeStart = if (fromIdx >= 0 && toIdx >= 0) minOf(fromIdx, toIdx) else fromIdx
                    val rangeEnd = if (fromIdx >= 0 && toIdx >= 0) maxOf(fromIdx, toIdx) else fromIdx
                    val rangeCount = if (rangeStart >= 0 && rangeEnd >= rangeStart) rangeEnd - rangeStart + 1 else 0
                    Text(
                        if (rangeCount > 0) tr("Tap start message, then end message (%1\$s selected)", rangeCount)
                        else tr("Tap start message, then end message"),
                        style = MaterialTheme.typography.labelSmall,
                        color = skin.textDim,
                    )
                    Spacer(Modifier.height(4.dp))
                    if (loadingMsgs) {
                        // The messages load: their grey outline.
                        SkeletonRows(rows = 3, avatar = 0.dp)
                    } else {
                        val q = search.trim()
                        val visible = remember(msgs, q) {
                            val base = if (q.isEmpty()) msgs else msgs.filter {
                                it.preview().contains(q, ignoreCase = true) || it.senderName.contains(q, ignoreCase = true)
                            }
                            base.asReversed()
                        }
                        LazyColumn(Modifier.fillMaxWidth().height(200.dp)) {
                            items(visible, key = { it.id }) { m ->
                                val idx = msgs.indexOfFirst { it.id == m.id }
                                val isEdge = m.id == fromId || m.id == toId
                                val inRange = rangeStart >= 0 && idx in rangeStart..rangeEnd
                                val bg = when {
                                    isEdge -> skin.accent.copy(alpha = 0.24f)
                                    inRange -> skin.accent.copy(alpha = 0.10f)
                                    else -> Color.Transparent
                                }
                                Column(
                                    Modifier
                                        .fillMaxWidth()
                                        .clip(androidx.compose.foundation.shape.RoundedCornerShape(8.dp))
                                        .background(bg)
                                        .clickable(enabled = !busy) {
                                            when {
                                                fromId == null || (fromId != null && toId != null) -> {
                                                    fromId = m.id
                                                    toId = null
                                                }
                                                else -> toId = m.id
                                            }
                                        }
                                        .padding(horizontal = 8.dp, vertical = 6.dp),
                                ) {
                                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                        Text(
                                            (if (m.mine) tr("You") else m.senderName) + " · " + shortDate.format(java.util.Date(m.ts)),
                                            style = MaterialTheme.typography.labelSmall,
                                            color = if (isEdge) skin.accent else skin.textDim,
                                            modifier = Modifier.weight(1f),
                                        )
                                        if (m.id == fromId) Text(tr("Start"), style = MaterialTheme.typography.labelSmall, color = skin.accent)
                                        else if (m.id == toId) Text(tr("End"), style = MaterialTheme.typography.labelSmall, color = skin.accent)
                                    }
                                    Text(
                                        m.preview().replace('\n', ' ').take(90),
                                        style = MaterialTheme.typography.bodySmall,
                                        maxLines = 1,
                                        overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                                    )
                                }
                            }
                            if (hasMore) {
                                item {
                                    TextButton(
                                        onClick = {
                                            scope.launch {
                                                loadingMsgs = true
                                                runCatching { repo.loadMessagesForExport(roomId, maxMessages = msgs.size + 1000) }
                                                    .onSuccess {
                                                        hasMore = it.size > msgs.size
                                                        msgs = it
                                                    }
                                                loadingMsgs = false
                                            }
                                        },
                                        modifier = Modifier.fillMaxWidth(),
                                    ) { Text(tr("Load older messages")) }
                                }
                            }
                        }
                    }
                }

                Spacer(Modifier.height(10.dp))
                HorizontalDivider()
                Spacer(Modifier.height(6.dp))
                Row(
                    Modifier
                        .fillMaxWidth()
                        .clickable(enabled = !busy) { includeVoices = !includeVoices }
                        .padding(vertical = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text(tr("Include voice notes"), style = MaterialTheme.typography.bodyMedium)
                        Text(
                            tr("Packages voice messages with the text in a ZIP file"),
                            style = MaterialTheme.typography.labelSmall,
                            color = skin.textDim,
                        )
                    }
                    IosSwitch(includeVoices, { if (!busy) includeVoices = it })
                }

                if (busy) {
                    Spacer(Modifier.height(8.dp))
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.width(20.dp).height(20.dp), strokeWidth = 2.dp)
                        Spacer(Modifier.width(10.dp))
                        Text(progressText.ifEmpty { tr("Exporting…") }, style = MaterialTheme.typography.bodySmall, color = skin.textDim)
                    }
                }
            }
        }
        SheetButton(tr("Export"), onClick = { export() }, enabled = !busy && (selected != ExportScope.CUSTOM || fromId != null))
        SheetButton(tr("Cancel"), onClick = { sheet.close() }, primary = false, enabled = !busy)
    }
}

/** The chat's own notification sound, and whether the reactions to the user's messages ring. */
@Composable
private fun ChatNotifRows(roomId: String, name: String) {
    val context = LocalContext.current
    val ver by app.omnichat.ChatNotifs.version.collectAsState()
    val soundName = remember(ver) { app.omnichat.ChatNotifs.soundName(context, roomId) }
    val reactions = remember(ver) { app.omnichat.ChatNotifs.roomReactions(context, roomId) }
    val reactionsAll = remember(ver) { app.omnichat.ChatNotifs.reactions(context) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { res ->
        if (res.resultCode != android.app.Activity.RESULT_OK) return@rememberLauncherForActivityResult
        @Suppress("DEPRECATION")
        val uri = res.data?.getParcelableExtra<android.net.Uri>(android.media.RingtoneManager.EXTRA_RINGTONE_PICKED_URI)
        app.omnichat.ChatNotifs.setSound(context, roomId, name, uri ?: android.net.Uri.EMPTY)
    }
    Column {
        ListItem(
            headlineContent = { Text(tr("Notification sound")) },
            supportingContent = { Text(soundName) },
            trailingContent = {
                if (app.omnichat.ChatNotifs.sound(context, roomId) != null) TextButton(onClick = { app.omnichat.ChatNotifs.setSound(context, roomId, name, null) }) { Text(tr("Reset")) }
            },
            modifier = Modifier.clickable {
                val current = app.omnichat.ChatNotifs.sound(context, roomId)
                val intent = android.content.Intent(android.media.RingtoneManager.ACTION_RINGTONE_PICKER)
                    .putExtra(android.media.RingtoneManager.EXTRA_RINGTONE_TYPE, android.media.RingtoneManager.TYPE_NOTIFICATION)
                    .putExtra(android.media.RingtoneManager.EXTRA_RINGTONE_TITLE, tr("Notification sound"))
                    .putExtra(android.media.RingtoneManager.EXTRA_RINGTONE_SHOW_SILENT, true)
                    .putExtra(android.media.RingtoneManager.EXTRA_RINGTONE_SHOW_DEFAULT, false)
                    .putExtra(android.media.RingtoneManager.EXTRA_RINGTONE_EXISTING_URI, current?.takeIf { it != android.net.Uri.EMPTY })
                runCatching { pick.launch(intent) }
            },
        )
        ListItem(
            headlineContent = { Text(tr("Notify reactions")) },
            supportingContent = { Text(if (reactionsAll) tr("When someone reacts to your messages") else tr("Turned off for every chat in Settings")) },
            trailingContent = { IosSwitch(reactions && reactionsAll, { on -> app.omnichat.ChatNotifs.setRoomReactions(context, roomId, on) }) },
        )
    }
}
