package app.omnichat

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import androidx.compose.ui.graphics.asAndroidBitmap
import android.content.Intent
import android.content.pm.ShortcutInfo
import android.content.pm.ShortcutManager
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.Settings
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONArray
import org.json.JSONObject
import java.util.Calendar

/**
 * Local-first inbox tools, stored only on this phone (SharedPreferences, never sent anywhere):
 * - Persistent drafts per chat
 * - Conversation snooze (hide until a chosen time, wake with notification)
 * - Custom inbox folders + Low-Priority inbox
 * - Unified contacts (link chats across networks for 1-tap switching)
 * - Android Direct Share shortcuts & battery exemption helper
 */

object Drafts {
    private const val FILE = "mosaik_drafts"
    val version = MutableStateFlow(0)

    private fun prefs(context: Context) = context.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    // Kept encrypted with the phone's data key (DataKey); one that can't be opened now reads as
    // empty but stays saved.
    fun get(context: Context, roomId: String): String =
        prefs(context).getString(roomId, null)?.let { DataKey.open(context, it) }.orEmpty()

    fun set(context: Context, roomId: String, text: String) {
        val clean = text.trimEnd()
        val p = prefs(context)
        val prev = get(context, roomId)
        if (prev == clean) return
        if (clean.isBlank()) p.edit().remove(roomId).apply()
        else p.edit().putString(roomId, DataKey.seal(context, clean)).apply()
        version.value += 1
    }

    fun clear(context: Context, roomId: String) = set(context, roomId, "")

    fun all(context: Context): Map<String, String> =
        prefs(context).all.mapNotNull { (k, v) -> (v as? String)?.let { DataKey.open(context, it) }?.takeIf { it.isNotBlank() }?.let { k to it } }.toMap()

    /** Drafts older versions kept in the clear: encrypted once the data key is there. */
    fun sealAll(context: Context) = DataKey.sealPlain(context, prefs(context)) { true }
}

data class SnoozeEntry(val roomId: String, val wakeAtMs: Long, val roomName: String)

object SnoozeStore {
    private const val FILE = "mosaik_snooze"
    const val EXTRA_ROOM = "snooze_room"
    const val EXTRA_NAME = "snooze_name"
    val version = MutableStateFlow(0)

    private fun prefs(context: Context) = context.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    fun snooze(context: Context, roomId: String, roomName: String, wakeAtMs: Long) {
        val obj = JSONObject().put("at", wakeAtMs).put("name", roomName)
        prefs(context).edit().putString(roomId, obj.toString()).apply()
        scheduleAlarm(context, roomId, roomName, wakeAtMs)
        version.value += 1
    }

    fun unsnooze(context: Context, roomId: String) {
        prefs(context).edit().remove(roomId).apply()
        cancelAlarm(context, roomId)
        version.value += 1
    }

    fun wakeAt(context: Context, roomId: String): Long? {
        val raw = prefs(context).getString(roomId, null) ?: return null
        val at = runCatching { JSONObject(raw).optLong("at", 0L) }.getOrDefault(0L)
        if (at <= System.currentTimeMillis()) {
            prefs(context).edit().remove(roomId).apply()
            return null
        }
        return at
    }

    fun activeRooms(context: Context): Map<String, SnoozeEntry> {
        val now = System.currentTimeMillis()
        val p = prefs(context)
        val out = LinkedHashMap<String, SnoozeEntry>()
        val expired = mutableListOf<String>()
        p.all.forEach { (k, v) ->
            val raw = v as? String ?: return@forEach
            val obj = runCatching { JSONObject(raw) }.getOrNull() ?: return@forEach
            val at = obj.optLong("at", 0L)
            if (at <= now) expired += k
            else out[k] = SnoozeEntry(k, at, obj.optString("name"))
        }
        if (expired.isNotEmpty()) {
            p.edit().apply { expired.forEach(::remove) }.apply()
        }
        return out
    }

    /** After a reboot or an update (alarms are lost then): sets the alarms of the snoozed chats again. */
    fun rearm(context: Context) {
        activeRooms(context).values.forEach { scheduleAlarm(context, it.roomId, it.roomName, it.wakeAtMs) }
    }

