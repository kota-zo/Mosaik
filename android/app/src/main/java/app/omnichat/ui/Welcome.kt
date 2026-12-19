package app.omnichat.ui

import kotlinx.coroutines.launch

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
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
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import app.omnichat.Prefs
import app.omnichat.tr
import java.io.File

/**
 * First launch, on one page: what Mosaik is, an example of the inbox (made-up chats, marked as
 * such), why it can be trusted, then straight to the first connection. The terms, the networks'
 * warning, the usage-counts opt-in and the invitation code stay here; the look (style, theme,
 * accent) waits for Settings → Appearance, once a network is connected.
 *
 * Snapchat's choices (Snaps in All, their notifications) come after its login, to those who
 * connect it: [SnapChoices].
 */
@Composable
fun WelcomeScreen(done: (connect: Boolean) -> Unit) {
    val skin = LocalSkin.current
    val context = LocalContext.current
    var document by remember { mutableStateOf<Pair<String, String>?>(null) }
    // "I have an invitation code" (when the invitation link's button didn't open the app).
    var showCode by remember { mutableStateOf(false) }
    var inviteCode by remember { mutableStateOf(app.omnichat.Referral.pendingCode(context)?.first.orEmpty()) }
    var inviteMsg by remember { mutableStateOf<String?>(null) }
    var checking by remember { mutableStateOf(false) }
    val scroll = rememberScrollState()
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    // Keep an explicit previous choice when replaying setup.
    var stats by remember { mutableStateOf(app.omnichat.Analytics.isEnabled(context)) }

    document?.let { (title, asset) ->
        androidx.activity.compose.BackHandler { document = null }
        LicenseText(title, asset, back = { document = null })
        return
    }

    BoxWithConstraints(
        Modifier.fillMaxSize().background(skin.background).statusBarsPadding().navigationBarsPadding().imePadding(),
        contentAlignment = Alignment.TopCenter,
    ) {
        // Keep the terms beside the actions. With little room, let everything scroll together.
        val pinned = maxWidth >= 320.dp && maxHeight >= 520.dp && LocalDensity.current.fontScale <= 1.3f
        Column(
            Modifier.widthIn(max = 560.dp).fillMaxSize()
                .then(if (pinned) Modifier else Modifier.verticalScroll(scroll)),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Column(
                Modifier.fillMaxWidth()
                    .then(if (pinned) Modifier.weight(1f).verticalScroll(scroll) else Modifier)
                    .padding(horizontal = 20.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Spacer(Modifier.height(12.dp))
                NetworkIcon("", 54.dp)
                Spacer(Modifier.height(10.dp))
                Text(
                    tr("Welcome to Mosaik"),
                    style = MaterialTheme.typography.headlineMedium,
                    fontWeight = FontWeight.Bold,
                    textAlign = TextAlign.Center,
                    color = skin.text,
                )
                Text(
                    tr("Read and reply to your chats from one inbox."),
                    style = MaterialTheme.typography.bodyLarge,
                    color = skin.textDim,
                    textAlign = TextAlign.Center,
                    modifier = Modifier.padding(top = 6.dp),
                )

                Spacer(Modifier.height(16.dp))
                ExampleInbox()
                Spacer(Modifier.height(12.dp))
                DirectConnection()
                Text(
                    tr("Mosaik is an unofficial app. Some networks may restrict accounts that use it."),
                    style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center,
                    modifier = Modifier.padding(top = 6.dp),
                )

                val changeStats: (Boolean) -> Unit = { stats = it; app.omnichat.Analytics.setEnabled(context, it) }
                Row(
                    Modifier.fillMaxWidth().toggleable(value = stats, role = Role.Switch, onValueChange = changeStats)
                        .padding(vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f).padding(end = 12.dp)) {
                        Text(tr("Anonymous usage counts"), style = MaterialTheme.typography.bodyMedium, color = skin.text)
                        Text(tr("Totals only, with nothing that identifies you or this phone."), style = MaterialTheme.typography.bodySmall, color = skin.textDim)
                    }
                    IosSwitch(checked = stats, onCheckedChange = changeStats, modifier = Modifier.clearAndSetSemantics { })
                }
                if (!showCode) {
                    TextButton(onClick = { showCode = true }) { Text(tr("I have an invitation code"), color = skin.accent) }
                } else {
                    Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 6.dp)) {
                        androidx.compose.material3.OutlinedTextField(
                            inviteCode, { inviteCode = it.filter(Char::isLetterOrDigit).take(16); inviteMsg = null },
                            enabled = !checking, singleLine = true,
                            placeholder = { Text(tr("Invitation code")) }, modifier = Modifier.weight(1f),
                        )
                        TextButton(enabled = !checking && inviteCode.length >= 4, onClick = {
                            val code = inviteCode
                            checking = true
                            inviteMsg = tr("Checking…")
                            scope.launch {
                                // Kept until the server has it: Mosaik may still be starting, or offline.
                                app.omnichat.Referral.setPendingCode(context, code, "")
                                inviteMsg = when (val r = app.omnichat.Referral.enter(context, code)) {
                                    app.omnichat.Referral.Outcome.Done -> {
                                        app.omnichat.Referral.setPendingCode(context, null, null)
                                        tr("Code accepted: your extra days of Premium come after 3 different days of use.")
                                    }
                                    is app.omnichat.Referral.Outcome.OpenPage -> {
                                        app.omnichat.Referral.setPendingCode(context, null, null)
                                        openUrl(context, r.url)
                                        tr("Confirm on the invitation page, then come back.")
                                    }
                                    is app.omnichat.Referral.Outcome.Failed -> {
                                        if (r.final) app.omnichat.Referral.setPendingCode(context, null, null)
                                        if (r.final) r.message else tr("Saved: it will be sent when Mosaik is online.")
                                    }
                                }
                                checking = false
                            }
                        }) { Text(tr("Use")) }
                    }
                    inviteMsg?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 4.dp)) }
                }
                Spacer(Modifier.height(12.dp))
            }
            WelcomeActions(done) { document = it }
        }
    }
}

