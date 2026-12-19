package app.omnichat

import android.annotation.SuppressLint
import android.content.Context
import android.webkit.CookieManager
import android.webkit.JavascriptInterface
import android.webkit.WebView
import android.webkit.WebViewClient
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.security.SecureRandom

/**
 * TikTok's own web page, open out of sight, for what tiktok.com takes only from its page: a
 * like, a comment written or deleted, a favourite, a repost, a sound's videos, an account's
 * videos, a follow, a search. The request is
 * sent from inside the page, whose own code signs it as for a tap in it; the app only says
 * what to do, with the session of its TikTok login page (the web view's cookies). Nothing is
 * imitated: without the page, these are not sent.
 *
 * The page is opened on the first action and closed again after a few idle minutes.
 */
object TikTokPage {
    /** The computer's page (tiktok.com's phone pages push to the app), as at login (tt::UA). */
    private val UA: String by lazy { app.omnichat.rs.webUserAgent("tiktok") }
    /**
     * A page of tiktok.com that starts its security code (the one that signs requests): its
     * settings page, without videos to play. /explore never starts it, and what is sent from
     * there unsigned is answered with nothing.
     */
    private const val HOME = "https://www.tiktok.com/setting"
    private const val IDLE_MS = 4 * 60_000L

    /**
     * The query parameters tiktok.com's page puts on its own requests, read from the page (its
     * device and IDs from its data, the browser's language, screen and time zone): a JS
     * expression giving them as `k=v&…`.
     */
    private val USUAL = """
        (function(){
          var d={};try{d=JSON.parse(document.getElementById('__UNIVERSAL_DATA_FOR_REHYDRATION__').textContent).__DEFAULT_SCOPE__['webapp.app-context']||{}}catch(e){}
          var n=navigator,s=screen,ua=n.userAgent,me=d.user||{};
          var p={WebIdLastTime:d.webIdCreatedTime||'',aid:'1988',app_language:d.language||'en',app_name:'tiktok_web',
            browser_language:n.language,browser_name:n.appCodeName,browser_online:String(n.onLine),browser_platform:n.platform,
            browser_version:n.appVersion,channel:'tiktok_web',cookie_enabled:String(n.cookieEnabled),data_collection_enabled:'true',
            device_id:d.wid||'',device_platform:'web_pc',focus_state:'true',history_len:String(history.length),is_fullscreen:'false',
            is_page_visible:'true',odinId:d.odinId||'',os:/Android/.test(ua)?'android':/Linux/.test(ua)?'linux':/Mac/.test(ua)?'mac':'windows',
            priority_region:me.region||d.region||'',region:d.region||'',screen_height:String(s.height),screen_width:String(s.width),
            tz_name:Intl.DateTimeFormat().resolvedOptions().timeZone,user_is_login:String(!!me.uid),webcast_language:d.language||'en'};
          return Object.keys(p).map(function(k){return k+'='+encodeURIComponent(p[k])}).join('&');
        })()
    """.trimIndent().replace("\n", "")

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val lock = Mutex()
    private var web: WebView? = null
    private var ready: CompletableDeferred<Unit>? = null
    private var idle: Job? = null
    /**
     * The answers awaited, by a random name drawn for each request: only the script the app
     * sent knows it, so another frame of the page can't answer in its place.
     */
    private val waiting = ConcurrentHashMap<String, CompletableDeferred<Pair<Int, String>>>()
    private val random = SecureRandom()

    private object Bridge {
        @JavascriptInterface
        fun done(id: String, status: Int, text: String) {
            waiting.remove(id)?.complete(status to text)
        }
    }

    /** Whether [url] is one of tiktok.com's own pages, over https. */
    internal fun isTikTok(url: String?): Boolean {
        val u = runCatching { android.net.Uri.parse(url ?: return false) }.getOrNull() ?: return false
        if (!u.scheme.equals("https", ignoreCase = true) || !u.userInfo.isNullOrEmpty()) return false
        val h = u.host?.lowercase()?.trimEnd('.') ?: return false
        return h == "tiktok.com" || h.endsWith(".tiktok.com")
    }

    private fun newId(): String = ByteArray(16).also { random.nextBytes(it) }.joinToString("") { "%02x".format(it) }

    /** Whether the app's web view still has the TikTok session (logged in through it). */
    fun hasSession(): Boolean = CookieManager.getInstance().getCookie("https://www.tiktok.com").orEmpty().split(';').any { it.trim().startsWith("sessionid=") }

    private fun cookie(name: String): String =
        CookieManager.getInstance().getCookie("https://www.tiktok.com").orEmpty().split(';').map { it.trim() }
            .firstOrNull { it.startsWith("$name=") }?.substringAfter('=').orEmpty()

