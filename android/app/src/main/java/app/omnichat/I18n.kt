package app.omnichat

import android.content.Context
import java.util.Locale

/**
 * The app's texts are written in English in the code and looked up here for the chosen
 * language: the phone's, unless the user picked another in Settings. An unknown text is shown
 * as it is, so engine texts (message previews...) can go through [tr] too. Arguments fill
 * %1$s, %2$s... in the translation.
 */
fun tr(english: String, vararg args: Any?): String {
    val text = I18n.table?.get(english) ?: english
    return if (args.isEmpty()) text else runCatching { String.format(text, *args) }.getOrDefault(text)
}

object I18n {
    /** The languages the app is translated into, by code; English is the texts themselves. */
    val languages = listOf("en", "fr", "de", "es", "it", "pt")

    /** The table in use, null for English. Set at start and when the user changes language. */
    @Volatile var table: Map<String, String>? = tableFor(Locale.getDefault().language)
        private set

    private fun tableFor(code: String): Map<String, String>? = when (code) {
        "fr" -> I18nFr.table
        "de" -> I18nDe.table
        "es" -> I18nEs.table
        "it" -> I18nIt.table
        "pt" -> I18nPt.table
        else -> null
    }

    private fun prefs(context: Context) = context.getSharedPreferences("mosaik_language", Context.MODE_PRIVATE)

    /** The user's choice: a code of [languages], or "" for the phone's language. */
    fun chosen(context: Context): String = prefs(context).getString("language", "").orEmpty()

    /** Applies the chosen language (at start, before any screen). The phone's own locale is kept
     *  for its region, so dates and numbers keep the phone's format unless the language changes. */
    fun apply(context: Context) {
        val code = chosen(context)
        if (code.isNotEmpty() && code != Locale.getDefault().language) Locale.setDefault(Locale.forLanguageTag(code))
        table = tableFor(code.ifEmpty { Locale.getDefault().language })
    }

    /**
     * The languages the engine is given: the app's first, then the phone's others in its order
     * ("fr-CH,de-CH,en-US"). The networks' web clients get them as a browser's Accept-Language.
     */
    fun engineLocales(): String {
        val phone = android.os.LocaleList.getDefault()
        val tags = mutableListOf(Locale.getDefault().toLanguageTag())
        for (i in 0 until phone.size()) tags += phone[i].toLanguageTag()
        return tags.filter { it.isNotBlank() && it != "und" }.distinct().take(6).joinToString(",")
    }

    /** Saves a new choice; the caller recreates the screens so every text is read again. */
    fun choose(context: Context, code: String) {
        prefs(context).edit().putString("language", code).commit()
        if (code.isEmpty()) {
            // Back to the phone's language: the system's own locale, not the one set before.
            Locale.setDefault(context.resources.configuration.locales[0])
        }
        apply(context)
        // The engine too: the pages it opens (payment, subscription) follow the app's language.
        runCatching {
            (OmniApp.instance.coreIfOpen() as? app.omnichat.engine.RustEngine)?.engine?.setLocale(engineLocales())
        }
    }

    /** A language's name in itself ("Deutsch"), or "Phone's language" for "". */
    fun languageName(code: String): String =
        if (code.isEmpty()) tr("Phone's language")
        else Locale.forLanguageTag(code).let { it.getDisplayLanguage(it) }.replaceFirstChar { it.titlecase(Locale.forLanguageTag(code)) }
}

/**
 * What a failure says to the user: nothing for a load cancelled because its screen went away
 * (not an error: "The coroutine scope left the composition" showed instead of posts), and the
 * engine's English texts in the app's language (see [EngineTexts.error]).
 */
val Throwable.shown: String?
    get() = if (this is kotlinx.coroutines.CancellationException) null
        else message?.let { EngineTexts.error(it, this is app.omnichat.rs.EngineException || this is UnsupportedOperationException || this is java.io.IOException) }
