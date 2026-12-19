package app.omnichat.ui

import app.omnichat.shown
import app.omnichat.tr
import android.annotation.SuppressLint
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.BitmapFactory
import android.net.Uri
import android.webkit.CookieManager
import android.webkit.JavascriptInterface
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import app.omnichat.Networks
import app.omnichat.Qr
import app.omnichat.Repo
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap

/** Apps to open for steps that are completed in the network's own app. */
private val officialApps = mapOf(
    "whatsapp" to listOf("com.whatsapp", "com.whatsapp.w4b"),
    "gmessages" to listOf("com.google.android.apps.messaging"),
    "telegram" to listOf("org.telegram.messenger", "org.telegram.messenger.web"),
    "tiktok" to listOf("com.zhiliaoapp.musically", "com.ss.android.ugc.trill"),
    "messenger" to listOf("com.facebook.orca"),
)

private fun officialDomainOf(network: String): String = when (network) {
    "whatsapp" -> "whatsapp.com"
    "instagram" -> "instagram.com"
    "snapchat" -> "snapchat.com"
    "tiktok" -> "tiktok.com"
    "linkedin" -> "linkedin.com"
    "discord" -> "discord.com"
    "telegram" -> "telegram.org"
    "signal" -> "signal.org"
    "rcs" -> "messages.google.com"
    "messenger", "facebook" -> "messenger.com"
    else -> Networks.name(network)
}

/**
 * High-trust Apple-crafted bridge login experience:
 * - Credentials & 2FA: Apple Account Sign-In style grouped input card, green local-trust badge & privacy footer.
 * - Official Web login: Safari SFSafariViewController-style verified HTTPS bar with live host & loading progress.
 * - Pairing code & QR: Clean Apple pairing cards, spaced monospace code, numbered steps & live confirmation status.
 */
@Composable
fun LoginScreen(repo: Repo, network: String, flow: String, cancel: () -> Unit, done: () -> Unit) {
    if (network == "sms") {
        // SmsLogin has one exit for both Back and enabling SMS. Only the latter adds an account.
        val scope = rememberCoroutineScope()
        SmsLogin {
            scope.launch {
                val enabled = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                    app.omnichat.SmsBridge.engine()?.smsEnabled() == true
                }
                if (enabled) done() else cancel()
            }
        }
        return
    }
    LoginFlow(repo, network, flow, cancel, done)
}

/** Closes the keyboard, whether a Compose field or an Android view (assisted form) has it. */
@Composable
internal fun rememberHideKeyboard(): () -> Unit {
    val view = androidx.compose.ui.platform.LocalView.current
    val focus = androidx.compose.ui.platform.LocalFocusManager.current
    val keyboard = androidx.compose.ui.platform.LocalSoftwareKeyboardController.current
    return remember(view, focus, keyboard) {
        {
            keyboard?.hide()
            focus.clearFocus()
            view.rootView.findFocus()?.clearFocus()
            (view.context.getSystemService(Context.INPUT_METHOD_SERVICE) as? android.view.inputmethod.InputMethodManager)
                ?.hideSoftInputFromWindow(view.windowToken, 0)
        }
    }
}

