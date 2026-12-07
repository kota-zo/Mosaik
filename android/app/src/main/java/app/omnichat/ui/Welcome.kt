package app.omnichat.ui

import kotlinx.coroutines.launch

import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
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
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Fingerprint
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.Palette
import androidx.compose.material.icons.filled.VisibilityOff
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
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
import app.omnichat.Prefs
import app.omnichat.tr
import java.io.File

/**
 * First-launch Apple Setup Assistant:
 * Step 0: Welcome & privacy architecture
 * Step 1: Visual choices (Unified Mosaik Liquid Glass style vs native skins, Theme, Accent colour)
 *
 * Snapchat's choices (Snaps in All, their notifications) come after its login, to those who
 * connect it: [SnapChoices].
 */
@Composable
fun WelcomeScreen(done: (connect: Boolean) -> Unit) {
    val skin = LocalSkin.current
    val context = LocalContext.current
    val uiVer by Prefs.uiVersion.collectAsState()
    var step by remember { mutableIntStateOf(0) }
    var document by remember { mutableStateOf<Pair<String, String>?>(null) }
    // "I have an invitation code" (when the invitation link's button didn't open the app).
    var showCode by remember { mutableStateOf(false) }
    var inviteCode by remember { mutableStateOf(app.omnichat.Referral.pendingCode(context)?.first.orEmpty()) }
    var inviteMsg by remember { mutableStateOf<String?>(null) }
    val scope = androidx.compose.runtime.rememberCoroutineScope()

    document?.let { (title, asset) ->
        androidx.activity.compose.BackHandler { document = null }
        LicenseText(title, asset, back = { document = null })
        return
    }
    androidx.activity.compose.BackHandler(enabled = step > 0) { step -= 1 }

    val applyEverywhere = remember(uiVer) { Prefs.applyMosaikEverywhere(context) }
    val last = 1
    val bg = skin.background

    Column(
        Modifier.fillMaxSize().background(bg).statusBarsPadding().navigationBarsPadding(),
    ) {
        // Top stepper bar: a fixed height, so "Back" appearing doesn't move the page under it.
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 8.dp).height(40.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween,
        ) {
            if (step > 0) {
                Row(
                    Modifier.clip(RoundedCornerShape(10.dp)).clickable { step -= 1 }.padding(horizontal = 6.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back"), tint = skin.accent, modifier = Modifier.size(20.dp))
                    Spacer(Modifier.width(2.dp))
                    Text(tr("Back"), color = skin.accent, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium)
                }
            } else {
                Spacer(Modifier.width(64.dp))
            }

            Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                repeat(last + 1) { idx ->
                    Box(
                        Modifier
                            .height(6.dp)
                            .width(if (idx == step) 22.dp else 6.dp)
                            .clip(CircleShape)
                            .background(if (idx == step) skin.accent else skin.textDim.copy(alpha = 0.35f))
                            .clickable { step = idx },
                    )
                }
            }

            Text(
                tr("Skip"),
                color = skin.textDim,
                style = MaterialTheme.typography.bodyMedium,
                fontWeight = FontWeight.Medium,
                modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable { done(false) }.padding(horizontal = 8.dp, vertical = 6.dp),
            )
        }

        // Animated step content
        AnimatedContent(
            targetState = step,
            // A page turn: the next page comes in whole from the side while this one moves away and
            // fades (the old nudge of a sixth of the width read as a flicker, not as a new page).
            transitionSpec = {
                val dir = if (targetState >= initialState) 1 else -1
                (slideInHorizontally(tween(340, easing = FastOutSlowInEasing)) { dir * it } + fadeIn(tween(240, delayMillis = 60)))
                    .togetherWith(slideOutHorizontally(tween(340, easing = FastOutSlowInEasing)) { -dir * it / 3 } + fadeOut(tween(200)))
            },
            modifier = Modifier.weight(1f).fillMaxWidth(),
            label = "onboardingStep",
        ) { currentStep ->
            when (currentStep) {
                0 -> Column(
                    Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 24.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Spacer(Modifier.height(18.dp))
                    NetworkIcon("", 78.dp)
                    Spacer(Modifier.height(18.dp))
                    Text(
                        tr("Welcome to Mosaik"),
                        style = MaterialTheme.typography.headlineMedium,
                        fontWeight = FontWeight.Bold,
                        textAlign = TextAlign.Center,
                        color = skin.text,
                    )
                    Text(
                        tr("All your messages, unified with elegance and privacy."),
                        style = MaterialTheme.typography.bodyLarge,
                        color = skin.textDim,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.padding(top = 6.dp),
                    )
                    Row(
                        Modifier.padding(vertical = 20.dp)
                            .clip(RoundedCornerShape(18.dp))
                            .background(AppleColors.card(skin.dark))
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        (listOf("whatsapp", "instagram", "messenger", "telegram", "discord") + (if (app.omnichat.BuildConfig.SNAPCHAT) listOf("snapchat") else emptyList()) + "tiktok")
                            .forEach { NetworkIcon(it, 34.dp) }
                    }
                    WelcomePoint(Icons.Default.Lock, skin.accent, tr("100% on your phone"), tr("Direct connection to every network, no middleman server."))
                    WelcomePoint(Icons.Default.Palette, AppleColors.iosPurple(skin.dark), tr("Your style, everywhere"), tr("Pick our unified Apple-inspired UI or each network's native look."))
                    WelcomePoint(Icons.Default.VisibilityOff, AppleColors.iosOrange(skin.dark), tr("Advanced privacy"), tr("Ghost mode and discreet notifications under your control."))
                    Spacer(Modifier.height(10.dp))
                    Text(
                        tr("Mosaik is not made by Meta, WhatsApp, Instagram, Telegram, Discord or Snap. Networks don't support unofficial apps; " +
                            "in rare cases they may limit an account that uses one."),
                        style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center,
                        modifier = Modifier.padding(top = 8.dp),
                    )
                    if (!app.omnichat.GoSide.PRESENT) {
                        Text(
                            tr("By continuing, you accept the terms of use and the privacy policy."),
                            style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center,
                            modifier = Modifier.padding(top = 10.dp),
                        )
                        Row(horizontalArrangement = Arrangement.Center) {
                            TextButton(onClick = { document = "Terms of use" to "TERMS.txt" }) { Text(tr("Terms of use"), color = skin.accent) }
                            TextButton(onClick = { document = "Privacy policy" to "PRIVACY.txt" }) { Text(tr("Privacy policy"), color = skin.accent) }
                        }
                    }
                    // The anonymous counts are on by default: said here, with their switch, before
                    // anything is sent (the first batch leaves 20 s after the start at the earliest).
                    var stats by remember { mutableStateOf(app.omnichat.Analytics.isEnabled(context)) }
                    Row(Modifier.fillMaxWidth().padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f).padding(end = 12.dp)) {
                            Text(tr("Anonymous usage counts"), style = MaterialTheme.typography.bodyMedium, color = skin.text)
                            Text(tr("Totals only, with nothing that identifies you or this phone."), style = MaterialTheme.typography.bodySmall, color = skin.textDim)
                        }
                        IosSwitch(checked = stats, onCheckedChange = { stats = it; app.omnichat.Analytics.setEnabled(context, it) })
                    }
                    if (!showCode) {
                        TextButton(onClick = { showCode = true }) { Text(tr("I have an invitation code"), color = skin.accent) }
                    } else {
                        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 6.dp)) {
                            androidx.compose.material3.OutlinedTextField(
                                inviteCode, { inviteCode = it.take(16) }, singleLine = true,
                                placeholder = { Text(tr("Invitation code")) }, modifier = Modifier.weight(1f),
                            )
                            TextButton(enabled = inviteCode.length >= 4, onClick = {
                                val code = inviteCode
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
                                }
                            }) { Text(tr("Use"), color = skin.accent) }
                        }
                        inviteMsg?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 4.dp)) }
                    }
                    Spacer(Modifier.height(12.dp))
                }

                1 -> Column(
                    Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Spacer(Modifier.height(8.dp))
                    Text(
                        tr("Appearance"),
                        style = MaterialTheme.typography.headlineMedium,
                        fontWeight = FontWeight.Bold,
                        color = skin.text,
                    )
                    Text(
                        tr("Choose how your chats look across Mosaik."),
                        style = MaterialTheme.typography.bodyMedium,
                        color = skin.textDim,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.padding(top = 4.dp, bottom = 20.dp),
                    )
                    // Iconic Apple side-by-side miniature style preview cards
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        StyleChoiceCard(
                            title = tr("Mosaik Style"),
                            subtitle = tr("Unified everywhere"),
                            selected = applyEverywhere,
                            modifier = Modifier.weight(1f),
                            onClick = { Prefs.setApplyMosaikEverywhere(context, true) },
                        ) {
                            Column(Modifier.fillMaxWidth().padding(10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Box(Modifier.fillMaxWidth(0.74f).height(16.dp).clip(RoundedCornerShape(8.dp)).background(skin.theirs))
                                Box(Modifier.align(Alignment.End).fillMaxWidth(0.68f).height(16.dp).clip(RoundedCornerShape(8.dp)).background(skin.accent))
                                Box(Modifier.fillMaxWidth(0.58f).height(16.dp).clip(RoundedCornerShape(8.dp)).background(skin.theirs))
                                Box(Modifier.align(Alignment.End).fillMaxWidth(0.80f).height(16.dp).clip(RoundedCornerShape(8.dp)).background(skin.accent))
                            }
                        }
                        StyleChoiceCard(
                            title = tr("Per network"),
                            subtitle = tr("Native skins"),
                            selected = !applyEverywhere,
                            modifier = Modifier.weight(1f),
                            onClick = { Prefs.setApplyMosaikEverywhere(context, false) },
                        ) {
                            Column(Modifier.fillMaxWidth().padding(10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Box(Modifier.fillMaxWidth().height(16.dp).clip(RoundedCornerShape(6.dp)).background(Color(0xFF134D37)))
                                Box(Modifier.fillMaxWidth().height(16.dp).clip(RoundedCornerShape(6.dp)).background(Brush.horizontalGradient(listOf(Color(0xFFA033FF), Color(0xFF3797F0)))))
                                Row(Modifier.fillMaxWidth().height(16.dp).clip(RoundedCornerShape(4.dp)).background(Color(0xFF262629))) {
                                    Box(Modifier.width(4.dp).height(16.dp).background(SnapRed))
                                }
                                Box(Modifier.fillMaxWidth().height(16.dp).clip(RoundedCornerShape(6.dp)).background(Color(0xFF5865F2)))
                            }
                        }
                    }

                    Spacer(Modifier.height(22.dp))
                    Text(
                        tr("Theme"),
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.SemiBold,
                        color = skin.textDim,
                        modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp),
                    )
                    app.omnichat.ui.settings.ThemeModePicker()

                    Spacer(Modifier.height(22.dp))
                    Text(
                        tr("Accent colour"),
                        style = MaterialTheme.typography.labelLarge,
                        fontWeight = FontWeight.SemiBold,
                        color = skin.textDim,
                        modifier = Modifier.fillMaxWidth().padding(bottom = 10.dp),
                    )
                    app.omnichat.ui.settings.AccentPicker(swatch = 38.dp)
                    Spacer(Modifier.height(16.dp))
                }

                else -> {}
            }
        }

        // Bottom primary CTA
        Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 14.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            IosPrimaryButton(
                text = if (step < last) tr("Continue") else tr("Connect my networks"),
                onClick = { if (step < last) step += 1 else done(true) },
            )
            if (step == last) {
                TextButton(onClick = { done(false) }, modifier = Modifier.padding(top = 4.dp)) {
                    Text(tr("Look around first"), color = skin.accent, fontWeight = FontWeight.Medium)
                }
            }
        }
    }
}