    fun presets(): List<Pair<String, Long>> {
        val now = System.currentTimeMillis()
        val tonight = Calendar.getInstance().apply {
            if (get(Calendar.HOUR_OF_DAY) >= 20) add(Calendar.DAY_OF_YEAR, 1)
            set(Calendar.HOUR_OF_DAY, 20); set(Calendar.MINUTE, 0); set(Calendar.SECOND, 0); set(Calendar.MILLISECOND, 0)
        }.timeInMillis
        val tomorrow = Calendar.getInstance().apply {
            add(Calendar.DAY_OF_YEAR, 1)
            set(Calendar.HOUR_OF_DAY, 9); set(Calendar.MINUTE, 0); set(Calendar.SECOND, 0); set(Calendar.MILLISECOND, 0)
        }.timeInMillis
        val nextWeek = Calendar.getInstance().apply {
            add(Calendar.DAY_OF_YEAR, 7)
            set(Calendar.HOUR_OF_DAY, 9); set(Calendar.MINUTE, 0); set(Calendar.SECOND, 0); set(Calendar.MILLISECOND, 0)
        }.timeInMillis
        return listOf(
            tr("In 1 hour") to (now + 3_600_000L),
            tr("In 3 hours") to (now + 3 * 3_600_000L),
            tr("Tonight (20:00)") to tonight,
            tr("Tomorrow (09:00)") to tomorrow,
            tr("Next week") to nextWeek,
        )
    }

    private fun pending(context: Context, roomId: String, roomName: String): PendingIntent {
        val i = Intent(context, SnoozeWakeReceiver::class.java)
            .putExtra(EXTRA_ROOM, roomId)
            .putExtra(EXTRA_NAME, roomName)
        return PendingIntent.getBroadcast(
            context, ("snooze:$roomId").hashCode(), i,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
    }

    private fun scheduleAlarm(context: Context, roomId: String, roomName: String, atMs: Long) {
        val am = context.getSystemService(AlarmManager::class.java) ?: return
        val pi = pending(context, roomId, roomName)
        val exact = Build.VERSION.SDK_INT < 31 || am.canScheduleExactAlarms()
        runCatching {
            if (exact) am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, atMs, pi)
            else am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, atMs, pi)
        }
    }

    private fun cancelAlarm(context: Context, roomId: String) {
        val am = context.getSystemService(AlarmManager::class.java) ?: return
        am.cancel(pending(context, roomId, ""))
    }
}

class SnoozeWakeReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val roomId = intent.getStringExtra(SnoozeStore.EXTRA_ROOM).orEmpty()
        if (roomId.isEmpty()) return
        // A locked chat is not named on the lock screen or in the shade.
        val name = intent.getStringExtra(SnoozeStore.EXTRA_NAME).orEmpty().takeUnless { Shield.isLocked(context, roomId) }.orEmpty().ifEmpty { tr("Chat") }
        SnoozeStore.unsnooze(context, roomId)
        EngineService.createChannels(context)
        val open = PendingIntent.getActivity(
            context, ("wake:$roomId").hashCode(),
            Intent(context, MainActivity::class.java).putExtra(MainActivity.EXTRA_ROOM, roomId)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val n = NotificationCompat.Builder(context, EngineService.CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setContentTitle(name)
            .setContentText(tr("Snoozed conversation is back"))
            .setContentIntent(open)
            .setAutoCancel(true)
            .build()
        runCatching { NotificationManagerCompat.from(context).notify(("wake:$roomId").hashCode(), n) }
    }
}

object FolderStore {
    private const val FILE = "mosaik_folders"
    private const val KEY_FOLDERS = "folders"
    private const val KEY_LOW = "low_priority"
    private const val KEY_MAP = "room_folders"
    val version = MutableStateFlow(0)

    private fun prefs(context: Context) = context.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    fun folders(context: Context): List<String> {
        val raw = prefs(context).getString(KEY_FOLDERS, null) ?: return emptyList()
        return runCatching {
            val arr = JSONArray(raw)
            (0 until arr.length()).map { arr.optString(it) }.filter { it.isNotBlank() }
        }.getOrDefault(emptyList())
    }

    fun addFolder(context: Context, name: String) {
        val clean = name.trim()
        if (clean.isEmpty()) return
        val list = folders(context).toMutableList()
        if (list.any { it.equals(clean, ignoreCase = true) }) return
        list.add(clean)
        prefs(context).edit().putString(KEY_FOLDERS, JSONArray(list).toString()).apply()
        version.value += 1
    }

