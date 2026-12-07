package app.omnichat.ui

import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.systemGestures
import androidx.compose.foundation.layout.WindowInsets
import android.content.Intent
import android.net.Uri
import android.view.TextureView
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutLinearInEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.Orientation
import androidx.compose.foundation.gestures.draggable
import androidx.compose.foundation.gestures.rememberDraggableState
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.pager.VerticalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.ChatBubbleOutline
import androidx.compose.material.icons.filled.Collections
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.filled.FavoriteBorder
import androidx.compose.material.icons.filled.GridOn
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Movie
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.PushPin
import androidx.compose.material.icons.filled.Slideshow
import androidx.compose.material.icons.filled.Verified
import androidx.compose.material.icons.outlined.AccountBox
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.nestedscroll.NestedScrollConnection
import androidx.compose.ui.input.nestedscroll.NestedScrollSource
import androidx.compose.ui.input.nestedscroll.nestedScroll
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.Velocity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import app.omnichat.IgPost
import app.omnichat.IgProfile
import app.omnichat.Repo
import app.omnichat.StatusGroup
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.max

/** Size grid tiles are decoded at: Instagram's 480 px versions, not scaled down. */
internal const val THUMB_PX = 720

internal fun compactCount(n: Long): String = when {
    n >= 1_000_000 -> "%.1fM".format(n / 1_000_000.0).replace(".0M", "M")
    n >= 10_000 -> "${n / 1000}K"
    else -> n.toString()
}

/** One tab of a profile (posts, reels, tagged), loaded a page at a time as it scrolls. */
@Stable
class IgFeed(private val fetch: suspend (next: String) -> Pair<List<IgPost>, String>) {
    val posts = mutableStateListOf<IgPost>()
    var loading by mutableStateOf(false); private set
    var done by mutableStateOf(false); private set
    var error by mutableStateOf<String?>(null); private set
    private var next = ""
    private val ids = HashSet<String>()

    // The feed's own scope, not the screen's: a screen effect that restarts (the grid's end
    // coming into view while the first page loads) used to cancel that page and, finding it
    // still marked as loading, never asked for it again. The grid stayed empty.
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    /** Posts known before the first page (a reel opened from a chat, ahead of the feed). */
    fun seed(first: List<IgPost>) {
        posts.addAll(first.filter { ids.add(it.id) })
    }

    /** Resets failure state and reloads the current page. */
    fun retry() {
        if (loading) return
        done = false
        error = null
        load()
    }

    /** Loads the next page, unless one is loading or the end was reached. */
    fun load() {
        if (loading || done) return
        loading = true
        error = null
        scope.launch {
            try {
                val (page, more) = try {
                    fetch(next)
                } catch (_: Throwable) {
                    delay(450)
                    fetch(next)
                }
                val fresh = page.filter { ids.add(it.id) }
                posts.addAll(fresh)
                next = more
                // A page with nothing new also ends it: a cursor the server ignores would loop.
                done = more.isEmpty() || fresh.isEmpty()
            } catch (e: Throwable) {
                // A later page that fails just ends the list; the first one says why and allows retry.
                if (posts.isEmpty()) error = e.shown ?: tr("Couldn't load posts") else done = true
            } finally {
                loading = false
            }
        }
    }
}

/**
 * Profiles opened in the last minutes, with what they loaded: opened again (or from another
 * chat), they show at once. A few only, and for ten minutes (their pictures' links expire).
 */
internal object IgProfileMemory {
    private const val KEEP_MS = 10 * 60_000L
    private val profiles = android.util.LruCache<String, Pair<Long, IgProfile>>(12)
    private val tabs = android.util.LruCache<String, Pair<Long, List<IgTab>>>(6)
    private fun fresh(at: Long) = android.os.SystemClock.elapsedRealtime() - at < KEEP_MS

    fun profile(who: String): IgProfile? = profiles.get(who)?.takeIf { fresh(it.first) }?.second
    fun keep(who: String, p: IgProfile) { profiles.put(who, android.os.SystemClock.elapsedRealtime() to p) }
    fun tabs(repo: Repo, p: IgProfile): List<IgTab> {
        val key = repo.igAccount + "/" + p.id
        tabs.get(key)?.takeIf { fresh(it.first) }?.let { return it.second }
        return profileTabs(repo, p).also {
            tabs.put(key, android.os.SystemClock.elapsedRealtime() to it)
            it.firstOrNull()?.feed?.load() // the posts, while the header draws
        }
    }
    fun clear() { profiles.evictAll(); tabs.evictAll() }
}

/** A tab of the profile: its key, name and icon, and its posts. */
class IgTab(val key: String, val label: String, val icon: ImageVector, val feed: IgFeed)

/** Posts, Reels (when the account has some) and Tagged, as on Instagram. */
internal fun profileTabs(repo: Repo, p: IgProfile): List<IgTab> = buildList {
    // TikTok: its videos, as its app shows them.
    if (p.network == "tiktok") {
        add(IgTab("videos", tr("Videos"), Icons.Default.GridOn, IgFeed { repo.ttVideos(p, it) }))
        return@buildList
    }
    add(IgTab("posts", tr("Posts"), Icons.Default.GridOn, IgFeed { repo.igPosts(p.username, it) }))
    if (p.reels != 0L) add(IgTab("reels", tr("Reels"), Icons.Default.Slideshow, IgFeed { repo.igProfileTab(p.id, "reels", it) }))
    add(IgTab("tagged", tr("Tagged"), Icons.Outlined.AccountBox, IgFeed { repo.igProfileTab(p.id, "tagged", it) }))
}

/** What a profile opens over itself. */
@Stable
internal class ProfileNav {
    var photo by mutableStateOf<String?>(null)
    var list by mutableStateOf<String?>(null) // "followers" | "following"
    var story by mutableStateOf(false)
    var post by mutableStateOf<IgPost?>(null)
    var reels by mutableStateOf<Pair<IgFeed, IgPost>?>(null)

    fun open(p: IgPost, feed: IgFeed) {
        if (p.kind == "reel") reels = feed to p else post = p
    }
}

