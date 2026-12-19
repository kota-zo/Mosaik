package app.omnichat.ui

import app.omnichat.shown
import app.omnichat.tr
import android.widget.VideoView
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Download
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.filled.FavoriteBorder
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.window.DialogWindowProvider
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.Prefs
import app.omnichat.Repo
import app.omnichat.StatusGroup
import app.omnichat.StatusItem
import kotlinx.coroutines.delay
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.flow.collectLatest

/** Row of contacts with statuses from the last 24 hours, at the top of the inbox. */
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun StoriesRow(repo: Repo, groups: List<StatusGroup>, add: (() -> Unit)? = null, bigAdd: Boolean = false, open: (Int) -> Unit) {
    LazyRow(
        Modifier.fillMaxWidth().padding(vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 12.dp),
    ) {
        // "Your story" with a "+": a story posted to the chosen accounts.
        if (add != null) item(key = "add-story") { AddStoryBubble(bigAdd, add) }
        items(groups.size, key = { groups[it].network + groups[it].roomId + groups[it].sender }) { i ->
            val g = groups[i]
            val scope = rememberCoroutineScope()
            val context = LocalContext.current
            // Watched here in ghost mode: a ghost on the ring; a long press tells Instagram.
            var hereOnly by remember(g.sender, g.seenHereOnly) { mutableStateOf(g.seenHereOnly) }
            var menu by remember { mutableStateOf(false) }
            Column(
                Modifier.animateItem(fadeInSpec = null, fadeOutSpec = null).width(if (g.network == "instagram") 80.dp else 64.dp)
                    .combinedClickable(interactionSource = null, indication = null, onClick = { open(i) }, onLongClick = { if (hereOnly && g.network == "instagram") menu = true }),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                androidx.compose.material3.DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    androidx.compose.material3.DropdownMenuItem(
                        text = { Text(tr("Mark as seen on Instagram")) },
                        onClick = {
                            menu = false
                            scope.launch {
                                runCatching { repo.asIgAccount(g.account).igStorySendSeen(g.sender) }
                                    .onSuccess { hereOnly = false }
                                    .onFailure { Banner.error(it.shown ?: "") }
                            }
                        },
                    )
                }
                // Unseen: Instagram's gradient ring, or the network's colour; seen: a thin grey one.
                val ring: androidx.compose.ui.graphics.Brush = when {
                    g.allSeen -> androidx.compose.ui.graphics.SolidColor(MaterialTheme.colorScheme.outlineVariant)
                    g.closeFriends -> androidx.compose.ui.graphics.SolidColor(Color(0xFF1BB841)) // close friends: green
                    g.network == "instagram" -> androidx.compose.ui.graphics.Brush.linearGradient(
                        listOf(Color(0xFFFEDA75), Color(0xFFFA7E1E), Color(0xFFD62976), Color(0xFF962FBF), Color(0xFF4F5BD5)),
                    )
                    g.network == "snapchat" -> androidx.compose.ui.graphics.SolidColor(Color(0xFF8B5CF6)) // Snapchat's friends' story ring
                    else -> androidx.compose.ui.graphics.SolidColor(LocalSkin.current.accent)
                }
                val big = g.network == "instagram"
                val ringWidth by androidx.compose.animation.core.animateDpAsState(if (g.allSeen) 1.5.dp else 2.5.dp, label = "ring")
                Box(
                    Modifier.size(if (big) 76.dp else 60.dp).border(ringWidth, ring, CircleShape).padding(4.dp),
                ) {
                    Avatar(repo, g.senderName, g.avatar, "", if (big) 68.dp else 52.dp)
                    if (hereOnly) Text("👻", fontSize = 14.sp, modifier = Modifier.align(Alignment.BottomEnd))
                }
                Text(
                    g.senderName.substringBefore(' ').ifEmpty { "?" },
                    style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

private const val IMAGE_MS = 5000L

/**
 * Full-screen status viewer: tap right for next, left for previous, swipes through
 * contacts in order. Each status shown is marked seen in the app, and on WhatsApp
 * too unless the user turned that off (Accounts → statuses).
 */
/** Story IDs come as "media" or "media_owner": the media part decides. */
private fun sameStory(a: String, b: String) = a.substringBefore('_') == b.substringBefore('_')

@Composable
fun StoryViewer(repo: Repo, groups: List<StatusGroup>, start: Int, startItem: String? = null, fallbackImage: String = "", gone: Boolean = false, close: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    // Watching stories and statuses touches nothing for a while: the screen stays on, as in
    // Instagram and WhatsApp (reported: it turned off mid-story).
    val storyView = androidx.compose.ui.platform.LocalView.current
    androidx.compose.runtime.DisposableEffect(storyView) { storyView.keepScreenOn = true; onDispose { storyView.keepScreenOn = false } }
    var groupIndex by remember { mutableIntStateOf(start) }
    // As in Instagram: opened on an unseen story, only unseen stories are shown (each account
    // from its first unseen one, accounts already watched skipped); opened on a watched one
    // (or a highlight), everything from there on is shown from its first item.
    val isHighlight = groups.getOrNull(start)?.sender?.startsWith("highlight:") == true
    val unseenMode = remember(groups, start) { startItem == null && !isHighlight && groups.getOrNull(start)?.allSeen == false }
    fun entryOf(list: List<StatusItem>?): Int = if (unseenMode) list?.indexOfFirst { !it.seen }?.takeIf { it >= 0 } ?: 0 else 0
    // Photos and text: how far the story's 5 seconds went. Videos: how far the video played.
    val progress = remember { Animatable(0f) }
    var videoProgress by remember { mutableFloatStateOf(0f) }
    // Stopped by the viewer itself: a reply being typed, the profile or a post opened over it.
    var paused by remember { mutableStateOf(false) }
    var storySound by remember { mutableStateOf<app.omnichat.IgMusic?>(null) }
    // A finger held on the story: it stops, and after a moment the bars and the name fade out so
    // the picture shows whole, as in Instagram. Let go, it goes on from there.
    var holding by remember { mutableStateOf(false) }
    var chromeHidden by remember { mutableStateOf(false) }
    // Pulled down (to close).
    var dragging by remember { mutableStateOf(false) }
    // The app left (a link opened in the browser, the home button): stopped until it is back.
    var away by remember { mutableStateOf(false) }
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    androidx.compose.runtime.DisposableEffect(lifecycle) {
        val observer = androidx.lifecycle.LifecycleEventObserver { _, e ->
            if (e == androidx.lifecycle.Lifecycle.Event.ON_PAUSE) away = true
            if (e == androidx.lifecycle.Lifecycle.Event.ON_RESUME) away = false
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    var reply by remember { mutableStateOf("") }
    var note by remember { mutableStateOf<String?>(null) }
    var profile by remember { mutableStateOf<StatusGroup?>(null) }
    var openedPost by remember { mutableStateOf<app.omnichat.IgPost?>(null) }
    var mentionProfile by remember { mutableStateOf<String?>(null) }
    // Instagram stories are fetched when their account is reached (the tray has no media).
    val loaded = remember { mutableStateMapOf<Int, List<StatusItem>>() }
    fun itemsOf(i: Int): List<StatusItem>? = loaded[i] ?: groups.getOrNull(i)?.let { g ->
        g.items.takeIf { it.isNotEmpty() || g.network != "instagram" } ?: repo.igCachedStories(g.sender)
    }
    var itemIndex by remember {
        mutableIntStateOf(itemsOf(start).let { list -> startItem?.let { id -> list?.indexOfFirst { sameStory(it.id, id) }?.takeIf { it >= 0 } } ?: entryOf(list) })
    }

    // Started on unseen stories: stop after the last unseen one, as the apps do.
    val lastGroup = remember(groups, start) {
        if (groups.getOrNull(start)?.allSeen == false) (start until groups.size).lastOrNull { !groups[it].allSeen } ?: start
        else groups.lastIndex
    }
    val liked = remember { mutableStateMapOf<String, Boolean>() }
    // The people swiped through, in order. Opened on unseen stories, those after it whose
    // stories were all watched are skipped.
    val pages = remember(groups, start) { (0..lastGroup).filter { it <= start || !unseenMode || !groups[it].allSeen } }

    val group = groups.getOrNull(groupIndex) ?: run { close(); return }
    val items = itemsOf(groupIndex)
    val safeItemIndex = if (items != null && items.isNotEmpty()) itemIndex.coerceIn(0, items.lastIndex) else 0
    val item = items?.getOrNull(safeItemIndex)
    if (items != null && items.isEmpty() && group.network != "instagram") { close(); return }
    LaunchedEffect(groupIndex, items?.size) {
        if (items != null && items.isNotEmpty() && itemIndex != safeItemIndex) {
            itemIndex = safeItemIndex
        }
    }

    fun nextGroup(from: Int): Int? = pages.getOrNull(pages.indexOf(from) + 1)
    fun prevGroup(from: Int): Int? = pages.indexOf(from).takeIf { it > 0 }?.let { pages[it - 1] }

    val pager = rememberPagerState(initialPage = pages.indexOf(start).coerceAtLeast(0)) { pages.size }
    // Moving back from someone's first story opens the previous person on their last one.
    var prevJumpLast by remember { mutableStateOf(false) }
    // The same, for a person whose stories are still being fetched when their page lands.
    var enterAtLast by remember { mutableStateOf(false) }
    // Bumped to play the current story again from its start.
    var restart by remember { mutableIntStateOf(0) }
    // Guards rapid double-taps from queueing overlapping page transitions.
    var scrollJob by remember { mutableStateOf<kotlinx.coroutines.Job?>(null) }

    fun next() {
        if (pager.isScrollInProgress || scrollJob?.isActive == true) return
        val currentItems = itemsOf(groupIndex) ?: return
        val idx = itemIndex.coerceIn(0, (currentItems.size - 1).coerceAtLeast(0))
        if (idx + 1 < currentItems.size) {
            itemIndex = idx + 1
        } else if (pager.currentPage + 1 < pages.size) {
            prevJumpLast = false
            scrollJob = scope.launch { pager.animateScrollToPage(pager.currentPage + 1, animationSpec = tween(260)) }
        } else {
            close()
        }
    }

    fun previous() {
        if (pager.isScrollInProgress || scrollJob?.isActive == true) return
        val currentItems = itemsOf(groupIndex) ?: return
        val idx = itemIndex.coerceIn(0, (currentItems.size - 1).coerceAtLeast(0))
        if (idx > 0) {
            itemIndex = idx - 1
        } else if (pager.currentPage > 0) {
            prevJumpLast = true
            scrollJob = scope.launch { pager.animateScrollToPage(pager.currentPage - 1, animationSpec = tween(260)) }
        } else {
            // The very first story: it starts over, as in Instagram.
            if (currentItems.isNotEmpty()) restart++
        }
    }
    // Effects and gesture handlers started once read the latest callbacks via State.value.
    val latestNextState = androidx.compose.runtime.rememberUpdatedState(::next)
    val latestPreviousState = androidx.compose.runtime.rememberUpdatedState(::previous)

    // Single source of truth: pager.settledPage moves groupIndex once the page lands, so taps
    // and swipes never fight over the page.
    LaunchedEffect(pager) {
        snapshotFlow { pager.settledPage }.collect { p ->
            val g = pages.getOrNull(p) ?: return@collect
            if (g != groupIndex) {
                groupIndex = g
                val targetList = itemsOf(g)
                itemIndex = if (prevJumpLast) ((targetList?.size ?: 1) - 1).coerceAtLeast(0) else entryOf(targetList)
                enterAtLast = prevJumpLast
            }
            prevJumpLast = false
        }
    }
    val held = paused || holding || dragging || away || pager.isScrollInProgress

    // Instagram stories of an account, fetched once; the next accounts are fetched ahead
    // while the current one plays, as the Instagram app does, so moving on is instant.
    // Accounts are fetched by five in one request (the current one and the next ones on the way).
    val fetching = remember { mutableMapOf<Int, kotlinx.coroutines.Deferred<Result<List<StatusItem>>>>() }
    fun fetch(i: Int): kotlinx.coroutines.Deferred<Result<List<StatusItem>>>? {
        if (itemsOf(i) != null) return null
        fetching[i]?.let { return it }
        groups.getOrNull(i) ?: return null
        val batch = listOf(i) + if (groups[i].sender.startsWith("highlight:")) emptyList() else generateSequence(nextGroup(i)) { nextGroup(it) }
            .filter { itemsOf(it) == null && it !in fetching && groups[it].network == "instagram" && !groups[it].sender.startsWith("highlight:") }
            .take(4).toList()
        val all = scope.async { runCatching { repo.igStoryItemsOf(batch.map { groups[it].sender }) } }
        for (k in batch) fetching[k] = scope.async {
            all.await().map { it[groups[k].sender].orEmpty() }.also { r ->
                if (r.isFailure) fetching.remove(k)
                else r.getOrNull()?.takeIf { it.isNotEmpty() || k == i }?.let { loaded[k] = it }
            }
        }
        return fetching[i]
    }
    LaunchedEffect(groupIndex) {
        val opened = groupIndex == start && startItem != null
        if (opened && gone) {
            // Expired (stories last a day): shown as the chat kept it, never the account's current ones.
            loaded[groupIndex] = emptyList()
            note = tr("This story is no longer available.")
            return@LaunchedEffect
        }
        val pending = fetch(groupIndex)
        nextGroup(groupIndex)?.let { fetch(it) }
        prevGroup(groupIndex)?.let { fetch(it) }
        // Already known stories (cached) count too: the story opened from a chat is looked up in them.
        if (pending == null && !opened) {
            val existing = itemsOf(groupIndex)
            if (enterAtLast && existing != null) {
                itemIndex = (existing.size - 1).coerceAtLeast(0)
                enterAtLast = false
            }
            if (existing != null && existing.isEmpty()) {
                note = tr("This story is no longer available.")
            }
            return@LaunchedEffect
        }
        val back = enterAtLast
        enterAtLast = false
        val list = pending?.await() ?: Result.success(itemsOf(groupIndex).orEmpty())
        var got = list.getOrDefault(emptyList())
        itemIndex = if (back) (got.size - 1).coerceAtLeast(0) else entryOf(got)
        if (opened) {
            // Opened from a reply or a share: that story only. Gone, it is shown as the chat
            // kept it, not replaced by the account's current ones.
            val at = got.indexOfFirst { sameStory(it.id, startItem) }
            got = if (at >= 0) listOf(got[at]) else emptyList()
            itemIndex = 0
        }
        loaded[groupIndex] = got
        if (list.isFailure) note = list.exceptionOrNull()?.shown
        else if (got.isEmpty()) note = tr("This story is no longer available.")
    }
    // The next two stories and the neighbours' entry stories are made ready ahead: photos
    // downloaded and decoded, the start of videos downloaded, so each shows at once.
    LaunchedEffect(item?.id, loaded.size) {
        fun entryItem(g: Int?): StatusItem? = g?.let { itemsOf(it) }?.let { l -> l.getOrNull(entryOf(l)) }
        val upcoming = buildList {
            items?.drop(safeItemIndex + 1)?.take(2)?.let { addAll(it) }
            entryItem(nextGroup(groupIndex))?.let { add(it) }
            entryItem(prevGroup(groupIndex))?.let { add(it) }
        }
        for (u in upcoming) launch {
            val thumb = u.content.optString("thumbnail_url")
            when {
                u.msgType == "m.image" -> preloadImage(repo, u.mediaUrl, 1440)
                u.msgType == "m.video" && u.mediaUrl.startsWith("https://") -> {
                    StoryVideoCache.prefetch(context, u.mediaUrl)
                    preloadImage(repo, thumb, 1440)
                }
                u.msgType == "m.video" -> { preloadImage(repo, thumb, 1440); repo.mediaPath(u.mediaUrl) }
            }
        }
    }
    LaunchedEffect(item?.id) {
        note = null
        if (item == null) return@LaunchedEffect
        if (group.network == "instagram") {
            // Seen is sent unless the user chose to view stories anonymously.
            // Remembered as watched in every case (the ring turns grey); Instagram is told only
            // when story views are on.
            if (!group.sender.startsWith("highlight:")) runCatching { repo.igStorySeen(item, tell = Prefs.statusReceipts(context)) }
        } else if (group.network == "snapchat") {
            // Snapchat is told only for the snap on screen, with story views on and ghost mode off.
            runCatching { repo.snapStorySeen(group, item, tell = Prefs.statusReceipts(context)) }
        } else {
            runCatching { repo.markStatusSeen(group.roomId, item.id, Prefs.statusReceipts(context)) }
        }
    }
    // Photos and text advance after 5 seconds, smoothly, stopping while held and going on from
    // where they were; videos advance when they end.
    LaunchedEffect(item?.id, restart) {
        progress.snapTo(0f)
        videoProgress = 0f
        if (item == null || item.msgType == "m.video") return@LaunchedEffect
        // The story this timer is for: a tap that already moved on (in the same frame as the
        // timer's end) must not make it move on a second time, skipping a story or a person.
        val g0 = groupIndex
        val i0 = safeItemIndex
        snapshotFlow { paused || holding || dragging || away || pager.isScrollInProgress }.collectLatest { stopped ->
            if (stopped) return@collectLatest
            val remaining = ((1f - progress.value) * IMAGE_MS).toInt().coerceAtLeast(16)
            progress.animateTo(1f, tween(remaining, easing = androidx.compose.animation.core.LinearEasing))
            if (groupIndex == g0 && itemIndex == i0) latestNextState.value()
        }
    }
    LaunchedEffect(holding) {
        if (holding) { delay(250); chromeHidden = true } else chromeHidden = false
    }
    val chrome by androidx.compose.animation.core.animateFloatAsState(if (chromeHidden) 0f else 1f, tween(160), label = "storyChrome")

    // Opens a story's link: Instagram posts and reels in the app, the rest in the browser.
    fun openLink(url: String) {
        val post = igPostOfUrl(url)
        if (post != null) { paused = true; openedPost = post; return }
        if (!Links.open(context, app.omnichat.Shield.cleanToOpen(url))) note = tr("Couldn't open link")
    }

    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        // The window's own pop-up animation is replaced by a fade and a slight zoom in.
        (LocalView.current.parent as? DialogWindowProvider)?.window?.setWindowAnimations(0)
        val appear = remember { Animatable(0f) }
        LaunchedEffect(Unit) { appear.animateTo(1f, tween(240, easing = LinearOutSlowInEasing)) }
        var dragY by remember { mutableFloatStateOf(0f) }
        var settle by remember { mutableStateOf<kotlinx.coroutines.Job?>(null) }
        Box(
            Modifier.fillMaxSize()
                .graphicsLayer { alpha = appear.value }
                .background(Color.Black.copy(alpha = (1f - dragY / 1500f).coerceIn(0.3f, 1f)))
                // Down closes, as in Instagram (sideways is the pager's); let go early, the story
                // springs back.
                .pointerInput(Unit) {
                    detectVerticalDragGestures(
                        onDragStart = { settle?.cancel(); dragging = true },
                        onDragEnd = {
                            dragging = false
                            if (dragY > 135.dp.toPx()) close()
                            else settle = scope.launch { animate(dragY, 0f, animationSpec = spring(dampingRatio = 0.78f, stiffness = 450f)) { v, _ -> dragY = v } }
                        },
                        onDragCancel = {
                            dragging = false
                            settle = scope.launch { animate(dragY, 0f, animationSpec = spring(dampingRatio = 0.78f, stiffness = 450f)) { v, _ -> dragY = v } }
                        },
                    ) { change, amount ->
                        change.consume()
                        dragY = (dragY + amount).coerceAtLeast(0f)
                    }
                },
        ) {
          // A tablet or an unfolded foldable: the story keeps its tall shape in the middle (as
          // on a phone) instead of being cropped to the wide window.
          val wide = LocalWindowLayout.current?.large == true
          Box(
              (if (wide) Modifier.align(Alignment.Center).fillMaxHeight().aspectRatio(9f / 16f, matchHeightConstraintsFirst = true) else Modifier.fillMaxSize()).graphicsLayer {
                  translationY = dragY
                  val sc = (1f - (dragY / size.height.coerceAtLeast(1f)) * 0.3f) * (0.92f + 0.08f * appear.value)
                  scaleX = sc; scaleY = sc
              },
          ) {
            HorizontalPager(
                state = pager, modifier = Modifier.fillMaxSize(), beyondViewportPageCount = 1, key = { pages[it] },
                userScrollEnabled = !dragging,
            ) { page ->
              val g = pages[page]
              Box(
                  Modifier.fillMaxSize().graphicsLayer {
                      // Cube: each person's face turns around the edge it shares with the next,
                      // the whole face (picture, bars, buttons) together.
                      val pos = ((page - pager.currentPage) - pager.currentPageOffsetFraction).coerceIn(-1f, 1f)
                      if (pos != 0f) {
                          cameraDistance = 16f * density
                          transformOrigin = TransformOrigin(if (pos < 0f) 1f else 0f, 0.5f)
                          rotationY = 90f * pos
                      }
                  }.background(Color.Black),
              ) {
              if (g != groupIndex) {
                  val other = groups[g]
                  StoryStill(repo, other, itemsOf(g)?.let { l -> l.getOrNull(entryOf(l)) })
              } else {
            Box(
                Modifier.fillMaxSize().pointerInput(groupIndex) {
                    detectTapGestures(
                        onPress = {
                            holding = true
                            try {
                                tryAwaitRelease()
                            } finally {
                                holding = false
                            }
                        },
                        // A hold only pauses: letting go goes on, it does not skip.
                        onLongPress = {},
                        // As in Instagram: the left part goes back, the rest forward.
                        onTap = { offset ->
                            if (!pager.isScrollInProgress && pager.currentPage == pager.settledPage && pages.getOrNull(pager.settledPage) == groupIndex) {
                                if (offset.x > size.width / 3) latestNextState.value() else latestPreviousState.value()
                            }
                        },
                    )
                },
                contentAlignment = Alignment.Center,
            ) {
                when {
                    item != null -> {
                        // Same as the timer: a video's end moves on only from the story it ended.
                        val shownGroup = groupIndex
                        val shownIndex = safeItemIndex
                        StatusContent(repo, item, held, restart, onProgress = { videoProgress = it }, onVideoEnd = {
                            if (groupIndex == shownGroup && itemIndex == shownIndex) latestNextState.value()
                        })
                    }
                    note == null -> CircularProgressIndicator(color = Color.White)
                    else -> Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        if (fallbackImage.isNotEmpty()) MediaImage(repo, fallbackImage, 1440, Modifier.fillMaxWidth().weight(1f, fill = false), ContentScale.Fit)
                        Text(note ?: "", color = Color.White, modifier = Modifier.padding(16.dp))
                    }
                }
            }
            Column(Modifier.fillMaxWidth().graphicsLayer { alpha = chrome }.systemBarsPadding().padding(8.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                    (items ?: emptyList()).forEachIndexed { i, story ->
                        LinearProgressIndicator(
                            progress = {
                                when {
                                    i < safeItemIndex -> 1f
                                    i > safeItemIndex -> 0f
                                    story.msgType == "m.video" -> videoProgress
                                    else -> progress.value
                                }
                            },
                            modifier = Modifier.weight(1f).height(2.dp),
                            color = Color.White, trackColor = Color.White.copy(alpha = 0.3f),
                        )
                    }
                }
                // The photo and name open the person's profile (Instagram).
                val canProfile = group.network == "instagram" && !group.sender.startsWith("highlight:")
                Row(Modifier.padding(top = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Row(
                        Modifier.weight(1f).then(if (canProfile) Modifier.clickable { paused = true; profile = group } else Modifier),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                    Avatar(repo, group.senderName, group.avatar, "", 36.dp)
                    Spacer(Modifier.width(8.dp))
                    Column(Modifier.weight(1f)) {
                        Text(group.senderName, color = Color.White, style = MaterialTheme.typography.titleSmall)
                        Text(formatTime(item?.ts ?: group.latestTs), color = Color.White.copy(alpha = 0.7f), style = MaterialTheme.typography.labelSmall)
                        // The story's song, as in Instagram: a tap opens the sound's page.
                        item?.content?.optJSONObject("ig_music")?.let { app.omnichat.IgMusic.parse(it) }?.let { m ->
                            MusicLine(m) { paused = true; storySound = m }
                        }
                    }
                    }
                    if (!Prefs.statusReceipts(context)) Text("👻", modifier = Modifier.padding(end = 4.dp))
                    // Download the story to the phone (premium).
                    if (item != null && item.mediaUrl.isNotEmpty()) IconButton(onClick = {
                        if (!Upsell.has(Upsell.Perk.SAVE_MEDIA)) {
                            close()
                            Upsell.ask(Upsell.Perk.SAVE_MEDIA)
                            return@IconButton
                        }
                        scope.launch {
                            runCatching { repo.saveStory(context, item.mediaUrl, item.msgType == "m.video") }
                                .onSuccess { note = tr("Saved to your phone") }.onFailure { note = it.shown }
                        }
                    }) { Icon(Icons.Default.Download, contentDescription = tr("Save to phone"), tint = Color.White) }
                }
            }

            if (group.network == "instagram" && item != null) {
                // Mentions, link and post stickers and polls, where they are in the story.
                IgStoryStickers(repo, item, pause = { paused = it }, note = { note = it }) { o ->
                    val url = o.optString("url")
                    if (o.optString("kind") == "profile") {
                        paused = true
                        mentionProfile = url.trimEnd('/').substringAfterLast('/')
                    } else openLink(url)
                }
            }
            if (group.network == "instagram" && item != null) Box(Modifier.fillMaxSize().graphicsLayer { alpha = chrome }.systemBarsPadding()) {
                // What can be tapped but has no place in the story (its "see more" link), at the
                // bottom as Instagram shows it.
                val igLinks = item.content.optJSONArray("ig_links")?.let { a ->
                    org.json.JSONArray().also { out -> for (i in 0 until a.length()) a.optJSONObject(i)?.takeIf { !it.has("w") }?.let { out.put(it) } }
                }
                if (igLinks != null && igLinks.length() > 0) {
                    Column(
                        Modifier.align(Alignment.BottomCenter).padding(bottom = 82.dp, start = 20.dp, end = 20.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        for (li in 0 until minOf(igLinks.length(), 3)) {
                            val lo = igLinks.optJSONObject(li) ?: continue
                            val url = lo.optString("url")
                            if (url.isEmpty()) continue
                            val kind = lo.optString("kind")
                            val label = when (kind) {
                                "post" -> tr("View post")
                                "reel" -> tr("View reel")
                                else -> lo.optString("label").takeIf { it.isNotEmpty() && it != url }
                                    ?: url.removePrefix("https://").removePrefix("http://").removePrefix("www.").substringBefore('/')
                            }
                            Row(
                                Modifier
                                    .clip(RoundedCornerShape(22.dp))
                                    .background(Color.White.copy(alpha = 0.92f))
                                    .clickable { openLink(url) }
                                    .padding(horizontal = 16.dp, vertical = 9.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Text(if (kind == "post" || kind == "reel") "▶" else "🔗", fontSize = 15.sp, color = Color(0xFF007AFF))
                                Text(
                                    label,
                                    color = Color(0xFF007AFF),
                                    style = MaterialTheme.typography.labelLarge,
                                    fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                }
                // A story that mentions the user can go on their own story, as on Instagram.
                if (item.content.optBoolean("ig_mentioned")) {
                    val pic = item.content.optString("thumbnail_url").ifEmpty { item.mediaUrl }
                    // On the story of the account that was mentioned.
                    AddToMyStoryButton(
                        repo.asIgAccount(item.content.optString("ig_login")), pic, item.content.optString("ig_owner_id"), item.content.optString("ig_owner_username").ifEmpty { group.senderName },
                        Modifier.align(Alignment.BottomStart).padding(start = 16.dp, bottom = 24.dp),
                        // The story waits while it is sent, then goes on.
                        busyChanged = { paused = it },
                    ) { why -> note = why }
                }
                val isLiked = liked[item.id] ?: item.content.optBoolean("ig_liked")
                val heartScale by androidx.compose.animation.core.animateFloatAsState(
                    targetValue = if (isLiked) 1.18f else 1f,
                    animationSpec = spring(dampingRatio = 0.42f, stiffness = 520f),
                    label = "storyHeart",
                )
                IconButton(
                    onClick = {
                        liked[item.id] = !isLiked
                        scope.launch {
                            runCatching { repo.igStoryLike(item, !isLiked) }.onFailure { liked[item.id] = isLiked; note = it.shown }
                        }
                    },
                    modifier = Modifier.align(Alignment.BottomEnd).padding(16.dp).size(56.dp),
                ) {
                    Icon(
                        if (isLiked) Icons.Default.Favorite else Icons.Default.FavoriteBorder,
                        contentDescription = if (isLiked) tr("Unlike") else tr("Like"),
                        tint = if (isLiked) Color(0xFFFF3040) else Color.White,
                        modifier = Modifier.size(34.dp).graphicsLayer { scaleX = heartScale; scaleY = heartScale },
                    )
                }
                note?.let { Text(it, color = Color.White, modifier = Modifier.align(Alignment.BottomStart).padding(16.dp)) }
            }
            if (group.network != "instagram") Column(Modifier.align(Alignment.BottomCenter).fillMaxWidth().graphicsLayer { alpha = chrome }.systemBarsPadding().imePadding().padding(8.dp)) {
                note?.let { Text(it, color = Color.White, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(4.dp)) }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    OutlinedTextField(
                        value = reply,
                        onValueChange = { reply = it; paused = it.isNotEmpty() },
                        placeholder = { Text(tr("Reply…"), color = Color.White.copy(alpha = 0.6f)) },
                        singleLine = true,
                        modifier = Modifier.weight(1f),
                        colors = OutlinedTextFieldDefaults.colors(
                            focusedTextColor = Color.White, unfocusedTextColor = Color.White,
                            focusedBorderColor = Color.White, unfocusedBorderColor = Color.White.copy(alpha = 0.5f),
                        ),
                    )
                    IconButton(enabled = reply.isNotBlank(), onClick = {
                        val text = reply.trim()
                        scope.launch {
                            // An Instagram story is answered from the account it was read with.
                            val login = if (group.network == "instagram") item?.content?.optString("ig_login").orEmpty().ifEmpty { group.account } else ""
                            val room = runCatching { repo.directRoom(group.network, group.sender, login) }.getOrDefault("")
                            if (room.isEmpty()) {
                                note = tr("No chat with %1\$s yet: start one from WhatsApp.", group.senderName)
                                return@launch
                            }
                            val quoted = item?.body?.takeIf { it.isNotBlank() && item.msgType == "m.text" }?.let { "« ${it.take(80)} »\n" } ?: ""
                            runCatching { repo.sendText(room, quoted + text) }
                                .onSuccess { reply = ""; paused = false; note = tr("Sent") }
                                .onFailure { note = it.shown }
                        }
                    }) { Icon(Icons.AutoMirrored.Filled.Send, contentDescription = tr("Send"), tint = Color.White) }
                }
            }
              }
              }
            }
          }
        }
    }
    // What is opened from a story (its author, a link, a mention, its song) acts as the
    // account the story was read with.
    val storyRepo = repo.asIgAccount(item?.content?.optString("ig_login").orEmpty())
    profile?.let { g ->
        InstagramProfileDialog(storyRepo, g.sender, g.senderName) { profile = null; paused = false }
    }
    openedPost?.let { p ->
        PostViewer(storyRepo, p) { openedPost = null; paused = false }
    }
    mentionProfile?.let { u -> InstagramProfileDialog(storyRepo, u, u) { mentionProfile = null; paused = false } }
    storySound?.let { m -> IgAudioScreen(storyRepo, m) { storySound = null; paused = false } }
    // A photo story with a song plays its part of the song while it shows (a video has it in it).
    item?.takeIf { it.msgType != "m.video" }?.content?.optJSONObject("ig_music")?.let { app.omnichat.IgMusic.parse(it) }?.let { m ->
        androidx.compose.runtime.key(item.id) { IgSoundPlayer(m.audio, !paused && storySound == null, m.startMs, m.snippetMs) }
    }
}

/** A neighbour's entry story, still, while the cube turns to it. */
@Composable
private fun StoryStill(repo: Repo, group: StatusGroup, item: StatusItem?) {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        val thumb = item?.content?.optString("thumbnail_url").orEmpty()
        when {
            item == null -> Avatar(repo, group.senderName, group.avatar, "", 96.dp)
            item.msgType == "m.image" -> MediaImage(repo, item.mediaUrl, 1440, Modifier.fillMaxSize(), ContentScale.Fit)
            item.msgType == "m.video" -> if (thumb.isNotEmpty()) MediaImage(repo, thumb, 1440, Modifier.fillMaxSize(), ContentScale.Fit)
            item.msgType == "m.notice" -> Box(Modifier.fillMaxSize().background(Color(0xFF1C1C1E)).padding(32.dp), contentAlignment = Alignment.Center) {
                Text(tr(item.body), color = Color.White.copy(alpha = 0.85f), fontSize = 20.sp, textAlign = TextAlign.Center)
            }
            else -> Box(Modifier.fillMaxSize().background(Color(0xFF128C7E)).padding(32.dp), contentAlignment = Alignment.Center) {
                Text(item.body, color = Color.White, fontSize = 26.sp, textAlign = TextAlign.Center)
            }
        }
        Row(Modifier.align(Alignment.TopStart).systemBarsPadding().padding(start = 8.dp, top = 18.dp), verticalAlignment = Alignment.CenterVertically) {
            Avatar(repo, group.senderName, group.avatar, "", 36.dp)
            Spacer(Modifier.width(8.dp))
            Text(group.senderName, color = Color.White, style = MaterialTheme.typography.titleSmall)
        }
    }
}

@Composable
private fun StatusContent(repo: Repo, item: StatusItem, held: Boolean, restart: Int, onProgress: (Float) -> Unit, onVideoEnd: () -> Unit) {
    // One picture layer for every story (the photo, or a video's still), always at the same
    // place: from one story to the next of the same person, the previous picture stays until
    // the next one is ready, instead of going black and fading in.
    val still = when (item.msgType) {
        "m.image" -> item.mediaUrl
        "m.video" -> item.content.optString("thumbnail_url")
        else -> ""
    }
    val shown = SwapImage(repo, still, 1440, Modifier.fillMaxSize(), ContentScale.Fit)
    when (item.msgType) {
        "m.image" -> {
            if (!shown) Icon(Icons.Default.PhotoCamera, contentDescription = null, tint = Color.White.copy(alpha = 0.7f), modifier = Modifier.size(48.dp))
            if (item.content.has("filename") && item.body != item.content.optString("filename")) StatusCaption(item.body)
        }
        "m.video" -> {
            // Instagram videos are streamed from Instagram's servers, so they start at once;
            // others (WhatsApp statuses) are decrypted to a file first.
            val remote = item.mediaUrl.startsWith("https://")
            var path by remember(item.id) { mutableStateOf<String?>(if (remote) item.mediaUrl else null) }
            if (!remote) LaunchedEffect(item.id) { path = repo.mediaPath(item.mediaUrl) }
            val thumb = still
            // Held (a finger on it, a reply being typed), the video stops too, as in the apps.
            if (remote) key(item.id, restart) { StoryExoVideo(item.mediaUrl, held, onProgress, onVideoEnd) }
            else path?.let { p ->
                key(item.id, restart) { StoryFileVideo(p, held, onProgress, onVideoEnd) }
            }
            if (path == null && thumb.isEmpty()) Icon(Icons.Default.Videocam, contentDescription = null, tint = Color.White.copy(alpha = 0.7f), modifier = Modifier.size(48.dp))
        }
        // A notice from the app (a story it can't show): in the app's language, on a plain dark
        // background rather than a WhatsApp text status' green.
        "m.notice" -> Box(Modifier.fillMaxSize().background(Color(0xFF1C1C1E)).padding(32.dp), contentAlignment = Alignment.Center) {
            Text(tr(item.body), color = Color.White.copy(alpha = 0.85f), fontSize = 20.sp, textAlign = TextAlign.Center)
        }
        else -> Box(Modifier.fillMaxSize().background(Color(0xFF128C7E)).padding(32.dp), contentAlignment = Alignment.Center) {
            Text(item.body, color = Color.White, fontSize = 26.sp, textAlign = TextAlign.Center)
        }
    }
}

/** A video status from a file (WhatsApp), stopped while held, with how far it played. */
@Composable
private fun StoryFileVideo(path: String, held: Boolean, onProgress: (Float) -> Unit, onEnd: () -> Unit) {
    val end by androidx.compose.runtime.rememberUpdatedState(onEnd)
    val progressTo by androidx.compose.runtime.rememberUpdatedState(onProgress)
    val heldNow by androidx.compose.runtime.rememberUpdatedState(held)
    var view by remember { mutableStateOf<VideoView?>(null) }
    var done by remember { mutableStateOf(false) }
    AndroidView(
        factory = { ctx ->
            VideoView(ctx).apply {
                setOnCompletionListener { done = true; end() }
                setOnPreparedListener { if (!heldNow) start() }
                setOnErrorListener { _, _, _ -> done = true; end(); true }
                setVideoPath(path)
                view = this
            }
        },
        modifier = Modifier.fillMaxSize(),
    )
    LaunchedEffect(view, held) {
        val v = view ?: return@LaunchedEffect
        if (held) { if (v.isPlaying) v.pause() } else if (!done && !v.isPlaying) v.start()
    }
    LaunchedEffect(view) {
        val v = view ?: return@LaunchedEffect
        while (true) {
            val d = v.duration
            if (d > 0) progressTo((v.currentPosition.toFloat() / d).coerceIn(0f, 1f))
            delay(80)
        }
    }
    androidx.compose.runtime.DisposableEffect(Unit) { onDispose { view?.stopPlayback() } }
}

@Composable
private fun StatusCaption(text: String) {
    Box(Modifier.fillMaxSize().padding(bottom = 96.dp), contentAlignment = Alignment.BottomCenter) {
        Text(
            text, color = Color.White, textAlign = TextAlign.Center,
            modifier = Modifier.clip(CircleShape).background(Color.Black.copy(alpha = 0.5f)).padding(horizontal = 12.dp, vertical = 6.dp),
        )
    }
}

/**
 * Instagram story videos: played with ExoPlayer through a disk cache, and the first part of
 * the next videos is downloaded ahead, so they start at once.
 */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
object StoryVideoCache {
    /** The cookie TikTok's video servers want for the feed's videos (tt_chain_token), from the engine. */
    @Volatile var tiktokCookie: String = ""
    /**
     * The cookie of one TikTok video link (the tt_chain_token of the page that gave it: the link
     * names it and TikTok's video servers answer 403 with another), by link; else [tiktokCookie].
     */
    private val linkCookies = java.util.concurrent.ConcurrentHashMap<String, String>()

    fun tiktokCookieFor(url: String, cookie: String) {
        if (url.isNotEmpty() && cookie.isNotEmpty()) linkCookies[url] = cookie
    }
    private var cache: androidx.media3.datasource.cache.SimpleCache? = null
    private val started = java.util.Collections.synchronizedSet(mutableSetOf<String>())
    private val io = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.Dispatchers.IO + kotlinx.coroutines.SupervisorJob())

    @Synchronized
    fun factory(context: android.content.Context): androidx.media3.datasource.cache.CacheDataSource.Factory {
        val c = cache ?: androidx.media3.datasource.cache.SimpleCache(
            java.io.File(context.cacheDir, "story-video"),
            androidx.media3.datasource.cache.LeastRecentlyUsedCacheEvictor(150L shl 20),
            androidx.media3.database.StandaloneDatabaseProvider(context),
        ).also { cache = it }
        return androidx.media3.datasource.cache.CacheDataSource.Factory()
            .setCache(c)
            .setUpstreamDataSourceFactory(
                // TikTok's video servers refuse a video without TikTok's own page as referrer
                // (403), Instagram's want theirs. Each is asked as that site's page asks (the
                // account's Chrome: User-Agent, client hints, a <video>'s fetch metadata), not
                // as the phone's own HTTP library.
                androidx.media3.datasource.ResolvingDataSource.Factory(
                    androidx.media3.datasource.DefaultHttpDataSource.Factory()
                        .setAllowCrossProtocolRedirects(true),
                ) { spec ->
                    val host = spec.uri.host.orEmpty()
                    if (host.endsWith("tiktok.com") || host.contains("tiktokcdn")) spec.withAdditionalHeaders(
                        buildMap {
                            putAll(app.omnichat.BrowserHints.videoHeaders("tiktok", host, "tiktok.com"))
                            put("Referer", "https://www.tiktok.com/")
                            // Only TikTok's own video servers get it (the feed's videos need it).
                            val cookie = linkCookies[spec.uri.toString()] ?: tiktokCookie
                            if (cookie.isNotEmpty() && host.endsWith(".tiktok.com")) put("Cookie", cookie)
                        },
                    )
                    else spec.withAdditionalHeaders(
                        buildMap {
                            putAll(app.omnichat.BrowserHints.videoHeaders("instagram", host, "instagram.com"))
                            put("Referer", "https://www.instagram.com/")
                        },
                    )
                },
            )
            .setFlags(androidx.media3.datasource.cache.CacheDataSource.FLAG_IGNORE_CACHE_ON_ERROR)
    }

    /** Downloads the first 1.5 MB of a video into the cache (once per URL). */
    fun prefetch(context: android.content.Context, url: String) {
        if (!started.add(url)) return
        val app = context.applicationContext
        io.launch {
            runCatching {
                val spec = androidx.media3.datasource.DataSpec.Builder().setUri(android.net.Uri.parse(url)).setPosition(0).setLength(1_500_000).build()
                androidx.media3.datasource.cache.CacheWriter(factory(app).createDataSource(), spec, null, null).cache()
            }.onFailure { started.remove(url) }
        }
    }
}

@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
@Composable
private fun StoryExoVideo(url: String, held: Boolean, onProgress: (Float) -> Unit, onEnd: () -> Unit) {
    val context = LocalContext.current
    val end by androidx.compose.runtime.rememberUpdatedState(onEnd)
    val progressTo by androidx.compose.runtime.rememberUpdatedState(onProgress)
    val player = remember(url) {
        androidx.media3.exoplayer.ExoPlayer.Builder(context)
            .setMediaSourceFactory(androidx.media3.exoplayer.source.DefaultMediaSourceFactory(StoryVideoCache.factory(context)))
            // Starts after half a second of video (2.5 s by default): the start is in the cache already.
            .setLoadControl(androidx.media3.exoplayer.DefaultLoadControl.Builder().setBufferDurationsMs(15_000, 50_000, 500, 1_000).build())
            .build().apply {
                setMediaItem(androidx.media3.common.MediaItem.fromUri(url))
                playWhenReady = !held
                prepare()
            }
    }
    // Held, it stops where it is; let go, it goes on.
    LaunchedEffect(player, held) { player.playWhenReady = !held }
    // A video that cannot play (link expired, network) stays on its picture for the time of a
    // photo, as Instagram does, instead of being skipped at once with the stories after it.
    var failed by remember(player) { mutableStateOf(false) }
    var failedProgress by remember(player) { mutableFloatStateOf(0f) }
    // How far it played, for the bar at the top.
    LaunchedEffect(player) {
        while (!failed) {
            val d = player.duration
            if (d > 0) progressTo((player.currentPosition.toFloat() / d).coerceIn(0f, 1f))
            delay(50)
        }
    }
    LaunchedEffect(player, failed, held) {
        if (!failed || held) return@LaunchedEffect
        while (failedProgress < 1f) {
            delay(IMAGE_MS / 50)
            failedProgress = (failedProgress + 1f / 50).coerceAtMost(1f)
            progressTo(failedProgress)
        }
        end()
    }
    var ratio by remember(player) { mutableStateOf(0f) }
    var drawn by remember(player) { mutableStateOf(false) }
    androidx.compose.runtime.DisposableEffect(player) {
        var ended = false
        val l = object : androidx.media3.common.Player.Listener {
            override fun onRenderedFirstFrame() { drawn = true }
            override fun onPlaybackStateChanged(state: Int) {
                if (state == androidx.media3.common.Player.STATE_ENDED && !ended) { ended = true; end() }
            }
            override fun onPlayerError(error: androidx.media3.common.PlaybackException) {
                if (!ended) { ended = true; failed = true }
            }
            override fun onVideoSizeChanged(v: androidx.media3.common.VideoSize) {
                if (v.width > 0 && v.height > 0) ratio = v.width * v.pixelWidthHeightRatio / v.height
            }
        }
        player.addListener(l)
        onDispose { player.removeListener(l); player.release() }
    }
    // A TextureView, not PlayerView's SurfaceView: a SurfaceView punches a hole through the
    // dialog down to the screen below (a white flash until the first frame) and does not turn
    // with the cube. The TextureView stays clear until then, so the thumbnail shows through.
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        AndroidView(
            factory = { ctx -> android.view.TextureView(ctx).also { player.setVideoTextureView(it) } },
            // Hidden until its first frame is drawn at the video's own shape: a frame drawn
            // before the size was known showed stretched for an instant, then jumped.
            modifier = (if (ratio > 0f) Modifier.aspectRatio(ratio) else Modifier.fillMaxSize())
                .graphicsLayer { alpha = if (drawn && ratio > 0f) 1f else 0f },
        )
    }
}

/**
 * What can be touched on an Instagram story, drawn where it is, as in the app: a mention, a link
 * or a shared post is an invisible area over the sticker that, once touched, shows a small label
 * above it ("View profile"…) which opens it; a poll is its two answers, then the share of each.
 * Places are fractions of the story, which shows whole (9:16) in the middle of the screen.
 */
@Composable
private fun IgStoryStickers(repo: Repo, item: StatusItem, pause: (Boolean) -> Unit, note: (String) -> Unit, open: (org.json.JSONObject) -> Unit) {
    val links = item.content.optJSONArray("ig_links")
    val polls = item.content.optJSONArray("ig_polls")
    if ((links == null || links.length() == 0) && (polls == null || polls.length() == 0)) return
    var tip by remember(item.id) { mutableStateOf<org.json.JSONObject?>(null) }
    androidx.compose.foundation.layout.BoxWithConstraints(Modifier.fillMaxSize()) {
        val mw = minOf(maxWidth, maxHeight * 9f / 16f)
        val mh = mw * 16f / 9f
        val left = (maxWidth - mw) / 2
        val top = (maxHeight - mh) / 2
        fun frac(o: org.json.JSONObject, k: String, d: Double) = o.optDouble(k, d).toFloat().takeIf { !it.isNaN() } ?: d.toFloat()
        fun place(o: org.json.JSONObject, dw: Double, dh: Double): Modifier {
            val w = frac(o, "w", dw); val h = frac(o, "h", dh)
            return Modifier
                .offset(left + mw * (frac(o, "x", 0.5) - w / 2), top + mh * (frac(o, "y", 0.5) - h / 2))
                .size(mw * w, mh * h)
                .rotate(frac(o, "r", 0.0))
        }
        val quiet = remember { androidx.compose.foundation.interaction.MutableInteractionSource() }
        if (tip != null) {
            // Anywhere else closes the label and lets the story go on.
            Box(Modifier.fillMaxSize().clickable(quiet, null) { tip = null; pause(false) })
        }
        for (i in 0 until (links?.length() ?: 0)) {
            val o = links!!.optJSONObject(i) ?: continue
            if (!o.has("w")) continue
            Box(place(o, 0.3, 0.06).clickable(quiet, null) { tip = o; pause(true) })
        }
        for (i in 0 until (polls?.length() ?: 0)) {
            val o = polls!!.optJSONObject(i) ?: continue
            androidx.compose.runtime.key(o.optString("id")) { IgStoryPoll(repo, item, o, Modifier.then(place(o, 0.6, 0.2)), pause, note) }
        }
        tip?.let { o ->
            val label = when (o.optString("kind")) {
                "profile" -> tr("View profile")
                "post" -> tr("View post")
                "reel" -> tr("View reel")
                else -> o.optString("label").ifEmpty { o.optString("url") }.removePrefix("https://").removePrefix("www.")
            }
            val h = frac(o, "h", 0.06)
            Box(
                Modifier.fillMaxWidth()
                    .offset(y = (top + mh * (frac(o, "y", 0.5) - h / 2) - 46.dp).coerceAtLeast(8.dp)),
                contentAlignment = Alignment.TopStart,
            ) {
                val cx = left + mw * frac(o, "x", 0.5)
                Row(
                    Modifier
                        .offset(x = (cx - 90.dp).coerceIn(8.dp, (left * 2 + mw - 188.dp).coerceAtLeast(8.dp)))
                        .widthIn(max = 180.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .background(Color(0xF0262626))
                        .clickable { tip = null; open(o) }
                        .padding(horizontal = 14.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(label, color = Color.White, fontSize = 14.sp, fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false))
                    Text("  ›", color = Color.White, fontSize = 16.sp)
                }
            }
        }
    }
}

/** A story's poll sticker: its two answers; once voted, each one's share, as Instagram shows it. */
@Composable
private fun IgStoryPoll(repo: Repo, item: StatusItem, o: org.json.JSONObject, modifier: Modifier, pause: (Boolean) -> Unit, note: (String) -> Unit) {
    val opts = o.optJSONArray("options") ?: return
    val texts = (0 until opts.length()).map { opts.optJSONObject(it)?.optString("text").orEmpty() }
    var counts by remember { mutableStateOf((0 until opts.length()).map { opts.optJSONObject(it)?.optLong("count") ?: 0L }) }
    var vote by remember { mutableStateOf(if (o.isNull("vote")) -1 else o.optInt("vote", -1)) }
    val canVote = o.optBoolean("can_vote") && vote < 0
    val scope = rememberCoroutineScope()
    val total = counts.sum().coerceAtLeast(1)
    Box(modifier, contentAlignment = Alignment.BottomCenter) {
        Row(
            Modifier.fillMaxWidth().height(52.dp).clip(RoundedCornerShape(14.dp)).background(Color.White),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            texts.forEachIndexed { i, t ->
                if (i > 0) Box(Modifier.width(1.dp).fillMaxHeight().background(Color(0x22000000)))
                Column(
                    Modifier.weight(1f).fillMaxHeight().clickable(enabled = canVote) {
                        val before = counts
                        vote = i
                        counts = counts.mapIndexed { j, c -> if (j == i) c + 1 else c }
                        scope.launch {
                            runCatching { repo.igStoryPollVote(item, o.optString("id").orEmpty(), i) }
                                .onSuccess { if (it.size == texts.size) counts = it }
                                .onFailure { vote = -1; counts = before; note(it.shown.orEmpty()) }
                        }
                    },
                    verticalArrangement = Arrangement.Center,
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    val chosen = vote == i
                    val tint = if (chosen) Color(0xFF8A3AB9) else Color(0xFF3897F0)
                    if (vote >= 0) {
                        Text("${(counts.getOrElse(i) { 0L } * 100 / total)}%", color = if (chosen) tint else Color(0xFF8E8E8E), fontSize = 20.sp, fontWeight = androidx.compose.ui.text.font.FontWeight.Bold)
                        Text(t.uppercase(), color = Color(0xFF8E8E8E), fontSize = 11.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    } else {
                        Text(t.uppercase(), color = tint, fontSize = 17.sp, fontWeight = androidx.compose.ui.text.font.FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(horizontal = 6.dp))
                    }
                }
            }
        }
    }
}
