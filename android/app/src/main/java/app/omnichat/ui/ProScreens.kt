package app.omnichat.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Reply
import androidx.compose.material.icons.filled.BarChart
import androidx.compose.material.icons.filled.Bolt
import androidx.compose.material.icons.filled.Campaign
import androidx.compose.material.icons.filled.ContactPage
import androidx.compose.material.icons.filled.DoneAll
import androidx.compose.material.icons.filled.FilterList
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.Nightlight
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.TableView
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimePicker
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.AwayMessage
import app.omnichat.ContactNotes
import app.omnichat.FolderStore
import app.omnichat.Networks
import app.omnichat.OmniApp
import app.omnichat.QuickReplies
import app.omnichat.Repo
import app.omnichat.Room
import app.omnichat.StatsFilter
import app.omnichat.calledName
import app.omnichat.shown
import app.omnichat.statusName
import app.omnichat.tr
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

private val proGradient = listOf(Color(0xFF0A84FF), Color(0xFF5E5CE6))

/** Everything for work, in one place. */
@Composable
fun ProScreen(
    openFolders: () -> Unit, openBroadcast: () -> Unit, openBroadcasts: () -> Unit, openReplies: () -> Unit, openScheduled: () -> Unit,
    openFollowUps: () -> Unit, openCards: () -> Unit, openAway: () -> Unit, openStats: () -> Unit, openAudience: () -> Unit, back: () -> Unit,
) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val awayVer by AwayMessage.version.collectAsState()
    val away = remember(awayVer) { AwayMessage.settings(context) }
    val fv by FolderStore.version.collectAsState()
    val folders = remember(fv) { FolderStore.folders(context).size }
    val qv by QuickReplies.version.collectAsState()
    val replies = remember(qv) { QuickReplies.all(context).size }
    @Composable
    fun Item(perk: Upsell.Perk?, title: String, text: String, icon: androidx.compose.ui.graphics.vector.ImageVector, color: Color, go: () -> Unit) = IosSettingsRow(
        title = title, subtitle = text, icon = icon, iconColor = color, plan = perk?.let { lockedTier(it) } ?: 0,
        onClick = { if (perk == null) go() else Upsell.gate(perk) { go() } },
    )
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Work"), backLabel = tr("Settings"), onBack = back)
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            item {
                Column(Modifier.padding(top = 6.dp).fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(Brush.linearGradient(proGradient)).padding(18.dp)) {
                    Text(tr("Your clients, all networks together"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = Color.White)
                    Text(tr("Sort them, write to all of them at once, answer faster and forget no one. Everything stays on this phone."), style = MaterialTheme.typography.bodyMedium, color = Color.White.copy(alpha = 0.92f), modifier = Modifier.padding(top = 6.dp))
                }
            }
            item { IosSectionHeader(tr("Organise")) }
            item {
                IosGroupedCard {
                    Item(null, tr("Folders"), if (folders == 0) tr("Clients, team, suppliers…") else if (folders == 1) tr("1 folder") else tr("%1\$s folders", folders), Icons.Default.Folder, AppleColors.iosIndigo(skin.dark), openFolders)
                    IosInsetDivider()
                    Item(Upsell.Perk.CARDS, tr("Client cards"), tr("Status, company, e-mail, phone, notes; spreadsheet export"), Icons.Default.ContactPage, AppleColors.iosGreen(skin.dark), openCards)
                    IosInsetDivider()
                    Item(Upsell.Perk.FOLLOW_UPS, tr("Follow-ups"), tr("Who waits for you, who never answered"), Icons.AutoMirrored.Filled.Reply, AppleColors.iosOrange(skin.dark), openFollowUps)
                }
            }
            item { IosSectionHeader(tr("Write")) }
            item {
                IosGroupedCard {
                    Item(Upsell.Perk.BROADCAST, tr("New group message"), tr("Each receives it in their own chat"), Icons.Default.Campaign, skin.accent, openBroadcast)
                    IosInsetDivider()
                    Item(Upsell.Perk.BROADCAST, tr("Group messages"), tr("What you sent to several chats at once, and who answered"), Icons.Default.TableView, AppleColors.iosPurple(skin.dark), openBroadcasts)
                    IosInsetDivider()
                    Item(Upsell.Perk.QUICK_REPLIES, tr("Quick replies"), if (replies == 0) tr("The texts you write often, with a shortcut") else if (replies == 1) tr("1 text") else tr("%1\$s texts", replies), Icons.Default.Bolt, AppleColors.iosYellow(skin.dark), openReplies)
                    IosInsetDivider()
                    Item(Upsell.Perk.SCHEDULED, tr("Scheduled messages"), tr("Messages waiting to be sent"), Icons.Default.Schedule, AppleColors.iosPink(skin.dark), openScheduled)
                    IosInsetDivider()
                    Item(Upsell.Perk.AWAY, tr("Away message"), if (away.on) tr("Turned on") else tr("Answers outside your working hours"), Icons.Default.Nightlight, AppleColors.iosIndigo(skin.dark), openAway)
                }
            }
            item { IosSectionHeader(tr("Measure")) }
            item {
                IosGroupedCard { Item(Upsell.Perk.STATS, tr("Statistics"), tr("Messages, time to answer, busiest hours"), Icons.Default.BarChart, AppleColors.iosGreen(skin.dark), openStats)
                    IosInsetDivider()
                    Item(Upsell.Perk.AUDIENCE, tr("My audience"), tr("Your Instagram followers: who came, who left, who doesn't follow back"), Icons.Default.Groups, AppleColors.iosPink(skin.dark), openAudience)
                }
                Spacer(Modifier.height(24.dp))
            }
        }
    }
}