@Composable
private fun StyleChoiceCard(
    title: String,
    subtitle: String,
    selected: Boolean,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
    preview: @Composable () -> Unit,
) {
    val skin = LocalSkin.current
    Column(
        modifier = modifier.clickable(onClick = onClick),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier.fillMaxWidth().height(132.dp)
                .clip(RoundedCornerShape(18.dp))
                .background(AppleColors.card(skin.dark))
                .border(
                    width = if (selected) 2.dp else 0.75.dp,
                    color = if (selected) skin.accent else AppleColors.separator(skin.dark),
                    shape = RoundedCornerShape(18.dp),
                ),
            contentAlignment = Alignment.Center,
        ) {
            preview()
        }
        Spacer(Modifier.height(8.dp))
        Text(title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = skin.text)
        Text(subtitle, style = MaterialTheme.typography.labelSmall, color = skin.textDim)
        Spacer(Modifier.height(6.dp))
        Box(
            Modifier.size(22.dp)
                .clip(CircleShape)
                .background(if (selected) skin.accent else Color.Transparent)
                .border(1.5.dp, if (selected) skin.accent else skin.textDim.copy(alpha = 0.5f), CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            if (selected) Icon(Icons.Default.Check, contentDescription = null, tint = Color.White, modifier = Modifier.size(14.dp))
        }
    }
}

@Composable
private fun WelcomePoint(icon: ImageVector, color: Color, title: String, text: String) {
    val skin = LocalSkin.current
    Row(Modifier.fillMaxWidth().padding(vertical = 9.dp), verticalAlignment = Alignment.Top) {
        IosIconSquircle(icon, color, size = 36.dp)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = skin.text)
            Text(text, style = MaterialTheme.typography.bodyMedium, color = skin.textDim)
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
