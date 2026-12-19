package app.omnichat.ui.settings

import android.content.Intent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Alarm
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.BatteryChargingFull
import androidx.compose.material.icons.filled.BugReport
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.DarkMode
import androidx.compose.material.icons.filled.CleaningServices
import androidx.compose.material.icons.filled.FiberManualRecord
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Forum
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.GraphicEq
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Lightbulb
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.ScheduleSend
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.Work
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.omnichat.ChatNotifs
import app.omnichat.Prefs
import app.omnichat.Repo
import app.omnichat.tr
import app.omnichat.ui.AppleColors
import app.omnichat.ui.IosInsetDivider
import app.omnichat.ui.IosSettingsRow
import app.omnichat.ui.LocalSkin
import app.omnichat.ui.SkeletonRows
import app.omnichat.ui.ReportDialog
import app.omnichat.ui.SuggestDialog
import app.omnichat.ui.TranscriptModelsSheet
import app.omnichat.ui.Upsell
import app.omnichat.ui.lockedTier
import app.omnichat.ui.communityUrl
import kotlinx.coroutines.launch

/** A settings page, by its id ([SettingsPages]). */
@Composable
fun SettingsPageScreen(repo: Repo, page: String, nav: SettingsNav) {
    val net = SettingsPages.networkOf(page)
    when {
        net != null -> NetworkSettingsPage(repo, net, nav)
        page == SettingsPages.NOTIFICATIONS -> NotificationsPage(nav)
        page == SettingsPages.FOCUS -> FocusPage(repo, nav)
        page == SettingsPages.PRIVACY -> PrivacyPage(repo, nav)
        page == SettingsPages.CHATS -> ChatsPage(repo, nav)
        page == SettingsPages.MESSAGES -> MessagesPage(nav)
        page == SettingsPages.STORAGE -> StoragePage(repo, nav)
        page == SettingsPages.HELP -> HelpPage(repo, nav)
        page == SettingsPages.DEVICES -> DevicesPage(nav)
        page == SettingsPages.MORE_NETWORKS -> MoreNetworksPage(repo, nav)
        page == SettingsPages.LABS -> LabsPage(repo, nav)
        else -> SettingsPageFrame(tr("Settings"), nav.back) {}
    }
}

