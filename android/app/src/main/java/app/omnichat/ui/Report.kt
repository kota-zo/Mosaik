package app.omnichat.ui

import android.content.Context
import android.os.Build
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.clickable
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.omnichat.Premium
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File

/**
 * A problem report: what the person wrote, the phone and app, and the app's own recent logs
 * (its process only), with phone numbers, e-mail addresses, IDs, links and keys taken out.
 * Nothing leaves the phone until the person saves it as a file or sends it.
 */
object BugReport {
    /** The phone, the app, the plan and the connected networks (names only). */
    suspend fun info(context: Context, repo: Repo): JSONObject {
        val pi = runCatching { context.packageManager.getPackageInfo(context.packageName, 0) }.getOrNull()
        val nets = runCatching { repo.networks() }.getOrNull().orEmpty().filter { it.logins.isNotEmpty() }
        val plan = when (Premium.state.value.level) { Premium.PRIVACY -> "privacy"; Premium.PREMIUM -> "premium"; Premium.PLUS -> "plus"; else -> "free" }
        return JSONObject()
            .put("version", "${pi?.versionName} (${pi?.longVersionCode})")
            .put("device", "Android ${Build.VERSION.RELEASE} (API ${Build.VERSION.SDK_INT}), ${Build.MANUFACTURER} ${Build.MODEL}")
            .put("networks", nets.joinToString(", ") { n -> n.id + if (n.logins.size > 1) " ×${n.logins.size}" else "" })
            .put("plan", plan)
    }

    /** This process's recent logs and the last crash reports, made anonymous. */
    suspend fun logs(context: Context): String = withContext(Dispatchers.IO) {
        val out = StringBuilder()
        File(context.filesDir, "core/logs").listFiles { f -> f.name.startsWith("crash-") || f.name.startsWith("seen-crash-") }
            ?.sortedBy { it.lastModified() }?.takeLast(3)
            ?.forEach { out.appendLine("=== ${it.name}").appendLine(it.readText().take(20_000)).appendLine() }
        // The engine's own log (its last 200 kB).
        File(context.filesDir, "core/logs/engine.log").takeIf { it.exists() }?.let { f ->
            runCatching {
                java.io.RandomAccessFile(f, "r").use { r ->
                    val n = minOf(r.length(), 200_000L); r.seek(r.length() - n)
                    val b = ByteArray(n.toInt()); r.readFully(b)
                    out.appendLine("=== engine.log").appendLine(String(b).substringAfter('\n')).appendLine()
                }
            }
        }
        val log = runCatching {
            val p = ProcessBuilder("logcat", "-d", "-v", "threadtime", "--pid=${android.os.Process.myPid()}", "-t", "3000")
                .redirectErrorStream(true).start()
            p.inputStream.bufferedReader().use { it.readText() }.also { p.waitFor() }
        }.getOrElse { "logcat: ${it.message}" }
        // Android's own drawing lines (every frame, every keyboard move) said nothing about a
        // problem and filled the report; the rest gets what room is left under the server's
        // limit (400,000 characters with the text): past it the report was refused (413).
        val useful = log.lineSequence().filterNot { line -> LOGCAT_NOISE.any { line.contains(it) } }.joinToString("\n")
        val room = (MAX_LOGS - out.length).coerceIn(0, 120_000)
        out.appendLine("=== logcat").append(useful.takeLast(room))
        clean(out.toString()).take(MAX_LOGS)
    }

    /** What the logs may weigh, under the server's 400,000 characters for text and logs. */
    private const val MAX_LOGS = 380_000

    private val LOGCAT_NOISE = listOf(
        "VRI[", "BLASTBufferQueue", "InsetsController", "InsetsSourceConsumer", "ImeTracker", "setRequestedFrameRate",
        "perf_hint", "ViewRootImpl", "HWUI", "Choreographer", "SurfaceView", "InputMethodManager", "ScrollIdentify",
    )

    private val rules = listOf(
        // Links: the address only, never the path or query (they carry IDs and tokens).
        Regex("""(https?|wss?)://([A-Za-z0-9.-]+)[^\s"'<>)]*""") to "$1://$2/…",
        Regex("""[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}""") to "<email>",
        // WhatsApp/Signal-style addresses and phone numbers.
        Regex("""\b\d{6,}(:\d+)?@(s\.whatsapp\.net|lid|g\.us|c\.us|broadcast|newsletter)\b""") to "<jid>",
        Regex("""\+?\d[\d \-]{7,}\d""") to "<number>",
        // Long tokens, keys, cookies and hashes.
        Regex("""\b[A-Za-z0-9_\-+/=]{32,}\b""") to "<token>",
        Regex("""\b[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}\b""") to "<uuid>",
        Regex("""(?i)(sessionid|csrftoken|authorization|token|cookie|password|passwd|secret)(["']?\s*[:=]\s*)[^\s,;}]+""") to "$1$2<hidden>",
    )

