package app.omnichat.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Campaign
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.DoneAll
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.NotificationsActive
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.outlined.ArrowDownward
import androidx.compose.material.icons.outlined.ArrowUpward
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.RadioButtonUnchecked
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.omnichat.FolderStore
import app.omnichat.Networks
import app.omnichat.OmniApp
import app.omnichat.Repo
import app.omnichat.Room
import app.omnichat.calledName
import app.omnichat.tr
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

val FolderColors = listOf(0xFF5E5CE6, 0xFF0A84FF, 0xFF30B0C7, 0xFF30D158, 0xFFFFCC00, 0xFFFF9F0A, 0xFFFF453A, 0xFFFF375F, 0xFFBF5AF2, 0xFF8E8E93)
private val folderEmoji = listOf("📁", "💼", "👔", "🤝", "⭐", "🔥", "💶", "🧾", "📦", "🛠️", "🏠", "👨‍👩‍👧", "❤️", "🎓", "🏋️", "⚽", "🎮", "🎵", "✈️", "🍽️", "🩺", "🐾", "📣", "🧪")

/** The square of a folder: its emoji on its colour. */
@Composable
fun FolderBadge(info: FolderStore.Info, size: androidx.compose.ui.unit.Dp = 36.dp) {
    Box(Modifier.size(size).clip(RoundedCornerShape(size * 0.28f)).background(Color(info.color).copy(alpha = 0.9f)), contentAlignment = Alignment.Center) {
        Text(info.emoji, fontSize = (size.value * 0.52f).sp)
    }
}

/** Every chat that can go in a folder, archived ones too, kept up to date. */
@Composable
private fun allRooms(repo: Repo): List<Room>? {
    var rooms by remember { mutableStateOf(InboxMemory.rooms.value) }
    LaunchedEffect(Unit) {
        delay(320) // once the screen is in place
        suspend fun load() {
            rooms = runCatching { (repo.rooms(archived = false) + repo.rooms(archived = true)).distinctBy { it.id } }.getOrDefault(rooms.orEmpty())
        }
        load()
        OmniApp.instance.changes.collect { if (it.kind == "room" || it.kind == "message") { delay(800); load() } }
    }
    return rooms
}

