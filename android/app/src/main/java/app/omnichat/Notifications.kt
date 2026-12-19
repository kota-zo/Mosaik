package app.omnichat

import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.app.RemoteInput
import kotlinx.coroutines.launch

/**
 * Message notifications built like the official messengers': one notification per chat
 * (MessagingStyle, the last few messages, sender names in groups), grouped together,
 * with "Reply" straight from the notification and "Mark as read".
 */
object Notifier {
    private const val GROUP = "messages"
    private const val SUMMARY_ID = 2
    private const val MAX_LINES = 7
    const val KEY_REPLY = "reply"
    const val EXTRA_ROOM = "room"

    internal data class Line(
        val text: String, val ts: Long, val sender: String?, val senderKey: String,
        val eventId: String? = null, val snap: Boolean = false,
    ) {
        /** A message of someone else (not the user's reply, not a reaction). */
        val received get() = eventId != null
    }

    // Several messages can have the same timestamp, sender and preview (especially hidden ones).
    internal fun messageIndex(list: List<Line>, eventId: String) = list.indexOfFirst { it.eventId == eventId }

    // Extras are not part of PendingIntent identity. Keep rooms separate even if their
    // Java hash codes collide, without exposing room names in Android notification tags.
    internal fun roomTag(roomId: String): String = java.util.UUID.nameUUIDFromBytes(roomId.toByteArray()).toString()

    internal class Privacy(val locked: Boolean, network: String, stockPrivacy: Boolean) {
        val showContent = !locked && !(network == "snapchat" && stockPrivacy)

        fun preview(line: Line): String = when {
            showContent -> line.text
            locked -> tr("New message")
            line.senderKey.startsWith("react:") -> tr("New reaction")
            line.snap -> tr("New Snap")
            else -> tr("New Chat")
        }
    }

    internal fun privacy(context: Context, roomId: String, network: String) =
        Privacy(hidden(context, roomId), network, Prefs.notifStockPrivacy(context))

    private val lines = HashMap<String, ArrayDeque<Line>>()
    private val me get() = Person.Builder().setName(tr("You")).setKey("me").build()

    /** The chat on screen, and whether the app's window is in front: no notification for it. */
    @Volatile var openRoom: String? = null
    @Volatile var mainShown = false

    suspend fun show(context: Context, roomId: String, eventIds: List<String>) {
        // Reading that very chat: the message is in front of the user already, as in the apps.
        if (mainShown && openRoom == roomId) return
        val repo = Repo(OmniApp.instance.core())
        val room = repo.room(roomId) ?: return
        // The phone's SMS app notifies SMS, unless Mosaik is that app.
        if (room.network == "sms" && !SmsBridge.isDefaultApp(context)) return
        // Look a few messages back: more may have arrived since these.
        val recent = repo.timeline(roomId, 0, 15)
        val msgs = recent.filter { it.id in eventIds }
        if (msgs.isEmpty()) return
        val privacy = privacy(context, roomId, room.network)
        val allowSnaps = Prefs.notifSnaps(context)
        var addedAny = false
        synchronized(lines) {
            val list = lines[roomId] ?: ArrayDeque()
            for (msg in msgs) {
                if (messageIndex(list, msg.id) >= 0) continue
                val snapMeta = msg.content.optJSONObject("com.omnichat.snap")
                val snapKind = snapMeta?.optString("kind").orEmpty()
                // Still encrypted: it may be a Snap. The engine notifies it again once readable.
                if (room.network == "snapchat" && snapKind == "encrypted") continue
                val isSnap = room.network == "snapchat" && (snapKind == "photo" || snapKind == "video" || msg.content.optBoolean("com.omnichat.view_once") || msg.content.optString("com.omnichat.view_once").isNotEmpty())
                // A notice about a Snap ("Took a screenshot of a Snap!") counts as a Snap.
                val aboutSnap = room.network == "snapchat" && msg.msgType == "m.notice" && msg.body.contains("Snap", ignoreCase = true)
                if ((isSnap || aboutSnap) && !allowSnaps) continue
                val displayText = when {
                    privacy.locked -> tr("New message")
                    isSnap -> tr("New Snap")
                    !privacy.showContent -> tr("New Chat")
                    // A voice message reads as its words once transcribed (Android Auto reads them out).
                    msg.isVoice() -> voiceLine(context, repo, msg)
                    else -> msg.preview()
                }
                list.addLast(Line(displayText, msg.ts, msg.senderName, msg.sender, msg.id, isSnap))
                addedAny = true
                if (privacy.showContent && msg.isVoice()) transcribeLater(context, repo, room, msg)
            }
            while (list.size > MAX_LINES) list.removeFirst()
            if (addedAny) lines[roomId] = list
        }
        if (!addedAny) return
        val canReply = privacy.showContent && runCatching { repo.canSendText(room.id, room.network) }.getOrDefault(false)
        post(context, room, canReply = canReply, silent = focusQuiets(context, repo, room))
    }

