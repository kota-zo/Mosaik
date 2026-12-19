package app.omnichat

import android.content.Context
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/**
 * The welcome Premium and the referral programme (server/license/referral.js). Every check is on
 * the licence server; the app only tells it, once a day when Mosaik is opened, that this phone
 * was used (and how many networks it has), and passes on an invitation code. The server answers
 * with the figures shown on the invitation screen; the engine keeps its Premium token.
 */
object Referral {
    data class Status(
        val code: String = "",
        val link: String = "",
        /** Unix ms when the Premium given here (welcome and rewards) ends. */
        val until: Long = 0,
        val invited: Boolean = false,
        val validated: Boolean = false,
        val daysUsed: Int = 0,
        val pending: Int = 0,
        val ok: Int = 0,
        val earned: Int = 0,
        val capped: Int = 0,
        val stockDays: Int = 0,
        val capDays: Int = 365,
        val inviteeDays: Int = 7,
        val referrerDays: Int = 5,
        val welcomeDays: Int = 3,
        val programme: Boolean = true,
        val canEnterCode: Boolean = false,
        val terms: String = "",
        /** The server's rules: days of use and networks before a friend counts, and how long
         *  after installing a code can still be entered. */
        val needDays: Int = 3,
        val needNetworks: Int = 1,
        val codeDays: Int = 7,
        /** Each friend invited, newest first: days of use seen and whether it counted. */
        val friends: List<Friend> = emptyList(),
    ) {
        val known: Boolean get() = code.isNotEmpty()
    }

    data class Friend(val days: Int, val counted: Boolean)

    private val _state = MutableStateFlow(Status())
    val state: StateFlow<Status> = _state

