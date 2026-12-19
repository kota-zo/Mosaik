package app.omnichat.ui

import android.app.Activity
import android.view.WindowManager
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.TextButton
import androidx.compose.material3.RadioButton
import app.omnichat.Networks
import app.omnichat.NetworkInfo
import kotlinx.coroutines.flow.conflate
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.AppLock
import app.omnichat.Gesture
import app.omnichat.PaidStore
import app.omnichat.PrivateSpace
import app.omnichat.Repo
import app.omnichat.Room
import app.omnichat.tr
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

private fun android.content.Context.findActivity(): Activity? {
    var c: android.content.Context? = this
    while (c is android.content.ContextWrapper && c !is Activity) c = c.baseContext
    return c as? Activity
}

/**
 * Over every screen while the private space is open (or ended): its own screens, its own back
 * stack, a secure window (no screenshot, a blank recents picture). Closing it drops all of it.
 */
@Composable
fun PrivateSpaceHost(repo: Repo) {
    val stage by PrivateSpace.stage.collectAsState()
    when (stage) {
        PrivateSpace.Stage.CLOSED -> return
        PrivateSpace.Stage.ENDED -> { PrivateEnded(); return }
        PrivateSpace.Stage.OPEN -> {}
    }
    val context = LocalContext.current
    DisposableEffect(Unit) {
        val a = context.findActivity()
        a?.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        onDispose { a?.let { AppLock.applySecure(it) } }
    }
    // Every touch keeps the space open; none for a while closes it.
    Box(
        Modifier.fillMaxSize().background(LocalSkin.current.background).pointerInput(Unit) {
            awaitPointerEventScope {
                while (true) {
                    awaitPointerEvent(PointerEventPass.Initial)
                    PrivateSpace.touch()
                }
            }
        },
    ) { PrivateSpaceScreens(repo) }
}

private sealed interface Page {
    data object List : Page
    data class Chat(val id: String) : Page
    data object Add : Page
    data object Accounts : Page
    data class Login(val network: String, val flow: String) : Page
    data object Settings : Page
}

@Composable
private fun PrivateSpaceScreens(repo: Repo) {
    var page by remember { mutableStateOf<Page>(Page.List) }
    BackHandler {
        when (page) {
            Page.List -> PrivateSpace.close()
            is Page.Login -> page = Page.Accounts
            else -> page = Page.List
        }
    }
    when (val p = page) {
        Page.List -> PrivateList(repo, open = { PrivateSpace.saw(it); page = Page.Chat(it) }, add = { page = Page.Add }, settings = { page = Page.Settings }, accounts = { page = Page.Accounts })
        Page.Accounts -> PrivateAccounts(repo, back = { page = Page.List }) { net, flow -> page = Page.Login(net, flow) }
        is Page.Login -> LoginScreen(
            repo, p.network, "private:" + p.flow,
            cancel = { if (page == p) page = Page.Accounts },
            done = { if (page == p) page = Page.List },
        )
        is Page.Chat -> ChatLockGate(p.id, back = { page = Page.List }) {
            ChatScreen(repo, p.id, back = { page = Page.List })
        }
        Page.Add -> PrivateAdd(repo) { page = Page.List }
        Page.Settings -> PrivateSettings { page = Page.List }
    }
}

