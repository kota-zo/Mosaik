package app.omnichat.ui

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Login
import androidx.compose.material.icons.filled.AutoAwesome
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.CardGiftcard
import androidx.compose.material.icons.filled.Group
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.Security
import androidx.compose.material.icons.filled.Tune
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material.icons.filled.Wifi
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import app.omnichat.BuildConfig
import app.omnichat.tr
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch

/**
 * "What's new": a few lines per version, shown once after an update (not after a new install),
 * and from About. To add a release: put a [Release] first in [releases], with its versionCode,
 * and its texts in English through tr() (translated in the five I18n tables).
 */
object WhatsNew {
    data class Item(val icon: ImageVector, val color: Color, val text: String)
    data class Release(val code: Int, val name: String, val items: List<Item>)

    /** Newest first. Texts are the English originals, translated when shown. */
    val releases: List<Release> = listOf(
        Release(
            21, "1.0.0 beta 6",
            listOf(
                Item(Icons.AutoMirrored.Filled.Login, Color(0xFFE1306C), "Instagram now signs in as its own app, inside Mosaik. Reconnect an account still on the website to get it all."),
                Item(Icons.Default.Videocam, Color(0xFF34C759), "Instagram calls can be answered and placed from Mosaik."),
                Item(Icons.Default.Wifi, Color(0xFFFFB300), "Snapchat: every chat is listed, and messages and Snaps arrive in real time."),
                Item(Icons.Default.Image, Color(0xFF25D366), "Choose what downloads by itself on mobile data, Wi-Fi and roaming."),
                Item(Icons.Default.AutoAwesome, Color(0xFF8767FF), "A new look: the Iris icon, five other free icons and softer chat bubbles."),
            ),
        ),
        Release(
            20, "1.0.0 beta 5",
            listOf(
                Item(Icons.AutoMirrored.Filled.Login, Color(0xFF25D366), "WhatsApp: pick your country next to the number, as in WhatsApp."),
                Item(Icons.Default.Tune, Color(0xFF25D366), "WhatsApp: clear steps show where to type the code on your phone."),
                Item(Icons.Default.Wifi, Color(0xFF34C759), "WhatsApp: on a slow connection the code is asked for again instead of failing."),
                Item(Icons.Default.Security, Color(0xFFE1306C), "Instagram: fewer problems with its security check (captcha)."),
                Item(Icons.Default.AutoAwesome, Color(0xFFFF8A00), "A login that fails can be reported in one tap."),
            ),
        ),
        Release(
            19, "1.0.0 beta 4.1",
            listOf(
                Item(Icons.AutoMirrored.Filled.Login, Color(0xFFE1306C), "Instagram stays connected after you close the app."),
                Item(Icons.Default.Group, Color(0xFF0084FF), "Messenger: older messages and group history load as you scroll up."),
                Item(Icons.Default.Tune, Color(0xFF5865F2), "Discord: your servers in your own order, as in Discord."),
                Item(Icons.Default.Image, Color(0xFF34C759), "Choose when photos download: always, on Wi-Fi only, or never."),
                Item(Icons.Default.Security, Color(0xFFFF8A00), "Problem reports are sent again, even long ones."),
            ),
        ),
        Release(
            18, "1.0.0 beta 4",
            listOf(
                Item(Icons.Default.Group, Color(0xFF3A7BFF), "Several accounts on every network: personal and work side by side."),
                Item(Icons.AutoMirrored.Filled.Login, Color(0xFFE1306C), "Instagram sign-in fixed, and safer, simpler login screens."),
                Item(Icons.Default.Tune, Color(0xFF6D5BFF), "Settings for each chat: notifications, keeping messages and more."),
                Item(Icons.Default.Videocam, Color(0xFF19C37D), "Video calls: a camera bubble you can throw to any corner. Tap it to swap views."),
                Item(Icons.Default.Call, Color(0xFF0B8F6A), "Calls show who is calling, and hanging up ends the call for both."),
                Item(Icons.Default.Image, Color(0xFF3A76F0), "Signal: photos, videos, files and voice notes, and a short code to link it."),
                Item(Icons.Default.Wifi, Color(0xFF00C2FF), "Back online at once when your phone switches between Wi-Fi and mobile data."),
                Item(Icons.Default.Security, Color(0xFFFF8A00), "Many security fixes in the app and on our servers."),
                Item(Icons.Default.CardGiftcard, Color(0xFFB04DFF), "Free Premium to start, and more by inviting friends."),
            ),
        ),
    )

    /** Opened by hand (About, Settings search): every release, newest first. */
    val open = MutableStateFlow(false)

    /** True once the sheet came up by itself in this launch: other popups then wait for the next launch. */
    @Volatile var shownThisLaunch = false

    fun show() { open.value = true }

    private fun prefs(context: Context) = context.getSharedPreferences("whats_new", Context.MODE_PRIVATE)

