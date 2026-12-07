package app.omnichat

import android.content.Context
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject

/**
 * The audience of the user's own Instagram account: who follows it or no longer does since the
 * last check, and who doesn't follow back. Only ever the connected account itself, never someone
 * else's, kept on this phone only. The lists last read show at once.
 *
 * Checks are cheap when little changed: a quick check reads the profile's counts and the first
 * page of each list (newest first); when the counts are the kept ones plus exactly the new
 * people found there, nobody left and the kept lists are brought up to date from those pages
 * (3 requests instead of one per 25 followers). Anything else (someone left, a list reordered,
 * more new people than a page or two) means a full read, as does a day without one. A full read
 * reads both lists at once, in the largest pages Instagram gives (followers 25 at a time
 * whatever is asked, following 200), with short pauses between pages, and shows how far it got.
 * Follows changed here (follow, unfollow, remove a follower) update the kept lists at once.
 */
object Audience {
    data class Person(val id: String, val username: String, val name: String, val pic: String = "")
    data class Event(val at: Long, val gained: Boolean, val who: Person)
    data class Count(val at: Long, val followers: Int, val following: Int)
    /**
     * [at]: when the lists were last known to be current (quick or full check); [fullAt]: the
     * last full read; [seenFollowers], [seenFollowing]: the profile's counts that went with the
     * lists then (-1: unknown, the next check reads everything).
     */
    data class Data(
        val username: String = "", val at: Long = 0, val followers: Map<String, Person> = emptyMap(), val following: Map<String, Person> = emptyMap(),
        val events: List<Event> = emptyList(), val counts: List<Count> = emptyList(),
        val fullAt: Long = 0, val seenFollowers: Long = -1, val seenFollowing: Long = -1,
    ) {
        // Worked out once per version of the data, not at each redraw.
        val notBack by lazy { following.values.filter { it.id !in followers } }
        val fans by lazy { followers.values.filter { it.id !in following } }
    }

    /** Larger accounts would take too many reads. */
    const val MAX = 4000
    /** A quick check (3 requests) at most this often. */
    const val QUICK_EVERY_MS = 10 * 60_000L
    /** A full read at most this often when asked (Instagram limits accounts that read too much)... */
    const val EVERY_MS = 3_600_000L
    /** ...and at least this often, whatever the quick checks say. */
    const val FULL_EVERY_MS = 24 * 3_600_000L
    /** Pages a quick check reads at most from the head of each list. */
    private const val QUICK_PAGES = 2
    /** Pages asked for each list (Instagram caps followers at about 25 a page). */
    private const val FOLLOWERS_PAGE = 25
    private const val FOLLOWING_PAGE = 200

    val data = MutableStateFlow(Data())
    /** The account's counts as its profile gives them now (followers, following), before any check. */
    val live = MutableStateFlow<Pair<Long, Long>?>(null)
    /** People read so far, while a check runs (null: none runs). */
    val progress = MutableStateFlow<Int?>(null)
    /** People to read in all during a full read (the profile's counts), 0 when not known. */
    val total = MutableStateFlow(0)
    val error = MutableStateFlow("")
    private var job: Job? = null
    /** The account the data is of (its Instagram ID). */
    @Volatile private var account = ""
    private val saving = Mutex()

    /** The account's lists, kept by the engine (Premium: refused without it, kept for later). */
    private fun key(account: String) = account.filter { it.isLetterOrDigit() }
    private fun read(account: String): Data = runCatching { parse(JSONObject(PaidStore.item("audience", key(account)))) }.getOrDefault(Data())

    private suspend fun me(repo: Repo): Pair<String, String> {
        val o = repo.myProfile("instagram", repo.igAccount)
        return o.optString("login_id").also { check(it.isNotEmpty()) { tr("Instagram is not connected") } } to o.optString("username")
    }

    /** The lists last read (at once). */
    suspend fun load(context: Context, repo: Repo) = withContext(Dispatchers.IO) {
        val (id, username) = me(repo)
        if (account != id || data.value.at == 0L) {
            account = id
            data.value = read(id).copy(username = username)
        }
    }

    /** The profile's counts now (by ID: no posts are read along with it). */
    private suspend fun counts(repo: Repo, id: String): Pair<Long, Long>? =
        runCatching { repo.igProfile(id) }.getOrNull()?.let { it.followers to it.following }?.also { live.value = it }

    /** The lists last read, checked again in the background when older than [QUICK_EVERY_MS]. */
    suspend fun ensure(context: Context, repo: Repo) {
        load(context, repo)
        if (System.currentTimeMillis() - data.value.at > QUICK_EVERY_MS) check(context, repo)
        else if (live.value == null) me(repo).first.let { counts(repo, it) }
    }

