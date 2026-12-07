package app.omnichat

import android.content.Context
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/** The name to write to someone with: the one the user gave the chat, else its own. */
fun Room.calledName(context: Context): String = Prefs.customChatName(context, id).ifEmpty { name }

/** Fills a text meant for several people: {first} and {name} (also {prénom}, {prenom}, {nom}). */
fun personalise(text: String, name: String): String {
    // "Dr Marie Curie 🧪" → "Marie": the first word that is a name, without emoji.
    val words = name.split(' ', '_').map { w -> w.trim { !it.isLetterOrDigit() } }.filter { it.any(Char::isLetter) }
    val first = words.firstOrNull() ?: name.trim()
    return text.replace(Regex("""\{(first|prénom|prenom)\}""", RegexOption.IGNORE_CASE), Regex.escapeReplacement(first))
        .replace(Regex("""\{(name|nom)\}""", RegexOption.IGNORE_CASE), Regex.escapeReplacement(name.trim()))
}

/** Texts kept to answer quickly: "/" and the start of their shortcut in a chat's field. Plus, kept by the engine. */
object QuickReplies {
    data class Reply(val shortcut: String, val text: String)

    val version = MutableStateFlow(0)
    @Volatile private var cache: List<Reply> = emptyList()

    /** Reads them from the engine again (none without the plan). */
    fun reload() {
        cache = PaidStore.items("quick_replies").map { (k, v) -> Reply(k, v) }
        version.value++
    }

    fun all(@Suppress("UNUSED_PARAMETER") context: Context): List<Reply> = cache

    /** Adds or replaces ([was]: the shortcut it had). False when the shortcut is another's (or without the plan). */
    fun save(context: Context, was: String, reply: Reply): Boolean {
        val list = all(context).toMutableList()
        if (list.any { it.shortcut.equals(reply.shortcut, ignoreCase = true) && it.shortcut != was }) return false
        val at = list.indexOfFirst { it.shortcut == was }
        if (at >= 0) list[at] = reply else list += reply
        return write(list)
    }

    fun remove(context: Context, shortcut: String) { write(all(context).filterNot { it.shortcut == shortcut }) }

    private fun write(list: List<Reply>): Boolean {
        val ok = PaidStore.putAll("quick_replies", list.associate { it.shortcut to it.text })
        if (ok) { cache = list; version.value++ }
        return ok
    }

    /** The replies that go with what is being typed ("/bon" → "bonjour"), none when it isn't one. */
    fun matching(context: Context, draft: String): List<Reply> {
        if (!draft.startsWith('/') || draft.contains('\n')) return emptyList()
        val q = draft.drop(1).trim()
        return all(context).filter { it.shortcut.startsWith(q, ignoreCase = true) || q.length >= 2 && it.text.contains(q, ignoreCase = true) }.take(5)
    }
}

/** What the user keeps about a chat's person: a note, and for work a status and how to reach them. Premium, kept by the engine, on this phone only. */
object ContactNotes {
    /** Where a person stands ("" for someone who is no client). */
    val statuses = listOf("", "lead", "talks", "client", "done")
    data class Card(
        val note: String = "", val status: String = "", val company: String = "", val email: String = "", val phone: String = "",
        val address: String = "", val value: String = "",
    ) {
        val empty get() = this == Card()
    }

    val version = MutableStateFlow(0)
    @Volatile private var cache: Map<String, Card> = emptyMap()

    /** Reads them from the engine again (none without the plan). */
    fun reload() {
        cache = PaidStore.items("cards").mapNotNull { (k, v) -> runCatching { k to parse(JSONObject(v)) }.getOrNull() }.toMap()
        version.value++
    }

    fun of(@Suppress("UNUSED_PARAMETER") context: Context, roomId: String): Card = cache[roomId] ?: Card()

    private fun parse(o: JSONObject) = Card(
        o.optString("note"), o.optString("status"), o.optString("company"), o.optString("email"), o.optString("phone"), o.optString("address"), o.optString("value"),
    )