    /**
     * Sends [method] [path] (tiktok.com's API, with its query) from the page and returns its
     * JSON answer; throws with TikTok's reason when it refused. [usual]: the query also gets
     * what the page's own requests carry about it (its device, browser, screen, region and
     * language, from the page itself): an account's videos, a search and a follow are answered
     * only with them.
     */
    suspend fun call(context: Context, method: String, path: String, body: String = "", usual: Boolean = false): JSONObject {
        if (!hasSession()) throw IllegalStateException(tr("Log in to TikTok again in Mosaik to do this."))
        val (status, text) = lock.withLock {
            withContext(Dispatchers.Main) {
                val id = newId()
                try {
                    // A page that left tiktok.com (a redirect) is not used: opened again.
                    if (web != null && !isTikTok(web?.url)) close()
                    val wv = open(context)
                    withTimeout(30_000) { ready!!.await() }
                    if (!isTikTok(wv.url)) { close(); return@withContext 0 to "" }
                    val answer = CompletableDeferred<Pair<Int, String>>().also { waiting[id] = it }
                    wv.evaluateJavascript(request(id, method, path, body, usual), null)
                    withTimeout(30_000) { answer.await() }
                } finally { waiting.remove(id); keepFor() }
            }
        }
        if (status == 0 || text.isBlank()) throw IllegalStateException(tr("TikTok didn't answer. Try again."))
        val o = runCatching { JSONObject(text) }.getOrElse { throw IllegalStateException(tr("TikTok didn't answer. Try again.")) }
        val code = if (o.has("status_code")) o.optInt("status_code") else o.optInt("statusCode")
        if (code != 0) {
            val why = o.optString("status_msg").ifEmpty { o.optString("message") }
            throw IllegalStateException(if (why.isNotEmpty() && why != "success") "TikTok: $why" else tr("TikTok refused (%1\$s).", code))
        }
        return o
    }

    private fun request(id: String, method: String, path: String, body: String, usual: Boolean): String {
        val q = { s: String -> JSONObject.quote(s) }
        // The session's CSRF token (an httpOnly cookie the page's code sends as a header).
        val csrf = cookie("tt_csrf_token")
        return """
            (function(){var id=${q(id)};try{
              var c=${q(csrf)};
              if(!c){try{c=JSON.parse(document.getElementById('__UNIVERSAL_DATA_FOR_REHYDRATION__').textContent).__DEFAULT_SCOPE__['webapp.app-context'].csrfToken||''}catch(e){}}
              var u=${q(path)};
              if($usual)u+=(u.indexOf('?')<0?'?':'&')+$USUAL;
              var x=new XMLHttpRequest();x.open(${q(method)},u);
              x.setRequestHeader('content-type','application/x-www-form-urlencoded');
              if(c)x.setRequestHeader('tt-csrf-token',c);
              x.onload=function(){AndroidHost.done(id,x.status,x.responseText||'')};
              x.onerror=function(){AndroidHost.done(id,0,'')};
              x.send(${if (body.isEmpty()) "null" else q(body)});
            }catch(e){AndroidHost.done(id,0,'')}})();
        """.trimIndent()
    }

    @SuppressLint("SetJavaScriptEnabled", "JavascriptInterface")
    private fun open(context: Context): WebView {
        web?.let { return it }
        val started = CompletableDeferred<Unit>().also { ready = it }
        val wv = WebView(context.applicationContext)
        wv.settings.apply {
            javaScriptEnabled = true
            domStorageEnabled = true
            userAgentString = UA
            mediaPlaybackRequiresUserGesture = true
            blockNetworkImage = true
        }
        // The same Chrome in the client hints as in the User-Agent (not an Android WebView's).
        BrowserHints.apply(wv.settings)
        CookieManager.getInstance().setAcceptThirdPartyCookies(wv, true)
        wv.addJavascriptInterface(Bridge, "AndroidHost")
        wv.webViewClient = object : WebViewClient() {
            // The page stays on tiktok.com: a link or redirect elsewhere is not followed.
            override fun shouldOverrideUrlLoading(view: WebView, request: android.webkit.WebResourceRequest): Boolean =
                request.isForMainFrame && !isTikTok(request.url.toString())

            // The hidden page's process ending (Android takes its memory back in the
            // background) no longer ends the app: the next request opens the page again.
            override fun onRenderProcessGone(view: WebView, detail: android.webkit.RenderProcessGoneDetail): Boolean =
                WebViewGone.handle(view, detail, "tiktok page") {
                    if (web === view) {
                        web = null
                        ready?.complete(Unit)
                        ready = null
                    }
                }

            override fun onPageFinished(view: WebView, url: String) {
                if (started.isCompleted) return
                // Ready once the page's own code is in place: its security code started (it
                // signs what XMLHttpRequest sends, which it wraps).
                scope.launch {
                    repeat(40) {
                        val wrapped = CompletableDeferred<Boolean>()
                        view.evaluateJavascript("window.MSSDK_INITIALIZED===true&&XMLHttpRequest.prototype.open.toString().indexOf('[native code]')<0") { wrapped.complete(it == "true") }
                        if (wrapped.await()) { started.complete(Unit); return@launch }
                        delay(500)
                    }
                    started.complete(Unit)
                }
            }
        }
        wv.layout(0, 0, 1080, 1920)
        wv.loadUrl(HOME)
        web = wv
        return wv
    }

    private fun keepFor() {
        idle?.cancel()
        idle = scope.launch {
            delay(IDLE_MS)
            lock.withLock { close() }
        }
    }

    /** Closes the page (idle, or the account logged out). */
    fun close() {
        web?.let { it.stopLoading(); it.removeJavascriptInterface("AndroidHost"); it.destroy() }
        web = null
        ready = null
    }
}
