package app.omnichat.ui

import app.omnichat.shown
import app.omnichat.tr
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.graphics.Color
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Verified
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.produceState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.Audience
import app.omnichat.IgFollowState
import app.omnichat.IgProfile
import app.omnichat.IgUser
import app.omnichat.Repo
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * The repo Instagram screens opened here use: in an Instagram chat, one acting as the chat's
 * account ([Repo.asIgAccount]); null elsewhere (the current account).
 */
val LocalIgRepo = androidx.compose.runtime.staticCompositionLocalOf<Repo?> { null }

/** The Instagram username among a contact's identifiers ("instagram:name"), if any. */
fun instagramUsername(identifiers: List<String>): String? =
    identifiers.firstOrNull { it.startsWith("instagram:") }?.removePrefix("instagram:")?.ifEmpty { null }

/** Loads an Instagram profile by username or ID: (profile, error). */
@Composable
private fun rememberIgProfile(repo: Repo, who: String): Pair<IgProfile?, String?> {
    // By account too: another account may see a private profile, or follow it.
    val key = repo.igAccount + "/" + who
    var profile by remember(key) { mutableStateOf(IgProfileMemory.profile(key)) }
    var error by remember(key) { mutableStateOf<String?>(null) }
    LaunchedEffect(key) {
        if (profile != null) return@LaunchedEffect
        runCatching { repo.igProfile(who) }.onSuccess { profile = it; IgProfileMemory.keep(key, it) }.onFailure { error = it.shown }
    }
    return profile to error
}

/**
 * Under a profile that didn't load: "Blocked or deleted?" asks the engine, on a tap only,
 * whether the account blocked the user, the user blocked it, or it was deleted or renamed
 * (engine_ig_check.rs compares what the account and a logged-out visitor see).
 */
@Composable
internal fun IgAccountCheck(repo: Repo, username: String, userId: String = "") {
    val scope = rememberCoroutineScope()
    var busy by remember(username, userId) { mutableStateOf(false) }
    var answer by remember(username, userId) { mutableStateOf<String?>(null) }
    if (username.isEmpty() && userId.isEmpty()) return
    answer?.let { Text(it, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.padding(top = 8.dp)) }
    if (answer == null) androidx.compose.material3.TextButton(enabled = !busy, onClick = {
        busy = true
        scope.launch {
            answer = runCatching { repo.igAccountCheck(username, userId) }.fold({ igCheckText(it) }, { it.shown ?: tr("Instagram refused.") })
            busy = false
        }
    }) {
        if (busy) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp) else Text(tr("Blocked or deleted? Check"))
    }
}

/** What a check found, for the user. */
internal fun igCheckText(o: org.json.JSONObject): String = when (o.optString("verdict")) {
    "ok" -> tr("This account is on Instagram and you can see it. Try again later.")
    "you_blocked" -> tr("You blocked this account.")
    "blocked_you" -> tr("This account blocked you. It is still on Instagram.")
    "renamed" -> tr("This account is now called @%1\$s.", o.optString("username"))
    "gone" -> if (o.optBoolean("name_taken")) tr("This account was deleted or renamed: its name now belongs to another account.")
        else tr("This account was deleted, deactivated or renamed.")
    else -> if (o.optBoolean("limited")) tr("Instagram is limiting checks right now. Try again later.") else tr("Instagram didn't say. Try again later.")
}

/** Whether the account lets the user see its posts. */
private fun IgProfile.visible() = !private || followedByViewer

/**
 * An Instagram profile as on the app, inside the chat's details: the header (tap a count to
 * list followers or following), highlights, then the Posts, Reels and Tagged tabs, swiped
 * between, each loading more as it scrolls. Read-only; nothing is sent to the account.
 */
