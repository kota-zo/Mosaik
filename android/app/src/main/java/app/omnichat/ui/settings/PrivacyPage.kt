package app.omnichat.ui.settings

import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AutoStories
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Circle
import androidx.compose.material.icons.filled.DoneAll
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.Screenshot
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.filled.Timer
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.omnichat.Premium
import app.omnichat.Prefs
import app.omnichat.Repo
import app.omnichat.tr
import app.omnichat.ui.AppleColors
import app.omnichat.ui.IosInsetDivider
import app.omnichat.ui.IosSettingsRow
import app.omnichat.ui.LocalSkin
import app.omnichat.ui.MosaikSheet
import app.omnichat.ui.SheetCard
import app.omnichat.ui.Upsell
import app.omnichat.ui.lockedTier
import kotlinx.coroutines.launch

/** Ghost mode (each part, or all of it), the app lock, hiding chats from the app switcher, Extra Privacy. */
@Composable
internal fun PrivacyPage(repo: Repo, nav: SettingsNav) {
    val skin = LocalSkin.current
    SettingsPageFrame(pageTitle(SettingsPages.PRIVACY), nav.back) {
        settingsGroup(
            header = tr("Ghost mode"),
            key = "ghost",
            footer = tr("Only what others see of you changes. Mosaik never reports a screenshot, on any plan."),
        ) { GhostSwitches(repo) }
        settingsGroup(header = tr("Lock"), key = "lock") { LockSwitches() }
        settingsGroup(
            header = tr("Link previews"),
            key = "previews",
            footer = tr("A link's preview is made by opening the link from your device, which the site can see. Off: no preview is made for the links you send, on any network."),
        ) { LinkPreviewSwitch(repo) }
        settingsGroup(key = "shield") {
            // Opens its own page even when locked: each protection is explained and tagged there.
            IosSettingsRow(
                title = tr("Extra Privacy"),
                subtitle = tr("Trackers, metadata, locked chats, clean-up"),
                icon = Icons.Default.Shield,
                iconColor = AppleColors.iosGreen(skin.dark),
                plan = lockedTier(Upsell.Perk.SHIELD),
                onClick = nav.openShield,
            )
        }
    }
}

/** Link previews of what the user sends, for every network (the engine makes them, or asks
 *  Telegram and Discord not to). */
@Composable
private fun LinkPreviewSwitch(repo: Repo) {
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var on by remember { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(Unit) { on = runCatching { repo.linkPreviews() }.getOrDefault(true) }
    val cur = on ?: return
    SettingSwitch(
        title = tr("Link previews"),
        subtitle = tr("Made for the links you send"),
        icon = Icons.Default.Link,
        iconColor = AppleColors.iosBlue(skin.dark),
        checked = cur,
    ) { v ->
        on = v
        scope.launch { runCatching { repo.setLinkPreviews(v) }.onFailure { on = !v } }
    }
}

/**
 * Ghost mode: one switch for all, or each part alone. The engine enforces it and checks the
 * plan; the app's older switches (read receipts, typing, story views) follow it.
 */
@Composable
private fun GhostSwitches(repo: Repo) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var g by remember { mutableStateOf<Repo.Ghost?>(null) }
    LaunchedEffect(Unit) {
        val engine = runCatching { repo.ghost() }.getOrDefault(Repo.Ghost(false, false, false, false))
        // Settings made before ghost mode existed count as ghost parts.
        g = engine.copy(
            read = engine.read || !Prefs.readReceipts(context),
            typing = engine.typing || !Prefs.typingIndicator(context),
            stories = engine.stories || !Prefs.statusReceipts(context),
        )
    }
    val cur = g ?: return
    val level = Premium.state.collectAsState().value.level
    // Plus hides reads and typing; the rest of ghost mode is Premium.
    val plusOk = level >= Premium.PLUS
    val allowed = level >= Premium.PREMIUM
    fun save(n: Repo.Ghost) {
        val before = cur
        g = n
        Prefs.setReadReceipts(context, !n.read)
        Prefs.setTypingIndicator(context, !n.typing)
        Prefs.setStatusReceipts(context, !n.stories)
        // The engine has the last word (it checks the licence): refused, the switches go back.
        scope.launch {
            runCatching { repo.setGhost(n) }.onFailure {
                g = before
                Prefs.setReadReceipts(context, !before.read)
                Prefs.setTypingIndicator(context, !before.typing)
                Prefs.setStatusReceipts(context, !before.stories)
                if (it.message?.contains("premium feature") == true) Upsell.ask(Upsell.Perk.GHOST)
            }
        }
    }
    val allOn = cur.read && cur.typing && cur.online && cur.stories && cur.viewOnce
    SettingSwitch(
        title = tr("Full ghost mode"),
        subtitle = tr("All of its parts at once"),
        icon = Icons.Default.VisibilityOff,
        iconColor = AppleColors.iosIndigo(skin.dark),
        checked = allOn,
        perk = Upsell.Perk.GHOST,
    ) { on -> save(Repo.Ghost(on, on, on, on, on)) }
    IosInsetDivider()
    SettingSwitch(
        title = tr("Hide read receipts"),
        subtitle = tr("No \"Seen\" sent; chats stay unread here too"),
        icon = Icons.Default.DoneAll,
        iconColor = AppleColors.iosBlue(skin.dark),
        checked = cur.read,
        perk = Upsell.Perk.GHOST_READ,
    ) { save(cur.copy(read = it)) }
    IosInsetDivider()
    SettingSwitch(
        title = tr("Hide typing"),
        subtitle = tr("No \"typing…\" on WhatsApp, Discord, Snapchat"),
        icon = Icons.Default.Edit,
        iconColor = AppleColors.iosBlue(skin.dark),
        checked = cur.typing,
        perk = Upsell.Perk.GHOST_READ,
    ) { save(cur.copy(typing = it)) }
    IosInsetDivider()
    SettingSwitch(
        title = tr("Hide online"),
        subtitle = tr("WhatsApp; you then don't see others online"),
        icon = Icons.Default.Circle,
        iconColor = AppleColors.iosGreen(skin.dark),
        checked = cur.online,
        perk = Upsell.Perk.GHOST,
    ) { save(cur.copy(online = it)) }
    IosInsetDivider()
    SettingSwitch(
        title = tr("Watch stories unseen"),
        subtitle = tr("Instagram stories and WhatsApp statuses"),
        icon = Icons.Default.AutoStories,
        iconColor = AppleColors.iosPink(skin.dark),
        checked = cur.stories,
        perk = Upsell.Perk.GHOST,
    ) { save(cur.copy(stories = it)) }
    IosInsetDivider()
    SettingSwitch(
        title = tr("Open Snaps & view-once unseen"),
        subtitle = tr("The sender isn't told, however often you open them"),
        icon = Icons.Default.PhotoCamera,
        iconColor = AppleColors.iosYellow(skin.dark),
        checked = cur.viewOnce,
        perk = Upsell.Perk.GHOST,
    ) { save(cur.copy(viewOnce = it)) }
    // A plan that ended: the parts stay chosen but do nothing until it is back; said, not hidden.
    if ((cur.read || cur.typing) && !plusOk || (cur.online || cur.stories || cur.viewOnce) && !allowed) {
        IosInsetDivider(startIndent = 14.dp)
        CardNote(tr("Some parts you turned on need a plan you no longer have: they are paused, and work again with the plan."))
    }
}