/** The folders: create, order, open. */
@Composable
fun FoldersScreen(repo: Repo, openFolder: (String) -> Unit, openBroadcasts: () -> Unit, back: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val ver by FolderStore.version.collectAsState()
    val folders = remember(ver) { FolderStore.folders(context) }
    val rooms = allRooms(repo).orEmpty()
    var creating by remember { mutableStateOf(false) }
    // Edit mode: order and delete folders from the list, without opening each one.
    var ordering by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<String?>(null) }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Folders"), backLabel = tr("Back"), onBack = back, trailing = {
            if (folders.isNotEmpty()) Text(
                if (ordering) tr("Done") else tr("Edit"), color = skin.accent,
                modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable { ordering = !ordering }.padding(8.dp),
            )
        })
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            item {
                Text(
                    tr("Sort your chats of every network together: clients, team, family… Each folder can fill by itself, stay out of the main list, and receive one message for all."),
                    style = MaterialTheme.typography.bodyMedium, color = skin.textDim, modifier = Modifier.padding(horizontal = 4.dp, vertical = 10.dp),
                )
            }
            if (folders.isNotEmpty()) item {
                IosGroupedCard {
                    folders.forEachIndexed { i, f ->
                        if (i > 0) IosInsetDivider(startIndent = 64.dp)
                        val info = remember(ver, f) { FolderStore.info(context, f) }
                        val inside = remember(ver, rooms, f) { FolderStore.members(context, f, rooms) }
                        val unread = inside.count { it.hasUnread && !it.muted }
                        IosSettingsRow(
                            title = f,
                            subtitle = chatsCount(inside.size) + (if (info.hasRule) " · " + tr("automatic") else "") + (if (info.apart) " · " + tr("out of the main list") else ""),
                            leading = { FolderBadge(info) },
                            trailing = {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    if (unread > 0 && !ordering) Text(
                                        "$unread", color = Color.White, style = MaterialTheme.typography.labelMedium,
                                        modifier = Modifier.clip(CircleShape).background(Color(info.color)).padding(horizontal = 8.dp, vertical = 2.dp),
                                    )
                                    if (ordering) {
                                        if (folders.size > 1) {
                                            IconButton(onClick = { FolderStore.moveFolder(context, f, -1) }, enabled = i > 0) { Icon(Icons.Outlined.ArrowUpward, tr("Move up"), tint = if (i > 0) skin.accent else skin.textDim.copy(alpha = 0.3f)) }
                                            IconButton(onClick = { FolderStore.moveFolder(context, f, 1) }, enabled = i < folders.lastIndex) { Icon(Icons.Outlined.ArrowDownward, tr("Move down"), tint = if (i < folders.lastIndex) skin.accent else skin.textDim.copy(alpha = 0.3f)) }
                                        }
                                        IconButton(onClick = { deleting = f }) { Icon(Icons.Outlined.DeleteOutline, tr("Delete the folder"), tint = AppleColors.iosRed(skin.dark)) }
                                    }
                                }
                            },
                            onClick = { if (!ordering) openFolder(f) },
                        )
                    }
                }
            }
            item {
                Spacer(Modifier.height(14.dp))
                IosGroupedCard {
                    IosSettingsRow(title = tr("New folder"), icon = Icons.Default.Add, iconColor = skin.accent, showChevron = false, onClick = { creating = true })
                    IosInsetDivider()
                    IosSettingsRow(
                        title = tr("Group messages"), subtitle = tr("What you sent to several chats at once, and who answered"),
                        icon = Icons.Default.History, iconColor = AppleColors.iosOrange(skin.dark), plan = lockedTier(Upsell.Perk.BROADCAST),
                        onClick = { Upsell.gate(Upsell.Perk.BROADCAST) { openBroadcasts() } },
                    )
                }
                Spacer(Modifier.height(24.dp))
            }
        }
    }
    if (creating) FolderEditor(null, done = { creating = false; openFolder(it) }) { creating = false }
    deleting?.let { f -> DeleteFolderDialog(f, done = { deleting = null; if (folders.size <= 1) ordering = false }) { deleting = null } }
}

/** Asks before deleting a folder; its chats stay in the inbox. */
@Composable
internal fun DeleteFolderDialog(folder: String, done: () -> Unit, cancel: () -> Unit) {
    val context = LocalContext.current
    ConfirmSheet(
        title = tr("Delete %1\$s?", folder),
        message = tr("Its chats stay in the inbox; only the folder goes."),
        confirm = tr("Delete"),
        onConfirm = { FolderStore.deleteFolder(context, folder); done() },
        onDismiss = cancel,
    )
}

internal fun chatsCount(n: Int) = when (n) { 0 -> tr("Empty"); 1 -> tr("1 chat"); else -> tr("%1\$s chats", n) }

