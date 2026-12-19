package app.omnichat.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.outlined.CheckBoxOutlineBlank
import androidx.compose.material.icons.outlined.RadioButtonUnchecked
import androidx.compose.material.icons.filled.CheckBox
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.Message
import app.omnichat.NewPollSpec
import app.omnichat.OmniApp
import app.omnichat.PollAnswer
import app.omnichat.PollLimits
import app.omnichat.PollState
import app.omnichat.PollVoter
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.text.DateFormat
import java.util.Date

/** The poll a message carries as it was received, drawn while its state loads. */
private fun firstLook(msg: Message): PollState? {
    val start = msg.content.optJSONObject("org.matrix.msc3381.poll.start") ?: return null
    fun text(o: JSONObject?): String = o?.optString("org.matrix.msc1767.text").orEmpty().ifEmpty {
        o?.optJSONArray("org.matrix.msc1767.message")?.optJSONObject(0)?.optString("body").orEmpty()
    }.ifEmpty { o?.optString("body").orEmpty() }
    val answers = start.optJSONArray("answers")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) } }.orEmpty()
    return PollState(
        text(start.optJSONObject("question")),
        answers.map { PollAnswer(it.optString("id"), text(it), "", "", 0, false, null, emptyList()) },
        start.optInt("max_selections", 1) > 1, start.optBoolean("closed"), false, 0, emptyList(), false, 0L, "", msg.mine,
        app.omnichat.PollCan(false, false, false, false, false),
    )
}