    /** False without the plan (the engine refused). */
    fun set(@Suppress("UNUSED_PARAMETER") context: Context, roomId: String, c: Card): Boolean {
        val o = JSONObject().put("note", c.note).put("status", c.status).put("company", c.company).put("email", c.email).put("phone", c.phone).put("address", c.address).put("value", c.value)
        val ok = PaidStore.put("cards", roomId, if (c.empty) "" else o.toString())
        if (ok) { cache = if (c.empty) cache - roomId else cache + (roomId to c); version.value++ }
        return ok
    }

    fun all(@Suppress("UNUSED_PARAMETER") context: Context): Map<String, Card> = cache

    /** Every card as a spreadsheet file (semicolons, so Excel opens it in columns in French). */
    suspend fun export(context: Context, rooms: List<Room>, folder: String = ""): File = withContext(Dispatchers.IO) {
        fun cell(s: String): String {
            // A cell that starts like a formula would run in a spreadsheet.
            val safe = if (s.isNotEmpty() && s[0] in "=+-@\t\r") "'$s" else s
            return "\"" + safe.replace("\"", "\"\"") + "\""
        }
        val folders = FolderStore.folders(context).associateWith { f -> FolderStore.members(context, f, rooms).map { it.id }.toSet() }
        val day = java.text.SimpleDateFormat("yyyy-MM-dd HH:mm", java.util.Locale.ROOT)
        val out = File(File(context.cacheDir, "export").apply { mkdirs() }, "mosaik-${if (folder.isEmpty()) "contacts" else folder.filter { it.isLetterOrDigit() || it == ' ' }.trim()}.csv")
        val head = listOf("Name", "Network", "Status", "Company", "Email", "Phone", "Address", "Value", "Folders", "Last message", "Note").joinToString(";") { cell(tr(it)) }
        val lines = rooms.map { r ->
            val c = of(context, r.id)
            listOf(
                r.calledName(context), Networks.name(r.network), statusName(c.status), c.company, c.email, c.phone, c.address, c.value,
                folders.filterValues { r.id in it }.keys.joinToString(", "), if (r.lastTs > 0) day.format(java.util.Date(r.lastTs)) else "", c.note,
            ).joinToString(";") { cell(it) }
        }
        // The mark at the start tells Excel the accents are UTF-8.
        out.writeText("\uFEFF" + (listOf(head) + lines).joinToString("\r\n"))
        out
    }
}

fun statusName(status: String): String = when (status) {
    "lead" -> tr("Prospect")
    "talks" -> tr("In discussion")
    "client" -> tr("Client")
    "done" -> tr("Closed")
    else -> tr("No status")
}

/** Answers by itself when the user is away, once per person and per half day. Off until switched on. */
object AwayMessage {
    data class Settings(
        val on: Boolean = false, val text: String = "",
        /** Minutes of the day the user works, when the message isn't sent (equal: sent at any time). */
        val from: Int = 9 * 60, val to: Int = 18 * 60, val workDays: Set<Int> = setOf(1, 2, 3, 4, 5),
        val networks: Set<String> = setOf("whatsapp"),
        /** Only the chats of this folder ("" for all). */
        val folder: String = "",
    )

    val version = MutableStateFlow(0)
    private fun prefs(context: Context) = context.getSharedPreferences("mosaik_away", Context.MODE_PRIVATE)

    fun settings(context: Context): Settings {
        val p = prefs(context)
        val d = Settings()
        return Settings(
            p.getBoolean("on", false), p.getString("text", "").orEmpty(), p.getInt("from", d.from), p.getInt("to", d.to),
            p.getString("days", null)?.split(',')?.mapNotNull { it.toIntOrNull() }?.toSet() ?: d.workDays,
            p.getString("networks", null)?.split(',')?.filter { it.isNotEmpty() }?.toSet() ?: d.networks, p.getString("folder", "").orEmpty(),
        )
    }

    fun save(context: Context, s: Settings) {
        prefs(context).edit().putBoolean("on", s.on).putString("text", s.text).putInt("from", s.from).putInt("to", s.to)
            .putString("days", s.workDays.joinToString(",")).putString("networks", s.networks.joinToString(",")).putString("folder", s.folder).apply()
        version.value++
    }