/** One folder: its chats, and what can be done with all of them. */
@Composable
fun FolderScreen(repo: Repo, folder: String, openRoom: (String) -> Unit, openBroadcast: () -> Unit, renamed: (String) -> Unit, back: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    val ver by FolderStore.version.collectAsState()
    val info = remember(ver, folder) { FolderStore.info(context, folder) }
    val rooms = allRooms(repo)
    val inside = remember(ver, rooms, folder) { rooms?.let { FolderStore.members(context, folder, it) }?.sortedByDescending { it.lastTs } }
    var editing by remember { mutableStateOf(false) }
    var adding by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = "", backLabel = tr("Folders"), onBack = back, trailing = {
            IconButton(onClick = { editing = true }) { Icon(Icons.Default.Edit, tr("Edit the folder"), tint = skin.accent, modifier = Modifier.size(20.dp)) }
        })
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            item {
                Column(Modifier.fillMaxWidth().padding(vertical = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    FolderBadge(info, 72.dp)
                    Text(folder, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.padding(top = 10.dp))
                    val unread = inside?.count { it.hasUnread } ?: 0
                    Text(
                        chatsCount(inside?.size ?: 0) + if (unread > 0) " · " + tr("%1\$s unread", unread) else "",
                        style = MaterialTheme.typography.bodyMedium, color = skin.textDim,
                    )
                    ruleText(info)?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = skin.textDim, modifier = Modifier.padding(top = 2.dp)) }
                }
            }
            item {
                val list = inside.orEmpty()
                IosGroupedCard {
                    IosSettingsRow(
                        title = tr("New group message"), subtitle = tr("Each receives it in their own chat"),
                        icon = Icons.Default.Campaign, iconColor = skin.accent, plan = lockedTier(Upsell.Perk.BROADCAST),
                        onClick = { Upsell.gate(Upsell.Perk.BROADCAST) { if (list.isEmpty()) Banner.show(tr("Add chats first.")) else openBroadcast() } },
                    )
                    IosInsetDivider()
                    IosSettingsRow(
                        title = tr("Mark all as read"), icon = Icons.Default.DoneAll, iconColor = AppleColors.iosGreen(skin.dark), showChevron = false,
                        onClick = {
                            scope.launch {
                                val n = list.filter { it.hasUnread }
                                n.forEach { runCatching { repo.markRead(it.id) } }
                                if (n.isEmpty()) Banner.show(tr("Nothing unread."))
                                else Banner.done(
                                    tr("%1\$s marked as read.", chatsCount(n.size)),
                                    undo = { app.omnichat.OmniApp.instance.scope.launch { n.forEach { runCatching { repo.setMarkedUnread(it.id, true) } } } },
                                )
                            }
                        },
                    )
                    IosInsetDivider()
                    val allMuted = list.isNotEmpty() && list.all { it.muted }
                    IosSettingsRow(
                        title = if (allMuted) tr("Turn notifications back on") else tr("Mute all"), showChevron = false,
                        icon = if (allMuted) Icons.Default.NotificationsActive else Icons.Default.NotificationsOff, iconColor = AppleColors.iosOrange(skin.dark),
                        onClick = {
                            scope.launch {
                                list.forEach { runCatching { repo.setMuted(it.id, if (allMuted) 0 else -1) } }
                                // Muting can be taken back; turning notifications back on can't (the earlier ends are not known).
                                if (!allMuted && list.isNotEmpty()) Banner.done(
                                    tr("Muted"),
                                    undo = { app.omnichat.OmniApp.instance.scope.launch { list.forEach { runCatching { repo.setMuted(it.id, 0) } } } },
                                )
                            }
                        },
                    )
                }
            }
            item {
                Row(Modifier.padding(top = 16.dp, bottom = 6.dp, start = 16.dp, end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(tr("Chats").uppercase(), style = MaterialTheme.typography.labelSmall, color = skin.textDim, modifier = Modifier.weight(1f))
                    Row(Modifier.clip(RoundedCornerShape(8.dp)).clickable { adding = true }.padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                        Icon(Icons.Default.Add, null, tint = skin.accent, modifier = Modifier.size(18.dp))
                        Text(tr("Add"), color = skin.accent, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 4.dp))
                    }
                }
            }
            // Still loading: the grey outline of the rows.
            if (inside == null) item { SkeletonRows(rows = 4, avatar = 42.dp) }
            if (inside != null && inside.isEmpty()) item {
                EmptyState(
                    icon = Icons.Default.Folder,
                    text = tr("No chats here yet. Add some, or give the folder a rule so it fills by itself."),
                    action = tr("Add"),
                    onAction = { adding = true },
                )
            }
            items(inside.orEmpty(), key = { it.id }) { r ->
                val first = inside?.firstOrNull()?.id == r.id
                val last = inside?.lastOrNull()?.id == r.id
                Row(
                    Modifier.animateItem().fillMaxWidth()
                        .clip(RoundedCornerShape(topStart = if (first) 16.dp else 0.dp, topEnd = if (first) 16.dp else 0.dp, bottomStart = if (last) 16.dp else 0.dp, bottomEnd = if (last) 16.dp else 0.dp))
                        .background(AppleColors.card(skin.dark)).clickable { openRoom(r.id) }.padding(start = 12.dp, top = 8.dp, bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Avatar(repo, r.calledName(context), r.avatar, r.network, 42.dp)
                    Column(Modifier.weight(1f).padding(start = 12.dp)) {
                        Text(r.calledName(context), color = skin.text, style = MaterialTheme.typography.bodyLarge, fontWeight = if (r.hasUnread) FontWeight.SemiBold else FontWeight.Normal, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(
                            Networks.name(r.network) + (if (!r.isDm) " · " + tr("Group") else "") + (if (r.archived) " · " + tr("Archived") else ""),
                            color = skin.textDim, style = MaterialTheme.typography.bodySmall, maxLines = 1,
                        )
                    }
                    if (r.hasUnread) Box(Modifier.size(9.dp).clip(CircleShape).background(Color(info.color)))
                    IconButton(onClick = { FolderStore.setRoomInFolder(context, r.id, folder, false) }) { Icon(Icons.Outlined.Close, tr("Take out of the folder"), tint = skin.textDim, modifier = Modifier.size(18.dp)) }
                }
            }
            item {
                Spacer(Modifier.height(20.dp))
                IosGroupedCard {
                    Text(
                        tr("Delete the folder"), color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodyLarge,
                        modifier = Modifier.fillMaxWidth().clickable { deleting = true }.padding(16.dp),
                    )
                }
                Spacer(Modifier.height(28.dp))
            }
        }
    }
    if (editing) FolderEditor(folder, done = { editing = false; if (it != folder) renamed(it) }) { editing = false }
    if (adding) ChatPicker(
        repo, tr("Add to %1\$s", folder), rooms.orEmpty(), chosen = inside.orEmpty().map { it.id }.toSet(),
        done = { ids ->
            val had = inside.orEmpty().map { it.id }.toSet()
            FolderStore.setRoomsInFolder(context, ids - had, folder, true)
            FolderStore.setRoomsInFolder(context, had - ids, folder, false)
            adding = false
        },
    ) { adding = false }
    if (deleting) DeleteFolderDialog(folder, done = { deleting = false; back() }) { deleting = false }
}