    /** Checks the lists: quickly when the counts allow it, else (or when [full]) reads them all. */
    fun check(context: Context, repo: Repo, full: Boolean = false) {
        if (job?.isActive == true) return
        val app = context.applicationContext
        error.value = ""
        progress.value = 0
        total.value = 0
        job = OmniApp.instance.scope.launch {
            try {
                // The engine keeps the lists only with the plan: no reading Instagram for nothing.
                check(withContext(Dispatchers.IO) { runCatching { PaidStore.engine()!!.paidItem("audience", "") }.isSuccess }) { tr("Upgrade to Premium") }
                val (id, username) = me(repo)
                val was = withContext(Dispatchers.IO) { read(id) }
                val seen = counts(repo, id)
                val now = System.currentTimeMillis()
                val canQuick = !full && seen != null && was.at > 0 && was.seenFollowers >= 0 && was.seenFollowing >= 0 && now - was.fullAt < FULL_EVERY_MS
                val d = (if (canQuick) quick(repo, id, was.copy(username = username), seen!!) else null) ?: fullRead(repo, id, username, was, seen)
                account = id
                data.value = d
                save(app)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Throwable) {
                error.value = e.shown.orEmpty()
            } finally {
                progress.value = null
                total.value = 0
            }
        }
    }

    /**
     * The kept lists brought up to date from the head of each list, or null when the counts
     * say more changed than that (a full read is needed).
     */
    private suspend fun quick(repo: Repo, id: String, was: Data, seen: Pair<Long, Long>): Data? {
        val (newFollowers, newFollowing) = coroutineScope {
            val a = async { head(repo, id, "followers", FOLLOWERS_PAGE, was.followers) }
            val b = async { head(repo, id, "following", FOLLOWING_PAGE, was.following) }
            a.await() to b.await()
        }
        if (newFollowers == null || newFollowing == null) return null
        if (was.seenFollowers + newFollowers.size != seen.first || was.seenFollowing + newFollowing.size != seen.second) return null
        val now = System.currentTimeMillis()
        val followers = linkedMapOf<String, Person>().apply { newFollowers.forEach { put(it.id, it) }; putAll(was.followers) }
        val following = linkedMapOf<String, Person>().apply { newFollowing.forEach { put(it.id, it) }; putAll(was.following) }
        return was.copy(
            at = now, followers = followers, following = following,
            events = (newFollowers.map { Event(now, true, it) } + was.events).take(2000),
            counts = counted(was.counts, now, followers.size, following.size),
            seenFollowers = seen.first, seenFollowing = seen.second,
        )
    }

    /**
     * The people at the head of a list who are not in [known], reading on only while a whole
     * page is new; null when [QUICK_PAGES] pages were all new (a full read tells the rest).
     */
    private suspend fun head(repo: Repo, id: String, kind: String, count: Int, known: Map<String, Person>): List<Person>? {
        val out = mutableListOf<Person>()
        var next = ""
        for (i in 0 until QUICK_PAGES) {
            if (i > 0) delay((400L..900L).random())
            val (page, more) = repo.igFollows(id, kind, next, "", count)
            val fresh = page.filter { it.id !in known }
            fresh.forEach { out += Person(it.id, it.username, it.fullName, it.pic) }
            progress.value = (progress.value ?: 0) + page.size
            if (fresh.size < page.size || more.isEmpty() || page.isEmpty()) return out
            next = more
        }
        return null
    }

    /** Both lists read to the end (or not at all: a half list would show people as gone). */
    private suspend fun fullRead(repo: Repo, id: String, username: String, was: Data, seen: Pair<Long, Long>?): Data {
        total.value = seen?.let { (it.first + it.second).toInt() } ?: 0
        progress.value = 0
        val read = IntArray(2)
        val (followers, following) = coroutineScope {
            val a = async { all(repo, id, "followers", FOLLOWERS_PAGE) { read[0] = it; progress.value = read.sum() } }
            val b = async { all(repo, id, "following", FOLLOWING_PAGE) { read[1] = it; progress.value = read.sum() } }
            a.await() to b.await()
        }
        val now = System.currentTimeMillis()
        val events = if (was.at == 0L) emptyList() else
            followers.values.filter { it.id !in was.followers }.map { Event(now, true, it) } + was.followers.values.filter { it.id !in followers }.map { Event(now, false, it) }
        // The counts that go with these lists: read again, someone may have come during the read.
        val after = counts(repo, id) ?: (followers.size.toLong() to following.size.toLong())
        return Data(
            username, now, followers, following, (events + was.events).take(2000), counted(was.counts, now, followers.size, following.size),
            fullAt = now, seenFollowers = after.first, seenFollowing = after.second,
        )
    }

