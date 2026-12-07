package app.omnichat.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Bookmark
import androidx.compose.material.icons.filled.DoneAll
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.RestoreFromTrash
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.BatteryGuide
import app.omnichat.Networks
import app.omnichat.Premium
import app.omnichat.OmniApp
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import app.omnichat.ui.settings.SettingsFootnote
import app.omnichat.ui.settings.SettingsPageFrame
import app.omnichat.ui.settings.settingsGroup
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch
import org.json.JSONObject

/**
 * A chat's own settings: each of Mosaik's settings that means something in one chat, set to
 * follow the general setting, or to Yes or No here. Kept by the engine (engine_chat.rs), which
 * also checks the plans and goes back over the chat's history when keeping is turned on.
 * Laid out like the settings pages: a row says the setting, whether it is on and where that
 * comes from, and opens on a touch to its explanation and the three choices. A setting the plan
 * lacks carries its plan's tag and opens that feature's sheet instead.
 */
@Composable
fun ChatSettingsPage(repo: Repo, roomId: String, name: String, close: () -> Unit) {
    val scope = rememberCoroutineScope()
    var data by remember { mutableStateOf<JSONObject?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    // One row open at a time, like an accordion.
    var open by remember { mutableStateOf<String?>(null) }
    suspend fun reload() {
        data = runCatching { repo.chatSettings(roomId) }.onFailure { error = it.shown }.getOrNull()
    }
    LaunchedEffect(roomId) {
        reload()
        OmniApp.instance.changes.filter { it.roomId == roomId && (it.kind == "chat_keeper" || it.kind == "room") }.collect { reload() }
    }
    AdaptiveDialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        SettingsPageFrame(tr("Settings for this chat"), close, backLabel = name) {
            item { SettingsFootnote(tr("Each setting follows Settings unless you change it here.")) }
            val d = data
            if (d != null) {
                val network = d.optString("network")
                val who = name.ifEmpty { Networks.name(network) }
                val items = d.optJSONArray("items")
                val all = (0 until (items?.length() ?: 0)).map { items!!.getJSONObject(it) }
                fun choose(it: JSONObject, choice: String) {
                    val key = it.optString("key")
                    if (choice == "on" && !it.optBoolean("allowed")) { Upsell.ask(perkOf(key)); return }
                    scope.launch {
                        error = null
                        runCatching { repo.setChatSetting(roomId, key, choice) }.onFailure { e -> error = e.shown }
                        reload()
                    }
                }
                for ((header, keys) in GROUPS) {
                    val rows = all.filter { it.optString("key") in keys }
                    if (rows.isEmpty()) continue
                    val keeping = header == "Keeping"
                    settingsGroup(header = tr(header), key = header) {
                        rows.forEachIndexed { n, it ->
                            if (n > 0) IosInsetDivider()
                            val key = it.optString("key")
                            SettingRow(it, who, open == key, { open = if (open == key) null else key }) { c -> choose(it, c) }
                        }
                        if (keeping) {
                            d.optJSONObject("keeper")?.let { k -> KeeperRows(k) }
                            IosInsetDivider()
                            Expandable(
                                title = tr("What cannot be recovered"),
                                icon = Icons.Default.Info,
                                color = Color(0xFF8E8E93), // iOS system grey
                                expanded = open == "lost",
                                toggle = { open = if (open == "lost") null else "lost" },
                            ) {
                                Explanation(tr("What cannot be recovered: a message deleted before Mosaik received it, or while keeping deleted messages was off for this chat; a photo or video deleted before it was downloaded; a view once photo or Snap opened before keeping was on; Snapchat chats Snapchat deleted before Mosaik saw them."))
                            }
                        }
                    }
                }
            }
            // Still loading: the grey outline of the rows.
            if (d == null && error == null) item(key = "loading") { SkeletonRows(rows = 4, avatar = 0.dp) }
            error?.let { e -> item { Text(e, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(16.dp)) } }
        }
    }
}

/** The page's groups, by header, and the settings in each. */
private val GROUPS = listOf(
    "Notifications" to setOf("notify"),
    "Ghost mode" to setOf("ghost_read", "ghost_typing", "ghost_view_once"),
    "Keeping" to setOf("keep_deleted", "keep_media", "snap_save"),
)

private fun perkOf(key: String): Upsell.Perk = when (key) {
    "ghost_read", "ghost_typing" -> Upsell.Perk.GHOST_READ
    "keep_media" -> Upsell.Perk.SAVE_MEDIA
    "keep_deleted" -> Upsell.Perk.KEEP_DELETED
    "snap_save" -> Upsell.Perk.SNAP_AUTO_SAVE
    else -> Upsell.Perk.GHOST
}

