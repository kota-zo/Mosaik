package app.omnichat.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.omnichat.Audience
import app.omnichat.IgFollowState
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.launch

/**
 * Who the user follows on Instagram, as changed or read here (Instagram IDs), so a profile and
 * the lists it opens show the same button state.
 */
internal object IgFollows {
    val states = mutableStateMapOf<String, IgFollowState>()
    /** People removed from the user's own followers here. */
    val removed = mutableStateMapOf<String, Boolean>()

    /** Reads the state of those of [ids] not known yet (one request per 50). */
    suspend fun learn(repo: Repo, ids: List<String>) {
        val unknown = ids.filter { it !in states }
        if (unknown.isEmpty()) return
        runCatching { repo.igFriendships(unknown) }.onSuccess { states.putAll(it) }
    }
}

private val igBlue = Color(0xFF0095F6)

/**
 * Instagram's follow button: "Follow" (or "Follow back"), "Following", "Requested" for a
 * private account that has not accepted yet. Unfollowing and withdrawing a request ask first.
 */
@Composable
internal fun IgFollowButton(
    repo: Repo, userId: String, username: String, initial: IgFollowState, modifier: Modifier = Modifier, followsYou: Boolean = false,
    /** "Unfollow" rather than "Following" (lists of people to unfollow). */
    unfollowLabel: Boolean = false, changed: (IgFollowState) -> Unit = {},
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val state = IgFollows.states[userId] ?: initial
    var busy by remember(userId) { mutableStateOf(false) }
    var asking by remember(userId) { mutableStateOf(false) }
    fun set(follow: Boolean) {
        val wasFollowing = state.following
        busy = true
        scope.launch {
            runCatching { repo.igFollow(userId, follow) }
                .onSuccess {
                    IgFollows.states[userId] = it; app.omnichat.Audience.followChanged(context, repo, userId, username, it); changed(it)
                    // An unfollow can be taken back: Undo follows again (from the app's scope, the button may be gone).
                    if (!follow && wasFollowing) Banner.done(tr("You no longer follow @%1\$s", username)) {
                        app.omnichat.OmniApp.instance.scope.launch(kotlinx.coroutines.Dispatchers.Main) {
                            runCatching { repo.igFollow(userId, true) }
                                .onSuccess { st -> IgFollows.states[userId] = st; app.omnichat.Audience.followChanged(context, repo, userId, username, st) }
                                .onFailure { e -> Banner.error(e.shown ?: tr("Instagram refused.")) }
                        }
                    }
                }
                .onFailure { Banner.error(it.shown ?: tr("Instagram refused.")) }
            busy = false
        }
    }
    val label = when {
        // "Following" is also a list's title: the button has its own translation.
        state.following -> if (unfollowLabel) tr("Unfollow") else app.omnichat.I18n.table?.get("button:Following") ?: "Following"
        state.requested -> tr("Requested")
        followsYou || state.followedBy -> tr("Follow back")
        else -> tr("Follow")
    }
    val on = state.following || state.requested
    val content: @Composable () -> Unit = {
        if (busy) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp) else Text(label, maxLines = 1, style = MaterialTheme.typography.labelLarge)
    }
    if (on) FilledTonalButton(onClick = { if (!busy) asking = true }, modifier.height(34.dp), contentPadding = ButtonDefaults.TextButtonContentPadding) { content() }
    else Button(onClick = { if (!busy) set(true) }, modifier.height(34.dp), contentPadding = ButtonDefaults.TextButtonContentPadding, colors = ButtonDefaults.buttonColors(containerColor = igBlue, contentColor = Color.White)) { content() }
    if (asking) ConfirmSheet(
        title = if (state.following) tr("Unfollow @%1\$s?", username) else tr("Withdraw your follow request?"),
        confirm = if (state.following) tr("Unfollow") else tr("Withdraw"),
        onConfirm = { set(false) },
        onDismiss = { asking = false },
    )
}

/** "Remove" in the user's own followers list: they stop following, and are not told. */
@Composable
internal fun IgRemoveFollowerButton(repo: Repo, userId: String, username: String, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var busy by remember(userId) { mutableStateOf(false) }
    var asking by remember(userId) { mutableStateOf(false) }
    FilledTonalButton(onClick = { if (!busy) asking = true }, modifier.height(34.dp).padding(start = 6.dp), contentPadding = ButtonDefaults.TextButtonContentPadding) {
        if (busy) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp) else Text(tr("Remove"), maxLines = 1, style = MaterialTheme.typography.labelLarge)
    }
    if (asking) ConfirmSheet(
        title = tr("Remove follower?"),
        message = tr("Instagram won't tell @%1\$s they were removed from your followers.", username),
        confirm = tr("Remove"),
        onConfirm = {
            busy = true
            scope.launch {
                runCatching { repo.igRemoveFollower(userId) }
                    .onSuccess { IgFollows.removed[userId] = true; app.omnichat.Audience.followerRemoved(context, repo, userId) }
                    .onFailure { Banner.error(it.shown ?: tr("Instagram refused.")) }
                busy = false
            }
        },
        onDismiss = { asking = false },
    )
}