@Composable
fun InstagramProfileSection(repo: Repo, username: String, viewPhoto: (String) -> Unit) {
    val (p, error) = rememberIgProfile(repo, username)
    val nav = remember(username) { ProfileNav() }
    Column(Modifier.fillMaxWidth().padding(top = 8.dp)) {
        Text(
            tr("Instagram profile"), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary,
            modifier = Modifier.padding(horizontal = 16.dp),
        )
        when {
            p == null && error != null -> Column(Modifier.padding(16.dp)) {
                Text(error, style = MaterialTheme.typography.bodySmall)
                IgAccountCheck(repo, username)
            }
            p == null -> SkeletonProfile()
            else -> {
                ProfileHeader(repo, p, nav, viewPhoto, identity = false)
                if (p.visible()) {
                    Box(Modifier.padding(horizontal = 16.dp)) { HighlightsRow(repo, p.id) }
                    val tabs = remember(p.id, repo.igAccount) { IgProfileMemory.tabs(repo, p) }
                    val pager = rememberPagerState { tabs.size }
                    ProfileTabsRow(tabs, pager)
                    ProfilePager(repo, tabs, pager, nav)
                } else PrivateNotice()
            }
        }
    }
    ProfileOverlays(repo, p, nav)
}

@Composable
private fun PrivateNotice() {
    Column(Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 40.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(tr("This account is private."), fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        Text(
            tr("Follow this account to see their photos and videos."), style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 4.dp),
        )
    }
}

/** The pages of a followers or following list already read, shown at once when it opens again. */
private object IgFollowsMemory {
    private const val KEEP_MS = 10 * 60_000L
    private val lists = android.util.LruCache<String, Triple<Long, List<IgUser>, String>>(8)
    fun get(key: String) = lists.get(key)?.takeIf { android.os.SystemClock.elapsedRealtime() - it.first < KEEP_MS }
    fun keep(key: String, users: List<IgUser>, next: String) { lists.put(key, Triple(android.os.SystemClock.elapsedRealtime(), users, next)) }
}

/**
 * Followers or following of an Instagram account, loaded page by page as you scroll, each with
 * its follow button. A list read in the last minutes shows at once (its first page is read
 * again behind it). On the user's own lists: "Remove" for a follower, and "Don't follow you
 * back" among the people followed, to unfollow them one by one or by selection.
 */