@Composable
private fun LoginFlow(repo: Repo, network: String, flow: String, cancel: () -> Unit, done: () -> Unit) {
    val skin = LocalSkin.current
    val hideKeyboard = rememberHideKeyboard()
    val scope = rememberCoroutineScope()
    var session by remember { mutableStateOf("") }
    var step by remember { mutableStateOf<JSONObject?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(true) }
    var attempt by remember { mutableIntStateOf(0) }
    var inputError by remember { mutableStateOf<String?>(null) }
    var snapChoices by remember { mutableStateOf(false) }
    // A report of the failed login, its text filled in (where and what the error said).
    var report by remember { mutableStateOf<String?>(null) }
    val context = LocalContext.current
    report?.let { ReportDialog(repo, initial = it) { report = null } }
    fun reportFailure(shown: String) {
        val where = step?.optString("step_id").orEmpty().ifEmpty { "start" }
        report = tr("Connecting %1\$s didn't work (step: %2\$s): %3\$s", Networks.name(network), where, shown) + "\n\n"
    }

    suspend fun run(retryable: Boolean = false, block: suspend () -> JSONObject) {
        busy = true
        try {
            val res = block()
            session = res.optString("session_id", session)
            step = res.getJSONObject("step")
            inputError = null
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            val m = e.message ?: e.toString()
            // Where logins stop, by network, step and kind of error (the error's text stays
            // here, in the log a report can carry).
            val where = step?.optString("step_id").orEmpty().ifEmpty { "start" }
            android.util.Log.w("Mosaik", "login failed: $network at $where: $m")
            if (!m.contains("account limit")) app.omnichat.Analytics.loginFailed(network, where, loginFailureKind(m))
            if (retryable && !m.contains("account limit")) {
                inputError = app.omnichat.EngineTexts.error(m, false)
                return
            }
            if (m.contains("account limit")) Upsell.ask(Upsell.Perk.ACCOUNTS)
            error = if (m.contains("account limit")) when (app.omnichat.Premium.accountLimit()) {
                1 -> tr("The free version has one account per network. Plus allows 3, Premium unlimited.")
                else -> tr("Plus allows 3 accounts per network. Premium has no limit.")
            } else app.omnichat.EngineTexts.error(m, false)
            step = null
        } finally {
            busy = false
        }
    }

    LaunchedEffect(network, flow, attempt) {
        error = null
        inputError = null
        step = null
        clearWebSession(network)
        run { repo.startLogin(network, flow) }
    }
    LaunchedEffect(step) {
        val s = step ?: return@LaunchedEffect
        when (s.optString("type")) {
            "display_and_wait" -> run { repo.waitLogin(session) }
            "complete" -> {
                // The account is in: nothing after this point may take the app down with it.
                runCatching { hideKeyboard() }
                runCatching { app.omnichat.Analytics.milestone("first_account_connected") }
                runCatching { app.omnichat.OmniApp.instance.accountsChanged() }
                    .onFailure { android.util.Log.w("Mosaik", "login complete ($network): ${it.javaClass.simpleName} telling the screens") }
                android.util.Log.i("Mosaik", "login complete: $network")
                delay(350)
                // Snapchat's own choices, once, now that it means something.
                if (network == "snapchat" && !app.omnichat.Prefs.snapChoicesAsked(context)) snapChoices = true else done()
            }
        }
    }
    DisposableEffect(Unit) {
        onDispose {
            runCatching { hideKeyboard() }
            if (session.isNotEmpty() && step?.optString("type") != "complete") runCatching { repo.cancelLogin(session) }
        }
    }

    if (snapChoices) {
        SnapChoices(done)
        return
    }

    val stepType = step?.optString("type").orEmpty()
    val isWebStep = stepType == "cookies"

    // Below the status bar and the camera cutout (the web step has no header to do it).
    Column(
        Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))
            .windowInsetsPadding(androidx.compose.foundation.layout.WindowInsets.safeDrawing.only(androidx.compose.foundation.layout.WindowInsetsSides.Top + androidx.compose.foundation.layout.WindowInsetsSides.Horizontal))
            .navigationBarsPadding().imePadding(),
    ) {
        // CookieStep draws its own Safari-style trusted browser bar; other steps use the Apple NavHeader.
        if (!isWebStep) {
            IosNavHeader(
                title = "",
                backLabel = tr("Accounts"),
                onBack = cancel,
                trailing = { IosTrustBadge(tr("Local")) },
            )
        }

        val err = error
        if (err != null) {
            Column(
                Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 24.dp, vertical = 16.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                Box(
                    Modifier.size(58.dp).clip(CircleShape).background(AppleColors.iosRed(skin.dark).copy(alpha = 0.14f)),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Default.ErrorOutline, contentDescription = null, tint = AppleColors.iosRed(skin.dark), modifier = Modifier.size(30.dp))
                }
                Spacer(Modifier.height(14.dp))
                Text(tr("Couldn't connect"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text)
                Spacer(Modifier.height(8.dp))
                IosGroupedCard(Modifier.padding(vertical = 8.dp)) {
                    SelectionContainer {
                        Text(
                            err,
                            color = AppleColors.iosRed(skin.dark),
                            style = MaterialTheme.typography.bodyMedium,
                            textAlign = TextAlign.Center,
                            modifier = Modifier.fillMaxWidth().padding(14.dp),
                        )
                    }
                }
                Spacer(Modifier.height(14.dp))
                IosPrimaryButton(
                    text = tr("Try again"),
                    onClick = { if (session.isNotEmpty()) repo.cancelLogin(session); session = ""; attempt++ },
                )
                TextButton(onClick = { reportFailure(err) }, modifier = Modifier.padding(top = 6.dp)) {
                    Text(tr("Report this problem"), color = skin.accent)
                }
            }
            return@Column
        }

        val s = step
        if (s == null) {
            Column(
                Modifier.fillMaxSize().padding(32.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                NetworkHeroWithLock(network)
                Spacer(Modifier.height(18.dp))
                CircularProgressIndicator(Modifier.size(28.dp), strokeWidth = 2.6.dp, color = skin.accent)
                Spacer(Modifier.height(12.dp))
                Text(tr("Connecting…"), style = MaterialTheme.typography.bodyMedium, color = skin.textDim)
            }
            return@Column
        }

        val instructionArgs = s.optJSONArray("instructions_args")?.let { a -> Array<Any?>(a.length()) { a.optString(it) } } ?: emptyArray()
        val instructions = tr(s.optString("instructions"), *instructionArgs)
        when (stepType) {
            "display_and_wait" -> DisplayStep(network, instructions, s.getJSONObject("display_and_wait")) { field ->
                // Skipping a wait (Signal's history transfer): the pending wait then returns the
                // next step itself; this answer is only an acknowledgement.
                scope.launch { runCatching { repo.submitLogin(session, JSONObject().put(field, "1")) } }
            }
            "user_input" -> {
                val form = s.getJSONObject("user_input")
                val fields = form.optJSONArray("fields") ?: JSONArray()
                val retryable = (0 until fields.length()).none { fields.getJSONObject(it).optString("id").endsWith(".captcha") }
                UserInputStep(
                    network = network,
                    instructions = instructions,
                    params = form,
                    busy = busy,
                    inputError = inputError,
                    onStartOver = { if (session.isNotEmpty()) repo.cancelLogin(session); session = ""; attempt++ },
                    onReport = { reportFailure(tr(it)) },
                ) { input ->
                    hideKeyboard()
                    scope.launch { run(retryable) { repo.submitLogin(session, input) } }
                }
            }
            "cookies" -> CookieStep(
                network = network,
                params = s.getJSONObject("cookies"),
                busy = busy,
                onCancel = cancel,
                onPageGone = { error = tr("The login page stopped. Try again.") },
            ) { input ->
                hideKeyboard()
                scope.launch { run { repo.submitLogin(session, input) } }
            }
            "complete" -> Column(
                Modifier.fillMaxSize().padding(32.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.Center,
            ) {
                Box(
                    Modifier.size(64.dp).clip(CircleShape).background(AppleColors.iosGreen(skin.dark)),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.Default.Check, contentDescription = null, tint = Color.White, modifier = Modifier.size(34.dp))
                }
                Spacer(Modifier.height(16.dp))
                Text(tr("Connected"), style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold, color = skin.text)
                Spacer(Modifier.height(6.dp))
                Text(
                    tr("Connected. Your chats will appear in the inbox as they sync."),
                    style = MaterialTheme.typography.bodyMedium,
                    color = skin.textDim,
                    textAlign = TextAlign.Center,
                )
            }
            else -> Box(Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.Center) {
                Text(tr("This login step isn't supported yet: %1\$s", stepType), color = skin.textDim, textAlign = TextAlign.Center)
            }
        }
    }
}

@Composable
private fun NetworkHeroWithLock(network: String) {
    val skin = LocalSkin.current
    Box(Modifier.size(64.dp)) {
        NetworkIcon(network, 60.dp)
        Box(
            Modifier.align(Alignment.BottomEnd)
                .size(24.dp)
                .clip(CircleShape)
                .background(AppleColors.groupedBg(skin.dark))
                .padding(2.5.dp)
                .clip(CircleShape)
                .background(AppleColors.iosGreen(skin.dark)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Default.Lock, contentDescription = null, tint = Color.White, modifier = Modifier.size(12.dp))
        }
    }
}