@Composable
internal fun ProfileOverlays(repo: Repo, p: IgProfile?, nav: ProfileNav) {
    if (p == null) return
    if (p.network == "instagram") nav.list?.let { InstagramFollowsDialog(repo, p, it) { nav.list = null } }
    if (nav.story) {
        val group = StatusGroup("", p.id, p.fullName.ifEmpty { p.username }, p.picHd, "instagram", false, 0, emptyList())
        StoryViewer(repo, listOf(group), 0) { nav.story = false }
    }
    nav.post?.let { PostViewer(repo, it) { nav.post = null } }
    nav.reels?.let { (feed, start) -> ReelsViewer(repo, feed, start) { nav.reels = null } }
    nav.photo?.let { PhotoViewer(repo, it) { nav.photo = null } }
}

// --- Header ---

private val storyRing = Brush.linearGradient(listOf(Color(0xFFFEDA75), Color(0xFFFA7E1E), Color(0xFFD62976), Color(0xFF962FBF), Color(0xFF4F5BD5)))

/**
 * The top of a profile as on Instagram: photo (with a ring when there is a story; a tap
 * opens the story, else the photo), posts / followers / following, name, category, bio,
 * links, how you are related, then the buttons.
 */
@Composable
internal fun ProfileHeader(repo: Repo, p: IgProfile, nav: ProfileNav, viewPhoto: (String) -> Unit, identity: Boolean = true) {
    val context = LocalContext.current
    val me by androidx.compose.runtime.produceState("", repo.igAccount) { value = repo.igMyId() }
    // Followed or unfollowed here since the profile was read: its count follows.
    val follow = IgFollows.states[p.id]
    val gained = if (follow == null) 0 else (if (follow.following) 1 else 0) - (if (p.followedByViewer) 1 else 0)
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            val ring = if (p.hasStory) Modifier.border(2.5.dp, storyRing, CircleShape) else Modifier
            // In a chat's info, the photo and name are already at its top: not twice.
            if (identity) Box(
                ring.size(90.dp).padding(5.dp).clip(CircleShape).background(MaterialTheme.colorScheme.surfaceVariant)
                    .clickable { if (p.hasStory) nav.story = true else if (p.picHd.isNotEmpty()) viewPhoto(p.picHd) },
                contentAlignment = Alignment.Center,
            ) {
                val shown = p.picHd.isNotEmpty() && MediaImage(repo, p.picHd, 480, Modifier.fillMaxSize(), ContentScale.Crop, fadeIn = true)
                if (!shown) Text(p.username.take(1).uppercase(), style = MaterialTheme.typography.headlineMedium)
            }
            Row(Modifier.weight(1f), horizontalArrangement = Arrangement.SpaceEvenly) {
                // TikTok's own order: following, followers, likes (its lists aren't read here).
                if (p.network == "tiktok") {
                    Count(compactCount(p.following), tr("following")) {}
                    Count(compactCount(p.followers), tr("followers")) {}
                    Count(compactCount(p.likes), tr("likes")) {}
                } else {
                    Count(compactCount(p.posts), tr("posts")) {}
                    Count(compactCount(p.followers + gained), tr("followers")) { nav.list = "followers" }
                    Count(compactCount(p.following), tr("following")) { nav.list = "following" }
                }
            }
        }
        if (identity) Row(Modifier.padding(top = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(p.fullName.ifEmpty { p.username }, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyLarge)
            if (p.verified) Icon(Icons.Default.Verified, contentDescription = tr("Verified"), Modifier.padding(start = 4.dp).size(16.dp), tint = Color(0xFF0095F6))
        }
        if (p.category.isNotEmpty()) Text(p.category, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (p.biography.isNotEmpty()) Text(p.biography, style = MaterialTheme.typography.bodyMedium)
        (listOf(p.externalUrl) + p.links).filter { it.isNotEmpty() }.distinct().forEach { link ->
            Row(
                Modifier.clickable { Links.open(context, app.omnichat.Shield.cleanToOpen(link)) }.padding(vertical = 1.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.Default.Link, contentDescription = null, Modifier.size(16.dp), tint = Color(0xFF4F7FB8))
                Text(
                    link.removePrefix("https://").removePrefix("http://").removePrefix("www.").trimEnd('/'),
                    color = Color(0xFF4F7FB8), style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(start = 4.dp),
                )
            }
        }
        val relation = listOfNotNull(
            if (p.private) tr("Private account") else null,
            if (p.mutual > 0) tr("%1\$s mutual followers", p.mutual) else null,
            if (follow?.following ?: p.followedByViewer) tr("You follow them") else null,
            if (p.followsViewer) tr("Follows you") else null,
        ).joinToString(" · ")
        if (relation.isNotEmpty()) Text(relation, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 2.dp))
        Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            if (p.network == "tiktok") { if (!p.me) TikTokFollowButton(repo, p, Modifier.weight(1f).height(36.dp)) }
            else if (me.isNotEmpty() && me != p.id) IgFollowButton(repo, p.id, p.username, app.omnichat.IgFollowState(p.followedByViewer, p.requestedByViewer, p.followsViewer), Modifier.weight(1f))
            // Viewed without telling them: no "seen" is sent.
            if (p.hasStory) FilledTonalButton(onClick = { nav.story = true }, Modifier.weight(1f).height(36.dp)) { Text(tr("View story"), maxLines = 1) }
            if (p.picHd.isNotEmpty()) FilledTonalButton(onClick = { viewPhoto(p.picHd) }, Modifier.weight(1f).height(36.dp)) { Text(tr("View profile photo"), maxLines = 1) }
        }
    }
}

@Composable
private fun Count(value: String, label: String, onClick: () -> Unit) {
    Column(Modifier.clickable(onClick = onClick).padding(horizontal = 6.dp, vertical = 4.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Text(value, fontWeight = FontWeight.Bold, style = MaterialTheme.typography.titleMedium)
        Text(label, style = MaterialTheme.typography.bodySmall)
    }
}

// --- Tabs and grids ---

/** The tab icons, with the line under them following the pager as it is swiped. */
@Composable
internal fun ProfileTabsRow(tabs: List<IgTab>, pager: PagerState) {
    val scope = rememberCoroutineScope()
    var width by remember { mutableStateOf(0) }
    val density = LocalDensity.current
    Column(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.background).onSizeChanged { width = it.width }) {
        Row(Modifier.fillMaxWidth().height(44.dp)) {
            tabs.forEachIndexed { i, t ->
                val selected = pager.currentPage == i
                Box(Modifier.weight(1f).fillMaxSize().clickable { scope.launch { pager.animateScrollToPage(i) } }, contentAlignment = Alignment.Center) {
                    Icon(
                        t.icon, contentDescription = t.label, Modifier.size(24.dp),
                        tint = if (selected) MaterialTheme.colorScheme.onBackground else MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.6f),
                    )
                }
            }
        }
        if (tabs.isNotEmpty() && width > 0) {
            val tabPx = width.toFloat() / tabs.size
            Box(
                Modifier.width(with(density) { tabPx.toDp() }).height(1.5.dp)
                    .graphicsLayer { translationX = (pager.currentPage + pager.currentPageOffsetFraction) * tabPx }
                    .background(MaterialTheme.colorScheme.onBackground),
            )
        }
        Box(Modifier.fillMaxWidth().height(0.5.dp).background(MaterialTheme.colorScheme.outlineVariant))
    }
}

