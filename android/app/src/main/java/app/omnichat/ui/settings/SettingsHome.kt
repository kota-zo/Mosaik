package app.omnichat.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Apps
import androidx.compose.material.icons.filled.Cancel
import androidx.compose.material.icons.filled.CardGiftcard
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Palette
import androidx.compose.material.icons.filled.Science
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.Storage
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material.icons.filled.WorkspacePremium
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.omnichat.NetworkInfo
import app.omnichat.Networks
import app.omnichat.OmniApp
import app.omnichat.Prefs
import app.omnichat.Premium
import app.omnichat.Repo
import app.omnichat.tr
import app.omnichat.ui.AppleColors
import app.omnichat.ui.IosInsetDivider
import app.omnichat.ui.IosNavHeader
import app.omnichat.ui.IosSettingsRow
import app.omnichat.ui.LocalSkin
import app.omnichat.ui.NetworkIcon
import kotlinx.coroutines.flow.filter

/** The networks offered in this build, and those of them with an account here. */
internal class NetworkList(val all: List<NetworkInfo>) {
    val connected = all.filter { it.logins.isNotEmpty() }
    fun others(experimental: Boolean) = all.filter { it.logins.isEmpty() && (experimental || it.id in Networks.core) }
}

/** The networks, kept up to date while the screen shows (accounts added, removed, turned off). */
@Composable
internal fun rememberNetworks(repo: Repo): NetworkList? {
    var list by remember { mutableStateOf<NetworkList?>(null) }
    LaunchedEffect(Unit) {
        suspend fun load() { runCatching { repo.networks() }.getOrNull()?.let { list = NetworkList(it) } }
        load()
        OmniApp.instance.changes.filter { it.kind == "bridge_state" || it.kind == "accounts" }.collect { load() }
    }
    return list
}

/**
 * Settings, the top level: the plan, a search over every setting, the user's networks (each
 * opens its own page) and a short list of sections, each on its own page.
 */
