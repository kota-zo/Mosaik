package app.omnichat

import android.app.NotificationChannel
import android.app.NotificationChannelGroup
import android.app.NotificationManager
import android.content.Context
import android.media.AudioAttributes
import android.media.RingtoneManager
import android.net.Uri
import android.os.Build
import kotlinx.coroutines.flow.MutableStateFlow

/**
 * What each chat's notifications do, beyond on and off: their own sound, and whether the
 * reactions to the user's messages are notified (on by default, as in the official apps).
 *
 * Android fixes a channel's sound once it is made: a chat with its own sound gets its own
 * channel, made again under a new ID each time the sound changes (the old one deleted).
 */
object ChatNotifs {
    private const val GROUP = "chats"
    /** Grows when a chat's notification settings change (for the screens showing them). */
    val version = MutableStateFlow(0)

    private fun prefs(context: Context) = context.getSharedPreferences("chat_notifs", Context.MODE_PRIVATE)

    // ---- Reactions ----

    /** Reactions to the user's messages notified at all (Settings). */
    fun reactions(context: Context) = prefs(context).getBoolean("reactions", true)
    fun setReactions(context: Context, on: Boolean) { prefs(context).edit().putBoolean("reactions", on).apply(); version.value++ }

    /** Reactions notified in this chat (its info screen): both this and [reactions]. */
    fun reactionsIn(context: Context, roomId: String) = reactions(context) && !prefs(context).getBoolean("noreact:$roomId", false)
    fun roomReactions(context: Context, roomId: String) = !prefs(context).getBoolean("noreact:$roomId", false)
    fun setRoomReactions(context: Context, roomId: String, on: Boolean) {
        prefs(context).edit().apply { if (on) remove("noreact:$roomId") else putBoolean("noreact:$roomId", true) }.apply()
        version.value++
    }

    // ---- Voice messages read as text ----

    /** Voice messages transcribed on arrival, so that their notification (and Android Auto) reads their words. */
    fun transcribeVoice(context: Context) = prefs(context).getBoolean("transcribe_voice", false)
    fun setTranscribeVoice(context: Context, on: Boolean) { prefs(context).edit().putBoolean("transcribe_voice", on).apply(); version.value++ }

    // ---- Sound ----

    /** The chat's own sound: null for the app's, [Uri.EMPTY] for none. */
    fun sound(context: Context, roomId: String): Uri? = prefs(context).getString("sound:$roomId", null)?.let { if (it.isEmpty()) Uri.EMPTY else Uri.parse(it) }

    /** The sound's name, for its settings row. */
    fun soundName(context: Context, roomId: String): String = when (val u = sound(context, roomId)) {
        null -> tr("Default")
        Uri.EMPTY -> tr("None")
        else -> runCatching { RingtoneManager.getRingtone(context, u)?.getTitle(context) }.getOrNull() ?: tr("Custom")
    }

    /** Gives the chat its own sound ([Uri.EMPTY]: silent, null: back to the app's). */
    fun setSound(context: Context, roomId: String, name: String, uri: Uri?) {
        val nm = context.getSystemService(NotificationManager::class.java)
        channelOf(context, roomId)?.let { runCatching { nm.deleteNotificationChannel(it) } }
        val p = prefs(context)
        val e = p.edit()
        if (uri == null) {
            e.remove("sound:$roomId").remove("channel:$roomId")
        } else {
            val n = p.getInt("seq:$roomId", 0) + 1
            e.putString("sound:$roomId", if (uri == Uri.EMPTY) "" else uri.toString()).putInt("seq:$roomId", n).putString("channel:$roomId", "chat_${roomId.hashCode().toUInt()}_$n")
        }
        e.apply()
        if (uri != null) ensure(context, roomId, name)
        version.value++
    }

    private fun channelOf(context: Context, roomId: String): String? = prefs(context).getString("channel:$roomId", null)

    /** The channel the chat's messages go to: its own when it has a sound of its own. */
    fun channel(context: Context, roomId: String, name: String): String =
        if (channelOf(context, roomId) != null) ensure(context, roomId, name) else EngineService.CHANNEL_MESSAGES

    private fun ensure(context: Context, roomId: String, name: String): String {
        val id = channelOf(context, roomId) ?: return EngineService.CHANNEL_MESSAGES
        val nm = context.getSystemService(NotificationManager::class.java)
        if (nm.getNotificationChannel(id) != null) return id
        nm.createNotificationChannelGroup(NotificationChannelGroup(GROUP, tr("Chats with their own sound")))
        val sound = sound(context, roomId)
        val ch = NotificationChannel(id, name.ifEmpty { tr("Chat") }, NotificationManager.IMPORTANCE_HIGH).apply {
            group = GROUP
            description = tr("Messages of this chat, with the sound chosen for it")
            if (sound == null || sound == Uri.EMPTY) setSound(null, null)
            else setSound(sound, AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_NOTIFICATION_COMMUNICATION_INSTANT).setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION).build())
            // A conversation of the messages channel, for the system's conversation settings.
            if (Build.VERSION.SDK_INT >= 30) setConversationId(EngineService.CHANNEL_MESSAGES, roomId)
        }
        nm.createNotificationChannel(ch)
        return id
    }
}
