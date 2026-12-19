package app.omnichat.ui

import android.content.Context
import app.omnichat.Change
import app.omnichat.Message
import app.omnichat.Repo
import app.omnichat.engine.EngineApi
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Received Snaps come down as they arrive, as Snapchat's own app does, so a tap shows them at
 * once instead of waiting for the download: only the files (Snapchat hears of a Snap when it is
 * watched, never before). Runs with the engine's service, the app's screens open or not.
 *
 * Bounded: the newest Snaps of a chat only ([PER_CHAT]), those of the last two days, at most
 * [QUEUE_MAX] waiting and [WORKERS] at a time. On mobile data, photos only (videos weigh more).
 * A failed download is tried again a little later, a few times. Files are read ahead like the
 * rest ([Preloader]): counted in its budget, and removed if nobody watches them.
 *
 * Skip locked chats and respect Android's background data restrictions.
 */
internal object SnapPrefetch {
    const val PER_CHAT = 6
    const val QUEUE_MAX = 24
    const val WORKERS = 2
    const val MAX_AGE_MS = 48 * 3600_000L
    const val TRIES = 3
    /** Waits before a second and a third try. */
    val RETRY_MS = longArrayOf(5_000L, 30_000L)
    /** New messages of a chat come in bursts: it is looked at once they settle. */
    private const val SETTLE_MS = 700L

    private val watchable = setOf("replayed", "viewed")

    /** The files to fetch ahead among a chat's [messages]: Snaps received, not opened yet,
     *  still watchable here and not already on the phone ([have]), oldest first (the order
     *  they play in), at most [PER_CHAT]. */
    fun pick(messages: List<Message>, metered: Boolean, now: Long, limit: Int = PER_CHAT, have: (String) -> Boolean): List<String> = messages
        .asSequence()
        .filter { m ->
            val meta = m.content.optJSONObject("com.omnichat.snap")
            val kept = m.mediaUrl.isNotEmpty() && meta != null && (meta.optBoolean("saved") || meta.optInt("save_policy") == 2)
            !m.mine && !m.redacted && !m.deleted && !kept && m.mediaUrl.isNotEmpty() &&
                m.content.optString("com.omnichat.view_once") in watchable &&
                meta?.optBoolean("opened") != true && meta?.optBoolean("viewable", true) != false &&
                m.ts in (now - MAX_AGE_MS)..(now + 60_000L) && (!metered || m.msgType != "m.video")
        }
        .sortedBy { it.ts }
        .map { it.mediaUrl }
        .distinct()
        .filter { !have(it) }
        .take(limit)
        .toList()

    /**
     * The downloads to do: each file once (waiting, under way, or done), at most [max]
     * waiting, a failure back in line after its wait until its tries are over.
     */
    class Queue(private val max: Int = QUEUE_MAX, private val tries: Int = TRIES, private val retryMs: LongArray = RETRY_MS) {
        private val waiting = ArrayDeque<String>()
        private val notBefore = HashMap<String, Long>()
        private val busy = HashSet<String>()
        private val failures = HashMap<String, Int>()
        // What went through or was given up, not to fetch again (the newest few hundred).
        private val done = object : LinkedHashMap<String, Boolean>() {
            override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Boolean>?) = size > 500
        }

        @Synchronized fun offer(uri: String): Boolean {
            if (uri.isEmpty() || uri in busy || done.containsKey(uri) || waiting.contains(uri) || waiting.size + busy.size >= max) return false
            waiting.addLast(uri)
            return true
        }

        /** The next file whose time has come, now under way; null when none. */
        @Synchronized fun next(now: Long): String? {
            val uri = waiting.firstOrNull { (notBefore[it] ?: 0L) <= now } ?: return null
            waiting.remove(uri)
            notBefore.remove(uri)
            busy.add(uri)
            return uri
        }

        /** How long until a waiting file's time comes (0: one is ready), null when none waits. */
        @Synchronized fun wait(now: Long): Long? = waiting.minOfOrNull { ((notBefore[it] ?: 0L) - now).coerceAtLeast(0L) }

