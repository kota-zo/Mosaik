package app.omnichat.ui

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.CleaningServices
import androidx.compose.material.icons.filled.HideImage
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Lightbulb
import androidx.compose.material.icons.filled.LocationOff
import androidx.compose.material.icons.filled.ScreenLockPortrait
import androidx.compose.material.icons.filled.Shield
import androidx.compose.material.icons.filled.VpnLock
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import app.omnichat.AppLock
import app.omnichat.Premium
import app.omnichat.Repo
import app.omnichat.Room
import app.omnichat.Shield
import app.omnichat.Transcriber
import app.omnichat.tr
import kotlinx.coroutines.launch

private tailrec fun Context.activity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.activity()
    else -> null
}

/** Locks or unlocks a chat, once the user proved it is them. */
fun setChatLock(context: Context, roomId: String, on: Boolean) {
    val activity = context.activity() ?: return
    if (!AppLock.available(context)) {
        Banner.show(tr("Set up a screen lock on this phone first."), long = true)
        return
    }
    AppLock.prompt(activity, if (on) tr("Lock this chat") else tr("Unlock this chat")) { ok ->
        if (!ok) return@prompt
        // The engine checks the plan for a new lock (a modified app can't lock without it).
        if (Shield.setLocked(context, roomId, on)) { if (on) Shield.unlockedNow(roomId) }
        else app.omnichat.ui.Upsell.ask(app.omnichat.ui.Upsell.Perk.SHIELD)
    }
}

