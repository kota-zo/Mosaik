package app.omnichat.ui

import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.View
import android.view.inputmethod.EditorInfo
import android.webkit.WebView
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import app.omnichat.tr
import org.json.JSONObject

/**
 * Logins that look native: the user types in Mosaik's own form, and the network's real login
 * page runs behind it in a browser the user doesn't see. Mosaik fills that page, presses its
 * buttons ("Log in", "Stay signed in", "Continue") and takes the session once it's there. The
 * page stays a real browser doing its own checks; when it asks for something Mosaik can't do
 * for the user (a captcha, an unknown screen), the page itself is shown.
 *
 * The site each form says it belongs to, so password managers offer the right saved password.
 */
internal val assistDomains = mapOf(
    "instagram" to "instagram.com",
    "messenger" to "facebook.com",
    "facebook" to "facebook.com",
    "tiktok" to "tiktok.com",
    "snapchat" to "snapchat.com",
)

/**
 * Where the hidden page may be for Mosaik to type into it or press its buttons: the network's own
 * sites and their subdomains, over https. Anywhere else (a Wi-Fi sign-in page, a redirect to
 * another site) nothing is typed and the page is shown instead.
 */
internal val assistHosts = mapOf(
    "instagram" to listOf("instagram.com"),
    "messenger" to listOf("messenger.com", "facebook.com"),
    "facebook" to listOf("facebook.com", "messenger.com"),
    "tiktok" to listOf("tiktok.com"),
    "snapchat" to listOf("snapchat.com"),
)

/** Whether [url] is one of [network]'s own pages, over https (see [assistHosts]). */
internal fun assistAllowed(network: String, url: String?): Boolean {
    val hosts = assistHosts[network] ?: return false
    if (url.isNullOrEmpty()) return false
    val u = runCatching { android.net.Uri.parse(url) }.getOrNull() ?: return false
    if (!u.scheme.equals("https", ignoreCase = true) || !u.userInfo.isNullOrEmpty()) return false
    val h = u.host?.lowercase()?.trimEnd('.') ?: return false
    return hosts.any { h == it || h.endsWith(".$it") }
}

/**
 * Whether [url] is a page the login screen may read values from: the network's own sites (see
 * [assistHosts]) or, for a network without that list, the login page's own host, over https.
 */
internal fun loginPageAllowed(network: String, loginUrl: String, url: String?): Boolean {
    if (assistHosts.containsKey(network)) return assistAllowed(network, url)
    if (url.isNullOrEmpty()) return false
    val u = runCatching { android.net.Uri.parse(url) }.getOrNull() ?: return false
    if (!u.scheme.equals("https", ignoreCase = true) || !u.userInfo.isNullOrEmpty()) return false
    val h = u.host?.lowercase()?.trimEnd('.') ?: return false
    val home = android.net.Uri.parse(loginUrl).host?.lowercase()?.trimEnd('.')?.removePrefix("www.") ?: return false
    return h == home || h.endsWith(".$home")
}

/**
 * A name for the scripts' state on the page, drawn for each login screen: nothing on the page
 * says Mosaik is there. Letters and digits only, so it can be written as `window.<name>`.
 */
internal fun assistKey(): String {
    val r = java.security.SecureRandom()
    val chars = "abcdefghijklmnopqrstuvwxyz0123456789"
    return "_" + (1..11).map { chars[if (it == 1) r.nextInt(26) else r.nextInt(chars.length)] }.joinToString("")
}

/** Where the assisted login starts when the page offers several ways in. */
internal fun assistedUrl(network: String, url: String): String = when (network) {
    "tiktok" -> "https://www.tiktok.com/login/phone-or-email/email"
    else -> url
}

/** What the user is asked for: the field's label, by network. */
internal fun assistedUserLabel(network: String): String = when (network) {
    "instagram" -> tr("Phone number, username or email")
    "messenger", "facebook" -> tr("Email or phone number")
    "tiktok" -> tr("Email or username")
    "snapchat" -> tr("Username or email")
    else -> tr("Username")
}

