package app.omnichat.ui

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.Campaign
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.Schedule
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.RadioButtonUnchecked
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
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
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.Broadcasts
import app.omnichat.FolderStore
import app.omnichat.Networks
import app.omnichat.QuickReplies
import app.omnichat.Repo
import app.omnichat.Room
import app.omnichat.calledName
import app.omnichat.personalise
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.launch
import java.io.File

/** A template's {first} / {name} (and their French forms) shown as words; the stored text is unchanged. */
private fun readablePlaceholders(text: String): String =
    text.replace(Regex("""\{(first|prénom|prenom)\}""", RegexOption.IGNORE_CASE), Regex.escapeReplacement(tr("[first name]")))
        .replace(Regex("""\{(name|nom)\}""", RegexOption.IGNORE_CASE), Regex.escapeReplacement(tr("[full name]")))

/** Writing one message for several chats: the folder's, or those chosen ([ids]). */
@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun BroadcastScreen(repo: Repo, folder: String, ids: List<String>, sent: () -> Unit, back: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var rooms by remember { mutableStateOf<List<Room>>(emptyList()) }
    var every by remember { mutableStateOf<List<Room>>(emptyList()) }
    var picked by remember { mutableStateOf<Set<String>>(emptySet()) }
    var text by rememberSaveable { mutableStateOf("") }
    var files by remember { mutableStateOf<List<File>>(emptyList()) }
    var adding by remember { mutableStateOf(false) }
    var confirm by remember { mutableStateOf(false) }
    var fast by remember { mutableStateOf(false) }
    var fastRisk by remember { mutableStateOf(false) }
    var scheduling by remember { mutableStateOf(false) }
    var replies by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        every = runCatching { (repo.rooms(archived = false) + repo.rooms(archived = true)).distinctBy { it.id }.filter { !it.request && it.server.isEmpty() } }.getOrDefault(emptyList())
        rooms = if (ids.isNotEmpty()) every.filter { it.id in ids } else if (folder.isEmpty()) emptyList() else FolderStore.members(context, folder, every)
        if (rooms.isEmpty()) adding = true
        // Groups are many people at once: only those ticked on purpose.
        picked = rooms.filter { it.isDm || ids.isNotEmpty() }.map { it.id }.take(Broadcasts.MAX).toSet()
    }
    val targets = rooms.filter { it.id in picked }
    val sample = targets.firstOrNull()?.calledName(context)
    val ready = targets.isNotEmpty() && (text.isNotBlank() || files.isNotEmpty())
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.GetMultipleContents()) { uris ->
        scope.launch {
            runCatching { uris.take(10 - files.size).map { copyToCache(context, it) } }.onSuccess { files = files + it }.onFailure { error = it.shown }
        }
    }
    val running by Broadcasts.running.collectAsState()
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("New group message"), backLabel = tr("Back"), onBack = back)
        LazyColumn(Modifier.weight(1f).padding(horizontal = 16.dp).imePadding()) {
            item {
                Column(Modifier.padding(top = 6.dp).fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark)).padding(14.dp)) {
                    Box(Modifier.fillMaxWidth().heightIn(min = 110.dp)) {
                        if (text.isEmpty()) Text(tr("Your message"), color = skin.textDim, style = MaterialTheme.typography.bodyLarge)
                        EndField(
                            text, { text = it }, cursorBrush = SolidColor(skin.accent), textStyle = MaterialTheme.typography.bodyLarge.copy(color = skin.text), modifier = Modifier.fillMaxWidth().heightIn(min = 110.dp),
                            keyboardOptions = androidx.compose.foundation.text.KeyboardOptions(capitalization = androidx.compose.ui.text.input.KeyboardCapitalization.Sentences),
                        )
                    }
                    // Wrapped: a scrolling row was cut at the card's edge.
                    androidx.compose.foundation.layout.FlowRow(Modifier.padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Choice("+ " + tr("First name"), false) { text += tr("{first}") }
                        Choice("+ " + tr("Full name"), false) { text += tr("{name}") }
                        if (QuickReplies.all(context).isNotEmpty()) Choice(tr("Quick reply"), false) { replies = true }
                        Choice(tr("Photo or file"), false) { pick.launch("*/*") }
                    }
                    files.forEach { f ->
                        Row(Modifier.padding(top = 8.dp).fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(AppleColors.cardSecondary(skin.dark)).padding(start = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                            Icon(Icons.Default.AttachFile, null, tint = skin.textDim, modifier = Modifier.size(18.dp))
                            Text(f.name, color = skin.text, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f).padding(start = 8.dp))
                            IconButton(onClick = { files = files - f }) { Icon(Icons.Outlined.Close, tr("Remove"), tint = skin.textDim, modifier = Modifier.size(18.dp)) }
                        }
                    }
                }
                if (sample != null && text.contains('{')) Text(
                    tr("For %1\$s: %2\$s", sample, personalise(text, sample)), color = skin.textDim, style = MaterialTheme.typography.bodySmall, maxLines = 4, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                )
                error?.let { Text(it, color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(horizontal = 14.dp, vertical = 6.dp)) }
                Row(Modifier.padding(top = 14.dp, bottom = 6.dp, start = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(if (targets.isEmpty()) tr("No recipient chosen") else tr("Recipients: %1\$s of %2\$s", targets.size, rooms.size), color = skin.textDim, style = MaterialTheme.typography.labelMedium, modifier = Modifier.weight(1f))
                    val all = rooms.isNotEmpty() && targets.size == rooms.size
                    TextButton(onClick = { picked = if (all) emptySet() else rooms.map { it.id }.take(Broadcasts.MAX).toSet() }) { Text(if (all) tr("None") else tr("All"), color = skin.accent) }
                    IconButton(onClick = { adding = true }) { Icon(Icons.Default.Add, tr("Add"), tint = skin.accent) }
                }
            }
            items(rooms, key = { it.id }) { r ->
                val on = r.id in picked
                val first = r.id == rooms.first().id
                val last = r.id == rooms.last().id
                Row(
                    Modifier.fillMaxWidth().clip(RoundedCornerShape(if (first) 16.dp else 0.dp, if (first) 16.dp else 0.dp, if (last) 16.dp else 0.dp, if (last) 16.dp else 0.dp)).background(AppleColors.card(skin.dark)).clickable {
                        picked = if (on) picked - r.id else if (picked.size < Broadcasts.MAX) picked + r.id else picked.also { error = tr("%1\$s chats at most.", Broadcasts.MAX) }
                    }.padding(horizontal = 12.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(if (on) Icons.Default.CheckCircle else Icons.Outlined.RadioButtonUnchecked, null, tint = if (on) skin.accent else skin.textDim.copy(alpha = 0.5f), modifier = Modifier.size(22.dp))
                    Spacer(Modifier.size(10.dp))
                    Avatar(repo, r.calledName(context), r.avatar, r.network, 36.dp)
                    Column(Modifier.padding(start = 10.dp)) {
                        Text(r.calledName(context), color = skin.text, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        if (!r.isDm) Text(tr("Group: everyone in it sees the message"), color = AppleColors.iosOrange(skin.dark), style = MaterialTheme.typography.bodySmall)
                    }
                }
            }
            item {
                // Sending without the pauses: faster, at the account's risk (the warning says which).
                Row(
                    Modifier.padding(top = 14.dp).fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark)).padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(tr("Send without waiting"), color = skin.text, style = MaterialTheme.typography.bodyLarge)
                    IconButton(onClick = { fastRisk = true }) { Icon(Icons.Default.Warning, tr("May get the account banned"), tint = AppleColors.iosOrange(skin.dark)) }
                    Spacer(Modifier.weight(1f))
                    IosSwitch(checked = fast, onCheckedChange = { fast = it })
                }
            }
            item {
                Text(
                    tr("Everyone receives it in their own chat, as if you had written to them; nobody sees the others. Mosaik leaves a few seconds between two messages. Write only to people who expect it: a network may restrict an account that writes to strangers."),
                    color = skin.textDim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(14.dp),
                )
            }
        }
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp).navigationBarsPadding(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            AccentOutlinedButton(onClick = { Upsell.gate(Upsell.Perk.SCHEDULED) { scheduling = true } }, enabled = ready, modifier = Modifier.height(50.dp)) { Icon(Icons.Default.Schedule, tr("Schedule"), tint = if (ready) skin.accent else skin.textDim) }
            Button(
                onClick = { confirm = true }, enabled = ready && running == null, modifier = Modifier.weight(1f).height(50.dp),
                colors = ButtonDefaults.buttonColors(containerColor = skin.accent, contentColor = skin.onAccent),
            ) { Text(if (running != null) tr("Another one is being sent") else if (targets.size == 1) tr("Send to 1 chat") else tr("Send to %1\$s chats", targets.size), fontWeight = FontWeight.SemiBold) }
        }
    }
    if (adding) ChatPicker(repo, tr("Recipients"), every, picked, done = { got ->
        rooms = (rooms + every.filter { it.id in got }).distinctBy { it.id }
        picked = got.take(Broadcasts.MAX).toSet()
        adding = false
    }) { adding = false }
    if (replies) QuickReplyPicker({ text = if (text.isBlank()) it else text.trimEnd() + "\n" + it; replies = false }) { replies = false }
    if (confirm) {
        val mins = (targets.size * (if (targets.size > 20) 16 else 9) / 60).coerceAtLeast(1)
        ConfirmSheet(
            title = if (targets.size == 1) tr("Send to 1 chat") else tr("Send to %1\$s chats", targets.size),
            message = targets.groupBy { it.network }.entries.joinToString(" · ") { (n, l) -> "${Networks.name(n)} ${l.size}" } + "\n\n" +
                if (fast) tr("Sent without waiting: this may get the account banned.")
                else tr("It takes about %1\$s min. You can leave this screen and stop at any time; a message already sent stays sent.", mins),
            confirm = tr("Send"),
            destructive = false,
            onConfirm = {
                scope.launch {
                    runCatching { Broadcasts.start(context, repo, folder, text.trim(), files.map { it.absolutePath }, targets, fast) }.onSuccess { sent() }.onFailure { error = it.shown }
                }
            },
            onDismiss = { confirm = false },
        )
    }
    if (fastRisk) MosaikSheet(title = tr("May get the account banned"), onDismiss = { fastRisk = false }) { sheet ->
        Row(Modifier.padding(start = 22.dp, end = 22.dp, top = 10.dp), verticalAlignment = Alignment.Top) {
            Icon(Icons.Default.Warning, null, tint = AppleColors.iosOrange(skin.dark), modifier = Modifier.size(22.dp))
            Text(
                tr("Without the pauses, the messages leave one right after the other. A network may take that for spam and restrict or ban the account that sends them."),
                style = MaterialTheme.typography.bodyMedium, color = skin.textDim, modifier = Modifier.padding(start = 10.dp),
            )
        }
        SheetButton(tr("OK"), onClick = { sheet.close() })
    }
    if (scheduling) SchedulePicker(close = { scheduling = false }) { at ->
        scheduling = false
        scope.launch {
            // The scheduled messages' ids, so that the banner's Undo can cancel them.
            val ids = mutableListOf<Long>()
            runCatching {
                val kept = Broadcasts.keep(context, System.currentTimeMillis(), files.map { it.absolutePath })
                var t = at
                targets.forEachIndexed { i, r ->
                    // One after the other with a person's pause, never the same twice, like a message sent now.
                    if (i > 0) t += Broadcasts.gap(targets.size).random()
                    kept.forEach { ids += repo.scheduleMessage(r.id, "", t, it) }
                    if (text.isNotBlank()) ids += repo.scheduleMessage(r.id, personalise(text.trim(), r.calledName(context)), t)
                }
            }.onSuccess {
                Banner.done(
                    tr("%1\$s messages scheduled", targets.size),
                    undo = { app.omnichat.OmniApp.instance.scope.launch { ids.forEach { runCatching { repo.cancelScheduled(it) } } } },
                )
                back()
            }.onFailure { error = it.shown }
        }
    }
}