// ---- Follow-ups ----

/** Who waits for an answer, and who was written to without answering. */
@Composable
fun FollowUpsScreen(repo: Repo, openRoom: (String) -> Unit, writeTo: (List<String>) -> Unit, back: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var rooms by remember { mutableStateOf(InboxMemory.rooms.value) }
    var mine by rememberSaveable { mutableStateOf(false) }
    var days by rememberSaveable { mutableStateOf(1) }
    var folder by rememberSaveable { mutableStateOf("") }
    LaunchedEffect(Unit) {
        delay(320)
        suspend fun load() { rooms = runCatching { repo.rooms() }.getOrDefault(rooms.orEmpty()) }
        load()
        OmniApp.instance.changes.collect { if (it.kind == "room") { delay(800); load() } }
    }
    val now = System.currentTimeMillis()
    // Which chats wait: the engine says (Plus, checked there); none without the plan.
    var waiting by remember { mutableStateOf<List<String>?>(null) }
    LaunchedEffect(rooms, mine, days) {
        waiting = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            runCatching { org.json.JSONArray(app.omnichat.PaidStore.engine()!!.followUps(mine, days.toUInt())) }.getOrNull()
                ?.let { a -> (0 until a.length()).map { a.getString(it) } }.orEmpty()
        }
    }
    val list = remember(rooms, waiting, folder) {
        val pool = if (folder.isEmpty()) rooms.orEmpty() else FolderStore.members(context, folder, rooms.orEmpty())
        val ids = waiting.orEmpty().withIndex().associate { (i, id) -> id to i }
        pool.filter { it.id in ids && it.preview.isNotEmpty() && !isSnapNotice(it.preview) }.sortedBy { ids[it.id] }
    }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Follow-ups"), backLabel = tr("Work"), onBack = back)
        Column(Modifier.padding(horizontal = 16.dp, vertical = 6.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Choice(tr("To answer"), !mine) { mine = false }
                Choice(tr("Without an answer"), mine) { mine = true }
            }
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf(0 to tr("All"), 1 to tr("1 day"), 3 to tr("3 days"), 7 to tr("1 week"), 30 to tr("1 month")).forEach { (d, l) -> Choice(if (d == 0) l else "> $l", days == d) { days = d } }
            }
            val folders = FolderStore.folders(context)
            if (folders.isNotEmpty()) Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Choice(tr("All folders"), folder.isEmpty()) { folder = "" }
                folders.forEach { f -> Choice(FolderStore.info(context, f).emoji + " " + f, folder == f) { folder = if (folder == f) "" else f } }
            }
        }
        LazyColumn(Modifier.weight(1f).padding(horizontal = 16.dp)) {
            // Still loading: the grey outline of the rows.
            if (rooms == null || waiting == null) item { SkeletonRows(rows = 5, avatar = 42.dp) }
            else if (list.isEmpty()) item {
                // A folder or a wait chosen: one touch shows all of them again.
                val narrowed = folder.isNotEmpty() || days != 0
                EmptyState(
                    icon = Icons.Default.DoneAll,
                    text = if (mine) tr("Everyone answered you.") else tr("You answered everyone."),
                    action = if (narrowed) tr("Show all") else "",
                    onAction = if (narrowed) ({ folder = ""; days = 0 }) else null,
                )
            }
            items(list, key = { it.id }) { r ->
                Row(
                    Modifier.animateItem().padding(top = 8.dp).fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark)).clickable { openRoom(r.id) }.padding(12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Avatar(repo, r.calledName(context), r.avatar, r.network, 42.dp)
                    Column(Modifier.weight(1f).padding(start = 12.dp)) {
                        Text(r.calledName(context), color = skin.text, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        if (!app.omnichat.Shield.isLocked(context, r.id)) Text((if (mine) tr("You: ") else "") + r.shownPreview, color = skin.textDim, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    Text(waited(now - r.lastTs), color = if (now - r.lastTs > 3 * 86_400_000L) AppleColors.iosOrange(skin.dark) else skin.textDim, style = MaterialTheme.typography.labelMedium, modifier = Modifier.padding(start = 8.dp))
                }
            }
            item { Spacer(Modifier.height(16.dp)) }
        }
        if (mine && list.isNotEmpty()) androidx.compose.material3.Button(
            onClick = { Upsell.gate(Upsell.Perk.BROADCAST) { writeTo(list.map { it.id }.take(app.omnichat.Broadcasts.MAX)) } },
            colors = androidx.compose.material3.ButtonDefaults.buttonColors(containerColor = skin.accent, contentColor = skin.onAccent),
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp).fillMaxWidth().navigationBarsPadding().height(50.dp),
        ) { Text(tr("Write to them again (%1\$s)", list.size), fontWeight = FontWeight.SemiBold) }
        else Spacer(Modifier.navigationBarsPadding())
    }
}