@Composable
private fun WelcomeActions(done: (Boolean) -> Unit, open: (Pair<String, String>) -> Unit) {
    val skin = LocalSkin.current
    Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 8.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        if (!app.omnichat.GoSide.PRESENT) {
            Text(
                tr("By continuing, you accept the terms of use and the privacy policy."),
                style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center,
                modifier = Modifier.padding(top = 10.dp),
            )
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = { open("Terms of use" to "TERMS.txt") }, modifier = Modifier.weight(1f)) {
                    Text(tr("Terms of use"), color = skin.accent, textAlign = TextAlign.Center, style = MaterialTheme.typography.labelMedium)
                }
                TextButton(onClick = { open("Privacy policy" to "PRIVACY.txt") }, modifier = Modifier.weight(1f)) {
                    Text(tr("Privacy policy"), color = skin.accent, textAlign = TextAlign.Center, style = MaterialTheme.typography.labelMedium)
                }
            }
        }
        IosPrimaryButton(text = tr("Connect a network"), onClick = { done(true) })
        TextButton(onClick = { done(false) }) {
            Text(tr("Look around first"), color = skin.accent, fontWeight = FontWeight.Medium)
        }
    }
}

/** One made-up chat of [ExampleInbox]. */
private class ExampleChat(val name: String, val preview: String, val time: String, val network: String, val unread: Int, val color: Color)

/**
 * What the inbox looks like, with made-up chats: marked "Example", in plain colours, and read
 * out to screen readers as an example only (never as real conversations).
 */
@Composable
private fun ExampleInbox() {
    val skin = LocalSkin.current
    // The card is an illustration. TalkBack announces the explanation once.
    val label = tr("Example")
    val chats = listOf(
        ExampleChat("Camille", tr("See you at 8 tonight?"), "09:41", "whatsapp", 2, AppleColors.iosBlue(skin.dark)),
        ExampleChat("Sam", tr("Sent you a photo"), "09:12", "instagram", 1, AppleColors.iosOrange(skin.dark)),
        ExampleChat("Alex", tr("Thanks, talk tomorrow!"), "08:30", "telegram", 0, AppleColors.iosPurple(skin.dark)),
    )
    val shape = RoundedCornerShape(18.dp)
    Column(
        Modifier.fillMaxWidth()
            .clip(shape)
            .background(AppleColors.card(skin.dark))
            .border(0.75.dp, AppleColors.separator(skin.dark), shape)
            .clearAndSetSemantics { contentDescription = tr("These conversations are examples. Yours appear here once a network is connected.") },
    ) {
        Row(Modifier.fillMaxWidth().padding(start = 14.dp, end = 14.dp, top = 10.dp, bottom = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(tr("Messages"), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.weight(1f))
            Text(
                label,
                style = MaterialTheme.typography.labelSmall,
                fontWeight = FontWeight.SemiBold,
                color = skin.accent,
                modifier = Modifier.clip(CircleShape).background(skin.accent.copy(alpha = 0.14f)).padding(horizontal = 8.dp, vertical = 3.dp),
            )
        }
        chats.forEachIndexed { idx, c ->
            Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(44.dp)) {
                    Box(
                        Modifier.size(42.dp).clip(CircleShape).background(c.color.copy(alpha = 0.18f)),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(c.name.take(1), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = c.color)
                    }
                    Box(
                        Modifier.align(Alignment.BottomEnd).size(20.dp).clip(CircleShape).background(AppleColors.card(skin.dark)),
                        contentAlignment = Alignment.Center,
                    ) {
                        NetworkIcon(c.network, 16.dp)
                    }
                }
                Spacer(Modifier.width(12.dp))
                Column(Modifier.weight(1f)) {
                    Text(c.name, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold, color = skin.text, maxLines = 1)
                    Text(c.preview, style = MaterialTheme.typography.bodyMedium, color = skin.textDim, maxLines = 1)
                }
                Spacer(Modifier.width(8.dp))
                Column(horizontalAlignment = Alignment.End) {
                    Text(c.time, style = MaterialTheme.typography.labelSmall, color = if (c.unread > 0) skin.accent else skin.textDim)
                    if (c.unread > 0) Box(
                        Modifier.padding(top = 4.dp).size(20.dp).clip(CircleShape).background(skin.accent),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(c.unread.toString(), style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold, color = skin.onAccent)
                    }
                }
            }
            if (idx < chats.lastIndex) IosInsetDivider(startIndent = 70.dp)
        }
        Spacer(Modifier.height(6.dp))
    }
}