/** What notifies, how, and the calls. Network-specific notifications are on their network's page. */
@Composable
private fun NotificationsPage(nav: SettingsNav) {
    val skin = LocalSkin.current
    val ctx = LocalContext.current
    val notifVer by ChatNotifs.version.collectAsState()
    val reactions = remember(notifVer) { ChatNotifs.reactions(ctx) }
    val voiceText = remember(notifVer) { ChatNotifs.transcribeVoice(ctx) }
    val models by app.omnichat.Transcriber.version.collectAsState()
    val model = remember(models) { app.omnichat.Transcriber.chosen(ctx) }
    var showModels by remember { mutableStateOf(false) }
    if (showModels) TranscriptModelsSheet(ready = { ChatNotifs.setTranscribeVoice(ctx, true) }) { showModels = false }
    // The battery exemption and full screen permission change in Android's screens: read again on return.
    var resumed by remember { mutableStateOf(0) }
    OnResume { resumed++ }
    val exempt = remember(resumed) { app.omnichat.BatteryGuide.isIgnoringOptimizations(ctx) }

    SettingsPageFrame(pageTitle(SettingsPages.NOTIFICATIONS), nav.back) {
        settingsGroup(header = tr("Notifications"), key = "notifs", footer = tr("Snapchat's own notifications are on the Snapchat page.")) {
            SettingSwitch(
                title = tr("Reaction notifications"),
                subtitle = if (reactions) tr("When someone reacts to your messages (each chat can turn them off)") else tr("Reactions don't notify"),
                icon = Icons.Default.Notifications,
                iconColor = AppleColors.iosOrange(skin.dark),
                checked = reactions,
            ) { ChatNotifs.setReactions(ctx, it) }
            IosInsetDivider()
            SettingSwitch(
                title = tr("Read voice messages in notifications"),
                subtitle = when {
                    voiceText && model == null -> tr("Choose a transcription model first: Messages & tools → Voice message transcription")
                    else -> tr("Their words, transcribed on this phone (Android Auto reads them)")
                },
                icon = Icons.Default.GraphicEq,
                iconColor = AppleColors.iosBlue(skin.dark),
                checked = voiceText,
                perk = Upsell.Perk.TRANSCRIBE,
            ) { on ->
                if (!on) ChatNotifs.setTranscribeVoice(ctx, false)
                else Upsell.gate(Upsell.Perk.TRANSCRIBE) {
                    // Without a model nothing can be read: choosing one turns it on.
                    if (app.omnichat.Transcriber.chosen(ctx) == null) showModels = true else ChatNotifs.setTranscribeVoice(ctx, true)
                }
            }
            IosInsetDivider()
            val uiVer by app.omnichat.Prefs.uiVersion.collectAsState()
            val hideLocked = remember(uiVer) { app.omnichat.Prefs.notifHideLocked(ctx) }
            SettingSwitch(
                title = tr("Hide messages while locked"),
                subtitle = tr("While Mosaik is locked (app lock), notifications say \"New message\", without Reply. Locked chats always do."),
                icon = Icons.Default.Lock,
                iconColor = AppleColors.iosIndigo(skin.dark),
                checked = hideLocked,
            ) { app.omnichat.Prefs.setNotifHideLocked(ctx, it) }
            IosInsetDivider()
            IosSettingsRow(
                title = tr("Background notifications"),
                subtitle = if (exempt) tr("Unrestricted (recommended)") else tr("Tap to allow background activity"),
                icon = Icons.Default.BatteryChargingFull,
                iconColor = AppleColors.iosGreen(skin.dark),
                onClick = { app.omnichat.BatteryGuide.requestExemption(ctx) },
            )
            IosInsetDivider()
            IosSettingsRow(
                title = tr("Sounds and notification channels"),
                subtitle = tr("Android's settings for Mosaik's notifications"),
                icon = Icons.Default.MusicNote,
                iconColor = AppleColors.iosPink(skin.dark),
                onClick = {
                    runCatching {
                        ctx.startActivity(Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, ctx.packageName))
                    }
                },
            )
        }
        settingsGroup(key = "focus") {
            val focusVer by app.omnichat.Focus.version.collectAsState()
            val focus = remember(focusVer) { app.omnichat.Focus.active(ctx) }
            IosSettingsRow(
                title = tr("Focus modes"),
                subtitle = focus?.let { tr("%1\$s is on", it.emoji + " " + it.name) } ?: tr("Quiet notifications, except from the people you choose"),
                icon = Icons.Default.DarkMode,
                iconColor = AppleColors.iosIndigo(skin.dark),
                onClick = { nav.openPage(SettingsPages.FOCUS) },
            )
        }
        settingsGroup(header = tr("Calls"), key = "calls", footer = tr("Which networks ring in Mosaik is set on each network's page.")) {
            var autoRecord by remember { mutableStateOf(Prefs.autoRecordCalls(ctx)) }
            SettingSwitch(
                title = tr("Record calls automatically"),
                subtitle = tr("Saved in Recordings/Mosaik. Check that recording a call is allowed where you live."),
                icon = Icons.Default.FiberManualRecord,
                iconColor = AppleColors.iosRed(skin.dark),
                checked = autoRecord,
            ) { autoRecord = it; Prefs.setAutoRecordCalls(ctx, it) }
            if (android.os.Build.VERSION.SDK_INT >= 34) {
                val fullScreen = remember(resumed) {
                    ctx.getSystemService(android.app.NotificationManager::class.java)?.canUseFullScreenIntent() == true
                }
                IosInsetDivider()
                IosSettingsRow(
                    title = tr("Calls full screen"),
                    subtitle = if (fullScreen) tr("Incoming calls show over the lock screen") else tr("Tap to show incoming calls over the lock screen"),
                    icon = Icons.Default.Call,
                    iconColor = AppleColors.iosGreen(skin.dark),
                    onClick = {
                        runCatching {
                            ctx.startActivity(Intent(android.provider.Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT, android.net.Uri.parse("package:" + ctx.packageName)))
                        }
                    },
                )
            }
        }
    }
}