@Composable
private fun PrivateAccounts(repo: Repo, back: () -> Unit, login: (String, String) -> Unit) {
    val skin = LocalSkin.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var networks by remember { mutableStateOf<List<NetworkInfo>?>(null) }
    var choose by remember { mutableStateOf<NetworkInfo?>(null) }
    var remove by remember { mutableStateOf<Pair<String, app.omnichat.Login>?>(null) }
    suspend fun load() {
        networks = runCatching { repo.privateNetworks() }.getOrElse { Banner.error(tr("Error")); emptyList() }
    }
    LaunchedEffect(Unit) { load() }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Accounts"), backLabel = tr("Back"), onBack = back)
        if (networks == null) SkeletonRows(rows = 4, avatar = 40.dp)
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            item {
                Text(tr("New accounts and their chats stay in this inbox, including future messages.") + " " + tr("When Extra Privacy ends, this inbox stays locked until you renew."),
                    color = skin.textDim, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(vertical = 14.dp))
            }
            items(networks.orEmpty().filter { it.id != "sms" && (it.id in Networks.core || app.omnichat.Prefs.experimentalNetworks(context)) }, key = { it.id }) { n ->
                IosGroupedCard {
                    for (account in n.logins) {
                        IosSettingsRow(title = account.name.ifEmpty { Networks.name(n.id) }, subtitle = accountStateLabel(account.state),
                            leading = { NetworkIcon(n.id, 32.dp) }, trailing = {
                                TextButton(onClick = { remove = n.id to account }) { Text(tr("Log out")) }
                            })
                        IosInsetDivider()
                    }
                    IosSettingsRow(title = Networks.name(n.id), leading = { NetworkIcon(n.id, 32.dp) },
                        subtitle = if (n.flows.isEmpty()) tr("Unavailable") else tr("Connect an account"),
                        onClick = if (n.flows.isEmpty()) null else ({
                            if (n.flows.size == 1) login(n.id, n.flows.first().id) else choose = n
                        }))
                }
                Spacer(Modifier.height(8.dp))
            }
        }
    }
    choose?.let { n ->
        MosaikSheet(title = Networks.name(n.id), onDismiss = { choose = null }) { sheet ->
            n.flows.forEach { f -> SheetButton(tr(f.name), primary = f.recommended, onClick = { sheet.close { login(n.id, f.id) } }) }
        }
    }
    remove?.let { (net, account) ->
        ConfirmSheet(title = tr("Log out"), message = account.name.ifEmpty { Networks.name(net) }, confirm = tr("Log out"),
            onDismiss = { remove = null }, onConfirm = {
                remove = null
                scope.launch {
                    runCatching { repo.logout(net, account.id) }.onFailure { Banner.error(tr("Error")) }
                    load()
                }
            })
    }
}