private fun waited(ms: Long): String = when {
    ms < 3_600_000 -> tr("%1\$s min", (ms / 60_000).coerceAtLeast(1))
    ms < 86_400_000 -> tr("%1\$s h", ms / 3_600_000)
    else -> tr("%1\$s d", ms / 86_400_000)
}

// ---- Client cards ----

@Composable
private fun statusColor(status: String): Color = when (status) {
    "lead" -> AppleColors.iosOrange(LocalSkin.current.dark)
    "talks" -> Color(0xFF0A84FF)
    "client" -> AppleColors.iosGreen(LocalSkin.current.dark)
    "done" -> Color(0xFF8E8E93)
    else -> LocalSkin.current.textDim
}

/** The people with a card, by status. */
@Composable
fun CardsScreen(repo: Repo, openRoom: (String) -> Unit, back: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    val ver by ContactNotes.version.collectAsState()
    val cards = remember(ver) { ContactNotes.all(context) }
    var rooms by remember { mutableStateOf<List<Room>?>(null) }
    var query by rememberSaveable { mutableStateOf("") }
    var status by rememberSaveable { mutableStateOf<String?>(null) }
    var editing by remember { mutableStateOf<Room?>(null) }
    var adding by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) { delay(320); rooms = runCatching { (repo.rooms() + repo.rooms(archived = true)).distinctBy { it.id }.filter { it.server.isEmpty() && !it.request } }.getOrDefault(emptyList()) }
    val shown = remember(rooms, cards, query, status) {
        rooms.orEmpty().filter { r ->
            val c = cards[r.id] ?: return@filter false
            (status == null || c.status == status) && (query.isBlank() || listOf(r.calledName(context), c.company, c.email, c.phone, c.note).any { it.contains(query.trim(), ignoreCase = true) })
        }.sortedWith(compareBy<Room> { ContactNotes.statuses.indexOf(cards[it.id]?.status.orEmpty()).let { i -> if (i == 0) 9 else i } }.thenBy { it.calledName(context).lowercase() })
    }
    fun export(list: List<Room>) = scope.launch {
        runCatching { shareFile(context, ContactNotes.export(context, list), "text/csv") }.onFailure { error = it.shown }
    }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Client cards"), backLabel = tr("Work"), onBack = back, trailing = {
            Text(tr("Add"), color = skin.accent, fontWeight = FontWeight.SemiBold, modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable { adding = true }.padding(8.dp))
        })
        Row(Modifier.padding(horizontal = 16.dp, vertical = 6.dp).fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(AppleColors.searchFill(skin.dark)).padding(10.dp), verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Default.Search, null, tint = skin.textDim, modifier = Modifier.size(18.dp))
            Box(Modifier.weight(1f).padding(start = 8.dp)) {
                if (query.isEmpty()) Text(tr("Name, company, e-mail, note…"), color = skin.textDim)
                BasicTextField(query, { query = it }, singleLine = true, cursorBrush = SolidColor(skin.accent), textStyle = MaterialTheme.typography.bodyLarge.copy(color = skin.text), modifier = Modifier.fillMaxWidth())
            }
        }
        Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 16.dp, vertical = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Choice(tr("All") + " ${cards.size}", status == null) { status = null }
            ContactNotes.statuses.drop(1).forEach { s -> Choice(statusName(s) + " ${cards.values.count { it.status == s }}", status == s) { status = if (status == s) null else s } }
        }
        LazyColumn(Modifier.weight(1f).padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            // Still loading: the grey outline of the rows.
            if (rooms == null) item { SkeletonRows(rows = 5, avatar = 42.dp) }
            else if (shown.isEmpty()) item {
                if (cards.isEmpty()) EmptyState(
                    icon = Icons.Default.ContactPage,
                    text = tr("No card yet. Add someone, or fill the card in a chat's info."),
                    action = tr("Add"),
                    onAction = { adding = true },
                ) else EmptyState(
                    icon = Icons.Default.FilterList,
                    text = tr("Nothing here"),
                    action = tr("Show all"),
                    onAction = { status = null; query = "" },
                )
            }
            items(shown, key = { it.id }) { r ->
                val c = cards[r.id] ?: ContactNotes.Card()
                Row(
                    Modifier.animateItem().padding(top = 8.dp).fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark)).clickable { editing = r }.padding(12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Avatar(repo, r.calledName(context), r.avatar, r.network, 42.dp)
                    Column(Modifier.weight(1f).padding(start = 12.dp)) {
                        Text(r.calledName(context), color = skin.text, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        val sub = listOf(c.company, c.value, c.note.lineSequence().firstOrNull().orEmpty()).filter { it.isNotBlank() }.joinToString(" · ")
                        if (sub.isNotEmpty()) Text(sub, color = skin.textDim, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    if (c.status.isNotEmpty()) StatusPill(c.status)
                }
            }
            item {
                if (shown.isNotEmpty()) Box(Modifier.padding(top = 18.dp)) {
                    IosGroupedCard {
                        IosSettingsRow(title = tr("Export as a spreadsheet"), subtitle = tr("For Excel, Numbers or Google Sheets"), icon = Icons.Default.TableView, iconColor = AppleColors.iosGreen(skin.dark), onClick = { export(shown) })
                    }
                }
                error?.let { Text(it, color = AppleColors.iosRed(skin.dark), modifier = Modifier.padding(12.dp)) }
                Spacer(Modifier.height(24.dp))
            }
        }
    }
    editing?.let { r -> CardSheet(r, openRoom = { openRoom(r.id) }) { editing = null } }
    if (adding) ChatPicker(repo, tr("Client cards"), rooms.orEmpty(), cards.keys, done = { ids ->
        (ids - cards.keys).forEach { ContactNotes.set(context, it, ContactNotes.of(context, it).copy(status = "lead")) }
        adding = false
    }) { adding = false }
}