    fun deleteFolder(context: Context, name: String) {
        val list = folders(context).filterNot { it == name }
        val map = loadMap(context)
        map.values.forEach { it.remove(name); it.remove("-$name") }
        saveMap(context, map)
        prefs(context).edit().putString(KEY_FOLDERS, JSONArray(list).toString()).remove(KEY_INFO + name).apply()
        version.value += 1
    }

    /** False when another folder has that name. */
    fun renameFolder(context: Context, from: String, to: String): Boolean {
        val clean = to.trim()
        if (clean.isEmpty()) return false
        if (clean == from) return true
        val list = folders(context)
        if (list.any { it != from && it.equals(clean, ignoreCase = true) }) return false
        val map = loadMap(context)
        map.values.forEach { if (it.remove(from)) it.add(clean); if (it.remove("-$from")) it.add("-$clean") }
        saveMap(context, map)
        val info = prefs(context).getString(KEY_INFO + from, null)
        prefs(context).edit().putString(KEY_FOLDERS, JSONArray(list.map { if (it == from) clean else it }).toString())
            .remove(KEY_INFO + from).apply { if (info != null) putString(KEY_INFO + clean, info) }.apply()
        version.value += 1
        return true
    }

    /** Puts a folder one place up (-1) or down (+1). */
    fun moveFolder(context: Context, name: String, by: Int) {
        val list = folders(context).toMutableList()
        val at = list.indexOf(name)
        val to = at + by
        if (at < 0 || to !in list.indices) return
        list.add(to, list.removeAt(at))
        prefs(context).edit().putString(KEY_FOLDERS, JSONArray(list).toString()).apply()
        version.value += 1
    }

    /** How a folder looks and what goes in by itself. */
    data class Info(
        val emoji: String = "📁", val color: Long = 0xFF5E5CE6,
        /** Shown in the bar over the chat list. */
        val inBar: Boolean = true,
        /** Its chats show only in the folder, not in the list of all chats. */
        val apart: Boolean = false,
        // What goes in by itself ("" or empty: that condition doesn't count).
        val networks: Set<String> = emptySet(), val kind: String = "", val words: String = "",
    ) {
        val hasRule get() = networks.isNotEmpty() || kind.isNotEmpty() || words.isNotBlank()

        fun takes(r: Room): Boolean {
            if (!hasRule || r.request || r.server.isNotEmpty()) return false
            if (networks.isNotEmpty() && r.network !in networks) return false
            if (kind == "dm" && !r.isDm || kind == "group" && r.isDm) return false
            val w = words.split(',').map { it.trim() }.filter { it.isNotEmpty() }
            return w.isEmpty() || w.any { r.name.contains(it, ignoreCase = true) }
        }
    }

    private const val KEY_INFO = "info:"

    fun info(context: Context, name: String): Info {
        val o = prefs(context).getString(KEY_INFO + name, null)?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return Info()
        return Info(
            o.optString("emoji", "📁"), o.optLong("color", 0xFF5E5CE6), o.optBoolean("bar", true), o.optBoolean("apart"),
            o.optString("networks").split(',').filter { it.isNotEmpty() }.toSet(), o.optString("kind"), o.optString("words"),
        )
    }

    fun setInfo(context: Context, name: String, i: Info) {
        val o = JSONObject().put("emoji", i.emoji).put("color", i.color).put("bar", i.inBar).put("apart", i.apart)
            .put("networks", i.networks.joinToString(",")).put("kind", i.kind).put("words", i.words)
        prefs(context).edit().putString(KEY_INFO + name, o.toString()).apply()
        version.value += 1
    }

    fun foldersOf(context: Context, roomId: String): Set<String> = loadMap(context)[roomId].orEmpty().filterNotTo(mutableSetOf()) { it.startsWith("-") }

    /** Chats put in the folder by hand. */
    fun roomsIn(context: Context, folder: String): Set<String> =
        loadMap(context).filterValues { folder in it }.keys

    /** The folder's chats among [rooms]: put there by hand or by its rule, less those taken out. */
    fun members(context: Context, folder: String, rooms: List<Room>): List<Room> {
        val map = loadMap(context)
        val info = info(context, folder)
        return rooms.filter { r ->
            val own = map[r.id].orEmpty()
            folder in own || "-$folder" !in own && info.takes(r)
        }
    }

    /** The chats kept out of the list of all chats. */
    fun apart(context: Context, rooms: List<Room>): Set<String> =
        folders(context).filter { info(context, it).apart }.flatMapTo(mutableSetOf()) { f -> members(context, f, rooms).map { it.id } }