/** The tabs side by side; swipe between them. */
@Composable
internal fun ProfilePager(repo: Repo, tabs: List<IgTab>, pager: PagerState, nav: ProfileNav) {
    HorizontalPager(pager, Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top, key = { tabs[it].key }) { i ->
        TabGrid(repo, tabs[i], nav)
    }
}

/** A tab's grid, 3 columns: 3:4 tiles, 9:16 for reels. The next page loads near its end. */
@Composable
private fun TabGrid(repo: Repo, tab: IgTab, nav: ProfileNav) {
    val feed = tab.feed
    val reels = tab.key == "reels"
    // TikTok's videos: their plays on the tile, as in its app.
    val plays = reels || tab.key == "videos"
    val screen = LocalConfiguration.current
    val density = LocalDensity.current
    val screenH = with(density) { screen.screenHeightDp.dp.toPx() }
    var nearEnd by remember { mutableStateOf(false) }
    LaunchedEffect(feed, nearEnd, feed.posts.size) { if (feed.error == null && (feed.posts.isEmpty() || nearEnd)) feed.load() }
    Column(Modifier.fillMaxWidth()) {
        feed.posts.chunked(3).forEachIndexed { rowIndex, row ->
            Row(Modifier.fillMaxWidth().padding(bottom = 1.5.dp), horizontalArrangement = Arrangement.spacedBy(1.5.dp)) {
                row.forEach { p ->
                    GridTile(
                        repo = repo,
                        p = p,
                        reelsTab = plays,
                        screenH = screenH,
                        initiallyNear = rowIndex < 6,
                        modifier = Modifier.weight(1f).aspectRatio(if (reels) 9f / 16f else 3f / 4f),
                    ) { nav.open(p, feed) }
                }
                repeat(3 - row.size) { Spacer(Modifier.weight(1f)) }
            }
        }
        // Where the list ends: when it comes within a screen of the bottom, the next page loads.
        Box(Modifier.fillMaxWidth().height(1.dp).onGloballyPositioned { nearEnd = it.positionInWindow().y < screenH * 2 })
        when {
            // The first page: the grey outline of the grid; later pages: the small wheel under it.
            feed.loading && feed.posts.isEmpty() -> SkeletonGrid(columns = 3, rows = 4)
            feed.loading -> Box(Modifier.fillMaxWidth().height(64.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            feed.error != null -> Column(
                Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 28.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(
                    feed.error.orEmpty(),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    textAlign = TextAlign.Center,
                )
                IosPrimaryButton(
                    text = tr("Try again"),
                    onClick = { feed.retry() },
                    modifier = Modifier.fillMaxWidth(0.55f),
                )
            }
            feed.done && feed.posts.isEmpty() -> Text(
                when (tab.key) { "reels" -> tr("No reels yet"); "videos" -> tr("No videos yet"); "tagged" -> tr("No photos or videos of them yet"); else -> tr("No posts yet") },
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center, modifier = Modifier.fillMaxWidth().padding(vertical = 48.dp),
            )
            else -> Spacer(Modifier.height(48.dp))
        }
    }
}

/** A grid tile: the picture (decoded only while near the screen), and its marks. */
@Composable
private fun GridTile(repo: Repo, p: IgPost, reelsTab: Boolean, screenH: Float, initiallyNear: Boolean, modifier: Modifier, onClick: () -> Unit) {
    var near by remember(p.id) { mutableStateOf(initiallyNear) }
    Box(
        modifier.background(MaterialTheme.colorScheme.surfaceVariant)
            .onGloballyPositioned { c ->
                val y = c.positionInWindow().y
                near = y > -screenH && y < screenH * 2.5f
            }
            .clickable(onClick = onClick),
    ) {
        if (near) MediaImage(repo, p.thumb, THUMB_PX, Modifier.fillMaxSize(), ContentScale.Crop, fadeIn = true)
        val mark = when {
            reelsTab -> null
            p.pinned -> Icons.Default.PushPin
            p.kind == "carousel" -> Icons.Default.Collections
            p.kind == "reel" || p.kind == "video" -> Icons.Default.Movie
            else -> null
        }
        if (mark != null) ShadowIcon(mark, Modifier.align(Alignment.TopEnd).padding(6.dp).size(18.dp))
        if (reelsTab && p.plays > 0) Row(Modifier.align(Alignment.BottomStart).padding(6.dp), verticalAlignment = Alignment.CenterVertically) {
            ShadowIcon(Icons.Outlined.PlayArrow, Modifier.size(18.dp))
            Text(compactCount(p.plays), color = Color.White, style = shadowed(MaterialTheme.typography.labelMedium), fontWeight = FontWeight.SemiBold)
        }
    }
}

@Composable
internal fun shadowed(style: TextStyle) = style.copy(shadow = Shadow(Color.Black.copy(alpha = 0.6f), Offset(0f, 1f), 4f))

/** A white mark readable on light pictures too. */
@Composable
private fun ShadowIcon(icon: ImageVector, modifier: Modifier) {
    Box(modifier) {
        Icon(icon, contentDescription = null, tint = Color.Black.copy(alpha = 0.35f), modifier = Modifier.fillMaxSize().offset(y = 1.dp))
        Icon(icon, contentDescription = null, tint = Color.White, modifier = Modifier.fillMaxSize())
    }
}

// --- Full-screen pages ---

/**
 * A full-screen Instagram page (profile, post, reels). A profile ([fromRight]) is pushed from
 * the right and popped the same way, like the app's own screens; a post zooms in and out. It
 * follows the back gesture, and a pull right ([swipeRight]) or down past the start of its
 * content; the screen under it shows through as it goes.
 *
 * One thing moves the page at a time. The phone's back gesture starts on the screen's edge,
 * and until Android takes it over the page (and its pager) receives the same finger: both
 * used to move [dragX], and the cancel Android then sends made the page spring back under the
 * gesture. So a touch that starts in the edge zone never drags the page, and a back gesture
 * stops whatever else was moving it.
 */
@Composable
internal fun IgPage(close: () -> Unit, fromRight: Boolean, swipeRight: Boolean, content: @Composable (dismiss: () -> Unit) -> Unit) {
    val scope = rememberCoroutineScope()
    val appear = remember { Animatable(0f) }
    var dragX by remember { mutableFloatStateOf(0f) }
    var dragY by remember { mutableFloatStateOf(0f) }
    var size by remember { mutableStateOf(IntSize.Zero) }
    var closing by remember { mutableStateOf(false) }
    val motion = remember { PageMotion() }
    val onClose by rememberUpdatedState(close)
    LaunchedEffect(Unit) { appear.animateTo(1f, if (fromRight) tween(260, easing = FastOutSlowInEasing) else tween(220, easing = FastOutSlowInEasing)) }

    fun dismiss(velocity: Float = 0f) {
        if (closing) return
        closing = true
        motion.job?.cancel()
        motion.job = scope.launch {
            val w = max(size.width, 1).toFloat()
            val h = max(size.height, 1).toFloat()
            val start = when { dragY > 0f -> dragY / h; fromRight || dragX > 0f -> dragX / w; else -> 0f }.coerceIn(0f, 1f)
            // The rest of the way, at the speed the finger had.
            val ms = ((1f - start) * 260f / (1f + max(0f, velocity) / 4000f)).toInt().coerceIn(90, 260)
            val ease = if (start > 0.02f) LinearOutSlowInEasing else FastOutSlowInEasing
            when {
                dragY > 0f -> {
                    launch { appear.animateTo(0f, tween(ms)) }
                    animate(dragY, h, animationSpec = tween(ms, easing = ease)) { v, _ -> dragY = v }
                }
                fromRight || dragX > 0f -> animate(dragX, w, animationSpec = tween(ms, easing = ease)) { v, _ -> dragX = v }
                else -> appear.animateTo(0f, tween(180, easing = FastOutLinearInEasing))
            }
            onClose()
        }
    }

    fun settle(vx: Float, vy: Float) {
        if (closing || motion.backing || (dragX == 0f && dragY == 0f)) return
        val far = (dragX > 0f && vx > -300f && (dragX > size.width * 0.3f || vx > 1000f)) || (dragY > 0f && vy > -300f && (dragY > size.height * 0.18f || vy > 1000f))
        if (far) { dismiss(max(vx, vy)); return }
        motion.job?.cancel()
        motion.job = scope.launch {
            launch { animate(dragX, 0f, animationSpec = spring(stiffness = 500f)) { v, _ -> dragX = v } }
            animate(dragY, 0f, animationSpec = spring(stiffness = 500f)) { v, _ -> dragY = v }
        }
    }

    // Scrolls the content could not use (at its top, or at its first tab) pull the page.
    val connection = remember {
        object : NestedScrollConnection {
            private fun mine(source: NestedScrollSource) = source == NestedScrollSource.UserInput && !closing && !motion.backing && !motion.edgeTouch

            override fun onPreScroll(available: Offset, source: NestedScrollSource): Offset {
                // Held by the back gesture: nothing inside moves with it (the pager used to).
                if (source == NestedScrollSource.UserInput && (motion.backing || motion.edgeTouch) && available.x != 0f) return Offset(available.x, 0f)
                if (!mine(source)) return Offset.Zero
                if (dragX > 0f || dragY > 0f) motion.job?.cancel()
                var cx = 0f
                var cy = 0f
                if (dragX > 0f && available.x < 0f) max(0f, dragX + available.x).let { cx = it - dragX; dragX = it }
                if (dragY > 0f && available.y < 0f) max(0f, dragY + available.y).let { cy = it - dragY; dragY = it }
                return Offset(cx, cy)
            }

            override fun onPostScroll(consumed: Offset, available: Offset, source: NestedScrollSource): Offset {
                if (!mine(source)) return Offset.Zero
                var cx = 0f
                var cy = 0f
                // Once pulled one way, only that way: no diagonal drift.
                if (swipeRight && available.x > 0f && dragY == 0f) { motion.job?.cancel(); dragX += available.x; cx = available.x }
                if (available.y > 0f && dragX == 0f) { motion.job?.cancel(); dragY += available.y; cy = available.y }
                return Offset(cx, cy)
            }

            override suspend fun onPreFling(available: Velocity): Velocity {
                if (motion.backing || (dragX == 0f && dragY == 0f)) return Velocity.Zero
                settle(available.x, available.y)
                return available
            }
        }
    }

    Dialog(onDismissRequest = { dismiss() }, properties = DialogProperties(usePlatformDefaultWidth = false, dismissOnBackPress = false, decorFitsSystemWindows = false)) {
        // The page draws its own shade and motion: no platform dim or window animation.
        val view = LocalView.current
        DisposableEffect(view) {
            (view.parent as? DialogWindowProvider)?.window?.let { w ->
                w.setDimAmount(0f)
                w.setWindowAnimations(0)
                if (android.os.Build.VERSION.SDK_INT >= 29) w.isNavigationBarContrastEnforced = false
            }
            onDispose {}
        }
        // The back gesture moves the page with the finger; let go, it goes on from there;
        // cancelled, it slides back.
        androidx.activity.compose.PredictiveBackHandler(enabled = !closing) { progress ->
            motion.job?.cancel()
            motion.backing = true
            val from = dragX
            try {
                progress.collect { e ->
                    if (fromRight) dragX = max(from, e.progress * size.width * 0.9f)
                    else motion.pinch = e.progress
                }
                motion.backing = false
                dismiss()
            } catch (e: kotlin.coroutines.cancellation.CancellationException) {
                motion.backing = false
                motion.job = scope.launch {
                    launch { animate(motion.pinch, 0f, animationSpec = spring(stiffness = 500f)) { v, _ -> motion.pinch = v } }
                    launch { animate(dragY, 0f, animationSpec = spring(stiffness = 500f)) { v, _ -> dragY = v } }
                    animate(dragX, 0f, animationSpec = spring(stiffness = 500f)) { v, _ -> dragX = v }
                }
                throw e
            }
        }
        val edges = WindowInsets.systemGestures
        val density = LocalDensity.current
        val dir = androidx.compose.ui.platform.LocalLayoutDirection.current
        val horizontal = rememberDraggableState { d ->
            if (!closing && !motion.backing && !motion.edgeTouch && dragY == 0f) { motion.job?.cancel(); dragX = max(0f, dragX + d) }
        }
        Box(
            Modifier.fillMaxSize().onSizeChanged { size = it }
                .pointerInput(Unit) {
                    awaitPointerEventScope {
                        while (true) {
                            val e = awaitPointerEvent(androidx.compose.ui.input.pointer.PointerEventPass.Initial)
                            val down = e.changes.firstOrNull { it.pressed && !it.previousPressed }
                            if (down != null && e.changes.count { it.pressed } == 1) {
                                val x = down.position.x
                                motion.edgeTouch = x < edges.getLeft(density, dir) || x > size.width - edges.getRight(density, dir)
                            }
                        }
                    }
                }
                .nestedScroll(connection)
                .then(if (swipeRight) Modifier.draggable(horizontal, Orientation.Horizontal, onDragStopped = { v -> if (!motion.edgeTouch) settle(v, 0f) }) else Modifier),
        ) {
            val w = max(size.width, 1).toFloat()
            val h = max(size.height, 1).toFloat()
            Box(
                Modifier.fillMaxSize().graphicsLayer {
                    val pulled = max(dragX / w, dragY / h).coerceIn(0f, 1f)
                    alpha = appear.value * (1f - pulled) * (1f - motion.pinch * 0.5f) * (if (fromRight) 0.4f else 1f)
                }.background(Color.Black),
            )
            Box(
                Modifier.fillMaxSize().graphicsLayer {
                    val a = appear.value
                    val pulled = (dragY / h).coerceIn(0f, 1f)
                    // Hidden until measured: the first frame would show it already in place.
                    if (size == IntSize.Zero) { alpha = 0f; return@graphicsLayer }
                    translationX = dragX + if (fromRight) (1f - a) * w else 0f
                    translationY = dragY
                    val s = (if (fromRight) 1f else 0.92f + 0.08f * a) * (1f - pulled * 0.15f) * (1f - motion.pinch * 0.12f)
                    scaleX = s
                    scaleY = s
                    alpha = if (fromRight) 1f else a
                    if (motion.pinch > 0f || pulled > 0f) { clip = true; shape = RoundedCornerShape(28.dp) }
                },
            ) {
                Box(Modifier.fillMaxSize().then(if (fromRight) Modifier.background(MaterialTheme.colorScheme.background) else Modifier).systemBarsPadding()) { content { dismiss() } }
            }
        }
    }
}

/** What is moving an [IgPage] now. */
private class PageMotion {
    var job: Job? = null
    /** The phone's back gesture holds the page. */
    var backing = false
    /** The finger came down in the edge zone, which is the back gesture's. */
    var edgeTouch = false
    /** A post under the back gesture: it shrinks a little. */
    var pinch by mutableFloatStateOf(0f)
}

// --- Video ---

/**
 * An Instagram video playing in place (looped, with sound), through the stories' disk
 * cache. It shows once its first frame is drawn, so the picture under it stays until then;
 * it pauses when the app goes to the background. A player made with [play] false is ready
 * to start at once: the reels viewer makes the next one ahead that way.
 */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
@Composable
internal fun IgVideo(url: String, play: Boolean, modifier: Modifier, fit: Boolean = false) {
    val context = LocalContext.current
    var shown by remember(url) { mutableStateOf(false) }
    // fit: shown whole in its own proportions (centred), not stretched to the space.
    var ratio by remember(url) { mutableStateOf(0f) }
    val playing by rememberUpdatedState(play)
    val player = remember(url) {
        androidx.media3.exoplayer.ExoPlayer.Builder(context)
            .setMediaSourceFactory(androidx.media3.exoplayer.source.DefaultMediaSourceFactory(StoryVideoCache.factory(context)))
            .setAudioAttributes(
                androidx.media3.common.AudioAttributes.Builder()
                    .setUsage(androidx.media3.common.C.USAGE_MEDIA).setContentType(androidx.media3.common.C.AUDIO_CONTENT_TYPE_MOVIE).build(),
                true,
            )
            .build().apply {
                repeatMode = androidx.media3.common.Player.REPEAT_MODE_ONE
                setMediaItem(androidx.media3.common.MediaItem.fromUri(url))
                prepare()
            }
    }
    LaunchedEffect(player, play) { player.playWhenReady = play }
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    DisposableEffect(player, lifecycle) {
        val listener = object : androidx.media3.common.Player.Listener {
            override fun onRenderedFirstFrame() { shown = true }
            override fun onVideoSizeChanged(size: androidx.media3.common.VideoSize) {
                if (size.width > 0 && size.height > 0) ratio = size.width * size.pixelWidthHeightRatio / size.height
            }
        }
        val observer = androidx.lifecycle.LifecycleEventObserver { _, e ->
            if (e == androidx.lifecycle.Lifecycle.Event.ON_PAUSE) player.playWhenReady = false
            if (e == androidx.lifecycle.Lifecycle.Event.ON_RESUME) player.playWhenReady = playing
        }
        player.addListener(listener)
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer); player.removeListener(listener); player.release() }
    }
    // A TextureView, unlike a SurfaceView, fades and moves with the page around it.
    if (fit) Box(modifier, contentAlignment = Alignment.Center) {
        AndroidView(
            factory = { TextureView(it).also { v -> player.setVideoTextureView(v) } },
            modifier = (if (ratio > 0f) Modifier.aspectRatio(ratio) else Modifier.fillMaxSize()).graphicsLayer { alpha = if (shown && ratio > 0f) 1f else 0f },
        )
    } else AndroidView(factory = { TextureView(it).also { v -> player.setVideoTextureView(v) } }, modifier = modifier.graphicsLayer { alpha = if (shown) 1f else 0f })
}