@Composable
private fun StatusPill(status: String) = Text(
    statusName(status), color = Color.White, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold,
    modifier = Modifier.padding(start = 8.dp).clip(CircleShape).background(statusColor(status)).padding(horizontal = 9.dp, vertical = 3.dp),
)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun CardSheet(room: Room, openRoom: (() -> Unit)?, close: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    ModalBottomSheet(onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), containerColor = AppleColors.groupedBg(skin.dark)) {
        Column(Modifier.fillMaxWidth().imePadding().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).navigationBarsPadding()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(room.calledName(context), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                if (openRoom != null) TextButton(onClick = { close(); openRoom() }) { Text(tr("Open the chat"), color = skin.accent) }
            }
            CardFields(room.id, full = true)
            TextButton(onClick = { ContactNotes.set(context, room.id, ContactNotes.Card()); close() }, modifier = Modifier.padding(vertical = 8.dp)) { Text(tr("Delete the card"), color = AppleColors.iosRed(skin.dark)) }
            Spacer(Modifier.height(16.dp))
        }
    }
}

/** The fields of a card, kept as they are typed. */
@Composable
private fun CardFields(roomId: String, full: Boolean) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var card by remember(roomId) { mutableStateOf(ContactNotes.of(context, roomId)) }
    fun put(c: ContactNotes.Card) { card = c; ContactNotes.set(context, roomId, c) }
    @Composable
    fun Field(label: String, value: String, kind: KeyboardType = KeyboardType.Text, lines: Boolean = false, set: (String) -> Unit) {
        Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 9.dp)) {
            Text(label, color = skin.textDim, style = MaterialTheme.typography.labelSmall)
            BasicTextField(
                value, set, singleLine = !lines, cursorBrush = SolidColor(skin.accent), textStyle = MaterialTheme.typography.bodyLarge.copy(color = skin.text),
                keyboardOptions = KeyboardOptions(keyboardType = kind), modifier = Modifier.fillMaxWidth().padding(top = 2.dp).heightIn(min = if (lines) 48.dp else 0.dp),
            )
        }
    }
    if (full) Row(Modifier.horizontalScroll(rememberScrollState()).padding(vertical = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        ContactNotes.statuses.forEach { s ->
            val on = card.status == s
            Text(
                statusName(s), color = if (on) Color.White else skin.text, style = MaterialTheme.typography.labelLarge,
                modifier = Modifier.clip(CircleShape).background(if (on) statusColor(s) else AppleColors.cardSecondary(skin.dark)).clickable { put(card.copy(status = s)) }.padding(horizontal = 14.dp, vertical = 7.dp),
            )
        }
    }
    IosGroupedCard {
        if (full) {
            Field(tr("Company"), card.company) { put(card.copy(company = it)) }
            IosInsetDivider(startIndent = 14.dp)
            Field(tr("Email"), card.email, KeyboardType.Email) { put(card.copy(email = it)) }
            IosInsetDivider(startIndent = 14.dp)
            Field(tr("Phone"), card.phone, KeyboardType.Phone) { put(card.copy(phone = it)) }
            IosInsetDivider(startIndent = 14.dp)
            Field(tr("Address"), card.address) { put(card.copy(address = it)) }
            IosInsetDivider(startIndent = 14.dp)
            Field(tr("Value (quote, order…)"), card.value) { put(card.copy(value = it)) }
            IosInsetDivider(startIndent = 14.dp)
        }
        Field(tr("Private note"), card.note, lines = true) { put(card.copy(note = it)) }
    }
}