@Composable
private fun DirectConnection() {
    val skin = LocalSkin.current
    Row(Modifier.fillMaxWidth().padding(vertical = 9.dp), verticalAlignment = Alignment.Top) {
        IosIconSquircle(Icons.Default.Lock, skin.accent, size = 36.dp)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(tr("Direct connection"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = skin.text)
            Text(tr("Your phone connects to each network. Chats don’t pass through Mosaik servers."), style = MaterialTheme.typography.bodyMedium, color = skin.textDim)
        }
    }
}

/** Shown while Omnichat is locked; the system prompt opens by itself when the app comes in front. */
@Composable
fun LockScreen(unlock: () -> Unit) {
    val skin = LocalSkin.current
    Box(Modifier.fillMaxSize().background(skin.background).statusBarsPadding().navigationBarsPadding(), contentAlignment = Alignment.Center) {
        Column(horizontalAlignment = Alignment.CenterHorizontally) {
            NetworkIcon("", 76.dp)
            Text(tr("Mosaik is locked"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, modifier = Modifier.padding(top = 18.dp))
            Text(
                tr("Use your fingerprint, face or screen lock to open it."), style = MaterialTheme.typography.bodyMedium,
                color = skin.textDim, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 6.dp, start = 32.dp, end = 32.dp),
            )
        }
        IosPrimaryButton(
            text = tr("Unlock"),
            onClick = unlock,
            modifier = Modifier.align(Alignment.BottomCenter).padding(horizontal = 24.dp, vertical = 40.dp),
        )
    }
}

/** After a crash: offer to share the report (the user picks where), or forget it. */
@Composable
fun CrashDialog(report: File, share: () -> Unit, dismiss: () -> Unit) {
    MosaikSheet(title = tr("Mosaik stopped last time"), onDismiss = dismiss) { sheet ->
        SheetText(
            tr("A report of the error was saved on this phone. Sharing it helps fix the problem. " +
                "It holds the error, the app version and the phone model. You choose where it goes."),
        )
        SheetButton(tr("Share report"), onClick = share)
        SheetButton(tr("Not now"), primary = false, onClick = { sheet.close() })
    }
}

/**
 * Snapchat's choices, offered once, right after Snapchat is connected (not in the first-launch
 * pages: they mean nothing to someone without Snapchat). The same switches stay in Settings.
 */
@Composable
fun SnapChoices(done: () -> Unit) {
    val skin = LocalSkin.current
    val context = LocalContext.current
    fun finish() {
        Prefs.setSnapChoicesAsked(context)
        done()
    }
    androidx.activity.compose.BackHandler { finish() }

    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark)).statusBarsPadding().navigationBarsPadding()) {
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Spacer(Modifier.height(28.dp))
            NetworkIcon("snapchat", 64.dp)
            Spacer(Modifier.height(14.dp))
            Text(tr("Snapchat is connected"), style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold, color = skin.text, textAlign = TextAlign.Center)
            Text(
                tr("Choose how Snaps show up in Mosaik. You can change it later in Settings."),
                style = MaterialTheme.typography.bodyMedium, color = skin.textDim, textAlign = TextAlign.Center,
                modifier = Modifier.padding(top = 6.dp, bottom = 20.dp),
            )
            IosGroupedCard {
                app.omnichat.ui.settings.SnapsInAllSwitch()
                IosInsetDivider(startIndent = 56.dp)
                app.omnichat.ui.settings.SnapNotificationsSwitch()
                IosInsetDivider(startIndent = 56.dp)
                app.omnichat.ui.settings.DiscreetSnapNotificationsSwitch()
            }
        }
        Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 14.dp)) {
            IosPrimaryButton(text = tr("Done"), onClick = { finish() })
        }
    }
}