@Composable
private fun DisplayStep(network: String, instructions: String, d: JSONObject, onSkip: (String) -> Unit) {
    val skin = LocalSkin.current
    val context = LocalContext.current
    val data = d.optString("data")
    val type = d.optString("type")

    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        NetworkHeroWithLock(network)
        Text(
            tr("Connect %1\$s", Networks.name(network)),
            style = MaterialTheme.typography.headlineSmall,
            fontWeight = FontWeight.Bold,
            color = skin.text,
            textAlign = TextAlign.Center,
        )
        // WhatsApp's code has its steps under it (WhatsAppCodeSteps), not a line of arrows here.
        val whatsappCode = network == "whatsapp" && type == "code"
        if (instructions.isNotEmpty() && !whatsappCode) {
            Text(instructions, style = MaterialTheme.typography.bodyMedium, color = skin.textDim, textAlign = TextAlign.Center)
        }

        when (type) {
            "qr" -> {
                val bmp = remember(data) {
                    runCatching { Qr.png(data, 720) }.getOrNull()?.let { BitmapFactory.decodeByteArray(it, 0, it.size)?.asImageBitmap() }
                }
                bmp?.let {
                    Box(
                        Modifier.shadow(12.dp, RoundedCornerShape(22.dp))
                            .clip(RoundedCornerShape(22.dp))
                            .background(Color.White)
                            .padding(16.dp),
                    ) {
                        Image(it, contentDescription = tr("QR code"), Modifier.size(220.dp))
                    }
                }
                if (network == "signal") {
                    val share = remember { QrShareServer() }
                    var address by remember { mutableStateOf<String?>(null) }
                    share.data = data
                    // The page and the shared picture of the code go with the screen.
                    DisposableEffect(Unit) { onDispose { share.stop(); runCatching { java.io.File(context.cacheDir, "share/link-qr.png").delete() } } }
                    val a = address
                    IosGroupedCard {
                        Column(Modifier.padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            if (a == null) {
                                Text(
                                    tr("Signal on this phone? Show the code on your computer and scan it there with Signal → Settings → Linked devices → Link a new device."),
                                    style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center,
                                )
                                IosPrimaryButton(tr("Show on my computer"), onClick = {
                                    address = runCatching { share.start() }.getOrNull() ?: "".also {
                                        Banner.error(tr("Connect the phone to Wi-Fi first"))
                                    }
                                })
                            } else if (a.isNotEmpty()) {
                                Text(tr("On your computer (same Wi-Fi), open this address in the browser:"), style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center)
                                SelectionContainer {
                                    Text(a, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, color = skin.accent, textAlign = TextAlign.Center)
                                }
                                // The page asks for this code (drawn again once used); it closes by
                                // itself after five wrong codes or ten minutes.
                                var pin by remember { mutableStateOf(share.pin) }
                                var closedWhy by remember { mutableStateOf("") }
                                LaunchedEffect(a) { while (true) { share.tick(); pin = share.pin; closedWhy = share.closed; kotlinx.coroutines.delay(1000) } }
                                if (closedWhy.isNotEmpty()) {
                                    Text(
                                        if (closedWhy == "locked") tr("Too many wrong codes: the page is closed.") else tr("The page is closed."),
                                        style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center,
                                    )
                                    IosPrimaryButton(tr("Start again"), onClick = {
                                        address = runCatching { share.start() }.getOrNull() ?: "".also {
                                            Banner.error(tr("Connect the phone to Wi-Fi first"))
                                        }
                                    })
                                } else {
                                    Text(tr("Then type this code on the page:"), style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center)
                                    Text(pin, style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.Bold, color = skin.text, letterSpacing = 6.sp)
                                    Text(tr("Then scan the code it shows with Signal on this phone: Settings → Linked devices → Link a new device."), style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center)
                                    Text(tr("Only on a Wi-Fi you trust, such as at home: the page is not encrypted."), style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center)
                                }
                            }
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                AccentOutlinedButton(onClick = {
                                    runCatching { context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, Uri.parse(data))) }
                                        .onFailure { Banner.error(tr("Signal could not open the link")) }
                                }) { Text(tr("Open in Signal")) }
                                AccentOutlinedButton(onClick = { shareQr(context, data) }) { Text(tr("Share code")) }
                            }
                        }
                    }
                } else {
                    Text(
                        tr("A QR code must be scanned from another device. If %1\$s is on this phone, go back and choose the pairing code or phone number option.", Networks.name(network)),
                        style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center,
                    )
                }
            }
            "emoji" -> {
                IosGroupedCard {
                    Box(Modifier.fillMaxWidth().padding(24.dp), contentAlignment = Alignment.Center) {
                        Text(data, fontSize = 68.sp)
                    }
                }
                officialApps[network]?.let { pkgs ->
                    IosPrimaryButton(tr("Open %1\$s", Networks.name(network)), onClick = { openApp(context, pkgs) })
                }
            }
            "code" -> {
                IosGroupedCard {
                    Column(
                        Modifier.fillMaxWidth().padding(18.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        Text(tr("One-time pairing code"), style = MaterialTheme.typography.labelMedium, color = skin.textDim)
                        SelectionContainer {
                            Text(
                                if (data.length == 8) data.chunked(4).joinToString("–") else data,
                                style = MaterialTheme.typography.headlineMedium,
                                fontFamily = FontFamily.Monospace,
                                fontWeight = FontWeight.Bold,
                                letterSpacing = 4.sp,
                                color = skin.text,
                            )
                        }
                        val pkgs = officialApps[network]
                        if (pkgs != null) {
                            IosPrimaryButton(
                                text = tr("Copy & open %1\$s", Networks.name(network)),
                                onClick = { copy(context, data); openApp(context, pkgs) },
                            )
                            TextButton(onClick = { copy(context, data) }) { Text(tr("Copy code"), color = skin.accent) }
                        } else {
                            IosPrimaryButton(text = tr("Copy code"), onClick = { copy(context, data) })
                        }
                    }
                }
                if (whatsappCode) WhatsAppCodeSteps()
            }
            "progress" -> TransferProgress(d, onSkip)
            else -> CircularProgressIndicator(color = skin.accent)
        }

        Spacer(Modifier.height(6.dp))
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.padding(bottom = 18.dp),
        ) {
            Box(Modifier.size(8.dp).clip(CircleShape).background(AppleColors.iosGreen(skin.dark)))
            Text(tr("Waiting for secure confirmation…"), style = MaterialTheme.typography.labelMedium, color = skin.textDim)
        }
    }
}

private fun copy(context: Context, text: String) {
    // A sign-in code: marked sensitive, so Android 13+ hides it from the clipboard preview.
    val clip = ClipData.newPlainText("code", text).apply {
        description.extras = android.os.PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
    }
    context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
}

private fun openApp(context: Context, packages: List<String>) {
    for (pkg in packages) {
        val intent = context.packageManager.getLaunchIntentForPackage(pkg) ?: continue
        context.startActivity(intent.addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
        return
    }
    val store = android.content.Intent(android.content.Intent.ACTION_VIEW, Uri.parse("market://details?id=${packages.first()}"))
        .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
    try {
        context.startActivity(store)
    } catch (_: android.content.ActivityNotFoundException) {
        context.startActivity(
            android.content.Intent(android.content.Intent.ACTION_VIEW, Uri.parse("https://play.google.com/store/apps/details?id=${packages.first()}"))
                .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK),
        )
    }
}

