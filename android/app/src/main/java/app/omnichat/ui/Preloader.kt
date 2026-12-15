package app.omnichat.ui

import android.content.Context
import android.net.ConnectivityManager
import app.omnichat.AutoDownload
import app.omnichat.Message
import app.omnichat.OmniApp
import app.omnichat.Prefs
import app.omnichat.Repo
import app.omnichat.Room
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import kotlin.coroutines.coroutineContext

/**
 * Reads ahead what is likely to be opened next, within a budget, and removes what was read for
 * nothing.
 *
 * - Likely chats: unread, pinned, opened often or lately (a score that fades with time).
 * - Their last messages come from the phone's database into memory ([ChatMemory]); their media
 *   are downloaded as the media auto-download settings let them on the connection of the moment
 *   ([AutoDownload]): voice notes always, the rest by kind; thumbnails always. Videos and files
 *   only when small, and only for the first chats.
 * - At most [BUDGET] bytes of media nobody looked at yet. What is displayed leaves the list (it is
 *   then kept like any other media); what is still unseen after [KEEP_MS], or over the budget, is
 *   deleted. It can be downloaded again, as if it had never been read ahead.
 */
internal object Preloader {
    private const val BUDGET = 150L * 1024 * 1024
    private const val KEEP_MS = 36 * 3600_000L
    private const val PICTURE_MAX = 6L * 1024 * 1024
    private const val VIDEO_MAX = 8L * 1024 * 1024
    private const val FILE_MAX = 8L * 1024 * 1024
    private const val HALF_LIFE_MS = 3 * 24 * 3600_000.0

    private class Ahead(val path: String, val size: Long, val at: Long)

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var job: Job? = null
    private var lastPlan = ""
    private val ahead = java.util.concurrent.ConcurrentHashMap<String, Ahead>()
    @Volatile private var read = false
    private val store: File get() = File(OmniApp.instance.filesDir, "preloaded.json")

    // ---- Which chats ----

    private fun prefs(context: Context) = context.getSharedPreferences("chat_use", Context.MODE_PRIVATE)

    /** A chat was opened: it counts more next time. */
    fun opened(context: Context, roomId: String) {
        // The private space's chats leave no trace of use.
        if (app.omnichat.PrivateSpace.isOpen) return
        val p = prefs(context)
        val now = System.currentTimeMillis()
        p.edit().putString(roomId, "${weight(p.getString(roomId, null), now) + 1.0}|$now").apply()
    }

    private fun weight(raw: String?, now: Long): Double {
        val w = raw?.substringBefore('|')?.toDoubleOrNull() ?: return 0.0
        val at = raw.substringAfter('|').toLongOrNull() ?: return 0.0
        return w * Math.pow(0.5, (now - at) / HALF_LIFE_MS)
    }

    private fun likely(context: Context, rooms: List<Room>, count: Int): List<Room> {
        val p = prefs(context)
        val now = System.currentTimeMillis()
        return rooms.asSequence()
            .filter { !it.request && !it.archived && it.server.isEmpty() }
            .map { r ->
                val ageH = ((now - r.lastTs).coerceAtLeast(0L)) / 3_600_000.0
                r to weight(p.getString(r.id, null), now) * 1.5 + (if (r.hasUnread && !r.muted) 3.0 else 0.0) + (if (r.pinned) 1.0 else 0.0) + 2.0 / (1.0 + ageH / 6.0)
            }
            .sortedByDescending { it.second }.take(count).map { it.first }.toList()
    }

    /** Mobile data (or Android's data saver): only what weighs nothing. */
    internal fun thrifty(context: Context): Boolean {
        val cm = context.getSystemService(ConnectivityManager::class.java) ?: return true
        return cm.isActiveNetworkMetered || cm.restrictBackgroundStatus == ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED
    }

    // ---- Reading ahead ----

    /** The list as it is now. Called at each change of it; works once it has settled. */
    fun plan(context: Context, repo: Repo, rooms: List<Room>) {
        val app = context.applicationContext
        val chats = likely(app, rooms, if (thrifty(app)) 6 else 10)
        val key = chats.joinToString { it.id + it.lastTs }
        if (key == lastPlan && job?.isActive == true) return
        if (key == lastPlan) return
        lastPlan = key
        job?.cancel()
        job = scope.launch {
            delay(700) // the list first
            chats.forEach { ChatMemory.warm(repo, it); delay(20) }
            delay(1200)
            chats.forEachIndexed { i, room -> media(app, repo, room, i) }
            prune()
        }
    }

    /** A finger on a chat's row: its messages are read before the finger is lifted. */
    fun touch(repo: Repo, room: Room) { scope.launch { ChatMemory.warm(repo, room) } }