/** What was sent to several chats, who got it and who answered. */
@Composable
fun BroadcastsScreen(repo: Repo, openRoom: (String) -> Unit, compose: () -> Unit, back: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    LaunchedEffect(Unit) { Broadcasts.load(context) }
    val list by Broadcasts.list.collectAsState()
    val running by Broadcasts.running.collectAsState()
    var opened by rememberSaveable { mutableStateOf<Long?>(null) }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        // A new one starts from here too (it used to only say to go through a folder: a dead end).
        IosNavHeader(title = tr("Group messages"), backLabel = tr("Back"), onBack = back, trailing = {
            IconButton(onClick = { Upsell.gate(Upsell.Perk.BROADCAST) { compose() } }) { Icon(Icons.Default.Add, tr("New group message"), tint = skin.accent) }
        })
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            if (list.isEmpty()) item {
                EmptyState(
                    icon = Icons.Default.Campaign,
                    text = tr("Write the same message to several people: each receives it in their own chat."),
                    modifier = Modifier.padding(top = 32.dp),
                    action = tr("New group message"),
                    onAction = { Upsell.gate(Upsell.Perk.BROADCAST) { compose() } },
                )
            }
            items(list, key = { it.id }) { m ->
                val open = opened == m.id
                var answered by remember(m.id) { mutableStateOf<Set<String>>(emptySet()) }
                LaunchedEffect(m.id, open, m.sent) { answered = Broadcasts.answered(repo, m) }
                Column(Modifier.animateItem().padding(top = 10.dp).fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark))) {
                    Column(Modifier.fillMaxWidth().clickable { opened = if (open) null else m.id }.padding(14.dp)) {
                        Row {
                            Text(m.folder.ifEmpty { tr("Chosen chats") }, color = skin.text, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(formatTime(m.id), color = skin.textDim, style = MaterialTheme.typography.bodySmall)
                        }
                        val body = readablePlaceholders(m.text)
                        Row(Modifier.padding(vertical = 6.dp), verticalAlignment = Alignment.Top) {
                            // Files only: a paper clip in front of their names.
                            if (body.isEmpty()) Icon(Icons.Default.AttachFile, null, tint = skin.textDim, modifier = Modifier.padding(top = 2.dp, end = 4.dp).size(16.dp))
                            Text(body.ifEmpty { m.files.joinToString { File(it).name } }, color = skin.textDim, style = MaterialTheme.typography.bodyMedium, maxLines = if (open) 20 else 2, overflow = TextOverflow.Ellipsis)
                        }
                        if (!m.done) LinearProgressIndicator(
                            progress = { (m.sent + m.failed).toFloat() / m.targets.size.coerceAtLeast(1) }, color = skin.accent, trackColor = skin.surfaceHigh, drawStopIndicator = {},
                            modifier = Modifier.padding(bottom = 6.dp).fillMaxWidth().height(4.dp).clip(RoundedCornerShape(2.dp)),
                        )
                        Text(
                            listOfNotNull(
                                tr("%1\$s of %2\$s sent", m.sent, m.targets.size),
                                tr("%1\$s answered", answered.size).takeIf { answered.isNotEmpty() },
                                tr("%1\$s failed", m.failed).takeIf { m.failed > 0 },
                            ).joinToString(" · "),
                            color = if (m.failed > 0) AppleColors.iosOrange(skin.dark) else skin.textDim, style = MaterialTheme.typography.bodySmall,
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
                            @Composable
                            fun Act(label: String, red: Boolean = false, go: () -> Unit) = Text(label, color = if (red) AppleColors.iosRed(skin.dark) else skin.accent, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 10.dp).clip(RoundedCornerShape(6.dp)).clickable(onClick = go).padding(2.dp))
                            if (running == m.id) Act(tr("Stop"), red = true) { Broadcasts.stop(context, m.id) }
                            else {
                                if (!m.done && running == null) Act(tr("Continue")) { Broadcasts.resume(context, repo, m.id) }
                                if (m.failed > 0 && running == null) Act(tr("Retry the failed ones")) { Broadcasts.retry(context, repo, m.id) }
                                if (open) Act(tr("Delete"), red = true) { Broadcasts.remove(context, m.id) }
                            }
                        }
                    }
                    if (open) m.targets.forEach { t ->
                        IosInsetDivider(startIndent = 50.dp)
                        Row(Modifier.fillMaxWidth().clickable { openRoom(t.roomId) }.padding(horizontal = 14.dp, vertical = 9.dp), verticalAlignment = Alignment.CenterVertically) {
                            when (t.state) {
                                Broadcasts.State.SENT -> Icon(Icons.Default.CheckCircle, tr("Sent"), tint = AppleColors.iosGreen(skin.dark), modifier = Modifier.size(20.dp))
                                Broadcasts.State.FAILED -> Icon(Icons.Default.Error, tr("Failed to send"), tint = AppleColors.iosRed(skin.dark), modifier = Modifier.size(20.dp))
                                Broadcasts.State.SENDING -> CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = skin.accent)
                                Broadcasts.State.WAITING -> Icon(Icons.Outlined.RadioButtonUnchecked, null, tint = skin.textDim.copy(alpha = 0.5f), modifier = Modifier.size(20.dp))
                            }
                            Column(Modifier.weight(1f).padding(start = 14.dp)) {
                                Text(t.name, color = skin.text, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                if (t.error.isNotEmpty()) Text(t.error, color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodySmall)
                            }
                            if (t.roomId in answered) Text(tr("Answered"), color = AppleColors.iosGreen(skin.dark), style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold)
                            Spacer(Modifier.size(8.dp))
                            NetworkIcon(t.network, 18.dp)
                        }
                    }
                }
            }
            item { Spacer(Modifier.height(24.dp)) }
        }
    }
}