@Composable
private fun UserInputStep(
    network: String,
    instructions: String,
    params: JSONObject,
    busy: Boolean,
    inputError: String?,
    onStartOver: () -> Unit,
    onReport: (String) -> Unit,
    submit: (JSONObject) -> Unit,
) {
    val skin = LocalSkin.current
    val fields = params.optJSONArray("fields") ?: JSONArray()
    val context = LocalContext.current
    val values = remember(params) { mutableStateMapOf<String, String>() }
    // The country of the phone fields: the phone's own until another is picked.
    var country by remember { mutableStateOf(phoneCountry(context).takeIf { it in DIAL_CODES }.orEmpty()) }
    val showPassword = remember(params) { mutableStateMapOf<String, Boolean>() }

    // Separate captchas from normal grouped Apple input fields
    val normalIndices = (0 until fields.length()).filter {
        val id = fields.getJSONObject(it).getString("id")
        id != "discord.captcha" && id != "signal.captcha"
    }
    val captchaIndices = (0 until fields.length()).filter { it !in normalIndices }

    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        NetworkHeroWithLock(network)
        Spacer(Modifier.height(12.dp))
        Text(
            tr("Connect %1\$s", Networks.name(network)),
            style = MaterialTheme.typography.headlineSmall,
            fontWeight = FontWeight.Bold,
            color = skin.text,
            textAlign = TextAlign.Center,
        )
        Text(
            instructions.ifEmpty { tr("Sent directly to %1\$s from this device.", officialDomainOf(network)) },
            style = MaterialTheme.typography.bodyMedium,
            color = skin.textDim,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 4.dp, bottom = 18.dp),
        )

        captchaIndices.forEach { idx ->
            val f = fields.getJSONObject(idx)
            val id = f.getString("id")
            val desc = f.optString("description")
            if (id == "discord.captcha") DiscordCaptcha(desc) { token -> submit(JSONObject().put(id, token)) }
            if (id == "signal.captcha") SignalCaptcha(desc) { token -> submit(JSONObject().put(id, token)) }
        }

        if (normalIndices.isNotEmpty()) {
            // Apple Account-style grouped input container (no harsh Material outlines!)
            IosGroupedCard {
                normalIndices.forEachIndexed { pos, idx ->
                    val f = fields.getJSONObject(idx)
                    val id = f.getString("id")
                    val type = f.optString("type")
                    val desc = f.optString("description")
                    val options = f.optJSONArray("options")
                    val backup = values["$id.backup"] == "1"
                    val isPw = type == "password"
                    val reveal = showPassword[id] == true
                    val currentVal = values[id] ?: f.optString("default_value")

                    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp)) {
                        Text(
                            tr(f.optString("name", id)),
                            style = MaterialTheme.typography.labelSmall,
                            fontWeight = FontWeight.SemiBold,
                            color = skin.textDim,
                        )
                        Spacer(Modifier.height(4.dp))
                        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                            // Hidden once the number is typed with its own + or 00.
                            if (type == "phone_number" && !currentVal.trim().let { it.startsWith("+") || it.startsWith("00") }) {
                                PhoneCountryButton(country) { country = it }
                            }
                            Box(Modifier.weight(1f)) {
                                if (currentVal.isEmpty()) {
                                    Text(
                                        when (type) {
                                            "phone_number" -> if (country.isNotEmpty()) tr("Phone number") else "+33 6 12 34 56 78"
                                            "password" -> "••••••••••••"
                                            "2fa_code" -> "123 456"
                                            else -> tr(f.optString("name", id))
                                        },
                                        style = MaterialTheme.typography.bodyLarge,
                                        color = skin.textDim.copy(alpha = 0.5f),
                                    )
                                }
                                BasicTextField(
                                    value = currentVal,
                                    onValueChange = { values[id] = it },
                                    singleLine = true,
                                    textStyle = MaterialTheme.typography.bodyLarge.copy(color = skin.text),
                                    cursorBrush = SolidColor(skin.accent),
                                    visualTransformation = if (isPw && !reveal) PasswordVisualTransformation() else VisualTransformation.None,
                                    keyboardOptions = KeyboardOptions(
                                        keyboardType = when (type) {
                                            "password" -> KeyboardType.Password
                                            "phone_number" -> KeyboardType.Phone
                                            "email" -> KeyboardType.Email
                                            "url", "domain" -> KeyboardType.Uri
                                            "2fa_code" -> if (backup) KeyboardType.Password else KeyboardType.Number
                                            else -> KeyboardType.Text
                                        },
                                        autoCorrectEnabled = type != "2fa_code" && type != "password" && type != "username" && type != "email",
                                    ),
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                            if (isPw) {
                                Text(
                                    if (reveal) tr("Hide") else tr("Show"),
                                    color = skin.accent,
                                    style = MaterialTheme.typography.labelMedium,
                                    fontWeight = FontWeight.SemiBold,
                                    modifier = Modifier.padding(start = 10.dp)
                                        .clip(RoundedCornerShape(6.dp))
                                        .clickable { showPassword[id] = !reveal }
                                        .padding(horizontal = 4.dp, vertical = 2.dp),
                                )
                            }
                        }
                        if (desc.isNotEmpty()) {
                            Text(tr(desc), style = MaterialTheme.typography.bodySmall, color = skin.textDim, modifier = Modifier.padding(top = 4.dp))
                        }
                        if (type == "2fa_code" && f.optBoolean("backup")) {
                            Text(
                                if (backup) tr("Use the code from the authenticator app") else tr("Use a backup code"),
                                color = skin.accent,
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.Medium,
                                modifier = Modifier.padding(top = 6.dp).clickable {
                                    values["$id.backup"] = if (backup) "0" else "1"
                                    values[id] = ""
                                },
                            )
                        }
                        if (options != null && options.length() > 0) {
                            Row(
                                Modifier.horizontalScroll(rememberScrollState()).padding(top = 8.dp),
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                for (o in 0 until options.length()) {
                                    val option = options.getString(o)
                                    FilterChip(
                                        selected = currentVal == option,
                                        onClick = { values[id] = option },
                                        label = { Text(option) },
                                    )
                                }
                            }
                        }
                    }
                    if (pos < normalIndices.lastIndex) IosInsetDivider(startIndent = 16.dp)
                }
            }

            if (inputError != null) {
                Spacer(Modifier.height(10.dp))
                Text(tr(inputError), color = AppleColors.iosRed(skin.dark), style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center)
                Row(horizontalArrangement = Arrangement.Center) {
                    TextButton(onClick = onStartOver) { Text(tr("Start over"), color = skin.accent) }
                    TextButton(onClick = { onReport(inputError) }) { Text(tr("Report this problem"), color = skin.textDim) }
                }
            }

            Spacer(Modifier.height(16.dp))
            IosPrimaryButton(
                text = tr("Sign in"),
                enabled = !busy,
                loading = busy,
                onClick = {
                    val out = JSONObject()
                    for (idx in normalIndices) {
                        val f = fields.getJSONObject(idx)
                        val id = f.getString("id")
                        val value = values[id] ?: f.optString("default_value")
                        out.put(id, when (f.optString("type")) {
                            "password" -> value
                            "phone_number" -> normalizePhone(value.trim(), country)
                            else -> value.trim()
                        })
                    }
                    submit(out)
                },
            )
            // A slow answer (WhatsApp's code on a weak connection can take a minute): say it
            // is still on its way rather than leave the spinner alone.
            var slow by remember { mutableStateOf(false) }
            LaunchedEffect(busy) {
                slow = false
                if (busy) {
                    delay(15_000)
                    slow = true
                }
            }
            if (busy && slow) {
                Text(
                    tr("Still waiting for %1\$s… This can take a minute on a slow connection.", Networks.name(network)),
                    style = MaterialTheme.typography.bodySmall,
                    color = skin.textDim,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.padding(top = 10.dp),
                )
            }
        }

        // Apple privacy glyph reassurance footer
        Spacer(Modifier.height(24.dp))
        Box(
            Modifier.size(30.dp).clip(CircleShape).background(skin.accent.copy(alpha = 0.14f)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.Default.Lock, contentDescription = null, tint = skin.accent, modifier = Modifier.size(15.dp))
        }
        Spacer(Modifier.height(8.dp))
        Text(
            tr("Your password is never stored in plain text or sent to Mosaik. Only the session token stays encrypted on this phone."),
            style = MaterialTheme.typography.bodySmall,
            color = skin.textDim,
            textAlign = TextAlign.Center,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
        )
        Spacer(Modifier.height(16.dp))
    }
}