/** In a chat's info: the private note, and the client card. */
@Composable
fun ContactNoteCard(room: Room?, roomId: String) {
    val skin = LocalSkin.current
    var open by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val ver by ContactNotes.version.collectAsState()
    val card = remember(ver, roomId) { ContactNotes.of(context, roomId) }
    Column(Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
        androidx.compose.runtime.key(open) { CardFields(roomId, full = false) }
        Row(
            Modifier.padding(top = 4.dp).clip(RoundedCornerShape(10.dp)).clickable { Upsell.gate(Upsell.Perk.CARDS) { open = true } }.padding(horizontal = 6.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.Default.ContactPage, null, tint = skin.accent, modifier = Modifier.size(18.dp))
            Text(tr("Client card"), color = skin.accent, modifier = Modifier.padding(start = 8.dp))
            if (card.status.isNotEmpty()) StatusPill(card.status)
        }
    }
    if (open && room != null) CardSheet(room, openRoom = null) { open = false }
}

// ---- Away message ----

@OptIn(ExperimentalMaterial3Api::class, androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun AwayScreen(back: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var s by remember { mutableStateOf(AwayMessage.settings(context)) }
    var picking by remember { mutableStateOf("") }
    fun put(n: AwayMessage.Settings) { s = n; AwayMessage.save(context, n) }
    fun clock(m: Int) = "%02d:%02d".format(m / 60, m % 60)
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Away message"), backLabel = tr("Work"), onBack = back)
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp).imePadding(), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            item {
                Spacer(Modifier.height(8.dp))
                IosGroupedCard {
                    IosSettingsRow(
                        title = tr("Answer when I'm away"), subtitle = if (s.text.isBlank()) tr("Write the message first.") else tr("Once per person every 12 hours, in one-to-one chats."), showChevron = false,
                        trailing = { IosSwitch(s.on, { put(s.copy(on = it && s.text.isNotBlank())) }) }, onClick = { put(s.copy(on = !s.on && s.text.isNotBlank())) },
                    )
                }
                IosSectionHeader(tr("Message"))
                IosGroupedCard {
                    Column(Modifier.padding(14.dp)) {
                        Box(Modifier.fillMaxWidth().heightIn(min = 90.dp)) {
                            if (s.text.isEmpty()) Text(tr("Hello {first}, I'm away for now. I'll answer you as soon as I'm back."), color = skin.textDim, style = MaterialTheme.typography.bodyLarge)
                            EndField(s.text, { put(s.copy(text = it, on = s.on && it.isNotBlank())) }, cursorBrush = SolidColor(skin.accent), textStyle = MaterialTheme.typography.bodyLarge.copy(color = skin.text), modifier = Modifier.fillMaxWidth().heightIn(min = 90.dp))
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.padding(top = 8.dp)) {
                            Choice("+ " + tr("First name"), false) { put(s.copy(text = s.text + tr("{first}"))) }
                            if (s.text.isEmpty()) Choice(tr("Use the example"), false) { put(s.copy(text = tr("Hello {first}, I'm away for now. I'll answer you as soon as I'm back."))) }
                        }
                    }
                }
                val always = s.from == s.to
                IosSectionHeader(tr("Opening hours"))
                IosGroupedCard {
                    IosSettingsRow(title = tr("Always away"), subtitle = tr("Holidays, sick leave…"), showChevron = false, trailing = { IosSwitch(always, { put(if (it) s.copy(from = 0, to = 0) else s.copy(from = 540, to = 1080)) }) }, onClick = { put(if (!always) s.copy(from = 0, to = 0) else s.copy(from = 540, to = 1080)) })
                    if (!always) {
                        IosInsetDivider(startIndent = 14.dp)
                        IosSettingsRow(title = tr("From"), valueText = clock(s.from), onClick = { picking = "from" })
                        IosInsetDivider(startIndent = 14.dp)
                        IosSettingsRow(title = tr("To"), valueText = clock(s.to), onClick = { picking = "to" })
                        IosInsetDivider(startIndent = 14.dp)
                        Row(Modifier.fillMaxWidth().padding(12.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                            (1..7).forEach { d ->
                                val on = d in s.workDays
                                val letter = java.time.DayOfWeek.of(d).getDisplayName(java.time.format.TextStyle.NARROW, java.util.Locale.getDefault())
                                Box(Modifier.size(38.dp).clip(CircleShape).background(if (on) skin.accent else AppleColors.cardSecondary(skin.dark)).clickable { put(s.copy(workDays = if (on) s.workDays - d else s.workDays + d)) }, contentAlignment = Alignment.Center) {
                                    Text(letter, color = if (on) skin.onAccent else skin.text, fontWeight = FontWeight.SemiBold)
                                }
                            }
                        }
                    }
                }
                if (!always) Text(
                    tr("Outside these hours, Mosaik answers for you."),
                    color = skin.textDim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 6.dp),
                )
                IosSectionHeader(tr("Where"))
                IosGroupedCard {
                    Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            listOf("whatsapp", "instagram", "telegram", "discord").forEach { n -> Choice(Networks.name(n), n in s.networks) { put(s.copy(networks = if (n in s.networks) s.networks - n else s.networks + n)) } }
                        }
                        val folders = FolderStore.folders(context)
                        if (folders.isNotEmpty()) androidx.compose.foundation.layout.FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Choice(tr("All chats"), s.folder.isEmpty()) { put(s.copy(folder = "")) }
                            folders.forEach { f -> Choice(FolderStore.info(context, f).emoji + " " + f, s.folder == f) { put(s.copy(folder = f)) } }
                        }
                    }
                }
                Text(
                    tr("The phone must be on and connected. Nothing is sent to groups, to message requests, to muted chats, nor to someone you wrote to in the last 15 minutes."),
                    color = skin.textDim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(14.dp),
                )
                // WhatsApp forbids automatic messages: say so while it is chosen.
                if ("whatsapp" in s.networks) Text(
                    tr("WhatsApp doesn't allow automatic messages and can restrict an account that sends many. Keep the message short and personal, and switch it off when you don't need it."),
                    color = AppleColors.iosOrange(skin.dark), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(horizontal = 14.dp),
                )
                // Room under the last text, so it scrolls clear of the gesture bar.
                Spacer(Modifier.height(48.dp))
            }
        }
    }
    if (picking.isNotEmpty()) {
        val at = if (picking == "from") s.from else s.to
        val state = rememberTimePickerState(at / 60, at % 60, is24Hour = true)
        androidx.compose.material3.AlertDialog(
            onDismissRequest = { picking = "" },
            text = { TimePicker(state) },
            confirmButton = {
                TextButton(onClick = {
                    val m = state.hour * 60 + state.minute
                    put(if (picking == "from") s.copy(from = m) else s.copy(to = m))
                    picking = ""
                }) { Text(tr("Done"), color = skin.accent) }
            },
            dismissButton = { TextButton(onClick = { picking = "" }) { Text(tr("Cancel")) } },
        )
    }
}