    fun setRoomInFolder(context: Context, roomId: String, folder: String, on: Boolean) = setRoomsInFolder(context, listOf(roomId), folder, on)

    fun setRoomsInFolder(context: Context, rooms: Collection<String>, folder: String, on: Boolean) {
        val map = loadMap(context)
        val ruled = info(context, folder).hasRule
        rooms.forEach { id ->
            val set = map.getOrPut(id) { mutableSetOf() }
            if (on) { set.add(folder); set.remove("-$folder") }
            // A chat the rule would put back is remembered as taken out ("-").
            else { set.remove(folder); if (ruled) set.add("-$folder") }
            if (set.isEmpty()) map.remove(id)
        }
        saveMap(context, map)
        version.value += 1
    }

    fun lowPriorityRooms(context: Context): Set<String> =
        prefs(context).getStringSet(KEY_LOW, emptySet()).orEmpty()

    fun isLowPriority(context: Context, roomId: String): Boolean = roomId in lowPriorityRooms(context)

    fun setLowPriority(context: Context, roomId: String, on: Boolean) {
        val set = lowPriorityRooms(context).toMutableSet()
        if (on) set.add(roomId) else set.remove(roomId)
        prefs(context).edit().putStringSet(KEY_LOW, set).apply()
        version.value += 1
    }

    private fun loadMap(context: Context): MutableMap<String, MutableSet<String>> {
        val raw = prefs(context).getString(KEY_MAP, null) ?: return mutableMapOf()
        val obj = runCatching { JSONObject(raw) }.getOrNull() ?: return mutableMapOf()
        val out = mutableMapOf<String, MutableSet<String>>()
        obj.keys().forEach { k ->
            val arr = obj.optJSONArray(k) ?: return@forEach
            val s = (0 until arr.length()).map { arr.optString(it) }.filter { it.isNotBlank() }.toMutableSet()
            if (s.isNotEmpty()) out[k] = s
        }
        return out
    }

    private fun saveMap(context: Context, map: Map<String, Set<String>>) {
        val obj = JSONObject()
        map.forEach { (k, v) -> if (v.isNotEmpty()) obj.put(k, JSONArray(v.toList())) }
        prefs(context).edit().putString(KEY_MAP, obj.toString()).apply()
    }
}

/**
 * Links conversations belonging to the same person across different networks (unified contacts).
 * Manual links are persisted; exact-name DMs on other networks are also suggested automatically.
 * What the user decided wins over that guess: a chat linked by hand to someone else is never
 * guessed for this person, and a chat taken off a person's card ("apart") stays off it.
 * Kept by room ID: a merged chat's links follow it (RoomMerges), and a chat missing from the
 * list for a while (a sync under way) keeps its links.
 */
object UnifiedContacts {
    private const val FILE = "mosaik_unified_contacts"
    private const val KEY_GROUPS = "groups"
    /** Pairs of chats the user said are not the same person: [[a, b], …]. */
    private const val KEY_APART = "apart"
    val version = MutableStateFlow(0)

    private fun prefs(context: Context) = context.getSharedPreferences(FILE, Context.MODE_PRIVATE)

    private fun loadGroups(context: Context): MutableList<MutableSet<String>> = loadSets(context, KEY_GROUPS)

    private fun loadSets(context: Context, key: String): MutableList<MutableSet<String>> {
        val raw = prefs(context).getString(key, null) ?: return mutableListOf()
        val arr = runCatching { JSONArray(raw) }.getOrNull() ?: return mutableListOf()
        val out = mutableListOf<MutableSet<String>>()
        for (i in 0 until arr.length()) {
            val g = arr.optJSONArray(i) ?: continue
            val set = (0 until g.length()).map { g.optString(it) }.filter { it.isNotBlank() }.toMutableSet()
            if (set.size >= 2) out.add(set)
        }
        return out
    }

    private fun sets(list: List<Set<String>>) = JSONArray().also { arr -> list.filter { it.size >= 2 }.forEach { arr.put(JSONArray(it.toList())) } }.toString()

    private fun saveGroups(context: Context, groups: List<Set<String>>) {
        prefs(context).edit().putString(KEY_GROUPS, sets(groups)).apply()
        version.value += 1
    }

    private fun apart(context: Context): MutableList<MutableSet<String>> = loadSets(context, KEY_APART)