/**
 * Injected in the hidden page. state() says what the page shows; fill() and code() type into
 * it the way a person would (the value setter React listens to, then input and change).
 */
/**
 * Cookie banners on the login pages (Meta's "Allow cookies"): answered with the most private
 * choice, optional cookies refused, as soon as one shows. Runs on every login page.
 */
internal fun declineCookiesJs(key: String): String = DECLINE_COOKIES_JS.replace("__K__", key + "c")

private const val DECLINE_COOKIES_JS = """
(function () {
  var K = '__K__';
  if (Object.prototype.hasOwnProperty.call(window, K)) return;
  var RE = /^(refuser les cookies optionnels|refuser les cookies facultatifs|decline optional cookies|only allow essential cookies|autoriser uniquement les cookies essentiels|n'autoriser que les cookies essentiels|refuser|tout refuser|reject all|reject optional cookies|decline|ablehnen|optionale cookies ablehnen|rechazar cookies opcionales|rifiuta cookie facoltativi|recusar cookies opcionais)$/i;
  function tryDecline() {
    var l = document.querySelectorAll('button, [role=button], div[role=button], span[role=button], a[role=button]');
    for (var i = 0; i < l.length; i++) {
      var t = ((l[i].innerText || l[i].getAttribute('aria-label') || '') + '').trim();
      if (t && t.length < 60 && RE.test(t)) {
        var r = l[i].getBoundingClientRect();
        if (r.width > 0 && r.height > 0) { l[i].click(); return true; }
      }
    }
    return false;
  }
  tryDecline();
  var queued = false;
  var mo = new MutationObserver(function () {
    if (queued) return;
    queued = true;
    setTimeout(function () { queued = false; tryDecline(); }, 300);
  });
  Object.defineProperty(window, K, { value: true, enumerable: false });
  mo.observe(document.documentElement, { childList: true, subtree: true });
})();
"""

/**
 * [ASSIST_JS] for one login screen: its state under [key] (not enumerable), and fill(), code()
 * and state() working only on [hosts] over https.
 */
internal fun assistJs(key: String, hosts: List<String>): String =
    ASSIST_JS.replace("__K__", key).replace("__H__", org.json.JSONArray(hosts).toString())

