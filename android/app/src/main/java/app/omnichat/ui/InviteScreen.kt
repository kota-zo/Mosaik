package app.omnichat.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CardGiftcard
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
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
import app.omnichat.ui.settings.SettingsFootnote
import app.omnichat.ui.settings.settingsGroup
import kotlinx.coroutines.launch

/** The screen's pages: the invitation itself, the leaderboard, the programme's terms. */
private enum class InvitePage { MAIN, BOARD, TERMS }

/**
 * "Invite friends", in the Settings' look: the deal in one sentence, the share button and the
 * link, how a friend counts, each friend's progress, the leaderboard on its own page and the
 * fine print at the bottom.
 */
@Composable
fun InviteScreen(repo: Repo, back: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val s by Referral.state.collectAsState()
    var page by remember { mutableStateOf(InvitePage.MAIN) }
    var loading by remember { mutableStateOf(!Referral.state.value.known) }
    var code by remember { mutableStateOf("") }
    var entering by remember { mutableStateOf(false) }
    var message by remember { mutableStateOf<String?>(null) }
    var copied by remember { mutableStateOf(false) }
    var board by remember { mutableStateOf<Referral.Board?>(null) }
    var boardFailed by remember { mutableStateOf(false) }

    LaunchedEffect(Unit) {
        Referral.load()
        val nets = runCatching { repo.networks().count { it.logins.isNotEmpty() && !it.paused } }.getOrDefault(0)
        Referral.opened(context, nets, force = true)
        loading = false
    }
    val running = s.known && s.programme
    LaunchedEffect(running) {
        if (running) Referral.board(context).onSuccess { board = it; boardFailed = false }.onFailure { boardFailed = true }
    }

    when (page) {
        InvitePage.TERMS -> {
            androidx.activity.compose.BackHandler { page = InvitePage.MAIN }
            LicenseText(tr("Terms of use"), "TERMS.txt", back = { page = InvitePage.MAIN })
            return
        }
        InvitePage.BOARD -> {
            androidx.activity.compose.BackHandler { page = InvitePage.MAIN }
            LeaderboardPage(board, boardFailed, update = { board = it }, back = { page = InvitePage.MAIN })
            return
        }
        InvitePage.MAIN -> {}
    }

    val skin = LocalSkin.current
    LargeTitlePage(title = tr("Invite friends"), back = back) {
        when {
            !s.known && loading -> item(key = "loading") {
                Column(Modifier.padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    SkeletonBox(height = 52.dp)
                    SkeletonBox(height = 18.dp, fraction = 0.5f)
                    SkeletonRows(rows = 3, avatar = 28.dp)
                }
            }
            !s.known -> item(key = "offline") { SettingsFootnote(tr("Connect to the internet to get your invitation link.")) }
            !s.programme -> item(key = "ended") { SettingsFootnote(tr("The referral programme has ended.")) }
            else -> {
                // The deal in one sentence, then the one thing to do: share.
                item(key = "deal") {
                    Text(
                        tr("You get %1\$s days of Premium for each friend who uses Mosaik. Your friend gets %2\$s days too.", s.referrerDays, s.inviteeDays),
                        style = MaterialTheme.typography.bodyLarge, color = skin.textDim,
                        modifier = Modifier.padding(start = 4.dp, end = 4.dp, top = 2.dp, bottom = 16.dp),
                    )
                }
                item(key = "share") { IosPrimaryButton(tr("Share my link"), onClick = { Referral.share(context) }) }
                item(key = "link") {
                    IosGroupedCard(Modifier.padding(top = 10.dp)) {
                        Row(
                            Modifier.fillMaxWidth().clickable { clipboard(context, s.link); copied = true }.padding(horizontal = 14.dp, vertical = 13.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Text(
                                s.link, color = skin.textDim, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyMedium,
                                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                            )
                            Text(
                                if (copied) tr("Copied") else tr("Copy link"), color = skin.accent,
                                style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium, modifier = Modifier.padding(start = 12.dp),
                            )
                        }
                    }
                }
                if (s.until > System.currentTimeMillis()) item(key = "until") {
                    SettingsFootnote(tr("You have free Premium until %1\$s.", java.text.DateFormat.getDateInstance(java.text.DateFormat.MEDIUM).format(java.util.Date(s.until))))
                }

                // How a friend counts, as the server counts them.
                settingsGroup(header = tr("How it works"), footer = tr("That's it: you get %1\$s days of Premium, they get %2\$s days. It's automatic.", s.referrerDays, s.inviteeDays), key = "steps") {
                    Step(1, tr("Share your link with a friend."))
                    IosInsetDivider(startIndent = 52.dp)
                    Step(2, tr("They install Mosaik from your link and connect a network."))
                    IosInsetDivider(startIndent = 52.dp)
                    Step(3, tr("They use Mosaik on %1\$s different days.", s.needDays))
                }

                // Each friend's progress.
                settingsGroup(
                    header = tr("Your friends"),
                    footer = if (s.friends.isEmpty()) "" else tr("%1\$s counted, %2\$s on the way. You earned %3\$s days of Premium.", s.ok, s.pending, s.earned),
                    key = "friends",
                ) {
                    if (s.friends.isEmpty()) Text(
                        tr("No friends invited yet."), color = skin.textDim, style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 13.dp),
                    )
                    s.friends.forEachIndexed { i, f ->
                        if (i > 0) IosInsetDivider(startIndent = 14.dp)
                        FriendRow(s.friends.size - i, f, s.needDays, s.referrerDays)
                    }
                }

                // The leaderboard: one line here, the list on its own page.
                settingsGroup(key = "board") {
                    val b = board
                    val me = b?.me
                    IosSettingsRow(
                        title = tr("Top inviters"),
                        subtitle = when {
                            me != null && me.rankMonth > 0 -> tr("Your place: #%1\$s, with %2\$s.", me.rankMonth, friends(me.month))
                            b != null && b.winners > 0 && b.bonusDays > 0 ->
                                if (b.bonusDays == 30) tr("Top %1\$s of the month win 1 month of Premium!", b.winners)
                                else tr("Top %1\$s of the month win %2\$s days of Premium!", b.winners, b.bonusDays)
                            else -> ""
                        },
                        onClick = { page = InvitePage.BOARD },
                    )
                }

                // The other way round: this phone was invited, or has a code to enter.
                when {
                    s.validated -> item(key = "mine") {
                        SettingsFootnote(tr("Your own invitation counted: %1\$s extra days of Premium.", s.inviteeDays))
                    }
                    s.invited -> item(key = "mine") {
                        SettingsFootnote(tr("You were invited: your %1\$s extra days come after %2\$s different days of use with a network connected (day %3\$s).", s.inviteeDays, s.needDays, s.daysUsed.coerceAtMost(s.needDays)))
                    }
                    s.canEnterCode -> settingsGroup(key = "code") {
                        if (!entering) IosSettingsRow(title = tr("I have an invitation code"), onClick = { entering = true })
                        else Row(Modifier.padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp), verticalAlignment = Alignment.CenterVertically) {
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
                message?.let { m -> item(key = "message") { SettingsFootnote(m) } }
                // An invitation link that opened Mosaik: how it went.
                item(key = "link-result") {
                    val link by Referral.lastInviteResult.collectAsState()
                    when (val r = link) {
                        is Referral.Outcome.Failed -> Text(
                            r.message, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp),
                        )
                        is Referral.Outcome.OpenPage -> TextButton(onClick = { openUrl(context, r.url) }) { Text(tr("Confirm on the invitation page")) }
                        else -> {}
                    }
                }
                item(key = "notes") {
                    Column(Modifier.padding(top = 18.dp)) {
                        if (s.capped > 0 || s.stockDays >= s.capDays) {
                            SettingsFootnote(tr("Days earned in advance are limited to %1\$s. Past it, invitations bring days again once the stock goes down.", s.capDays))
                        }
                        SettingsFootnote(tr("If you pay a subscription, the days you earn move your next payment back instead."))
                    }
                }
            }
        }
        item(key = "legal") {
            Column(Modifier.padding(top = 6.dp)) {
                SettingsFootnote(tr("Free and earned days are a free benefit with no cash value. The programme can change or end at any time; nothing is promised for life."))
                TextButton(onClick = { page = InvitePage.TERMS }, modifier = Modifier.padding(start = 4.dp)) { Text(tr("Terms of the programme"), color = skin.accent) }
            }
        }
    }
}

/** One step of how a friend counts: its number in a soft circle of the accent, then the step. */
@Composable
private fun Step(n: Int, text: String) {
    val skin = LocalSkin.current
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 11.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(26.dp).clip(CircleShape).background(skin.accent.copy(alpha = 0.12f)), contentAlignment = Alignment.Center) {
            Text(n.toString(), color = skin.accent, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.labelLarge)
        }
        Text(text, style = MaterialTheme.typography.bodyMedium, color = skin.text, modifier = Modifier.padding(start = 12.dp))
    }
}

