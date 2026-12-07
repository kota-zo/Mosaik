package app.omnichat.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Groups
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TimePicker
import androidx.compose.material3.rememberTimePickerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.dp
import app.omnichat.Focus
import app.omnichat.Networks
import app.omnichat.Repo
import app.omnichat.Room
import app.omnichat.calledName
import app.omnichat.tr
import app.omnichat.ui.AppleColors
import app.omnichat.ui.ChatPicker
import app.omnichat.ui.ConfirmSheet
import app.omnichat.ui.EndField
import app.omnichat.ui.IosInsetDivider
import app.omnichat.ui.IosSettingsRow
import app.omnichat.ui.IosSwitch
import app.omnichat.ui.LocalSkin
import app.omnichat.ui.NetworkIcon

internal fun focusClock(m: Int) = "%02d:%02d".format(m / 60, m % 60)

/** When a mode comes on by itself, in a few words ("Mon–Fri · 09:00–18:00"). */
internal fun focusWhen(m: Focus.Mode): String {
    if (!m.schedule || m.days.isEmpty()) return tr("By hand")
    val days = if (m.days.size == 7) tr("Every day") else m.days.sorted().joinToString(" ") {
        java.time.DayOfWeek.of(it).getDisplayName(java.time.format.TextStyle.SHORT, java.util.Locale.getDefault())
    }
    val hours = if (m.from == m.to) tr("All day") else focusClock(m.from) + "–" + focusClock(m.to)
    return "$days · $hours"
}

/** The focus modes: each one on or off, made and changed here. */
@Composable
internal fun FocusPage(repo: Repo, nav: SettingsNav) {
    val skin = LocalSkin.current
    val ctx = LocalContext.current
    val ver by Focus.version.collectAsState()
    val modes = remember(ver) { Focus.modes(ctx) }
    // Schedules turn modes on and off as time passes: read again each minute.
    var tick by remember { mutableStateOf(0) }
    LaunchedEffect(Unit) { while (true) { kotlinx.coroutines.delay(60_000); tick++ } }
    val active = remember(ver, tick) { Focus.active(ctx) }
    var editing by remember { mutableStateOf<Focus.Mode?>(null) }
    editing?.let { m -> FocusEditor(repo, m, back = { editing = null }); return }

    SettingsPageFrame(pageTitle(SettingsPages.FOCUS), nav.back) {
        settingsGroup(
            header = tr("Focus modes"),
            key = "modes",
            footer = tr("While a mode is on, notifications come without sound or pop-up, except from the people you let through."),
        ) {
            modes.forEachIndexed { i, m ->
                if (i > 0) IosInsetDivider()
                val on = active?.id == m.id
                IosSettingsRow(
                    title = m.name,
                    subtitle = if (on) tr("On") + " · " + focusWhen(m) else focusWhen(m),
                    leading = { Text(m.emoji, style = MaterialTheme.typography.titleLarge) },
                    trailing = { IosSwitch(on, { Focus.set(ctx, m.id, it) }) },
                    onClick = { editing = m },
                )
            }
            if (modes.isNotEmpty()) IosInsetDivider()
            IosSettingsRow(
                title = tr("New focus mode"),
                icon = Icons.Default.Add,
                iconColor = AppleColors.iosIndigo(skin.dark),
                onClick = { editing = Focus.Mode(Focus.newId(), "", Focus.emojis.first()) },
            )
        }
    }
}