/**
 * A poll in a chat, the same in every style: the question, each answer with its votes and
 * who voted when that is known, the user's choice. A tap votes (shown at once, put back if the
 * network refuses), a tap on the chosen answer takes the vote back where the network allows,
 * a long press or "See votes" lists who voted. Whoever made it can close it where the network
 * allows; a poll with an end shows it.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun PollMessage(repo: Repo, roomId: String, msg: Message, textColor: Color = Color.Unspecified, dimColor: Color = Color.Unspecified) {
    val scope = rememberCoroutineScope()
    val haptics = rememberHaptics()
    var state by remember(msg.id) { mutableStateOf(firstLook(msg)) }
    // A vote on its way: the network's copies wait until it is answered.
    var sending by remember(msg.id) { mutableIntStateOf(0) }
    var votersOf by remember(msg.id) { mutableStateOf<String?>(null) }
    var closing by remember(msg.id) { mutableStateOf(false) }
    LaunchedEffect(msg.id) {
        repo.pollState(msg.id)?.let { state = it }
        repo.refreshPoll(roomId, msg.id)
        // A vote (anyone's), new results, the poll closed: drawn again.
        OmniApp.instance.changes
            .filter { it.roomId == roomId && (it.kind == "event" || (it.kind == "event_update" && it.eventId == msg.id)) }
            .collect { if (sending == 0) repo.pollState(msg.id)?.let { state = it } }
    }
    val poll = state ?: return
    fun vote(answer: String) {
        val next = poll.tap(answer) ?: return
        haptics.tick()
        val before = poll
        state = poll.withMine(next)
        sending++
        scope.launch {
            runCatching { repo.votePoll(roomId, msg.id, next) }.onFailure { e ->
                state = before
                e.shown?.let { Banner.error(it) }
            }
            sending--
            repo.pollState(msg.id)?.let { state = it }
        }
    }
    val dim = if (dimColor == Color.Unspecified) MaterialTheme.colorScheme.onSurfaceVariant else dimColor
    Column(Modifier.widthIn(min = 230.dp, max = 300.dp).padding(vertical = 2.dp)) {
        Text(poll.question, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = textColor)
        val hint = when {
            poll.closed -> tr("Poll closed")
            poll.quiz -> tr("Quiz")
            poll.multiple -> tr("Select one or more")
            else -> tr("Select one")
        }
        Text(
            hint + if (poll.expires > 0 && !poll.closed) " · " + tr("Ends %1\$s", endLabel(poll.expires)) else "",
            style = MaterialTheme.typography.labelSmall, color = dim,
        )
        val most = poll.answers.maxOfOrNull { it.count }?.coerceAtLeast(1) ?: 1
        val total = poll.answers.sumOf { it.count }.coerceAtLeast(1)
        poll.answers.forEach { a ->
            val tappable = poll.tap(a.id) != null
            val canSeeVotes = poll.can.voters && a.count > 0
            Column(
                Modifier.fillMaxWidth().padding(top = 6.dp).clip(RoundedCornerShape(8.dp))
                    .combinedClickable(
                        enabled = tappable || canSeeVotes,
                        role = Role.Button,
                        onClickLabel = if (!tappable && canSeeVotes) tr("See votes") else null,
                        onClick = { if (tappable) vote(a.id) else if (canSeeVotes) votersOf = a.id },
                        onLongClickLabel = if (tappable && canSeeVotes) tr("See votes") else null,
                        onLongClick = if (tappable && canSeeVotes) ({ votersOf = a.id }) else null,
                    )
                    .semantics { selected = a.mine }
                    .heightIn(min = 48.dp).padding(4.dp),
                verticalArrangement = Arrangement.Center,
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    val mark = when {
                        a.mine && poll.multiple -> Icons.Filled.CheckBox
                        a.mine -> Icons.Filled.CheckCircle
                        poll.multiple -> Icons.Outlined.CheckBoxOutlineBlank
                        else -> Icons.Outlined.RadioButtonUnchecked
                    }
                    Icon(
                        if (a.correct == false && a.mine) Icons.Filled.Close else mark, contentDescription = null,
                        tint = when {
                            a.correct == true -> Color(0xFF2E7D32)
                            a.correct == false && a.mine -> MaterialTheme.colorScheme.error
                            a.mine -> MaterialTheme.colorScheme.primary
                            else -> dim
                        },
                        modifier = Modifier.size(18.dp),
                    )
                    Spacer(Modifier.width(6.dp))
                    if (a.emojiUrl.isNotEmpty()) {
                        MediaImage(repo, a.emojiUrl, 64, Modifier.size(18.dp))
                        Spacer(Modifier.width(4.dp))
                    } else if (a.emoji.isNotEmpty()) Text(a.emoji + " ", color = textColor)
                    Text(a.text, modifier = Modifier.weight(1f), color = textColor, maxLines = 3, overflow = TextOverflow.Ellipsis)
                    Text("${a.count}", style = MaterialTheme.typography.labelMedium, color = dim)
                }
                LinearProgressIndicator(
                    progress = { if (poll.multiple) a.count.toFloat() / most else a.count.toFloat() / total },
                    modifier = Modifier.fillMaxWidth().padding(top = 3.dp).heightIn(min = 4.dp).clip(RoundedCornerShape(2.dp)),
                    color = if (a.correct == true) Color(0xFF2E7D32) else MaterialTheme.colorScheme.primary,
                )
                if (poll.votersKnown && a.voters.isNotEmpty()) {
                    Text(
                        voterNames(a.voters, 3), style = MaterialTheme.typography.labelSmall, color = dim,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 2.dp),
                    )
                }
            }
        }
        Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(
                if (poll.total == 1) tr("1 vote") else tr("%1\$s votes", poll.total),
                style = MaterialTheme.typography.labelSmall, color = dim, modifier = Modifier.weight(1f),
            )
            if (poll.can.voters && poll.total > 0) TextButton(onClick = { votersOf = "" }) { Text(tr("See votes")) }
            if (poll.can.close) TextButton(onClick = { closing = true }) { Text(tr("Close poll")) }
        }
    }
    votersOf?.let { only -> PollVotersDialog(repo, roomId, msg.id, poll, only) { votersOf = null } }
    if (closing) ConfirmSheet(
        title = tr("Close this poll?"),
        message = tr("No one will be able to vote any more."),
        confirm = tr("Close poll"),
        onConfirm = {
            scope.launch {
                runCatching { repo.closePoll(roomId, msg.id) }.onFailure { e -> e.shown?.let { Banner.error(it) } }
                repo.pollState(msg.id)?.let { state = it }
            }
        },
        onDismiss = { closing = false },
    )
}

private fun endLabel(ts: Long): String {
    val soon = ts - System.currentTimeMillis() < 24 * 3600_000L
    return if (soon) clockTime(ts) else DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(ts))
}

@Composable
private fun voterNames(list: List<PollVoter>, max: Int): String {
    val members = LocalParticipants.current
    val names = list.take(max).joinToString(", ") { participantLabel(it.id, members[it.id], it.name, it.me) }
    return if (list.size <= max) names else names + " " + tr("+%1\$s", list.size - max)
}

/** Who voted for each answer ([only]: one answer; "" for all). Discord and Telegram are asked. */
@Composable
private fun PollVotersDialog(repo: Repo, roomId: String, pollId: String, poll: PollState, only: String, close: () -> Unit) {
    val answers = poll.answers.filter { only.isEmpty() || it.id == only }
    val fetched = remember(pollId, only) { mutableStateMapOf<String, List<PollVoter>>() }
    val failed = remember(pollId, only) { mutableStateMapOf<String, Boolean>() }
    LaunchedEffect(pollId, only) {
        for (a in answers) {
            if (a.count == 0) continue
            runCatching { repo.pollVoters(roomId, pollId, a.id) }
                .onSuccess { fetched[a.id] = it }.onFailure { failed[a.id] = true }
        }
    }
    val skin = LocalSkin.current
    MosaikSheet(title = poll.question, onDismiss = close) {
        SheetCard {
            LazyColumn(
                Modifier.heightIn(max = 520.dp),
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
            ) {
                answers.forEach { a ->
                    val voters = fetched[a.id]?.ifEmpty { a.voters } ?: a.voters
                    item {
                        Text(
                            (if (a.emoji.isNotEmpty()) a.emoji + " " else "") + a.text + " · " + if (a.count == 1) tr("1 vote") else tr("%1\$s votes", a.count),
                            style = MaterialTheme.typography.titleSmall, color = skin.text,
                            modifier = Modifier.padding(vertical = 6.dp).semantics { heading() },
                        )
                        when {
                            a.count == 0 -> Text(tr("No votes"), style = MaterialTheme.typography.bodySmall, color = skin.textDim)
                            voters.isEmpty() && failed[a.id] == true -> Text(tr("It didn't work"), color = skin.textDim)
                            voters.isEmpty() && a.id !in fetched -> Text(tr("Loading…"), color = skin.textDim)
                            voters.isEmpty() -> Text(tr("Who voted isn't shown for this poll."), style = MaterialTheme.typography.bodySmall, color = skin.textDim)
                            else -> Unit
                        }
                    }
                    if (a.count > 0) items(voters) { v ->
                        ParticipantRow(repo, v.id, v.name, v.me, close)
                    }
                }
            }
        }
    }
}