        /** A download is over; false when it failed for good. */
        @Synchronized fun finished(uri: String, ok: Boolean, now: Long): Boolean {
            busy.remove(uri)
            if (ok) {
                failures.remove(uri)
                done[uri] = true
                return true
            }
            val n = (failures[uri] ?: 0) + 1
            if (n >= tries) {
                failures.remove(uri)
                done[uri] = false
                return false
            }
            failures[uri] = n
            waiting.addLast(uri)
            notBefore[uri] = now + retryMs[(n - 1).coerceAtMost(retryMs.size - 1)]
            return true
        }

        @Synchronized fun size() = waiting.size + busy.size
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val queue = Queue()
    private val ready = Channel<Unit>(WORKERS)
    private val looks = java.util.concurrent.ConcurrentHashMap<String, Job>()
    @Volatile private var started = false

    /** Starts the downloads with the engine, and catches up with the Snaps that came while the
     *  app was closed. */
    fun start(context: Context, core: EngineApi) {
        if (started) return
        started = true
        val app = context.applicationContext
        val repo = Repo(core)
        repeat(WORKERS) { scope.launch { work(repo) } }
        scope.launch {
            val rooms = runCatching { repo.rooms("snapchat") }.getOrDefault(emptyList())
            rooms.filter { it.snapsNew > 0 }.take(10).forEach { look(app, repo, it.id, 0L) }
        }
    }

    /** New messages from the engine: the Snapchat chats they are in are looked at. */
    fun arrived(context: Context, core: EngineApi, batch: List<Change>) {
        if (!started) return
        if (batch.none { it.kind == "event" && it.network == "snapchat" }) return
        val repo = Repo(core)
        batch.asSequence().filter { it.kind == "event" && it.network == "snapchat" && it.roomId.isNotEmpty() }
            .map { it.roomId }.distinct().forEach { look(context.applicationContext, repo, it, SETTLE_MS) }
    }

    private fun look(context: Context, repo: Repo, roomId: String, after: Long) {
        looks.remove(roomId)?.cancel()
        val job = scope.launch(start = kotlinx.coroutines.CoroutineStart.LAZY) {
            delay(after)
            if (app.omnichat.Shield.isLocked(context, roomId)) return@launch
            val cm = context.getSystemService(android.net.ConnectivityManager::class.java) ?: return@launch
            if (cm.isActiveNetworkMetered && cm.restrictBackgroundStatus == android.net.ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED) return@launch
            val messages = runCatching { repo.timeline(roomId, 0, 40) }.getOrDefault(emptyList())
            val metered = Preloader.thrifty(context)
            val now = System.currentTimeMillis()
            val here = pick(messages, metered, now, limit = Int.MAX_VALUE) { false }.filter { repo.mediaCached(it) != null }.toSet()
            val picked = pick(messages, metered, now) { it in here }
            val added = picked.count { queue.offer(it) }
            if (added > 0) {
                android.util.Log.i("Mosaik", "snap prefetch: $added Snap(s) to download ahead (${queue.size()} in line${if (metered) ", photos only on mobile data" else ""})")
                repeat(minOf(added, WORKERS)) { ready.trySend(Unit) }
            }
        }
        looks[roomId] = job
        job.invokeOnCompletion { looks.remove(roomId, job) }
        job.start()
    }

    private suspend fun work(repo: Repo) {
        while (true) {
            val now = System.currentTimeMillis()
            val uri = queue.next(now)
            if (uri == null) {
                // Nothing ready: until something is put in line, or a retry's time comes.
                val wait = queue.wait(now)
                withTimeoutOrNull(wait?.coerceAtLeast(50L) ?: Long.MAX_VALUE) { ready.receive() }
                continue
            }
            val t0 = android.os.SystemClock.elapsedRealtime()
            val path = runCatching { Preloader.fetchAhead(repo, uri) }.getOrNull()
            val ms = android.os.SystemClock.elapsedRealtime() - t0
            val ok = path != null
            val again = queue.finished(uri, ok, System.currentTimeMillis())
            when {
                ok -> android.util.Log.i("Mosaik", "snap prefetch: one downloaded ahead in $ms ms (${java.io.File(path).length() / 1024} KB)")
                again -> android.util.Log.i("Mosaik", "snap prefetch: a download failed after $ms ms, tried again later")
                else -> android.util.Log.w("Mosaik", "snap prefetch: a download failed $TRIES times, left for when it is opened")
            }
            // Another worker may be waiting for the retry that was just put in line.
            if (!ok) ready.trySend(Unit)
        }
    }
}
