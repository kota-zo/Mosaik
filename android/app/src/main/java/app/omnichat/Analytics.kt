package app.omnichat

import android.content.Context
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap

/**
 * Privacy-first, in-house product analytics sent to Mosaik's own Cloudflare Worker (`/events`).
 *
 * Collects only anonymous aggregate counts (app opens, connected network types, active tabs,
 * feature usage, paywall/upsell funnel) — never message content, contacts, usernames, or IDs.
 * Nothing in a batch tells one phone from another: the phone itself says "first batch of the
 * day" (for the daily count of people), so no install ID is sent.
 * Only after an explicit choice on the welcome screen or in About.
 *
 * Counted here, sent rarely: events are summed on the phone (event, property → count) and the
 * sums go in one request at most every [SEND_EVERY_MS], or when the UTC day changes, so each
 * day's counts stay that day's. What wasn't sent yet is kept across restarts.
 */
object Analytics {
    private const val SEND_EVERY_MS = 6 * 3600_000L
    private const val CHECK_EVERY_MS = 30 * 60_000L
    private const val MAX_KINDS = 200
    private const val SEP = '\u0000'

    private val counts = ConcurrentHashMap<String, Int>()
    @Volatile private var appRef: OmniApp? = null
    @Volatile private var enabledCached: Boolean = false
    private val lock = Any()

    fun init(app: OmniApp, scope: CoroutineScope) {
        appRef = app
        enabledCached = isEnabled(app)
        if (enabledCached) restore(app) else drop()
        track("app_open")
        // Crashes since the last start (their error's class name, counted by the handler).
        prefs(app).getString("crashes", null)?.let { raw ->
            runCatching { val o = JSONObject(raw); for (k in o.keys()) repeat(o.optInt(k).coerceIn(0, 20)) { track("app_crash", k) } }
            prefs(app).edit().remove("crashes").apply()
        }
        scope.launch {
            delay(20_000)
            flush()
            while (true) {
                delay(CHECK_EVERY_MS)
                flush()
            }
        }
    }

    private fun prefs(context: Context) = context.getSharedPreferences("analytics", Context.MODE_PRIVATE)

    fun isEnabled(context: Context): Boolean = prefs(context).getBoolean("enabled", false)

    /** The opt-out: what is waiting is dropped too. */
    fun setEnabled(context: Context, enabled: Boolean) {
        enabledCached = enabled
        prefs(context).edit().putBoolean("enabled", enabled).apply()
        if (!enabled) drop()
    }

    /** Extra Privacy: nothing is counted, and what was waiting is not sent. */
    fun drop() {
        counts.clear()
        appRef?.let { prefs(it).edit().remove("pending").remove("pending_day").remove("crashes").apply() }
    }

    private fun today(): String = java.time.LocalDate.now(java.time.ZoneOffset.UTC).toString()

    /** True once a day: how the server counts people without knowing them. */
    private fun firstToday(context: Context): Boolean {
        val day = today()
        val p = prefs(context)
        if (p.getString("day", "") == day) return false
        p.edit().putString("day", day).apply()
        return true
    }

    fun track(name: String, prop: String = "") {
        // Nothing at all is counted while the private space is open.
        if (!enabledCached || Premium.state.value.privateAnalytics || PrivateSpace.isOpen) return
        val k = "$name$SEP$prop"
        if (counts.size >= MAX_KINDS && !counts.containsKey(k)) return
        counts.merge(k, 1, Int::plus)
    }

    // Only the local UTC day survives. Neither it nor a device identifier leaves the phone.
    @Synchronized
    fun foreground(newInstall: Boolean) {
        val app = appRef ?: return
        if (!enabledCached || Premium.state.value.privateAnalytics || PrivateSpace.isOpen) return
        val p = prefs(app)
        val day = java.time.LocalDate.now(java.time.ZoneOffset.UTC).toEpochDay()
        if (!p.contains("first_day")) {
            if (!newInstall) return
            p.edit().putLong("first_day", day).apply()
            track("first_open")
        }
        when (day - p.getLong("first_day", day)) {
            1L -> milestone("retention_d1")
            7L -> milestone("retention_d7")
        }
    }

    @Synchronized
    fun milestone(name: String) {
        val app = appRef ?: return
        if (!enabledCached || Premium.state.value.privateAnalytics || PrivateSpace.isOpen) return
        val p = prefs(app)
        if (!p.contains("first_day") || p.getBoolean(name, false)) return
        p.edit().putBoolean(name, true).apply()
        track(name)
    }

    fun feature(name: String) = track("feature_used", name)

