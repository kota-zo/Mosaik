package app.omnichat

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONObject
import java.util.Calendar

/**
 * Focus modes made by the user ("Work", "Home"…): while one is on, notifications come quietly
 * (no sound, no vibration, no pop-up), except from the chats allowed to break through in that
 * mode; calls ring only from them, and only if the mode lets their calls through.
 *
 * A mode is turned on by hand (until turned off) or by its schedule. Turning off a mode its
 * schedule turned on keeps it off until that period ends. Kept on this phone only.
 */
object Focus {
    private const val FILE = "mosaik_focus"
    val version = MutableStateFlow(0)

    /** One focus mode. [schedule]: on by itself on [days] (1 Monday … 7 Sunday) from [from] to [to] (minutes of the day). */
    data class Mode(
        val id: String,
        val name: String,
        val emoji: String,
        /** Chats allowed to notify (their person's other linked chats too). */
        val allowed: Set<String> = emptySet(),
        /** Calls from the allowed chats ring. */
        val calls: Boolean = true,
        /** Groups notify as usual. */
        val groups: Boolean = false,
        val schedule: Boolean = false,
        val days: Set<Int> = setOf(1, 2, 3, 4, 5),
        val from: Int = 9 * 60,
        val to: Int = 18 * 60,
    )

    /** The icons a mode can have. */
    val emojis = listOf("🎯", "💼", "🏠", "🌙", "📚", "🏋️", "🚗", "🎮", "🧘", "❤️", "✈️", "🍽️")

    private fun prefs(context: Context) = context.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    fun modes(context: Context): List<Mode> {
        val a = runCatching { JSONArray(prefs(context).getString("modes", null) ?: return emptyList()) }.getOrNull() ?: return emptyList()
        return (0 until a.length()).mapNotNull { a.optJSONObject(it)?.let(::read) }
    }

    private fun read(o: JSONObject) = Mode(
        id = o.optString("id"),
        name = o.optString("name"),
        emoji = o.optString("emoji", "🎯"),
        allowed = o.optJSONArray("allowed").strings().toSet(),
        calls = o.optBoolean("calls", true),
        groups = o.optBoolean("groups", false),
        schedule = o.optBoolean("schedule", false),
        days = o.optJSONArray("days")?.let { d -> (0 until d.length()).map { d.optInt(it) }.toSet() } ?: setOf(1, 2, 3, 4, 5),
        from = o.optInt("from", 9 * 60),
        to = o.optInt("to", 18 * 60),
    )

    private fun JSONArray?.strings(): List<String> = if (this == null) emptyList() else (0 until length()).map { optString(it) }.filter { it.isNotBlank() }

    private fun write(m: Mode) = JSONObject().put("id", m.id).put("name", m.name).put("emoji", m.emoji)
        .put("allowed", JSONArray(m.allowed.toList())).put("calls", m.calls).put("groups", m.groups)
        .put("schedule", m.schedule).put("days", JSONArray(m.days.sorted())).put("from", m.from).put("to", m.to)

    private fun saveAll(context: Context, list: List<Mode>) {
        prefs(context).edit().putString("modes", JSONArray(list.map(::write)).toString()).apply()
        changed(context)
    }

    /** Adds or replaces a mode (by its id). */
    @Synchronized
    fun save(context: Context, m: Mode) {
        val list = modes(context).toMutableList()
        val i = list.indexOfFirst { it.id == m.id }
        if (i >= 0) list[i] = m else list.add(m)
        saveAll(context, list)
    }

    @Synchronized
    fun delete(context: Context, id: String) {
        val p = prefs(context)
        if (p.getString("on", "") == id) p.edit().remove("on").apply()
        if (p.getString("last", "") == id) p.edit().remove("last").apply()
        saveAll(context, modes(context).filterNot { it.id == id })
    }

    fun newId() = "f" + System.currentTimeMillis().toString(36)

    /** The mode on now (by hand, else by its schedule), or null. */
    fun active(context: Context, now: Long = System.currentTimeMillis()): Mode? {
        val p = prefs(context)
        val list = modes(context)
        p.getString("on", null)?.let { id -> list.firstOrNull { it.id == id }?.let { return it } }
        val skip = p.getString("skip", "").orEmpty()
        return list.firstOrNull { m -> m.schedule && periodEnd(m, now)?.let { end -> skip != "${m.id}@$end" } == true }
    }

