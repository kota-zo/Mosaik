package app.omnichat.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Checkbox
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.omnichat.Repo
import app.omnichat.Room
import app.omnichat.tr

/** What a new WhatsApp event holds (times in ms; 0 for none). */
data class NewEvent(val name: String, val description: String, val startMs: Long, val endMs: Long, val place: String, val call: Boolean)

/** A new WhatsApp event, as WhatsApp's own "Event" sheet asks for it: a name, when it starts
 *  (and ends), where, what it is about, or a call at that time. */
@Composable
fun EventDialog(close: () -> Unit, send: (NewEvent) -> Unit) {
    val ctx = LocalContext.current
    var name by remember { mutableStateOf("") }
    var description by remember { mutableStateOf("") }
    var place by remember { mutableStateOf("") }
    var call by remember { mutableStateOf(false) }
    // An hour from now, on the hour, as WhatsApp proposes.
    var start by remember {
        val c = java.util.Calendar.getInstance()
        c.add(java.util.Calendar.HOUR_OF_DAY, 1)
        c.set(java.util.Calendar.MINUTE, 0); c.set(java.util.Calendar.SECOND, 0); c.set(java.util.Calendar.MILLISECOND, 0)
        mutableLongStateOf(c.timeInMillis)
    }
    var end by remember { mutableLongStateOf(0L) }
    val fmt = remember { java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.MEDIUM, java.text.DateFormat.SHORT) }
    // A date, then a time, with Android's own pickers.
    fun pick(at: Long, done: (Long) -> Unit) {
        val c = java.util.Calendar.getInstance().apply { timeInMillis = if (at > 0) at else start }
        android.app.DatePickerDialog(ctx, { _, y, m, d ->
            android.app.TimePickerDialog(ctx, { _, h, min ->
                c.set(y, m, d, h, min, 0)
                done(c.timeInMillis)
            }, c.get(java.util.Calendar.HOUR_OF_DAY), c.get(java.util.Calendar.MINUTE), android.text.format.DateFormat.is24HourFormat(ctx)).show()
        }, c.get(java.util.Calendar.YEAR), c.get(java.util.Calendar.MONTH), c.get(java.util.Calendar.DAY_OF_MONTH)).show()
    }
    MosaikSheet(title = tr("New event"), onDismiss = close) { sheet ->
        SheetCard {
            Column(Modifier.heightIn(max = 520.dp).verticalScroll(rememberScrollState()).padding(horizontal = 12.dp, vertical = 10.dp)) {
                OutlinedTextField(name, { name = it.take(100) }, label = { Text(tr("Event name")) }, singleLine = true, modifier = Modifier.fillMaxWidth())
                Spacer(Modifier.padding(top = 6.dp))
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().clickable { pick(start) { start = it; if (end in 1..it) end = 0 } }.padding(vertical = 8.dp)) {
                    Text(tr("Starts"), modifier = Modifier.weight(1f))
                    Text(fmt.format(java.util.Date(start)), color = MaterialTheme.colorScheme.primary)
                }
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().clickable { pick(if (end > 0) end else start + 3_600_000L) { if (it > start) end = it } }.padding(vertical = 8.dp)) {
                    Text(tr("Ends"), modifier = Modifier.weight(1f))
                    Text(if (end > 0) fmt.format(java.util.Date(end)) else tr("Add an end time"), color = MaterialTheme.colorScheme.primary)
                }
                OutlinedTextField(place, { place = it.take(200) }, label = { Text(tr("Place")) }, singleLine = true, modifier = Modifier.fillMaxWidth())
                OutlinedTextField(description, { description = it.take(2048) }, label = { Text(tr("Description")) }, modifier = Modifier.fillMaxWidth().padding(top = 4.dp))
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.fillMaxWidth().clickable { call = !call }) {
                    Checkbox(call, { call = it })
                    Text(tr("WhatsApp call at that time"))
                }
            }
        }
        SheetButton(tr("Send"), enabled = name.isNotBlank(), onClick = {
            sheet.close { send(NewEvent(name.trim(), description.trim(), start, end, place.trim(), call)) }
        })
    }
}

/** Picks one of the user's WhatsApp groups (of the same account) to send an invite card to. */
@Composable
fun GroupInviteDialog(repo: Repo, loginId: String, close: () -> Unit, send: (Room) -> Unit) {
    var groups by remember { mutableStateOf<List<Room>?>(null) }
    LaunchedEffect(loginId) {
        groups = runCatching { repo.rooms("whatsapp") }.getOrDefault(emptyList())
            .filter { !it.isDm && it.name.isNotBlank() && (loginId.isEmpty() || it.loginId == loginId) }
    }
    MosaikSheet(title = tr("Invite to a group"), onDismiss = close) { sheet ->
        SheetText(tr("They get the group's invite card, and join it from there."))
        SheetCard {
            Column(Modifier.heightIn(max = 480.dp).verticalScroll(rememberScrollState())) {
                val list = groups
                when {
                    list == null -> Text(tr("Loading…"), modifier = Modifier.padding(16.dp))
                    list.isEmpty() -> Text(tr("No group here."), modifier = Modifier.padding(16.dp))
                    else -> list.forEach { g ->
                        Text(
                            g.name, style = MaterialTheme.typography.bodyLarge,
                            modifier = Modifier.fillMaxWidth().clickable { sheet.close { send(g) } }.padding(horizontal = 16.dp, vertical = 12.dp),
                        )
                    }
                }
            }
        }
    }
}