    private fun parse(json: String): Status = runCatching {
        val o = JSONObject(json)
        Status(
            o.optString("code"), o.optString("link"), o.optLong("until"), o.optBoolean("invited"), o.optBoolean("validated"),
            o.optInt("daysUsed"), o.optInt("pending"), o.optInt("ok"), o.optInt("earned"), o.optInt("capped"), o.optInt("stockDays"),
            o.optInt("capDays", 365), o.optInt("inviteeDays", 7), o.optInt("referrerDays", 5), o.optInt("welcomeDays", 3),
            o.optBoolean("programme", true), o.optBoolean("canEnterCode"), o.optString("terms"),
            o.optInt("needDays", 3), o.optInt("needNetworks", 1), o.optInt("codeDays", 7),
            o.optJSONArray("friends")?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map { Friend(it.optInt("days"), it.optBoolean("counted")) } }.orEmpty(),
        )
    }.getOrDefault(Status())

    /** The phone told apart across reinstalls: a hash of its Android ID for this app (never the
     *  ID itself). The same one the beta trial codes use. A phone that gives no Android ID gets
     *  an id drawn once and kept (not the same hash for all such phones). */
    fun device(context: Context): String {
        @android.annotation.SuppressLint("HardwareIds")
        val id = android.provider.Settings.Secure.getString(context.contentResolver, android.provider.Settings.Secure.ANDROID_ID).orEmpty().trim()
        val seed = if (id.isNotEmpty()) id else "install:" + installId(context)
        return java.security.MessageDigest.getInstance("SHA-256").digest("mosaik-trial:$seed".toByteArray()).joinToString("") { "%02x".format(it) }
    }

    @Synchronized
    private fun installId(context: Context): String {
        val p = prefs(context)
        p.getString("install_id", null)?.let { return it }
        val made = ByteArray(16).also { java.security.SecureRandom().nextBytes(it) }.joinToString("") { "%02x".format(it) }
        p.edit().putString("install_id", made).commit()
        return made
    }

    private suspend fun engine(): app.omnichat.rs.Engine? = (OmniApp.instance.core() as? app.omnichat.engine.RustEngine)?.engine

    /** The figures kept from the last answer, without asking the server. */
    suspend fun load() = withContext(Dispatchers.IO) {
        engine()?.let { e -> runCatching { _state.value = parse(e.referralStatus()) } }
    }

    /**
     * When Mosaik is opened, with the number of networks connected: the server's daily call (the
     * engine makes it at most once a UTC day unless [force]); asked again at once when this
     * phone's invitation may now count. Then the invitation code waiting, if any.
     */
    suspend fun opened(context: Context, networks: Int, force: Boolean = false) = withContext(Dispatchers.IO) {
        val e = engine() ?: return@withContext
        val dev = device(context)
        val before = _state.value
        val due = before.invited && !before.validated && before.daysUsed >= before.needDays && networks >= before.needNetworks
        runCatching { _state.value = parse(e.premiumWelcome(dev, networks.coerceAtLeast(0).toUInt(), force || due)) }
            .onFailure { android.util.Log.w("mosaik-ref", "welcome: ${it.message}") }
        // A code waiting since an accepted link or the welcome screen: sent until the server has
        // it, never once this phone has a referrer.
        if (_state.value.invited) setPendingCode(context, null, null)
        pendingCode(context)?.let { (code, ticket) ->
            val r = enter(context, code, ticket)
            if (r !is Outcome.Failed || r.final) setPendingCode(context, null, null)
            lastInviteResult.value = r
        }
    }

    /** Mosaik brought to the front: the daily call, with the networks connected now. Only real
     *  openings count as days of use (the engine's service runs in the background too). */
    fun appOpened(context: Context) {
        val app = context.applicationContext
        OmniApp.instance.scope.launch {
            val nets = runCatching {
                val arr = org.json.JSONArray(OmniApp.instance.core().networks())
                (0 until arr.length()).map { arr.getJSONObject(it) }
                    .count { (it.optJSONArray("logins")?.length() ?: 0) > 0 && !it.optBoolean("paused") }
            }.getOrDefault(0)
            opened(app, nets)
        }
    }

    /**
     * An invitation link opened Mosaik (mosaik://invite?code=…). Nothing is sent yet: any web
     * page or message can open such a link, so the person confirms first ([linkOffer], then
     * [acceptLink]). Ignored when this phone already has a referrer or can't take a code.
     */
    fun offerFromLink(context: Context, code: String, ticket: String) {
        val s = _state.value
        if (s.known && (s.invited || !s.canEnterCode || !s.programme)) return
        if (pendingCode(context) != null) return
        linkOffer.value = code to ticket
    }

    /** The invitation from a link waiting for the person's yes or no (code, ticket). */
    val linkOffer = MutableStateFlow<Pair<String, String>?>(null)

    /** The person accepted the invitation of [linkOffer]: sent once (kept until the server has it). */
    fun acceptLink(context: Context) {
        val (code, ticket) = linkOffer.value ?: return
        linkOffer.value = null
        if (_state.value.invited) return
        fromLink(context, code, ticket)
    }

    fun declineLink() { linkOffer.value = null }

    /** An accepted invitation: the code is kept until the server has it. */
    private fun fromLink(context: Context, code: String, ticket: String) {
        val app = context.applicationContext
        setPendingCode(app, code, ticket)
        OmniApp.instance.scope.launch {
            val r = enter(app, code, ticket)
            if (r !is Outcome.Failed || r.final) setPendingCode(app, null, null)
            lastInviteResult.value = r
        }
    }

    sealed interface Outcome {
        data object Done : Outcome
        /** The server wants its invitation page opened first (its check that a person is there). */
        data class OpenPage(val url: String) : Outcome
        /** [final]: retrying won't help (unknown code, own code, already invited…). */
        data class Failed(val message: String, val final: Boolean) : Outcome
    }

    /** The outcome of an invitation from a link, for the screen that shows it once. */
    val lastInviteResult = MutableStateFlow<Outcome?>(null)

    /** An invitation code, from a link (with the page's ticket) or typed. */
    suspend fun enter(context: Context, code: String, ticket: String = ""): Outcome = withContext(Dispatchers.IO) {
        val e = engine() ?: return@withContext Outcome.Failed(tr("Mosaik is still starting. Try again in a moment."), false)
        val clean = code.uppercase().filter { it.isLetterOrDigit() }
        if (clean.length < 4) return@withContext Outcome.Failed(tr("This invitation code doesn't exist."), true)
        try {
            val o = JSONObject(e.referralInvite(device(context), clean, ticket))
            if (o.has("page")) return@withContext Outcome.OpenPage(o.optString("page"))
            _state.value = parse(o.toString())
            Analytics.track("feature_used", "invite_code")
            Outcome.Done
        } catch (t: Throwable) {
            val msg = t.message.orEmpty()
            val known = mapOf(
                "this invitation code doesn't exist" to tr("This invitation code doesn't exist."),
                "this is your own invitation code" to tr("This is your own invitation code."),
                "this phone already used an invitation code" to tr("This phone already used an invitation code."),
                "an invitation code can be entered during the first week only" to tr("An invitation code can be entered during the first week only."),
                "this person was invited by you" to tr("This person was invited by you."),
                "the referral programme has ended" to tr("The referral programme has ended."),
            ).entries.firstOrNull { msg.contains(it.key) }
            if (known != null) Outcome.Failed(known.value, true)
            else Outcome.Failed(tr("Couldn't reach Mosaik's server. Check your connection and try again."), false)
        }
    }

    // ---- The code waiting until the engine runs (a link opened, or typed on the welcome screen) ----

    private fun prefs(context: Context) = context.getSharedPreferences("referral", Context.MODE_PRIVATE)

    fun pendingCode(context: Context): Pair<String, String>? =
        prefs(context).getString("code", null)?.let { it to prefs(context).getString("ticket", "").orEmpty() }

    fun setPendingCode(context: Context, code: String?, ticket: String?) {
        prefs(context).edit().apply { if (code == null) { remove("code"); remove("ticket") } else { putString("code", code); putString("ticket", ticket.orEmpty()) } }.apply()
    }

    // ---- Suggesting to share, at the moments that matter ----

    /**
     * The moments the inbox's invitation tip comes at: right after something good, never at
     * random, never while an account has a problem, never in the first minutes.
     * [FRIEND]: a friend invited just counted (shown even after the tip was opened).
     * [PREMIUM_ENDED]: the Premium given here just ended (the gift brings it back).
     * [NETWORK]: one more network just connected, from the second one (all chats in one place).
     * [EARLY]: the 3rd day of use (the app has been kept: the moment most people still invite).
     * [HABIT]: the 7th day of use.
     */
    enum class Moment(val key: String) { FRIEND("friend"), PREMIUM_ENDED("premium_ended"), NETWORK("network"), EARLY("early"), HABIT("habit") }

    private const val DAY = 86_400_000L

    /**
     * The moment to suggest inviting friends now, or null. [networks]: connected now;
     * [problems]: an account shows a problem. At most 6 tips in all and one in 3 days, none once
     * the tip was opened, except a friend counting (at most one a day).
     */
    fun suggestionMoment(context: Context, networks: Int, problems: Boolean): Moment? {
        val s = _state.value
        val p = prefs(context)
        val now = System.currentTimeMillis()
        val first = Prefs.firstSeen(context)
        val e = p.edit()
        // Friends counted so far: the first look sets where to count from.
        if (!p.contains("tip_ok")) e.putInt("tip_ok", s.ok)
        // Networks: a new install counts from one, a phone updating from what it has now.
        if (!p.contains("tip_nets")) e.putInt("tip_nets", if (now - first < DAY) minOf(networks, 1) else networks)
        e.apply()
        // One more network: a moment for a day, then it counts as seen.
        val marked = p.getInt("tip_nets", networks)
        if (networks > marked) {
            if (p.getLong("tip_nets_at", 0) == 0L) p.edit().putLong("tip_nets_at", now).apply()
            else if (now - p.getLong("tip_nets_at", 0) > DAY) p.edit().putInt("tip_nets", networks).putLong("tip_nets_at", 0).apply()
        }
        if (!s.known || !s.programme || Premium.state.value.dev) return null
        if (problems || now - first < 30 * 60_000L) return null
        val last = p.getLong("suggested_at", 0)
        if (s.ok > p.getInt("tip_ok", s.ok) && now - last > DAY) return Moment.FRIEND
        val times = p.getInt("suggest_times", if (p.getBoolean("suggested", false)) 1 else 0)
        if (p.getBoolean("suggest_opened", false) || times >= 6 || now - last < 3 * DAY) return null
        val free = Premium.state.value.level == Premium.FREE
        if (free && s.until in 1 until now && now - s.until < 3 * DAY && !p.getBoolean("tip_ended", false)) return Moment.PREMIUM_ENDED
        if (networks >= 2 && networks > p.getInt("tip_nets", networks) && p.getLong("tip_nets_at", 0) > 0) return Moment.NETWORK
        if (s.daysUsed >= 7 && !p.getBoolean("tip_habit", false)) return Moment.HABIT
        if (s.daysUsed in 3..6 && !p.getBoolean("tip_early", false)) return Moment.EARLY
        return null
    }

    /** The tip was shown at [moment]. */
    fun suggested(context: Context, moment: Moment, networks: Int) {
        val p = prefs(context)
        val e = p.edit().putLong("suggested_at", System.currentTimeMillis()).putBoolean("suggested", true)
        when (moment) {
            Moment.FRIEND -> e.putInt("tip_ok", _state.value.ok)
            Moment.PREMIUM_ENDED -> e.putBoolean("tip_ended", true)
            Moment.NETWORK -> e.putInt("tip_nets", networks).putLong("tip_nets_at", 0)
            Moment.EARLY -> e.putBoolean("tip_early", true)
            Moment.HABIT -> e.putBoolean("tip_habit", true).putBoolean("tip_early", true)
        }
        if (moment != Moment.FRIEND) e.putInt("suggest_times", p.getInt("suggest_times", if (p.getBoolean("suggested", false)) 1 else 0) + 1)
        e.apply()
    }

    /** The tip was opened: only a friend counting brings it back. */
    fun suggestionOpened(context: Context) = prefs(context).edit().putBoolean("suggest_opened", true).apply()

    // ---- Offering it where a paid feature is touched ----

    /** Whether inviting friends can unlock Premium here: a free phone, the programme running. */
    fun canEarnPremium(): Boolean {
        val s = _state.value
        val p = Premium.state.value
        return s.known && s.programme && !p.dev && p.level == Premium.FREE
    }

    /** The two-choice sheet ("get it free" or buy) at most once a day; other times a smaller link. */
    fun gateOfferDue(context: Context): Boolean =
        canEarnPremium() && System.currentTimeMillis() - prefs(context).getLong("gate_offer_at", 0) > 86_400_000L

    fun gateOffered(context: Context) = prefs(context).edit().putLong("gate_offer_at", System.currentTimeMillis()).apply()

    /** Android's share sheet with the invitation link. */
    fun share(context: Context) {
        val s = _state.value
        if (!s.known) return
        val text = tr("Free Premium on Mosaik! All your chats (WhatsApp, Instagram, Messenger, Telegram…) in one app. Install it with my link and get up to %1\$s days of Premium for free: %2\$s", s.welcomeDays + s.inviteeDays, s.link)
        val send = android.content.Intent(android.content.Intent.ACTION_SEND).setType("text/plain").putExtra(android.content.Intent.EXTRA_TEXT, text)
        context.startActivity(android.content.Intent.createChooser(send, tr("Invite friends")).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
        Analytics.track("feature_used", "invite_share")
    }

    // ---- The leaderboard (POST /leaderboard on the licence server) ----

    data class Entry(val rank: Int, val name: String, val n: Int, val me: Boolean)

    data class Me(
        val name: String, val show: Boolean, val listed: Boolean, val month: Int, val all: Int,
        val rankMonth: Int, val rankAll: Int, val won: List<Pair<String, Int>>,
    )

    data class Board(
        /** "2027-06": the month of [topMonth] (UTC). */
        val month: String,
        /** The monthly bonus: how many of the best win it, and its days (0: none). */
        val winners: Int, val bonusDays: Int,
        val topMonth: List<Entry>, val topAll: List<Entry>,
        val lastMonth: String, val lastTop: List<Entry>,
        val me: Me?,
    )

    private fun entries(a: org.json.JSONArray?): List<Entry> = a?.let { arr ->
        (0 until arr.length()).mapNotNull { arr.optJSONObject(it) }.map { Entry(it.optInt("rank"), it.optString("name"), it.optInt("n"), it.optBoolean("me")) }
    }.orEmpty()

    private fun parseBoard(o: JSONObject): Board {
        val m = o.optJSONObject("me")
        val last = o.optJSONObject("lastMonth")
        return Board(
            o.optString("month"), o.optInt("winners"), o.optInt("bonusDays"),
            entries(o.optJSONArray("topMonth")), entries(o.optJSONArray("topAll")),
            last?.optString("month").orEmpty(), entries(last?.optJSONArray("top")),
            m?.let {
                val won = it.optJSONArray("won")
                Me(
                    it.optString("name"), it.optBoolean("show"), it.optBoolean("listed"), it.optInt("month"), it.optInt("all"),
                    it.optInt("rankMonth"), it.optInt("rankAll"),
                    won?.let { w -> (0 until w.length()).mapNotNull { w.optJSONObject(it) }.map { x -> x.optString("month") to x.optInt("place") } }.orEmpty(),
                )
            },
        )
    }

    /** A call to the licence server (through the engine, which adds this install's ID). */
    private suspend fun server(path: String, body: JSONObject): JSONObject {
        if (Premium.state.value.plansUrl.isEmpty()) error(tr("Couldn't reach Mosaik's server. Check your connection and try again."))
        return runCatching { Premium.server(path, body) }.getOrElse { e ->
            val err = e.message.orEmpty()
            error(
                when {
                    err.contains("name can't be used") -> tr("This name can't be used: 2 to 20 letters or digits, no links.")
                    err.contains("choose a name") -> tr("Choose a name to appear on the leaderboard.")
                    err.contains("too many") -> tr("Too many tries today. Try again tomorrow.")
                    err.contains("programme has ended") -> tr("The referral programme has ended.")
                    else -> tr("Couldn't reach Mosaik's server. Check your connection and try again.")
                },
            )
        }
    }

    /** The best inviters and this phone's place. */
    suspend fun board(context: Context): Result<Board> = runCatching {
        parseBoard(server("/leaderboard", JSONObject().put("device", device(context))))
    }

    /** Whether this phone appears on the leaderboard, and under which name. */
    suspend fun setBoard(context: Context, show: Boolean, name: String): Result<Board> = runCatching {
        parseBoard(server("/leaderboard/me", JSONObject().put("device", device(context)).put("show", show).put("name", name.trim())))
    }

    /** The name as the server will take it, checked here first (2 to 20 letters, no links). */
    fun nameOk(name: String): Boolean {
        val n = name.trim()
        if (n.codePointCount(0, n.length) !in 2..20) return false
        if (!n.first().isLetterOrDigit() || n.any { !(it.isLetterOrDigit() || it == ' ' || it == '_' || it == '-' || it == '\'') }) return false
        val flat = n.lowercase().filter { it.isLetterOrDigit() }
        return listOf("http", "www", "mosaik", "admin", "support", "moderat", "official", "staff").none { it in flat }
    }
}
