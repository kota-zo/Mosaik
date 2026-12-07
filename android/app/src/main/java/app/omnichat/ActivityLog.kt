package app.omnichat

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

/**
 * Contact activity (Premium): what the networks already tell this phone, kept as a timeline
 * per chat for 30 days. Someone typing (or recording) and whether a message followed, or
 * they stopped without sending; when they were online; when they read your messages.
 * Nothing is asked of the networks for it, and it never leaves the phone.
 */
object ActivityLog {
    /** One line of the timeline. kind: typed, hesitated, recorded, recording_dropped, online, read. */
    data class Entry(val room: String, val user: String, val kind: String, val start: Long, val end: Long)

    private const val KEEP_MS = 30L * 24 * 3600_000
    // After typing stops, how long a message may take to arrive before it counts as hesitation.
    private const val SEND_GRACE_MS = 8_000L
    private const val CHANNEL = "activity"
    private const val MY_MXID = "@me:omni.local"

    private class Db(context: Context) : SQLiteOpenHelper(context, "activity.db", null, 1) {
        override fun onCreate(db: SQLiteDatabase) {
            db.execSQL("CREATE TABLE act(id INTEGER PRIMARY KEY, room TEXT NOT NULL, user TEXT NOT NULL, kind TEXT NOT NULL, start INTEGER NOT NULL, end_ts INTEGER NOT NULL)")
            db.execSQL("CREATE INDEX act_room ON act(room, start)")
        }
        override fun onUpgrade(db: SQLiteDatabase, old: Int, new: Int) {}
    }

    private var db: Db? = null
    private lateinit var app: Context
    // A typing session in progress: room+user → (start, type, timer that ends it).
    // `before`: their newest message when it began; a different one later means they sent
    // (whatever the network's delay, unlike comparing times).
    private class Typing(val start: Long, val type: String, var timer: Job?, var before: String? = null, var known: Boolean = false)
    private val typing = HashMap<String, Typing>()
    private val online = HashMap<String, Long>() // room → since
    private var offLogged = false

    fun start(context: Context, scope: CoroutineScope) {
        app = context.applicationContext
        db = Db(app)
        scope.launch { runCatching { db?.writableDatabase?.delete("act", "start < ?", arrayOf((System.currentTimeMillis() - KEEP_MS).toString())) } }
        scope.launch {
            OmniApp.instance.changes.collect { c -> runCatching { on(c, scope) } }
        }
    }

    private fun recording(): Boolean = Premium.has(Premium.Feature.ACTIVITY) && Prefs.activityLog(app)

    private fun on(c: Change, scope: CoroutineScope) {
        if (c.kind == "typing" && !recording()) {
            if (!offLogged) android.util.Log.i("Omnichat", "Activity: typing seen but not kept (premium ${Premium.state.value.level}, log ${Prefs.activityLog(app)})")
            offLogged = true
        }
        if (!recording() || c.roomId.isEmpty()) return
        val now = System.currentTimeMillis()
        when (c.kind) {
            "typing" -> {
                val d = runCatching { JSONObject(c.data) }.getOrNull() ?: return
                val user = d.optString("user_id")
                if (user.isEmpty() || user == MY_MXID) return
                val key = c.roomId + "\u0000" + user
                val timeout = d.optLong("timeout_ms")
                val type = d.optString("type")
                synchronized(typing) {
                    val cur = typing[key]
                    if (cur == null || timeout <= 0) android.util.Log.i("Omnichat", "Activity: ${c.network} typing ${if (timeout > 0) "starts" else "stops"} (${type.ifEmpty { "text" }}, ttl ${timeout} ms, ${if (cur != null) "was on" else "was off"})")
                    if (timeout > 0) {
                        val t = cur ?: Typing(now, type, null).also {
                            typing[key] = it
                            if (c.roomId in Prefs.typingAlerts(app)) scope.launch { typingAlert(c.roomId, type == "recording_media") }
                            scope.launch {
                                val last = lastFrom(c.roomId, user)
                                synchronized(typing) { if (typing[key] === it && !it.known) { it.before = last.getOrNull(); it.known = last.isSuccess } }
                            }
                        }
                        // Ends by itself when the network stops renewing it.
                        t.timer?.cancel()
                        t.timer = scope.launch { delay(timeout + 1_000); stopTyping(c.roomId, user, System.currentTimeMillis() - 1_000) }
                    } else if (cur != null) {
                        cur.timer?.cancel()
                        scope.launch { stopTyping(c.roomId, user, now) }
                    }
                }
            }
            // A new message: if it is from someone typing here, they sent: the session ends now.
            "event" -> {
                val here = synchronized(typing) { typing.keys.filter { it.startsWith(c.roomId + "\u0000") } }
                if (here.isNotEmpty()) scope.launch {
                    for (key in here) {
                        val user = key.substringAfter("\u0000")
                        val t = synchronized(typing) { typing[key] } ?: continue
                        val last = lastFrom(c.roomId, user).getOrNull()
                        if (t.known && last != null && last != t.before) stopTyping(c.roomId, user, System.currentTimeMillis(), sentNow = true)
                    }
                }
            }
            "presence" -> {
                val d = runCatching { JSONObject(c.data) }.getOrNull() ?: return
                val on = d.optBoolean("online")
                synchronized(online) {
                    val since = online[c.roomId]
                    if (on && since == null) online[c.roomId] = now
                    else if (!on && since != null) {
                        online.remove(c.roomId)
                        add(Entry(c.roomId, "", "online", since, now))
                    }
                }
            }
            "receipt" -> {
                val d = runCatching { JSONObject(c.data) }.getOrNull() ?: return
                val user = d.optString("user_id")
                if (user.isEmpty() || user == MY_MXID) return
                val ts = d.optLong("ts").takeIf { it > 0 } ?: now
                add(Entry(c.roomId, user, "read", ts, ts))
            }
        }
    }