private fun ruleText(i: FolderStore.Info): String? {
    if (!i.hasRule) return null
    val parts = buildList {
        if (i.networks.isNotEmpty()) add(i.networks.joinToString(", ") { Networks.name(it) })
        if (i.kind == "dm") add(tr("one-to-one")) else if (i.kind == "group") add(tr("groups"))
        if (i.words.isNotBlank()) add("« ${i.words.trim()} »")
    }
    return tr("Fills by itself: %1\$s", parts.joinToString(" · "))
}

/** A folder's name, look and rule ([folder] null: a new one). */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
fun FolderEditor(folder: String?, done: (String) -> Unit, close: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var name by remember { mutableStateOf(folder.orEmpty()) }
    var info by remember { mutableStateOf(if (folder != null) FolderStore.info(context, folder) else FolderStore.Info(color = FolderColors[FolderStore.folders(context).size % FolderColors.size])) }
    var taken by remember { mutableStateOf(false) }
    ModalBottomSheet(
        onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = AppleColors.groupedBg(skin.dark),
    ) {
        Column(Modifier.fillMaxWidth().imePadding().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).navigationBarsPadding()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(if (folder == null) tr("New folder") else tr("Edit the folder"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.weight(1f))
                TextButton(
                    enabled = name.isNotBlank(),
                    onClick = {
                        val clean = name.trim()
                        if (folder == null) {
                            if (FolderStore.folders(context).any { it.equals(clean, ignoreCase = true) }) { taken = true; return@TextButton }
                            FolderStore.addFolder(context, clean)
                        } else if (!FolderStore.renameFolder(context, folder, clean)) { taken = true; return@TextButton }
                        FolderStore.setInfo(context, clean, info)
                        done(clean)
                    },
                ) { Text(if (folder == null) tr("Create") else tr("Done"), color = if (name.isNotBlank()) skin.accent else skin.textDim, fontWeight = FontWeight.SemiBold) }
            }
            Row(Modifier.padding(vertical = 10.dp).fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark)).padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
                FolderBadge(info, 46.dp)
                Box(Modifier.weight(1f).padding(start = 14.dp)) {
                    if (name.isEmpty()) Text(tr("Folder name"), color = skin.textDim, style = MaterialTheme.typography.titleMedium)
                    BasicTextField(
                        name, { name = it.take(40); taken = false }, singleLine = true, cursorBrush = SolidColor(skin.accent),
                        textStyle = MaterialTheme.typography.titleMedium.copy(color = skin.text), modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
            if (taken) Text(tr("Another folder has this name."), color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(start = 16.dp, bottom = 6.dp))
            FlowRow(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark)).padding(10.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                folderEmoji.forEach { e ->
                    Box(
                        Modifier.size(38.dp).clip(RoundedCornerShape(10.dp)).background(if (info.emoji == e) skin.accent.copy(alpha = 0.25f) else Color.Transparent).clickable { info = info.copy(emoji = e) },
                        contentAlignment = Alignment.Center,
                    ) { Text(e, fontSize = 20.sp) }
                }
            }
            Row(Modifier.padding(top = 10.dp).fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark)).padding(12.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                FolderColors.forEach { c ->
                    Box(
                        Modifier.size(26.dp).clip(CircleShape).background(Color(c)).clickable { info = info.copy(color = c) }
                            .then(if (info.color == c) Modifier.border(2.5.dp, skin.text, CircleShape) else Modifier),
                    )
                }
            }
            Spacer(Modifier.height(14.dp))
            IosGroupedCard {
                IosSettingsRow(
                    title = tr("Show over the chat list"), showChevron = false,
                    trailing = { IosSwitch(info.inBar, { info = info.copy(inBar = it) }) }, onClick = { info = info.copy(inBar = !info.inBar) },
                )
                IosInsetDivider(startIndent = 14.dp)
                IosSettingsRow(
                    title = tr("Out of the main list"), subtitle = tr("Its chats show only in the folder."), showChevron = false,
                    trailing = { IosSwitch(info.apart, { info = info.copy(apart = it) }) }, onClick = { info = info.copy(apart = !info.apart) },
                )
            }
            IosSectionHeader(tr("Fill by itself"))
            IosGroupedCard {
                Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(tr("Networks"), color = skin.textDim, style = MaterialTheme.typography.labelMedium)
                    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf("whatsapp", "instagram", "messenger", "telegram", "signal", "discord", "snapchat", "tiktok").forEach { n ->
                            Choice(Networks.name(n), n in info.networks) { info = info.copy(networks = if (n in info.networks) info.networks - n else info.networks + n) }
                        }
                    }
                    Text(tr("Kind"), color = skin.textDim, style = MaterialTheme.typography.labelMedium)
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        listOf("" to tr("All"), "dm" to tr("One-to-one"), "group" to tr("Groups")).forEach { (k, label) -> Choice(label, info.kind == k) { info = info.copy(kind = k) } }
                    }
                    Text(tr("Name contains"), color = skin.textDim, style = MaterialTheme.typography.labelMedium)
                    Box(Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(AppleColors.cardSecondary(skin.dark)).padding(10.dp)) {
                        if (info.words.isEmpty()) Text(tr("client, project (separate with commas)"), color = skin.textDim, style = MaterialTheme.typography.bodyMedium)
                        BasicTextField(
                            info.words, { info = info.copy(words = it) }, singleLine = true, cursorBrush = SolidColor(skin.accent),
                            textStyle = MaterialTheme.typography.bodyMedium.copy(color = skin.text), modifier = Modifier.fillMaxWidth(),
                        )
                    }
                    Text(tr("A chat goes in when it meets everything chosen here. You can still add or take out any chat by hand."), color = skin.textDim, style = MaterialTheme.typography.bodySmall)
                }
            }
            Spacer(Modifier.height(24.dp))
        }
    }
}