/** One invited friend: days of use so far, or counted. Friends are only numbered. */
@Composable
private fun FriendRow(number: Int, f: Referral.Friend, need: Int, days: Int) {
    val skin = LocalSkin.current
    Column(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 11.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(tr("Friend %1\$s", number), style = MaterialTheme.typography.bodyLarge, color = skin.text, modifier = Modifier.weight(1f))
            if (f.counted) Text(tr("Counted: +%1\$s days", days), color = AppleColors.iosGreen(skin.dark), style = MaterialTheme.typography.bodyMedium)
            else Text(tr("Day %1\$s of %2\$s", f.days.coerceIn(0, need), need), style = MaterialTheme.typography.bodyMedium, color = skin.textDim)
        }
        if (!f.counted) {
            LinearProgressIndicator(
                progress = { (f.days.toFloat() / need.coerceAtLeast(1)).coerceIn(0f, 1f) },
                color = skin.accent, trackColor = AppleColors.cardSecondary(skin.dark), drawStopIndicator = {},
                modifier = Modifier.padding(top = 8.dp).fillMaxWidth().height(3.dp).clip(RoundedCornerShape(2.dp)),
            )
            if (f.days >= need) Text(
                tr("Waiting for a network to be connected."),
                style = MaterialTheme.typography.bodySmall, color = skin.textDim, modifier = Modifier.padding(top = 4.dp),
            )
        }
    }
}