@Composable
private fun PrivateList(repo: Repo, open: (String) -> Unit, add: () -> Unit, settings: () -> Unit, accounts: () -> Unit) {
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var rooms by remember { mutableStateOf<List<Room>?>(null) }
    var moving by remember { mutableStateOf<Room?>(null) }
    suspend fun load() {
        try {
            rooms = repo.privateRooms()
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (_: Exception) {
            PrivateSpace.close()
        }
    }
    LaunchedEffect(Unit) {
        load()
        PrivateSpace.changes.filter { it.kind in setOf("room", "event", "event_update", "message_status") }.conflate().collect { load() }
    }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        Row(Modifier.fillMaxWidth().statusBarsPadding().padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Default.Lock, null, tint = skin.accent, modifier = Modifier.padding(start = 6.dp).size(24.dp))
            Text(tr("Private inbox"), color = skin.text, style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.Bold, modifier = Modifier.weight(1f).padding(start = 10.dp))
            IconButton(onClick = settings) { Icon(Icons.Default.Settings, tr("Settings"), tint = skin.textDim) }
            TextButton(onClick = PrivateSpace::close) { Text(tr("Leave"), color = skin.accent) }
        }
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Button(onClick = add, shape = RoundedCornerShape(14.dp), modifier = Modifier.weight(1f),
                colors = ButtonDefaults.buttonColors(containerColor = skin.accent, contentColor = skin.onAccent)) {
                Icon(Icons.Default.Add, null, Modifier.size(18.dp))
                Text(tr("Add chats"), modifier = Modifier.padding(start = 4.dp))
            }
            Button(onClick = accounts, shape = RoundedCornerShape(14.dp), modifier = Modifier.weight(1f),
                colors = ButtonDefaults.buttonColors(containerColor = AppleColors.card(skin.dark), contentColor = skin.accent)) {
                Text(tr("Accounts"))
            }
        }
        val list = rooms
        // Still loading: the grey outline of the rows.
        if (list == null) SkeletonRows(rows = 4, avatar = 46.dp)
        if (list != null && list.isEmpty()) EmptyState(
            icon = Icons.Default.Lock,
            text = tr("No chats here yet. Add the ones nobody must see: they leave your inbox, search, notifications and your computer."),
            action = tr("Connect an account"),
            onAction = accounts,
        )
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            items(list.orEmpty(), key = { it.id }) { r ->
                Row(
                    Modifier.padding(top = 8.dp).fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark))
                        .combinedClickable(onClick = { open(r.id) }, onLongClick = if (r.privateAccount) null else ({ moving = r })).padding(12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Avatar(repo, r.name, r.avatar, r.network, 46.dp)
                    Column(Modifier.weight(1f).padding(start = 12.dp)) {
                        Text(r.name, color = skin.text, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text((if (r.previewMine) tr("You: ") else "") + tr(r.preview), color = skin.textDim, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    NetworkIcon(r.network, 20.dp)
                    if (r.unread > 0) Text(
                        r.unread.toString(), color = skin.onAccent, style = MaterialTheme.typography.labelMedium,
                        modifier = Modifier.padding(start = 8.dp).clip(RoundedCornerShape(10.dp)).background(skin.accent).padding(horizontal = 7.dp, vertical = 2.dp),
                    )
                }
            }
        }
    }
    moving?.let { r ->
        ConfirmSheet(
            title = r.name,
            message = tr("Move this chat back to your inbox?"),
            confirm = tr("Move to the inbox"),
            destructive = false,
            onConfirm = {
                scope.launch {
                    val ok = withContext(Dispatchers.IO) { runCatching { PaidStore.engine()!!.privateMove(r.id, false) }.isSuccess }
                    if (!ok) Banner.error(tr("Couldn't save"))
                    load()
                }
            },
            onDismiss = { moving = null },
        )
    }
}

/** The inbox's chats to move into the space. */
@Composable
private fun PrivateAdd(repo: Repo, back: () -> Unit) {
    val skin = LocalSkin.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var rooms by remember { mutableStateOf<List<Room>>(emptyList()) }
    val picked = remember { mutableStateListOf<String>() }
    LaunchedEffect(Unit) { rooms = runCatching { repo.rooms() }.getOrDefault(emptyList()) }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Add chats"), backLabel = tr("Private space"), onBack = back)
        LazyColumn(Modifier.weight(1f).padding(horizontal = 16.dp)) {
            items(rooms, key = { it.id }) { r ->
                Row(
                    Modifier.padding(top = 6.dp).fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(AppleColors.card(skin.dark))
                        .clickable { if (r.id in picked) picked.remove(r.id) else picked.add(r.id) }.padding(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Avatar(repo, r.name, r.avatar, r.network, 40.dp)
                    Text(r.name, color = skin.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f).padding(start = 12.dp))
                    Checkbox(checked = r.id in picked, onCheckedChange = { if (it) picked.add(r.id) else picked.remove(r.id) })
                }
            }
        }
        Button(
            onClick = {
                val ids = picked.toList()
                scope.launch {
                    for (id in ids) {
                        val ok = withContext(Dispatchers.IO) { runCatching { PaidStore.engine()!!.privateMove(id, true) }.isSuccess }
                        if (ok) PrivateSpace.movedIn(context, id) else Banner.error(tr("Couldn't save"))
                    }
                    back()
                }
            },
            enabled = picked.isNotEmpty(),
            colors = ButtonDefaults.buttonColors(containerColor = skin.accent, contentColor = skin.onAccent),
            modifier = Modifier.padding(16.dp).fillMaxWidth().height(50.dp),
        ) { Text(tr("Move here (%1\$s)", picked.size), fontWeight = FontWeight.SemiBold) }
        Spacer(Modifier.padding(WindowInsets.navigationBars.asPaddingValues()))
    }
}