@Composable
fun SettingsScreen(repo: Repo, nav: SettingsNav) {
    val skin = LocalSkin.current
    val context = LocalContext.current
    val networks = rememberNetworks(repo)
    var query by rememberSaveable { mutableStateOf("") }
    val level = Premium.state.collectAsState().value.level
    var ghost by remember { mutableStateOf<Repo.Ghost?>(null) }
    LaunchedEffect(Unit) { ghost = runCatching { repo.ghost() }.getOrNull() }
    // On only for the parts the plan allows (the others wait for the plan).
    val ghostOn = ghost?.let { g -> (g.read || g.typing) && level >= Premium.PLUS || (g.online || g.stories || g.viewOnce) && level >= Premium.PREMIUM } == true
    var storage by remember { mutableStateOf<Long?>(null) }
    LaunchedEffect(Unit) { storage = runCatching { app.omnichat.Storage.use(context).total }.getOrNull() }
    val referral by app.omnichat.Referral.state.collectAsState()
    LaunchedEffect(Unit) { app.omnichat.Referral.load() }

    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = "", backLabel = tr("Messages"), onBack = nav.back)
        SettingsPageList {
            item {
                Text(
                    tr("Settings"),
                    style = MaterialTheme.typography.headlineLarge,
                    fontWeight = FontWeight.Bold,
                    color = skin.text,
                    // One of the ways into the private space, if chosen; nothing otherwise.
                    modifier = Modifier.padding(start = 4.dp, bottom = 10.dp)
                        .pointerInput(Unit) { detectTapGestures(onLongPress = { app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.TITLE) }) },
                )
            }
            item { SettingsSearchField(query) { query = it } }

            if (query.isNotBlank()) {
                val connected = networks?.connected.orEmpty().map { it.id }.toSet()
                val found = searchSettings(settingsIndex(context, connected, nav), query)
                if (found.isEmpty()) item { SettingsFootnote(tr("No setting matches \"%1\$s\".", query.trim())) }
                else settingsGroup(key = "results") {
                    found.forEachIndexed { i, e ->
                        if (i > 0) IosInsetDivider(startIndent = 14.dp)
                        IosSettingsRow(title = e.title, subtitle = e.where + " · " + e.text, subtitleMaxLines = 2, onClick = e.open)
                    }
                }
                return@SettingsPageList
            }

            item { Column(Modifier.padding(top = 14.dp)) { PremiumBanner(nav.openPremium) } }

            // The referral programme, while the licence server runs it.
            if (referral.programme) settingsGroup(key = "invite") {
                IosSettingsRow(
                    title = tr("Invite friends"),
                    subtitle = tr("Free Premium for you and your friends"),
                    icon = Icons.Default.CardGiftcard,
                    iconColor = AppleColors.iosPink(skin.dark),
                    onClick = nav.openInvite,
                )
            }

            // The user's networks: each opens its page (its accounts and its own options).
            val list = networks
            settingsGroup(header = tr("Networks"), key = "networks") {
                list?.connected?.forEach { n ->
                    IosSettingsRow(
                        title = Networks.name(n.id),
                        subtitle = networkSubtitle(n),
                        leading = { NetworkIcon(n.id, 29.dp) },
                        subtitleMaxLines = 1,
                        onClick = { nav.openPage(SettingsPages.network(n.id)) },
                    )
                    IosInsetDivider(startIndent = 56.dp)
                }
                IosSettingsRow(
                    title = if (list?.connected.isNullOrEmpty()) tr("Connect an account") else tr("Add or manage accounts"),
                    subtitle = tr("Connect, turn off or log out of your networks"),
                    icon = Icons.Default.Link,
                    iconColor = AppleColors.iosGreen(skin.dark),
                    onClick = nav.openAccounts,
                )
                val others = list?.others(Prefs.experimentalNetworks(context)).orEmpty()
                if (others.isNotEmpty()) {
                    IosInsetDivider(startIndent = 56.dp)
                    IosSettingsRow(
                        title = tr("More networks"),
                        subtitle = others.joinToString(", ") { Networks.name(it.id) },
                        subtitleMaxLines = 1,
                        icon = Icons.Default.Apps,
                        iconColor = Color(0xFF8E8E93),
                        onClick = { nav.openPage(SettingsPages.MORE_NETWORKS) },
                    )
                }
            }

            settingsGroup(key = "sections") {
                IosSettingsRow(
                    title = pageTitle(SettingsPages.NOTIFICATIONS),
                    subtitle = tr("Reactions, voice messages, calls"),
                    icon = Icons.Default.Notifications,
                    iconColor = AppleColors.iosRed(skin.dark),
                    onClick = { nav.openPage(SettingsPages.NOTIFICATIONS) },
                    onLongClick = { app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.row(SettingsPages.NOTIFICATIONS)) },
                )
                IosInsetDivider(startIndent = 56.dp)
                IosSettingsRow(
                    title = pageTitle(SettingsPages.PRIVACY),
                    subtitle = tr("Ghost mode, app lock, Extra Privacy"),
                    valueText = if (ghostOn) tr("On") else "",
                    icon = Icons.Default.VisibilityOff,
                    iconColor = AppleColors.iosIndigo(skin.dark),
                    onClick = { nav.openPage(SettingsPages.PRIVACY) },
                    onLongClick = { app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.row(SettingsPages.PRIVACY)) },
                )
                IosInsetDivider(startIndent = 56.dp)
                IosSettingsRow(
                    title = pageTitle(SettingsPages.CHATS),
                    subtitle = tr("Theme, colours, backgrounds, language"),
                    icon = Icons.Default.Palette,
                    iconColor = AppleColors.iosPurple(skin.dark),
                    onClick = { nav.openPage(SettingsPages.CHATS) },
                    onLongClick = { app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.row(SettingsPages.CHATS)) },
                )
                IosInsetDivider(startIndent = 56.dp)
                IosSettingsRow(
                    title = pageTitle(SettingsPages.MESSAGES),
                    subtitle = tr("Folders, Work, scheduled, reminders, starred"),
                    icon = Icons.Default.Forum,
                    iconColor = AppleColors.iosBlue(skin.dark),
                    onClick = { nav.openPage(SettingsPages.MESSAGES) },
                    onLongClick = { app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.row(SettingsPages.MESSAGES)) },
                )
                IosInsetDivider(startIndent = 56.dp)
                IosSettingsRow(
                    title = pageTitle(SettingsPages.STORAGE),
                    subtitle = tr("What Mosaik takes on this phone"),
                    valueText = storage?.let { android.text.format.Formatter.formatShortFileSize(context, it) }.orEmpty(),
                    icon = Icons.Default.Storage,
                    iconColor = Color(0xFF8E8E93),
                    onClick = { nav.openPage(SettingsPages.STORAGE) },
                    onLongClick = { app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.row(SettingsPages.STORAGE)) },
                )
                IosInsetDivider(startIndent = 56.dp)
                IosSettingsRow(
                    title = pageTitle(SettingsPages.DEVICES),
                    subtitle = tr("Your accounts on the computer too"),
                    icon = Icons.Default.Computer,
                    iconColor = AppleColors.iosOrange(skin.dark),
                    onClick = { nav.openPage(SettingsPages.DEVICES) },
                    onLongClick = { app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.row(SettingsPages.DEVICES)) },
                )
            }

            settingsGroup(key = "help") {
                IosSettingsRow(
                    title = pageTitle(SettingsPages.HELP),
                    subtitle = tr("Report a problem, ideas, version, licences"),
                    icon = Icons.Default.Info,
                    iconColor = Color(0xFF8E8E93),
                    onClick = { nav.openPage(SettingsPages.HELP) },
                    onLongClick = { app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.row(SettingsPages.HELP)) },
                )
                IosInsetDivider(startIndent = 56.dp)
                IosSettingsRow(
                    title = pageTitle(SettingsPages.LABS),
                    subtitle = tr("Features being tested"),
                    icon = Icons.Default.Science,
                    iconColor = AppleColors.iosPurple(skin.dark),
                    onClick = { nav.openPage(SettingsPages.LABS) },
                    onLongClick = { app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.row(SettingsPages.LABS)) },
                )
            }
        }
    }
}