    /** Whether the user is away at [now] (outside their working hours). */
    fun away(s: Settings, now: java.util.Calendar = java.util.Calendar.getInstance()): Boolean {
        // Monday 1 … Sunday 7.
        val day = (now.get(java.util.Calendar.DAY_OF_WEEK) + 5) % 7 + 1
        return away(s, day, now.get(java.util.Calendar.HOUR_OF_DAY) * 60 + now.get(java.util.Calendar.MINUTE))
    }

    /**
     * Whether the user is away on [day] (Monday 1 … Sunday 7) at [at] (minutes of the day).
     * Hours over midnight (22:00–06:00) belong to the day they start: Saturday 02:00 is still
     * Friday night's work when Friday is a work day, and Monday 02:00 is not when Sunday isn't.
     */
    fun away(s: Settings, day: Int, at: Int): Boolean {
        if (s.from == s.to) return true
        val working = if (s.from < s.to) day in s.workDays && at in s.from until s.to
        else {
            val dayBefore = (day + 5) % 7 + 1
            (at >= s.from && day in s.workDays) || (at < s.to && dayBefore in s.workDays)
        }
        return !working
    }

    private const val AGAIN_MS = 12 * 3_600_000L

    /** New messages in a chat: answers if it should. */
    suspend fun onMessages(context: Context, repo: Repo, roomId: String, eventIds: List<String>) {
        val s = settings(context)
        if (!s.on || s.text.isBlank() || Premium.state.value.level < Premium.PREMIUM || !away(s)) return
        // The user is reading that very chat.
        if (Notifier.mainShown && Notifier.openRoom == roomId) return
        val room = repo.room(roomId) ?: return
        if (!room.isDm || room.request || room.archived || room.server.isNotEmpty() || room.network !in s.networks) return
        if (s.folder.isNotEmpty() && FolderStore.members(context, s.folder, listOf(room)).isEmpty()) return
        val p = prefs(context)
        val now = System.currentTimeMillis()
        if (now - p.getLong("sent:$roomId", 0) < AGAIN_MS) return
        val recent = repo.timeline(roomId, 0, 20)
        val fresh = recent.filter { it.id in eventIds }
        // Old messages arriving late (after a reconnection) get no answer, nor what is no message.
        if (fresh.none { !it.mine && now - it.ts < 120_000L && it.msgType in setOf("m.text", "m.image", "m.video", "m.audio", "m.file") }) return
        // The user wrote there a moment ago: they are not away for this person.
        if (recent.any { it.mine && now - it.ts < 15 * 60_000L }) return
        // Two batches of the same chat at once: only the first one answers.
        synchronized(this) {
            if (now - p.getLong("sent:$roomId", 0) < AGAIN_MS) return
            p.edit().putLong("sent:$roomId", now).apply()
        }
        // A moment a person would take, never the same twice.
        delay((1_500L..4_000L).random())
        runCatching { repo.sendPaidText("away", roomId, personalise(s.text, room.calledName(context))) }
            .onFailure { p.edit().remove("sent:$roomId").apply() }
    }
}

/**
 * One message to many chats, each on its own (nobody sees the others), one after the other with
 * a pause, so the networks don't take it for spam. Kept on the phone with who got it and who answered.
 */
object Broadcasts {
    enum class State { WAITING, SENDING, SENT, FAILED }
    data class Target(val roomId: String, val name: String, val network: String, val state: State = State.WAITING, val error: String = "", val at: Long = 0)
    data class Message(val id: Long, val folder: String, val text: String, val files: List<String>, val targets: List<Target>, val stopped: Boolean = false, val fast: Boolean = false) {
        val sent get() = targets.count { it.state == State.SENT }
        val failed get() = targets.count { it.state == State.FAILED }
        val left get() = targets.count { it.state == State.WAITING || it.state == State.SENDING }
        val done get() = left == 0
    }

    /** More at once would look like spam to the networks. */
    const val MAX = 100

    /** How many are kept; older ones go, with their files. */
    private const val KEPT = 40

    val list = MutableStateFlow<List<Message>>(emptyList())
    val running = MutableStateFlow<Long?>(null)
    private var job: Job? = null
    private var loaded = false
    private val loading = Mutex()