/** The space's own settings: they show nowhere else. */
@Composable
private fun PrivateSettings(back: () -> Unit) {
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var conf by remember { mutableStateOf<JSONObject?>(null) }
    val context = LocalContext.current
    val hidden by PrivateSpace.setupHidden.collectAsState()
    LaunchedEffect(Unit) { PrivateSpace.readVisibility(context) }
    var changingWay by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf(false) }
    suspend fun load() { conf = withContext(Dispatchers.IO) { runCatching { JSONObject(PaidStore.engine()!!.privateSettings()) }.getOrNull() } }
    fun set(o: JSONObject) = scope.launch {
        val ok = withContext(Dispatchers.IO) { runCatching { PaidStore.engine()!!.setPrivateSettings(o.toString()) }.isSuccess }
        if (!ok) {
            Banner.error(tr("Couldn't save"))
            return@launch
        }
        o.optLong("idle_secs", 0).takeIf { it > 0 }?.let { PrivateSpace.setIdle(it) }
        load()
    }
    LaunchedEffect(Unit) { load() }
    val c = conf ?: return
    if (changingWay) {
        WayInChooser(initial = c.optString("gesture"), done = tr("Save")) { g -> changingWay = false; if (g != null) set(JSONObject().put("gesture", g)) }
        return
    }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Private space settings"), backLabel = tr("Private space"), onBack = back)
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            item { IosSectionHeader(tr("Way in")) }
            item {
                IosGroupedCard {
                    IosSettingsRow(title = Gesture.describe(c.optString("gesture")), subtitle = tr("Then your fingerprint, face or screen lock"), onClick = { changingWay = true })
                }
            }
            item {
                IosGroupedCard {
                    IosSettingsRow(title = tr("Hide this setting in Extra Privacy"), showChevron = false,
                        trailing = { IosSwitch(checked = hidden == true, onCheckedChange = { PrivateSpace.hideSetup(context, it) }) })
                }
            }
            item { IosSectionHeader(tr("Notifications")) }
            item {
                IosGroupedCard {
                    val n = c.optString("notify")
                    Choice(tr("None"), tr("Nothing shows when a message arrives"), n != "neutral") { set(JSONObject().put("notify", "none")) }
                    IosInsetDivider()
                    Choice(tr("Neutral"), tr("\"Mosaik: New message\", without who or what"), n == "neutral") { set(JSONObject().put("notify", "neutral")) }
                }
            }
            item { IosSectionHeader(tr("Closes after")) }
            item {
                IosGroupedCard {
                    val now = c.optLong("idle_secs")
                    val choices = c.optJSONArray("idle_choices")?.let { a -> (0 until a.length()).map { a.getLong(it) } }.orEmpty()
                    choices.forEachIndexed { i, s ->
                        if (i > 0) IosInsetDivider()
                        Choice(if (s < 60) tr("%1\$s seconds", s) else if (s == 60L) tr("1 minute") else tr("%1\$s minutes", s / 60), "", now == s) { set(JSONObject().put("idle_secs", s)) }
                    }
                }
            }
            item { Text(tr("It also closes as soon as you leave Mosaik or the screen turns off."), color = skin.textDim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(8.dp)) }
            item { IosSectionHeader("") }
            item {
                IosGroupedCard {
                    IosSettingsRow(title = tr("Remove the private space"), showChevron = false, onClick = { removing = true })
                }
                Spacer(Modifier.height(24.dp))
            }
        }
    }
    if (removing) ConfirmSheet(
        title = tr("Remove the private space?"),
        message = tr("All private accounts and chats will appear in the regular inbox. The secret gesture will stop working."),
        confirm = tr("Remove"),
        onConfirm = {
            scope.launch {
                val ok = withContext(Dispatchers.IO) { runCatching { PaidStore.engine()!!.privateRemove() }.isSuccess }
                if (ok) {
                    PrivateSpace.hideSetup(context, false)
                    PrivateSpace.close()
                } else Banner.error(tr("Couldn't save"))
            }
        },
        onDismiss = { removing = false },
    )
}