private const val ASSIST_JS = """
(function () {
  var K = '__K__', HOSTS = __H__;
  function here() {
    if (location.protocol !== 'https:') return false;
    var h = location.hostname.toLowerCase();
    for (var i = 0; i < HOSTS.length; i++) {
      if (h === HOSTS[i] || h.slice(-HOSTS[i].length - 1) === '.' + HOSTS[i]) return true;
    }
    return false;
  }
  if (!here() || Object.prototype.hasOwnProperty.call(window, K)) return;
  // A person's pace: a short pause of varying length between typing and pressing.
  function later(f) { setTimeout(f, 150 + Math.floor(Math.random() * 450)); }
  function vis(e) {
    if (!e) return false;
    var s = getComputedStyle(e), r = e.getBoundingClientRect();
    return s.visibility !== 'hidden' && s.display !== 'none' && r.width > 0 && r.height > 0;
  }
  function q(sel) {
    var l = document.querySelectorAll(sel);
    for (var i = 0; i < l.length; i++) if (vis(l[i])) return l[i];
    return null;
  }
  function setVal(el, v) {
    var proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    el.focus();
    Object.getOwnPropertyDescriptor(proto, 'value').set.call(el, v);
    el.dispatchEvent(new Event('input', { bubbles: true }));
    el.dispatchEvent(new Event('change', { bubbles: true }));
  }
  function label(el) { return ((el.innerText || el.value || el.getAttribute('aria-label') || '') + '').trim(); }
  function byText(re) {
    var l = document.querySelectorAll('button, [role=button], input[type=submit], div[role=button], span[role=button]');
    for (var i = 0; i < l.length; i++) {
      var t = label(l[i]);
      if (t && t.length < 60 && re.test(t) && vis(l[i]) && !l[i].disabled && l[i].getAttribute('aria-disabled') !== 'true') return l[i];
    }
    return null;
  }
  function userField() {
    return q('input[autocomplete~=username], input[name=email], input[name=username], input[name=identifier], input[name=accountIdentifier], input[name=login], input[type=email], input[type=tel], input[type=text]:not([readonly])');
  }
  function passField() { return q('input[type=password]'); }
  function codeField() {
    return q('input[autocomplete=one-time-code], input[name=approvals_code], input[name=verificationCode], input[name=code], input[name=security_code], input[inputmode=numeric][maxlength]');
  }
  // A landing page in front of the form (Instagram's "Open Instagram / Log in or Sign up"):
  // its log-in link leads to the form.
  var ENTER = /^(log ?in|se connecter|connectez-vous|connexion|sign in|anmelden|iniciar sesi[oó]n|accedi|entrar)$/i;
  function loginLink() {
    var a = q('a[href*="/accounts/login"]');
    if (a) return a;
    var l = document.querySelectorAll('a, button, [role=button]');
    for (var i = 0; i < l.length; i++) { var t = label(l[i]); if (t && t.length < 40 && ENTER.test(t) && vis(l[i])) return l[i]; }
    return null;
  }
  var SUBMIT = /^(log ?in|se connecter|connexion|sign in|next|suivant|continuer|continue|submit|envoyer|confirm|confirmer)$/i;
  // Screens between the password and the inbox, answered as most people do.
  // Never a bare "OK" or "Skip" (a security alert would be accepted unread): such a screen
  // ends with the page shown.
  var CONTINUE = /^(rester connecté|rester connecte|rester connecté\(e\)|stay (signed|logged) in|continuer|continue|enregistrer les identifiants|enregistrer|save info|save login info|trust this (device|browser)|faire confiance à cet appareil|plus tard|not now|pas maintenant)$/i;
  // "Continue as <name>": only for the account typed in Mosaik's form, never another one the
  // browser still remembers.
  var AS = /^(?:continuer en tant que|continue as)\s+@?(.+?)\s*$/i;
  function norm(v) { return ((v || '') + '').trim().replace(/^@/, '').toLowerCase(); }
  function continueAs(user) {
    var u = norm(user);
    if (!u) return null;
    var l = document.querySelectorAll('button, [role=button], input[type=submit], div[role=button], span[role=button]');
    for (var i = 0; i < l.length; i++) {
      var t = label(l[i]), m = t && t.length < 80 ? AS.exec(t) : null;
      if (m && norm(m[1]) === u && vis(l[i]) && !l[i].disabled && l[i].getAttribute('aria-disabled') !== 'true') return l[i];
    }
    return null;
  }
  function press(el) {
    var f = el && el.form;
    var b = (f && f.querySelector('button[type=submit], input[type=submit]')) || q('button[type=submit], input[type=submit]') || byText(SUBMIT);
    if (b) { b.click(); return; }
    if (f) { if (f.requestSubmit) f.requestSubmit(); else f.submit(); return; }
    if (el) el.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', keyCode: 13, bubbles: true }));
  }
  var api = {
    fill: function (user, pass) {
      if (!here()) return 'offsite';
      var uf = userField(), pf = passField();
      var typedUser = !!(uf && user && uf !== pf);
      if (typedUser) setVal(uf, user);
      if (pf && pass) {
        var go = function () { setVal(pf, pass); later(function () { press(pf); }); };
        if (typedUser) later(go); else go();
        return 'submitted';
      }
      if (uf && user) { later(function () { press(uf); }); return 'next'; }
      return 'nofield';
    },
    code: function (c) {
      if (!here()) return 'offsite';
      var cf = codeField();
      if (!cf) return 'nofield';
      setVal(cf, c);
      later(function () { press(cf); });
      return 'submitted';
    },
    state: function (afterSubmit, user) {
      if (!here()) return { s: 'offsite' };
      if (q('iframe[src*=captcha], iframe[src*=arkose], iframe[src*=hcaptcha], iframe[src*=recaptcha], iframe[title*=challenge], #captcha, [id*=captcha], [class*=captcha]')) return { s: 'captcha' };
      var pf = passField(), cf = codeField();
      if (cf && !pf) return { s: 'code' };
      // Not a screen-reader announcer: Next.js pages (Snapchat's) say each new page's title in
      // a visible role=alert, aria-live=assertive paragraph as they move on (username → password).
      var err = q('[role=alert]:not(#__next-route-announcer__):not(next-route-announcer *), #error_box, [data-testid*=error], [id*=error]:not(#__next-route-announcer__), [class*=error-message], [aria-live=assertive]:not(#__next-route-announcer__):not(next-route-announcer *)');
      if (afterSubmit && err && label(err) && label(err).length > 3) return { s: 'error', text: label(err).slice(0, 240) };
      if (afterSubmit && !pf) {
        var b = byText(CONTINUE) || continueAs(user);
        if (b) { b.click(); return { s: 'clicked', text: label(b) }; }
      }
      if (pf) return { s: 'password' };
      if (userField()) return { s: 'user' };
      var enter = loginLink();
      if (enter) { enter.click(); return { s: 'clicked', text: label(enter) }; }
      return { s: 'wait' };
    },
  };
  Object.defineProperty(window, K, { value: Object.freeze(api), enumerable: false, configurable: false, writable: false });
})();
"""