    /** The pause between two sends on one network: a person's, longer when there are many. */
    fun gap(count: Int): LongRange = when {
        count <= 5 -> 1_000L..2_500L
        count <= 20 -> 4_000L..9_000L
        else -> 9_000L..18_000L
    }

    private fun file(context: Context) = File(context.filesDir, "broadcasts.json")
    private fun dir(context: Context) = File(context.filesDir, "broadcasts").apply { mkdirs() }

    suspend fun load(context: Context) = withContext(Dispatchers.IO) {
        // A second caller waits for the first read instead of adding to a list not read yet.
        loading.withLock {
            if (loaded) return@withContext
            val read = runCatching {
                val a = JSONArray(file(context).readText())
                (0 until a.length()).map { a.getJSONObject(it) }.map { o ->
                    val t = o.getJSONArray("targets")
                    Message(
                        o.getLong("id"), o.optString("folder"), o.optString("text"),
                        o.optJSONArray("files")?.let { f -> (0 until f.length()).map { f.getString(it) } }.orEmpty(),
                        (0 until t.length()).map { t.getJSONObject(it) }.map { x ->
                            // The app stopped in the middle of one: it may have left, so it isn't sent again.
                            val st = runCatching { State.valueOf(x.optString("state")) }.getOrDefault(State.WAITING)
                            if (st == State.SENDING) Target(x.getString("room"), x.optString("name"), x.optString("network"), State.FAILED, tr("Interrupted: check in the chat whether it left."), x.optLong("at"))
                            else Target(x.getString("room"), x.optString("name"), x.optString("network"), st, x.optString("error"), x.optLong("at"))
                        },
                        stopped = true,
                        fast = o.optBoolean("fast"),
                    )
                }
            }.getOrDefault(emptyList())
            list.update { now -> now + read.filter { r -> now.none { it.id == r.id } } }
            loaded = true
        }
    }

    /** Writes the list (one writer at a time, each with the newest list); those past [KEPT] go with their files. */
    private fun save(context: Context) = synchronized(this) {
        val dropped = list.value.drop(KEPT).filter { it.id != running.value }.map { it.id }.toSet()
        if (dropped.isNotEmpty()) {
            list.update { l -> l.filterNot { it.id in dropped } }
            dropped.forEach { File(dir(context), "$it").deleteRecursively() }
        }
        val a = JSONArray(list.value.take(KEPT).map { m ->
            JSONObject().put("id", m.id).put("folder", m.folder).put("text", m.text).put("files", JSONArray(m.files)).put("fast", m.fast)
                .put("targets", JSONArray(m.targets.map { JSONObject().put("room", it.roomId).put("name", it.name).put("network", it.network).put("state", it.state.name).put("error", it.error).put("at", it.at) }))
        })
        val tmp = File(context.filesDir, "broadcasts.json.tmp")
        runCatching { tmp.writeText(a.toString()); tmp.renameTo(file(context)) }
    }

    private fun change(context: Context, id: Long, f: (Message) -> Message) {
        // Atomic: a stop or a delete at the same time as a send's update is not lost.
        list.update { l -> l.map { if (it.id == id) f(it) else it } }
        save(context)
    }

    private fun target(context: Context, id: Long, room: String, f: (Target) -> Target) =
        change(context, id) { m -> m.copy(targets = m.targets.map { if (it.roomId == room) f(it) else it }) }

    /** Copies of the files that last until everyone has them. */
    suspend fun keep(context: Context, id: Long, files: List<String>): List<String> = withContext(Dispatchers.IO) {
        files.mapIndexed { i, f -> File(dir(context), "$id/$i").apply { mkdirs() }.let { d -> File(f).copyTo(File(d, File(f).name), overwrite = true).absolutePath } }
    }

    /** Group messages are a Premium feature (the screens ask first; this holds whatever the way in). */
    private fun allowed(): Boolean = Premium.state.value.level >= Premium.PREMIUM