    /** The mode the Quick Settings tile turns on: the last one used, else the first. */
    fun last(context: Context): Mode? {
        val list = modes(context)
        val id = prefs(context).getString("last", null)
        return list.firstOrNull { it.id == id } ?: list.firstOrNull()
    }

    /** Turns a mode on by hand (another one goes off), or off. */
    @Synchronized
    fun set(context: Context, id: String, on: Boolean, now: Long = System.currentTimeMillis()) {
        val p = prefs(context)
        val m = modes(context).firstOrNull { it.id == id } ?: return
        val e = p.edit().putString("last", id)
        if (on) e.putString("on", id).remove("skip")
        else {
            if (p.getString("on", null) == id) e.remove("on")
            // On by its schedule: off until this period ends.
            periodEnd(m, now)?.let { e.putString("skip", "${m.id}@$it") }
        }
        e.apply()
        changed(context)
    }

    /** The tile: the mode on goes off; none on, the last one used comes on. */
    fun toggle(context: Context) {
        val a = active(context)
        if (a != null) set(context, a.id, false) else last(context)?.let { set(context, it.id, true) }
    }

    /**
     * When the schedule period [now] is in ends (ms), or null when not in one. A period may run
     * past midnight (22:00 → 07:00): it belongs to the day it started.
     */
    internal fun periodEnd(m: Mode, now: Long): Long? {
        if (!m.schedule || m.days.isEmpty()) return null
        val c = Calendar.getInstance().apply { timeInMillis = now }
        val minute = c.get(Calendar.HOUR_OF_DAY) * 60 + c.get(Calendar.MINUTE)
        fun dayOf(cal: Calendar) = (cal.get(Calendar.DAY_OF_WEEK) + 5) % 7 + 1 // Monday 1 … Sunday 7
        fun at(cal: Calendar, dayShift: Int, min: Int): Long = (cal.clone() as Calendar).apply {
            add(Calendar.DAY_OF_YEAR, dayShift)
            set(Calendar.HOUR_OF_DAY, min / 60); set(Calendar.MINUTE, min % 60); set(Calendar.SECOND, 0); set(Calendar.MILLISECOND, 0)
        }.timeInMillis
        val today = dayOf(c)
        val yesterday = (today + 5) % 7 + 1
        return when {
            m.from == m.to -> if (today in m.days) at(c, 1, 0) else null // all day
            m.from < m.to -> if (today in m.days && minute >= m.from && minute < m.to) at(c, 0, m.to) else null
            today in m.days && minute >= m.from -> at(c, 1, m.to)
            yesterday in m.days && minute < m.to -> at(c, 0, m.to)
            else -> null
        }
    }

    /** Whether a chat's notification comes as usual (true), or quietly because of the mode on. */
    fun lets(context: Context, room: Room, allRooms: List<Room>): Boolean {
        val m = active(context) ?: return true
        if (!room.isDm && m.groups) return true
        return allowed(context, m, room, allRooms)
    }

    /** Whether a call rings in the mode on. The call says only its network and name: it is the chat with that name. */
    fun letsCall(context: Context, network: String, name: String, rooms: List<Room>): Boolean {
        val m = active(context) ?: return true
        if (!m.calls) return false
        val n = name.trim().lowercase()
        if (n.isEmpty()) return false
        return rooms.any { r ->
            r.network == network && r.isDm && (r.name.trim().lowercase() == n || r.calledName(context).trim().lowercase() == n) &&
                allowed(context, m, r, rooms)
        }
    }

    private fun allowed(context: Context, m: Mode, room: Room, allRooms: List<Room>): Boolean {
        if (room.id in m.allowed) return true
        // The person's other chats (linked on their card) count as them.
        if (UnifiedContacts.linkedIds(context, room.id).any { it in m.allowed }) return true
        return room.isDm && UnifiedContacts.siblingsFor(context, room, allRooms).any { it.id in m.allowed }
    }

    /** A chat that moved to another room ID: its place in the modes follows it. */
    @Synchronized
    fun moveRoom(context: Context, src: String, dst: String) {
        val list = modes(context)
        if (list.none { src in it.allowed }) return
        saveAll(context, list.map { if (src in it.allowed) it.copy(allowed = it.allowed - src + dst) else it })
    }

    private fun changed(context: Context) {
        version.value++
        Tiles.refresh(context)
    }
}