/** The best inviters, this month and all time, this phone's place, and its name there. */
@Composable
private fun LeaderboardPage(board: Referral.Board?, failed: Boolean, update: (Referral.Board) -> Unit, back: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val skin = LocalSkin.current
    var allTime by remember { mutableStateOf(false) }
    var naming by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }

    LargeTitlePage(title = tr("Top inviters"), back = back) {
        val b = board
        if (b == null) {
            item(key = "wait") { SettingsFootnote(if (failed) tr("Couldn't load the leaderboard. Check your connection.") else tr("Loading…")) }
        } else {
            if (b.winners > 0 && b.bonusDays > 0) item(key = "bonus") {
                Text(
                    if (b.bonusDays == 30) tr("Top %1\$s of the month win 1 month of Premium!", b.winners)
                    else tr("Top %1\$s of the month win %2\$s days of Premium!", b.winners, b.bonusDays),
                    style = MaterialTheme.typography.bodyLarge, color = skin.textDim,
                    modifier = Modifier.padding(start = 4.dp, end = 4.dp, top = 2.dp, bottom = 14.dp),
                )
            }
            item(key = "period") {
                IosSegmentedControl(listOf(tr("This month"), tr("All time")), if (allTime) 1 else 0, { allTime = it == 1 })
            }
            val rows = if (allTime) b.topAll else b.topMonth
            val me = b.me
            val (rank, n) = when {
                me == null -> 0 to 0
                allTime -> me.rankAll to me.all
                else -> me.rankMonth to me.month
            }
            settingsGroup(
                key = "rows",
                footer = if (me == null) "" else if (rank > 0) tr("Your place: #%1\$s, with %2\$s.", rank, friends(n)) else tr("Invite a friend to get on the leaderboard."),
            ) {
                if (rows.isEmpty()) Text(
                    if (allTime) tr("Nobody yet. Be the first!") else tr("Nobody yet this month. Be the first!"),
                    color = skin.textDim, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(horizontal = 14.dp, vertical = 13.dp),
                )
                rows.forEachIndexed { i, e ->
                    if (i > 0) IosInsetDivider(startIndent = 54.dp)
                    BoardRow(e, highlight = !allTime && e.rank <= b.winners)
                }
            }
            if (me != null && me.won.isNotEmpty()) item(key = "won") {
                SettingsFootnote(tr("You won the monthly bonus: %1\$s.", me.won.joinToString(", ") { monthName(it.first) }))
            }
            if (b.lastTop.isNotEmpty()) item(key = "last") {
                SettingsFootnote(tr("Winners of %1\$s: %2\$s", monthName(b.lastMonth), b.lastTop.joinToString(", ") { it.name.ifEmpty { tr("someone") } }))
            }
            // Appearing under a name: off by default.
            if (me != null) settingsGroup(
                key = "name",
                footer = if (me.listed) tr("Shown as \"%1\$s\".", me.name) else tr("Off: you are listed without a name."),
            ) {
                IosSettingsRow(
                    title = tr("Show my name"),
                    onClick = {
                        error = null
                        if (!me.listed) naming = true
                        else scope.launch { Referral.setBoard(context, false, me.name).onSuccess(update).onFailure { error = it.message } }
                    },
                    trailing = {
                        IosSwitch(checked = me.listed, onCheckedChange = { on ->
                            error = null
                            if (on) naming = true
                            else scope.launch { Referral.setBoard(context, false, me.name).onSuccess(update).onFailure { error = it.message } }
                        })
                    },
                )
                if (me.listed) {
                    IosInsetDivider(startIndent = 14.dp)
                    IosSettingsRow(title = tr("Change my name"), onClick = { error = null; naming = true })
                }
            }
            error?.let { item(key = "error") { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(start = 16.dp, top = 6.dp)) } }
        }
    }
    val me = board?.me
    if (naming && me != null) NameDialog(me.name, close = { naming = false }) { name ->
        scope.launch {
            Referral.setBoard(context, true, name).onSuccess { update(it); naming = false }.onFailure { error = it.message; naming = false }
        }
    }
}