private fun cookieValue(domain: String, name: String): String? {
    val cm = CookieManager.getInstance()
    val d = domain.trimStart('.')
    for (host in listOf(d, "www.$d")) {
        val all = cm.getCookie("https://$host") ?: continue
        all.split(";").map { it.trim() }.firstOrNull { it.startsWith("$name=") }?.substringAfter("=")?.let { return it }
    }
    return null
}

/**
 * Opens the network's own login page inside a Safari SFSafariViewController-style trusted bar
 * displaying the live verified HTTPS domain, load progress, and isolated session indicator.
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun CookieStep(
    network: String,
    params: JSONObject,
    busy: Boolean,
    onCancel: () -> Unit,
    onPageGone: () -> Unit,
    submit: (JSONObject) -> Unit,
) {
    val skin = LocalSkin.current
    val url = params.getString("url")
    val host = Uri.parse(url).host ?: ""
    val fields = params.optJSONArray("fields") ?: JSONArray()
    val extractJs = params.optString("extract_js")
    val hidden = params.optBoolean("hidden")
    val waitUrl = params.optString("wait_for_url_pattern").takeIf { it.isNotEmpty() }?.let { Regex(it) }
    val headerValues = remember(params) { ConcurrentHashMap<String, String>() }
    val jsValues = remember(params) { ConcurrentHashMap<String, String>() }
    var webView by remember { mutableStateOf<WebView?>(null) }
    var currentUrl by remember { mutableStateOf(url) }
    var progress by remember { mutableIntStateOf(0) }
    var submitted by remember(params) { mutableStateOf(false) }
    var collected by remember(params) { mutableStateOf<JSONObject?>(null) }
    // Assisted login (AssistedLogin.kt): Mosaik's own form over the page, which runs hidden.
    val assistDomain = assistDomains[network]
    var assisted by remember(params) { mutableStateOf(assistDomain != null && !hidden) }
    val startUrl = remember(params) { if (assisted) assistedUrl(network, url) else url }
    var phase by remember(params) { mutableStateOf("form") }
    var assistError by remember(params) { mutableStateOf<String?>(null) }
    var pageNote by remember(params) { mutableStateOf<String?>(null) }
    var user by remember(params) { mutableStateOf("") }
    var pass by remember(params) { mutableStateOf("") }
    var code by remember(params) { mutableStateOf("") }
    // The name the page scripts keep their state under, drawn for this screen (AssistedLogin.kt).
    val jsKey = remember { assistKey() }
    val scope = rememberCoroutineScope()
    val hideKeyboard = rememberHideKeyboard()
    // The password is kept only until the session is taken, and never past this screen.
    LaunchedEffect(submitted) { if (submitted) pass = "" }
    DisposableEffect(Unit) { onDispose { pass = "" } }

    fun onAssistState(s: String, text: String) {
        when (s) {
            "code" -> phase = "code"
            "error" -> { phase = "form"; assistError = text.ifEmpty { tr("Check your username and password.") } }
            "page" -> { assisted = false; pageNote = text }
        }
    }

    fun runAssist() {
        val wv = webView ?: return
        hideKeyboard()
        assistError = null
        val resumed = phase == "code"
        val typed = code
        phase = "working"
        scope.launch {
            if (resumed) {
                // The code goes only to the network's own page.
                if (!assistAllowed(network, wv.url)) { onAssistState("page", tr("Finish signing in on the page.")); return@launch }
                evalJs(wv, "window.$jsKey.code(${JSONObject.quote(typed)})")
                code = ""
            }
            driveAssisted(wv, network, jsKey, user.trim(), pass, stop = { submitted || !assisted }, resumed = resumed, onState = ::onAssistState)
        }
    }

    // The extract script runs in the main frame only (evaluateJavascript) and only on the
    // network's own pages; its answer is read back the same way. No bridge any frame could call.
    fun runExtract(view: WebView) {
        if (extractJs.isEmpty() || !loginPageAllowed(network, url, view.url)) return
        view.evaluateJavascript(
            "Promise.resolve(($extractJs)).then(r => { window.${jsKey}x = JSON.stringify(r||{}) }).catch(e => { window.${jsKey}x = '{}' })", null,
        )
    }

    val liveHost = remember(currentUrl) { Uri.parse(currentUrl).host?.removePrefix("www.").orEmpty().ifEmpty { host } }
    val isHttps = remember(currentUrl) { currentUrl.startsWith("https://", ignoreCase = true) }

    Column(Modifier.fillMaxSize()) {
        if (!assisted || submitted) {
        // Safari-style trusted browser bar
        Column(
            Modifier.fillMaxWidth()
                .background(AppleColors.card(skin.dark))
                .padding(top = 6.dp),
        ) {
            Row(
                Modifier.fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    tr("Cancel"),
                    color = skin.accent,
                    style = MaterialTheme.typography.bodyLarge,
                    fontWeight = FontWeight.Medium,
                    modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable(onClick = onCancel).padding(horizontal = 4.dp, vertical = 4.dp),
                )
                Row(
                    Modifier.weight(1f)
                        .clip(RoundedCornerShape(11.dp))
                        .background(AppleColors.cardSecondary(skin.dark))
                        .padding(horizontal = 10.dp, vertical = 7.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.Center,
                ) {
                    if (isHttps) {
                        Icon(Icons.Default.Lock, contentDescription = null, tint = AppleColors.iosGreen(skin.dark), modifier = Modifier.size(13.dp))
                        Spacer(Modifier.width(5.dp))
                    }
                    Text(
                        liveHost,
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.SemiBold,
                        color = skin.text,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                NetworkIcon(network, 26.dp)
            }
            Text(
                pageNote ?: tr("Official page · Mosaik continues automatically once you sign in"),
                style = MaterialTheme.typography.labelSmall,
                color = skin.textDim,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 6.dp),
            )
            // LinkedIn's "Continue with Google" doesn't work in an app's web view.
            if (network == "linkedin" && !submitted) Text(
                tr("Account made with Google? Add a password on LinkedIn first, then sign in here."),
                style = MaterialTheme.typography.labelSmall,
                color = skin.textDim,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, bottom = 6.dp),
            )
            if (progress in 1..99) {
                LinearProgressIndicator(
                    progress = { progress / 100f },
                    modifier = Modifier.fillMaxWidth().height(2.dp),
                    color = skin.accent,
                    trackColor = Color.Transparent,
                )
            } else {
                IosInsetDivider(startIndent = 0.dp)
            }
        }

        if (hidden || submitted) {
            Column(
                Modifier.fillMaxWidth().padding(28.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                NetworkHeroWithLock(network)
                CircularProgressIndicator(Modifier.size(26.dp), strokeWidth = 2.4.dp, color = skin.accent)
                Text(
                    if (submitted) tr("Connecting…") else tr("Checking with %1\$s…", host.removePrefix("www.")),
                    style = MaterialTheme.typography.bodyMedium,
                    color = skin.textDim,
                )
            }
        } else {
            val ready = collected
            if (ready != null) {
                Box(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
                    IosPrimaryButton(
                        text = tr("I'm logged in, continue"),
                        enabled = !busy,
                        loading = busy,
                        onClick = { submitted = true; submit(ready) },
                    )
                }
            }
        }

        }
        Box(if (hidden || submitted) Modifier.size(1.dp) else Modifier.weight(1f).fillMaxWidth()) {
        AndroidView(
            modifier = Modifier.fillMaxSize(),
            factory = { ctx ->
                val cm = CookieManager.getInstance()
                cm.setAcceptCookie(true)
                params.optJSONArray("initial_cookies")?.let { arr ->
                    for (i in 0 until arr.length()) {
                        val c = arr.getJSONObject(i)
                        val secure = if (c.optBoolean("secure", true)) "; Secure" else ""
                        cm.setCookie(
                            "https://" + c.getString("domain").trimStart('.'),
                            "${c.getString("name")}=${c.getString("value")}; Domain=${c.getString("domain")}; Path=${c.optString("path", "/").ifEmpty { "/" }}$secure",
                        )
                    }
                }
                WebView(ctx).apply {
                    layoutParams = android.view.ViewGroup.LayoutParams(
                        android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                        android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                    )
                    settings.javaScriptEnabled = true
                    settings.domStorageEnabled = true
                    settings.javaScriptCanOpenWindowsAutomatically = false
                    settings.userAgentString = params.optString("user_agent").takeIf { it.isNotEmpty() }
                        ?: settings.userAgentString.replace("; wv)", ")")
                    // A desktop Chrome's User-Agent gets that Chrome's client hints too, so the
                    // page sees one browser (not an Android WebView behind a Chrome name).
                    app.omnichat.BrowserHints.apply(settings)
                    if (!settings.userAgentString.contains("Mobile")) {
                        settings.useWideViewPort = true
                        settings.loadWithOverviewMode = true
                        settings.builtInZoomControls = true
                        settings.displayZoomControls = false
                    }
                    cm.setAcceptThirdPartyCookies(this, true)
                    webChromeClient = object : WebChromeClient() {
                        override fun onProgressChanged(view: WebView?, newProgress: Int) {
                            progress = newProgress
                        }
                    }
                    webViewClient = object : WebViewClient() {
                        override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? {
                            val reqUrl = request.url.toString()
                            // Extra Privacy: what only follows the visitor is not loaded.
                            if (!request.isForMainFrame && app.omnichat.Shield.isTracker(reqUrl)) return WebResourceResponse("text/plain", "utf-8", 204, "No Content", emptyMap(), java.io.ByteArrayInputStream(ByteArray(0)))
                            for (i in 0 until fields.length()) {
                                val field = fields.getJSONObject(i)
                                val sources = field.optJSONArray("sources") ?: continue
                                for (j in 0 until sources.length()) {
                                    val src = sources.getJSONObject(j)
                                    if (src.optString("type") != "request_header") continue
                                    val re = src.optString("request_url_regex")
                                    if (re.isNotEmpty() && !Regex(re).containsMatchIn(reqUrl)) continue
                                    val name = src.getString("name")
                                    val value = request.requestHeaders.entries.firstOrNull { it.key.equals(name, true) }?.value
                                        ?: if (name.equals("cookie", true)) CookieManager.getInstance().getCookie(reqUrl) else null
                                    if (!value.isNullOrEmpty()) headerValues[field.getString("id")] = value
                                }
                            }
                            return null
                        }

                        override fun doUpdateVisitedHistory(view: WebView, pageUrl: String, isReload: Boolean) {
                            currentUrl = pageUrl
                            // Where the login went, for a report (pageTrace keeps no id or token).
                            android.util.Log.i("Mosaik", "login page ($network): ${pageTrace(pageUrl)}")
                        }

                        override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, response: WebResourceResponse) {
                            if (request.isForMainFrame) android.util.Log.w("Mosaik", "login page ($network): HTTP ${response.statusCode} on ${pageTrace(request.url.toString())}")
                        }

                        override fun onReceivedError(view: WebView, request: WebResourceRequest, error: android.webkit.WebResourceError) {
                            if (request.isForMainFrame) android.util.Log.w("Mosaik", "login page ($network): ${error.description} on ${pageTrace(request.url.toString())}")
                        }

                        // Without this, the page's process ending (killed for memory while the
                        // new account syncs, or crashed) ended the whole app.
                        override fun onRenderProcessGone(view: WebView, detail: android.webkit.RenderProcessGoneDetail): Boolean =
                            app.omnichat.WebViewGone.handle(view, detail, "login $network") {
                                if (webView === view) webView = null
                                // The session already went to the engine: the login goes on there.
                                if (!submitted) onPageGone()
                            }

                        override fun onPageFinished(view: WebView, pageUrl: String) {
                            currentUrl = pageUrl
                            view.evaluateJavascript(NO_AUTOCAP_JS.replace("__K__", jsKey + "n"), null)
                            view.evaluateJavascript(declineCookiesJs(jsKey), null)
                            // The form's helpers only on the network's own pages, over https.
                            if (assistDomain != null && assistAllowed(network, pageUrl)) {
                                assistHosts[network]?.let { view.evaluateJavascript(assistJs(jsKey, it), null) }
                            }
                            runExtract(view)
                        }
                    }
                    if (assisted) importantForAutofill = android.view.View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
                    loadUrl(startUrl)
                    webView = this
                }
            },
            // The page goes with the screen: nothing left loading or running, no bridge kept.
            onRelease = { wv ->
                runCatching {
                    CookieManager.getInstance().flush()
                    wv.stopLoading()
                    wv.destroy()
                }
            },
        )
        if (assisted && !submitted) {
            AssistedForm(
                network, phase, user, pass, code, assistError,
                onUser = { user = it }, onPass = { pass = it }, onCode = { code = it },
                onSubmit = ::runAssist,
                onShowPage = { assisted = false },
                modifier = Modifier.matchParentSize(),
            )
            Text(
                tr("Cancel"), color = skin.accent, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium,
                modifier = Modifier.align(Alignment.TopStart).padding(12.dp).clip(RoundedCornerShape(8.dp)).clickable(onClick = onCancel).padding(4.dp),
            )
        }
        }
    }

    LaunchedEffect(params) {
        var ticks = 0
        while (!submitted) {
            delay(400)
            ticks++
            val wv = webView ?: continue
            wv.url?.let { currentUrl = it }
            if (extractJs.isNotEmpty() && ticks % 8 == 0) runExtract(wv)
            if (extractJs.isNotEmpty() && loginPageAllowed(network, url, wv.url)) {
                evalString(wv, "window.${jsKey}x || ''")?.takeIf { it.isNotEmpty() }?.let { json ->
                    runCatching {
                        val o = JSONObject(json)
                        o.keys().forEach { k -> o.optString(k).takeIf { it.isNotEmpty() }?.let { jsValues[k] = it } }
                    }
                }
            }
            val out = JSONObject()
            var missing = false
            for (i in 0 until fields.length()) {
                val f = fields.getJSONObject(i)
                val id = f.getString("id")
                var value: String? = jsValues[id] ?: headerValues[id]
                val sources = f.optJSONArray("sources") ?: JSONArray()
                for (j in 0 until sources.length()) {
                    if (!value.isNullOrEmpty()) break
                    val src = sources.getJSONObject(j)
                    when (src.optString("type")) {
                        "cookie" -> value = cookieValue(src.optString("cookie_domain").ifEmpty { host }, src.getString("name"))
                        "local_storage" -> value = evalString(wv, "localStorage.getItem(${JSONObject.quote(src.getString("name"))})")
                        "special" -> value = jsValues[src.getString("name")]
                    }
                }
                val pattern = f.optString("pattern")
                if (!value.isNullOrEmpty() && pattern.isNotEmpty() && !Regex(pattern).matches(value)) value = null
                if (value.isNullOrEmpty()) {
                    if (f.optBoolean("required")) missing = true
                } else {
                    out.put(id, value)
                }
            }
            val next = if (missing) null else out
            if (next?.toString() != collected?.toString()) collected = next
            val urlOk = waitUrl == null || waitUrl.containsMatchIn(currentUrl)
            if (!missing && urlOk) {
                CookieManager.getInstance().flush()
                wv.stopLoading()
                submitted = true
                submit(out)
            }
        }
    }
}

private const val NO_AUTOCAP_JS = """
(function () {
  var K = '__K__';
  function fix(root) {
    (root.querySelectorAll ? root.querySelectorAll('input') : []).forEach(function (i) {
      var t = (i.type || 'text').toLowerCase();
      if (t !== 'text' && t !== 'email' && t !== 'tel' && t !== 'search') return;
      i.setAttribute('autocapitalize', 'none');
      i.setAttribute('autocorrect', 'off');
      i.setAttribute('spellcheck', 'false');
    });
  }
  fix(document);
  if (Object.prototype.hasOwnProperty.call(window, K)) return;
  var queued = false;
  var mo = new MutationObserver(function () {
    if (queued) return;
    queued = true;
    setTimeout(function () { queued = false; fix(document); }, 200);
  });
  Object.defineProperty(window, K, { value: true, enumerable: false });
  mo.observe(document.documentElement, { childList: true, subtree: true });
})();
"""

private suspend fun evalString(wv: WebView, js: String): String? {
    val result = CompletableDeferred<String?>()
    wv.evaluateJavascript(js) { raw ->
        result.complete(if (raw == null || raw == "null") null else runCatching { JSONArray("[$raw]").getString(0) }.getOrNull())
    }
    return kotlinx.coroutines.withTimeoutOrNull(3_000) { result.await() }
}

private suspend fun clearWebSession(network: String) {
    val sites = when (network) {
        "instagram" -> listOf("instagram.com", "facebook.com")
        "facebook", "messenger" -> listOf("facebook.com", "messenger.com")
        "discord" -> listOf("discord.com")
        "snapchat" -> listOf("snapchat.com")
        "tiktok" -> listOf("tiktok.com")
        "linkedin" -> listOf("linkedin.com")
        else -> emptyList()
    }
    val cm = CookieManager.getInstance()
    if (sites.isEmpty()) return
    // Only this network's sites: not the whole web view, whose other sessions stay in use
    // (TikTokPage acts with tiktok.com's cookies after its login). Every subdomain the logins
    // use, and Secure on each expiry (without it the __Host- and __Secure- cookies, such as
    // Snapchat's, are refused and stay).
    val storage = WebStorage.getInstance()
    for (site in sites) {
        for (sub in listOf("www.", "", "accounts.", "m.", "i.", "web.", "business.", "accountscenter.")) {
            val host = "https://$sub$site"
            cm.getCookie(host)?.split(";")?.map { it.substringBefore("=").trim() }?.filter { it.isNotEmpty() }?.forEach { name ->
                cm.setCookie(host, "$name=; Max-Age=0; Path=/; Secure")
                if (!name.startsWith("__Host-")) cm.setCookie(host, "$name=; Max-Age=0; Path=/; Domain=.$site; Secure")
            }
            storage.deleteOrigin(host)
        }
    }
    cm.flush()
}

private fun shareQr(context: Context, data: String) {
    runCatching {
        val png = Qr.png(data, 1024)
        val dir = java.io.File(context.cacheDir, "share").apply { mkdirs() }
        val file = java.io.File(dir, "link-qr.png").apply { writeBytes(png) }
        val uri = androidx.core.content.FileProvider.getUriForFile(context, context.packageName + ".files", file)
        val send = android.content.Intent(android.content.Intent.ACTION_SEND).setType("image/png")
            .putExtra(android.content.Intent.EXTRA_STREAM, uri).addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION)
        context.startActivity(android.content.Intent.createChooser(send, tr("Share the QR code")))
    }.onFailure { Banner.error(it.shown ?: tr("Sharing failed")) }
}

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun DiscordCaptcha(params: String, done: (String) -> Unit) {
    val p = remember(params) { runCatching { JSONObject(params) }.getOrDefault(JSONObject()) }
    var sent by remember { mutableStateOf(false) }
    val sitekey = p.optString("sitekey").replace(Regex("[^A-Za-z0-9-]"), "")
    // Quoted for the script, and no "</" that would close the script block early.
    val rqdata = JSONObject.quote(p.optString("rqdata")).replace("</", "<\\/")
    val dark = LocalSkin.current.dark
    val html = """
        <!doctype html><html><head><meta name="viewport" content="width=device-width,initial-scale=1">
        <script src="https://js.hcaptcha.com/1/api.js?render=explicit&onload=ready" async defer></script>
        <style>body{margin:0;display:flex;justify-content:center;padding-top:16px;background:${if (dark) "#1C1C1E" else "#fff"}}</style></head>
        <body><div id="c"></div><script>
        function ready(){
          var id = hcaptcha.render('c', { sitekey: '$sitekey', theme: '${if (dark) "dark" else "light"}',
            callback: function(t){ AndroidHost.done(t); } });
          var rq = $rqdata;
          if (rq) hcaptcha.setData(id, { rqdata: rq });
        }
        </script></body></html>
    """.trimIndent()
    AndroidView(
        factory = { ctx ->
            WebView(ctx).apply {
                layoutParams = android.view.ViewGroup.LayoutParams(
                    android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                    android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                )
                settings.javaScriptEnabled = true
                settings.domStorageEnabled = true
                // Its page's process ending doesn't end the app (WebViewGone).
                webViewClient = object : WebViewClient() {
                    override fun onRenderProcessGone(view: WebView, detail: android.webkit.RenderProcessGoneDetail): Boolean =
                        app.omnichat.WebViewGone.handle(view, detail, "discord captcha")
                }
                addJavascriptInterface(object {
                    @JavascriptInterface
                    fun done(token: String) {
                        post { if (!sent && token.isNotEmpty()) { sent = true; done(token) } }
                    }
                }, "AndroidHost")
                loadDataWithBaseURL("https://discord.com/login", html, "text/html", "utf-8", null)
            }
        },
        // The challenge goes with the screen: nothing left running, no bridge kept.
        onRelease = { wv -> runCatching { wv.stopLoading(); wv.removeJavascriptInterface("AndroidHost"); wv.destroy() } },
        modifier = Modifier.fillMaxWidth().height(520.dp).clip(RoundedCornerShape(16.dp)),
    )
}

@Composable
private fun SignalCaptcha(url: String, done: (String) -> Unit) {
    var sent by remember { mutableStateOf(false) }
    AndroidView(
        factory = { ctx ->
            WebView(ctx).apply {
                layoutParams = android.view.ViewGroup.LayoutParams(
                    android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                    android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                )
                settings.javaScriptEnabled = true
                settings.domStorageEnabled = true
                webViewClient = object : WebViewClient() {
                    override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                        val u = request.url.toString()
                        if (u.startsWith("signalcaptcha://")) {
                            if (!sent) { sent = true; done(u.removePrefix("signalcaptcha://")) }
                            return true
                        }
                        return false
                    }

                    override fun onRenderProcessGone(view: WebView, detail: android.webkit.RenderProcessGoneDetail): Boolean =
                        app.omnichat.WebViewGone.handle(view, detail, "signal captcha")
                }
                loadUrl(url.ifEmpty { "https://signalcaptchas.org/registration/generate.html" })
            }
        },
        onRelease = { wv -> runCatching { wv.stopLoading(); wv.destroy() } },
        modifier = Modifier.fillMaxWidth().height(520.dp).clip(RoundedCornerShape(16.dp)),
    )
}

/** A history transfer after linking (Signal): waiting for the phone, downloading, importing. */
@Composable
private fun TransferProgress(d: JSONObject, onSkip: (String) -> Unit) {
    val skin = LocalSkin.current
    val phase = d.optString("phase")
    val done = d.optLong("done")
    val total = d.optLong("total")
    var skipped by remember { mutableStateOf(false) }
    IosGroupedCard {
        Column(
            Modifier.fillMaxWidth().padding(18.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(tr("Transferring your messages…"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = skin.text)
            if (phase == "downloading" && total > 0) {
                LinearProgressIndicator(
                    progress = { (done.toFloat() / total).coerceIn(0f, 1f) },
                    modifier = Modifier.fillMaxWidth(),
                    color = skin.accent,
                )
            } else {
                LinearProgressIndicator(Modifier.fillMaxWidth(), color = skin.accent)
            }
            val mb = { n: Long -> String.format(java.util.Locale.ROOT, "%.1f", n / 1_048_576.0) }
            Text(
                when (phase) {
                    "downloading" -> if (total > 0) tr("Downloading: %1\$s of %2\$s MB", mb(done), mb(total)) else tr("Downloading: %1\$s MB", mb(done))
                    "importing" -> if (done > 0) tr("Adding your chats: %1\$s messages", done.toString()) else tr("Adding your chats…")
                    else -> tr("Waiting for your phone. If Signal asks, choose to transfer your message history.")
                },
                style = MaterialTheme.typography.bodyMedium,
                color = skin.textDim,
                textAlign = TextAlign.Center,
            )
            val field = d.optString("skip")
            if (field.isNotEmpty()) {
                TextButton(enabled = !skipped, onClick = { skipped = true; onSkip(field) }) {
                    Text(if (phase == "waiting") tr("Skip, start without my older messages") else tr("Continue in the background"), color = skin.accent)
                }
            }
        }
    }
}

/** The kind of a login error, for the count of where logins stop (never the error's text,
 *  which can hold a number or a name). */
internal fun loginFailureKind(message: String): String {
    val m = message.lowercase()
    return when {
        listOf("timed out", "timeout", "expired").any { it in m } -> "timeout"
        listOf("reach", "connection", "network", "internet", "unreachable", "dns").any { it in m } -> "network"
        listOf("wait", "rate", "too many", "later").any { it in m } -> "rate"
        listOf("number", "country code").any { it in m } -> "number"
        listOf("captcha", "a person", "robot").any { it in m } -> "captcha"
        listOf("password", "credentials").any { it in m } -> "password"
        listOf("refused", "isn't available", "not available", "blocked", "banned").any { it in m } -> "refused"
        else -> "other"
    }
}

/** A login page's address for the log: its host and the path's plain words only
 *  (instagram.com/challenge/action), never ids, codes or the query. */
internal fun pageTrace(url: String): String {
    val u = runCatching { Uri.parse(url) }.getOrNull() ?: return "?"
    val words = u.pathSegments.orEmpty().filter { Regex("[a-z_-]{1,24}").matches(it) }
    return (listOf(u.host.orEmpty()) + words).joinToString("/")
}

/**
 * Where to type WhatsApp's code, step by step as on an iPhone's setup screens: many didn't find
 * "Linked devices" from one line of arrows. The menus' names are in bold (**…** in the texts).
 */
@Composable
private fun WhatsAppCodeSteps() {
    val skin = LocalSkin.current
    val steps = listOf(
        tr("Open **WhatsApp** (the button above copies the code too)."),
        tr("Tap **⋮** at the top right (on iPhone: **Settings**), then **Linked devices**."),
        tr("Tap **Link a device**, then **Link with phone number instead**, at the bottom."),
        tr("Type the code above, or paste it."),
    )
    Column(Modifier.fillMaxWidth()) {
        Text(
            tr("On the phone with this WhatsApp account").uppercase(),
            style = MaterialTheme.typography.labelSmall,
            fontWeight = FontWeight.Medium,
            letterSpacing = 0.4.sp,
            color = skin.textDim,
            modifier = Modifier.padding(start = 16.dp, bottom = 6.dp),
        )
        IosGroupedCard {
            steps.forEachIndexed { i, step ->
                Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 11.dp), verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(26.dp).clip(CircleShape).background(skin.accent), contentAlignment = Alignment.Center) {
                        Text("${i + 1}", color = Color.White, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Bold)
                    }
                    Text(boldMarked(step), style = MaterialTheme.typography.bodyMedium, color = skin.text, modifier = Modifier.padding(start = 14.dp))
                }
                if (i < steps.lastIndex) IosInsetDivider(startIndent = 54.dp)
            }
        }
        Text(
            tr("WhatsApp may also show a notification to link a device: tap it to type the code straight away."),
            style = MaterialTheme.typography.bodySmall,
            color = skin.textDim,
            modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 6.dp),
        )
    }
}

/** A text whose **parts** are in bold. */
private fun boldMarked(text: String) = androidx.compose.ui.text.buildAnnotatedString {
    text.split("**").forEachIndexed { i, part ->
        if (i % 2 == 1) withStyle(androidx.compose.ui.text.SpanStyle(fontWeight = FontWeight.SemiBold)) { append(part) } else append(part)
    }
}