// ---- Quick replies ----

/** The texts kept to answer quickly. */
@Composable
fun QuickRepliesScreen(back: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val ver by QuickReplies.version.collectAsState()
    val list = remember(ver) { QuickReplies.all(context) }
    var editing by remember { mutableStateOf<QuickReplies.Reply?>(null) }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Quick replies"), backLabel = tr("Work"), onBack = back)
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            item {
                Text(
                    tr("In any chat, type / and the start of a shortcut: its text takes its place, with the person's name where you put {first} or {name}."),
                    color = skin.textDim, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(horizontal = 4.dp, vertical = 10.dp),
                )
            }
            item {
                IosGroupedCard {
                    list.forEach { r ->
                        IosSettingsRow(title = "/" + r.shortcut, subtitle = r.text, subtitleMaxLines = 2, onClick = { editing = r })
                        IosInsetDivider(startIndent = 14.dp)
                    }
                    IosSettingsRow(title = tr("New quick reply"), icon = Icons.Default.Add, iconColor = skin.accent, showChevron = false, onClick = { editing = QuickReplies.Reply("", "") })
                }
            }
        }
    }
    editing?.let { QuickReplyEditor(it) { editing = null } }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun QuickReplyEditor(was: QuickReplies.Reply, close: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var shortcut by remember { mutableStateOf(was.shortcut) }
    var text by remember { mutableStateOf(was.text) }
    var taken by remember { mutableStateOf(false) }
    ModalBottomSheet(onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), containerColor = AppleColors.groupedBg(skin.dark)) {
        Column(Modifier.fillMaxWidth().imePadding().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).navigationBarsPadding()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(if (was.shortcut.isEmpty()) tr("New quick reply") else "/" + was.shortcut, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.weight(1f))
                val ok = shortcut.isNotBlank() && text.isNotBlank()
                TextButton(enabled = ok, onClick = { if (QuickReplies.save(context, was.shortcut, QuickReplies.Reply(shortcut.trim(), text.trim()))) close() else taken = true }) {
                    Text(tr("Done"), color = if (ok) skin.accent else skin.textDim, fontWeight = FontWeight.SemiBold)
                }
            }
            @Composable
            fun Field(value: String, hint: String, single: Boolean, set: (String) -> Unit) = Box(
                Modifier.padding(top = 10.dp).fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(AppleColors.card(skin.dark)).padding(14.dp).heightIn(min = if (single) 0.dp else 120.dp),
            ) {
                if (value.isEmpty()) Text(hint, color = skin.textDim, style = MaterialTheme.typography.bodyLarge)
                if (single) BasicTextField(value, set, singleLine = true, cursorBrush = SolidColor(skin.accent), textStyle = MaterialTheme.typography.bodyLarge.copy(color = skin.text), modifier = Modifier.fillMaxWidth())
                else EndField(value, set, cursorBrush = SolidColor(skin.accent), textStyle = MaterialTheme.typography.bodyLarge.copy(color = skin.text), modifier = Modifier.fillMaxWidth().heightIn(min = 92.dp))
            }
            Field(shortcut, tr("Shortcut (without /)"), true) { shortcut = it.filterNot { c -> c.isWhitespace() || c == '/' }.take(24); taken = false }
            if (taken) Text(tr("Another quick reply has this shortcut."), color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(start = 14.dp, top = 4.dp))
            Field(text, tr("The text to write"), false) { text = it }
            Row(Modifier.padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Choice("+ " + tr("First name"), false) { text += tr("{first}") }
                Choice("+ " + tr("Full name"), false) { text += tr("{name}") }
            }
            if (was.shortcut.isNotEmpty()) TextButton(onClick = { QuickReplies.remove(context, was.shortcut); close() }, modifier = Modifier.padding(top = 8.dp)) { Text(tr("Delete"), color = AppleColors.iosRed(skin.dark)) }
            Spacer(Modifier.height(24.dp))
        }
    }
}