    /** The app stopped on an error: its class name, kept for the next start (commit: the
     *  process is about to end). Nothing when the statistics are off. */
    fun crashed(context: Context, error: Throwable) {
        if (!isEnabled(context) || Premium.state.value.privateAnalytics) return
        val kind = (error.javaClass.simpleName.ifEmpty { "error" }).lowercase(Locale.ROOT).take(40)
        val p = prefs(context)
        val o = runCatching { JSONObject(p.getString("crashes", "{}")!!) }.getOrDefault(JSONObject())
        o.put(kind, o.optInt(kind) + 1)
        p.edit().putString("crashes", o.toString()).commit()
    }

    /** An account the network signed out (or that can't connect), once per network and start:
     *  how often each network drops its sessions, which reports alone didn't show. */
    fun accountProblem(network: String, signedOut: Boolean) {
        val k = "$network:$signedOut"
        if (!reportedProblems.add(k)) return
        track(if (signedOut) "network_lost" else "network_error", network)
    }
    private val reportedProblems = java.util.Collections.synchronizedSet(mutableSetOf<String>())

    /** A login that failed, by network and where it stopped (no text of the error). */
    fun loginFailed(network: String, step: String, kind: String = "") =
        track("login_failed", listOf(network, step.take(16), kind.take(10)).filter { it.isNotEmpty() }.joinToString(":"))
    fun tabView(network: String) = track("tab_view", network.ifEmpty { "all" })
    fun upsellShown(perk: String) = track("upsell_shown", perk)
    fun upsellClicked(perk: String) = track("upsell_clicked", perk)
    fun paywallOpened(source: String = "settings") = track("paywall_opened", source)
    // checkout_started is the historical button click. Never count URLs, session IDs or
    // exception text. Launch means Android accepted the intent, not that Stripe rendered.
    enum class CheckoutStep {
        STARTED, SESSION_READY, SESSION_FAILED, INVALID_URL, TEST_BLOCKED, LAUNCHED,
        LAUNCH_FAILED, CLAIM_FAILED, RESUME_PENDING, EXPIRED, LICENCE_SAVED,
    }
    fun checkout(step: CheckoutStep, plan: String = "") {
        val safePlan = plan.takeIf { it.matches(Regex("(plus|premium|privacy)_(monthly|yearly)")) }.orEmpty()
        track("checkout_" + step.name.lowercase(Locale.ROOT), safePlan)
    }

    /** What wasn't sent before the app was closed. */
    private fun restore(app: OmniApp) {
        val raw = prefs(app).getString("pending", null) ?: return
        runCatching {
            val o = JSONObject(raw)
            for (k in o.keys()) counts.merge(k, o.optInt(k), Int::plus)
        }
    }

    private fun save(app: OmniApp) {
        val o = JSONObject()
        for ((k, v) in counts) o.put(k, v)
        val p = prefs(app).edit().putString("pending", o.toString())
        if (prefs(app).getString("pending_day", "").isNullOrEmpty()) p.putString("pending_day", today())
        p.apply()
    }

    /** Called often (going to the background, every half hour): sends only when due. */
    suspend fun flush() {
        val app = appRef ?: return
        if (Premium.state.value.privateAnalytics) { drop(); return }
        if (!enabledCached || PrivateSpace.isOpen) return
        synchronized(lock) {
            if (counts.isEmpty()) return
            save(app)
            val p = prefs(app)
            val dayChanged = p.getString("pending_day", today()) != today()
            val due = System.currentTimeMillis() - p.getLong("sent_at", 0) >= SEND_EVERY_MS
            if (!dayChanged && !due) return
        }
        send(app)
    }

    private suspend fun send(app: OmniApp) {
        val batch = HashMap<String, Int>()
        synchronized(lock) {
            for (k in counts.keys.toList()) counts.remove(k)?.let { batch[k] = it }
            prefs(app).edit().remove("pending").remove("pending_day").putLong("sent_at", System.currentTimeMillis()).apply()
        }
        if (batch.isEmpty() || !enabledCached || Shield.unlocked || PrivateSpace.isOpen) return
        val arr = JSONArray()
        for ((k, n) in batch) {
            val name = k.substringBefore(SEP)
            val prop = k.substringAfter(SEP, "")
            arr.put(JSONObject().put("name", name).put("n", n).apply { if (prop.isNotEmpty()) put("prop", prop) })
        }
        val st = Premium.state.value
        val plan = when {
            st.plan.isNotEmpty() -> st.plan
            st.level == Premium.PREMIUM -> "premium"
            st.level == Premium.PLUS -> "plus"
            else -> "free"
        }
        val payload = JSONObject()
            .put("version", BuildConfig.VERSION_NAME)
            .put("locale", Locale.getDefault().language.lowercase(Locale.ROOT))
            .put("plan", plan)
            .put("sdk", android.os.Build.VERSION.SDK_INT.toString())
            .put("first", firstToday(app))
            .put("counts", arr)
        runCatching { (app.core() as? app.omnichat.engine.RustEngine)?.trackAnalytics(payload.toString()) }
    }
}
