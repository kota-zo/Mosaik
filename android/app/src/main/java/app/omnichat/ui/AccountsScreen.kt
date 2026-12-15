package app.omnichat.ui

import app.omnichat.shown
import app.omnichat.tr
import android.content.Intent
import android.net.Uri
import android.os.PowerManager
import android.provider.Settings
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.BatteryChargingFull
import androidx.compose.material.icons.filled.BugReport
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.CardGiftcard
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Science
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.filled.StarBorder
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.omnichat.NetworkInfo
import app.omnichat.Networks
import app.omnichat.OmniApp
import app.omnichat.Prefs
import app.omnichat.Repo
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AccountsScreen(repo: Repo, back: () -> Unit, login: (String, String) -> Unit, about: () -> Unit, backLabel: String = tr("Settings"), invite: () -> Unit = {}, openLabs: () -> Unit = {}) {
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var networks by remember { mutableStateOf<List<NetworkInfo>>(emptyList()) }
    var choose by remember { mutableStateOf<NetworkInfo?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    // A long action under way (logging out, reconnecting…): what it is, shown over the page.
    var working by remember { mutableStateOf<String?>(null) }
    fun busy(label: String, block: suspend () -> Unit) {
        scope.launch {
            working = label
            try { block() } finally { working = null }
        }
    }
    var telegramSetup by remember { mutableStateOf(false) }
    var confirmLogout by remember { mutableStateOf<Pair<NetworkInfo, app.omnichat.Login>?>(null) }
    // Turned on or off in Settings → Labs (read again each time this screen opens).
    val experimental = remember { Prefs.experimentalNetworks(context) }
    var report by remember { mutableStateOf(false) }
    if (report) ReportDialog(repo) { report = false }
    var suggest by remember { mutableStateOf(false) }
    if (suggest) SuggestNetworkDialog(repo) { suggest = false }

    val shown = networks.filter { experimental || it.id in Networks.core || it.logins.isNotEmpty() }
    LaunchedEffect(Unit) {
        networks = runCatching { repo.networks() }.getOrElse { error = it.shown; emptyList() }
        OmniApp.instance.changes.filter { it.kind == "bridge_state" || it.kind == "accounts" }.collect {
            runCatching { repo.networks() }.onSuccess { networks = it }
        }
    }

    Column(
        Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark)),
    ) {
        IosNavHeader(
            title = tr("Accounts"),
            backLabel = backLabel,
            onBack = back,
            trailing = {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = { report = true }, modifier = Modifier.size(34.dp)) {
                        Icon(Icons.Default.BugReport, contentDescription = tr("Report a problem"), tint = skin.accent, modifier = Modifier.size(20.dp))
                    }
                    IconButton(onClick = about, modifier = Modifier.size(34.dp)) {
                        Icon(Icons.Default.Info, contentDescription = tr("About and licenses"), tint = skin.accent, modifier = Modifier.size(20.dp))
                    }
                }
            },
        )

        LazyColumn(
            Modifier.fillMaxSize().padding(horizontal = 16.dp),
            contentPadding = androidx.compose.foundation.layout.WindowInsets.navigationBars.asPaddingValues(),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            item {
                BackgroundCard()
            }

            // The invitation screen, always at hand while the referral programme runs.
            item {
                val referral by app.omnichat.Referral.state.collectAsState()
                LaunchedEffect(Unit) { app.omnichat.Referral.load() }
                if (referral.programme) Column(Modifier.padding(top = 12.dp)) {
                    IosGroupedCard {
                        IosSettingsRow(
                            title = tr("Invite friends"),
                            subtitle = tr("Free Premium for you and your friends"),
                            icon = Icons.Default.CardGiftcard,
                            iconColor = AppleColors.iosPink(skin.dark),
                            onClick = invite,
                        )
                    }
                }
            }

            item { IosSectionHeader(tr("Available networks")) }

            item {
                IosGroupedCard {
                    shown.forEachIndexed { idx, n ->
                        val limit = app.omnichat.Premium.accountLimit()
                        // SMS: one "account", this phone, that can't be paused (the SIM receives anyway).
                        val phone = n.id == "sms"
                        val full = !phone && limit > 0 && n.logins.size >= limit
                        val canConnect = n.setupError.isEmpty() && n.flows.isNotEmpty()
                        Column(Modifier.fillMaxWidth()) {
                            Row(
                                Modifier.fillMaxWidth()
                                    .clickable(enabled = canConnect) {
                                        if (full) Upsell.ask(Upsell.Perk.ACCOUNTS)
                                        else if (n.flows.size == 1 && n.note.isEmpty()) login(n.id, n.flows[0].id)
                                        else choose = n
                                    }
                                    .padding(horizontal = 14.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                NetworkIcon(n.id, 36.dp)
                                Spacer(Modifier.width(12.dp))
                                Column(Modifier.weight(1f)) {
                                    Text(n.name, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Medium, color = skin.text)
                                    val sub = when {
                                        n.setupError.isNotEmpty() -> if (n.id == "telegram") tr("Telegram needs an app ID") else n.setupError
                                        n.logins.isEmpty() -> n.flows.firstOrNull()?.let { tr(it.name) }.orEmpty()
                                        n.paused -> tr("Turned off")
                                        else -> n.logins.joinToString(", ") { tr(it.name).ifEmpty { stateLabel(it.state) } }
                                    }
                                    if (sub.isNotEmpty()) {
                                        Text(
                                            sub,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = if (n.logins.isNotEmpty() && !n.paused && n.logins.any { it.state == "CONNECTED" }) AppleColors.iosGreen(skin.dark) else skin.textDim,
                                            maxLines = 1,
                                        )
                                    }
                                }
                                if (n.setupError.isNotEmpty() && n.id == "telegram") {
                                    Text(
                                        tr("Enter app ID"),
                                        color = skin.accent,
                                        style = MaterialTheme.typography.labelLarge,
                                        fontWeight = FontWeight.SemiBold,
                                        modifier = Modifier.clip(CircleShape).background(skin.accent.copy(alpha = 0.14f))
                                            .clickable { telegramSetup = true }
                                            .padding(horizontal = 12.dp, vertical = 6.dp),
                                    )
                                } else if (!(phone && n.logins.isNotEmpty())) {
                                    // Always the accent (grey looked switched off, even to subscribers); when it
                                    // takes a better plan, that plan's tag says so, as on every paid feature.
                                    val tint = skin.accent
                                    Row(
                                        Modifier.clip(CircleShape)
                                            .background(tint.copy(alpha = 0.14f))
                                            .clickable(enabled = canConnect) {
                                                if (full) Upsell.ask(Upsell.Perk.ACCOUNTS)
                                                else if (n.flows.size == 1 && n.note.isEmpty()) login(n.id, n.flows[0].id)
                                                else choose = n
                                            }
                                            .padding(horizontal = 12.dp, vertical = 6.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        if (full) PlanTag(if (app.omnichat.Premium.state.value.level >= app.omnichat.Premium.PLUS) app.omnichat.Premium.PREMIUM else app.omnichat.Premium.PLUS, Modifier.padding(end = 6.dp))
                                        else if (n.logins.isNotEmpty()) Icon(Icons.Default.Add, contentDescription = null, tint = tint, modifier = Modifier.padding(end = 3.dp).size(16.dp))
                                        Text(
                                            if (n.logins.isEmpty()) tr("Add") else tr("Add another"),
                                            color = tint,
                                            style = MaterialTheme.typography.labelLarge,
                                            fontWeight = FontWeight.SemiBold,
                                        )
                                    }
                                }
                            }

                            // Active accounts & pause toggle inside the same grouped block
                            if (n.logins.isNotEmpty()) {
                                Column(
                                    Modifier.fillMaxWidth()
                                        .padding(start = 62.dp, end = 14.dp, bottom = 10.dp),
                                    verticalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    if (!phone) Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                        Text(
                                            if (n.paused) tr("Turned off") else tr("Active"),
                                            style = MaterialTheme.typography.bodySmall,
                                            color = skin.textDim,
                                            modifier = Modifier.weight(1f),
                                        )
                                        IosSwitch(
                                            checked = !n.paused,
                                            onCheckedChange = { on ->
                                                networks = networks.map { if (it.id == n.id) it.copy(paused = !on) else it }
                                                busy(tr("One moment…")) {
                                                    runCatching { repo.setNetworkPaused(n.id, !on) }.onFailure { error = it.shown }
                                                    runCatching { repo.networks() }.onSuccess { networks = it }
                                                }
                                            },
                                        )
                                    }
                                    n.logins.forEach { l ->
                                        Row(
                                            Modifier.fillMaxWidth()
                                                .clip(RoundedCornerShape(10.dp))
                                                .background(AppleColors.groupedBg(skin.dark))
                                                .padding(horizontal = 10.dp, vertical = 8.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                        ) {
                                            Box(Modifier.size(8.dp).clip(CircleShape).background(if (n.paused) Color.Gray else stateColor(l.state)))
                                            Spacer(Modifier.width(8.dp))
                                            val several = n.logins.size > 1
                                            Column(Modifier.weight(1f)) {
                                                Text(tr(l.name).ifEmpty { l.id }, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, color = skin.text)
                                                Text(
                                                    (if (n.paused) tr("Turned off") else stateLabel(l.state)) + if (several && l.isDefault) " · " + tr("Default") else "",
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = skin.textDim,
                                                )
                                                if (!n.paused && l.warning == "phone_inactive") Text(
                                                    tr("Open WhatsApp on your phone soon, or this account will be disconnected."),
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = AppleColors.iosOrange(skin.dark),
                                                )
                                                if (!n.paused && l.warning == "open_elsewhere") {
                                                    Text(
                                                        tr("Snapchat is open elsewhere (Snapchat Web or another device): new messages can't be read here."),
                                                        style = MaterialTheme.typography.labelSmall,
                                                        color = AppleColors.iosOrange(skin.dark),
                                                    )
                                                    Text(
                                                        tr("Use Snapchat here"),
                                                        style = MaterialTheme.typography.labelMedium,
                                                        fontWeight = FontWeight.SemiBold,
                                                        color = AppleColors.iosBlue(skin.dark),
                                                        modifier = Modifier.padding(top = 4.dp).clip(RoundedCornerShape(6.dp)).clickable {
                                                            busy(tr("One moment…")) {
                                                                runCatching { repo.snapUseHere(l.id) }.onFailure { error = it.shown }
                                                                runCatching { repo.networks() }.onSuccess { networks = it }
                                                            }
                                                        },
                                                    )
                                                }
                                            }
                                            // Several accounts: the star picks the one used when none is chosen.
                                            if (several) Icon(
                                                if (l.isDefault) Icons.Default.Star else Icons.Default.StarBorder,
                                                contentDescription = if (l.isDefault) tr("Default account") else tr("Set as default"),
                                                tint = if (l.isDefault) AppleColors.iosYellow(skin.dark) else skin.textDim,
                                                modifier = Modifier.clip(CircleShape)
                                                    .clickable(enabled = !l.isDefault) {
                                                        networks = networks.map { net ->
                                                            if (net.id != n.id) net else net.copy(logins = net.logins.map { it.copy(isDefault = it.id == l.id) })
                                                        }
                                                        scope.launch {
                                                            runCatching { repo.setDefaultAccount(n.id, l.id) }.onFailure { error = it.shown }
                                                            runCatching { repo.networks() }.onSuccess { networks = it }
                                                        }
                                                    }
                                                    .padding(6.dp).size(20.dp),
                                            )
                                            // Instagram on the web client, or signed out for that: logged in again
                                            // as the app, in place (the web session ends first), chats kept.
                                            if (!n.paused && (l.web || l.reconnect)) Text(
                                                tr("Reconnect"),
                                                color = skin.accent,
                                                style = MaterialTheme.typography.labelMedium,
                                                fontWeight = FontWeight.SemiBold,
                                                modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable {
                                                    busy(tr("One moment…")) {
                                                        val flow = app.omnichat.IgReconnect.flow(n) ?: return@busy
                                                        if (l.web) runCatching { repo.igEndWebSession(l.id) }.onFailure { error = it.shown }
                                                        login(n.id, flow)
                                                    }
                                                }.padding(horizontal = 8.dp, vertical = 4.dp),
                                            )
                                            Text(
                                                if (phone) tr("Remove") else tr("Log out"),
                                                color = AppleColors.iosRed(skin.dark),
                                                style = MaterialTheme.typography.labelMedium,
                                                fontWeight = FontWeight.SemiBold,
                                                modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable { confirmLogout = n to l }.padding(horizontal = 8.dp, vertical = 4.dp),
                                            )
                                        }
                                    }
                                }
                            }
                            if (idx < shown.lastIndex) IosInsetDivider(startIndent = 62.dp)
                        }
                    }
                }
            }

            if (networks.any { it.id !in Networks.core }) {
                item {
                    Spacer(Modifier.height(14.dp))
                    // The switch itself is in Settings → Labs.
                    IosGroupedCard {
                        IosSettingsRow(
                            title = tr("Experimental networks"),
                            subtitle = tr("Show %1\$s more networks (Discord, Slack, LINE, Teams…). They are less tested.", networks.count { it.id !in Networks.core }),
                            valueText = if (experimental) tr("On") else tr("Off"),
                            icon = Icons.Default.Science,
                            iconColor = AppleColors.iosPurple(skin.dark),
                            onClick = openLabs,
                        )
                    }
                }
            }

            item {
                Spacer(Modifier.height(14.dp))
                // High-trust local connection reassurance card
                IosGroupedCard {
                    Row(Modifier.padding(14.dp), verticalAlignment = Alignment.Top) {
                        IosIconSquircle(Icons.Default.Lock, AppleColors.iosGreen(skin.dark), size = 30.dp)
                        Spacer(Modifier.width(12.dp))
                        Column(Modifier.weight(1f)) {
                            Text(tr("Direct local connection"), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = skin.text)
                            Text(
                                tr("Your credentials and session keys stay encrypted on this phone and never pass through Mosaik servers."),
                                style = MaterialTheme.typography.bodySmall,
                                color = skin.textDim,
                                modifier = Modifier.padding(top = 2.dp),
                            )
                        }
                    }
                }
            }

            item {
                TextButton(onClick = { suggest = true }, modifier = Modifier.fillMaxWidth().padding(vertical = 10.dp)) {
                    Text(tr("Missing a network? Suggest one"), color = skin.accent, fontWeight = FontWeight.Medium)
                }
                Spacer(Modifier.height(16.dp))
            }
        }
    }

    // Apple-style bottom sheet for choosing login method (replaces the raw AlertDialog!)
    choose?.let { n ->
        ModalBottomSheet(
            onDismissRequest = { choose = null },
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
            containerColor = AppleColors.groupedBg(skin.dark),
        ) {
            Column(
                Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 20.dp, vertical = 8.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                NetworkIcon(n.id, 52.dp)
                Spacer(Modifier.height(10.dp))
                Text(tr("Connect %1\$s", n.name), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text)
                if (n.note.isNotEmpty()) {
                    Text(
                        n.note,
                        style = MaterialTheme.typography.bodySmall,
                        color = skin.textDim,
                        modifier = Modifier.padding(top = 6.dp),
                    )
                }
                Spacer(Modifier.height(16.dp))
                IosGroupedCard {
                    n.flows.forEachIndexed { idx, f ->
                        Row(
                            Modifier.fillMaxWidth()
                                .clickable { choose = null; login(n.id, f.id) }
                                .padding(horizontal = 16.dp, vertical = 14.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f)) {
                                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    Text(tr(f.name), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = skin.text)
                                    if (f.recommended && n.flows.size > 1) {
                                        Box(
                                            Modifier.clip(CircleShape).background(skin.accent.copy(alpha = 0.16f)).padding(horizontal = 7.dp, vertical = 2.dp),
                                        ) {
                                            Text(tr("Recommended").trim(), color = skin.accent, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold)
                                        }
                                    }
                                }
                                if (f.description.isNotEmpty()) {
                                    Text(tr(f.description), style = MaterialTheme.typography.bodySmall, color = skin.textDim, modifier = Modifier.padding(top = 2.dp))
                                }
                            }
                            Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, contentDescription = null, tint = skin.textDim.copy(alpha = 0.55f))
                        }
                        if (idx < n.flows.lastIndex) IosInsetDivider(startIndent = 16.dp)
                    }
                }
                Spacer(Modifier.height(14.dp))
                TextButton(onClick = { choose = null }, modifier = Modifier.fillMaxWidth()) {
                    Text(tr("Cancel"), color = skin.accent, fontWeight = FontWeight.Medium)
                }
                Spacer(Modifier.height(10.dp))
            }
        }
    }

    working?.let { label ->
        androidx.compose.ui.window.Dialog(
            onDismissRequest = {},
            properties = androidx.compose.ui.window.DialogProperties(dismissOnBackPress = false, dismissOnClickOutside = false),
        ) {
            Column(
                Modifier.clip(RoundedCornerShape(18.dp)).background(AppleColors.groupedBg(skin.dark)).padding(horizontal = 28.dp, vertical = 22.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                androidx.compose.material3.CircularProgressIndicator(Modifier.size(30.dp), strokeWidth = 2.8.dp, color = skin.accent)
                Spacer(Modifier.height(14.dp))
                Text(label, style = MaterialTheme.typography.bodyMedium, color = skin.text)
            }
        }
    }
    error?.let { e ->
        MosaikSheet(title = tr("Error"), onDismiss = { error = null }) { sheet ->
            SheetText(e)
            SheetButton(tr("OK"), onClick = { sheet.close() })
        }
    }
    confirmLogout?.let { (n, l) ->
        val phone = n.id == "sms"
        ConfirmSheet(
            title = if (phone) tr("Remove your SMS from Mosaik?") else tr("Log out of %1\$s?", n.name),
            message = if (phone) tr("Your SMS leave Mosaik's inbox. They stay in your SMS app, on this phone.")
                else tr("%1\$s will be disconnected from Mosaik, and its chats removed from this phone. Your account itself is not affected.", l.name.ifEmpty { l.id }),
            confirm = if (n.id == "sms") tr("Remove") else tr("Log out"),
            onConfirm = {
                busy(if (phone) tr("Removing…") else tr("Logging out…")) {
                    runCatching { repo.logout(n.id, l.id) }.onFailure { error = it.shown }
                    runCatching { repo.networks() }.onSuccess { networks = it }
                }
            },
            onDismiss = { confirmLogout = null },
        )
    }
    if (telegramSetup) {
        TelegramSetupDialog(repo, close = { telegramSetup = false }) {
            telegramSetup = false
            scope.launch { networks = runCatching { repo.networks() }.getOrDefault(networks) }
        }
    }
}

