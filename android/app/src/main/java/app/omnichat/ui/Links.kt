package app.omnichat.ui

import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.ui.platform.UriHandler

/**
 * Links that come from other people or from the networks (message text, link previews, profile
 * links, cards, embeds) open only as web, mail, phone or map addresses. Any other scheme could
 * drive another app installed on the phone (its own deep links) or point at local content.
 */
object Links {
    private val allowed = setOf("http", "https", "mailto", "tel", "geo")

    /** Whether [url] may be opened (plain Kotlin, so it is the same everywhere and testable). */
    fun safe(url: String): Boolean {
        val u = url.trim()
        val colon = u.indexOf(':')
        if (colon <= 0) return false
        val scheme = u.substring(0, colon).lowercase()
        if (!scheme[0].isLetter() || scheme.any { !(it in 'a'..'z' || it in '0'..'9' || it == '+' || it == '-' || it == '.') }) return false
        if (scheme !in allowed) return false
        if (scheme != "http" && scheme != "https") return true
        // A web address needs a host, and no user part ("https://bank.example@evil.example")
        // or backslash, which browsers read as a slash.
        val rest = u.substring(colon + 1)
        if (!rest.startsWith("//")) return false
        val authority = rest.substring(2).takeWhile { it != '/' && it != '?' && it != '#' }
        if ('@' in authority || '\\' in authority) return false
        val host = authority.substringBeforeLast(':').trim('[', ']')
        return host.isNotEmpty() && host.none { it.isWhitespace() }
    }

    /** Opens [url] in the app that handles it, when it is one of the allowed kinds; false otherwise. */
    fun open(context: Context, url: String): Boolean {
        if (!safe(url)) return false
        return runCatching {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url.trim())).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }.isSuccess
    }
}

/** The app's [UriHandler]: every link opened from the screens goes through [Links]. */
class SafeUriHandler(private val context: Context) : UriHandler {
    override fun openUri(uri: String) {
        Links.open(context, uri)
    }
}