// --- Post viewer ---

/**
 * One post as on Instagram: its photos and videos side by side, swiped one by one, with dots
 * under them and "2/5" in the corner (videos play in place while shown, a tap pauses; a pinch
 * looks closer; a double tap likes), likes, comments, caption and date. Pull down to close.
 */
@Composable
fun PostViewer(repo: Repo, tile: IgPost, close: () -> Unit) {
    // A reel opens in the reels viewer and goes on with the Reels feed, as in Instagram.
    if (tile.kind == "reel" && repo.rustEngine) {
        val feed = remember(tile.id) { igReelsFeed(repo, tile) }
        ReelsViewer(repo, feed, tile, close = close)
        return
    }
    val context = LocalContext.current
    var commenting by remember(tile.id) { mutableStateOf(false) }
    var sound by remember { mutableStateOf<app.omnichat.IgMusic?>(null) }
    var post by remember(tile.id) { mutableStateOf(tile) }
    var failed by remember(tile.id) { mutableStateOf<String?>(null) }
    var loading by remember(tile.id) { mutableStateOf(tile.partial) }
    // From the Reels or Tagged tab, or a link: read in full, replacing expired thumbs with fresh ones.
    // Otherwise (a profile's grid, a post shared in a chat) it is read again quietly for its
    // counts as they are now and whether the user liked it (a shared card doesn't say); the
    // pictures already shown stay.
    LaunchedEffect(tile.id) {
        if (tile.partial) {
            runCatching { repo.igMedia(tile.id) }
                .onSuccess { post = it.copy(thumb = it.thumb.ifEmpty { tile.thumb }) }
                .onFailure { failed = it.shown ?: tr("This post is unavailable") }
            loading = false
        } else if (tile.network == "instagram" && tile.id.isNotEmpty() && tile.id.all { it.isDigit() }) {
            runCatching { repo.igMedia(tile.id) }.onSuccess { f ->
                post = post.copy(
                    likes = f.likes, comments = f.comments, liked = f.liked, reposts = f.reposts, repostId = f.repostId,
                    commentsOff = f.commentsOff, countsHidden = f.countsHidden, plays = f.plays,
                    owner = post.owner.ifEmpty { f.owner }, ownerPic = post.ownerPic.ifEmpty { f.ownerPic },
                    caption = post.caption.ifEmpty { f.caption }, ts = if (post.ts > 0) post.ts else f.ts, music = post.music ?: f.music,
                    // A shared card's slides come without their sizes: the post's own have them.
                    carousel = if (f.carousel.size == post.carousel.size && post.carousel.any { it.w == 0 }) f.carousel else post.carousel,
                )
            }
        }
    }
    val media = post.media
    val pager = rememberPagerState { media.size }
    var paused by remember { mutableStateOf(false) }
    var expanded by remember { mutableStateOf(false) }
    var burst by remember { mutableIntStateOf(0) }
    val scope = rememberCoroutineScope()
    val screenH = LocalConfiguration.current.screenHeightDp.dp
    LaunchedEffect(pager.currentPage) { paused = false }
    IgPage(close, fromRight = false, swipeRight = false) { dismiss ->
        Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth().padding(end = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = dismiss) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back"), tint = Color.White) }
                if (post.owner.isNotEmpty()) {
                    Avatar(repo, post.owner, post.ownerPic, "", 32.dp)
                    Column(Modifier.padding(start = 10.dp).weight(1f)) {
                        Text(post.owner, color = Color.White, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        post.music?.let { m -> MusicLine(m) { paused = true; sound = m } }
                    }
                } else Spacer(Modifier.weight(1f))
                if (!post.partial) IgSaveButton(repo, post, pager.currentPage)
                IconButton(onClick = { Links.open(context, post.url) }) {
                    Icon(Icons.AutoMirrored.Filled.OpenInNew, contentDescription = tr("Open on Instagram"), tint = Color.White)
                }
                IgOwnPostMenu(repo, post) { dismiss() }
            }
            // Centred when it fits, scrolling when the caption is long.
            BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
                val viewport = maxHeight
                Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
                    Column(Modifier.fillMaxWidth().heightIn(min = viewport)) {
                        // The post keeps its first picture's shape, as on Instagram, within most of the screen.
                        val ratio = media.first().ratio.coerceIn(0.5f, 1.91f)
                        val width = LocalConfiguration.current.screenWidthDp.dp
                        // Its true shape may come with the full post: the picture eases to it.
                        val height by androidx.compose.animation.core.animateDpAsState(minOf(width / ratio, screenH * 0.72f), label = "post height")
                        // Placed by its own height only: likes and caption arriving below
                        // (the post read in full after opening) never move it.
                        Spacer(Modifier.height(((viewport - height) / 2 - 48.dp).coerceAtLeast(0.dp)))
                        // Not read (offline, gone): the picture known from the card stays, with
                        // the reason under it; with no picture, the reason alone.
                        if (post.partial && post.image.isEmpty()) Box(Modifier.fillMaxWidth().height(height), contentAlignment = Alignment.Center) {
                            if (failed == null) CircularProgressIndicator(color = Color.White)
                            else Text(failed.orEmpty(), color = Color.White, textAlign = TextAlign.Center, modifier = Modifier.padding(24.dp))
                        } else Box(Modifier.fillMaxWidth().height(height), contentAlignment = Alignment.Center) {
                            // Swiped one finger at a time; pinching only peeks (see pinchPeek),
                            // so nothing zoomed ever holds the swipes. A tap pauses a video, a
                            // double tap likes, with the heart over it, as on Instagram.
                            HorizontalPager(pager, Modifier.fillMaxSize(), beyondViewportPageCount = 1) { i ->
                                val m = media[i]
                                Box(
                                    Modifier.fillMaxSize().pointerInput(post.id, m.video.isEmpty()) {
                                        detectTapGestures(
                                            onTap = { if (m.video.isNotEmpty()) paused = !paused },
                                            onDoubleTap = {
                                                if (!post.partial) { burst++; IgPostState.of(post).setLiked(repo, scope, context, post.id, true) }
                                            },
                                        )
                                    },
                                    contentAlignment = Alignment.Center,
                                ) {
                                    if (m.video.isEmpty()) {
                                        Box(Modifier.fillMaxSize().pinchPeek(), contentAlignment = Alignment.Center) {
                                            val thumbOk = m.thumb.isNotEmpty() && MediaImage(repo, m.thumb, THUMB_PX, Modifier.fillMaxSize(), ContentScale.Fit)
                                            val fullOk = m.image.isNotEmpty() && MediaImage(repo, m.image, 1440, Modifier.fillMaxSize(), ContentScale.Fit, fadeIn = true)
                                            if (!thumbOk && !fullOk) {
                                                if (loading) CircularProgressIndicator(color = Color.White)
                                                else failed?.let { Text(it, color = Color.White, textAlign = TextAlign.Center, modifier = Modifier.padding(24.dp)) }
                                            }
                                        }
                                    } else {
                                        MediaImage(repo, m.thumb, THUMB_PX, Modifier.fillMaxSize(), ContentScale.Fit)
                                        // Plays only while it is the page shown: swiped away, it stops.
                                        IgVideo(m.video, play = pager.currentPage == i && !paused, Modifier.aspectRatio(m.ratio))
                                        if (paused && pager.currentPage == i) PlayMark()
                                    }
                                }
                            }
                            LikeBurst(burst)
                            // Which one of how many, in the corner, as on Instagram.
                            if (media.size > 1) Text(
                                "${pager.currentPage + 1}/${media.size}", color = Color.White, style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.SemiBold,
                                modifier = Modifier.align(Alignment.TopEnd).padding(10.dp).clip(RoundedCornerShape(12.dp))
                                    .background(Color.Black.copy(alpha = 0.55f)).padding(horizontal = 8.dp, vertical = 3.dp),
                            )
                        }
                        if (failed != null && post.image.isNotEmpty()) Text(
                            failed.orEmpty(), color = Color.White.copy(alpha = 0.7f), style = MaterialTheme.typography.bodySmall,
                            textAlign = TextAlign.Center, modifier = Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 8.dp),
                        )
                        if (media.size > 1) Row(Modifier.fillMaxWidth().padding(top = 10.dp), horizontalArrangement = Arrangement.Center) {
                            media.indices.forEach { i ->
                                Box(
                                    Modifier.padding(horizontal = 2.dp).size(6.dp).clip(CircleShape)
                                        .background(if (i == pager.currentPage) Color(0xFF0095F6) else Color.White.copy(alpha = 0.35f)),
                                )
                            }
                        }
                        // Like, comment and repost once the post is read (a link alone doesn't give its ID).
                        androidx.compose.animation.AnimatedVisibility(!post.partial, enter = androidx.compose.animation.fadeIn(), exit = androidx.compose.animation.ExitTransition.None) {
                            Row(Modifier.padding(horizontal = 8.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                                IgActions(repo, post, vertical = false) { commenting = true }
                                if (post.plays > 0) {
                                    Icon(Icons.Default.PlayArrow, contentDescription = tr("Plays"), tint = Color.White, modifier = Modifier.padding(start = 10.dp).size(22.dp))
                                    Text(compactCount(post.plays), color = Color.White, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 4.dp))
                                }
                            }
                        }
                        if (post.caption.isNotEmpty()) Text(
                            buildAnnotatedString {
                                if (post.owner.isNotEmpty()) { pushStyle(SpanStyle(fontWeight = FontWeight.SemiBold)); append(post.owner); pop(); append(" ") }
                                append(post.caption)
                            },
                            color = Color.White, style = MaterialTheme.typography.bodyMedium,
                            maxLines = if (expanded) Int.MAX_VALUE else 3, overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(horizontal = 14.dp).clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) { expanded = !expanded },
                        )
                        if (post.ts > 0) Text(
                            formatTime(post.ts), color = Color.White.copy(alpha = 0.6f), style = MaterialTheme.typography.labelSmall,
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                        )
                    }
                }
            }
        }
    }
    if (commenting) IgCommentsSheet(repo, post) { commenting = false }
    sound?.let { IgAudioScreen(repo, it) { sound = null; paused = false } }
    // A photo post with a song plays it, as in the app.
    post.music?.takeIf { post.media.all { it.video.isEmpty() } }?.let { m -> IgSoundPlayer(m.audio, sound == null && !paused, m.startMs, m.snippetMs) }
}

