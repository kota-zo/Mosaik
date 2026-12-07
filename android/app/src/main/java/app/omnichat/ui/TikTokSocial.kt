package app.omnichat.ui

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.filled.Verified
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import app.omnichat.IgProfile
import app.omnichat.Repo
import app.omnichat.TtUserRow
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

// TikTok besides its chats, laid out as Instagram's (InstagramProfile.kt): profiles with their
// videos, following them, the Following feed next to For You, and search.

/** The TikTok username among a contact's identifiers ("tiktok:name"), if any. */
fun tiktokUsername(identifiers: List<String>): String? =
    identifiers.firstOrNull { it.startsWith("tiktok:") }?.removePrefix("tiktok:")?.ifEmpty { null }

/** TikTok's red, for its Follow button. */
private val TikTokRed = Color(0xFFFE2C55)

/**
 * Whom the user followed or stopped following here, as TikTok answered: its profile pages
 * still said "not followed" right after a follow, so the answer is what counts.
 */
private object TtFollows {
    val byId = java.util.concurrent.ConcurrentHashMap<String, Boolean>()
}

/** Loads a TikTok profile by username ("" for the user's own): (profile, error). */
@Composable
private fun rememberTtProfile(repo: Repo, username: String): Pair<IgProfile?, String?> {
    val key = "tiktok/" + username
    var profile by remember(username) { mutableStateOf(IgProfileMemory.profile(key)) }
    var error by remember(username) { mutableStateOf<String?>(null) }
    LaunchedEffect(username) {
        if (profile != null) return@LaunchedEffect
        runCatching { repo.ttProfile(username) }.onSuccess { profile = it; IgProfileMemory.keep(key, it) }.onFailure { error = it.shown ?: tr("This TikTok account isn't available.") }
    }
    return profile to error
}

/** Whether the user can see the account's videos. */
private fun IgProfile.ttVisible() = me || !private || (TtFollows.byId[id] ?: followedByViewer)

/** Follow (TikTok's red) or Following (a tap stops following), as on TikTok. */
@Composable
internal fun TikTokFollowButton(repo: Repo, p: IgProfile, modifier: Modifier) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var following by remember(p.id) { mutableStateOf(TtFollows.byId[p.id] ?: p.followedByViewer) }
    var busy by remember(p.id) { mutableStateOf(false) }
    val act: () -> Unit = {
        if (!busy) {
            busy = true
            val want = !following
            scope.launch {
                runCatching { repo.ttFollow(p, want) }
                    .onSuccess {
                        following = it; TtFollows.byId[p.id] = it
                        // An unfollow can be taken back: Undo follows again (from the app's scope, the button may be gone).
                        if (!want && !it) Banner.done(tr("You no longer follow @%1\$s", p.username)) {
                            app.omnichat.OmniApp.instance.scope.launch(kotlinx.coroutines.Dispatchers.Main) {
                                runCatching { repo.ttFollow(p, true) }
                                    .onSuccess { again -> following = again; TtFollows.byId[p.id] = again }
                                    .onFailure { e -> Banner.error(e.shown ?: tr("TikTok refused.")) }
                            }
                        }
                    }
                    .onFailure { Banner.error(it.shown ?: tr("TikTok refused.")) }
                busy = false
            }
        }
    }
    if (following) FilledTonalButton(onClick = act, modifier, enabled = !busy) { Text(tr("Followed"), maxLines = 1) }
    else Button(onClick = act, modifier, enabled = !busy, colors = ButtonDefaults.buttonColors(containerColor = TikTokRed, contentColor = Color.White)) { Text(tr("Follow"), maxLines = 1) }
}

@Composable
private fun TtPrivateNotice() {
    Column(Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 40.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(tr("This account is private."), fontWeight = FontWeight.SemiBold, textAlign = TextAlign.Center)
        Text(
            tr("Follow this account to see their videos."), style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 4.dp),
        )
    }
}