    fun clean(text: String): String = rules.fold(text) { t, (re, by) -> re.replace(t, by) }

    /** The whole report as one text, for a file. */
    fun text(what: String, info: JSONObject, logs: String): String = buildString {
        appendLine("Mosaik problem report")
        appendLine("Version: ${info.optString("version")}")
        appendLine("Phone: ${info.optString("device")}")
        appendLine("Plan: ${info.optString("plan")}")
        appendLine("Networks: ${info.optString("networks")}")
        appendLine()
        appendLine("What happened:")
        appendLine(what.ifBlank { "-" })
        if (logs.isNotEmpty()) { appendLine(); appendLine(logs) }
    }
}

@Composable
fun ReportDialog(repo: Repo, initial: String = "", dismiss: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var what by remember { mutableStateOf(initial) }
    var withLogs by remember { mutableStateOf(true) }
    var busy by remember { mutableStateOf(false) }
    var preview by remember { mutableStateOf<String?>(null) }
    var sent by remember { mutableStateOf<String?>(null) }
    var error by remember { mutableStateOf<String?>(null) }

    suspend fun build(): Pair<JSONObject, String> = BugReport.info(context, repo) to (if (withLogs) BugReport.logs(context) else "")

    preview?.let { p ->
        MosaikSheet(title = tr("What will be sent"), onDismiss = { preview = null }) { sheet ->
            SheetCard {
                SelectionContainer {
                    Text(
                        p, fontFamily = FontFamily.Monospace, fontSize = 10.sp, lineHeight = 13.sp, color = LocalSkin.current.text,
                        modifier = Modifier.heightIn(max = 420.dp).verticalScroll(rememberScrollState()).padding(12.dp),
                    )
                }
            }
            SheetButton(tr("Close"), primary = false, onClick = { sheet.close() })
        }
        return
    }
    sent?.let { id ->
        MosaikSheet(title = tr("Report sent"), onDismiss = dismiss) { sheet ->
            SheetText(tr("Thank you! If you write to us about it, give this reference: %1\$s", id))
            SheetButton(tr("OK"), onClick = { sheet.close() })
        }
        return
    }
    MosaikSheet(title = tr("Report a problem"), onDismiss = { if (!busy) dismiss() }) { sheet ->
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
            SheetCard {
                SheetField(what, { what = it.take(5000) }, tr("What happened? What did you do just before?"), singleLine = false)
            }
            SheetCard {
                IosSettingsRow(
                    title = tr("Add Mosaik's recent logs"), showChevron = false,
                    trailing = { IosSwitch(withLogs, { withLogs = it }) },
                    onClick = { withLogs = !withLogs },
                )
                IosInsetDivider(startIndent = 16.dp)
                IosSettingsRow(
                    title = tr("See what will be sent"),
                    onClick = { if (!busy) scope.launch { busy = true; val (i, l) = build(); preview = BugReport.text(what, i, l); busy = false } },
                )
            }
            SheetText(tr("The logs say what the app did, not your messages. Phone numbers, e-mail addresses, IDs, links and keys are removed first. The report also gives the app version, the phone model, your plan and which networks are connected."))
            error?.let { SheetText(it) }
            // A short wait inside the sheet (the report being put together or sent).
            if (busy) Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = androidx.compose.foundation.layout.Arrangement.Center) {
                CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
            }
        }
        SheetButton(tr("Send to Mosaik"), enabled = !busy && (what.isNotBlank() || withLogs), onClick = {
            scope.launch {
                busy = true; error = null
                val (i, l) = build()
                runCatching { repo.sendReport(what, l, i.toString()) }
                    .onSuccess { sent = it.ifEmpty { "-" } }
                    .onFailure { error = tr("Could not send: %1\$s", it.shown.orEmpty()) }
                busy = false
            }
        })
        SheetButton(tr("Save as a file"), primary = false, enabled = !busy, onClick = {
            scope.launch {
                busy = true
                val (i, l) = build()
                val f = withContext(Dispatchers.IO) {
                    File(context.filesDir, "core/logs").apply { mkdirs() }
                        .resolve("mosaik-report-${System.currentTimeMillis() / 1000}.txt")
                        .apply { writeText(BugReport.text(what, i, l)) }
                }
                busy = false
                runCatching { shareFile(context, f, "text/plain") }
                sheet.close() // its dismissal closes the report
            }
        })
    }
}