/**
 * Saves the post to the phone (Premium, as saving a story): the photo or video shown, and for
 * a carousel "Save all", every one of its photos and videos in their best version, into the
 * same gallery folder.
 */
@Composable
private fun IgSaveButton(repo: Repo, post: IgPost, page: Int) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var menu by remember { mutableStateOf(false) }
    var busy by remember(post.id) { mutableStateOf(false) }
    val media = post.media
    fun save(items: List<app.omnichat.IgMedia>) {
        if (!Upsell.has(Upsell.Perk.SAVE_MEDIA)) { Upsell.ask(Upsell.Perk.SAVE_MEDIA); return }
        busy = true
        scope.launch {
            runCatching { repo.saveIgMedia(context, items, "instagram-${post.code.ifEmpty { post.id }}") }
                .onSuccess { n -> Banner.done(if (n > 1) tr("%1\$s saved to your phone", n) else tr("Saved to your phone")) }
                .onFailure { Banner.error(it.shown ?: tr("This post is unavailable")) }
            busy = false
        }
    }
    Box {
        IconButton(enabled = !busy, onClick = { if (media.size > 1) menu = true else save(media) }) {
            if (busy) CircularProgressIndicator(Modifier.size(18.dp), color = Color.White, strokeWidth = 2.dp)
            else Icon(Icons.Default.Download, contentDescription = tr("Save to phone"), tint = Color.White)
        }
        androidx.compose.material3.DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            androidx.compose.material3.DropdownMenuItem(text = { Text(tr("Save this one")) }, onClick = { menu = false; save(listOfNotNull(media.getOrNull(page))) })
            androidx.compose.material3.DropdownMenuItem(text = { Text(tr("Save all (%1\$s)", media.size)) }, onClick = { menu = false; save(media) })
        }
    }
}