@Composable
internal fun Choice(label: String, on: Boolean, click: () -> Unit) {
    val skin = LocalSkin.current
    Text(
        label, color = if (on) skin.onAccent else skin.text, style = MaterialTheme.typography.labelLarge,
        modifier = Modifier.clip(RoundedCornerShape(50)).background(if (on) skin.accent else AppleColors.cardSecondary(skin.dark)).clickable(onClick = click).padding(horizontal = 14.dp, vertical = 7.dp),
    )
}

/** Choosing chats among all, with search and by network. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatPicker(repo: Repo, title: String, rooms: List<Room>, chosen: Set<String>, done: (Set<String>) -> Unit, close: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var picked by remember { mutableStateOf(chosen) }
    var query by remember { mutableStateOf("") }
    var network by remember { mutableStateOf("") }
    val networks = remember(rooms) { rooms.map { it.network }.distinct() }
    // Those chosen when the sheet opened come first; the list doesn't move while choosing.
    val ordered = remember(rooms) { rooms.filter { !it.request && it.server.isEmpty() }.sortedWith(compareByDescending<Room> { it.id in chosen }.thenByDescending { it.lastTs }) }
    val shown = remember(ordered, query, network) {
        ordered.filter { (network.isEmpty() || it.network == network) && (query.isBlank() || it.name.contains(query.trim(), ignoreCase = true) || it.calledName(context).contains(query.trim(), ignoreCase = true)) }
    }
    ModalBottomSheet(
        onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = AppleColors.groupedBg(skin.dark),
    ) {
        Column(Modifier.fillMaxWidth().fillMaxSize(0.94f).padding(horizontal = 16.dp).imePadding()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                TextButton(onClick = { done(picked) }) { Text(tr("Done") + " (${picked.size})", color = skin.accent, fontWeight = FontWeight.SemiBold) }
            }
            Row(Modifier.padding(vertical = 8.dp).fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(AppleColors.searchFill(skin.dark)).padding(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Icon(Icons.Default.Search, null, tint = skin.textDim, modifier = Modifier.size(18.dp))
                Box(Modifier.weight(1f).padding(start = 8.dp)) {
                    if (query.isEmpty()) Text(tr("Search"), color = skin.textDim)
                    BasicTextField(query, { query = it }, singleLine = true, cursorBrush = SolidColor(skin.accent), textStyle = MaterialTheme.typography.bodyLarge.copy(color = skin.text), modifier = Modifier.fillMaxWidth())
                }
            }
            Row(Modifier.horizontalScroll(rememberScrollState()).padding(bottom = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Choice(tr("All"), network.isEmpty()) { network = "" }
                networks.forEach { n -> Choice(Networks.name(n), network == n) { network = if (network == n) "" else n } }
            }
            LazyColumn(Modifier.weight(1f).clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark))) {
                items(shown, key = { it.id }) { r ->
                    val on = r.id in picked
                    Row(
                        Modifier.fillMaxWidth().clickable { picked = if (on) picked - r.id else picked + r.id }.padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Icon(if (on) Icons.Default.CheckCircle else Icons.Outlined.RadioButtonUnchecked, null, tint = if (on) skin.accent else skin.textDim.copy(alpha = 0.5f), modifier = Modifier.size(24.dp))
                        Spacer(Modifier.width(12.dp))
                        Avatar(repo, r.calledName(context), r.avatar, r.network, 40.dp)
                        Column(Modifier.padding(start = 12.dp)) {
                            Text(r.calledName(context), color = skin.text, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (!r.isDm) Text(tr("Group"), color = skin.textDim, style = MaterialTheme.typography.bodySmall)
                        }
                    }
                }
            }
            Spacer(Modifier.navigationBarsPadding().height(8.dp))
        }
    }
}

/** The folders of one or several chats: tick, or make a new one. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatFoldersSheet(rooms: List<Room>, close: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val ver by FolderStore.version.collectAsState()
    val folders = remember(ver) { FolderStore.folders(context) }
    var creating by remember { mutableStateOf(false) }
    ModalBottomSheet(onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), containerColor = AppleColors.groupedBg(skin.dark)) {
        Column(Modifier.fillMaxWidth().heightIn(max = 560.dp).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).navigationBarsPadding()) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(bottom = 10.dp)) {
                Text(
                    if (rooms.size == 1) tr("Folders for %1\$s", rooms[0].calledName(context)) else tr("Folders for %1\$s", chatsCount(rooms.size)),
                    style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                )
                TextButton(onClick = close) { Text(tr("Done"), color = skin.accent, fontWeight = FontWeight.SemiBold) }
            }
            IosGroupedCard {
                folders.forEach { f ->
                    val info = remember(ver, f) { FolderStore.info(context, f) }
                    val inside = remember(ver, rooms) { FolderStore.members(context, f, rooms).size }
                    val all = inside == rooms.size
                    IosSettingsRow(
                        title = f, subtitle = if (inside in 1 until rooms.size) tr("%1\$s of %2\$s", inside, rooms.size) else "", leading = { FolderBadge(info, 30.dp) }, showChevron = false,
                        trailing = { Icon(if (all) Icons.Default.CheckCircle else Icons.Outlined.RadioButtonUnchecked, null, tint = if (all) skin.accent else skin.textDim.copy(alpha = 0.5f)) },
                        onClick = { FolderStore.setRoomsInFolder(context, rooms.map { it.id }, f, !all) },
                    )
                    IosInsetDivider()
                }
                IosSettingsRow(title = tr("New folder"), icon = Icons.Default.Add, iconColor = skin.accent, showChevron = false, onClick = { creating = true })
            }
            Spacer(Modifier.height(20.dp))
        }
    }
    if (creating) FolderEditor(null, done = { f -> FolderStore.setRoomsInFolder(context, rooms.map { it.id }, f, true); creating = false }) { creating = false }
}

/** The folders over the chat list: a touch shows one, another touch leaves it; a long press manages or deletes it. */
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun FolderBar(selected: String?, rooms: List<Room>, select: (String?) -> Unit, manage: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val ver by FolderStore.version.collectAsState()
    val folders = remember(ver) { FolderStore.folders(context).map { it to FolderStore.info(context, it) }.filter { it.second.inBar } }
    if (folders.isEmpty()) return
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically,
    ) {
        Choice(tr("All"), selected == null) { select(null) }
        folders.forEach { (f, info) ->
            val on = selected == f
            val unread = remember(ver, rooms, f) { FolderStore.members(context, f, rooms).count { it.hasUnread && !it.muted } }
            var menu by remember { mutableStateOf(false) }
            var deleting by remember { mutableStateOf(false) }
            if (deleting) DeleteFolderDialog(f, done = { deleting = false; if (on) select(null) }) { deleting = false }
            Box {
            // A long press offers the folder's own actions, as a chat row does.
            androidx.compose.material3.DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                androidx.compose.material3.DropdownMenuItem(text = { Text(tr("Manage folders")) }, onClick = { menu = false; manage() })
                androidx.compose.material3.DropdownMenuItem(text = { Text(tr("Delete the folder"), color = AppleColors.iosRed(skin.dark)) }, onClick = { menu = false; deleting = true })
            }
            Row(
                Modifier.clip(RoundedCornerShape(50)).background(if (on) Color(info.color) else AppleColors.cardSecondary(skin.dark))
                    .combinedClickable(onLongClick = { menu = true }) { select(if (on) null else f) }.padding(horizontal = 12.dp, vertical = 7.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(info.emoji, fontSize = 13.sp, lineHeight = 16.sp)
                Text(f, color = if (on) Color.White else skin.text, style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(start = 6.dp))
                if (unread > 0) Text(
                    "$unread", color = if (on) Color(info.color) else Color.White, style = MaterialTheme.typography.labelSmall,
                    modifier = Modifier.padding(start = 6.dp).clip(CircleShape).background(if (on) Color.White else Color(info.color)).padding(horizontal = 6.dp, vertical = 1.dp),
                )
            }
            }
        }
        Icon(
            Icons.Default.Edit, tr("Manage folders"), tint = skin.textDim,
            modifier = Modifier.clip(CircleShape).clickable(onClick = manage).padding(8.dp).size(16.dp),
        )
    }
}
