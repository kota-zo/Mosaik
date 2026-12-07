package app.omnichat

import android.content.Context
import android.util.Log
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * The paid features' data (quick replies, client cards, the Instagram audience) and the locked
 * chats live in the engine, which checks the plan before reading or writing them
 * (engine_paid.rs): the app only shows them. Without the plan they read as empty; nothing is
 * deleted, and they come back with the plan.
 *
 * Older versions kept them in the app's own files: they move into the engine once, at start,
 * whatever the plan, and the old copy goes only once the engine holds all of it.
 */
object PaidStore {
    private const val TAG = "PaidStore"

    /** The engine's own object, once open (null before, or with the Go engine). */
    fun engine(): app.omnichat.rs.Engine? = (OmniApp.instance.coreIfOpen() as? app.omnichat.engine.RustEngine)?.engine

    /** Changes each time the data was read again (a plan change, a merge, a write). */
    val version = MutableStateFlow(0)

    /** A feature's items, `{key: value}`; empty without the plan (or before the engine opens). */
    fun items(feature: String): Map<String, String> = runCatching {
        val o = JSONObject(engine()?.paidItems(feature) ?: return emptyMap())
        o.keys().asSequence().associateWith { o.getString(it) }
    }.getOrDefault(emptyMap())

    fun item(feature: String, key: String): String = runCatching { engine()?.paidItem(feature, key) }.getOrNull().orEmpty()

    /** False when the engine refused (no plan). */
    fun put(feature: String, key: String, value: String): Boolean = runCatching { engine()!!.setPaidItem(feature, key, value) }.isSuccess

    fun putAll(feature: String, items: Map<String, String>): Boolean = runCatching {
        engine()!!.setPaidItems(feature, JSONObject(items as Map<*, *>).toString())
    }.isSuccess

    /** Reads everything again (plan changed, chats merged): the screens follow [version]. */
    fun reload() {
        OmniApp.instance.scope.launch(Dispatchers.IO) {
            QuickReplies.reload()
            ContactNotes.reload()
            Shield.reloadLocks()
            version.value++
        }
    }

    // ---- From older versions ----

    /** Brings what older versions kept in the app into the engine (once; safe to run again). */
    suspend fun migrate(context: Context) = withContext(Dispatchers.IO) {
        val e = engine() ?: return@withContext
        val quick = context.getSharedPreferences("mosaik_quick_replies", Context.MODE_PRIVATE)
        quick.getString("list", null)?.let { raw ->
            val items = runCatching {
                val a = JSONArray(raw)
                (0 until a.length()).map { a.getJSONObject(it) }.associate { it.getString("shortcut") to it.getString("text") }
            }.getOrNull()
            if (items != null && move(e, "quick_replies", items)) quick.edit().remove("list").apply()
        }
        val cards = context.getSharedPreferences("mosaik_cards", Context.MODE_PRIVATE)
        val cardItems = cards.all.mapNotNull { (k, v) -> (v as? String)?.let { k to it } }.toMap()
        if (cardItems.isNotEmpty() && move(e, "cards", cardItems)) cards.edit().apply { cardItems.keys.forEach { remove(it) } }.apply()
        val shield = context.getSharedPreferences("shield", Context.MODE_PRIVATE)
        shield.getString("locked", null)?.let { raw ->
            val ids = runCatching { JSONArray(raw).let { a -> (0 until a.length()).map { a.getString(it) } } }.getOrNull()
            if (ids != null && move(e, "chat_lock", ids.associateWith { "" })) shield.edit().remove("locked").apply()
        }
        val files = File(context.filesDir, "audience").listFiles { f -> f.name.endsWith(".json") }.orEmpty().toList()
        val read = files.mapNotNull { f -> runCatching { f.nameWithoutExtension to f.readText() }.getOrNull() }.toMap()
        if (read.isNotEmpty() && read.size == files.size && move(e, "audience", read)) files.forEach { it.delete() }
        reload()
    }

    /** Imports (once per feature) and checks: true when the engine holds every item as given. */
    private fun move(e: app.omnichat.rs.Engine, feature: String, items: Map<String, String>): Boolean {
        if (items.isEmpty()) return true
        val json = JSONObject(items as Map<*, *>).toString()
        // Refused once already done: what this copy holds is checked all the same.
        runCatching { e.paidImport(feature, json) }
        val held = runCatching { e.paidVerify(feature, json).toInt() }.getOrDefault(0)
        if (held != items.size) Log.w(TAG, "$feature: ${items.size - held} of ${items.size} not in the engine yet, old copy kept")
        return held == items.size
    }
}