// ---- Statistics ----

@Composable
fun StatsScreen(repo: Repo, openRoom: (String) -> Unit, back: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var days by rememberSaveable { mutableStateOf(30) }
    var stats by remember { mutableStateOf<JSONObject?>(null) }
    var rooms by remember { mutableStateOf<Map<String, Room>>(emptyMap()) }
    val filterVer by StatsFilter.version.collectAsState()
    val filter = remember(filterVer) { StatsFilter.settings(context) }
    var choosing by remember { mutableStateOf(false) }
    var first by remember { mutableStateOf(true) }
    LaunchedEffect(days, filterVer) {
        // Waits for the screen's slide on the first load only; a changed filter shows at once.
        if (first) delay(320)
        first = false
        val all = runCatching { repo.rooms() + repo.rooms(archived = true) }.getOrDefault(rooms.values.toList())
        rooms = all.associateBy { it.id }
        stats = runCatching { repo.activityStats(days, StatsFilter.engineJson(context, filter, all)) }.getOrNull()
    }
    if (choosing) StatsFilterSheet(repo, filter, rooms) { choosing = false }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Statistics"), backLabel = tr("Work"), onBack = back)
        Row(Modifier.padding(horizontal = 16.dp, vertical = 6.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf(7, 30, 90).forEach { d -> Choice(tr("%1\$s days", d), days == d) { days = d } }
        }
        IosGroupedCard(Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
            IosSettingsRow(
                title = tr("What's counted"),
                subtitle = when {
                    filter.folder.isNotEmpty() -> tr("Folder %1\$s", filter.folder)
                    filter.changes == 0 -> tr("Every account, one-to-one chats")
                    else -> tr("%1\$s things left out or added", filter.changes)
                },
                icon = Icons.Default.FilterList,
                iconColor = skin.accent,
                onClick = { choosing = true },
            )
        }
        val o = stats ?: return@Column
        fun arr(k: String) = o.optJSONArray(k)?.let { a -> (0 until a.length()).map { a.getJSONObject(it) } }.orEmpty()
        val perDay = arr("days")
        val received = perDay.sumOf { it.optInt("in") }
        val sent = perDay.sumOf { it.optInt("out") }
        val inColor = Color(0xFF0A84FF)
        val outColor = AppleColors.iosGreen(skin.dark)
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            item {
                @Composable
                fun Tile(value: String, label: String, modifier: Modifier) = Column(modifier.clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark)).padding(14.dp)) {
                    Text(value, color = skin.text, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
                    Text(label, color = skin.textDim, style = MaterialTheme.typography.bodySmall)
                }
                Row(Modifier.padding(top = 6.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Tile("$received", tr("received"), Modifier.weight(1f))
                    Tile("$sent", tr("sent"), Modifier.weight(1f))
                }
                Row(Modifier.padding(top = 10.dp).height(androidx.compose.foundation.layout.IntrinsicSize.Max), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Tile(if (o.optInt("answered") == 0) "–" else waited(o.optLong("answer_ms")), tr("usual time to answer"), Modifier.weight(1f).fillMaxHeight())
                    Tile("${o.optInt("waiting")}", tr("wait for your answer"), Modifier.weight(1f).fillMaxHeight())
                }
                IosSectionHeader(tr("Per day"))
                IosGroupedCard {
                    Column(Modifier.padding(14.dp)) {
                        Row(horizontalArrangement = Arrangement.spacedBy(14.dp)) { Legend(inColor, tr("Received")); Legend(outColor, tr("Sent")) }
                        val today = (System.currentTimeMillis() + java.util.TimeZone.getDefault().getOffset(System.currentTimeMillis())) / 86_400_000L
                        val byDay = perDay.associateBy { it.optLong("day") }
                        val cols = (today - days + 1..today).map { d -> (byDay[d]?.optInt("in") ?: 0) to (byDay[d]?.optInt("out") ?: 0) }
                        val top = cols.maxOfOrNull { it.first + it.second }?.coerceAtLeast(1) ?: 1
                        Text(tr("at most %1\$s in a day", top), color = skin.textDim, style = MaterialTheme.typography.labelSmall, modifier = Modifier.padding(top = 8.dp))
                        Canvas(Modifier.padding(top = 4.dp).fillMaxWidth().height(120.dp)) {
                            val w = size.width / cols.size
                            cols.forEachIndexed { i, (a, b) ->
                                val ha = size.height * a / top
                                val hb = size.height * b / top
                                val x = i * w + w * 0.14f
                                val bw = w * 0.72f
                                val gap = if (ha > 0 && hb > 0) 2f else 0f
                                if (ha > 0) drawRoundRect(inColor, Offset(x, size.height - ha), Size(bw, ha), CornerRadius(bw * 0.25f))
                                if (hb > 0) drawRoundRect(outColor, Offset(x, size.height - ha - hb), Size(bw, (hb - gap).coerceAtLeast(1f)), CornerRadius(bw * 0.25f))
                            }
                        }
                        Row(Modifier.padding(top = 4.dp)) {
                            val f = java.text.SimpleDateFormat("d MMM", java.util.Locale.getDefault())
                            Text(f.format(java.util.Date(System.currentTimeMillis() - (days - 1) * 86_400_000L)), color = skin.textDim, style = MaterialTheme.typography.labelSmall, modifier = Modifier.weight(1f))
                            Text(tr("Today"), color = skin.textDim, style = MaterialTheme.typography.labelSmall)
                        }
                    }
                }
                IosSectionHeader(tr("When people write to you"))
                IosGroupedCard {
                    Column(Modifier.padding(14.dp)) {
                        val hours = o.optJSONArray("hours")?.let { a -> (0 until a.length()).map { a.getInt(it) } }.orEmpty()
                        val top = hours.maxOrNull()?.coerceAtLeast(1) ?: 1
                        val best = hours.indexOf(hours.maxOrNull() ?: 0)
                        if (received > 0) Text(tr("Most often around %1\$s h", best), color = skin.text, style = MaterialTheme.typography.bodyMedium)
                        Canvas(Modifier.padding(top = 8.dp).fillMaxWidth().height(80.dp)) {
                            val w = size.width / 24
                            hours.forEachIndexed { i, n ->
                                val h = size.height * n / top
                                if (h > 0) drawRoundRect(if (i == best) inColor else inColor.copy(alpha = 0.45f), Offset(i * w + w * 0.14f, size.height - h), Size(w * 0.72f, h), CornerRadius(w * 0.2f))
                            }
                        }
                        Row(Modifier.fillMaxWidth().padding(top = 4.dp), horizontalArrangement = Arrangement.SpaceBetween) { listOf("0 h", "6 h", "12 h", "18 h", "23 h").forEach { Text(it, color = skin.textDim, style = MaterialTheme.typography.labelSmall) } }
                    }
                }
                IosSectionHeader(tr("By network"))
                IosGroupedCard {
                    arr("networks").sortedByDescending { it.optInt("in") + it.optInt("out") }.forEachIndexed { i, n ->
                        if (i > 0) IosInsetDivider()
                        IosSettingsRow(title = Networks.name(n.optString("network")), leading = { NetworkIcon(n.optString("network"), 29.dp) }, subtitle = tr("%1\$s received · %2\$s sent", n.optInt("in"), n.optInt("out")), showChevron = false)
                    }
                }
                IosSectionHeader(tr("Most active chats"))
                IosGroupedCard {
                    arr("chats").mapNotNull { c -> rooms[c.optString("room")]?.let { it to c } }.forEachIndexed { i, (r, c) ->
                        if (i > 0) IosInsetDivider()
                        IosSettingsRow(
                            title = r.calledName(context), leading = { Avatar(repo, r.calledName(context), r.avatar, r.network, 32.dp) },
                            subtitle = tr("%1\$s received · %2\$s sent", c.optInt("in"), c.optInt("out")), showChevron = false,
                            trailing = {
                                // A personal chat among work ones: out of the figures in one tap (back from "What's counted").
                                androidx.compose.material3.IconButton(onClick = { StatsFilter.save(context, filter.copy(skipRooms = filter.skipRooms + r.id)) }) {
                                    Icon(Icons.Default.VisibilityOff, contentDescription = tr("Don't count this chat"), tint = skin.textDim)
                                }
                            },
                            onClick = { openRoom(r.id) },
                        )
                    }
                }
                Text(tr(if (filter.groups) "Counted on this phone, from the chats it has. Time to answer counts one-to-one chats only." else "Counted on this phone, from the one-to-one chats it has."), color = skin.textDim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(14.dp))
                Spacer(Modifier.height(20.dp))
            }
        }
    }
}