/** A network's row: its accounts' names, or that it is turned off. */
@Composable
private fun networkSubtitle(n: NetworkInfo): String {
    val names = n.logins.map { tr(it.name) }.filter { it.isNotBlank() }.joinToString(" · ")
    return when {
        n.paused -> tr("Turned off")
        names.isNotEmpty() -> names
        else -> tr("Connected")
    }
}

/** The list under a settings header (top level): scrolls, with the navigation bar's room. */
@Composable
internal fun SettingsPageList(content: androidx.compose.foundation.lazy.LazyListScope.() -> Unit) {
    androidx.compose.foundation.lazy.LazyColumn(
        Modifier.fillMaxSize().padding(horizontal = 16.dp),
        contentPadding = WindowInsets.navigationBars.asPaddingValues(),
    ) {
        content()
        item { Spacer(Modifier.padding(top = 32.dp)) }
    }
}

/** iOS-like search field over every setting. */
@Composable
private fun SettingsSearchField(query: String, change: (String) -> Unit) {
    val skin = LocalSkin.current
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(AppleColors.searchFill(skin.dark)).padding(horizontal = 10.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Default.Search, null, tint = skin.textDim, modifier = Modifier.size(18.dp))
        Box(Modifier.weight(1f).padding(start = 8.dp)) {
            if (query.isEmpty()) Text(tr("Search settings"), color = skin.textDim, style = MaterialTheme.typography.bodyLarge)
            BasicTextField(
                query, change, singleLine = true, cursorBrush = SolidColor(skin.accent),
                textStyle = MaterialTheme.typography.bodyLarge.copy(color = skin.text), modifier = Modifier.fillMaxWidth(),
            )
        }
        if (query.isNotEmpty()) Icon(
            Icons.Default.Cancel, contentDescription = tr("Clear"), tint = skin.textDim,
            modifier = Modifier.size(18.dp).clip(RoundedCornerShape(9.dp)).clickable { change("") },
        )
    }
}

/** Apple Account-style top card for Mosaik Plus & Premium: the plan, and the plans page. */
@Composable
private fun PremiumBanner(open: () -> Unit) {
    val skin = LocalSkin.current
    val st = Premium.state.collectAsState().value
    val free = st.level == Premium.FREE && !st.dev
    Row(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(16.dp))
            .then(
                if (free) Modifier.background(AppleColors.card(skin.dark))
                else Modifier.background(Brush.linearGradient(listOf(Color(0xFF0A84FF), Color(0xFF5E5CE6), Color(0xFFBF5AF2))))
            )
            .clickable(onClick = open)
            .padding(horizontal = 14.dp, vertical = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (free) NetworkIcon("", 42.dp) else Icon(Icons.Default.WorkspacePremium, contentDescription = null, tint = Color.White, modifier = Modifier.size(32.dp))
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f).padding(end = 8.dp)) {
            Text(
                when {
                    st.dev -> tr("Mosaik Extra Privacy (Dev)")
                    st.level == Premium.PRIVACY -> tr("Mosaik Extra Privacy")
                    st.level == Premium.PREMIUM -> tr("Mosaik Premium")
                    st.level == Premium.PLUS -> tr("Mosaik Plus")
                    else -> tr("Mosaik Plus & Premium")
                },
                color = if (free) skin.text else Color.White,
                fontWeight = FontWeight.SemiBold,
                style = MaterialTheme.typography.titleMedium,
            )
            Text(
                when {
                    st.dev -> tr("Manage subscription & preview plans")
                    st.active && st.level >= Premium.PREMIUM -> tr("Change plan, invoices or cancel anytime")
                    st.level >= Premium.PREMIUM -> tr("Thank you for your support!")
                    st.level == Premium.PLUS -> tr("Premium adds unlimited accounts and full ghost mode")
                    else -> tr("See what Plus and Premium add")
                },
                color = if (free) skin.textDim else Color.White.copy(alpha = 0.9f),
                style = MaterialTheme.typography.bodySmall,
            )
        }
        Icon(
            Icons.AutoMirrored.Filled.KeyboardArrowRight,
            contentDescription = null,
            tint = if (free) skin.textDim.copy(alpha = 0.55f) else Color.White,
        )
    }
}