private fun titleOf(key: String): String = when (key) {
    "notify" -> tr("Notifications")
    "ghost_read" -> tr("Hide read receipts")
    "ghost_typing" -> tr("Hide typing")
    "ghost_view_once" -> tr("Open Snaps & view-once unseen")
    "keep_deleted" -> tr("Keep deleted messages")
    "keep_media" -> tr("Keep photos, videos & Snaps")
    "snap_save" -> tr("Save in chat")
    else -> key
}

private fun iconOf(key: String): ImageVector = when (key) {
    "notify" -> Icons.Default.Notifications
    "ghost_read" -> Icons.Default.DoneAll
    "ghost_typing" -> Icons.Default.Edit
    "ghost_view_once" -> Icons.Default.PhotoCamera
    "keep_deleted" -> Icons.Default.RestoreFromTrash
    "keep_media" -> Icons.Default.Download
    else -> Icons.Default.Bookmark
}

private fun colorOf(key: String, dark: Boolean): Color = when (key) {
    "notify" -> AppleColors.iosRed(dark)
    "ghost_read", "ghost_typing" -> AppleColors.iosBlue(dark)
    "ghost_view_once", "snap_save" -> AppleColors.iosYellow(dark)
    "keep_deleted" -> AppleColors.iosOrange(dark)
    else -> AppleColors.iosGreen(dark)
}

private fun textOf(key: String, name: String): String = when (key) {
    "notify" -> tr("No: never notified for this chat. Yes: notified even when it is muted.")
    "ghost_read" -> tr("Read this chat without sending \"Seen\"; it stays unread here too.")
    "ghost_typing" -> tr("Nobody in this chat sees \"typing…\".")
    "ghost_view_once" -> tr("The sender isn't told when you open their Snaps and view once media.")
    "keep_deleted" -> tr("What is deleted in this chat stays visible for you, also what came before you turned this on. Turning it on also downloads the chat's photos and videos, so a deletion doesn't take them.")
    "keep_media" -> tr("Downloads the photos, videos and Snaps of this chat that are still available, those already here and those to come, a few at a time. No Snap is marked opened. Timed Snaps stay on your phone's Snapchat.")
    "snap_save" -> tr("Snapchat's own save: %1\$s sees what you save. Turning it on also saves the messages already here that can still be saved, and Snaps once you open them. What is saved follows your Snapchat settings in Mosaik.", name)
    else -> ""
}

/** A row that shows its title (with a subtitle and a value), and opens on a touch to what [body] says. */
@Composable
private fun Expandable(
    title: String,
    icon: ImageVector,
    color: Color,
    expanded: Boolean,
    toggle: () -> Unit,
    subtitle: String = "",
    value: String = "",
    body: @Composable () -> Unit,
) {
    val skin = LocalSkin.current
    Column {
        IosSettingsRow(
            title = title,
            subtitle = subtitle,
            subtitleMaxLines = 1,
            icon = icon,
            iconColor = color,
            trailing = {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    if (value.isNotEmpty()) Text(value, style = MaterialTheme.typography.bodyMedium, color = skin.textDim, maxLines = 1)
                    Icon(
                        if (expanded) Icons.Default.KeyboardArrowUp else Icons.Default.KeyboardArrowDown,
                        contentDescription = null,
                        tint = skin.textDim.copy(alpha = 0.55f),
                        modifier = Modifier.padding(start = 4.dp).size(20.dp),
                    )
                }
            },
            onClick = toggle,
        )
        AnimatedVisibility(expanded) {
            // Lined up with the title, past the icon.
            Column(Modifier.fillMaxWidth().padding(start = 56.dp, end = 14.dp, bottom = 12.dp)) { body() }
        }
    }
}

@Composable
private fun Explanation(text: String) {
    Text(text, style = MaterialTheme.typography.bodySmall, color = LocalSkin.current.textDim)
}

/**
 * One setting: whether it is on in this chat, and whether that is Settings' choice or this chat's
 * own; opened, what it does and Default / Yes / No. Locked by the plan: its tag, and its sheet.
 */