    /**
     * The releases to show once now: those newer than the last version seen, up to this one.
     * A new install (first seen less than an hour ago, nothing recorded) has nothing to catch
     * up on: it is marked as seen.
     */
    fun due(context: Context): List<Release> {
        val p = prefs(context)
        val current = BuildConfig.VERSION_CODE
        val seen = p.getInt("seen", -1)
        if (seen == -1 && System.currentTimeMillis() - app.omnichat.Prefs.firstSeen(context) < 3_600_000L) {
            markSeen(context)
            return emptyList()
        }
        return releases.filter { it.code in (seen + 1)..current }
    }

    fun markSeen(context: Context) = prefs(context).edit().putInt("seen", BuildConfig.VERSION_CODE).apply()
}

/** Over every screen: the sheet once after an update (on the inbox, a moment after it opens), or asked from About. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WhatsNewHost(ready: Boolean) {
    val context = LocalContext.current
    val asked by WhatsNew.open.collectAsState()
    var auto by remember { mutableStateOf<List<WhatsNew.Release>>(emptyList()) }
    LaunchedEffect(ready) {
        if (!ready) return@LaunchedEffect
        val due = WhatsNew.due(context)
        if (due.isEmpty()) return@LaunchedEffect
        WhatsNew.shownThisLaunch = true
        delay(1200) // not over the inbox as it opens
        WhatsNew.markSeen(context)
        auto = due
    }
    val shown = if (asked) WhatsNew.releases else auto
    if (shown.isEmpty()) return
    val sheet = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val scope = rememberCoroutineScope()
    fun close() {
        scope.launch {
            runCatching { sheet.hide() }
            WhatsNew.open.value = false
            auto = emptyList()
        }
    }
    ModalBottomSheet(onDismissRequest = { WhatsNew.open.value = false; auto = emptyList() }, sheetState = sheet) {
        Column(
            Modifier.fillMaxWidth().padding(horizontal = 24.dp).padding(bottom = 16.dp).navigationBarsPadding(),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Box(
                Modifier.size(56.dp).clip(RoundedCornerShape(18.dp)).background(Brush.linearGradient(PremiumGradient)),
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.Default.AutoAwesome, contentDescription = null, tint = Color.White, modifier = Modifier.size(30.dp)) }
            Text(tr("What's new"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, modifier = Modifier.padding(top = 12.dp))
            Text(
                tr("Mosaik keeps getting better. Here is what changed."),
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center, modifier = Modifier.padding(top = 4.dp),
            )
            Column(Modifier.padding(top = 8.dp).weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                shown.forEach { r ->
                    Text(
                        tr("Version %1\$s", r.name), style = MaterialTheme.typography.labelLarge,
                        color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 12.dp, bottom = 4.dp),
                    )
                    r.items.forEach { item ->
                        Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                            Box(
                                Modifier.size(34.dp).clip(CircleShape).background(item.color.copy(alpha = 0.16f)),
                                contentAlignment = Alignment.Center,
                            ) { Icon(item.icon, contentDescription = null, tint = item.color, modifier = Modifier.size(19.dp)) }
                            Text(tr(item.text), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(start = 12.dp))
                        }
                    }
                }
            }
            Spacer(Modifier.height(16.dp))
            Button(
                onClick = { close() },
                modifier = Modifier.fillMaxWidth().height(50.dp),
                colors = ButtonDefaults.buttonColors(containerColor = PremiumGradient[1]),
            ) { Text(tr("Great!"), color = Color.White, fontWeight = FontWeight.SemiBold) }
        }
    }
}

/**
 * A release's notes from GitHub (Markdown) as the update dialog shows them: headings in bold,
 * list items as bullets, links and emphasis as plain words; checksums and empty lines left out.
 */
@Composable
fun ReleaseNotes(notes: String, maxLines: Int = 40) {
    val lines = notes.lineSequence()
        .map { it.trim() }
        .filter { it.isNotEmpty() && !Regex("\\b[0-9a-fA-F]{64}\\b").containsMatchIn(it) && !it.startsWith("```") && it != "---" }
        .take(maxLines)
        .toList()
    fun plain(s: String) = s
        .replace(Regex("!?\\[([^\\]]*)]\\([^)]*\\)"), "$1")
        .replace("**", "").replace("__", "").replace("`", "")
    Column {
        lines.forEach { line ->
            when {
                line.startsWith("#") -> Text(
                    plain(line.trimStart('#').trim()), fontWeight = FontWeight.SemiBold,
                    style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(top = 8.dp, bottom = 2.dp),
                )
                line.startsWith("- ") || line.startsWith("* ") || line.startsWith("+ ") -> Row(Modifier.padding(vertical = 2.dp)) {
                    Text("•", color = PremiumGradient[1], fontWeight = FontWeight.Bold, modifier = Modifier.padding(end = 8.dp))
                    Text(plain(line.drop(2).trim()), style = MaterialTheme.typography.bodySmall)
                }
                else -> Text(plain(line), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(vertical = 2.dp))
            }
        }
    }
}
