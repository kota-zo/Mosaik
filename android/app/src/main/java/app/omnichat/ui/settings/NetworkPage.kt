package app.omnichat.ui.settings

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AccountCircle
import androidx.compose.material.icons.filled.Bookmark
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.omnichat.NetworkInfo
import app.omnichat.Networks
import app.omnichat.Prefs
import app.omnichat.Premium
import app.omnichat.Repo
import app.omnichat.incomingCallNetworks
import app.omnichat.tr
import app.omnichat.ui.AppleColors
import app.omnichat.ui.IosInsetDivider
import app.omnichat.ui.IosSectionHeader
import app.omnichat.ui.IosSettingsRow
import app.omnichat.ui.LocalSkin
import app.omnichat.ui.NetworkIcon
import app.omnichat.ui.SmsAppRow
import app.omnichat.ui.Upsell
import app.omnichat.ui.accountStateLabel

/** One network's page: its accounts (and each one's profile), then only this network's own options. */
@Composable
internal fun NetworkSettingsPage(repo: Repo, net: String, nav: SettingsNav) {
    val skin = LocalSkin.current
    val networks = rememberNetworks(repo)
    // Snapchat's stories row has its own switch, only while Snapchat's stories are shown here.
    var snapStoriesShown by remember(net) { mutableStateOf(false) }
    androidx.compose.runtime.LaunchedEffect(net) {
        if (net == "snapchat") snapStoriesShown = runCatching { repo.capabilities("snapchat").stories }.getOrDefault(false)
    }
    val info: NetworkInfo? = networks?.all?.firstOrNull { it.id == net }
    val name = Networks.name(net)
    val connected = info?.logins?.isNotEmpty() == true

    SettingsPageFrame(name, nav.back) {
        item {
            Column(Modifier.fillMaxWidth().padding(top = 8.dp, bottom = 4.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                NetworkIcon(net, 64.dp)
                Text(name, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.padding(top = 10.dp))
                Text(
                    when {
                        networks == null -> ""
                        !connected -> tr("Not connected")
                        info?.paused == true -> tr("Turned off")
                        else -> tr("Connected")
                    },
                    style = MaterialTheme.typography.bodyMedium, color = skin.textDim,
                )
            }
        }
        if (networks == null) return@SettingsPageFrame

        // The accounts: each one's profile where Mosaik can show it, and where to add or remove them.
        settingsGroup(
            header = tr("Accounts"),
            key = "accounts",
            footer = if (!connected) tr("This network's options show here once it is connected.") else "",
        ) {
            info?.logins?.forEach { l ->
                val profile = net in profileNetworks
                IosSettingsRow(
                    title = tr(l.name).ifBlank { name },
                    subtitle = if (info?.paused == true) tr("Turned off") else accountStateLabel(l.state),
                    icon = Icons.Default.AccountCircle,
                    iconColor = Networks.color(net).takeIf { it != Color.Gray } ?: skin.accent,
                    valueText = if (profile) tr("Profile") else "",
                    showChevron = profile,
                    onClick = if (profile) ({ nav.openProfile(net, l.id) }) else null,
                )
                IosInsetDivider()
            }
            IosSettingsRow(
                title = if (connected) tr("Add or manage accounts") else tr("Connect %1\$s", name),
                subtitle = if (connected) tr("Connect, turn off or log out of your networks") else "",
                icon = Icons.Default.Link,
                iconColor = AppleColors.iosGreen(skin.dark),
                onClick = nav.openAccounts,
            )
        }
        if (!connected) return@SettingsPageFrame

        if (net in incomingCallNetworks) settingsGroup(header = tr("Calls"), key = "calls") { CallsSwitch(net) }

        when (net) {
            "instagram" -> settingsGroup(header = tr("Above the chats"), key = "ig.above") {
                HiddenRowSwitch("notes", tr("Instagram notes"), tr("The row of notes above Instagram's chats"), Color(0xFFE1306C))
                IosInsetDivider()
                HiddenRowSwitch("stories", tr("Instagram stories"), tr("The row of stories above Instagram's chats"), Color(0xFFE1306C))
            }
            "whatsapp" -> settingsGroup(header = tr("Above the chats"), key = "wa.above") {
                HiddenRowSwitch("statuses", tr("WhatsApp statuses and notes"), tr("The row above WhatsApp's chats"), AppleColors.iosGreen(skin.dark))
            }
            "snapchat" -> {
                settingsGroup(header = tr("Snaps and notifications"), key = "snap.inbox") {
                    SnapsInAllSwitch()
                    IosInsetDivider()
                    SnapNotificationsSwitch()
                    IosInsetDivider()
                    DiscreetSnapNotificationsSwitch()
                }
                settingsGroup(header = tr("Saving"), key = "snap.save") { SnapAutoSave() }
                if (snapStoriesShown) settingsGroup(header = tr("Above the chats"), key = "snap.above") {
                    HiddenRowSwitch("snap_stories", tr("Snapchat stories"), tr("The row of stories above Snapchat's chats"), Color(0xFFFFC700))
                }
            }
            "sms" -> {
                item { IosSectionHeader(tr("SMS")) }
                item { SmsAppRow() }
            }
        }
        val ownOptions = net in incomingCallNetworks || net in setOf("instagram", "whatsapp", "snapchat", "sms")
        if (!ownOptions) item {
            Column(Modifier.padding(top = 12.dp)) {
                SettingsFootnote(tr("%1\$s has no options of its own: notifications, ghost mode and appearance are in the other sections.", name))
            }
        }
    }
}

/** Whether a network's calls ring in Mosaik (off: the network's own app rings). */
@Composable
private fun CallsSwitch(net: String) {
    val ctx = LocalContext.current
    val skin = LocalSkin.current
    val name = Networks.name(net)
    var on by remember(net) { mutableStateOf(Prefs.callsOn(ctx, net)) }
    SettingSwitch(
        title = tr("%1\$s calls", name),
        subtitle = if (on) tr("Ring in Mosaik") else tr("Off: the %1\$s app rings instead", name),
        icon = Icons.Default.Call,
        iconColor = AppleColors.iosGreen(skin.dark),
        checked = on,
    ) { on = it; Prefs.setCallsOn(ctx, net, it) }
}

/** A row of the inbox above a network's chats (notes, stories, statuses): shown or hidden. */
@Composable
private fun HiddenRowSwitch(what: String, title: String, text: String, color: Color) {
    val ctx = LocalContext.current
    val uiVer by Prefs.uiVersion.collectAsState()
    val off = remember(uiVer) { Prefs.hidden(ctx, what) }
    SettingSwitch(
        title = title,
        subtitle = text,
        icon = if (off) Icons.Default.VisibilityOff else Icons.Default.Visibility,
        iconColor = color,
        checked = !off,
    ) { Prefs.setHidden(ctx, what, !it) }
}

/** Snapchat (Plus): messages saved in the chat automatically, by kind. */
@Composable
private fun SnapAutoSave() {
    val ctx = LocalContext.current
    val skin = LocalSkin.current
    val uiVer by Prefs.uiVersion.collectAsState()
    val level = Premium.state.collectAsState().value.level
    val eligible = Upsell.has(Upsell.Perk.SNAP_AUTO_SAVE)
    val on = remember(uiVer, level) { Prefs.snapAutoSave(ctx) }
    val text = remember(uiVer) { Prefs.snapAutoSaveText(ctx) }
    val photos = remember(uiVer) { Prefs.snapAutoSavePhotos(ctx) }
    val videos = remember(uiVer) { Prefs.snapAutoSaveVideos(ctx) }
    val audio = remember(uiVer) { Prefs.snapAutoSaveAudio(ctx) }
    val snaps = remember(uiVer) { Prefs.snapAutoSaveSnaps(ctx) }
    val mine = remember(uiVer) { Prefs.snapAutoSaveMine(ctx) }
    val kinds = buildList {
        if (text) add(tr("Text messages"))
        if (photos) add(tr("Chat photos"))
        if (videos) add(tr("Chat videos"))
        if (audio) add(tr("Voice notes"))
        if (snaps) add(tr("Snaps (photo & video)"))
    }
    SettingSwitch(
        title = tr("Auto-save Snapchat messages"),
        subtitle = if (on && eligible && kinds.isNotEmpty()) kinds.joinToString(" · ") else tr("Saved in the chat as they arrive, by kind"),
        icon = Icons.Default.Bookmark,
        iconColor = AppleColors.iosPink(skin.dark),
        checked = on,
        perk = Upsell.Perk.SNAP_AUTO_SAVE,
    ) { Prefs.setSnapAutoSave(ctx, it) }
    AnimatedVisibility(visible = on && eligible) {
        Column(Modifier.fillMaxWidth()) {
            val indent: @Composable () -> Unit = { Spacer(Modifier.size(29.dp)) }
            listOf<Triple<String, Boolean, (Boolean) -> Unit>>(
                Triple(tr("Text messages"), text) { Prefs.setSnapAutoSaveText(ctx, it) },
                Triple(tr("Chat photos"), photos) { Prefs.setSnapAutoSavePhotos(ctx, it) },
                Triple(tr("Chat videos"), videos) { Prefs.setSnapAutoSaveVideos(ctx, it) },
                Triple(tr("Voice notes"), audio) { Prefs.setSnapAutoSaveAudio(ctx, it) },
            ).forEach { (title, value, set) ->
                IosInsetDivider()
                SettingSwitch(title = title, leading = indent, checked = value, onChange = set)
            }
            IosInsetDivider()
            SettingSwitch(
                title = tr("Snaps (photo & video)"),
                subtitle = tr("The sender is notified when a Snap is saved in chat"),
                leading = indent, checked = snaps,
            ) { Prefs.setSnapAutoSaveSnaps(ctx, it) }
            IosInsetDivider()
            SettingSwitch(
                title = tr("My sent messages"),
                subtitle = tr("Also save messages you send in Snapchat chats"),
                leading = indent, checked = mine,
            ) { Prefs.setSnapAutoSaveMine(ctx, it) }
            IosInsetDivider()
            SettingSwitch(
                title = tr("Include older messages"),
                subtitle = tr("Also save earlier messages of these types. Others in the chat can see what you save."),
                leading = indent, checked = remember(uiVer) { Prefs.snapAutoSaveOlder(ctx) },
            ) { Prefs.setSnapAutoSaveOlder(ctx, it) }
        }
    }
}

/** The networks without an account here yet; each opens its page (where it can be connected). */
@Composable
internal fun MoreNetworksPage(repo: Repo, nav: SettingsNav) {
    val ctx = LocalContext.current
    val networks = rememberNetworks(repo)
    SettingsPageFrame(pageTitle(SettingsPages.MORE_NETWORKS), nav.back) {
        val others = networks?.others(Prefs.experimentalNetworks(ctx)).orEmpty()
        settingsGroup(key = "others", footer = tr("Connect a network to see its options here.")) {
            others.forEachIndexed { i, n ->
                if (i > 0) IosInsetDivider()
                IosSettingsRow(
                    title = Networks.name(n.id),
                    subtitle = tr("Not connected"),
                    leading = { NetworkIcon(n.id, 29.dp) },
                    onClick = { nav.openPage(SettingsPages.network(n.id)) },
                )
            }
        }
    }
}
