package app.omnichat.ui

import android.content.Intent
import android.net.Uri
import android.provider.CalendarContract
import android.provider.ContactsContract
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.Message
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.launch
import org.json.JSONObject

/** Opens a chat of the app (set by the chat screen; cards that lead to another chat use it). */
val LocalOpenRoom = staticCompositionLocalOf<(String) -> Unit> { {} }

/** The network of the chat on screen. */
val LocalChatNetwork = staticCompositionLocalOf { "" }

/** Whether a message is one of WhatsApp's cards: contacts, an event, a group invite. */
fun Message.isWhatsAppCard(): Boolean =
    content.has("com.omnichat.contacts") || content.has("com.omnichat.event") || content.has("com.omnichat.wa_invite") ||
        (content.optJSONArray("com.omnichat.wa_answers")?.length() ?: 0) > 0

/** WhatsApp's cards: a contact (or several), an event, an invitation to a group. */
@Composable
fun WhatsAppCard(repo: Repo, roomId: String, msg: Message) {
    val c = msg.content
    when {
        c.has("com.omnichat.contacts") -> ContactCards(repo, roomId, msg)
        c.has("com.omnichat.event") -> EventCard(repo, roomId, msg, c.optJSONObject("com.omnichat.event") ?: JSONObject())
        c.has("com.omnichat.wa_invite") -> InviteCard(repo, roomId, msg)
        c.has("com.omnichat.wa_answers") -> BusinessCard(repo, roomId, msg)
    }
}

// ---- Business messages ----

/** A business message's text with the answers it offers (its buttons, list rows, quick
 *  replies): a tap sends that answer as WhatsApp's app does. */