private fun stateColor(state: String) = when (state) {
    "CONNECTED" -> Color(0xFF34C759)
    "CONNECTING", "BACKFILLING", "TRANSIENT_DISCONNECT" -> Color(0xFFFF9500)
    else -> Color(0xFFFF3B30)
}

/** An account's connection state, in words (also on the network's settings page). */
internal fun accountStateLabel(state: String) = stateLabel(state)

private fun stateLabel(state: String) = when (state) {
    "CONNECTED" -> tr("Connected")
    "CONNECTING", "BACKFILLING" -> tr("Connecting…")
    "BAD_CREDENTIALS" -> tr("Signed out by the network: log in again")
    "TRANSIENT_DISCONNECT", "UNKNOWN_ERROR" -> tr("Disconnected, retrying")
    "LOGGED_OUT" -> tr("Logged out")
    "" -> ""
    else -> state
}

@Composable
private fun BackgroundCard() {
    val skin = LocalSkin.current
    val context = LocalContext.current
    val power = context.getSystemService(PowerManager::class.java)
    var asked by remember { mutableStateOf(false) }
    if (asked || power == null || power.isIgnoringBatteryOptimizations(context.packageName)) return
    Spacer(Modifier.height(8.dp))
    IosGroupedCard {
        Row(Modifier.padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
            IosIconSquircle(Icons.Default.BatteryChargingFull, AppleColors.iosGreen(skin.dark), size = 32.dp)
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(tr("Receive messages in the background"), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = skin.text)
                Text(
                    tr("Allow background activity for instant notifications"),
                    style = MaterialTheme.typography.bodySmall,
                    color = skin.textDim,
                )
            }
            Text(
                tr("Allow"),
                color = skin.accent,
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.clip(CircleShape).background(skin.accent.copy(alpha = 0.14f))
                    .clickable {
                        asked = true
                        val intent = Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:" + context.packageName))
                        runCatching { context.startActivity(intent) }
                            .onFailure { runCatching { context.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)) } }
                    }
                    .padding(horizontal = 12.dp, vertical = 6.dp),
            )
        }
    }
}