/**
 * The engine's batches of unfollows, by account (its Instagram ID), as its "ig_unfollow"
 * changes tell them: they go on whatever screen is shown. Those unfollowed are marked so here
 * (their buttons, the audience's lists) as they go.
 */
internal object IgUnfollows {
    val batches = mutableStateMapOf<String, app.omnichat.IgUnfollowBatch>()
    private val applied = HashSet<String>()

    /** An "ig_unfollow" change from the engine (any thread). */
    fun onChange(context: android.content.Context, data: String) {
        val o = runCatching { org.json.JSONObject(data) }.getOrNull() ?: return
        val b = app.omnichat.IgUnfollowBatch.parse(o)
        val login = o.optString("login")
        app.omnichat.OmniApp.instance.scope.launch(kotlinx.coroutines.Dispatchers.Main) { show(context, login, b) }
    }

    fun show(context: android.content.Context, login: String, b: app.omnichat.IgUnfollowBatch) {
        batches[login] = b
        for (id in b.done) if (applied.add(id)) {
            val st = IgFollowState(following = false, requested = false)
            IgFollows.states[id] = st
            Audience.followChanged(context, null, id, "", st)
        }
    }
}

/**
 * Asks once, then hands the people to the engine, which unfollows them one by one at a
 * person's pace (see [IgUnfollowProgress]); [started] once it has them.
 */
@Composable
internal fun IgUnfollowManyDialog(repo: Repo, people: List<Pair<String, String>>, close: () -> Unit, started: () -> Unit) {
    val context = LocalContext.current
    ConfirmSheet(
        title = tr("Unfollow %1\$s people?", people.size),
        message = tr("They are not told. You can follow them again later.") + "\n\n" +
            tr("Mosaik unfollows them one at a time, about one every 30 seconds, and stops if Instagram limits your account. You can leave this screen."),
        confirm = tr("Unfollow"),
        // The sheet is gone once confirmed: the request runs in the app's scope.
        onConfirm = {
            app.omnichat.OmniApp.instance.scope.launch(kotlinx.coroutines.Dispatchers.Main) {
                runCatching { repo.igUnfollowMany(people.map { it.first }) }
                    .onSuccess { b -> IgUnfollows.show(context, repo.igMyId(), b); started() }
                    .onFailure { Banner.error(it.shown ?: tr("Instagram refused.")) }
            }
        },
        onDismiss = close,
    )
}

/**
 * How the account's batch of unfollows is going: how many of how many, when the next one goes,
 * and Pause, Resume or Stop; why it stopped when Instagram refused. Nothing when there is none.
 */