/**
 * Someone's TikTok profile on its own page (from a video's author, a comment, a chat, a
 * search), or the user's own ([username] ""): photo, counts, bio, Follow, then their videos,
 * more as it scrolls; a video opens in the feed's viewer. Closes with back or a swipe.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun TikTokProfilePage(repo: Repo, username: String, close: () -> Unit) {
    val (p, error) = rememberTtProfile(repo, username)
    val nav = remember(username) { ProfileNav() }
    IgPage(close, fromRight = true, swipeRight = true) { dismiss ->
        Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = dismiss) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back")) }
                Text(p?.username?.ifEmpty { null } ?: username.ifEmpty { "TikTok" }, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, maxLines = 1)
                if (p?.verified == true) Icon(Icons.Default.Verified, contentDescription = tr("Verified"), Modifier.padding(start = 4.dp).size(18.dp), tint = Color(0xFF20D5EC))
            }
            val tabs = remember(p?.id) { p?.takeIf { it.ttVisible() }?.let { IgProfileMemory.tabs(repo, it) }.orEmpty() }
            val pager = rememberPagerState { tabs.size }
            LazyColumn(Modifier.fillMaxSize()) {
                item {
                    when {
                        p == null && error != null -> Text(error, Modifier.padding(16.dp))
                        p == null -> SkeletonProfile()
                        else -> ProfileHeader(repo, p, nav, viewPhoto = { nav.photo = it })
                    }
                }
                if (p != null && p.ttVisible()) {
                    stickyHeader { ProfileTabsRow(tabs, pager) }
                    item { ProfilePager(repo, tabs, pager, nav) }
                } else if (p != null) item { TtPrivateNotice() }
            }
        }
    }
    ProfileOverlays(repo, p, nav)
}

/** A TikTok profile inside a chat's details, as [InstagramProfileSection]. */
@Composable
fun TikTokProfileSection(repo: Repo, username: String, viewPhoto: (String) -> Unit) {
    val (p, error) = rememberTtProfile(repo, username)
    val nav = remember(username) { ProfileNav() }
    Column(Modifier.fillMaxWidth().padding(top = 8.dp)) {
        Text(tr("TikTok profile"), style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary, modifier = Modifier.padding(horizontal = 16.dp))
        when {
            p == null && error != null -> Text(error, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(16.dp))
            p == null -> SkeletonProfile()
            else -> {
                ProfileHeader(repo, p, nav, viewPhoto, identity = false)
                if (p.ttVisible()) {
                    val tabs = remember(p.id) { IgProfileMemory.tabs(repo, p) }
                    val pager = rememberPagerState { tabs.size }
                    ProfilePager(repo, tabs, pager, nav)
                } else TtPrivateNotice()
            }
        }
    }
    ProfileOverlays(repo, p, nav)
}

/**
 * TikTok's feed as in its app: Following and For You at the top (swapped with a tap), a
 * search beside them, the videos in the reels viewer.
 */
@Composable
fun TikTokFeedViewer(repo: Repo, close: () -> Unit) {
    var tab by remember { mutableStateOf("foryou") }
    val forYou = remember { ttReelsFeed(repo) }
    val following = remember { IgFeed { repo.ttFollowingFeed(it) } }
    var searching by remember { mutableStateOf(false) }
    key(tab) {
        val feed = if (tab == "following") following else forYou
        ReelsViewer(
            repo, feed, feed.posts.firstOrNull() ?: igPostOfLink("reel", "", ""),
            top = {
                listOf("following" to tr("Following"), "foryou" to tr("For You")).forEach { (k, label) ->
                    Text(
                        label, color = if (tab == k) Color.White else Color.White.copy(alpha = 0.6f),
                        style = shadowed(MaterialTheme.typography.titleMedium), fontWeight = if (tab == k) FontWeight.Bold else FontWeight.SemiBold,
                        modifier = Modifier.clickable { tab = k }.padding(horizontal = 8.dp, vertical = 6.dp),
                    )
                }
                Spacer(Modifier.weight(1f))
                IconButton(onClick = { searching = true }) { Icon(Icons.Default.Search, contentDescription = tr("Search"), tint = Color.White) }
            },
            close = close,
        )
    }
    if (searching) TikTokSearchPage(repo) { searching = false }
}

/**
 * TikTok's search: accounts or videos for what is typed (sent from tiktok.com's page, which
 * signs it). An account opens its profile; a video plays in the reels viewer with the others found.
 */
