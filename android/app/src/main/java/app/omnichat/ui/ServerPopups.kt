package app.omnichat.ui

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.Analytics
import app.omnichat.BuildConfig
import app.omnichat.I18n
import app.omnichat.Premium
import app.omnichat.Prefs
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject

/**
 * Popups chosen on the licence server (tools/popups.mjs), so they change without a new version:
 * a message with a share button ("Mosaik is better with friends"), or a free Premium trial
 * started with one tap. The server only sends what fits this phone (version, plan, days since
 * install, trial not had yet); each one shows once here (or again after its repeat_days), one at
 * most per opening of the app, over the inbox and never over another sheet.
 */
object ServerPopups {
    data class Popup(
        val id: String, val emoji: String, val image: String, val title: String, val text: String,
        val button: String, val later: String, val action: String, val url: String, val shareText: String,
        val days: Int, val repeatDays: Int,
    )

    private const val CHECK_EVERY_MS = 6 * 3600_000L

    private fun prefs(context: Context) = context.getSharedPreferences("server_popups", Context.MODE_PRIVATE)

    private fun due(context: Context, p: Popup): Boolean {
        val last = prefs(context).getLong("shown.${p.id}", 0)
        return last == 0L || (p.repeatDays > 0 && System.currentTimeMillis() - last > p.repeatDays * 86_400_000L)
    }

    fun markShown(context: Context, id: String) = prefs(context).edit().putLong("shown.$id", System.currentTimeMillis()).apply()

    /** The next popup to show, or null (also when the server was asked less than 6 h ago). */
    suspend fun next(context: Context, repo: Repo): Popup? {
        val p = prefs(context)
        val now = System.currentTimeMillis()
        if (now - p.getLong("checked", 0) < CHECK_EVERY_MS) return null
        val state = Premium.state.value
        val tier = if (!state.active) "free" else state.tier.ifEmpty { "premium" }
        val request = JSONObject()
            .put("lang", I18n.chosen(context).ifEmpty { java.util.Locale.getDefault().language })
            .put("version", BuildConfig.VERSION_CODE)
            .put("tier", if (state.dev) "premium" else tier)
            .put("days", ((now - Prefs.firstSeen(context)) / 86_400_000L).toInt())
            .put("device", repo.trialDevice(context))
        val list = runCatching { JSONObject(repo.serverPopups(request.toString())).optJSONArray("popups") }.getOrNull() ?: return null
        // Counted as asked only once the server has answered (offline, it's asked again next time).
        p.edit().putLong("checked", now).apply()
        for (i in 0 until list.length()) {
            val o = list.optJSONObject(i) ?: continue
            // Only https pictures and links (never intent:, file:, tel: or plain http).
            val popup = Popup(
                o.optString("id"), o.optString("emoji"), o.optString("image").takeIf(::isHttps).orEmpty(), o.optString("title"), o.optString("text"),
                o.optString("button"), o.optString("later"), o.optString("action"), o.optString("url").takeIf(::isHttps).orEmpty(), o.optString("share_text"),
                o.optInt("days"), o.optInt("repeat_days"),
            )
            if (popup.action == "url" && popup.url.isEmpty()) continue
            if (popup.id.isNotEmpty() && popup.title.isNotEmpty() && due(context, popup)) return popup
        }
        return null
    }

    /** An https address with a host and no user part. */
    internal fun isHttps(url: String): Boolean {
        val u = runCatching { android.net.Uri.parse(url) }.getOrNull() ?: return false
        return u.scheme.equals("https", ignoreCase = true) && !u.host.isNullOrEmpty() && u.userInfo.isNullOrEmpty()
    }
}