/**
 * Drives the hidden page. Returns how it ended; the session itself is taken by the caller.
 * [key]: the name [assistJs] was injected under. Nothing is asked of the page, nor typed into
 * it, unless it is one of [network]'s own pages over https (a Wi-Fi sign-in page or another
 * site gets nothing, and is shown).
 */
internal suspend fun driveAssisted(
    wv: WebView,
    network: String,
    key: String,
    user: String,
    pass: String,
    stop: () -> Boolean,
    resumed: Boolean = false,
    onState: (String, String) -> Unit,
) {
    var userSent = resumed
    var passSent = resumed
    val start = System.currentTimeMillis()
    var lastChange = start
    var last = ""
    var offSince = 0L
    // A button pressed before the page enabled it (Snapchat's "Next" after the username) does
    // nothing: still on the same screen a few seconds later, it is filled and pressed again.
    var sentAt = 0L
    var tries = 0
    var errorSince = 0L
    val api = "window.$key"
    while (!stop()) {
        kotlinx.coroutines.delay(700)
        val here = wv.url
        if (!assistAllowed(network, here)) {
            // Another site for more than a moment (not a page still loading): shown as it is.
            val now = System.currentTimeMillis()
            if (!here.isNullOrEmpty() && here != "about:blank") {
                if (offSince == 0L) offSince = now
                if (now - offSince > 3_000) { onState("page", tr("Finish signing in on the page.")); return }
            }
            if (now - start > 60_000) { onState("page", tr("Finish signing in on the page.")); return }
            continue
        }
        offSince = 0L
        val raw = evalJs(wv, "JSON.stringify($api ? $api.state(${userSent || passSent}, ${JSONObject.quote(user)}) : {s:'loading'})") ?: continue
        val st = runCatching { JSONObject(raw) }.getOrNull() ?: continue
        val s = st.optString("s")
        if (s == "offsite") continue
        if (s != last) { last = s; lastChange = System.currentTimeMillis(); tries = 0 }
        if (s != "error") errorSince = 0L
        val stuck = sentAt > 0 && System.currentTimeMillis() - sentAt > 3_000 && tries < 3
        when (s) {
            "user" -> if (!userSent || stuck) {
                val r = evalJs(wv, "$api.fill(${JSONObject.quote(user)}, ${JSONObject.quote(pass)})")
                if (r == "offsite" || r == null) continue
                if (userSent) tries++
                userSent = true
                sentAt = System.currentTimeMillis()
                if (r == "submitted") passSent = true
            }
            "password" -> if (!passSent || stuck) {
                val r = evalJs(wv, "$api.fill(${if (userSent) "''" else JSONObject.quote(user)}, ${JSONObject.quote(pass)})")
                if (r == "offsite" || r == null) continue
                if (passSent) tries++
                userSent = true
                passSent = true
                sentAt = System.currentTimeMillis()
            }
            "code" -> { onState("code", ""); return }
            "captcha" -> {
                android.util.Log.w("Mosaik", "assisted login: the page asks for a captcha")
                onState("page", tr("The page wants to check that you're a person: finish on it.")); return
            }
            // An error the page still shows 2.5 s later: one seen once is often the page moving
            // on (Snapchat's password page, then its web app, flash an alert as they load).
            "error" -> {
                if (errorSince == 0L) errorSince = System.currentTimeMillis()
                else if (System.currentTimeMillis() - errorSince > 2_500) {
                    android.util.Log.w("Mosaik", "assisted login: the page shows an error")
                    onState("error", st.optString("text")); return
                }
            }
        }
        // The same screen for long after the password, or no answer at all: the page is shown.
        val now = System.currentTimeMillis()
        // Nothing to type into at all (a page this login doesn't know): shown after 15 s, not 60.
        val nothing = !userSent && s == "wait" && now - lastChange > 15_000
        if ((passSent && now - lastChange > 20_000) || nothing || now - start > 60_000) {
            onState("page", tr("Finish signing in on the page."))
            return
        }
    }
}