@Composable
private fun Choice(title: String, subtitle: String, on: Boolean, pick: () -> Unit) {
    IosSettingsRow(title = title, subtitle = subtitle, showChevron = false, trailing = { RadioButton(selected = on, onClick = pick) }, onClick = pick)
}

/** The way in to choose: one of four kinds of gesture, some with a detail (which row, how many taps). Null: cancelled. */
@Composable
private fun WayInChooser(initial: String, done: String, finish: (String?) -> Unit) {
    val skin = LocalSkin.current
    var kind by remember { mutableStateOf(initial.substringBefore(':').ifEmpty { "row" }) }
    var row by remember { mutableStateOf(initial.takeIf { it.startsWith("row:") }?.removePrefix("row:") ?: PrivateSpace.rows[1]) }
    var taps by remember { mutableStateOf(initial.takeIf { it.startsWith("version:") }?.removePrefix("version:")?.toIntOrNull() ?: 7) }
    BackHandler { finish(null) }
    val gesture = when (kind) {
        "title" -> Gesture.TITLE
        "about" -> Gesture.ABOUT
        "version" -> Gesture.taps(taps)
        else -> Gesture.row(row)
    }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Way in"), backLabel = tr("Cancel"), onBack = { finish(null) })
        LazyColumn(Modifier.weight(1f).padding(horizontal = 16.dp)) {
            item {
                Text(
                    tr("Choose a move only you know. Anywhere else it does nothing, and nothing in Mosaik shows it."),
                    color = skin.textDim, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(8.dp),
                )
            }
            item {
                IosGroupedCard {
                    Choice(tr("Long press on a settings row"), tr("Which one is up to you"), kind == "row") { kind = "row" }
                    IosInsetDivider()
                    Choice(tr("Tap the version in About"), tr("A number of times of your choice"), kind == "version") { kind = "version" }
                    IosInsetDivider()
                    Choice(tr("Long press on the \"Settings\" title"), "", kind == "title") { kind = "title" }
                    IosInsetDivider()
                    Choice(tr("Long press on the version in About"), "", kind == "about") { kind = "about" }
                }
            }
            if (kind == "row") {
                item { IosSectionHeader(tr("Which row")) }
                item {
                    IosGroupedCard {
                        PrivateSpace.rows.forEachIndexed { i, id ->
                            if (i > 0) IosInsetDivider()
                            Choice(Gesture.rowName(id), "", row == id) { row = id }
                        }
                    }
                }
            }
            if (kind == "version") {
                item { IosSectionHeader(tr("How many taps")) }
                item {
                    IosGroupedCard {
                        PrivateSpace.tapCounts.forEachIndexed { i, n ->
                            if (i > 0) IosInsetDivider()
                            Choice(n.toString(), "", taps == n) { taps = n }
                        }
                    }
                }
            }
            item { Text(Gesture.describe(gesture), color = skin.text, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(12.dp)) }
        }
        Button(
            onClick = { finish(gesture) },
            colors = ButtonDefaults.buttonColors(containerColor = skin.accent, contentColor = skin.onAccent),
            modifier = Modifier.padding(16.dp).fillMaxWidth().height(50.dp),
        ) { Text(done, fontWeight = FontWeight.SemiBold) }
        Spacer(Modifier.padding(WindowInsets.navigationBars.asPaddingValues()))
    }
}