    private suspend fun media(context: Context, repo: Repo, room: Room, rank: Int) {
        // Discord's servers and the networks' channels are not read ahead; Snaps have their own way.
        val messages = ChatMemory.get(room.id)?.messages.orEmpty().takeLast(if (rank < 3) 14 else 6).asReversed()
        for ((n, m) in messages.withIndex()) {
            coroutineContext.ensureActive()
            if (m.redacted) continue
            val light = thrifty(context)
            // Media only as the user set them to download on this connection (Settings, Storage &
            // data, Media auto-download); thumbnails still, voice messages always.
            val thumb = m.content.optJSONObject("info")?.optString("thumbnail_url").orEmpty()
            val size = m.content.optJSONObject("info")?.optLong("size") ?: 0L
            val kind = AutoDownload.kindOf(m.msgType, m.content)
            val auto = kind != null && AutoDownload.now(context, kind, size)
            val uri = when {
                // A Snap waiting is downloaded like Snapchat does (it stays unopened for its sender).
                m.viewOnce() != null -> m.mediaUrl.takeIf { !light && unopenedSnaps(listOf(m)).isNotEmpty() && Prefs.readReceipts(context) }
                m.msgType == "m.image" -> if (auto && size <= PICTURE_MAX) m.mediaUrl else thumb
                m.msgType == "m.audio" -> m.mediaUrl.takeIf { auto }
                m.msgType == "m.video" -> if (!auto || size == 0L || size > VIDEO_MAX || rank > 1) thumb else m.mediaUrl
                m.msgType == "m.file" -> m.mediaUrl.takeIf { auto && size in 1..FILE_MAX && rank <= 1 }
                else -> null
            }
            if (uri.isNullOrEmpty()) continue
            val path = fetch(repo, uri) ?: continue
            // The very first pictures are decoded too: the chat opens with them drawn.
            if (rank < 3 && n < 3 && m.msgType == "m.image" && m.viewOnce() == null && uri == m.mediaUrl) preloadImage(repo, uri, 1080, ahead = true)
            if (path.isNotEmpty()) delay(60)
        }
    }

    /** A Snap's file as it arrives ([SnapPrefetch]): counted and removed like the rest read ahead. */
    internal suspend fun fetchAhead(repo: Repo, uri: String): String? = fetch(repo, uri)

    private suspend fun fetch(repo: Repo, uri: String): String? = withContext(Dispatchers.IO) {
        load()
        if (total() > BUDGET) prune()
        val start = System.currentTimeMillis()
        val path = repo.mediaPath(uri, ahead = true) ?: return@withContext null
        val f = File(path)
        // Already here before: not ours to remove.
        if (f.lastModified() >= start - 1500 && !ahead.containsKey(uri) && !uri.startsWith("https://")) {
            ahead[uri] = Ahead(path, f.length(), start)
            save()
        }
        path
    }

    // ---- What was read ahead and not looked at yet ----

    /** Shown on screen (called off the main thread): kept from now on like any other media. */
    fun used(uri: String) {
        load()
        if (ahead.remove(uri) != null) scope.launch(Dispatchers.IO) { save() }
    }

    /** A file opened by its path (a Snap, a view once media): no longer only read ahead. */
    fun usedPath(path: String) {
        load()
        val uri = ahead.entries.firstOrNull { it.value.path == path }?.key ?: return
        used(uri)
    }

    private fun total() = ahead.values.sumOf { it.size }

    /** Deletes what nobody looked at: too old, or over the budget (oldest first). */
    fun prune() {
        load()
        val now = System.currentTimeMillis()
        var left = total()
        var changed = false
        for ((uri, a) in ahead.entries.sortedBy { it.value.at }.map { it.key to it.value }) {
            if (now - a.at < KEEP_MS && left <= BUDGET) continue
            runCatching { File(a.path).delete() }
            ahead.remove(uri)
            left -= a.size
            changed = true
        }
        if (changed) save()
    }

    @Synchronized private fun load() {
        if (read) return
        read = true
        runCatching {
            val o = JSONObject(store.readText())
            o.keys().forEach { k -> o.getJSONObject(k).let { ahead[k] = Ahead(it.getString("p"), it.getLong("s"), it.getLong("t")) } }
        }
    }

    @Synchronized private fun save() {
        runCatching {
            val o = JSONObject()
            ahead.forEach { (k, a) -> o.put(k, JSONObject().put("p", a.path).put("s", a.size).put("t", a.at)) }
            store.writeText(o.toString())
        }
    }

    /** Android is short of memory: what only made things faster goes. */
    fun trim(hard: Boolean) {
        trimPictures(hard)
        if (hard) { ChatMemory.trim(); IgProfileMemory.clear() }
        lastPlan = ""
    }
}