@Composable
private fun PlayMark() {
    Box(Modifier.size(64.dp).clip(CircleShape).background(Color.Black.copy(alpha = 0.45f)), contentAlignment = Alignment.Center) {
        Icon(Icons.Default.PlayArrow, contentDescription = tr("Play"), tint = Color.White, modifier = Modifier.size(40.dp))
    }
}

// --- Reels viewer ---

/**
 * Reels one above the other, as in Instagram's reels: swipe up for the next, the current
 * one plays with sound, a tap pauses it, the next one is ready ahead. More load near the
 * end; pull down on the first to close.
 */
@Composable
fun ReelsViewer(repo: Repo, feed: IgFeed, start: IgPost, top: (@Composable androidx.compose.foundation.layout.RowScope.() -> Unit)? = null, close: () -> Unit) {
    val context = LocalContext.current
    val reels by remember(feed) { derivedStateOf { feed.posts.filter { it.kind == "reel" } } }
    // Reels read in full (the tabs give only their tile), by ID.
    val full = remember { mutableStateMapOf<String, IgPost>() }
    val first = remember { reels.indexOfFirst { it.id == start.id }.coerceAtLeast(0) }
    val pager = rememberPagerState(initialPage = first) { reels.size }
    var paused by remember { mutableStateOf(false) }
    var commenting by remember { mutableStateOf<IgPost?>(null) }
    var sound by remember { mutableStateOf<app.omnichat.IgMusic?>(null) }
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    val view = LocalView.current
    DisposableEffect(view) { view.keepScreenOn = true; onDispose { view.keepScreenOn = false } }
    LaunchedEffect(pager.currentPage) {
        paused = false
        reels.drop(pager.currentPage + 1).take(2).mapNotNull { (full[it.id] ?: it).video.ifEmpty { null } }.forEach { StoryVideoCache.prefetch(context, it) }
    }
    LaunchedEffect(pager.currentPage, reels.size, feed.posts.size) { if (pager.currentPage >= reels.size - 3) feed.load() }
    IgPage(close, fromRight = false, swipeRight = false) { dismiss ->
        Box(Modifier.fillMaxSize()) {
            VerticalPager(pager, Modifier.fillMaxSize(), beyondViewportPageCount = 1, key = { reels[it].id }) { i ->
                val tile = reels[i]
                val p = full[tile.id] ?: tile
                // The page next to the current one is made ahead, so its reel is read early.
                LaunchedEffect(tile.id) {
                    if (tile.partial && full[tile.id] == null) runCatching { repo.igMedia(tile.id) }.onSuccess { full[tile.id] = it.copy(thumb = tile.thumb) }
                }
                val current = pager.currentPage == i
                var burst by remember { mutableIntStateOf(0) }
                // A tap pauses; a double tap likes, with the heart over it, as on Instagram.
                Box(
                    Modifier.fillMaxSize().pointerInput(p.id) {
                        detectTapGestures(
                            onTap = { paused = !paused },
                            onDoubleTap = { burst++; IgPostState.of(p).setLiked(repo, scope, context, p.id, true) },
                        )
                    },
                    contentAlignment = Alignment.Center,
                ) {
                    MediaImage(repo, p.thumb, THUMB_PX, Modifier.fillMaxSize(), ContentScale.Fit)
                    if (p.video.isNotEmpty()) IgVideo(p.video, play = current && !paused, Modifier.aspectRatio(p.media.first().ratio))
                    else if (current) CircularProgressIndicator(color = Color.White)
                    if (current && paused) PlayMark()
                    LikeBurst(burst)
                    ReelInfo(repo, p, Modifier.align(Alignment.BottomStart), openSound = { paused = true; sound = it }, deleted = { feed.posts.removeAll { it.id == tile.id } }) { commenting = p }
                }
            }
            // The feed's first page on its way, or why it didn't come.
            if (reels.isEmpty()) Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                val why = feed.error
                // An empty feed (TikTok's Following, when the accounts followed posted nothing lately).
                if (why == null && feed.done) Text(tr("No videos here yet."), color = Color.White, textAlign = TextAlign.Center, modifier = Modifier.padding(24.dp))
                else if (why == null) CircularProgressIndicator(color = Color.White)
                else Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(why, color = Color.White, textAlign = TextAlign.Center, modifier = Modifier.padding(24.dp))
                    FilledTonalButton(onClick = { feed.retry() }) { Text(tr("Try again")) }
                }
            }
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = dismiss) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back"), tint = Color.White) }
                if (top != null) top()
                else Text(if (start.network == "tiktok" || reels.firstOrNull()?.network == "tiktok") tr("For You") else tr("Reels"), color = Color.White, style = shadowed(MaterialTheme.typography.titleMedium), fontWeight = FontWeight.Bold)
            }
        }
    }
    commenting?.let { IgCommentsSheet(repo, it) { commenting = null } }
    sound?.let { IgAudioScreen(repo, it) { sound = null; paused = false } }
}