    @Synchronized
    fun link(context: Context, roomA: String, roomB: String) {
        if (roomA == roomB || roomA.isBlank() || roomB.isBlank()) return
        val groups = loadGroups(context)
        val idxA = groups.indexOfFirst { roomA in it }
        val idxB = groups.indexOfFirst { roomB in it }
        when {
            idxA >= 0 && idxB >= 0 && idxA != idxB -> {
                groups[idxA].addAll(groups[idxB])
                groups.removeAt(idxB)
            }
            idxA >= 0 -> groups[idxA].add(roomB)
            idxB >= 0 -> groups[idxB].add(roomA)
            else -> groups.add(mutableSetOf(roomA, roomB))
        }
        // Linked by hand: no longer "not the same person" with anyone of the group.
        val group = groups.first { roomA in it }
        val keep = apart(context).filterNot { p -> p.all { it in group } }
        prefs(context).edit().putString(KEY_APART, sets(keep)).apply()
        saveGroups(context, groups)
    }

    /** Takes [roomId] out of its person's linked chats. */
    @Synchronized
    fun unlink(context: Context, roomId: String) {
        val groups = loadGroups(context)
        groups.forEach { it.remove(roomId) }
        saveGroups(context, groups)
    }

    /**
     * Takes [other] off the card of the person [room] belongs to, whether it was linked by hand
     * or found by its name: it isn't guessed for them again.
     */
    @Synchronized
    fun separate(context: Context, room: String, other: String) {
        val groups = loadGroups(context)
        val person = (groups.firstOrNull { room in it }.orEmpty() + room) - other
        groups.forEach { if (room in it) it.remove(other) }
        val pairs = apart(context)
        person.forEach { r -> if (pairs.none { r in it && other in it }) pairs.add(mutableSetOf(r, other)) }
        prefs(context).edit().putString(KEY_APART, sets(pairs)).apply()
        saveGroups(context, groups)
    }

    fun linkedIds(context: Context, roomId: String): Set<String> =
        loadGroups(context).firstOrNull { roomId in it }?.filterNot { it == roomId }?.toSet().orEmpty()

    /** A chat that moved to another room ID (two chats the engine made one): its links follow it. */
    @Synchronized
    fun moveRoom(context: Context, src: String, dst: String) {
        if (src == dst) return
        val p = prefs(context)
        if (p.getString(KEY_GROUPS, null)?.contains(src) != true && p.getString(KEY_APART, null)?.contains(src) != true) return
        // Two groups the merged chat was in become one person.
        val groups = loadGroups(context).map { g -> g.map { if (it == src) dst else it }.toMutableSet() }.toMutableList()
        val withDst = groups.filter { dst in it }
        if (withDst.size > 1) {
            groups.removeAll(withDst)
            groups.add(withDst.flatten().toMutableSet())
        }
        val pairs = apart(context).map { g -> g.map { if (it == src) dst else it }.toMutableSet() }.distinct()
        p.edit().putString(KEY_APART, sets(pairs)).apply()
        saveGroups(context, groups)
    }

    /**
     * All rooms belonging to the same person as [room]: manually linked chats plus exact-name
     * 1:1 chats on other networks so users can jump between WhatsApp / Instagram / Snapchat in 1 tap.
     * A chat linked by hand to another person, or taken off this one's card, is not guessed.
     */
    fun siblingsFor(context: Context, room: Room, allRooms: List<Room>): List<Room> {
        val groups = loadGroups(context)
        val manual = groups.firstOrNull { room.id in it }.orEmpty()
        val person = manual + room.id
        val apart = apart(context)
        val norm = room.name.trim().lowercase()
        fun guessed(other: Room) = room.isDm && other.isDm && norm.length >= 2 && other.network != room.network &&
            other.name.trim().lowercase() == norm &&
            groups.none { other.id in it && room.id !in it } &&
            apart.none { p -> other.id in p && p.any { it in person } }
        return allRooms.filter { other -> other.id != room.id && (other.id in manual || guessed(other)) }.sortedBy { it.network }
    }
}