/** Tools that work on every network: folders, Work, scheduled messages, reminders, starred, transcription. */
@Composable
private fun MessagesPage(nav: SettingsNav) {
    val skin = LocalSkin.current
    val ctx = LocalContext.current
    var showReminders by remember { mutableStateOf(false) }
    if (showReminders) app.omnichat.ui.RemindersDialog { showReminders = false }
    var showModels by remember { mutableStateOf(false) }
    if (showModels) TranscriptModelsSheet { showModels = false }
    val models by app.omnichat.Transcriber.version.collectAsState()
    val model = remember(models) { app.omnichat.Transcriber.chosen(ctx) }

    SettingsPageFrame(pageTitle(SettingsPages.MESSAGES), nav.back) {
        settingsGroup(header = tr("Organise"), key = "organise") {
            IosSettingsRow(
                title = tr("Folders"),
                subtitle = tr("Chats of every network sorted, one message to a whole folder"),
                icon = Icons.Default.Folder,
                iconColor = AppleColors.iosIndigo(skin.dark),
                onClick = nav.openFolders,
            )
            IosInsetDivider()
            IosSettingsRow(
                title = tr("Work"),
                subtitle = tr("Clients, group messages, quick replies, away message, statistics"),
                icon = Icons.Default.Work,
                iconColor = skin.accent,
                onClick = nav.openWork,
            )
            IosInsetDivider()
            IosSettingsRow(
                title = tr("Starred messages"),
                subtitle = tr("Messages you kept, from every chat"),
                icon = Icons.Default.Star,
                iconColor = AppleColors.iosYellow(skin.dark),
                onClick = nav.openStarred,
            )
        }
        settingsGroup(header = tr("Later"), key = "later") {
            IosSettingsRow(
                title = tr("Scheduled messages"),
                subtitle = tr("Messages waiting to be sent"),
                icon = Icons.Default.ScheduleSend,
                iconColor = skin.accent,
                plan = lockedTier(Upsell.Perk.SCHEDULED),
                onClick = { Upsell.gate(Upsell.Perk.SCHEDULED) { nav.openScheduled() } },
            )
            IosInsetDivider()
            IosSettingsRow(
                title = tr("Reminders"),
                subtitle = tr("Messages you asked to be reminded of"),
                icon = Icons.Default.Alarm,
                iconColor = AppleColors.iosOrange(skin.dark),
                plan = lockedTier(Upsell.Perk.REMINDERS),
                onClick = { Upsell.gate(Upsell.Perk.REMINDERS) { showReminders = true } },
            )
        }
        settingsGroup(header = tr("Voice messages"), key = "voice", footer = tr("Voice messages are turned into text on this phone: no sound and no text leaves it.")) {
            IosSettingsRow(
                title = tr("Voice message transcription"),
                subtitle = if (model != null) tr("On this phone · model: %1\$s", tr(model.label)) else tr("On this phone only; choose a model"),
                icon = Icons.Default.GraphicEq,
                iconColor = AppleColors.iosPurple(skin.dark),
                plan = lockedTier(Upsell.Perk.TRANSCRIBE),
                onClick = { Upsell.gate(Upsell.Perk.TRANSCRIBE) { showModels = true } },
            )
        }
    }
}

/** What Mosaik takes on the phone, by kind, and emptying what it can make again. */
@Composable
private fun StoragePage(repo: Repo, nav: SettingsNav) {
    val skin = LocalSkin.current
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var use by remember { mutableStateOf<app.omnichat.Storage.Use?>(null) }
    var busy by remember { mutableStateOf(false) }
    var freed by remember { mutableStateOf<Long?>(null) }
    LaunchedEffect(Unit) { use = app.omnichat.Storage.use(ctx) }
    fun size(n: Long) = android.text.format.Formatter.formatShortFileSize(ctx, n)
    var autoDownload by remember { mutableStateOf<app.omnichat.AutoDownload.Connection?>(null) }
    autoDownload?.let { c -> AutoDownloadSheet(c) { autoDownload = null } }

    SettingsPageFrame(pageTitle(SettingsPages.STORAGE), nav.back) {
        autoDownloadGroup { autoDownload = it }
        settingsGroup(header = tr("Storage"), key = "use") {
            val u = use
            if (u == null) {
                SkeletonRows(rows = 4, avatar = 0.dp)
            } else {
                val rows = listOf(
                    tr("Photos, videos and files") to u.media,
                    tr("Messages") to u.messages,
                    tr("Voice transcription models") to u.models,
                    tr("Cache") to u.cache,
                )
                rows.forEachIndexed { i, (label, n) ->
                    if (i > 0) IosInsetDivider(startIndent = 14.dp)
                    IosSettingsRow(title = label, valueText = size(n), showChevron = false)
                }
                IosInsetDivider(startIndent = 14.dp)
                Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp)) {
                    Text(tr("Total"), fontWeight = FontWeight.SemiBold, color = skin.text, modifier = Modifier.weight(1f))
                    Text(size(u.total), fontWeight = FontWeight.SemiBold, color = skin.text)
                }
            }
        }
        settingsGroup(
            key = "clear",
            footer = tr("Emptying the cache removes only copies that can be made again: no message, no photo you received."),
        ) {
            val spinner: (@Composable () -> Unit)? = if (busy) { { CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp) } } else null
            IosSettingsRow(
                title = if (busy) tr("Emptying the cache…") else tr("Empty the cache"),
                subtitle = freed?.let { tr("%1\$s freed", size(it)) }.orEmpty(),
                icon = Icons.Default.CleaningServices,
                iconColor = AppleColors.iosBlue(skin.dark),
                showChevron = false,
                trailing = spinner,
                onClick = {
                    if (!busy) {
                        busy = true
                        scope.launch {
                            val before = use?.total ?: app.omnichat.Storage.use(ctx).total
                            runCatching { app.omnichat.Storage.clear(ctx, repo) }
                            val after = app.omnichat.Storage.use(ctx)
                            use = after
                            freed = (before - after.total).coerceAtLeast(0)
                            busy = false
                        }
                    }
                },
            )
        }
    }
}