/** The page's answer to [js] as a string, or null (none, or none within 3 s). */
internal suspend fun evalJs(wv: WebView, js: String): String? {
    val result = kotlinx.coroutines.CompletableDeferred<String?>()
    wv.evaluateJavascript(js) { raw ->
        result.complete(if (raw == null || raw == "null") null else runCatching { org.json.JSONArray("[$raw]").getString(0) }.getOrNull())
    }
    return kotlinx.coroutines.withTimeoutOrNull(3_000) { result.await() }
}

/**
 * A text field password managers see as belonging to a site ("instagram.com"): they offer the
 * password saved for it, and offer to save it there.
 */
@Composable
internal fun SiteField(
    value: String,
    onValue: (String) -> Unit,
    hint: String,
    password: Boolean,
    domain: String,
    last: Boolean,
    onDone: () -> Unit,
    modifier: Modifier = Modifier,
    reveal: Boolean = false,
) {
    val skin = LocalSkin.current
    val change by rememberUpdatedState(onValue)
    val done by rememberUpdatedState(onDone)
    val text = skin.text.toArgb()
    val dim = skin.textDim.copy(alpha = 0.6f).toArgb()
    val accent = skin.accent.toArgb()
    AndroidView(
        modifier = modifier,
        factory = { ctx ->
            object : android.widget.EditText(ctx) {
                override fun onProvideAutofillStructure(structure: android.view.ViewStructure, flags: Int) {
                    super.onProvideAutofillStructure(structure, flags)
                    structure.setWebDomain(domain)
                }
            }.apply {
                background = null
                setPadding(0, 0, 0, 0)
                isSingleLine = true
                textSize = 17f
                this.hint = hint
                inputType = if (password) InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD
                else InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
                setAutofillHints(if (password) View.AUTOFILL_HINT_PASSWORD else View.AUTOFILL_HINT_USERNAME)
                importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_YES
                imeOptions = if (last) EditorInfo.IME_ACTION_DONE else EditorInfo.IME_ACTION_NEXT
                setOnEditorActionListener { _, action, _ -> if (action == EditorInfo.IME_ACTION_DONE) { done(); true } else false }
                addTextChangedListener(object : TextWatcher {
                    override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                    override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                    override fun afterTextChanged(s: Editable?) { change(s?.toString().orEmpty()) }
                })
                setText(value)
            }
        },
        update = {
            it.setTextColor(text)
            it.setHintTextColor(dim)
            it.highlightColor = accent and 0x55FFFFFF
            if (it.text.toString() != value) it.setText(value)
            // A password shown or hidden, the cursor kept where it was.
            if (password) {
                val type = InputType.TYPE_CLASS_TEXT or if (reveal) InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD else InputType.TYPE_TEXT_VARIATION_PASSWORD
                if (it.inputType != type) {
                    val start = it.selectionStart; val end = it.selectionEnd
                    it.inputType = type
                    it.typeface = android.graphics.Typeface.DEFAULT
                    if (start >= 0) it.setSelection(start.coerceAtMost(it.length()), end.coerceAtMost(it.length()))
                }
            }
        },
    )
}