@Composable
private fun BoardRow(e: Referral.Entry, highlight: Boolean) {
    val skin = LocalSkin.current
    Row(
        Modifier.fillMaxWidth()
            .background(if (e.me) skin.accent.copy(alpha = 0.08f) else Color.Transparent)
            .padding(horizontal = 14.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            e.rank.toString(), color = if (highlight) skin.accent else skin.textDim,
            style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold, modifier = Modifier.width(40.dp),
        )
        val name = when {
            e.me && e.name.isEmpty() -> tr("You")
            e.me -> tr("%1\$s (you)", e.name)
            else -> e.name.ifEmpty { tr("Someone") }
        }
        Text(
            name, style = MaterialTheme.typography.bodyLarge, color = skin.text,
            fontWeight = if (e.me) FontWeight.SemiBold else FontWeight.Normal,
            fontStyle = if (e.name.isEmpty() && !e.me) FontStyle.Italic else FontStyle.Normal,
            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
        Text(friends(e.n), style = MaterialTheme.typography.bodyMedium, color = skin.textDim)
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
            Box(Modifier.size(64.dp).clip(CircleShape).background(skin.accent.copy(alpha = 0.12f)), contentAlignment = Alignment.Center) {
                Icon(Icons.Default.CardGiftcard, contentDescription = null, tint = skin.accent, modifier = Modifier.size(32.dp))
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