    /** Keeps the message and starts sending it. */
    suspend fun start(context: Context, repo: Repo, folder: String, text: String, files: List<String>, rooms: List<Room>, fast: Boolean = false): Long {
        if (!allowed()) {
            app.omnichat.ui.Upsell.ask(app.omnichat.ui.Upsell.Perk.BROADCAST)
            error(tr("Upgrade to Premium"))
        }
        load(context)
        sweep(context, repo)
        val id = System.currentTimeMillis()
        val kept = keep(context, id, files)
        val m = Message(id, folder, text, kept, rooms.distinctBy { it.id }.take(MAX).map { Target(it.id, it.calledName(context), it.network) }, fast = fast)
        list.update { listOf(m) + it }
        save(context)
        resume(context, repo, id)
        return id
    }

    fun stop(context: Context, id: Long) {
        if (running.value == id) job?.cancel()
        change(context, id) { m -> m.copy(stopped = true) }
    }

    /** Those that failed wait again. */
    fun retry(context: Context, repo: Repo, id: Long) {
        change(context, id) { m -> m.copy(targets = m.targets.map { if (it.state == State.FAILED) it.copy(state = State.WAITING, error = "") else it }) }
        resume(context, repo, id)
    }

    fun remove(context: Context, id: Long) {
        if (running.value == id) return
        list.update { l -> l.filterNot { it.id == id } }
        save(context)
        File(dir(context), "$id").deleteRecursively()
    }

    /**
     * Files kept for a message no longer listed (scheduled group messages keep theirs the same
     * way): deleted once no scheduled message still waiting needs them. Left as they are when
     * the scheduled messages can't be read.
     */
    private suspend fun sweep(context: Context, repo: Repo) = withContext(Dispatchers.IO) {
        val dirs = dir(context).listFiles()?.filter { it.isDirectory } ?: return@withContext
        val listed = list.value.map { "${it.id}" }.toSet()
        val old = dirs.filter { d -> d.name !in listed && d.name.toLongOrNull()?.let { System.currentTimeMillis() - it > 10 * 60_000L } == true }
        if (old.isEmpty()) return@withContext
        val waiting = runCatching { repo.scheduled() }.getOrNull()?.map { it.path }?.filter { it.isNotEmpty() } ?: return@withContext
        old.filter { d -> waiting.none { it.startsWith(d.absolutePath + File.separator) } }.forEach { it.deleteRecursively() }
    }

    /** Sends what is left, one broadcast at a time. */
    fun resume(context: Context, repo: Repo, id: Long) {
        if (!allowed()) {
            app.omnichat.ui.Upsell.ask(app.omnichat.ui.Upsell.Perk.BROADCAST)
            return
        }
        // One at a time, even when two taps come together.
        if (!running.compareAndSet(null, id)) return
        val app = context.applicationContext
        change(app, id) { it.copy(stopped = false) }
        job = OmniApp.instance.scope.launch {
            try {
                // When each network last got one: the pause only counts between two sends on the
                // same network (that is what a network could take for spam), not across networks.
                val last = mutableMapOf<String, Long>()
                while (true) {
                    val m = list.value.firstOrNull { it.id == id } ?: break
                    val t = m.targets.firstOrNull { it.state == State.WAITING } ?: break
                    // A pause a person would take, never the same twice; longer when there are many.
                    val pause = gap(m.targets.size).random()
                    // Without waiting (the user's choice, warned of the risk): no pause at all.
                    if (!m.fast) last[t.network]?.let { delay(pause - (System.currentTimeMillis() - it)) }
                    last[t.network] = System.currentTimeMillis()
                    target(app, id, t.roomId) { it.copy(state = State.SENDING, at = System.currentTimeMillis()) }
                    val result = runCatching {
                        // Through the engine's check of the plan (group messages are Premium).
                        m.files.forEach { repo.sendPaidFile("broadcast", t.roomId, it) }
                        if (m.text.isNotBlank()) repo.sendPaidText("broadcast", t.roomId, personalise(m.text, t.name))
                        // The network may refuse it a moment later (not waited for without waiting:
                        // the chat shows it).
                        if (!m.fast) delay(1500)
                        if (!m.fast && repo.room(t.roomId)?.let { it.previewMine && it.previewStatus == "failed" } == true) error(tr("Failed to send"))
                    }
                    val e = result.exceptionOrNull()
                    if (e is kotlinx.coroutines.CancellationException) {
                        target(app, id, t.roomId) { it.copy(state = State.FAILED, error = tr("Interrupted: check in the chat whether it left.")) }
                        throw e
                    }
                    target(app, id, t.roomId) { if (e == null) it.copy(state = State.SENT, at = System.currentTimeMillis()) else it.copy(state = State.FAILED, error = e.shown.orEmpty()) }
                }
                Analytics.feature("broadcast")
                // Everyone has it: its files are no longer needed (the engine sent its own copies).
                // Kept while some failed, for "Retry".
                list.value.firstOrNull { it.id == id }?.takeIf { it.done && it.failed == 0 }?.let { File(dir(app), "$id").deleteRecursively() }
            } finally {
                running.value = null
                save(app)
            }
        }
    }