/** Publishes recent conversations as Android dynamic shortcuts for launcher & Direct Share. */
object DirectShare {
    /** Asks the launcher to put a chat on the home screen; false when it can't. A locked chat shows no photo. */
    suspend fun pin(context: Context, repo: Repo, roomId: String): Boolean {
        val sm = context.getSystemService(ShortcutManager::class.java) ?: return false
        if (!sm.isRequestPinShortcutSupported) return false
        val r = repo.room(roomId) ?: return false
        val name = r.calledName(context)
        val icon = chatIcon(context, repo, r)
        val intent = Intent(context, MainActivity::class.java).setAction(Intent.ACTION_VIEW).putExtra(MainActivity.EXTRA_ROOM, roomId)
        val info = ShortcutInfo.Builder(context, "pin_$roomId").setShortLabel(name.ifBlank { "Mosaik" }.take(24)).setIcon(icon).setIntent(intent).build()
        return sm.requestPinShortcut(info, null)
    }

    /** A chat's icon for the launcher: its photo, or Mosaik's icon (never Android's blank one).
     *  A locked chat shows no photo. */
    private suspend fun chatIcon(context: Context, repo: Repo, r: Room): android.graphics.drawable.Icon {
        val photo = if (r.avatar.isEmpty() || Shield.isLocked(context, r.id)) null else runCatching { repo.mediaPath(r.avatar)?.let { app.omnichat.ui.loadBitmap(it, 256) } }.getOrNull()?.asAndroidBitmap()
        return if (photo == null) android.graphics.drawable.Icon.createWithResource(context, R.mipmap.ic_launcher) else {
            // An adaptive icon shows its middle two thirds.
            val side = 432
            val out = android.graphics.Bitmap.createBitmap(side, side, android.graphics.Bitmap.Config.ARGB_8888)
            val c = android.graphics.Canvas(out)
            c.drawColor(android.graphics.Color.WHITE)
            val cut = minOf(photo.width, photo.height)
            val src = android.graphics.Rect((photo.width - cut) / 2, (photo.height - cut) / 2, (photo.width + cut) / 2, (photo.height + cut) / 2)
            val soft = photo.copy(android.graphics.Bitmap.Config.ARGB_8888, false)
            c.drawBitmap(soft, src, android.graphics.Rect(0, 0, side, side), android.graphics.Paint(android.graphics.Paint.FILTER_BITMAP_FLAG))
            android.graphics.drawable.Icon.createWithAdaptiveBitmap(out)
        }
    }

    suspend fun publishShortcuts(context: Context, repo: Repo, rooms: List<Room>) {
        runCatching {
            val sm = context.getSystemService(ShortcutManager::class.java) ?: return
            // A locked chat is never named on the home screen (the launcher shows these to anyone).
            val top = rooms.filter { it.inAll && !it.archived && it.name.isNotBlank() && !Shield.isLocked(context, it.id) }.take(4)
            val shortcuts = top.mapIndexed { idx, r ->
                val intent = Intent(context, MainActivity::class.java)
                    .setAction(Intent.ACTION_VIEW)
                    .putExtra(MainActivity.EXTRA_ROOM, r.id)
                ShortcutInfo.Builder(context, "room_${r.id.hashCode()}")
                    .setShortLabel(r.name.take(24))
                    // Without one, the launcher showed Android's blank icon beside each chat.
                    .setIcon(chatIcon(context, repo, r))
                    .setLongLabel("${r.name} (${Networks.name(r.network)})")
                    .setRank(idx)
                    .setIntent(intent)
                    .build()
            }
            sm.dynamicShortcuts = shortcuts
        }
    }
}

/** Battery optimization check so Android (Samsung/Xiaomi) doesn't kill the background engine. */
object BatteryGuide {
    private const val PREF_DISMISSED = "battery_tip_dismissed"

    fun isIgnoringOptimizations(context: Context): Boolean {
        val pm = context.getSystemService(PowerManager::class.java) ?: return true
        return pm.isIgnoringBatteryOptimizations(context.packageName)
    }

    fun dismissed(context: Context): Boolean =
        context.getSharedPreferences("settings", Context.MODE_PRIVATE).getBoolean(PREF_DISMISSED, false)

    fun setDismissed(context: Context, on: Boolean) {
        context.getSharedPreferences("settings", Context.MODE_PRIVATE).edit().putBoolean(PREF_DISMISSED, on).apply()
    }

    fun requestExemption(context: Context) {
        runCatching {
            context.startActivity(
                Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS)
                    .setData(Uri.parse("package:${context.packageName}"))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
        }.onFailure {
            runCatching {
                context.startActivity(
                    Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                )
            }
        }
    }
}