@Composable
private fun SettingRow(it: JSONObject, name: String, expanded: Boolean, toggle: () -> Unit, choose: (String) -> Unit) {
    val skin = LocalSkin.current
    val key = it.optString("key")
    val choice = it.optString("choice")
    val tier = when (it.optString("tier")) { "premium" -> Premium.PREMIUM; "plus" -> Premium.PLUS; else -> Premium.FREE }
    if (tier > Premium.FREE && !it.optBoolean("allowed")) {
        // Off whatever was chosen: the plan's tag says why, a touch says what it would do.
        IosSettingsRow(
            title = titleOf(key),
            icon = iconOf(key),
            iconColor = colorOf(key, skin.dark),
            plan = tier,
            onClick = { Upsell.ask(perkOf(key)) },
        )
        return
    }
    Expandable(
        title = titleOf(key),
        icon = iconOf(key),
        color = colorOf(key, skin.dark),
        expanded = expanded,
        toggle = toggle,
        subtitle = if (choice == "on" || choice == "off") tr("Set for this chat") else tr("As in Settings"),
        value = if (it.optBoolean("on")) tr("Yes") else tr("No"),
    ) {
        val text = textOf(key, name)
        if (text.isNotEmpty()) Explanation(text)
        val choices = listOf("default", "on", "off")
        IosSegmentedControl(
            options = listOf(tr("Default"), tr("Yes"), tr("No")),
            selectedIndex = choices.indexOf(choice).coerceAtLeast(0),
            onSelect = { i -> choose(choices[i]) },
            modifier = Modifier.padding(top = 10.dp),
        )
    }
}

/** How far the keeper went over the chat's history, and what it found: rows of the Keeping card. */
@Composable
private fun KeeperRows(k: JSONObject) {
    if (!k.optBoolean("active") && !k.optBoolean("history")) return
    val skin = LocalSkin.current
    val done = k.optInt("done")
    val total = k.optInt("total")
    val running = k.optBoolean("running")
    val head = when {
        !k.optBoolean("active") -> tr("Stopped: keeping is off in this chat.")
        k.optString("waiting") == "snapchat" -> tr("Waiting for Snapchat to connect.")
        k.optLong("paused_until") > System.currentTimeMillis() -> tr("Paused: the network doesn't answer. Mosaik tries again in a few minutes.")
        k.optBoolean("fetching_older") -> tr("Getting this chat's older messages from Snapchat…")
        running -> tr("Going over this chat's history: %1\$d of %2\$d messages", done, total)
        else -> tr("History gone over: %1\$d messages. New ones are kept as they come.", total)
    }
    val lines = listOfNotNull(
        k.optInt("kept").takeIf { it > 0 }?.let { tr("%1\$d photos, videos and Snaps downloaded", it) },
        k.optInt("here").takeIf { it > 0 }?.let { tr("%1\$d already on this phone", it) },
        k.optInt("saved").takeIf { it > 0 }?.let { tr("%1\$d saved in chat", it) },
        k.optInt("unopened").takeIf { it > 0 }?.let { tr("%1\$d Snaps not opened yet: saved when you open them", it) },
        k.optInt("phone_only").takeIf { it > 0 }?.let { tr("%1\$d timed Snaps: only on your phone's Snapchat", it) },
        k.optInt("retrying").takeIf { it > 0 }?.let { tr("%1\$d to try again later", it) },
        k.optInt("gone").takeIf { it > 0 }?.let { tr("%1\$d no longer available", it) },
    )
    IosInsetDivider()
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 11.dp)) {
        IosIconSquircle(Icons.Default.History, AppleColors.iosPurple(skin.dark))
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(tr("This chat's history"), style = MaterialTheme.typography.bodyLarge, color = skin.text)
            Text(head, style = MaterialTheme.typography.bodySmall, color = skin.textDim, modifier = Modifier.padding(top = 1.dp))
            if (running && total > 0) LinearProgressIndicator(
                progress = { done.toFloat() / total },
                color = skin.accent,
                modifier = Modifier.fillMaxWidth().padding(vertical = 6.dp).clip(RoundedCornerShape(2.dp)),
            )
            lines.forEach { Text("• $it", style = MaterialTheme.typography.bodySmall, color = skin.textDim) }
            // Under battery optimisation the keeper stops with the screen off: one line to allow it.
            val context = LocalContext.current
            if (running && k.optBoolean("history") && !BatteryGuide.isIgnoringOptimizations(context)) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 2.dp)) {
                    Text(tr("Stops when the screen is off."), style = MaterialTheme.typography.bodySmall, color = skin.textDim, modifier = Modifier.weight(1f))
                    TextButton(onClick = { BatteryGuide.requestExemption(context) }) { Text(tr("Allow"), style = MaterialTheme.typography.bodySmall) }
                }
            }
        }
    }
}