    /**
     * Whether a chat's notification hides its messages and takes no reply: a locked chat always;
     * any chat while Mosaik itself is locked, when the user asked for it (Notifications settings).
     */
    fun hidden(context: Context, roomId: String): Boolean =
        Shield.isLocked(context, roomId) || Prefs.notifHideLocked(context) && AppLock.lockedNow(context)

    /** A focus mode is on and this chat may not break through: its notification comes quietly. */
    private suspend fun focusQuiets(context: Context, repo: Repo, room: Room): Boolean =
        Focus.active(context) != null && !Focus.lets(context, room, runCatching { repo.rooms() }.getOrDefault(emptyList()))

    private fun Message.isVoice() = msgType == "m.audio" && content.has("org.matrix.msc3245.voice") && !redacted

    private fun voiceLine(context: Context, repo: Repo, msg: Message): String =
        Transcriber.known(context, msg.id)?.takeIf { it.isNotEmpty() }?.let { "🎤 $it" }
            ?: repo.transcript(msg.id).takeIf { it.isNotEmpty() }?.let { "🎤 $it" }
            ?: msg.preview()

    /**
     * With "Read voice messages in notifications" on (and a transcription model on the phone),
     * the voice message is transcribed now and its line in the notification becomes its words,
     * quietly (it already rang).
     */
    private fun transcribeLater(context: Context, repo: Repo, room: Room, msg: Message) {
        if (!ChatNotifs.transcribeVoice(context) || Transcriber.chosen(context) == null) return
        if (Transcriber.known(context, msg.id) != null || repo.transcript(msg.id).isNotEmpty()) return
        val app = context.applicationContext
        OmniApp.instance.scope.launch {
            val audio = runCatching { repo.mediaPath(msg.mediaUrl) }.getOrNull() ?: return@launch
            val text = runCatching { Transcriber.transcribe(app, msg.id, audio) }.getOrNull()?.takeIf { it.isNotEmpty() } ?: return@launch
            val changed = synchronized(lines) {
                val list = lines[room.id] ?: return@synchronized false
                val i = messageIndex(list, msg.id)
                if (i < 0) return@synchronized false
                list[i] = list[i].copy(text = "🎤 $text")
                true
            }
            if (changed) post(app, room, canReply = runCatching { repo.canSendText(room.id, room.network) }.getOrDefault(false), silent = true)
        }
    }

    /**
     * Someone reacted to one of the user's messages: a line in the chat's notification, as
     * WhatsApp does ("❤️ to: …"), unless reactions are not notified (Settings, or this chat).
     */
    suspend fun showReaction(context: Context, roomId: String, targetId: String, key: String, senderName: String) {
        if (mainShown && openRoom == roomId) return
        if (!ChatNotifs.reactionsIn(context, roomId)) return
        val repo = Repo(OmniApp.instance.core())
        val room = repo.room(roomId) ?: return
        if (room.muted || (room.network == "sms" && !SmsBridge.isDefaultApp(context))) return
        val privacy = privacy(context, roomId, room.network)
        val target = if (!privacy.showContent) null else repo.timeline(roomId, 0, 60).firstOrNull { it.id == targetId }
        val who = senderName.ifEmpty { if (room.isDm) room.name else tr("Someone") }
        val text = when {
            !privacy.showContent -> tr("New reaction")
            target != null -> tr("Reacted %1\$s to: %2\$s", key, target.preview().take(80))
            else -> tr("Reacted %1\$s to your message", key)
        }
        synchronized(lines) {
            val list = lines.getOrPut(roomId) { ArrayDeque() }
            list.addLast(Line(text, System.currentTimeMillis(), who, "react:$who"))
            while (list.size > MAX_LINES) list.removeFirst()
        }
        val canReply = privacy.showContent && runCatching { repo.canSendText(room.id, room.network) }.getOrDefault(false)
        post(context, room, canReply = canReply, silent = focusQuiets(context, repo, room))
    }