/** Networks people asked about most that Mosaik does not have yet; any other may be typed. */
private val askedFor = listOf("X (Twitter)", "Threads", "Slack", "Teams", "Google Chat", "RCS", "iMessage", "Viber", "LINE", "WeChat", "Reddit", "Bluesky", "Matrix")

/** Where people talk about Mosaik (a Discord server or other), built in with -PcommunityUrl; "" when there is none. */
val communityUrl: String get() = app.omnichat.BuildConfig.COMMUNITY_URL

@Composable
fun SuggestNetworkDialog(repo: Repo, dismiss: () -> Unit) = SuggestDialog(repo, network = true, dismiss = dismiss)

/**
 * An idea for Mosaik: a feature, or a network to add. Everyone can send one, Extra Privacy
 * included: the engine then sends it without the phone's reference. The community link is
 * there for those who'd rather talk about it, or follow what becomes of it.
 */
@OptIn(androidx.compose.foundation.layout.ExperimentalLayoutApi::class)
@Composable
fun SuggestDialog(repo: Repo, network: Boolean = false, dismiss: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var isNetwork by remember { mutableStateOf(network) }
    var text by remember { mutableStateOf("") }
    var note by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var sentAnonymously by remember { mutableStateOf<Boolean?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    val privacy = Premium.state.value.privateAnalytics
    fun openCommunity() { runCatching { context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(communityUrl))) } }
    sentAnonymously?.let { anon ->
        MosaikSheet(title = tr("Thank you!"), onDismiss = dismiss) { sheet ->
            SheetText(if (isNetwork) tr("We count every request: the most asked networks come first.") else tr("Every idea is read. The most asked ones come first."))
            if (anon) SheetText(tr("Sent without anything that ties it to this phone."))
            SheetButton(tr("OK"), onClick = { sheet.close() })
            if (communityUrl.isNotEmpty()) SheetButton(tr("Follow it on Discord"), primary = false, onClick = { sheet.close { openCommunity() } })
        }
        return
    }
    MosaikSheet(title = if (isNetwork) tr("Suggest a network") else tr("Suggest an idea"), onDismiss = { if (!busy) dismiss() }) { sheet ->
        Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
            androidx.compose.foundation.layout.FlowRow(
                Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp),
                horizontalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(6.dp),
            ) {
                androidx.compose.material3.FilterChip(!isNetwork, { isNetwork = false; text = "" }, label = { Text(tr("A feature")) })
                androidx.compose.material3.FilterChip(isNetwork, { isNetwork = true; text = "" }, label = { Text(tr("A network")) })
            }
            if (isNetwork) {
                SheetText(tr("Which network would you like in Mosaik?"))
                androidx.compose.foundation.layout.FlowRow(
                    Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp),
                    horizontalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(6.dp),
                ) {
                    askedFor.forEach { n -> androidx.compose.material3.FilterChip(text == n, { text = if (text == n) "" else n }, label = { Text(n) }) }
                }
                SheetCard { SheetField(text, { text = it.take(60) }, tr("Network")) }
            } else {
                SheetText(tr("What would make Mosaik better for you?"))
                SheetCard { SheetField(text, { text = it.take(300) }, tr("Your idea"), singleLine = false) }
            }
            SheetCard { SheetField(note, { note = it.take(1000) }, tr("Why? (optional)"), singleLine = false) }
            SheetText(if (privacy) tr("With Extra Privacy, it is sent without anything that ties it to this phone.") else tr("Don't write personal details: the text is read by the Mosaik team."))
            if (communityUrl.isNotEmpty()) SheetCard {
                IosSettingsRow(title = tr("Talk about it on Discord"), onClick = ::openCommunity)
            }
            error?.let { SheetText(it) }
        }
        SheetButton(tr("Send"), enabled = !busy && text.isNotBlank(), onClick = {
            scope.launch {
                busy = true; error = null
                runCatching { repo.suggest(if (isNetwork) "network" else "feature", text.trim(), note.trim()) }
                    .onSuccess { sentAnonymously = it }
                    .onFailure { error = tr("Could not send: %1\$s", it.shown.orEmpty()) }
                busy = false
            }
        })
        SheetButton(tr("Cancel"), primary = false, enabled = !busy, onClick = { sheet.close() })
    }
}