@Composable
private fun Legend(color: Color, label: String) = Row(verticalAlignment = Alignment.CenterVertically) {
    Box(Modifier.size(9.dp).clip(CircleShape).background(color))
    Text(label, color = LocalSkin.current.text, style = MaterialTheme.typography.labelMedium, modifier = Modifier.padding(start = 6.dp))
}

/** What the statistics count: networks, each account, groups, archived chats, one folder, chats left out. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun StatsFilterSheet(repo: Repo, filter: StatsFilter.Settings, rooms: Map<String, Room>, close: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var nets by remember { mutableStateOf<List<app.omnichat.NetworkInfo>>(emptyList()) }
    LaunchedEffect(Unit) { nets = runCatching { repo.networks().filter { it.logins.isNotEmpty() } }.getOrDefault(emptyList()) }
    fun put(f: StatsFilter.Settings) = StatsFilter.save(context, f)
    val folders = remember { FolderStore.folders(context) }
    ModalBottomSheet(onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), containerColor = AppleColors.groupedBg(skin.dark)) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).navigationBarsPadding()) {
            Text(tr("What's counted"), color = skin.text, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            Text(tr("Leave out what isn't work, such as a personal account. Only the figures change: your chats stay as they are."), color = skin.textDim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 4.dp))
            if (folders.isNotEmpty()) {
                IosSectionHeader(tr("Folder"))
                Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Choice(tr("All chats"), filter.folder.isEmpty()) { put(filter.copy(folder = "")) }
                    folders.forEach { f -> Choice(f, filter.folder == f) { put(filter.copy(folder = f)) } }
                }
            }
            IosSectionHeader(tr("Chats"))
            IosGroupedCard {
                IosSettingsRow(title = tr("Group chats"), subtitle = tr("Discord servers and channels never count"), showChevron = false, trailing = { IosSwitch(filter.groups, { put(filter.copy(groups = it)) }) })
                IosInsetDivider()
                IosSettingsRow(title = tr("Archived chats"), showChevron = false, trailing = { IosSwitch(filter.archived, { put(filter.copy(archived = it)) }) })
            }
            if (nets.isNotEmpty()) {
                IosSectionHeader(tr("Accounts"))
                IosGroupedCard {
                    nets.forEachIndexed { i, n ->
                        if (i > 0) IosInsetDivider()
                        val netOn = n.id !in filter.skipNetworks
                        IosSettingsRow(
                            title = Networks.name(n.id), leading = { NetworkIcon(n.id, 29.dp) }, showChevron = false,
                            subtitle = if (n.logins.size > 1) tr("%1\$s accounts", n.logins.size) else n.logins.first().name,
                            trailing = { IosSwitch(netOn, { put(filter.copy(skipNetworks = if (it) filter.skipNetworks - n.id else filter.skipNetworks + n.id)) }) },
                        )
                        // Several accounts on one network: each its own switch (a work and a personal one).
                        if (netOn && n.logins.size > 1) n.logins.forEach { l ->
                            val key = "${n.id}/${l.id}"
                            IosSettingsRow(
                                title = "   " + l.name.ifEmpty { l.id }, showChevron = false,
                                trailing = { IosSwitch(key !in filter.skipAccounts, { put(filter.copy(skipAccounts = if (it) filter.skipAccounts - key else filter.skipAccounts + key)) }) },
                            )
                        }
                    }
                }
            }
            if (filter.skipRooms.isNotEmpty()) {
                IosSectionHeader(tr("Chats left out"))
                IosGroupedCard {
                    filter.skipRooms.forEachIndexed { i, id ->
                        if (i > 0) IosInsetDivider()
                        val r = rooms[id]
                        IosSettingsRow(
                            title = r?.calledName(context) ?: tr("Chat no longer on this phone"), showChevron = false,
                            leading = r?.let { { Avatar(repo, it.calledName(context), it.avatar, it.network, 29.dp) } },
                            trailing = { TextButton(onClick = { put(filter.copy(skipRooms = filter.skipRooms - id)) }) { Text(tr("Count again"), color = skin.accent) } },
                        )
                    }
                }
            }
            if (filter.changes > 0) TextButton(onClick = { put(StatsFilter.Settings()) }, modifier = Modifier.padding(top = 8.dp)) { Text(tr("Count everything again"), color = skin.accent) }
            Spacer(Modifier.height(24.dp))
        }
    }
}