/** Shows the server's popup, if any, a few seconds after the inbox opens. */
@Composable
fun ServerPopupHost(repo: Repo, onInbox: Boolean, openPlans: () -> Unit, openInvite: () -> Unit) {
    val context = LocalContext.current
    var popup by remember { mutableStateOf<ServerPopups.Popup?>(null) }
    val upsell by Upsell.asked.collectAsState()
    LaunchedEffect(onInbox) {
        if (!onInbox || popup != null) return@LaunchedEffect
        delay(5000) // not over the inbox as it opens
        if (Upsell.asked.value != null) return@LaunchedEffect
        // One popup per launch: after an update, the What's new sheet has this launch.
        if (WhatsNew.shownThisLaunch || WhatsNew.open.value) return@LaunchedEffect
        val p = ServerPopups.next(context, repo) ?: return@LaunchedEffect
        ServerPopups.markShown(context, p.id)
        Analytics.track("popup_shown", p.id)
        popup = p
    }
    val p = popup ?: return
    if (upsell != null) return
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var done by remember { mutableStateOf(false) }
    val close = { popup = null }
    Dialog(onDismissRequest = { if (!busy) close() }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.widthIn(max = 520.dp).padding(horizontal = 28.dp).fillMaxWidth().clip(RoundedCornerShape(26.dp)).background(MaterialTheme.colorScheme.surface),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Box(
                Modifier.fillMaxWidth().height(if (p.image.isNotEmpty()) 170.dp else 120.dp)
                    .background(Brush.linearGradient(listOf(Color(0xFF6D5BFF), Color(0xFFB04DFF), Color(0xFFFF5A8A)))),
                contentAlignment = Alignment.Center,
            ) {
                if (p.image.isNotEmpty()) {
                    MediaImage(repo, p.image, 900, Modifier.fillMaxWidth().height(170.dp), ContentScale.Crop)
                } else {
                    Text(p.emoji.ifEmpty { "✨" }, fontSize = 56.sp)
                }
            }
            Column(Modifier.padding(22.dp), horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(10.dp)) {
                val title = if (done && p.action == "trial") tr("Premium is on for %1\$s days 🎉", p.days.coerceAtLeast(1)) else p.title
                Text(title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, textAlign = TextAlign.Center)
                if (!done && p.text.isNotEmpty()) Text(p.text, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (done) Text(tr("Enjoy every Premium feature. Nothing to cancel: it simply ends."), style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.Center, color = MaterialTheme.colorScheme.onSurfaceVariant)
                error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall, textAlign = TextAlign.Center) }
                Button(
                    onClick = {
                        if (done) { close(); return@Button }
                        Analytics.track("popup_clicked", p.id)
                        when (p.action) {
                            "trial" -> {
                                busy = true
                                error = null
                                scope.launch {
                                    runCatching { repo.premiumTrial(context, "popup:${p.id}") }
                                        .onSuccess { done = true }
                                        .onFailure { error = it.shown }
                                    busy = false
                                }
                            }
                            "share" -> {
                                val send = android.content.Intent(android.content.Intent.ACTION_SEND).setType("text/plain")
                                    .putExtra(android.content.Intent.EXTRA_TEXT, p.shareText)
                                runCatching { context.startActivity(android.content.Intent.createChooser(send, null).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)) }
                                close()
                            }
                            "url" -> {
                                if (ServerPopups.isHttps(p.url)) runCatching {
                                    context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(p.url)).addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK))
                                }
                                close()
                            }
                            "premium" -> { close(); openPlans() }
                            "invite" -> { close(); openInvite() }
                            else -> close()
                        }
                    },
                    enabled = !busy,
                    modifier = Modifier.fillMaxWidth().height(50.dp),
                    shape = RoundedCornerShape(14.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = Color(0xFF7B5CFF), contentColor = Color.White),
                ) {
                    if (busy) CircularProgressIndicator(Modifier.size(20.dp), color = Color.White, strokeWidth = 2.dp)
                    else Text(if (done) tr("Great!") else p.button.ifEmpty { tr("OK") }, fontWeight = FontWeight.SemiBold)
                }
                if (!done && p.action != "close") TextButton(onClick = close, enabled = !busy) { Text(p.later.ifEmpty { tr("Later") }) }
            }
        }
    }
}