    /** The id of their newest message in the chat ("" when none). */
    private suspend fun lastFrom(room: String, user: String): Result<String> = runCatching {
        Repo(OmniApp.instance.core()).timeline(room, 0, 30).lastOrNull { !it.mine && it.sender == user }?.id.orEmpty()
    }

    private suspend fun stopTyping(room: String, user: String, end: Long, sentNow: Boolean = false) {
        val t = synchronized(typing) { typing.remove(room + "\u0000" + user) } ?: return
        t.timer?.cancel()
        // "Is typing" is over: its notification goes (the message, if any, notifies itself).
        runCatching { app.getSystemService(NotificationManager::class.java)?.cancel("typing", room.hashCode()) }
        // Did a message from them follow? Give it a few seconds to arrive (messages can come
        // later than the typing, or the other way round).
        val sent = sentNow || run {
            delay(SEND_GRACE_MS)
            val last = lastFrom(room, user)
            if (t.known && last.isSuccess) last.getOrThrow() != t.before
            else runCatching {
                Repo(OmniApp.instance.core()).timeline(room, 0, 10).any { !it.mine && it.sender == user && it.ts >= t.start - 15_000 }
            }.getOrDefault(true)
        }
        val voice = t.type == "recording_media"
        val kind = when {
            voice && sent -> "recorded"
            voice -> "recording_dropped"
            sent -> "typed"
            else -> "hesitated"
        }
        add(Entry(room, user, kind, t.start, end))
        val alerts = room in Prefs.activityAlerts(app)
        android.util.Log.i("Omnichat", "Activity: $kind after ${end - t.start} ms (alert on: $alerts)")
        if (!sent && alerts) alert(room, voice, end - t.start)
    }

    private fun add(e: Entry) {
        runCatching {
            db?.writableDatabase?.insert("act", null, ContentValues().apply {
                put("room", e.room); put("user", e.user); put("kind", e.kind); put("start", e.start); put("end_ts", e.end)
            })
        }
        OmniApp.instance.activityChanged(e.room)
    }

    /** The newest entries of a chat, newest first. */
    fun of(room: String, limit: Int = 100): List<Entry> = runCatching {
        db?.readableDatabase?.rawQuery(
            "SELECT room, user, kind, start, end_ts FROM act WHERE room=? ORDER BY start DESC LIMIT ?",
            arrayOf(room, limit.toString()),
        )?.use { c ->
            buildList { while (c.moveToNext()) add(Entry(c.getString(0), c.getString(1), c.getString(2), c.getLong(3), c.getLong(4))) }
        }
    }.getOrNull().orEmpty()

    /** A chat merged into another (RoomMerges): its timeline goes along. */
    fun moveRoom(src: String, dst: String) {
        runCatching { db?.writableDatabase?.update("act", ContentValues().apply { put("room", dst) }, "room=?", arrayOf(src)) }
    }

        fun clear(room: String) {
        runCatching { db?.writableDatabase?.delete("act", "room=?", arrayOf(room)) }
        OmniApp.instance.activityChanged(room)
    }

    /** Someone started typing (or recording) in a chat whose typing is notified. */
    private suspend fun typingAlert(room: String, voice: Boolean) {
        if (Notifier.mainShown && Notifier.openRoom == room) return
        // A locked chat is not named on the lock screen or in the shade.
        if (Shield.isLocked(app, room)) return
        val nm = app.getSystemService(NotificationManager::class.java) ?: return
        if (nm.getNotificationChannel(CHANNEL) == null) {
            nm.createNotificationChannel(NotificationChannel(CHANNEL, tr("Contact activity"), NotificationManager.IMPORTANCE_DEFAULT))
        }
        val name = runCatching { Repo(OmniApp.instance.core()).room(room)?.name }.getOrNull().orEmpty()
        val open = PendingIntent.getActivity(
            app, room.hashCode() + 1,
            Intent(app, MainActivity::class.java).putExtra(MainActivity.EXTRA_ROOM, room)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val n = NotificationCompat.Builder(app, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setContentTitle(name)
            .setContentText(if (voice) tr("is recording a voice note…") else tr("is typing…"))
            .setContentIntent(open)
            .setAutoCancel(true)
            .setOnlyAlertOnce(true)
            .build()
        runCatching { nm.notify("typing", room.hashCode(), n) }
    }

    private suspend fun alert(room: String, voice: Boolean, lengthMs: Long) {
        if (Shield.isLocked(app, room)) return
        val nm = app.getSystemService(NotificationManager::class.java) ?: return
        if (nm.getNotificationChannel(CHANNEL) == null) {
            nm.createNotificationChannel(NotificationChannel(CHANNEL, tr("Contact activity"), NotificationManager.IMPORTANCE_DEFAULT))
        }
        val name = runCatching { Repo(OmniApp.instance.core()).room(room)?.name }.getOrNull().orEmpty()
        val secs = (lengthMs / 1000).coerceAtLeast(1)
        val text = if (voice) tr("%1\$s started recording a voice note (%2\$s s), then stopped without sending it.", name, secs)
        else tr("%1\$s started typing (%2\$s s), then stopped without sending anything.", name, secs)
        val open = PendingIntent.getActivity(
            app, room.hashCode(),
            Intent(app, MainActivity::class.java).putExtra(MainActivity.EXTRA_ROOM, room)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val n = NotificationCompat.Builder(app, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setContentTitle(tr("%1\$s hesitated", name))
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        runCatching { nm.notify("activity", room.hashCode(), n) }
    }
}
