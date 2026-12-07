package app.omnichat.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CardGiftcard
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.ContentCopy
import androidx.compose.material.icons.filled.EmojiEvents
import androidx.compose.material.icons.filled.Share
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.Referral
import app.omnichat.Repo
import app.omnichat.tr
import kotlinx.coroutines.launch

/**
 * "Invite friends": the deal in plain words (free Premium), one big share button, the steps for
 * both sides as the server counts them, each friend's progress, and the leaderboard.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun InviteScreen(repo: Repo, back: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val s by Referral.state.collectAsState()
    var terms by remember { mutableStateOf(false) }
    var loading by remember { mutableStateOf(!Referral.state.value.known) }
    var code by remember { mutableStateOf("") }
    var message by remember { mutableStateOf<String?>(null) }
    var copied by remember { mutableStateOf(false) }

    if (terms) {
        androidx.activity.compose.BackHandler { terms = false }
        LicenseText(tr("Terms of use"), "TERMS.txt", back = { terms = false })
        return
    }
    LaunchedEffect(Unit) {
        Referral.load()
        val nets = runCatching { repo.networks().count { it.logins.isNotEmpty() && !it.paused } }.getOrDefault(0)
        Referral.opened(context, nets, force = true)
        loading = false
    }

    LargeTitlePage(title = tr("Invite friends"), back = back, grouped = false, horizontalPadding = 20.dp) { item(key = "invite") {
        Column(Modifier.fillMaxWidth()) {
            val dim = MaterialTheme.colorScheme.onSurfaceVariant
            when {
                !s.known && loading -> Column(Modifier.padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    SkeletonBox(height = 230.dp)
                    SkeletonBox(height = 18.dp, fraction = 0.5f)
                    SkeletonRows(rows = 3, avatar = 28.dp)
                }
                !s.known -> Text(
                    tr("Connect to the internet to get your invitation link."),
                    color = dim, modifier = Modifier.padding(vertical = 16.dp),
                )
                !s.programme -> Text(tr("The referral programme has ended."), color = dim, modifier = Modifier.padding(vertical = 16.dp))
                else -> {
                    // The deal, said plainly, and the one thing to do: share.
                    Column(
                        Modifier.padding(top = 8.dp).fillMaxWidth().clip(RoundedCornerShape(24.dp))
                            .background(Brush.linearGradient(PremiumGradient)).padding(20.dp),
                    ) {
                        Box(Modifier.size(48.dp).clip(CircleShape).background(Color.White.copy(alpha = 0.22f)), contentAlignment = Alignment.Center) {
                            Icon(Icons.Default.CardGiftcard, contentDescription = null, tint = Color.White, modifier = Modifier.size(28.dp))
                        }
                        Text(
                            tr("Free Premium: invite friends"),
                            color = Color.White, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold,
                            modifier = Modifier.padding(top = 12.dp),
                        )
                        Text(
                            tr("You get %1\$s days of Premium for each friend who uses Mosaik. Your friend gets %2\$s days too.", s.referrerDays, s.inviteeDays),
                            color = Color.White.copy(alpha = 0.92f), style = MaterialTheme.typography.bodyLarge, modifier = Modifier.padding(top = 6.dp),
                        )
                        Button(
                            onClick = { Referral.share(context) },
                            modifier = Modifier.padding(top = 16.dp).fillMaxWidth().height(52.dp),
                            colors = ButtonDefaults.buttonColors(containerColor = Color.White, contentColor = PremiumGradient.first()),
                        ) {
                            Icon(Icons.Default.Share, contentDescription = null, modifier = Modifier.size(20.dp))
                            Spacer(Modifier.width(8.dp))
                            Text(tr("Share my link"), fontWeight = FontWeight.Bold)
                        }
                        Row(
                            Modifier.padding(top = 8.dp).fillMaxWidth().clip(RoundedCornerShape(12.dp))
                                .clickable { clipboard(context, s.link); copied = true }.padding(vertical = 6.dp, horizontal = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                s.link, color = Color.White.copy(alpha = 0.85f), fontFamily = FontFamily.Monospace,
                                style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                            )
                            Icon(if (copied) Icons.Default.Check else Icons.Default.ContentCopy, contentDescription = null, tint = Color.White, modifier = Modifier.size(18.dp))
                            Text(
                                if (copied) tr("Copied") else tr("Copy link"), color = Color.White,
                                style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(start = 6.dp),
                            )
                        }
                    }
                    if (s.until > System.currentTimeMillis()) Text(
                        tr("You have free Premium until %1\$s.", java.text.DateFormat.getDateInstance(java.text.DateFormat.MEDIUM).format(java.util.Date(s.until))),
                        style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 12.dp),
                    )

                    // The steps, as the server counts a friend.
                    Section(tr("How it works"))
                    Step(1, tr("Share your link with a friend."))
                    Step(2, tr("Your friend installs Mosaik from the link and opens it."))
                    Step(3, tr("They connect a network: WhatsApp, Instagram, Telegram…"))
                    Step(4, tr("They use Mosaik on %1\$s different days.", s.needDays))
                    Step(5, tr("That's it: you get %1\$s days of Premium, they get %2\$s days. It's automatic.", s.referrerDays, s.inviteeDays))

                    // Each friend's progress.
                    Section(tr("Your friends"))
                    if (s.friends.isEmpty()) {
                        Text(tr("No friends invited yet. Your first one is a share away!"), color = dim, style = MaterialTheme.typography.bodyMedium)
                    } else {
                        Text(
                            tr("%1\$s counted, %2\$s on the way. You earned %3\$s days of Premium.", s.ok, s.pending, s.earned),
                            style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(bottom = 6.dp),
                        )
                        s.friends.forEachIndexed { i, f -> FriendRow(s.friends.size - i, f, s.needDays, s.referrerDays) }
                    }

                    Leaderboard()

                    when {
                        s.validated -> Text(tr("Your own invitation counted: %1\$s extra days of Premium.", s.inviteeDays), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(top = 20.dp))
                        s.invited -> Text(
                            tr("You were invited: your %1\$s extra days come after %2\$s different days of use with a network connected (day %3\$s).", s.inviteeDays, s.needDays, s.daysUsed.coerceAtMost(s.needDays)),
                            style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(top = 20.dp),
                        )
                        s.canEnterCode -> {
                            Text(tr("I have an invitation code"), style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 24.dp))
                            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 6.dp)) {
                                OutlinedTextField(code, { code = it.take(16) }, singleLine = true, placeholder = { Text("ABCD2345") }, modifier = Modifier.weight(1f))
                                TextButton(onClick = {
                                    scope.launch {
                                        message = when (val r = Referral.enter(context, code)) {
                                            Referral.Outcome.Done -> tr("Code accepted.")
                                            is Referral.Outcome.OpenPage -> { openUrl(context, r.url); null }
                                            is Referral.Outcome.Failed -> r.message
                                        }
                                    }
                                }, enabled = code.length >= 4) { Text(tr("Use")) }
                            }
                        }
                    }
                    message?.let { Text(it, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 6.dp)) }
                    // An invitation link that opened Mosaik: how it went.
                    val link by Referral.lastInviteResult.collectAsState()
                    when (val r = link) {
                        is Referral.Outcome.Failed -> Text(r.message, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 8.dp))
                        is Referral.Outcome.OpenPage -> TextButton(onClick = { openUrl(context, r.url) }) { Text(tr("Confirm on the invitation page")) }
                        else -> {}
                    }
                    if (s.capped > 0 || s.stockDays >= s.capDays) Text(
                        tr("Days earned in advance are limited to %1\$s. Past it, invitations bring days again once the stock goes down.", s.capDays),
                        style = MaterialTheme.typography.bodySmall, color = dim, modifier = Modifier.padding(top = 16.dp),
                    )
                    Text(
                        tr("If you pay a subscription, the days you earn move your next payment back instead."),
                        style = MaterialTheme.typography.bodySmall, color = dim, modifier = Modifier.padding(top = 16.dp),
                    )
                }
            }
            Text(
                tr("Free and earned days are a free benefit with no cash value. The programme can change or end at any time; nothing is promised for life."),
                style = MaterialTheme.typography.bodySmall, color = dim, textAlign = TextAlign.Start, modifier = Modifier.padding(top = 8.dp),
            )
            TextButton(onClick = { terms = true }, modifier = Modifier.padding(bottom = 16.dp)) { Text(tr("Terms of the programme")) }
        }
    } }
}

@Composable
private fun Section(title: String) {
    Text(title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, modifier = Modifier.padding(top = 24.dp, bottom = 8.dp))
}

@Composable
private fun Step(n: Int, text: String) {
    Row(Modifier.fillMaxWidth().padding(vertical = 5.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(
            Modifier.size(28.dp).clip(CircleShape).background(Brush.linearGradient(PremiumGradient)),
            contentAlignment = Alignment.Center,
        ) { Text(n.toString(), color = Color.White, fontWeight = FontWeight.Bold, style = MaterialTheme.typography.labelLarge) }
        Text(text, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(start = 12.dp))
    }
}

/** One invited friend: days of use so far, or counted. Friends are only numbered. */
@Composable
private fun FriendRow(number: Int, f: Referral.Friend, need: Int, days: Int) {
    Column(
        Modifier.padding(vertical = 4.dp).fillMaxWidth().clip(RoundedCornerShape(14.dp))
            .background(MaterialTheme.colorScheme.surfaceVariant).padding(horizontal = 14.dp, vertical = 10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(tr("Friend %1\$s", number), style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
            if (f.counted) {
                Icon(Icons.Default.Check, contentDescription = null, tint = Color(0xFF19C37D), modifier = Modifier.size(18.dp))
                Text(tr("Counted: +%1\$s days", days), color = Color(0xFF19C37D), style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(start = 4.dp))
            } else {
                Text(tr("Day %1\$s of %2\$s", f.days.coerceIn(0, need), need), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
        if (!f.counted) {
            LinearProgressIndicator(
                progress = { (f.days.toFloat() / need.coerceAtLeast(1)).coerceIn(0f, 1f) },
                modifier = Modifier.padding(top = 8.dp).fillMaxWidth().clip(RoundedCornerShape(4.dp)),
            )
            if (f.days >= need) Text(
                tr("Waiting for a network to be connected."),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 4.dp),
            )
        }
    }
}

/** The best inviters, this month and all time, this phone's place, and its name there. */
@Composable
private fun Leaderboard() {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var board by remember { mutableStateOf<Referral.Board?>(null) }
    var failed by remember { mutableStateOf(false) }
    var allTime by remember { mutableStateOf(false) }
    var naming by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        Referral.board(context).onSuccess { board = it }.onFailure { failed = true }
    }
    val dim = MaterialTheme.colorScheme.onSurfaceVariant

    Row(Modifier.padding(top = 24.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.Default.EmojiEvents, contentDescription = null, tint = Color(0xFFFFB300), modifier = Modifier.size(22.dp))
        Text(tr("Top inviters"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, modifier = Modifier.padding(start = 8.dp))
    }
    val b = board
    if (b == null) {
        Text(if (failed) tr("Couldn't load the leaderboard. Check your connection.") else tr("Loading…"), color = dim, style = MaterialTheme.typography.bodyMedium)
        return
    }
    if (b.winners > 0 && b.bonusDays > 0) Text(
        if (b.bonusDays == 30) tr("Top %1\$s of the month win 1 month of Premium!", b.winners)
        else tr("Top %1\$s of the month win %2\$s days of Premium!", b.winners, b.bonusDays),
        color = Color.White, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold,
        modifier = Modifier.clip(RoundedCornerShape(50)).background(Brush.linearGradient(PremiumGradient)).padding(horizontal = 12.dp, vertical = 6.dp),
    )
    Row(Modifier.padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        FilterChip(selected = !allTime, onClick = { allTime = false }, label = { Text(tr("This month")) })
        FilterChip(selected = allTime, onClick = { allTime = true }, label = { Text(tr("All time")) })
    }
    val rows = if (allTime) b.topAll else b.topMonth
    Column(
        Modifier.padding(top = 6.dp).fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(MaterialTheme.colorScheme.surfaceVariant).padding(vertical = 4.dp),
    ) {
        if (rows.isEmpty()) Text(
            if (allTime) tr("Nobody yet. Be the first!") else tr("Nobody yet this month. Be the first!"),
            color = dim, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(14.dp),
        )
        rows.forEach { e -> BoardRow(e, highlight = !allTime && e.rank <= b.winners) }
    }
    b.me?.let { me ->
        val (rank, n) = if (allTime) me.rankAll to me.all else me.rankMonth to me.month
        Text(
            if (rank > 0) tr("Your place: #%1\$s, with %2\$s.", rank, friends(n)) else tr("Invite a friend to get on the leaderboard."),
            style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(top = 10.dp),
        )
        if (me.won.isNotEmpty()) Text(
            tr("You won the monthly bonus: %1\$s.", me.won.joinToString(", ") { monthName(it.first) }),
            style = MaterialTheme.typography.bodyMedium, color = Color(0xFFB04DFF), modifier = Modifier.padding(top = 4.dp),
        )
    }
    if (b.lastTop.isNotEmpty()) Text(
        tr("Winners of %1\$s: %2\$s", monthName(b.lastMonth), b.lastTop.joinToString(", ") { it.name.ifEmpty { tr("someone") } }),
        style = MaterialTheme.typography.bodySmall, color = dim, modifier = Modifier.padding(top = 6.dp),
    )
    // Appearing under a name: off by default.
    b.me?.let { me ->
        Row(Modifier.padding(top = 12.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).padding(end = 12.dp)) {
                Text(tr("Show my name"), style = MaterialTheme.typography.bodyLarge)
                Text(
                    if (me.listed) tr("Shown as \"%1\$s\".", me.name) else tr("Off: you are listed without a name."),
                    style = MaterialTheme.typography.bodySmall, color = dim,
                )
            }
            Switch(checked = me.listed, onCheckedChange = { on ->
                error = null
                if (on) naming = true
                else scope.launch { Referral.setBoard(context, false, me.name).onSuccess { board = it }.onFailure { error = it.message } }
            })
        }
        if (me.listed) TextButton(onClick = { error = null; naming = true }) { Text(tr("Change my name")) }
        error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
        if (naming) NameDialog(me.name, close = { naming = false }) { name ->
            scope.launch {
                Referral.setBoard(context, true, name).onSuccess { board = it; naming = false }.onFailure { error = it.message; naming = false }
            }
        }
    }
}

@Composable
private fun BoardRow(e: Referral.Entry, highlight: Boolean) {
    Row(
        Modifier.fillMaxWidth()
            .background(if (e.me) MaterialTheme.colorScheme.primary.copy(alpha = 0.12f) else Color.Transparent)
            .padding(horizontal = 14.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            when (e.rank) { 1 -> "🥇"; 2 -> "🥈"; 3 -> "🥉"; else -> "#${e.rank}" },
            style = MaterialTheme.typography.titleMedium, modifier = Modifier.width(40.dp),
        )
        val name = when {
            e.me && e.name.isEmpty() -> tr("You")
            e.me -> tr("%1\$s (you)", e.name)
            else -> e.name.ifEmpty { tr("Someone") }
        }
        Text(
            name, style = MaterialTheme.typography.bodyLarge, fontWeight = if (highlight || e.me) FontWeight.SemiBold else FontWeight.Normal,
            fontStyle = if (e.name.isEmpty() && !e.me) FontStyle.Italic else FontStyle.Normal,
            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
        Text(friends(e.n), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun NameDialog(current: String, close: () -> Unit, save: (String) -> Unit) {
    TextSheet(
        title = tr("Your name on the leaderboard"),
        initial = current,
        message = tr("Everyone can see it. 2 to 20 letters or digits, no links."),
        confirm = tr("Show me"),
        valid = { Referral.nameOk(it) },
        onConfirm = { save(it.trim()) },
        onDismiss = close,
    )
}

private fun friends(n: Int): String = if (n == 1) tr("1 friend") else tr("%1\$s friends", n)

/** "June 2027" for "2027-06", in the phone's language. */
private fun monthName(month: String): String = runCatching {
    val d = java.text.SimpleDateFormat("yyyy-MM", java.util.Locale.ROOT).apply { timeZone = java.util.TimeZone.getTimeZone("UTC") }.parse(month)!!
    java.text.SimpleDateFormat("LLLL yyyy", java.util.Locale.getDefault()).apply { timeZone = java.util.TimeZone.getTimeZone("UTC") }.format(d)
        .replaceFirstChar { it.titlecase(java.util.Locale.getDefault()) }
}.getOrDefault(month)

/**
 * An invitation link opened Mosaik: asked first ("You were invited by a friend — accept the
 * gift?"), sent only on yes. Nothing happens on no.
 */
@Composable
fun InviteLinkHost(openInvite: () -> Unit) {
    val context = LocalContext.current
    val offer by Referral.linkOffer.collectAsState()
    if (offer == null) return
    val s by Referral.state.collectAsState()
    LaunchedEffect(offer) {
        Referral.load()
        // Already invited (the figures known now): nothing to accept.
        if (Referral.state.value.invited) Referral.declineLink()
    }
    val skin = LocalSkin.current
    MosaikSheet(title = "", onDismiss = { Referral.declineLink() }) { sheet ->
        Column(Modifier.fillMaxWidth().padding(horizontal = 22.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Box(Modifier.size(64.dp).clip(CircleShape).background(Brush.linearGradient(PremiumGradient)), contentAlignment = Alignment.Center) {
                Icon(Icons.Default.CardGiftcard, contentDescription = null, tint = Color.White, modifier = Modifier.size(34.dp))
            }
            Text(
                tr("You were invited by a friend"), textAlign = TextAlign.Center, color = skin.text,
                style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold, modifier = Modifier.padding(top = 14.dp),
            )
            Text(
                tr("Accept the gift? You get %1\$s extra days of Premium once you have used Mosaik on %2\$s different days.", s.inviteeDays, s.needDays),
                textAlign = TextAlign.Center, color = skin.textDim, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(top = 8.dp),
            )
        }
        SheetButton(tr("Accept the gift"), onClick = { Referral.acceptLink(context); openInvite() })
        SheetButton(tr("No thanks"), primary = false, onClick = { sheet.close() })
    }
}

private fun clipboard(context: android.content.Context, text: String) {
    val cm = context.getSystemService(android.content.ClipboardManager::class.java)
    cm?.setPrimaryClip(android.content.ClipData.newPlainText("Mosaik", text))
}

/** A page of Mosaik's server in the browser (the invitation page's check); https only. */
internal fun openUrl(context: android.content.Context, url: String) {
    if (!ServerPopups.isHttps(url)) return
    runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
}