@Composable
private fun CallScreenCard() {
    val skin = LocalSkin.current
    val context = LocalContext.current
    if (android.os.Build.VERSION.SDK_INT < 34) return
    val nm = context.getSystemService(android.app.NotificationManager::class.java) ?: return
    if (nm.canUseFullScreenIntent()) return
    var asked by remember { mutableStateOf(false) }
    if (asked) return
    Spacer(Modifier.height(8.dp))
    IosGroupedCard {
        Row(Modifier.padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
            IosIconSquircle(Icons.Default.Call, skin.accent, size = 32.dp)
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f)) {
                Text(tr("Show incoming calls over the lock screen"), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = skin.text)
                Text(tr("Without this, calls only appear as a silent banner."), style = MaterialTheme.typography.bodySmall, color = skin.textDim)
            }
            Text(
                tr("Allow"),
                color = skin.accent,
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.clip(CircleShape).background(skin.accent.copy(alpha = 0.14f))
                    .clickable {
                        asked = true
                        val intent = Intent(Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT, Uri.parse("package:" + context.packageName))
                        runCatching { context.startActivity(intent) }
                    }
                    .padding(horizontal = 12.dp, vertical = 6.dp),
            )
        }
    }
}

@Composable
private fun TelegramSetupDialog(repo: Repo, close: () -> Unit, saved: () -> Unit) {
    val scope = rememberCoroutineScope()
    var apiId by remember { mutableStateOf("") }
    var apiHash by remember { mutableStateOf("") }
    var err by remember { mutableStateOf<String?>(null) }
    MosaikSheet(title = tr("Telegram API ID"), onDismiss = close) { sheet ->
        SheetText(tr("Create an app at my.telegram.org → API development tools and paste its api_id and api_hash."))
        SheetCard {
            SheetField(apiId, { apiId = it.filter(Char::isDigit) }, "api_id", keyboard = androidx.compose.ui.text.input.KeyboardType.Number)
            IosInsetDivider(startIndent = 16.dp)
            SheetField(apiHash, { apiHash = it.trim() }, "api_hash")
        }
        err?.let { Text(it, color = AppleColors.iosRed(LocalSkin.current.dark), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp)) }
        SheetButton(tr("Save"), enabled = apiId.isNotEmpty() && apiHash.isNotEmpty(), onClick = {
            scope.launch {
                runCatching { repo.setTelegramApp(apiId, apiHash) }
                    .onSuccess { saved() }
                    .onFailure { err = it.shown }
            }
        })
        SheetButton(tr("Cancel"), primary = false, onClick = { sheet.close() })
    }
}