/** The way in was right, but Extra Privacy has ended: the chats are kept, hidden. */
@Composable
private fun PrivateEnded() {
    val skin = LocalSkin.current
    BackHandler { PrivateSpace.stage.value = PrivateSpace.Stage.CLOSED }
    Box(Modifier.fillMaxSize().background(skin.background).statusBarsPadding(), contentAlignment = Alignment.Center) {
        Column(Modifier.padding(32.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Icon(Icons.Default.Lock, null, tint = skin.textDim, modifier = Modifier.size(46.dp))
            Text(
                tr("Extra Privacy has ended. Your private chats are kept and stay hidden; they come back when you renew it."),
                color = skin.text, style = MaterialTheme.typography.bodyLarge,
            )
            Button(
                onClick = { PrivateSpace.stage.value = PrivateSpace.Stage.CLOSED },
                colors = ButtonDefaults.buttonColors(containerColor = skin.accent, contentColor = skin.onAccent),
            ) { Text(tr("Close")) }
        }
    }
}

/**
 * Extra Privacy's entry for the private space: the same row and the same steps whether it
 * was set up before or not (a second set-up changes nothing, and says so to nobody).
 */
@Composable
fun PrivateSpaceSetupRow(has: Boolean) {
    val scope = rememberCoroutineScope()
    var step by remember { mutableStateOf(0) }
    // The way in just chosen, for the last step only (never kept).
    var chosen by remember { mutableStateOf("") }
    val context = LocalContext.current
    IosGroupedCard {
        IosSettingsRow(
            title = tr("Private space"),
            subtitle = tr("A hidden place for the chats nobody must know about"),
            icon = Icons.Default.Lock,
            iconColor = AppleColors.iosGreen(LocalSkin.current.dark),
            plan = if (has) 0 else app.omnichat.Premium.PRIVACY,
            onClick = { step = 1 },
        )
    }
    when (step) {
        1 -> MosaikSheet(title = tr("Private space"), onDismiss = { step = 0 }) { sheet ->
            SheetText(
                tr("Chats you move there leave your inbox, search, notifications, counters and your computer. It opens only with a secret move you choose, then your fingerprint or screen lock, and closes as soon as you leave Mosaik.") +
                    if (has) "\n\n" + tr("When Extra Privacy ends, this inbox stays locked until you renew.") else "\n\n" + tr("Part of Extra Privacy."),
            )
            SheetButton(tr("Set up"), enabled = has, onClick = {
                if (!AppLock.available(context)) {
                    sheet.close { Banner.error(tr("Set up a screen lock on this phone first.")) }
                } else {
                    sheet.close { context.findActivity()?.let { a -> AppLock.prompt(a) { ok -> if (ok) step = 2 } } }
                }
            })
            SheetButton(tr("Cancel"), primary = false, onClick = { sheet.close() })
        }
        2 -> androidx.compose.ui.window.Dialog(
            onDismissRequest = { step = 0 },
            properties = androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false),
        ) {
            WayInChooser(initial = "", done = tr("Done")) { g ->
                if (g == null) { step = 0; return@WayInChooser }
                scope.launch {
                    val saved = withContext(Dispatchers.IO) {
                        runCatching {
                            val engine = checkNotNull(PaidStore.engine())
                            engine.privateSetup(g)
                            engine.privateKnock(g)
                        }.getOrDefault(false)
                    }
                    if (saved) {
                        chosen = g
                        step = 3
                    } else {
                        step = 0
                        Banner.error(tr("Couldn't save"))
                    }
                }
            }
        }
        3 -> MosaikSheet(title = tr("Ready"), onDismiss = { step = 0; chosen = "" }) { sheet ->
            SheetText(tr("To open your private space: %1\$s, then your fingerprint or screen lock. Remember it: Mosaik never shows it outside the space.", Gesture.describe(chosen)))
            SheetButton(tr("Private inbox"), onClick = {
                val gesture = chosen
                sheet.close { PrivateSpace.knock(context, gesture) }
            })
        }
    }
}