/** Choosing a quick reply; gives its text as it is (names not filled). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QuickReplyPicker(choose: (String) -> Unit, close: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val ver by QuickReplies.version.collectAsState()
    val list = remember(ver) { QuickReplies.all(context) }
    var creating by remember { mutableStateOf(false) }
    ModalBottomSheet(onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true), containerColor = AppleColors.groupedBg(skin.dark)) {
        Column(Modifier.fillMaxWidth().heightIn(max = 560.dp).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).navigationBarsPadding()) {
            Text(tr("Quick replies"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.padding(bottom = 10.dp))
            IosGroupedCard {
                list.forEach { r ->
                    IosSettingsRow(title = "/" + r.shortcut, subtitle = r.text, subtitleMaxLines = 3, showChevron = false, onClick = { choose(r.text) })
                    IosInsetDivider(startIndent = 14.dp)
                }
                IosSettingsRow(title = tr("New quick reply"), icon = Icons.Default.Add, iconColor = skin.accent, showChevron = false, onClick = { creating = true })
            }
            Spacer(Modifier.height(20.dp))
        }
    }
    if (creating) QuickReplyEditor(QuickReplies.Reply("", "")) { creating = false }
}

/** A text field whose cursor goes after what a button adds to its text. */
@Composable
internal fun EndField(
    text: String, set: (String) -> Unit, cursorBrush: androidx.compose.ui.graphics.Brush, textStyle: androidx.compose.ui.text.TextStyle, modifier: Modifier,
    keyboardOptions: androidx.compose.foundation.text.KeyboardOptions = androidx.compose.foundation.text.KeyboardOptions(capitalization = androidx.compose.ui.text.input.KeyboardCapitalization.Sentences),
) {
    var v by remember { mutableStateOf(androidx.compose.ui.text.input.TextFieldValue(text, androidx.compose.ui.text.TextRange(text.length))) }
    if (v.text != text) v = androidx.compose.ui.text.input.TextFieldValue(text, androidx.compose.ui.text.TextRange(text.length))
    BasicTextField(v, { v = it; if (it.text != text) set(it.text) }, cursorBrush = cursorBrush, textStyle = textStyle, modifier = modifier, keyboardOptions = keyboardOptions)
}