    /** Who answered since: the last message of their chat is theirs, and newer. */
    suspend fun answered(repo: Repo, m: Message): Set<String> = m.targets.filter { it.state == State.SENT }.mapNotNullTo(mutableSetOf()) { t ->
        val r = runCatching { repo.room(t.roomId) }.getOrNull()
        t.roomId.takeIf { r != null && !r.previewMine && r.lastTs > t.at }
    }
}

/**
 * What the statistics count. A pro doesn't care about the 150 messages of a personal Snapchat:
 * networks, accounts and chats can be left out, groups and archived chats taken in or not,
 * and the figures kept to one folder. On this phone only.
 */
object StatsFilter {
    data class Settings(
        val skipNetworks: Set<String> = emptySet(),
        /** "network/login" of each account left out. */
        val skipAccounts: Set<String> = emptySet(),
        val skipRooms: Set<String> = emptySet(),
        val groups: Boolean = false,
        val archived: Boolean = true,
        /** Only the chats of this folder ("" for every chat). */
        val folder: String = "",
    ) {
        /** How many things the user changed from "everything", for the screen's summary. */
        val changes get() = skipNetworks.size + skipAccounts.size + skipRooms.size + (if (groups) 1 else 0) + (if (archived) 0 else 1) + (if (folder.isEmpty()) 0 else 1)
    }

    val version = MutableStateFlow(0)
    private fun prefs(context: Context) = context.getSharedPreferences("mosaik_stats", Context.MODE_PRIVATE)

    fun settings(context: Context): Settings = runCatching {
        val o = JSONObject(prefs(context).getString("filter", "{}")!!)
        fun set(k: String) = o.optJSONArray(k)?.let { a -> (0 until a.length()).map { a.getString(it) }.toSet() }.orEmpty()
        Settings(set("networks"), set("accounts"), set("rooms"), o.optBoolean("groups", false), o.optBoolean("archived", true), o.optString("folder"))
    }.getOrDefault(Settings())

    fun save(context: Context, s: Settings) {
        val o = JSONObject().put("networks", JSONArray(s.skipNetworks.toList())).put("accounts", JSONArray(s.skipAccounts.toList()))
            .put("rooms", JSONArray(s.skipRooms.toList())).put("groups", s.groups).put("archived", s.archived).put("folder", s.folder)
        prefs(context).edit().putString("filter", o.toString()).apply()
        version.value++
    }

    /** The engine's filter; [rooms]: every chat, to find the folder's. A folder that is gone counts everything again. */
    fun engineJson(context: Context, s: Settings, rooms: List<Room>): String {
        val o = JSONObject()
            .put("skip_networks", JSONArray(s.skipNetworks.toList()))
            .put("skip_accounts", JSONArray(s.skipAccounts.mapNotNull { k -> k.split('/', limit = 2).takeIf { it.size == 2 }?.let { JSONObject().put("network", it[0]).put("login", it[1]) } }))
            .put("skip_rooms", JSONArray(s.skipRooms.toList()))
            .put("groups", s.groups).put("archived", s.archived)
        if (s.folder.isNotEmpty() && s.folder in FolderStore.folders(context)) o.put("only_rooms", JSONArray(FolderStore.members(context, s.folder, rooms).map { it.id }))
        return o.toString()
    }
}