/** App lock (with its delay) and hiding the chats from the recent apps screen. */
@Composable
private fun LockSwitches() {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var lock by remember { mutableStateOf(Prefs.appLock(context)) }
    var secure by remember { mutableStateOf(Prefs.secureScreen(context)) }
    val canLock = remember { app.omnichat.AppLock.available(context) }
    var delay by remember { mutableStateOf(Prefs.lockDelay(context)) }
    var choosing by remember { mutableStateOf(false) }
    val choices = listOf(0L to tr("Immediately"), 60_000L to tr("After 1 minute"), 15 * 60_000L to tr("After 15 minutes"), 60 * 60_000L to tr("After 1 hour"))
    SettingSwitch(
        title = tr("Lock Mosaik"),
        subtitle = if (canLock) tr("Ask for your fingerprint, face or screen lock to open Mosaik.") else tr("Set up a screen lock on this phone first."),
        icon = Icons.Default.Lock,
        iconColor = AppleColors.iosBlue(skin.dark),
        checked = lock,
        enabled = canLock || lock,
    ) { on ->
        // Proving it's you first, as WhatsApp asks before switching its lock on or off.
        val activity = context as? android.app.Activity
        if (activity == null) { lock = on; Prefs.setAppLock(context, on) }
        else app.omnichat.AppLock.prompt(activity) { ok ->
            if (ok) { lock = on; Prefs.setAppLock(context, on); app.omnichat.AppLock.applySecure(activity) }
        }
    }
    if (lock) {
        IosInsetDivider()
        IosSettingsRow(
            title = tr("Lock automatically"),
            valueText = choices.firstOrNull { it.first == delay }?.second.orEmpty(),
            icon = Icons.Default.Timer,
            iconColor = AppleColors.iosBlue(skin.dark),
            onClick = { choosing = true },
        )
    }
    IosInsetDivider()
    SettingSwitch(
        title = tr("Hide chats in recent apps"),
        subtitle = tr("The app switcher shows a blank screen, and screenshots are blocked."),
        icon = Icons.Default.Screenshot,
        iconColor = Color8E,
        checked = secure,
    ) { on ->
        secure = on
        Prefs.setSecureScreen(context, on)
        (context as? android.app.Activity)?.let { app.omnichat.AppLock.applySecure(it) }
    }
    if (choosing) MosaikSheet(title = tr("Lock automatically"), onDismiss = { choosing = false }) { sheet ->
        SheetCard {
            choices.forEachIndexed { i, (ms, label) ->
                val tick: (@Composable () -> Unit)? = if (delay == ms) { { Icon(Icons.Default.Check, contentDescription = null, tint = skin.accent, modifier = Modifier.size(20.dp)) } } else null
                IosSettingsRow(
                    title = label, icon = Icons.Default.Timer, iconColor = AppleColors.iosBlue(skin.dark), showChevron = false,
                    trailing = tick,
                    onClick = { delay = ms; Prefs.setLockDelay(context, ms); sheet.close() },
                )
                if (i < choices.lastIndex) IosInsetDivider(startIndent = 55.dp)
            }
        }
    }
}

private val Color8E = androidx.compose.ui.graphics.Color(0xFF8E8E93)