@Composable
internal fun IgUnfollowProgress(repo: Repo, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var login by remember(repo.igAccount) { mutableStateOf<String?>(null) }
    // The batch as the engine has it now (it may have run while this screen was closed).
    androidx.compose.runtime.LaunchedEffect(repo.igAccount) {
        runCatching { repo.igUnfollowStatus() }.onSuccess { b -> val l = repo.igMyId(); login = l; IgUnfollows.show(context, l, b) }
    }
    var dismissed by remember { mutableStateOf(false) }
    val b = login?.let { IgUnfollows.batches[it] } ?: return
    if (b.state == "idle" || (dismissed && !b.active)) return
    // The countdown to the next one, redrawn each second.
    var now by remember { mutableStateOf(System.currentTimeMillis()) }
    androidx.compose.runtime.LaunchedEffect(b.active) { while (b.active) { now = System.currentTimeMillis(); kotlinx.coroutines.delay(1_000) } }
    fun act(block: suspend () -> app.omnichat.IgUnfollowBatch) {
        scope.launch { runCatching { block() }.onSuccess { IgUnfollows.show(context, login.orEmpty(), it) } }
    }
    Column(modifier) {
        val count = b.done.size
        Text(
            when (b.state) {
                "done" -> tr("%1\$s unfollowed", count)
                "cancelled" -> tr("Stopped: %1\$s of %2\$s unfollowed", count, b.total)
                "stopped" -> tr("Stopped: %1\$s of %2\$s unfollowed", count, b.total)
                else -> tr("Unfollowing: %1\$s of %2\$s", count, b.total)
            },
            style = MaterialTheme.typography.titleSmall,
        )
        if (b.total > 0) androidx.compose.material3.LinearProgressIndicator(
            progress = { count.toFloat() / b.total }, modifier = Modifier.padding(vertical = 6.dp).fillMaxWidth(),
        )
        val secs = ((b.nextAt - now) / 1000).coerceAtLeast(0)
        val line = when (b.state) {
            "paused" -> tr("Paused")
            "waiting" -> tr("Limit reached for now: the next one at %1\$s", java.text.DateFormat.getTimeInstance(java.text.DateFormat.SHORT).format(java.util.Date(b.nextAt)))
            "running" -> if (secs > 0) tr("Next one in %1\$s s", secs) else tr("Unfollowing…")
            "stopped" -> when (b.stop) {
                "limited" -> tr("Instagram is limiting your account. Try again in a few hours.")
                "check" -> tr("Instagram wants to check your account: open Instagram.")
                else -> b.error.takeIf { it.isNotEmpty() }?.let { app.omnichat.EngineTexts.error(it, true) } ?: tr("Instagram refused.")
            }
            else -> ""
        }
        if (line.isNotEmpty()) Text(line, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(
            tr("Today: %1\$s of %2\$s · this hour: %3\$s of %4\$s", b.day, b.dayCap, b.hour, b.hourCap),
            style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Row {
            if (b.active) {
                TextButton(onClick = { act { repo.igUnfollowPause(b.state != "paused") } }) { Text(if (b.state == "paused") tr("Resume") else tr("Pause")) }
                TextButton(onClick = { act { repo.igUnfollowCancel() } }) { Text(tr("Stop"), color = MaterialTheme.colorScheme.error) }
            } else TextButton(onClick = { dismissed = true }) { Text(tr("OK")) }
        }
    }
}

// --- People who don't follow the user back ---

/** The people ticked in a "don't follow you back" list. */
internal class IgSelection {
    var on by mutableStateOf(false)
    val ids = mutableStateMapOf<String, Boolean>()
    fun clear() { on = false; ids.clear() }
}

/**
 * Above a "don't follow you back" list (Instagram has none): how many, and "Select" to
 * unfollow several at once: "Select all", then "Unfollow (n)" asks once for all of them.
 */
@Composable
internal fun IgNotBackBar(repo: Repo, people: List<Audience.Person>, sel: IgSelection, modifier: Modifier = Modifier) {
    var asking by remember { mutableStateOf(false) }
    Column(modifier) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(tr("%1\$s don't follow you back", people.size), style = MaterialTheme.typography.titleSmall, modifier = Modifier.weight(1f))
            if (sel.on) {
                TextButton(onClick = { people.forEach { sel.ids[it.id] = true } }) { Text(tr("Select all")) }
                val n = people.count { sel.ids[it.id] == true }
                Button(
                    onClick = { asking = true }, enabled = n > 0, contentPadding = ButtonDefaults.TextButtonContentPadding,
                    colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error, contentColor = MaterialTheme.colorScheme.onError),
                ) { Text(tr("Unfollow (%1\$s)", n)) }
            }
            if (people.isNotEmpty()) TextButton(onClick = { if (sel.on) sel.clear() else sel.on = true }) { Text(if (sel.on) tr("Cancel") else tr("Select")) }
        }
        IgUnfollowProgress(repo, Modifier.fillMaxWidth().padding(vertical = 4.dp))
    }
    if (asking) IgUnfollowManyDialog(repo, people.filter { sel.ids[it.id] == true }.map { it.id to it.username }, close = { asking = false }) { sel.clear() }
}

/** One person who doesn't follow back: an "Unfollow" button, or a tick box while selecting. */
@Composable
internal fun IgNotBackRow(repo: Repo, p: Audience.Person, sel: IgSelection, modifier: Modifier = Modifier, open: () -> Unit) {
    Row(modifier.clickable { if (sel.on) sel.ids[p.id] = sel.ids[p.id] != true else open() }, verticalAlignment = Alignment.CenterVertically) {
        if (sel.on) Checkbox(checked = sel.ids[p.id] == true, onCheckedChange = { sel.ids[p.id] = it })
        Avatar(repo, p.username, p.pic, "", 40.dp)
        Column(Modifier.weight(1f).padding(start = 12.dp)) {
            Text(p.username, fontWeight = FontWeight.SemiBold, maxLines = 1)
            if (p.name.isNotEmpty()) Text(p.name, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1)
        }
        if (!sel.on) IgFollowButton(repo, p.id, p.username, IgFollowState(following = true, requested = false), unfollowLabel = true)
    }
}