/** A locked chat asks for the fingerprint before it shows; without a screen lock on the phone, it just opens. */
@Composable
fun ChatLockGate(roomId: String, back: () -> Unit, content: @Composable () -> Unit) {
    val context = LocalContext.current
    val plan by Premium.state.collectAsState()
    val ver by Shield.version.collectAsState()
    val locked = remember(roomId, ver, plan.level) { Shield.mustUnlock(context, roomId) && AppLock.available(context) }
    if (!locked) { content(); return }
    val skin = LocalSkin.current
    fun ask() {
        val a = context.activity() ?: return
        AppLock.prompt(a, tr("Unlock this chat")) { ok -> if (ok) Shield.unlockedNow(roomId) }
    }
    LaunchedEffect(roomId) { ask() }
    Box(Modifier.fillMaxSize().background(skin.background)) {
        IconButton(onClick = back, modifier = Modifier.statusBarsPadding().padding(4.dp)) { Icon(Icons.AutoMirrored.Filled.ArrowBack, tr("Back"), tint = skin.accent) }
        Column(Modifier.align(Alignment.Center), horizontalAlignment = Alignment.CenterHorizontally) {
            Icon(Icons.Default.Lock, null, tint = skin.textDim, modifier = Modifier.size(46.dp))
            Text(tr("Locked chat"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = skin.text, modifier = Modifier.padding(top = 14.dp, bottom = 18.dp))
            Button(onClick = { ask() }, colors = ButtonDefaults.buttonColors(containerColor = skin.accent, contentColor = skin.onAccent)) { Text(tr("Unlock")) }
        }
    }
}

/** Extra Privacy: each protection, what it did so far, and the locked chats. */
@Composable
fun ShieldScreen(repo: Repo, openRoom: (String) -> Unit, back: () -> Unit) {
    val hideSpace by app.omnichat.PrivateSpace.setupHidden.collectAsState()
    LaunchedEffect(Unit) { app.omnichat.PrivateSpace.readVisibility(app.omnichat.OmniApp.instance) }
    val context = LocalContext.current
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    val plan by Premium.state.collectAsState()
    val ver by Shield.version.collectAsState()
    val has = plan.level >= Premium.PRIVACY
    var locked by remember { mutableStateOf<List<Room>>(emptyList()) }
    LaunchedEffect(ver) { locked = Shield.lockedChats(context).mapNotNull { runCatching { repo.room(it) }.getOrNull() } }
    var suggesting by remember { mutableStateOf(false) }
    if (suggesting) SuggestDialog(repo) { suggesting = false }
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = tr("Extra Privacy"), backLabel = tr("Settings"), onBack = back)
        LazyColumn(Modifier.fillMaxSize().padding(horizontal = 16.dp), contentPadding = WindowInsets.navigationBars.asPaddingValues()) {
            item {
                Column(
                    Modifier.padding(top = 6.dp).fillMaxWidth().clip(RoundedCornerShape(20.dp)).background(Brush.linearGradient(PrivacyGradient)).padding(18.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(Icons.Default.Shield, null, tint = Color.White, modifier = Modifier.size(34.dp))
                    Text(tr("No one follows you, not even us"), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = Color.White)
                    Text(
                        tr("Mosaik takes out of your links, photos and pages what the platforms use to follow you. Everything happens on this phone."),
                        style = MaterialTheme.typography.bodyMedium, color = Color.White.copy(alpha = 0.92f),
                    )
                    if (!has) Button(
                        onClick = { Upsell.ask(Upsell.Perk.SHIELD) }, modifier = Modifier.padding(top = 6.dp).fillMaxWidth().height(48.dp),
                        colors = ButtonDefaults.buttonColors(containerColor = Color.White, contentColor = PrivacyGradient.first()),
                    ) { Text(tr("See the plans"), fontWeight = FontWeight.SemiBold) }
                }
            }
            item { IosSectionHeader(tr("Protections")) }
            item {
                IosGroupedCard {
                    @Composable
                    fun Part(part: Shield.Part, title: String, text: String, icon: androidx.compose.ui.graphics.vector.ImageVector, color: Color, counted: (Int) -> String = { "" }) {
                        val on = remember(ver, has) { has && Shield.wanted(context, part) }
                        val n = remember(ver) { Shield.count(context, part) }
                        fun set(want: Boolean) = Upsell.gate(Upsell.Perk.SHIELD) {
                            Shield.want(context, part, want)
                            context.activity()?.let { AppLock.applySecure(it) }
                        }
                        IosSettingsRow(
                            title = title, subtitle = text + (if (n > 0 && counted(n).isNotEmpty()) "\n" + counted(n) else ""), icon = icon, iconColor = color, plan = if (has) 0 else Premium.PRIVACY,
                            trailing = { IosSwitch(on, { set(it) }) }, onClick = { set(!on) },
                        )
                    }
                    Part(Shield.Part.LINKS, tr("Clean links"), tr("Takes the trackers (utm, fbclid, igsh, si…) out of the links you send and open."), Icons.Default.Link, AppleColors.iosIndigo(skin.dark)) { tr("%1\$s links cleaned", it) }
                    IosInsetDivider()
                    Part(Shield.Part.METADATA, tr("Clean photos and videos"), tr("Sent without place, device, date or hidden notes; the picture is untouched."), Icons.Default.LocationOff, AppleColors.iosOrange(skin.dark)) { tr("%1\$s files cleaned", it) }
                    IosInsetDivider()
                    Part(Shield.Part.PREVIEWS, tr("Private link previews"), tr("A preview's picture on another site loads only if you ask: that site doesn't learn your address, nor that you read the message."), Icons.Default.HideImage, AppleColors.iosPurple(skin.dark))
                    IosInsetDivider()
                    Part(Shield.Part.LOGIN, tr("No trackers on sign-in pages"), tr("The advertising and measuring services on the networks' sign-in pages are blocked."), Icons.Default.VpnLock, AppleColors.iosPink(skin.dark)) { tr("%1\$s requests blocked", it) }
                    IosInsetDivider()
                    Part(Shield.Part.SCREEN, tr("Protected screen"), tr("No screenshots, and nothing in the recent apps."), Icons.Default.ScreenLockPortrait, AppleColors.iosRed(skin.dark))
                }
            }
            item { IosSectionHeader(tr("Locked chats")) }
            item {
                IosGroupedCard {
                    if (locked.isEmpty()) Text(
                        tr("Open a chat's info and choose \"Lock this chat\". It then asks for your fingerprint, and its messages don't show in the list or in notifications."),
                        style = MaterialTheme.typography.bodyMedium, color = skin.textDim, modifier = Modifier.padding(16.dp),
                    )
                    locked.forEachIndexed { i, r ->
                        if (i > 0) IosInsetDivider()
                        IosSettingsRow(
                            title = r.name, leading = { NetworkIcon(r.network, 29.dp) },
                            trailing = { Text(tr("Unlock"), color = skin.accent, modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable { setChatLock(context, r.id, false) }.padding(6.dp)) },
                            onClick = { openRoom(r.id) },
                        )
                    }
                }
            }
            if (hideSpace == false) {
                item { IosSectionHeader(tr("Private space")) }
                item { PrivateSpaceSetupRow(has) }
            }
            item { IosSectionHeader(tr("What stays on this phone")) }
            item {
                val on = remember(ver, has) { has && Shield.wanted(context, Shield.Part.PURGE) }
                val days = remember(ver) { Shield.purgeDays(context) }
                var cleaned by remember { mutableStateOf<Int?>(null) }
                fun set(want: Boolean) = Upsell.gate(Upsell.Perk.SHIELD) { Shield.want(context, Shield.Part.PURGE, want) }
                IosGroupedCard {
                    IosSettingsRow(
                        title = tr("Clean up every day"), subtitle = tr("The pictures kept from the networks' servers, and old received files they can give again. Snaps and what you sent stay."),
                        icon = Icons.Default.CleaningServices, iconColor = AppleColors.iosGreen(skin.dark), plan = if (has) 0 else Premium.PRIVACY,
                        trailing = { IosSwitch(on, { set(it) }) }, onClick = { set(!on) },
                    )
                    if (on) listOf(7, 30, 90, 0).forEach { d ->
                        IosInsetDivider()
                        IosSettingsRow(
                            title = if (d == 0) tr("Only the pictures kept from servers") else tr("Files received more than %1\$s days ago", d), showChevron = false,
                            trailing = { if (days == d) Icon(Icons.Default.Shield, null, tint = skin.accent, modifier = Modifier.size(18.dp)) },
                            onClick = { Shield.setPurgeDays(context, d) },
                        )
                    }
                    if (on) {
                        IosInsetDivider()
                        IosSettingsRow(
                            title = tr("Clean up now"), showChevron = false,
                            subtitle = cleaned?.let { tr("%1\$s files removed", it) }.orEmpty(),
                            onClick = { scope.launch { cleaned = runCatching { repo.purgeMedia(Shield.purgeDays(context)) }.getOrDefault(0) } },
                        )
                        IosInsetDivider()
                        IosSettingsRow(title = tr("Forget the transcribed texts"), showChevron = false, onClick = { Transcriber.forget(context) })
                    }
                }
                if (on) Text(
                    tr("A network may no longer have a very old file: it then can't be shown again."),
                    style = MaterialTheme.typography.bodySmall, color = skin.textDim, modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }
            item { IosSectionHeader(tr("Your data at Mosaik")) }
            item {
                IosGroupedCard {
                    Text(
                        tr("With this plan, nothing is counted or sent, and the reports and suggestions you sent us are deleted from our server. Only your licence stays there (its key, the plan and this phone's code), which the plan cannot work without."),
                        style = MaterialTheme.typography.bodyMedium, color = skin.textDim, modifier = Modifier.padding(16.dp),
                    )
                    // The plan keeps nothing about the person, yet their ideas still reach us: sent without the phone's reference.
                    IosInsetDivider()
                    IosSettingsRow(
                        title = tr("Suggest an idea"),
                        subtitle = tr("Still possible: it goes without anything that ties it to this phone."),
                        icon = Icons.Default.Lightbulb, iconColor = AppleColors.iosOrange(skin.dark),
                        onClick = { suggesting = true },
                    )
                }
            }
            item {
                Text(
                    tr("What no app can hide: the networks still see the messages you send them, your account and your phone's internet address."),
                    style = MaterialTheme.typography.bodySmall, color = skin.textDim, modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                )
                Spacer(Modifier.height(24.dp))
            }
        }
    }
}
