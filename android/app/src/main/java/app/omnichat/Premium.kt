package app.omnichat

import android.content.Context
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.withContext
import org.json.JSONObject

/**
 * Premium: the licence lives in the native engine, which checks it (signature, this phone,
 * expiry, Omnichat's own APK) and refuses the premium features it runs itself (ghost mode,
 * scheduled messages, view once without telling). The app only mirrors its answer here.
 */
object Premium {
    /** Each feature and the tier that unlocks it. */
    enum class Feature(val tier: Int) {
        // Plus
        SCHEDULED(PLUS), GHOST_READ_TYPING(PLUS), REMINDERS(PLUS), MORE_ACCOUNTS(PLUS), SNAP_AUTO_SAVE(PLUS),
        // Premium
        GHOST_MODE(PREMIUM), GHOST_VIEW_ONCE(PREMIUM), SAVE_MEDIA(PREMIUM), DOWNLOAD_STORIES(PREMIUM),
        KEEP_REPLIED_STORIES(PREMIUM), KEEP_DELETED(PREMIUM), ACTIVITY(PREMIUM), UNLIMITED_ACCOUNTS(PREMIUM),
    }

    const val FREE = 0
    const val PLUS = 1
    const val PREMIUM = 2
    /** Extra Privacy: all of Premium, and the protections of [Shield]. */
    const val PRIVACY = 3

    data class State(
        val active: Boolean = false,
        val plan: String = "",
        val expires: Long = 0,
        val key: String = "",
        val reason: String = "",
        val dev: Boolean = false,
        /** "plus", "premium" or "privacy" while active. */
        val tier: String = "",
        /** Where the plans and prices offered to this phone are read. */
        val plansUrl: String = "",
        val subscription: String = "",
    ) {
        val christmas: Boolean get() = active && plan == "privacy_christmas"
        val privateAnalytics: Boolean get() = level == PRIVACY && !christmas
        val level: Int get() = when {
            !active -> FREE
            tier == "plus" -> PLUS
            tier == "privacy" -> PRIVACY
            else -> PREMIUM
        }
    }

    private val _state = MutableStateFlow(State())
    val state: StateFlow<State> = _state

    fun has(@Suppress("UNUSED_PARAMETER") context: Context, feature: Feature): Boolean = _state.value.level >= feature.tier

    fun has(feature: Feature): Boolean = _state.value.level >= feature.tier

    /** Accounts of one network the current tier allows (0: no limit). */
    fun accountLimit(): Int = when (_state.value.level) {
        PREMIUM, PRIVACY -> 0
        PLUS -> 3
        else -> 1
    }

    /** Reads the engine's licence state again (at start, after a purchase, from the screen). */
    suspend fun refresh(core: app.omnichat.engine.EngineApi): State = withContext(Dispatchers.IO) {
        val o = runCatching { JSONObject(core.premiumStatus()) }.getOrNull() ?: JSONObject()
        State(
            o.optBoolean("active"), o.optString("plan"), o.optLong("expires"), o.optString("key"),
            o.optString("reason"), o.optBoolean("dev"), o.optString("tier").ifEmpty { if (o.optBoolean("active")) "premium" else "" },
            o.optString("plans"), o.optString("subscription"),
        ).also {
            val changed = it.level != _state.value.level
            _state.value = it
            // The paid features' data reads again with the new plan (empty without it).
            if (changed) PaidStore.reload()
        }
    }

    /**
     * The buyer's subscription page on Stripe (change plan, cancel, card, invoices); with [plan],
     * it opens on the confirmation of that change, where Stripe shows what it costs.
     */
    suspend fun portal(key: String, plan: String = ""): String {
        val req = JSONObject().put("key", key)
        if (plan.isNotEmpty()) req.put("plan", plan)
        return server("/portal", req).getString("url")
    }

    /**
     * A call to the licence server, through the engine: it adds this install's ID to the body
     * (a POST, never in the address). Throws the server's error.
     */
    suspend fun server(path: String, body: JSONObject = JSONObject()): JSONObject = withContext(Dispatchers.IO) {
        val engine = (OmniApp.instance.core() as? app.omnichat.engine.RustEngine)?.engine
        require(engine != null && _state.value.plansUrl.isNotEmpty()) { "no licence server in this build" }
        JSONObject(engine.premiumRequest(path, body.toString()))
    }

    /** A plan as the licence server offers it to this phone. */
    data class Plan(
        val id: String, val tier: String, val period: String, val amount: Long, val currency: String, val trialDays: Int,
        /** An offer on the first paid month (the server's PROMO, e.g. Christmas): its name, its
         *  reduction in percent (0: an amount), that month's price, until when (Unix seconds),
         *  and the badge's title by language code (empty: the app's own text for the name). */
        val promo: String = "", val promoPercent: Int = 0, val firstAmount: Long = 0, val promoUntil: Long = 0,
        val promoTitles: Map<String, String> = emptyMap(),
        /** Months at [firstAmount] (1: the first one only). */
        val promoMonths: Int = 1,
    ) {
        /** Whether the offer runs now. */
        val hasPromo: Boolean get() = promo.isNotEmpty() && firstAmount < amount && promoUntil * 1000 > System.currentTimeMillis()
    }

    /** The plans with their prices (from Stripe, through the licence server); empty offline. */
    suspend fun plans(): List<Plan> = withContext(Dispatchers.IO) {
        if (_state.value.plansUrl.isEmpty()) return@withContext emptyList()
        runCatching {
            val arr = server("/plans").optJSONArray("plans") ?: org.json.JSONArray()
            (0 until arr.length()).map { i ->
                val p = arr.getJSONObject(i)
                val o = p.optJSONObject("promo")
                Plan(
                    p.optString("id"), p.optString("tier"), p.optString("period"), p.optLong("amount"), p.optString("currency"), p.optInt("trialDays"),
                    o?.optString("name").orEmpty(), o?.optInt("percent") ?: 0, o?.optLong("firstAmount") ?: 0, o?.optLong("until") ?: 0,
                    o?.optJSONObject("title")?.let { t -> t.keys().asSequence().associateWith { t.optString(it).trim().take(40) }.filterValues { it.isNotEmpty() } }.orEmpty(),
                    (o?.optInt("months") ?: 1).coerceIn(1, 12),
                )
            }
        }.getOrDefault(emptyList())
    }
}