    /** Whether a chat has a notification up. */
    fun showing(roomId: String): Boolean = synchronized(lines) { lines.containsKey(roomId) }

    /** Adds the user's reply to the chat's notification, like the official apps do. */
    suspend fun addReply(context: Context, roomId: String, text: String) {
        val room = Repo(OmniApp.instance.core()).room(roomId) ?: return
        synchronized(lines) { lines.getOrPut(roomId) { ArrayDeque() }.addLast(Line(text, System.currentTimeMillis(), null, "me")) }
        post(context, room, canReply = true, silent = true)
    }

    private fun post(context: Context, room: Room, canReply: Boolean, silent: Boolean = false) {
        val snapshot = synchronized(lines) { lines[room.id]?.toList().orEmpty() }
        if (snapshot.isEmpty()) return
        // The app may have locked since an earlier line arrived or a transcription started.
        val privacy = privacy(context, room.id, room.network)
        val style = NotificationCompat.MessagingStyle(me)
            .setConversationTitle(if (room.isDm) null else room.name)
            .setGroupConversation(!room.isDm)
        snapshot.forEach { l ->
            val person = if (l.senderKey == "me") null else Person.Builder()
                .setName(if (room.isDm) room.name else l.sender ?: "")
                .setKey(l.senderKey)
                .build()
            style.addMessage(privacy.preview(l), l.ts, person)
        }
        val code = room.id.hashCode()
        val tag = roomTag(room.id)
        val open = PendingIntent.getActivity(
            context, code,
            Intent(context, MainActivity::class.java).setIdentifier(tag).putExtra(MainActivity.EXTRA_ROOM, room.id)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val replyIntent = PendingIntent.getBroadcast(
            context, code,
            Intent(context, NotificationActionReceiver::class.java).setIdentifier(tag).setAction(ACTION_REPLY).putExtra(EXTRA_ROOM, room.id),
            // RemoteInput fills the intent in, so it must be mutable.
            PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val readIntent = PendingIntent.getBroadcast(
            context, code,
            Intent(context, NotificationActionReceiver::class.java).setIdentifier(tag).setAction(ACTION_READ).putExtra(EXTRA_ROOM, room.id),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        // Swiped away: its lines are forgotten, so the next message starts a fresh notification.
        val dismissIntent = PendingIntent.getBroadcast(
            context, code,
            Intent(context, NotificationActionReceiver::class.java).setIdentifier(tag).setAction(ACTION_DISMISS).putExtra(EXTRA_ROOM, room.id),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val reply = NotificationCompat.Action.Builder(R.drawable.ic_stat_chat, tr("Reply"), replyIntent)
            .addRemoteInput(RemoteInput.Builder(KEY_REPLY).setLabel(tr("Reply")).build())
            .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_REPLY)
            .setShowsUserInterface(false)
            .build()
        val read = NotificationCompat.Action.Builder(R.drawable.ic_stat_chat, tr("Mark as read"), readIntent)
            .setSemanticAction(NotificationCompat.Action.SEMANTIC_ACTION_MARK_AS_READ)
            .setShowsUserInterface(false)
            .build()
        // On a lock screen set to hide sensitive content: this neutral version instead.
        val channel = ChatNotifs.channel(context, room.id, room.name)
        val public = NotificationCompat.Builder(context, channel)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setContentTitle("Mosaik")
            .setContentText(tr("New message"))
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .build()
        // A chat with a sound of its own rings on its own channel.
        val n = NotificationCompat.Builder(context, channel)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(public)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setStyle(style)
            .setSubText(Networks.name(room.network))
            .setContentIntent(open)
            .setDeleteIntent(dismissIntent)
            .setAutoCancel(true)
            .setOnlyAlertOnce(silent)
            // The launcher's badge counts what is still unread in the chat.
            .setNumber(maxOf(room.unread, snapshot.count { it.received }))
            .setSilent(silent)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setGroup(GROUP)
            .apply { if (canReply && privacy.showContent) addAction(reply) }
            .addAction(read)
            .build()
        val summary = NotificationCompat.Builder(context, EngineService.CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setStyle(NotificationCompat.InboxStyle())
            .setGroup(GROUP)
            .setGroupSummary(true)
            .setGroupAlertBehavior(NotificationCompat.GROUP_ALERT_CHILDREN)
            .setAutoCancel(true)
            .build()
        try {
            val nm = NotificationManagerCompat.from(context)
            nm.notify(tag, code, n)
            nm.notify(SUMMARY_ID, summary)
        } catch (_: SecurityException) {
            // Notification permission not granted.
        }
    }

    /**
     * The chat's state changed (read or marked unread on another device, or here): read, its
     * notification goes; partly read (the network counts fewer unread messages than the
     * notification shows), only the messages still unread stay, quietly, with that count for
     * the launcher's badge.
     */
    suspend fun syncRead(context: Context, room: Room) {
        if (room.unread == 0 && !room.markedUnread) {
            clear(context, room.id)
            return
        }
        if (room.unread <= 0) return
        val trimmed = synchronized(lines) {
            val list = lines[room.id] ?: return@synchronized false
            var others = list.count { it.received }
            var dropped = false
            while (others > room.unread && list.isNotEmpty()) {
                if (list.removeFirst().received) others--
                dropped = true
            }
            // The user's own replies (and reactions) before what is still unread go with it.
            while (dropped && list.isNotEmpty() && !list.first().received) list.removeFirst()
            dropped
        }
        if (!trimmed) return
        if (synchronized(lines) { lines[room.id].isNullOrEmpty() }) {
            clear(context, room.id)
            return
        }
        val canReply = privacy(context, room.id, room.network).showContent &&
            runCatching { Repo(OmniApp.instance.core()).canSendText(room.id, room.network) }.getOrDefault(false)
        post(context, room, canReply = canReply, silent = true)
    }

    fun clear(context: Context, roomId: String) {
        val empty = synchronized(lines) {
            lines.remove(roomId)
            lines.isEmpty()
        }
        val nm = NotificationManagerCompat.from(context)
        nm.cancel(roomTag(roomId), roomId.hashCode())
        if (empty) nm.cancel(SUMMARY_ID)
    }

    /** The user swiped the chat's notification away: its lines go (it is already off screen). */
    fun forget(context: Context, roomId: String) {
        val empty = synchronized(lines) {
            lines.remove(roomId)
            lines.isEmpty()
        }
        if (empty) NotificationManagerCompat.from(context).cancel(SUMMARY_ID)
    }

    const val ACTION_REPLY = "app.omnichat.REPLY"
    const val ACTION_DISMISS = "app.omnichat.DISMISS"
    const val ACTION_READ = "app.omnichat.MARK_READ"
}

class NotificationActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val roomId = intent.getStringExtra(Notifier.EXTRA_ROOM) ?: return
        // Nothing to ask the engine: only the kept lines go.
        if (intent.action == Notifier.ACTION_DISMISS) { Notifier.forget(context, roomId); return }
        val text = RemoteInput.getResultsFromIntent(intent)?.getCharSequence(Notifier.KEY_REPLY)?.toString()?.trim()
        val pending = goAsync()
        val app = context.applicationContext as OmniApp
        app.scope.launch {
            try {
                val repo = Repo(app.core())
                when (intent.action) {
                    // A previously posted Reply action must still be allowed now.
                    Notifier.ACTION_REPLY -> if (!text.isNullOrEmpty()) {
                        val network = runCatching { repo.roomNetwork(roomId) }.getOrNull()?.takeIf { it.isNotBlank() } ?: return@launch
                        if (runCatching { repo.canSendText(roomId, network) }.getOrDefault(false) &&
                            Notifier.privacy(context, roomId, network).showContent) {
                            runCatching { repo.sendText(roomId, text) }.onSuccess {
                                runCatching { repo.markRead(roomId) }
                                Notifier.addReply(context, roomId, text)
                            }
                        }
                    }
                    Notifier.ACTION_READ -> {
                        runCatching { repo.markRead(roomId) }
                        Notifier.clear(context, roomId)
                    }
                }
            } finally {
                pending.finish()
            }
        }
    }
}
