package app.omnichat

import android.app.NotificationManager
import android.content.Context
import android.content.SharedPreferences
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject

/**
 * Two chats the engine made one (a WhatsApp person's chat under their phone number and the one
 * under their LID): what this phone keeps about a chat under its room ID follows it into the
 * chat kept. The kept chat's own choices win; lists (locked chats, folders, alerts) are joined.
 *
 * The engine says so with a "room_merged" change, and again at each start for the merges of the
 * last days (one missed while the app wasn't listening is caught then): moving twice does nothing.
 */
object RoomMerges {
    private const val TAG = "RoomMerges"

    fun onChange(context: Context, data: String) {
        val o = runCatching { JSONObject(data) }.getOrNull() ?: return
        val src = o.optString("src")
        val dst = o.optString("dst")
        if (src.isEmpty() || dst.isEmpty() || src == dst) return
        runCatching { move(context.applicationContext, src, dst) }.onFailure { Log.w(TAG, "Moving a merged chat's settings failed", it) }
    }

    @Synchronized
    fun move(context: Context, src: String, dst: String) {
        // Per-chat values: the kept chat's own stay.
        // Client cards and locks are the engine's (it moves them along): read again.
        moveKey(context.prefs("mosaik_cards"), src, dst)
        PaidStore.reload()
        moveKey(context.prefs("mosaik_drafts"), src, dst) { Drafts.version.value++ }
        moveKey(context.prefs("chat_use"), src, dst)
        moveKey(context.prefs("backgrounds"), "b:$src", "b:$dst") { app.omnichat.ui.Backgrounds.version.value++ }
        moveKey(context.prefs("settings"), "chat_alias_$src", "chat_alias_$dst") { Prefs.uiVersion.value++ }
        moveKey(context.prefs("chat_notifs"), "noreact:$src", "noreact:$dst") { ChatNotifs.version.value++ }
        moveSound(context, src, dst)
        // The away message's last answer: the latest of the two, so the person isn't answered twice.
        context.prefs("mosaik_away").let { p ->
            val at = maxOf(p.getLong("sent:$src", 0), p.getLong("sent:$dst", 0))
            if (p.contains("sent:$src")) p.edit().remove("sent:$src").putLong("sent:$dst", at).apply()
        }
        moveSnooze(context, src, dst)
        // Sets of chats: the kept chat is in it when either was.
        context.prefs("settings").let { p ->
            for (key in listOf("activity_alerts", "typing_alerts")) {
                val set = p.getStringSet(key, null) ?: continue
                if (src in set) p.edit().putStringSet(key, set - src + dst).apply()
            }
        }
        context.prefs("mosaik_folders").let { p ->
            val low = p.getStringSet("low_priority", null)
            if (low != null && src in low) p.edit().putStringSet("low_priority", low - src + dst).apply()
        }
        replaceInJsonArray(context.prefs("shield"), "locked", src, dst) { Shield.version.value++ }
        moveFolders(context.prefs("mosaik_folders"), src, dst)
        UnifiedContacts.moveRoom(context, src, dst)
        Focus.moveRoom(context, src, dst)
        moveStatsFilter(context.prefs("mosaik_stats"), src, dst)
        ActivityLog.moveRoom(src, dst)
        FolderStore.version.value++
    }

    private fun Context.prefs(name: String): SharedPreferences = getSharedPreferences(name, Context.MODE_PRIVATE)

    /** One value moved from [from] to [to] unless [to] has its own; [from] removed either way. */
    private fun moveKey(p: SharedPreferences, from: String, to: String, changed: () -> Unit = {}) {
        val all = p.all
        if (!all.containsKey(from)) return
        val e = p.edit().remove(from)
        if (!all.containsKey(to)) {
            when (val v = all[from]) {
                is String -> e.putString(to, v)
                is Boolean -> e.putBoolean(to, v)
                is Int -> e.putInt(to, v)
                is Long -> e.putLong(to, v)
                is Float -> e.putFloat(to, v)
                is Set<*> -> e.putStringSet(to, v.filterIsInstance<String>().toSet())
            }
        }
        e.apply()
        changed()
    }

    /** The chat's own sound (its key, number and notification channel go together). */
    private fun moveSound(context: Context, src: String, dst: String) {
        val p = context.prefs("chat_notifs")
        val channel = p.getString("channel:$src", null)
        if (!p.contains("sound:$src") && channel == null) return
        val e = p.edit().remove("sound:$src").remove("seq:$src").remove("channel:$src")
        if (!p.contains("channel:$dst") && !p.contains("sound:$dst")) {
            p.getString("sound:$src", null)?.let { e.putString("sound:$dst", it) }
            e.putInt("seq:$dst", p.getInt("seq:$src", 0))
            channel?.let { e.putString("channel:$dst", it) }
        } else if (channel != null) {
            runCatching { context.getSystemService(NotificationManager::class.java).deleteNotificationChannel(channel) }
        }
        e.apply()
        ChatNotifs.version.value++
    }

    private fun moveSnooze(context: Context, src: String, dst: String) {
        val raw = context.prefs("mosaik_snooze").getString(src, null) ?: return
        val o = runCatching { JSONObject(raw) }.getOrNull()
        val at = o?.optLong("at", 0L) ?: 0L
        if (at > System.currentTimeMillis() && SnoozeStore.wakeAt(context, dst) == null) {
            SnoozeStore.snooze(context, dst, o?.optString("name").orEmpty(), at)
        }
        SnoozeStore.unsnooze(context, src)
    }

    private fun replaceInJsonArray(p: SharedPreferences, key: String, src: String, dst: String, changed: () -> Unit) {
        val a = runCatching { JSONArray(p.getString(key, null) ?: return) }.getOrNull() ?: return
        val list = (0 until a.length()).map { a.optString(it) }
        if (src !in list) return
        p.edit().putString(key, JSONArray(list.map { if (it == src) dst else it }.distinct()).toString()).apply()
        changed()
    }

    /** Folders: the kept chat keeps its own choice for a folder (in, or taken out), and gets the other's for the rest. */
    private fun moveFolders(p: SharedPreferences, src: String, dst: String) {
        val obj = runCatching { JSONObject(p.getString("room_folders", null) ?: return) }.getOrNull() ?: return
        val from = obj.optJSONArray(src) ?: return
        val own = obj.optJSONArray(dst)?.let { a -> (0 until a.length()).map { a.optString(it) } }.orEmpty()
        val decided = own.map { it.removePrefix("-") }.toSet()
        val added = (0 until from.length()).map { from.optString(it) }.filter { it.isNotBlank() && it.removePrefix("-") !in decided }
        obj.remove(src)
        val next = (own + added).distinct()
        if (next.isNotEmpty()) obj.put(dst, JSONArray(next))
        p.edit().putString("room_folders", obj.toString()).apply()
    }

    /** The statistics' chats left out. */
    private fun moveStatsFilter(p: SharedPreferences, src: String, dst: String) {
        val o = runCatching { JSONObject(p.getString("filter", null) ?: return) }.getOrNull() ?: return
        val a = o.optJSONArray("rooms") ?: return
        val list = (0 until a.length()).map { a.optString(it) }
        if (src !in list) return
        o.put("rooms", JSONArray(list.map { if (it == src) dst else it }.distinct()))
        p.edit().putString("filter", o.toString()).apply()
        StatsFilter.version.value++
    }
}
