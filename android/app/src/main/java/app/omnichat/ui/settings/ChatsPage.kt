package app.omnichat.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Language
import androidx.compose.material.icons.filled.Palette
import androidx.compose.material.icons.filled.Slideshow
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material.icons.filled.Wallpaper
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.omnichat.Networks
import app.omnichat.Prefs
import app.omnichat.Repo
import app.omnichat.tr
import app.omnichat.ui.AppleColors
import app.omnichat.ui.BackgroundSheet
import app.omnichat.ui.IosInsetDivider
import app.omnichat.ui.IosSettingsRow
import app.omnichat.ui.LocalSkin
import app.omnichat.ui.MosaikSheet
import app.omnichat.ui.NetworkIcon
import app.omnichat.ui.SheetButton
import app.omnichat.ui.SheetCard
import app.omnichat.ui.rememberHaptics

/** How Mosaik looks (style, theme, colour, backgrounds, language) and what the inbox shows. */
@Composable
internal fun ChatsPage(repo: Repo, nav: SettingsNav) {
    val skin = LocalSkin.current
    val ctx = LocalContext.current
    val uiVer by Prefs.uiVersion.collectAsState()
    val applyEverywhere = remember(uiVer) { Prefs.applyMosaikEverywhere(ctx) }
    val feedButton = remember(uiVer) { Prefs.feedButton(ctx) }
    val networks = rememberNetworks(repo)
    val connected = networks?.connected.orEmpty().map { it.id }
    var backgrounds by remember { mutableStateOf(false) }
    if (backgrounds) BackgroundSheet(repo, "") { backgrounds = false }
    var showLanguage by remember { mutableStateOf(false) }
    if (showLanguage) LanguageDialog { showLanguage = false }
    var showOrder by remember { mutableStateOf(false) }
    if (showOrder) SpacebarOrderDialog(connected) { showOrder = false }

    SettingsPageFrame(pageTitle(SettingsPages.CHATS), nav.back) {
        settingsGroup(header = tr("Appearance"), key = "look") {
            AppIconPicker()
            IosInsetDivider()
            SettingSwitch(
                title = tr("Apply Mosaik style everywhere"),
                subtitle = tr("Use our unified Liquid Glass look on every network instead of native skins"),
                icon = Icons.Default.Palette,
                iconColor = AppleColors.iosPurple(skin.dark),
                checked = applyEverywhere,
            ) { Prefs.setApplyMosaikEverywhere(ctx, it) }
            IosInsetDivider()
            Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp)) {
                Text(tr("Theme"), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = skin.text, modifier = Modifier.padding(bottom = 8.dp))
                ThemeModePicker()
            }
            IosInsetDivider(startIndent = 14.dp)
            Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp)) {
                Text(tr("Accent colour"), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = skin.text, modifier = Modifier.padding(bottom = 10.dp))
                AccentPicker()
            }
            IosInsetDivider()
            IosSettingsRow(
                title = tr("Background of all chats"),
                subtitle = tr("A photo, colours, or each chat's own theme"),
                icon = Icons.Default.Wallpaper,
                iconColor = AppleColors.iosPurple(skin.dark),
                onClick = { backgrounds = true },
            )
            IosInsetDivider()
            IosSettingsRow(
                title = tr("Language"),
                valueText = app.omnichat.I18n.languageName(app.omnichat.I18n.chosen(ctx)),
                icon = Icons.Default.Language,
                iconColor = AppleColors.iosBlue(skin.dark),
                onClick = { showLanguage = true },
            )
        }
        settingsGroup(header = tr("Inbox"), key = "inbox", footer = tr("What each network shows above its chats is on its own page.")) {
            IosSettingsRow(
                title = tr("Customise Spacebar"),
                subtitle = tr("Reorder networks in the floating dock"),
                icon = Icons.Default.Tune,
                iconColor = skin.accent,
                onClick = { showOrder = true },
            )
            // The feed button exists for Instagram's Reels and TikTok's For You only.
            if ("instagram" in connected || "tiktok" in connected) {
                IosInsetDivider()
                SettingSwitch(
                    title = tr("Reels and For You button"),
                    subtitle = tr("Off, the feed stays out of the way: a long press on the title opens it"),
                    icon = Icons.Default.Slideshow,
                    iconColor = AppleColors.iosPink(skin.dark),
                    checked = feedButton,
                ) { Prefs.setFeedButton(ctx, it) }
            }
        }
        // Its place before: the setting is now with storage, as in WhatsApp.
        settingsGroup(header = tr("Media"), key = "media") {
            IosSettingsRow(
                title = tr("Media auto-download"),
                subtitle = tr("In Storage & data"),
                icon = Icons.Default.Download,
                iconColor = AppleColors.iosGreen(skin.dark),
                onClick = { nav.openPage(SettingsPages.STORAGE) },
            )
        }
    }
}