/** The form over the hidden page: identifier and password, then a code if one is asked. */
@Composable
internal fun AssistedForm(
    network: String,
    phase: String,
    user: String,
    pass: String,
    code: String,
    error: String?,
    onUser: (String) -> Unit,
    onPass: (String) -> Unit,
    onCode: (String) -> Unit,
    onSubmit: () -> Unit,
    onShowPage: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val skin = LocalSkin.current
    val domain = assistDomains[network] ?: ""
    var reveal by remember { mutableStateOf(false) }
    // In the upper part of the screen, scrolling when the keyboard leaves too little room; the
    // top padding (a tenth of the height, never less than 52 dp) keeps the logo clear of Cancel.
    androidx.compose.foundation.layout.BoxWithConstraints(modifier.background(skin.background)) {
    val top = maxOf(52.dp, maxHeight * 0.1f)
    Column(
        Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).heightIn(min = maxHeight).padding(start = 20.dp, end = 20.dp, top = top, bottom = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(14.dp, Alignment.Top),
    ) {
        NetworkIcon(network, 64.dp)
        Text(
            tr("Log in to %1\$s", app.omnichat.Networks.name(network)),
            style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text,
        )
        val card = Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(skin.surfaceHigh).padding(horizontal = 16.dp, vertical = 14.dp)
        if (phase == "code") {
            Text(
                tr("Type the code %1\$s sent you (SMS, email or app).", app.omnichat.Networks.name(network)),
                style = MaterialTheme.typography.bodyMedium, color = skin.textDim, textAlign = TextAlign.Center,
            )
            Column(card) {
                BasicTextField(
                    value = code, onValueChange = { v -> onCode(v.filter { it.isLetterOrDigit() }.take(10)) }, singleLine = true,
                    textStyle = MaterialTheme.typography.titleLarge.copy(color = skin.text, textAlign = TextAlign.Center),
                    cursorBrush = SolidColor(skin.accent),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        } else {
            Column(card) {
                SiteField(user, onUser, assistedUserLabel(network), password = false, domain = domain, last = false, onDone = {}, modifier = Modifier.fillMaxWidth().height(28.dp))
            }
            Row(card, verticalAlignment = Alignment.CenterVertically) {
                SiteField(pass, onPass, tr("Password"), password = true, domain = domain, last = true, onDone = onSubmit, modifier = Modifier.weight(1f).height(28.dp), reveal = reveal)
                Icon(
                    if (reveal) Icons.Default.VisibilityOff else Icons.Default.Visibility,
                    contentDescription = if (reveal) tr("Hide password") else tr("Show password"),
                    tint = skin.textDim,
                    modifier = Modifier.padding(start = 10.dp).clip(RoundedCornerShape(6.dp)).clickable { reveal = !reveal }.padding(2.dp).size(22.dp),
                )
            }
        }
        if (!error.isNullOrEmpty()) {
            Text(error, color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center)
        }
        val working = phase == "working"
        val ready = if (phase == "code") code.length >= 4 else user.isNotBlank() && pass.isNotEmpty()
        IosPrimaryButton(text = if (phase == "code") tr("Confirm") else tr("Log in"), enabled = ready && !working, loading = working, onClick = onSubmit)
        Text(
            tr("Mosaik signs you in on %1\$s's own page, in the background. Your password goes only to %1\$s.", app.omnichat.Networks.name(network)),
            style = MaterialTheme.typography.labelSmall, color = skin.textDim, textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(2.dp))
        Text(
            tr("Use the web page instead"),
            color = skin.accent, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Medium,
            modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable(onClick = onShowPage).padding(8.dp),
        )
    }
    }
}