/** One mode: its name and icon, who may notify, calls and groups, its schedule. Saved as it changes. */
@OptIn(ExperimentalMaterial3Api::class, androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
private fun FocusEditor(repo: Repo, start: Focus.Mode, back: () -> Unit) {
    val skin = LocalSkin.current
    val ctx = LocalContext.current
    var m by remember(start.id) { mutableStateOf(start) }
    // Saved once it has a name.
    fun put(n: Focus.Mode) { m = n; if (n.name.isNotBlank()) Focus.save(ctx, n) }
    var rooms by remember { mutableStateOf<List<Room>>(emptyList()) }
    LaunchedEffect(Unit) { rooms = runCatching { repo.rooms() }.getOrDefault(emptyList()) }
    var picking by remember { mutableStateOf(false) }
    var time by remember { mutableStateOf("") }
    var deleting by remember { mutableStateOf(false) }

    if (picking) ChatPicker(repo, tr("Who can notify you"), rooms, m.allowed, done = { put(m.copy(allowed = it)); picking = false }, close = { picking = false })
    if (time.isNotEmpty()) {
        val at = if (time == "from") m.from else m.to
        val state = rememberTimePickerState(at / 60, at % 60, is24Hour = true)
        AlertDialog(
            onDismissRequest = { time = "" },
            text = { TimePicker(state) },
            confirmButton = {
                TextButton(onClick = {
                    val v = state.hour * 60 + state.minute
                    put(if (time == "from") m.copy(from = v) else m.copy(to = v))
                    time = ""
                }) { Text(tr("Done"), color = skin.accent) }
            },
            dismissButton = { TextButton(onClick = { time = "" }) { Text(tr("Cancel")) } },
        )
    }
    if (deleting) ConfirmSheet(
        title = tr("Delete this focus mode?"),
        confirm = tr("Delete"),
        onConfirm = { Focus.delete(ctx, m.id); back() },
        onDismiss = { deleting = false },
    )

    SettingsPageFrame(m.name.ifBlank { tr("New focus mode") }, back, backLabel = pageTitle(SettingsPages.FOCUS)) {
        settingsGroup(header = tr("Name"), key = "name") {
            Column(Modifier.padding(14.dp)) {
                Box(Modifier.fillMaxWidth()) {
                    if (m.name.isEmpty()) Text(tr("Work, Home, Sleep…"), color = skin.textDim, style = MaterialTheme.typography.bodyLarge)
                    EndField(
                        m.name, { put(m.copy(name = it.take(30))) }, cursorBrush = SolidColor(skin.accent),
                        textStyle = MaterialTheme.typography.bodyLarge.copy(color = skin.text), modifier = Modifier.fillMaxWidth(),
                        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
                    )
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.padding(top = 12.dp)) {
                    Focus.emojis.forEach { e ->
                        Box(
                            Modifier.size(40.dp).clip(CircleShape)
                                .background(if (m.emoji == e) skin.accent.copy(alpha = 0.25f) else AppleColors.cardSecondary(skin.dark))
                                .clickable { put(m.copy(emoji = e)) },
                            contentAlignment = Alignment.Center,
                        ) { Text(e, style = MaterialTheme.typography.titleMedium) }
                    }
                }
            }
        }
        settingsGroup(
            header = tr("Who can notify you"),
            key = "people",
            footer = tr("Their chats on other networks count too, when linked on their contact card."),
        ) {
            val chosen = rooms.filter { it.id in m.allowed }
            chosen.forEachIndexed { i, r ->
                if (i > 0) IosInsetDivider()
                IosSettingsRow(
                    title = r.calledName(ctx).ifEmpty { tr("Unnamed chat") },
                    subtitle = Networks.name(r.network),
                    leading = { NetworkIcon(r.network, 30.dp) },
                    showChevron = false,
                    trailing = {
                        Icon(
                            Icons.Default.Close, contentDescription = tr("Remove"), tint = skin.textDim,
                            modifier = Modifier.clip(CircleShape).clickable { put(m.copy(allowed = m.allowed - r.id)) }.padding(4.dp).size(20.dp),
                        )
                    },
                )
            }
            if (chosen.isNotEmpty()) IosInsetDivider()
            IosSettingsRow(
                title = tr("Choose people and chats"),
                icon = Icons.Default.Add,
                iconColor = AppleColors.iosBlue(skin.dark),
                valueText = if (m.allowed.isEmpty()) "" else m.allowed.size.toString(),
                onClick = { picking = true },
            )
            IosInsetDivider()
            SettingSwitch(
                title = tr("Allow their calls"),
                subtitle = tr("Other calls come without ringing"),
                icon = Icons.Default.Call,
                iconColor = AppleColors.iosGreen(skin.dark),
                checked = m.calls,
            ) { put(m.copy(calls = it)) }
            IosInsetDivider()
            SettingSwitch(
                title = tr("Let groups through"),
                subtitle = tr("Group chats notify as usual"),
                icon = Icons.Default.Groups,
                iconColor = AppleColors.iosOrange(skin.dark),
                checked = m.groups,
            ) { put(m.copy(groups = it)) }
        }
        settingsGroup(header = tr("Schedule"), key = "schedule", footer = tr("Turned off by hand, it stays off until the next time.")) {
            SettingSwitch(
                title = tr("Turn on by itself"),
                subtitle = focusWhen(m.copy(schedule = true)),
                icon = Icons.Default.Schedule,
                iconColor = AppleColors.iosIndigo(skin.dark),
                checked = m.schedule,
            ) { put(m.copy(schedule = it)) }
            if (m.schedule) {
                IosInsetDivider()
                IosSettingsRow(title = tr("From"), valueText = focusClock(m.from), onClick = { time = "from" })
                IosInsetDivider()
                IosSettingsRow(title = tr("To"), valueText = focusClock(m.to), onClick = { time = "to" })
                IosInsetDivider()
                Row(Modifier.fillMaxWidth().padding(12.dp), horizontalArrangement = Arrangement.SpaceBetween) {
                    (1..7).forEach { d ->
                        val on = d in m.days
                        val letter = java.time.DayOfWeek.of(d).getDisplayName(java.time.format.TextStyle.NARROW, java.util.Locale.getDefault())
                        Box(
                            Modifier.size(38.dp).clip(CircleShape).background(if (on) skin.accent else AppleColors.cardSecondary(skin.dark))
                                .clickable { put(m.copy(days = if (on) m.days - d else m.days + d)) },
                            contentAlignment = Alignment.Center,
                        ) { Text(letter, color = if (on) skin.onAccent else skin.text, fontWeight = FontWeight.SemiBold) }
                    }
                }
            }
        }
        if (Focus.modes(ctx).any { it.id == m.id }) settingsGroup(key = "delete") {
            Text(
                tr("Delete this focus mode"), color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodyLarge,
                modifier = Modifier.fillMaxWidth().clickable { deleting = true }.padding(horizontal = 14.dp, vertical = 13.dp),
            )
        }
    }
}