/** The order of the networks in the floating dock: up and down arrows, saved on Done. */
@Composable
private fun SpacebarOrderDialog(connected: List<String>, close: () -> Unit) {
    val skin = LocalSkin.current
    val ctx = LocalContext.current
    val defaultNets = listOf("whatsapp", "instagram", "discord", "snapchat", "tiktok", "telegram", "messenger", "signal")
    val initial = remember(connected) {
        val active = connected.distinct()
        val allOrder = (Prefs.networkOrder(ctx) + defaultNets).distinct()
        if (active.isNotEmpty()) allOrder.filter { it in active } + active.filter { it !in allOrder } else allOrder
    }
    var list by remember(initial) { mutableStateOf(initial) }
    val haptics = rememberHaptics()
    fun swap(a: Int, b: Int) { val m = list.toMutableList(); val t = m[a]; m[a] = m[b]; m[b] = t; list = m }
    MosaikSheet(title = tr("Customise Spacebar"), onDismiss = close) { sheet ->
        Column(
            Modifier.padding(horizontal = 16.dp).padding(top = 16.dp).heightIn(max = 460.dp).verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            list.forEachIndexed { idx, net ->
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp))
                        .background(AppleColors.card(skin.dark))
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    NetworkIcon(net, 26.dp)
                    Spacer(Modifier.width(10.dp))
                    Text(Networks.name(net), modifier = Modifier.weight(1f), fontWeight = FontWeight.Medium, color = skin.text)
                    IconButton(enabled = idx > 0, onClick = { haptics.tick(); swap(idx, idx - 1) }, modifier = Modifier.size(30.dp)) {
                        Icon(Icons.Default.KeyboardArrowUp, contentDescription = tr("Move up"))
                    }
                    IconButton(enabled = idx < list.lastIndex, onClick = { haptics.tick(); swap(idx, idx + 1) }, modifier = Modifier.size(30.dp)) {
                        Icon(Icons.Default.KeyboardArrowDown, contentDescription = tr("Move down"))
                    }
                }
            }
        }
        SheetButton(tr("Done"), onClick = { Prefs.setNetworkOrder(ctx, list); sheet.close() })
    }
}

/** The app's language: the phone's, or one Mosaik is translated into. */
@Composable
private fun LanguageDialog(close: () -> Unit) {
    val context = LocalContext.current
    val now = remember { app.omnichat.I18n.chosen(context) }
    val skin = LocalSkin.current
    MosaikSheet(title = tr("Language"), onDismiss = close) { sheet ->
        SheetCard(Modifier.heightIn(max = 520.dp)) {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                val codes = listOf("") + app.omnichat.I18n.languages
                codes.forEachIndexed { i, code ->
                    val tick: (@Composable () -> Unit)? = if (code == now) { { Icon(Icons.Default.Check, contentDescription = null, tint = skin.accent, modifier = Modifier.size(20.dp)) } } else null
                    IosSettingsRow(
                        title = app.omnichat.I18n.languageName(code),
                        icon = Icons.Default.Language, iconColor = AppleColors.iosBlue(skin.dark), showChevron = false,
                        trailing = tick,
                        onClick = {
                            sheet.close {
                                if (code != now) {
                                    app.omnichat.I18n.choose(context, code)
                                    // Every screen reads its texts again, in the new language; this page shows again.
                                    (context as? android.app.Activity)?.let {
                                        it.intent.putExtra(app.omnichat.MainActivity.EXTRA_SETTINGS, true)
                                        it.intent.putExtra(app.omnichat.MainActivity.EXTRA_SETTINGS_PAGE, SettingsPages.CHATS)
                                        it.recreate()
                                    }
                                }
                            }
                        },
                    )
                    if (i < codes.lastIndex) IosInsetDivider(startIndent = 55.dp)
                }
            }
        }
    }
}