@Composable
fun InstagramFollowsDialog(repo: Repo, profile: IgProfile, kind: String, close: () -> Unit) {
    val context = LocalContext.current
    val key = repo.igAccount + "/" + profile.id + "/" + kind
    val cached = remember(key) { IgFollowsMemory.get(key) }
    val users = remember(kind) { mutableStateListOf<IgUser>().apply { cached?.let { addAll(it.second) } } }
    var next by remember(kind) { mutableStateOf(cached?.third ?: "") }
    var done by remember(kind) { mutableStateOf(cached != null && cached.third.isEmpty()) }
    // Shown from memory: the first read puts the fresh first page before the pages kept.
    var fromMemory by remember(kind) { mutableStateOf(cached != null) }
    var loading by remember(kind) { mutableStateOf(false) }
    var error by remember(kind) { mutableStateOf<String?>(null) }
    var query by remember { mutableStateOf("") }
    var profileOf by remember { mutableStateOf<Pair<String, String>?>(null) }
    val scope = rememberCoroutineScope()
    val me by produceState("", repo.igAccount) { value = repo.igMyId() }
    val own = me.isNotEmpty() && me == profile.id
    var notBackOnly by remember(kind) { mutableStateOf(false) }
    val selection = remember { IgSelection() }
    val audience by Audience.data.collectAsState()
    val reading by Audience.progress.collectAsState()
    val audienceError by Audience.error.collectAsState()

    var job by remember { mutableStateOf<kotlinx.coroutines.Job?>(null) }
    fun loadMore(reset: Boolean = false) {
        // A new search replaces the page loading for the previous one.
        if (reset) job?.cancel() else if (loading || done) return
        loading = true
        job = scope.launch {
            try {
                val (page, more) = repo.igFollows(profile.id, kind, if (reset) "" else next, query.trim(), if (kind == "following") 100 else 25)
                if (reset) {
                    val fresh = page.mapTo(HashSet()) { it.id }
                    val kept = if (fromMemory && query.isEmpty()) users.filter { it.id !in fresh } else emptyList()
                    users.clear(); users.addAll(page); users.addAll(kept)
                    if (kept.isEmpty()) { next = more; done = more.isEmpty() || page.isEmpty() }
                } else {
                    val have = users.mapTo(HashSet()) { it.id }
                    users.addAll(page.filter { have.add(it.id) })
                    next = more
                    done = more.isEmpty() || page.isEmpty()
                }
                fromMemory = false
                error = null
                loading = false
                if (query.isEmpty()) IgFollowsMemory.keep(key, users.toList(), if (done) "" else next)
                // Whom the user follows among them (their own following: all of them).
                if (!(own && kind == "following")) IgFollows.learn(repo, page.map { it.id })
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e // replaced by a newer search: that one goes on
            } catch (e: Throwable) {
                error = e.shown
                done = true
                loading = false
            }
        }
    }
    LaunchedEffect(kind, query) {
        if (query.isNotEmpty()) delay(400)
        loadMore(reset = true)
    }
    LaunchedEffect(notBackOnly) { if (notBackOnly) runCatching { Audience.ensure(context, repo) } }

    // A page like the profile it comes from: slides in, follows the back gesture, swipe right closes.
    IgPage(close, fromRight = true, swipeRight = true) { dismiss ->
        Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = dismiss) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back")) }
                Text(
                    "@${profile.username} · " + if (kind == "followers") tr("Followers") else tr("Following"),
                    style = MaterialTheme.typography.titleMedium,
                )
            }
            if (own && kind == "following") Row(Modifier.padding(horizontal = 12.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(!notBackOnly, { notBackOnly = false; selection.clear() }, label = { Text(tr("All")) })
                FilterChip(notBackOnly, { notBackOnly = true }, label = { Text(tr("Don't follow you back")) })
            }
            if (notBackOnly) {
                val people = remember(audience) { audience.notBack.sortedBy { it.username } }
                LazyColumn(Modifier.fillMaxSize()) {
                    if (audience.at > 0) {
                        item { IgNotBackBar(repo, people, selection, Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp)) }
                        items(people, key = { it.id }) { p ->
                            IgNotBackRow(repo, p, selection, Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp)) { profileOf = p.id to p.username }
                        }
                    }
                    item {
                        Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) {
                            when {
                                reading != null -> Text(tr("Reading your followers and the people you follow… %1\$s", reading ?: 0), textAlign = TextAlign.Center)
                                audienceError.isNotEmpty() && audience.at == 0L -> Text(audienceError, textAlign = TextAlign.Center)
                                audience.at > 0 && people.isEmpty() -> Text(tr("Everyone you follow follows you back."), textAlign = TextAlign.Center)
                            }
                        }
                    }
                }
                return@IgPage
            }
            OutlinedTextField(
                value = query, onValueChange = { query = it }, singleLine = true, placeholder = { Text(tr("Search")) },
                modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp),
            )
            LazyColumn(Modifier.fillMaxSize()) {
                items(users, key = { it.id }) { u ->
                    ListItem(
                        headlineContent = {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(u.username)
                                if (u.verified) Icon(Icons.Default.Verified, contentDescription = tr("Verified"), Modifier.padding(start = 4.dp), tint = MaterialTheme.colorScheme.primary)
                            }
                        },
                        supportingContent = { if (u.fullName.isNotEmpty()) Text(u.fullName) },
                        leadingContent = { Avatar(repo, u.username, u.pic, "", 44.dp) },
                        trailingContent = {
                            when {
                                u.id == me -> {}
                                own && kind == "followers" -> Row(verticalAlignment = Alignment.CenterVertically) {
                                    if (IgFollows.removed[u.id] == true) Text(tr("Removed"), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    else {
                                        // Not followed back yet: Instagram's "Follow" next to "Remove".
                                        val st = IgFollows.states[u.id]
                                        if (st != null && !st.following && !st.requested) IgFollowButton(repo, u.id, u.username, st, followsYou = true)
                                        IgRemoveFollowerButton(repo, u.id, u.username)
                                    }
                                }
                                own && kind == "following" -> IgFollowButton(repo, u.id, u.username, IgFollowState(following = true, requested = false))
                                else -> IgFollows.states[u.id]?.let { IgFollowButton(repo, u.id, u.username, it) }
                            }
                        },
                        modifier = Modifier.clickable { profileOf = u.id to u.username },
                    )
                }
                item {
                    LaunchedEffect(users.size, done) { if (!done) loadMore() }
                    // The first page: the grey outline of the list; later pages: the small wheel at its end.
                    if (loading && users.isEmpty()) SkeletonRows(rows = 8, avatar = 44.dp)
                    else Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) {
                        when {
                            loading -> CircularProgressIndicator()
                            error != null -> Text(error ?: "", textAlign = TextAlign.Center)
                            users.isEmpty() && profile.private && !profile.followedByViewer -> Text(tr("This account is private."))
                            users.isEmpty() -> Text(tr("No one."))
                        }
                    }
                }
            }
        }
    }
    profileOf?.let { (id, name) -> InstagramProfileDialog(repo, id, name) { profileOf = null } }
}