/** Help, ideas, the setup assistant and the app's version. */
@Composable
private fun HelpPage(repo: Repo, nav: SettingsNav) {
    val skin = LocalSkin.current
    val ctx = LocalContext.current
    var showReport by remember { mutableStateOf(false) }
    if (showReport) ReportDialog(repo) { showReport = false }
    var showSuggest by remember { mutableStateOf(false) }
    if (showSuggest) SuggestDialog(repo) { showSuggest = false }

    SettingsPageFrame(pageTitle(SettingsPages.HELP), nav.back) {
        settingsGroup(header = tr("Help & Feedback"), key = "help") {
            IosSettingsRow(
                title = tr("Report a problem"),
                subtitle = tr("Save it as a file or send it to us, with the app's logs"),
                icon = Icons.Default.BugReport,
                iconColor = AppleColors.iosRed(skin.dark),
                onClick = { showReport = true },
            )
            IosInsetDivider()
            IosSettingsRow(
                title = tr("Suggest an idea"),
                subtitle = tr("A feature or a network you'd like in Mosaik"),
                icon = Icons.Default.Lightbulb,
                iconColor = AppleColors.iosOrange(skin.dark),
                onClick = { showSuggest = true },
            )
            if (communityUrl.isNotEmpty()) {
                IosInsetDivider()
                IosSettingsRow(
                    title = tr("Mosaik community"),
                    subtitle = tr("Talk with other users and follow what's coming, on Discord"),
                    icon = Icons.Default.Forum,
                    iconColor = Color(0xFF5865F2),
                    onClick = { runCatching { ctx.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(communityUrl))) } },
                )
            }
        }
        settingsGroup(header = tr("About"), key = "about") {
            IosSettingsRow(
                title = tr("Re-run setup assistant"),
                subtitle = tr("Replay the welcome pages and the appearance choices"),
                icon = Icons.Default.AutoAwesome,
                iconColor = AppleColors.iosIndigo(skin.dark),
                onClick = nav.openWelcome,
            )
            IosInsetDivider()
            IosSettingsRow(
                title = tr("About Mosaik"),
                subtitle = tr("Version, updates, licences, privacy"),
                valueText = runCatching { ctx.packageManager.getPackageInfo(ctx.packageName, 0).versionName }.getOrNull().orEmpty(),
                icon = Icons.Default.Info,
                iconColor = Color(0xFF8E8E93),
                onClick = nav.openAbout,
            )
        }
    }
}

/** Calls [block] each time the screen comes back to the front (back from one of Android's screens). */
@Composable
internal fun OnResume(block: () -> Unit) {
    val owner = androidx.compose.ui.platform.LocalLifecycleOwner.current
    androidx.compose.runtime.DisposableEffect(owner) {
        val o = androidx.lifecycle.LifecycleEventObserver { _, e -> if (e == androidx.lifecycle.Lifecycle.Event.ON_RESUME) block() }
        owner.lifecycle.addObserver(o)
        onDispose { owner.lifecycle.removeObserver(o) }
    }
}

/** A small grey explanation inside a card (no row of its own). */
@Composable
internal fun CardNote(text: String) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(text, style = MaterialTheme.typography.bodySmall, color = LocalSkin.current.textDim)
    }
}
