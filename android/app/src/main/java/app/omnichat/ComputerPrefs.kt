package app.omnichat

import android.content.Context
import android.content.SharedPreferences
import kotlinx.coroutines.launch
import org.json.JSONObject

/**
 * The app's settings a paired computer can take (the engine's `link_import_settings`, offered
 * when the computer is linked): kept in the engine (`set_shared_prefs`) at start and again at
 * each change. Ghost mode, Snapchat's automatic saving and Labs are the engine's own already.
 */
internal object ComputerPrefs {
    private val KEYS = setOf("theme_mode", "show_snaps_in_all", "notif_snaps", "experimental_networks", "language", "apply_mosaik_everywhere")

    // Held: SharedPreferences keeps its listeners weakly.
    private var listener: SharedPreferences.OnSharedPreferenceChangeListener? = null

    fun start(context: Context, engine: app.omnichat.rs.Engine) {
        push(context, engine)
        val l = SharedPreferences.OnSharedPreferenceChangeListener { _, key -> if (key in KEYS) push(context, engine) }
        listener = l
        context.getSharedPreferences("settings", Context.MODE_PRIVATE).registerOnSharedPreferenceChangeListener(l)
        context.getSharedPreferences("mosaik_language", Context.MODE_PRIVATE).registerOnSharedPreferenceChangeListener(l)
    }

    private fun push(context: Context, engine: app.omnichat.rs.Engine) {
        val json = JSONObject()
            .put("theme", Prefs.themeMode(context)) // "system", "dark" or "light"
            .put("snaps_in_all", Prefs.showSnapsInAll(context))
            .put("notif_snaps", Prefs.notifSnaps(context))
            .put("experimental_networks", Prefs.experimentalNetworks(context))
            .put("language", I18n.chosen(context)) // "" for the phone's language
            .put("mosaik_everywhere", Prefs.applyMosaikEverywhere(context))
            .toString()
        OmniApp.instance.scope.launch { runCatching { engine.setSharedPrefs(json) } }
    }
}