/** The bottom of a reel: author and caption on the left, counts on the right, on a shade. */
@Composable
private fun ReelInfo(repo: Repo, p: IgPost, modifier: Modifier, openSound: (app.omnichat.IgMusic) -> Unit, deleted: () -> Unit = {}, openComments: () -> Unit) {
    var expanded by remember(p.id) { mutableStateOf(false) }
    Row(
        modifier.fillMaxWidth().background(Brush.verticalGradient(listOf(Color.Transparent, Color.Black.copy(alpha = 0.55f))))
            .padding(start = 14.dp, end = 10.dp, top = 40.dp, bottom = 20.dp),
        verticalAlignment = Alignment.Bottom,
    ) {
        Column(Modifier.weight(1f)) {
            // A TikTok author's name opens their profile.
            var profileOf by remember(p.id) { mutableStateOf(false) }
            if (profileOf) TikTokProfilePage(repo, p.owner) { profileOf = false }
            if (p.owner.isNotEmpty()) Row(
                Modifier.then(if (p.network == "tiktok") Modifier.clickable { profileOf = true } else Modifier),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Avatar(repo, p.owner, p.ownerPic, "", 32.dp)
                Text(p.owner, color = Color.White, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(start = 8.dp))
            }
            if (p.caption.isNotEmpty()) Text(
                p.caption, color = Color.White, style = shadowed(MaterialTheme.typography.bodyMedium),
                maxLines = if (expanded) 12 else 2, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(top = 8.dp).animateContentSize()
                    .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) { expanded = !expanded },
            )
            p.music?.let { m -> MusicLine(m, Modifier.padding(top = 6.dp)) { openSound(m) } }
        }
        // The tile alone (not read yet) has no ID to act on: its counts only, until then.
        if (p.partial) Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(14.dp)) {
            if (!p.countsHidden) ReelCount(Icons.Default.FavoriteBorder, p.likes, tr("Likes"))
            ReelCount(Icons.Default.ChatBubbleOutline, p.comments, tr("Comments"))
        } else Column(horizontalAlignment = Alignment.CenterHorizontally) {
            IgActions(repo, p, vertical = true, openComments = openComments)
            IgOwnPostMenu(repo, p, deleted = deleted)
        }
    }
}

@Composable
private fun ReelCount(icon: ImageVector, n: Long, label: String, tint: Color = Color.White) {
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        Icon(icon, contentDescription = label, tint = tint, modifier = Modifier.size(28.dp))
        Text(compactCount(n), color = Color.White, style = shadowed(MaterialTheme.typography.labelMedium), fontWeight = FontWeight.SemiBold)
    }
}
