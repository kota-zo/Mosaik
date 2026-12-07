package app.omnichat.ui

import app.omnichat.tr
import android.content.Intent
import android.net.Uri
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.omnichat.BuildConfig
import app.omnichat.GitHubRelease
import app.omnichat.GitHubUpdater
import app.omnichat.UpdateDialog
import app.omnichat.shown
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext


/** Version, license, where to get the source, and the licenses of everything the app includes. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AboutScreen(back: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var document by remember { mutableStateOf<Pair<String, String>?>(null) }
    var checkingUpdate by remember { mutableStateOf(false) }
    var updateStatus by remember { mutableStateOf<String?>(null) }
    var updateRelease by remember { mutableStateOf<GitHubRelease?>(null) }
    val open = { url: String -> runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } }

    document?.let { (title, asset) ->
        BackHandler { document = null }
        LicenseText(title, asset, back = { document = null })
        return
    }

    LargeTitlePage(title = tr("About"), back = back, grouped = false) { item(key = "about") {
        Column(Modifier.fillMaxWidth().padding(16.dp)) {
            // The version: taps and a long press can be ways into the private space (nothing otherwise).
            var taps by remember { mutableStateOf(0) }
            LaunchedEffect(taps) {
                if (taps == 0) return@LaunchedEffect
                kotlinx.coroutines.delay(800)
                app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.taps(taps))
                taps = 0
            }
            Text(
                tr("Mosaik %1\$s", BuildConfig.VERSION_NAME), style = MaterialTheme.typography.titleLarge,
                modifier = Modifier.pointerInput(Unit) {
                    detectTapGestures(onTap = { taps++ }, onLongPress = { taps = 0; app.omnichat.PrivateSpace.knock(context, app.omnichat.Gesture.ABOUT) })
                },
            )
            if (!app.omnichat.GoSide.PRESENT) {
                Text(
                    tr("Mosaik connects your messaging accounts from this phone: your messages go straight between " +
                        "the phone and each network, never through our servers."),
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.padding(top = 12.dp),
                )
                Text(
                    tr("Mosaik is not affiliated with or endorsed by Meta, WhatsApp, Instagram, Telegram, Discord or Snapchat. Their names are used " +
                        "only to say which networks it connects to."),
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(top = 8.dp, bottom = 16.dp),
                )
                // Updates from GitHub only in the published APK (a store build updates from its store).
                if (GitHubUpdater.enabled) AccentOutlinedButton(
                    onClick = {
                        if (checkingUpdate) return@AccentOutlinedButton
                        checkingUpdate = true
                        updateStatus = null
                        scope.launch {
                            GitHubUpdater.check(context, force = true)
                                .onSuccess { rel ->
                                    checkingUpdate = false
                                    if (rel != null) updateRelease = rel
                                    else updateStatus = tr("You are on the latest version.")
                                }
                                .onFailure { err ->
                                    checkingUpdate = false
                                    updateStatus = err.shown ?: tr("Could not check for updates")
                                }
                        }
                    },
                ) { Text(if (checkingUpdate) tr("Checking for updates…") else tr("Check for updates")) }
                updateStatus?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp))
                }
                if (BuildConfig.SOURCE_URL.isNotEmpty()) {
                    TextButton(onClick = { open(BuildConfig.SOURCE_URL) }) { Text(tr("GitHub: %1\$s", BuildConfig.GITHUB_REPO)) }
                }
                // Who publishes Mosaik. The seller's legal notice and contact are only in the terms of
                // use (section 1), shown just below and from the plans screen.
                Text(tr("Published by kotazo"), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp))
                AccentOutlinedButton(onClick = { WhatsNew.show() }, modifier = Modifier.padding(top = 8.dp)) { Text(tr("What's new")) }
                AccentOutlinedButton(onClick = { document = "Terms of use" to "TERMS.txt" }, modifier = Modifier.padding(top = 8.dp)) { Text(tr("Terms of use")) }
                AccentOutlinedButton(onClick = { document = "Privacy policy" to "PRIVACY.txt" }, modifier = Modifier.padding(top = 8.dp)) { Text(tr("Privacy policy")) }
                var stats by remember { mutableStateOf(app.omnichat.Analytics.isEnabled(context)) }
                androidx.compose.foundation.layout.Row(
                    Modifier.fillMaxWidth().padding(top = 10.dp, bottom = 2.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f).padding(end = 12.dp)) {
                        Text(tr("Anonymous usage counts"), style = MaterialTheme.typography.bodyMedium)
                        Text(
                            tr("Totals only, with nothing that identifies you or this phone."),
                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    IosSwitch(checked = stats, onCheckedChange = { stats = it; app.omnichat.Analytics.setEnabled(context, it) })
                }
                AccentOutlinedButton(onClick = { document = "License" to "LICENSE.txt" }, modifier = Modifier.padding(top = 8.dp)) { Text(tr("License (PolyForm Shield 1.0.0)")) }
                AccentOutlinedButton(
                    onClick = { document = "Third-party licenses" to "THIRD_PARTY_NOTICES.txt" },
                    modifier = Modifier.padding(top = 8.dp),
                ) { Text(tr("Third-party licenses")) }
                updateRelease?.let { rel -> UpdateDialog(rel) { updateRelease = null } }
            }
        }
    } }
}

/** Shows a bundled text asset; split into blocks so a long file scrolls smoothly. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun LicenseText(title: String, asset: String, back: () -> Unit) {
    val context = LocalContext.current
    var blocks by remember(asset) { mutableStateOf<List<String>?>(null) }
    LaunchedEffect(asset) {
        blocks = withContext(Dispatchers.IO) {
            runCatching { context.assets.open(asset).bufferedReader().use { it.readText() } }
                .map(::legalInLanguage)
                .getOrElse { "Couldn't read $asset: ${it.message}" }
                .lines().chunked(40).map { it.joinToString("\n") }
        }
    }
    // Addresses in the texts (the legal notice page) open in the browser when tapped.
    val linkColor = MaterialTheme.colorScheme.primary
    LargeTitlePage(title = tr(title), back = back, grouped = false, horizontalPadding = 12.dp) {
        val list = blocks
        if (list == null) {
            item(key = "loading") { SkeletonRows(rows = 12, avatar = 0.dp) }
        } else {
            items(list) { Text(withLinks(it, linkColor), fontFamily = FontFamily.Monospace, fontSize = 11.sp, lineHeight = 14.sp) }
        }
    }
}

private val httpsLink = Regex("""https://[^\s<>"'()\[\]]+""")

/** [text] with its https:// addresses as links (through the app's link check, ui/Links.kt). */
internal fun withLinks(text: String, color: androidx.compose.ui.graphics.Color): androidx.compose.ui.text.AnnotatedString =
    androidx.compose.ui.text.buildAnnotatedString {
        append(text)
        val style = androidx.compose.ui.text.TextLinkStyles(
            androidx.compose.ui.text.SpanStyle(color = color, textDecoration = androidx.compose.ui.text.style.TextDecoration.Underline),
        )
        for (m in httpsLink.findAll(text)) {
            // A sentence's full stop or comma after the address is not part of it.
            val url = m.value.trimEnd('.', ',', ';', ':', '!', '?')
            if (!Links.safe(url)) continue
            addLink(androidx.compose.ui.text.LinkAnnotation.Url(url, style), m.range.first, m.range.first + url.length)
        }
    }

/**
 * The terms and the privacy policy are written in French, then in English under a line of
 * dashes: in French, the French part; in any other language, the English one (the legal texts
 * exist in these two languages only). Another text is shown whole.
 */
internal fun legalInLanguage(text: String): String {
    val line = "\n" + "-".repeat(80) + "\n"
    val at = text.indexOf(line)
    if (at < 0 || !text.substring(0, at).contains("(English below.)")) return text
    return if (app.omnichat.I18n.table === app.omnichat.I18nFr.table) text.substring(0, at).replace("(English below.)\n\n", "").trimEnd() + "\n"
    else text.substring(at + line.length).trimStart('\n')
}
