package app.omnichat

import android.webkit.WebSettings
import androidx.webkit.UserAgentMetadata
import androidx.webkit.WebSettingsCompat
import androidx.webkit.WebViewFeature
import org.json.JSONObject

/**
 * The desktop Chrome a network's pages are opened as (the engine's `browserProfile`), told in
 * full to what loads those pages outside the engine: the web views (their client hints, which a
 * web view whose User-Agent is replaced otherwise gives as an Android WebView's) and the video
 * player (its headers).
 */
object BrowserHints {
    private fun profile(userAgent: String): JSONObject? =
        runCatching { app.omnichat.rs.browserProfile(userAgent) }.getOrNull()?.takeIf { it.isNotEmpty() }?.let { runCatching { JSONObject(it) }.getOrNull() }

    /** Gives a web view the client hints of the desktop Chrome its User-Agent names (none else). */
    fun apply(settings: WebSettings) {
        val p = profile(settings.userAgentString) ?: return
        if (!WebViewFeature.isFeatureSupported(WebViewFeature.USER_AGENT_METADATA)) return
        runCatching {
            val list = p.getJSONArray("brands")
            val brands = (0 until list.length()).map { i ->
                val b = list.getJSONObject(i)
                UserAgentMetadata.BrandVersion.Builder()
                    .setBrand(b.getString("brand"))
                    .setMajorVersion(b.getString("major"))
                    .setFullVersion(b.getString("full"))
                    .build()
            }
            val metadata = UserAgentMetadata.Builder()
                .setBrandVersionList(brands)
                .setFullVersion(p.getString("full_version"))
                .setPlatform(p.getString("platform"))
                .setPlatformVersion(p.getString("platform_version"))
                .setArchitecture(p.getString("architecture"))
                .setBitness(p.getInt("bitness"))
                .setModel(p.getString("model"))
                .setMobile(p.getBoolean("mobile"))
                .setWow64(false)
                .build()
            WebSettingsCompat.setUserAgentMetadata(settings, metadata)
        }
    }

    /**
     * The headers of a `<video>` of [network]'s page at [host], as that page's Chrome sends
     * them (User-Agent, client hints, Accept, fetch metadata, languages); empty when unknown.
     * The Referer is the caller's.
     */
    fun videoHeaders(network: String, host: String, pageSite: String): Map<String, String> {
        val ua = runCatching { app.omnichat.rs.webUserAgent(network) }.getOrNull() ?: return emptyMap()
        val p = profile(ua) ?: return emptyMap()
        val h = p.optJSONObject("video_headers") ?: return emptyMap()
        val out = LinkedHashMap<String, String>()
        for (k in h.keys()) out[k] = h.getString(k)
        // The page's site against the video's ("tiktok.com" for v16-webapp.tiktok.com).
        val sameSite = host == pageSite || host.endsWith(".$pageSite")
        out["Sec-Fetch-Site"] = if (sameSite) "same-site" else "cross-site"
        if (!sameSite) out["Sec-Fetch-Storage-Access"] = "active"
        return out
    }
}