@Composable
private fun BusinessCard(repo: Repo, roomId: String, msg: Message) {
    val answers = msg.content.optJSONArray("com.omnichat.wa_answers") ?: return
    val scope = rememberCoroutineScope()
    val ctx = LocalContext.current
    var sent by remember(msg.id) { mutableStateOf(-1) }
    CardBox {
        Text(msg.body, style = MaterialTheme.typography.bodyMedium)
        Spacer(Modifier.height(6.dp))
        var lastList = ""
        for (i in 0 until answers.length()) {
            val a = answers.optJSONObject(i) ?: continue
            val list = a.optString("section").ifEmpty { a.optString("list") }
            if (a.optString("kind") == "row" && list.isNotEmpty() && list != lastList) {
                Text(list, style = MaterialTheme.typography.labelMedium, modifier = Modifier.padding(top = 4.dp))
                lastList = list
            }
            val label = a.optString("label") + if (sent == i) " ✓" else ""
            Column(
                Modifier.fillMaxWidth().padding(vertical = 2.dp).clip(RoundedCornerShape(8.dp))
                    .background(LocalContentColor.current.copy(alpha = 0.06f))
                    .clickable(enabled = sent < 0) {
                        scope.launch {
                            runCatching { repo.waAnswerBusiness(roomId, msg.id, i) }
                                .onSuccess { sent = i }
                                .onFailure { android.widget.Toast.makeText(ctx, it.shown, android.widget.Toast.LENGTH_SHORT).show() }
                        }
                    }.padding(horizontal = 10.dp, vertical = 8.dp),
            ) {
                Text(label, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold)
                val d = a.optString("description")
                if (d.isNotEmpty()) Text(d, style = MaterialTheme.typography.bodySmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun CardBox(content: @Composable () -> Unit) {
    Column(
        Modifier.widthIn(min = 220.dp, max = 280.dp).clip(RoundedCornerShape(12.dp))
            .background(LocalContentColor.current.copy(alpha = 0.08f)).padding(10.dp),
    ) { content() }
}

@Composable
private fun CardAction(label: String, onClick: () -> Unit) {
    Text(
        label, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary, fontWeight = FontWeight.SemiBold,
        modifier = Modifier.clip(RoundedCornerShape(6.dp)).clickable(onClick = onClick).padding(horizontal = 6.dp, vertical = 6.dp),
    )
}

@Composable
private fun Initial(name: String) {
    Box(Modifier.size(40.dp).clip(CircleShape).background(LocalContentColor.current.copy(alpha = 0.15f)), contentAlignment = Alignment.Center) {
        Text(name.trim().take(1).uppercase().ifEmpty { "?" }, style = MaterialTheme.typography.titleMedium)
    }
}

// ---- Contacts ----

@Composable
private fun ContactCards(repo: Repo, roomId: String, msg: Message) {
    val list = msg.content.optJSONArray("com.omnichat.contacts") ?: return
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val openRoom = LocalOpenRoom.current
    Column {
        for (i in 0 until list.length()) {
            val card = list.optJSONObject(i) ?: continue
            val name = card.optString("name")
            val org = card.optString("org")
            val phones = card.optJSONArray("phones")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) } }.orEmpty()
            val emails = card.optJSONArray("emails")?.let { a -> (0 until a.length()).map { a.optString(it) } }.orEmpty().filter { it.isNotEmpty() }
            if (i > 0) Spacer(Modifier.height(6.dp))
            CardBox {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Initial(name)
                    Spacer(Modifier.width(10.dp))
                    Column(Modifier.weight(1f)) {
                        Text(name.ifEmpty { tr("Contact") }, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        if (org.isNotEmpty()) Text(org, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        phones.forEach { Text(it.optString("number"), style = MaterialTheme.typography.bodySmall) }
                        emails.forEach { Text(it, style = MaterialTheme.typography.bodySmall) }
                    }
                }
                Row {
                    // On WhatsApp: the card says which number is theirs there.
                    val wa = phones.map { it.optString("wa") }.firstOrNull { it.isNotEmpty() }
                    if (wa != null) CardAction(tr("Message")) {
                        scope.launch {
                            runCatching { repo.startChatFrom(roomId, "whatsapp", "+$wa") }
                                .onSuccess(openRoom)
                                .onFailure { Banner.error(it.shown ?: tr("Couldn't open the chat")) }
                        }
                    }
                    val number = phones.firstOrNull()?.optString("number").orEmpty()
                    if (number.isNotEmpty()) CardAction(tr("Call")) {
                        runCatching { ctx.startActivity(Intent(Intent.ACTION_DIAL, Uri.parse("tel:" + Uri.encode(number)))) }
                    }
                    CardAction(tr("Add to contacts")) {
                        val add = Intent(ContactsContract.Intents.Insert.ACTION).setType(ContactsContract.RawContacts.CONTENT_TYPE)
                            .putExtra(ContactsContract.Intents.Insert.NAME, name)
                        if (number.isNotEmpty()) add.putExtra(ContactsContract.Intents.Insert.PHONE, number)
                        phones.getOrNull(1)?.optString("number")?.takeIf { it.isNotEmpty() }?.let { add.putExtra(ContactsContract.Intents.Insert.SECONDARY_PHONE, it) }
                        emails.firstOrNull()?.let { add.putExtra(ContactsContract.Intents.Insert.EMAIL, it) }
                        if (org.isNotEmpty()) add.putExtra(ContactsContract.Intents.Insert.COMPANY, org)
                        runCatching { ctx.startActivity(add) }
                    }
                }
            }
        }
    }
}

/** A contact picked from the phone's address book: its name and number. */
fun pickedContact(context: android.content.Context, uri: Uri): Pair<String, String>? = runCatching {
    context.contentResolver.query(
        uri, arrayOf(ContactsContract.CommonDataKinds.Phone.DISPLAY_NAME, ContactsContract.CommonDataKinds.Phone.NUMBER), null, null, null,
    )?.use { c -> if (c.moveToFirst()) (c.getString(0).orEmpty() to c.getString(1).orEmpty()) else null }
}.getOrNull()

// ---- Events ----

@Composable
private fun EventCard(repo: Repo, roomId: String, msg: Message, e: JSONObject) {
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var mine by remember(msg.id, e.optString("mine")) { mutableStateOf(e.optString("mine")) }
    val name = e.optString("name")
    val start = e.optLong("start")
    val end = e.optLong("end")
    val place = e.optString("place")
    val geo = e.optString("geo_uri")
    val join = e.optString("join_link")
    val canceled = e.optBoolean("canceled")
    CardBox {
        Text("📅 " + name.ifEmpty { tr("Event") }, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
        if (canceled) Text(tr("Canceled"), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.error)
        if (start > 0) {
            val f = java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.MEDIUM, java.text.DateFormat.SHORT)
            Text(f.format(java.util.Date(start)) + if (end > start) " – " + f.format(java.util.Date(end)) else "", style = MaterialTheme.typography.bodySmall)
        }
        val description = e.optString("description")
        if (description.isNotEmpty()) Text(description, style = MaterialTheme.typography.bodySmall, maxLines = 6, overflow = TextOverflow.Ellipsis)
        if (place.isNotEmpty() || geo.isNotEmpty()) {
            val coords = geo.removePrefix("geo:")
            Text(
                "📍 " + place.ifEmpty { coords }, style = MaterialTheme.typography.bodySmall,
                color = if (geo.isNotEmpty()) MaterialTheme.colorScheme.primary else LocalContentColor.current,
                modifier = Modifier.clickable(enabled = geo.isNotEmpty()) {
                    runCatching { ctx.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("geo:$coords?q=$coords"))) }
                },
            )
        }
        // Who answered, and the user's own answer (WhatsApp's "Going", "Maybe", "Not going").
        val counts = e.optJSONObject("counts")
        if (counts != null) {
            val parts = listOfNotNull(
                counts.optInt("going").takeIf { it > 0 }?.let { tr("%1\$s going", it) },
                counts.optInt("maybe").takeIf { it > 0 }?.let { tr("%1\$s maybe", it) },
                counts.optInt("not_going").takeIf { it > 0 }?.let { tr("%1\$s not going", it) },
            )
            if (parts.isNotEmpty()) Text(parts.joinToString(" · "), style = MaterialTheme.typography.labelMedium)
        }
        if (!canceled && msg.content.has("com.omnichat.event")) {
            Row {
                for ((key, label) in listOf("going" to tr("Going"), "maybe" to tr("Maybe"), "not_going" to tr("Not going"))) {
                    CardAction(if (mine == key) "✓ $label" else label) {
                        scope.launch {
                            runCatching { repo.waAnswerEvent(roomId, msg.id, key) }
                                .onSuccess { mine = key }
                                .onFailure { android.widget.Toast.makeText(ctx, it.shown, android.widget.Toast.LENGTH_SHORT).show() }
                        }
                    }
                }
            }
        }
        Row {
            if (join.isNotEmpty()) CardAction(if (e.optBoolean("call")) tr("Join the call") else tr("Open link")) {
                Links.open(ctx, join)
            }
            if (start > 0 && !canceled) CardAction(tr("Add to calendar")) {
                val add = Intent(Intent.ACTION_INSERT).setData(CalendarContract.Events.CONTENT_URI)
                    .putExtra(CalendarContract.Events.TITLE, name)
                    .putExtra(CalendarContract.EXTRA_EVENT_BEGIN_TIME, start)
                    .putExtra(CalendarContract.EXTRA_EVENT_END_TIME, if (end > start) end else start + 3600_000L)
                if (description.isNotEmpty()) add.putExtra(CalendarContract.Events.DESCRIPTION, description)
                if (place.isNotEmpty()) add.putExtra(CalendarContract.Events.EVENT_LOCATION, place)
                runCatching { ctx.startActivity(add) }
            }
        }
    }
}

// ---- Group invites ----

@Composable
private fun InviteCard(repo: Repo, roomId: String, msg: Message) {
    val invite = msg.content.optJSONObject("com.omnichat.wa_invite") ?: return
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val openRoom = LocalOpenRoom.current
    val name = invite.optString("name")
    val thumb = invite.optString("thumb")
    val expiration = invite.optLong("expiration") * 1000
    val expired = expiration > 0 && expiration < System.currentTimeMillis()
    var busy by remember(msg.id) { mutableStateOf(false) }
    CardBox {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (thumb.isNotEmpty()) MediaImage(repo, thumb, 160, Modifier.size(40.dp).clip(CircleShape), ContentScale.Crop) else Initial(name)
            Spacer(Modifier.width(10.dp))
            Column(Modifier.weight(1f)) {
                Text(name.ifEmpty { tr("WhatsApp group") }, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                Text(tr("Invitation to join the group"), style = MaterialTheme.typography.bodySmall)
            }
        }
        val caption = invite.optString("caption")
        if (caption.isNotEmpty()) Text(caption, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 4.dp))
        when {
            msg.mine -> Unit
            expired -> Text(tr("This invitation has expired"), style = MaterialTheme.typography.labelMedium, modifier = Modifier.padding(top = 6.dp))
            else -> CardAction(if (busy) tr("Joining…") else tr("Join group")) {
                if (busy) return@CardAction
                busy = true
                scope.launch {
                    runCatching { repo.waJoinInvite(roomId, msg.id) }
                        .onSuccess { joined(ctx, it, openRoom) }
                        .onFailure { Banner.error(it.shown ?: tr("Couldn't join the group")) }
                    busy = false
                }
            }
        }
    }
}

/** Under a WhatsApp text with a group invite link: joins that group from here. */
@Composable
fun InviteLinkJoin(repo: Repo, roomId: String, msg: Message) {
    val link = remember(msg.body) { Regex("""https?://chat\.whatsapp\.com/[A-Za-z0-9]{10,}""").find(msg.body)?.value } ?: return
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    val openRoom = LocalOpenRoom.current
    var busy by remember(msg.id) { mutableStateOf(false) }
    CardAction(if (busy) tr("Joining…") else tr("Join group")) {
        if (busy) return@CardAction
        busy = true
        scope.launch {
            runCatching { repo.waJoinLink(roomId, link) }
                .onSuccess { joined(ctx, it, openRoom) }
                .onFailure { Banner.error(it.shown ?: tr("Couldn't join the group")) }
            busy = false
        }
    }
}

private fun joined(ctx: android.content.Context, answer: JSONObject, openRoom: (String) -> Unit) {
    val room = answer.optString("room_id")
    when {
        answer.optBoolean("pending") -> Banner.done(tr("Request sent: an admin of the group has to approve it."))
        room.isNotEmpty() -> openRoom(room)
    }
}