    /** The history of counts: a new point when they changed or an hour went by. */
    private fun counted(counts: List<Count>, now: Long, followers: Int, following: Int): List<Count> {
        val last = counts.lastOrNull()
        if (last != null && last.followers == followers && last.following == following && now - last.at < EVERY_MS) return counts
        return (counts + Count(now, followers, following)).takeLast(400)
    }

    fun stop() { job?.cancel() }

    suspend fun erase(context: Context, repo: Repo) = withContext(Dispatchers.IO) {
        stop()
        val (id, username) = me(repo)
        PaidStore.put("audience", key(id), "")
        data.value = Data(username)
    }

    /** The user followed or unfollowed someone here: the kept "following" list follows. */
    fun followChanged(context: Context, @Suppress("UNUSED_PARAMETER") repo: Repo?, id: String, username: String, state: IgFollowState) {
        val d = data.value
        if (d.at == 0L) return
        val following = when {
            state.following && id !in d.following -> d.following + (id to Person(id, username, ""))
            !state.following && id in d.following -> d.following - id
            else -> return
        }
        val step = if (state.following) 1 else -1
        data.value = d.copy(following = following, seenFollowing = if (d.seenFollowing < 0) -1 else (d.seenFollowing + step).coerceAtLeast(0))
        live.value = live.value?.let { (a, b) -> a to (b + step).coerceAtLeast(0) }
        OmniApp.instance.scope.launch { save(context.applicationContext) }
    }

    /** The user removed someone from their followers here. */
    fun followerRemoved(context: Context, repo: Repo, id: String) {
        val d = data.value
        if (d.at == 0L || id !in d.followers) return
        data.value = d.copy(followers = d.followers - id, seenFollowers = if (d.seenFollowers < 0) -1 else (d.seenFollowers - 1).coerceAtLeast(0))
        live.value = live.value?.let { (a, b) -> (a - 1).coerceAtLeast(0) to b }
        OmniApp.instance.scope.launch { save(context.applicationContext) }
    }

    private suspend fun save(context: Context) = withContext(Dispatchers.IO) {
        if (account.isEmpty()) return@withContext
        saving.withLock { PaidStore.put("audience", key(account), json(data.value).toString()) }
    }

    private suspend fun all(repo: Repo, id: String, kind: String, count: Int, read: (Int) -> Unit): Map<String, Person> {
        val out = linkedMapOf<String, Person>()
        var next = ""
        while (true) {
            val (page, more) = repo.igFollows(id, kind, next, "", count)
            page.forEach { out[it.id] = Person(it.id, it.username, it.fullName, it.pic) }
            read(out.size)
            if (more.isEmpty() || page.isEmpty()) return out
            check(out.size < MAX) { tr("This account has more people than Mosaik can read (%1\$s).", MAX) }
            check(more != next) { tr("Instagram sent only a part of the list. Try again later.") }
            next = more
            // About as fast as someone scrolling the list.
            delay((400L..900L).random())
        }
    }

    private fun json(p: Person) = JSONObject().put("i", p.id).put("u", p.username).put("n", p.name).apply { if (p.pic.isNotEmpty()) put("p", p.pic) }
    private fun json(d: Data) = JSONObject().put("username", d.username).put("at", d.at)
        .put("full_at", d.fullAt).put("seen_a", d.seenFollowers).put("seen_b", d.seenFollowing)
        .put("followers", JSONArray(d.followers.values.map(::json))).put("following", JSONArray(d.following.values.map(::json)))
        .put("events", JSONArray(d.events.map { json(it.who).put("at", it.at).put("in", it.gained) }))
        .put("counts", JSONArray(d.counts.map { JSONObject().put("at", it.at).put("a", it.followers).put("b", it.following) }))

    private fun parse(o: JSONObject): Data {
        fun list(k: String) = o.optJSONArray(k)?.let { a -> (0 until a.length()).map { a.getJSONObject(it) } }.orEmpty()
        fun person(x: JSONObject) = Person(x.getString("i"), x.optString("u"), x.optString("n"), x.optString("p"))
        return Data(
            o.optString("username"), o.optLong("at"), list("followers").map(::person).associateBy { it.id }, list("following").map(::person).associateBy { it.id },
            list("events").map { Event(it.optLong("at"), it.optBoolean("in"), person(it)) }, list("counts").map { Count(it.optLong("at"), it.optInt("a"), it.optInt("b")) },
            // Saved before quick checks: the next check reads everything once.
            fullAt = o.optLong("full_at", o.optLong("at")), seenFollowers = o.optLong("seen_a", -1), seenFollowing = o.optLong("seen_b", -1),
        )
    }
}