/**
 * Someone's Instagram profile on its own page (from a follower list, a group member, a
 * story), laid out as on the app: the tabs stay under the top bar once the header scrolls
 * away. It slides in, and closes with back or a swipe right or down. [who] is the account's
 * ID or username.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun InstagramProfileDialog(repo: Repo, who: String, username: String = who, close: () -> Unit) {
    val (p, error) = rememberIgProfile(repo, who)
    val nav = remember(who) { ProfileNav() }
    IgPage(close, fromRight = true, swipeRight = true) { dismiss ->
        Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = dismiss) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back")) }
                Text(p?.username?.ifEmpty { null } ?: username, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, maxLines = 1)
                if (p?.verified == true) Icon(Icons.Default.Verified, contentDescription = tr("Verified"), Modifier.padding(start = 4.dp).size(18.dp), tint = Color(0xFF0095F6))
            }
            val list = rememberLazyListState()
            val tabs = remember(p?.id, repo.igAccount) { p?.takeIf { it.visible() }?.let { IgProfileMemory.tabs(repo, it) }.orEmpty() }
            val pager = rememberPagerState { tabs.size }
            // Another tab starts at its top, with the tabs kept in view, as on Instagram.
            LaunchedEffect(pager) {
                snapshotFlow { pager.settledPage }.collect { if (list.firstVisibleItemIndex > 2) list.scrollToItem(2) }
            }
            LazyColumn(Modifier.fillMaxSize(), state = list) {
                item {
                    when {
                        p == null && error != null -> Column(Modifier.padding(16.dp)) {
                            Text(error)
                            IgAccountCheck(repo, username.takeIf { u -> u.any { !it.isDigit() } }.orEmpty(), who.takeIf { w -> w.isNotEmpty() && w.all { it.isDigit() } }.orEmpty())
                        }
                        p == null -> SkeletonProfile()
                        else -> ProfileHeader(repo, p, nav, viewPhoto = { nav.photo = it })
                    }
                }
                if (p != null && p.visible()) {
                    item { Box(Modifier.padding(horizontal = 16.dp).animateContentSize()) { HighlightsRow(repo, p.id) } }
                    stickyHeader { ProfileTabsRow(tabs, pager) }
                    item { ProfilePager(repo, tabs, pager, nav) }
                } else if (p != null) item { PrivateNotice() }
            }
        }
    }
    ProfileOverlays(repo, p, nav)
}