@Composable
fun TikTokSearchPage(repo: Repo, close: () -> Unit) {
    var query by remember { mutableStateOf("") }
    var asked by remember { mutableStateOf("") }
    var kind by remember { mutableStateOf("users") }
    var profileOf by remember { mutableStateOf<String?>(null) }
    val users = remember { mutableStateListOf<TtUserRow>() }
    var usersNext by remember { mutableStateOf("") }
    var loading by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var videos by remember { mutableStateOf<IgFeed?>(null) }
    val nav = remember { ProfileNav() }
    val scope = rememberCoroutineScope()
    var job by remember { mutableStateOf<Job?>(null) }

    fun loadUsers(reset: Boolean) {
        if (asked.isEmpty() || (!reset && (loading || usersNext.isEmpty()))) return
        job?.cancel()
        loading = true
        if (reset) { users.clear(); usersNext = ""; error = null }
        val q = asked
        job = scope.launch {
            try {
                val (page, more) = repo.ttSearchUsers(q, usersNext)
                val have = users.mapTo(HashSet()) { it.id }
                users.addAll(page.filter { have.add(it.id) })
                usersNext = if (page.isEmpty()) "" else more
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Throwable) {
                error = e.shown ?: tr("TikTok didn't answer. Try again.")
                usersNext = ""
            }
            loading = false
        }
    }
    fun search() {
        val q = query.trim()
        if (q.isEmpty()) return
        asked = q
        videos = IgFeed { repo.ttSearchVideos(q, it) }
        loadUsers(reset = true)
    }

    IgPage(close, fromRight = true, swipeRight = true) { dismiss ->
        Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(end = 12.dp)) {
                IconButton(onClick = dismiss) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back")) }
                OutlinedTextField(
                    value = query, onValueChange = { query = it }, singleLine = true, placeholder = { Text(tr("Search TikTok")) },
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search), keyboardActions = KeyboardActions(onSearch = { search() }),
                    trailingIcon = { IconButton(onClick = { search() }) { Icon(Icons.Default.Search, contentDescription = tr("Search")) } },
                    modifier = Modifier.weight(1f),
                )
            }
            Row(Modifier.padding(horizontal = 12.dp, vertical = 6.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                FilterChip(kind == "users", onClick = { kind = "users" }, label = { Text(tr("Accounts")) })
                FilterChip(kind == "videos", onClick = { kind = "videos" }, label = { Text(tr("Videos")) })
            }
            when {
                asked.isEmpty() -> Spacer(Modifier.height(1.dp))
                kind == "users" -> LazyColumn(Modifier.fillMaxSize()) {
                    items(users, key = { it.id }) { u ->
                        ListItem(
                            headlineContent = {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Text(u.username, maxLines = 1)
                                    if (u.verified) Icon(Icons.Default.Verified, contentDescription = tr("Verified"), Modifier.padding(start = 4.dp).size(16.dp), tint = Color(0xFF20D5EC))
                                }
                            },
                            supportingContent = {
                                Text(listOf(u.name, tr("%1\$s followers", compactCount(u.followers))).filter { it.isNotEmpty() }.joinToString(" · "), maxLines = 1)
                            },
                            leadingContent = { Avatar(repo, u.username, u.pic, "", 48.dp) },
                            modifier = Modifier.clickable { profileOf = u.username },
                        )
                    }
                    item {
                        LaunchedEffect(users.size, usersNext) { if (usersNext.isNotEmpty()) loadUsers(reset = false) }
                        // The first page: the grey outline of the list; later pages: the small wheel at its end.
                        if (loading && users.isEmpty()) SkeletonRows(rows = 8, avatar = 48.dp)
                        else Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) {
                            when {
                                loading -> CircularProgressIndicator()
                                error != null -> Text(error.orEmpty(), textAlign = TextAlign.Center)
                                users.isEmpty() -> Text(tr("No one."))
                            }
                        }
                    }
                }
                else -> videos?.let { feed ->
                    val tabs = remember(feed) { listOf(IgTab("videos", tr("Videos"), Icons.Default.Search, feed)) }
                    val pager = rememberPagerState { 1 }
                    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
                        ProfilePager(repo, tabs, pager, nav)
                        Spacer(Modifier.width(1.dp))
                    }
                }
            }
        }
    }
    nav.reels?.let { (feed, start) -> ReelsViewer(repo, feed, start) { nav.reels = null } }
    nav.post?.let { PostViewer(repo, it) { nav.post = null } }
    profileOf?.let { TikTokProfilePage(repo, it) { profileOf = null } }
}