/**
 * Makes a poll, offering only what the chat's network allows ([limits]): several answers,
 * a quiz and its right answer, public votes, an end, an emoji per answer, the lengths.
 */
@Composable
fun PollDialog(limits: PollLimits, close: () -> Unit, send: (NewPollSpec) -> Unit) {
    var question by remember { mutableStateOf("") }
    val options = remember { mutableStateListOf("", "") }
    val emojis = remember { mutableStateListOf("", "") }
    var multiple by remember { mutableStateOf(limits.multipleOnly) }
    var quiz by remember { mutableStateOf(false) }
    var right by remember { mutableIntStateOf(-1) }
    var public by remember { mutableStateOf(false) }
    var hours by remember { mutableIntStateOf(if (24 in limits.durations) 24 else limits.durations.firstOrNull() ?: 0) }
    fun cut(s: String, max: Int): String = if (limits.length(s) <= max) s else {
        var out = s
        while (limits.length(out) > max) out = out.dropLast(1)
        out
    }
    val answers = options.map { it.trim() }.filter { it.isNotEmpty() }
    val spec = NewPollSpec(
        question, answers, multiple = multiple && !quiz,
        quiz = if (quiz) options.withIndex().filter { it.value.isNotBlank() }.indexOfFirst { it.index == right } else -1,
        public = public, hours = hours,
        emojis = if (limits.emoji) options.indices.filter { options[it].isNotBlank() }.map { emojis.getOrElse(it) { "" }.trim() } else emptyList(),
    )
    val problem = spec.problem(limits)
    val haptics = rememberHaptics()
    MosaikSheet(title = tr("New poll"), onDismiss = close) { sheet ->
        SheetCard {
            Column(Modifier.heightIn(max = 520.dp).verticalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 10.dp)) {
                OutlinedTextField(
                    value = question, onValueChange = { question = cut(it, limits.maxQuestion) },
                    label = { Text(tr("Question")) }, modifier = Modifier.fillMaxWidth(),
                    supportingText = { Text("${limits.length(question)}/${limits.maxQuestion}") },
                )
                options.forEachIndexed { i, o ->
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 4.dp)) {
                        if (quiz) RadioButton(selected = right == i, onClick = { right = i }, enabled = o.isNotBlank())
                        if (limits.emoji) {
                            OutlinedTextField(
                                value = emojis.getOrElse(i) { "" }, singleLine = true, placeholder = { Text("🙂") },
                                onValueChange = { v -> while (emojis.size <= i) emojis.add(""); emojis[i] = v.take(32) },
                                modifier = Modifier.width(64.dp),
                            )
                            Spacer(Modifier.width(6.dp))
                        }
                        OutlinedTextField(
                            value = o, label = { Text(tr("Option %1\$s", i + 1)) }, singleLine = true, modifier = Modifier.weight(1f),
                            onValueChange = {
                                options[i] = cut(it, limits.maxOption)
                                if (i == options.lastIndex && it.isNotBlank() && options.size < limits.maxOptions) { options.add(""); emojis.add("") }
                            },
                        )
                    }
                }
                if (limits.multiple && !limits.multipleOnly && !quiz) Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 8.dp)) {
                    Text(tr("Allow multiple answers"), modifier = Modifier.weight(1f))
                    Switch(checked = multiple, onCheckedChange = { multiple = it })
                }
                if (limits.multipleOnly) Text(tr("Several answers can be chosen."), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 8.dp))
                if (limits.quiz) Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 8.dp)) {
                    Text(tr("Quiz (one right answer)"), modifier = Modifier.weight(1f))
                    Switch(checked = quiz, onCheckedChange = { quiz = it; if (it) multiple = false })
                }
                if (quiz) Text(tr("Pick the right answer with the button next to it."), style = MaterialTheme.typography.bodySmall)
                if (limits.publicChoice) Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 8.dp)) {
                    Text(tr("Show who voted"), modifier = Modifier.weight(1f))
                    Switch(checked = public, onCheckedChange = { public = it })
                }
                if (limits.durations.isNotEmpty()) {
                    Text(tr("Lasts"), style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(top = 8.dp))
                    limits.durations.chunked(4).forEach { row ->
                        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            row.forEach { h ->
                                FilterChip(selected = hours == h, onClick = { haptics.tick(); hours = h }, label = { Text(durationLabel(h)) })
                            }
                        }
                    }
                }
                if (problem != null && (question.isNotBlank() || answers.isNotEmpty())) {
                    Text(tr(problem), color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 8.dp))
                }
            }
        }
        SheetButton(
            tr("Send"), enabled = problem == null && (!quiz || spec.quiz >= 0),
            onClick = { haptics.confirm(); sheet.close { send(spec) } },
        )
    }
}

private fun durationLabel(h: Int): String = when {
    h % 168 == 0 -> if (h == 168) tr("1 week") else tr("%1\$s weeks", h / 168)
    h % 24 == 0 -> if (h == 24) tr("1 day") else tr("%1\$s days", h / 24)
    h == 1 -> tr("1 hour")
    else -> tr("%1\$s hours", h)
}
