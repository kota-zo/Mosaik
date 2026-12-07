package app.omnichat.ui

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Bookmark
import androidx.compose.material.icons.filled.BookmarkBorder
import androidx.compose.material.icons.filled.ChatBubbleOutline
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Favorite
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.basicMarquee
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Pause
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.FavoriteBorder
import androidx.compose.material.icons.filled.Repeat
import androidx.compose.material.icons.filled.Verified
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.omnichat.IgComment
import app.omnichat.IgPost
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch

// --- Likes and reposts of a post, shared by the viewers ---

/**
 * A post's like, comment and repost counts as this screen knows them. A change shows at once
 * and goes back if Instagram refuses it; the post viewer and the reels viewer share one per
 * post, so a like given in one shows in the other.
 */
@Stable
class IgPostState(p: IgPost) {
    var liked by mutableStateOf(p.liked)
    var likes by mutableLongStateOf(p.likes)
    var comments by mutableLongStateOf(p.comments)
    var reposts by mutableLongStateOf(p.reposts)
    var repostId by mutableStateOf(p.repostId)
    var saved by mutableStateOf(p.saved)
    var saves by mutableLongStateOf(p.saves)
    private var touched = false
    private var busy = false

    /** The post read again (in full): its counts, unless the user changed them here meanwhile. */
    fun sync(p: IgPost) {
        if (touched || p.partial || busy) return
        liked = p.liked; likes = p.likes; comments = p.comments; reposts = p.reposts; repostId = p.repostId
        saved = p.saved; saves = p.saves
    }

    /** TikTok: adds the video to the favourites, or takes it out. */
    fun toggleSaved(repo: Repo, scope: CoroutineScope, context: android.content.Context, p: IgPost) {
        if (busy) return
        busy = true; touched = true
        val want = !saved
        saved = want; saves = (saves + if (want) 1 else -1).coerceAtLeast(0)
        scope.launch {
            runCatching { repo.ttFavorite(p, want) }.onFailure {
                saved = !want; saves = (saves + if (want) -1 else 1).coerceAtLeast(0)
                Banner.error(it.shown ?: tr("TikTok refused."))
            }
            busy = false
        }
    }

    fun setLiked(repo: Repo, scope: CoroutineScope, context: android.content.Context, id: String, want: Boolean) {
        if (busy || liked == want || !id.isMediaId()) return
        busy = true; touched = true
        liked = want; likes = (likes + if (want) 1 else -1).coerceAtLeast(0)
        scope.launch {
            runCatching { repo.igLikeMedia(id, want) }.onFailure {
                liked = !want; likes = (likes + if (want) -1 else 1).coerceAtLeast(0)
                Banner.error(it.shown ?: if (repo.isTikTok(id)) tr("TikTok refused.") else tr("Instagram refused the like."))
            }
            busy = false
        }
    }

    fun toggleRepost(repo: Repo, scope: CoroutineScope, context: android.content.Context, id: String) {
        if (busy || !id.isMediaId()) return
        busy = true; touched = true
        val was = repostId
        scope.launch {
            if (was.isEmpty()) {
                repostId = "…"; reposts++
                runCatching { repo.igRepost(id) }
                    .onSuccess {
                        repostId = it
                        // Undo takes the repost back (from the app's scope: the post may be closed by then).
                        Banner.done(tr("Reposted to your followers")) {
                            toggleRepost(repo, CoroutineScope(app.omnichat.OmniApp.instance.scope.coroutineContext + kotlinx.coroutines.Dispatchers.Main), context, id)
                        }
                    }
                    .onFailure { repostId = ""; reposts = (reposts - 1).coerceAtLeast(0); Banner.error(it.shown ?: tr("Instagram refused the repost.")) }
            } else {
                repostId = ""; reposts = (reposts - 1).coerceAtLeast(0)
                runCatching { repo.igUnrepost(id, was) }
                    .onFailure { repostId = was; reposts++; Banner.error(it.shown ?: tr("Instagram refused to remove the repost.")) }
            }
            busy = false
        }
    }

    companion object {
        private val states = android.util.LruCache<String, IgPostState>(300)

        /** The state of [p], made from it the first time. */
        fun of(p: IgPost): IgPostState = states.get(p.id) ?: IgPostState(p).also { states.put(p.id, it) }
    }
}

/** An Instagram media pk (the actions take it; a link's shortcode must be read first). */
private fun String.isMediaId() = isNotEmpty() && all { it.isDigit() }

/** The heart that grows and fades over a post liked with a double tap. */
@Composable
internal fun LikeBurst(trigger: Int, modifier: Modifier = Modifier) {
    val scale = remember { Animatable(0f) }
    val alpha = remember { Animatable(0f) }
    LaunchedEffect(trigger) {
        if (trigger == 0) return@LaunchedEffect
        alpha.snapTo(1f); scale.snapTo(0.4f)
        scale.animateTo(1.15f, tween(180))
        scale.animateTo(1f, tween(90))
        alpha.animateTo(0f, tween(350, delayMillis = 250))
    }
    Icon(
        Icons.Default.Favorite, contentDescription = null, tint = Color.White,
        modifier = modifier.size(110.dp).graphicsLayer { scaleX = scale.value; scaleY = scale.value; this.alpha = alpha.value },
    )
}

/** One action of the reels' right column: icon over its count. */
@Composable
internal fun ReelAction(icon: ImageVector, count: Long?, label: String, tint: Color = Color.White, onCount: (() -> Unit)? = null, onClick: () -> Unit) {
    Column(
        Modifier.clip(RoundedCornerShape(12.dp)).padding(horizontal = 2.dp, vertical = 2.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(
            icon, contentDescription = label, tint = tint,
            modifier = Modifier.clip(RoundedCornerShape(12.dp)).clickable(onClick = onClick).padding(horizontal = 4.dp, vertical = 2.dp).size(30.dp),
        )
        // The count opens its list when there is one (who liked it, as on Instagram).
        if (count != null) Text(
            compactCount(count), color = Color.White, style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.clip(RoundedCornerShape(8.dp)).clickable(onClick = onCount ?: onClick).padding(horizontal = 4.dp, vertical = 2.dp),
        )
    }
}

/** Like, comment and repost, in a column (reels) or a row (posts), as on Instagram. */
@Composable
internal fun IgActions(repo: Repo, p: IgPost, vertical: Boolean, openComments: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val st = IgPostState.of(p)
    LaunchedEffect(p) { st.sync(p) }
    var likers by remember { mutableStateOf(false) }
    if (likers) IgLikersSheet(repo, p) { likers = false }
    val red = Color(0xFFFF3040)
    val green = Color(0xFF3DDC84)
    val like = @Composable {
        ReelAction(
            if (st.liked) Icons.Default.Favorite else Icons.Default.FavoriteBorder, st.likes.takeIf { !p.countsHidden }, tr("Like"),
            if (st.liked) red else Color.White,
            // Who liked it: Instagram shows them (TikTok doesn't).
            onCount = if (p.network == "instagram" && st.likes > 0) ({ likers = true }) else null,
        ) { st.setLiked(repo, scope, context, p.id, !st.liked) }
    }
    val comment = @Composable {
        if (!p.commentsOff) ReelAction(Icons.Default.ChatBubbleOutline, st.comments, tr("Comments"), onClick = openComments)
    }
    val repost = @Composable {
        ReelAction(Icons.Default.Repeat, st.reposts.takeIf { it > 0 }, tr("Repost"), if (st.repostId.isNotEmpty()) green else Color.White) {
            st.toggleRepost(repo, scope, context, p.id)
        }
    }
    val save = @Composable {
        if (p.network == "tiktok") ReelAction(
            if (st.saved) Icons.Default.Bookmark else Icons.Default.BookmarkBorder, st.saves.takeIf { it > 0 }, tr("Favorites"),
            if (st.saved) Color(0xFFFACE15) else Color.White,
        ) { st.toggleSaved(repo, scope, context, p) }
    }
    if (vertical) Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp)) {
        like(); comment(); save(); repost()
        if (p.plays > 0) ReelAction(Icons.Default.PlayArrow, p.plays, tr("Plays")) {}
    } else Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        like(); comment(); repost()
    }
}


// --- Comments ---

/**
 * A post's comments in a sheet, as on Instagram: most liked first, more as it scrolls, the
 * replies under each comment on demand. A heart (or a double tap) likes a comment; "Reply"
 * answers it; "Delete" (or a long press) takes away one's own comment, or any comment on
 * one's own post. The field at the bottom writes a comment or a reply.
 */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun IgCommentsSheet(repo: Repo, post: IgPost, close: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val st = IgPostState.of(post)
    val comments = remember(post.id) { mutableStateListOf<IgComment>() }
    val replies = remember(post.id) { mutableStateMapOf<String, List<IgComment>>() }
    val replyNext = remember(post.id) { mutableStateMapOf<String, String>() }
    val open = remember(post.id) { mutableStateMapOf<String, Boolean>() }
    var next by remember(post.id) { mutableStateOf("") }
    var loading by remember(post.id) { mutableStateOf(true) }
    var error by remember(post.id) { mutableStateOf<String?>(null) }
    var replyTo by remember { mutableStateOf<IgComment?>(null) }
    var text by remember { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<IgComment?>(null) }
    // Whose likes are shown (a comment's ID), Instagram only.
    var likersOf by remember { mutableStateOf<String?>(null) }
    val likers: ((IgComment) -> Unit)? = if (repo.isTikTok(post.id)) null else ({ likersOf = it.id })
    // On one's own post, any comment can be deleted (as on Instagram); elsewhere one's own only.
    val me = rememberIgUsername(repo)
    val ownPost = post.network == "instagram" && post.isMine(me)
    // TikTok: a commenter's photo or name opens their profile.
    var profileOf by remember { mutableStateOf<String?>(null) }
    val openUser: ((IgComment) -> Unit)? = if (post.network == "tiktok") ({ c -> profileOf = c.user }) else null
    val tiktok = post.network == "tiktok"
    val list = rememberLazyListState()

    suspend fun page() {
        loading = true
        runCatching { repo.igComments(post.id, next = next) }
            .onSuccess { (got, more) ->
                val known = comments.map { it.id }.toHashSet()
                comments.addAll(got.filter { it.id !in known })
                // A cursor that brings nothing new ends the list.
                next = if (got.any { it.id !in known }) more else ""
            }
            .onFailure { if (comments.isEmpty()) error = it.shown ?: tr("Couldn't load comments") else next = "" }
        loading = false
    }
    LaunchedEffect(post.id) { page() }
    val nearEnd by remember { derivedStateOf { (list.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0) >= list.layoutInfo.totalItemsCount - 3 } }
    LaunchedEffect(nearEnd, next, loading) { if (nearEnd && next.isNotEmpty() && !loading) page() }

    fun update(c: IgComment, f: (IgComment) -> IgComment) {
        val i = comments.indexOfFirst { it.id == c.id }
        if (i >= 0) comments[i] = f(comments[i])
        for ((k, v) in replies.toMap()) if (v.any { it.id == c.id }) replies[k] = v.map { if (it.id == c.id) f(it) else it }
    }
    fun like(c: IgComment) {
        val want = !c.liked
        update(c) { it.copy(liked = want, likes = (it.likes + if (want) 1 else -1).coerceAtLeast(0)) }
        scope.launch {
            runCatching { repo.igLikeComment(c.id, want) }.onFailure {
                update(c) { it.copy(liked = !want, likes = (it.likes + if (want) -1 else 1).coerceAtLeast(0)) }
                Banner.error(it.shown ?: if (tiktok) tr("TikTok refused.") else tr("Instagram refused the like."))
            }
        }
    }
    fun loadReplies(c: IgComment) {
        open[c.id] = true
        if (replies[c.id] != null && replyNext[c.id].isNullOrEmpty()) return
        scope.launch {
            runCatching { repo.igComments(post.id, parent = c.id, next = replyNext[c.id].orEmpty()) }.onSuccess { (got, more) ->
                val have = replies[c.id].orEmpty()
                replies[c.id] = have + got.filter { g -> have.none { it.id == g.id } }
                replyNext[c.id] = more
            }
        }
    }
    fun send() {
        val words = text.trim()
        if (words.isEmpty() || sending) return
        sending = true
        // A reply to a reply goes under the same comment, naming whom it answers, as on Instagram
        // (TikTok is also told which reply it answers).
        val target = replyTo
        val parent = target?.let { it.parent.ifEmpty { it.id } }.orEmpty()
        val answered = target?.takeIf { it.parent.isNotEmpty() }?.id.orEmpty()
        scope.launch {
            runCatching { repo.igComment(post.id, words, parent, answered) }
                .onSuccess { c ->
                    text = ""; replyTo = null
                    st.comments++
                    if (parent.isEmpty()) {
                        comments.add(0, c)
                        list.animateScrollToItem(0)
                    } else {
                        replies[parent] = replies[parent].orEmpty() + c
                        open[parent] = true
                        comments.firstOrNull { it.id == parent }?.let { p -> update(p) { it.copy(replies = it.replies + 1) } }
                    }
                }
                .onFailure { Banner.error(it.shown ?: if (tiktok) tr("TikTok refused.") else tr("Instagram refused the comment.")) }
            sending = false
        }
    }

    ModalBottomSheet(onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().fillMaxHeight(0.88f).imePadding()) {
            Text(
                tr("Comments"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold,
                modifier = Modifier.align(Alignment.CenterHorizontally).padding(bottom = 8.dp),
            )
            Box(Modifier.weight(1f).fillMaxWidth()) {
                when {
                    comments.isEmpty() && loading -> SkeletonRows(rows = 7, avatar = 32.dp)
                    comments.isEmpty() -> Text(
                        error ?: tr("No comments yet"), color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.align(Alignment.Center).padding(24.dp),
                    )
                    else -> LazyColumn(Modifier.fillMaxWidth(), state = list) {
                        items(comments, key = { it.id }) { c ->
                            Column {
                                CommentRow(repo, c, 32.dp, canDelete = c.mine || ownPost, like = { like(c) }, reply = { replyTo = c; text = "@${c.user} " }, delete = { deleting = c }, likers = likers?.let { f -> { f(c) } }, openUser = openUser)
                                val shown = replies[c.id].orEmpty()
                                if (open[c.id] == true) shown.forEach { r ->
                                    CommentRow(repo, r, 26.dp, indent = true, canDelete = r.mine || ownPost, like = { like(r) }, reply = { replyTo = r; text = "@${r.user} " }, delete = { deleting = r }, likers = likers?.let { f -> { f(r) } }, openUser = openUser)
                                }
                                val more = c.replies - (if (open[c.id] == true) shown.size else 0)
                                if (c.replies > 0) Text(
                                    when {
                                        open[c.id] != true -> tr("View %1\$s replies", c.replies)
                                        more > 0 && !replyNext[c.id].isNullOrEmpty() -> tr("View %1\$s more replies", more)
                                        else -> tr("Hide replies")
                                    },
                                    color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold,
                                    modifier = Modifier.padding(start = 58.dp, bottom = 8.dp).clickable {
                                        if (open[c.id] == true && (replyNext[c.id].isNullOrEmpty() || more <= 0)) open[c.id] = false else loadReplies(c)
                                    }.padding(vertical = 4.dp),
                                )
                            }
                        }
                        if (loading) item(key = "loading") {
                            Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp)) }
                        }
                    }
                }
            }
            replyTo?.let { r ->
                Row(
                    Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceVariant).padding(start = 16.dp, end = 4.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(tr("Replying to %1\$s", r.user), style = MaterialTheme.typography.bodySmall, modifier = Modifier.weight(1f))
                    IconButton(onClick = { replyTo = null; if (text.trim() == "@${r.user}") text = "" }) { Icon(Icons.Default.Close, contentDescription = tr("Cancel")) }
                }
            }
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                OutlinedTextField(
                    value = text, onValueChange = { text = it.take(2200) },
                    placeholder = { Text(tr("Add a comment…")) },
                    modifier = Modifier.weight(1f).heightIn(min = 48.dp), maxLines = 4, shape = RoundedCornerShape(24.dp),
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send), keyboardActions = KeyboardActions(onSend = { send() }),
                )
                IconButton(onClick = { send() }, enabled = text.isNotBlank() && !sending) {
                    if (sending) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                    else Icon(Icons.AutoMirrored.Filled.Send, contentDescription = tr("Send"), tint = if (text.isNotBlank()) Color(0xFF0095F6) else MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
        }
    }
    likersOf?.let { IgCommentLikersSheet(repo, it) { likersOf = null } }
    deleting?.let { c ->
        ConfirmSheet(
            title = tr("Delete this comment?"),
            confirm = tr("Delete"),
            onDismiss = { deleting = null },
            onConfirm = {
                    scope.launch {
                        runCatching { repo.igDeleteComment(post.id, c.id) }
                            .onSuccess {
                                // A comment goes with its replies, as on Instagram.
                                val gone = 1 + if (c.parent.isEmpty()) (comments.firstOrNull { it.id == c.id }?.replies ?: c.replies) else 0
                                st.comments = (st.comments - gone).coerceAtLeast(0)
                                comments.removeAll { it.id == c.id }
                                replies.remove(c.id)
                                for ((k, v) in replies.toMap()) replies[k] = v.filter { it.id != c.id }
                                if (c.parent.isNotEmpty()) comments.indexOfFirst { it.id == c.parent }.takeIf { it >= 0 }?.let { i ->
                                    comments[i] = comments[i].copy(replies = (comments[i].replies - 1).coerceAtLeast(0))
                                }
                            }
                            .onFailure { Banner.error(it.shown ?: if (tiktok) tr("TikTok refused.") else tr("Instagram refused to delete it.")) }
                    }
            },
        )
    }
    profileOf?.let { TikTokProfilePage(repo, it) { profileOf = null } }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun CommentRow(repo: Repo, c: IgComment, avatar: Dp, indent: Boolean = false, canDelete: Boolean = c.mine, like: () -> Unit, reply: () -> Unit, delete: () -> Unit, likers: (() -> Unit)? = null, openUser: ((IgComment) -> Unit)? = null) {
    Row(
        Modifier.fillMaxWidth()
            // A double tap likes it, a long press deletes it (when it can be), as on Instagram.
            .combinedClickable(onClick = {}, onDoubleClick = { if (!c.liked) like() }, onLongClick = if (canDelete) delete else null)
            .padding(start = if (indent) 58.dp else 14.dp, end = 4.dp, top = 8.dp, bottom = 4.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Box(if (openUser != null) Modifier.clickable { openUser(c) } else Modifier) { Avatar(repo, c.user, c.pic, "", avatar) }
        Column(Modifier.weight(1f).padding(start = 10.dp)) {
            Row(Modifier.then(if (openUser != null) Modifier.clickable { openUser(c) } else Modifier), verticalAlignment = Alignment.CenterVertically) {
                Text(c.user, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (c.verified) Icon(Icons.Default.Verified, contentDescription = tr("Verified"), tint = Color(0xFF0095F6), modifier = Modifier.padding(start = 3.dp).size(12.dp))
                Text(
                    "  " + igAgo(c.ts), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall,
                )
            }
            if (c.text.isNotEmpty()) Text(c.text, style = MaterialTheme.typography.bodyMedium)
            if (c.gif.isNotEmpty()) MediaImage(repo, c.gif, 300, Modifier.padding(top = 4.dp).size(120.dp).clip(RoundedCornerShape(8.dp)), androidx.compose.ui.layout.ContentScale.Crop)
            Row(Modifier.padding(top = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                if (c.likes > 0) Text(
                    tr("%1\$s likes", compactCount(c.likes)), color = MaterialTheme.colorScheme.onSurfaceVariant,
                    style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.padding(end = 14.dp).then(if (likers != null) Modifier.clickable(onClick = likers).padding(vertical = 4.dp) else Modifier),
                )
                Text(
                    tr("Reply"), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.clickable(onClick = reply).padding(vertical = 4.dp),
                )
                if (canDelete) Text(
                    tr("Delete"), color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.padding(start = 14.dp).clickable(onClick = delete).padding(vertical = 4.dp),
                )
            }
        }
        IconButton(onClick = like, modifier = Modifier.size(40.dp)) {
            Icon(
                if (c.liked) Icons.Default.Favorite else Icons.Default.FavoriteBorder, contentDescription = tr("Like"),
                tint = if (c.liked) Color(0xFFFF3040) else MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(16.dp),
            )
        }
    }
}

/** "now", "5 min", "3 h", "2 d", "4 w": how Instagram dates comments. */
internal fun igAgo(ts: Long): String {
    if (ts <= 0) return ""
    val min = (System.currentTimeMillis() - ts) / 60_000
    return when {
        min < 1 -> tr("now")
        min < 60 -> tr("%1\$s min", min)
        min < 24 * 60 -> tr("%1\$s h", min / 60)
        min < 7 * 24 * 60 -> tr("%1\$s d", min / (24 * 60))
        else -> tr("%1\$s w", min / (7 * 24 * 60))
    }
}

// --- The Reels feed ---

/**
 * Instagram's Reels feed to scroll through, endless, starting with [start] when given (a
 * reel opened from a chat goes on with more reels, as in Instagram).
 */
fun igReelsFeed(repo: Repo, start: IgPost? = null): IgFeed = IgFeed { repo.igReelsFeed(it) }.also { f -> start?.let { f.seed(listOf(it)) } }

/** TikTok's For You feed, in the same viewer (its likes, comments and the rest go to TikTok). */
fun ttReelsFeed(repo: Repo): IgFeed = IgFeed { repo.ttFeed(it) }


// --- Sounds ---

/** The sound under a reel or a story's author, as in Instagram: ♪ artist · title, scrolling when long. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun MusicLine(m: app.omnichat.IgMusic, modifier: Modifier = Modifier, onClick: () -> Unit) {
    Row(
        modifier.clip(RoundedCornerShape(12.dp)).clickable(onClick = onClick).padding(vertical = 3.dp, horizontal = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Default.MusicNote, contentDescription = tr("Sound"), tint = Color.White, modifier = Modifier.size(14.dp))
        Text(
            m.label.ifEmpty { tr("Original audio") }, color = Color.White, style = shadowed(MaterialTheme.typography.labelMedium),
            maxLines = 1, modifier = Modifier.padding(start = 4.dp).widthIn(max = 240.dp).basicMarquee(),
        )
    }
}

/**
 * A sound playing on its own (a song on a photo story, or a sound's page): from its start
 * point for its snippet, looped, paused with the app.
 */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
@Composable
internal fun IgSoundPlayer(url: String, play: Boolean, startMs: Long = 0, snippetMs: Long = 0) {
    if (url.isEmpty()) return
    val context = LocalContext.current
    val player = remember(url) {
        androidx.media3.exoplayer.ExoPlayer.Builder(context)
            .setMediaSourceFactory(androidx.media3.exoplayer.source.DefaultMediaSourceFactory(StoryVideoCache.factory(context)))
            .build().apply {
                repeatMode = androidx.media3.common.Player.REPEAT_MODE_ONE
                val item = androidx.media3.common.MediaItem.Builder().setUri(url).apply {
                    if (startMs > 0 || snippetMs > 0) setClippingConfiguration(
                        androidx.media3.common.MediaItem.ClippingConfiguration.Builder().setStartPositionMs(startMs)
                            .apply { if (snippetMs > 0) setEndPositionMs(startMs + snippetMs) }.build(),
                    )
                }.build()
                setMediaItem(item)
                prepare()
            }
    }
    LaunchedEffect(player, play) { player.playWhenReady = play }
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    androidx.compose.runtime.DisposableEffect(player, lifecycle) {
        val observer = androidx.lifecycle.LifecycleEventObserver { _, e ->
            if (e == androidx.lifecycle.Lifecycle.Event.ON_PAUSE) player.playWhenReady = false
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer); player.release() }
    }
}

/**
 * A sound's page, as in Instagram: its cover, title and artist, how many reels use it, a
 * button to hear it, and the reels made with it (a tap plays them one after the other).
 */
@Composable
fun IgAudioScreen(repo: Repo, music: app.omnichat.IgMusic, close: () -> Unit) {
    var known by remember(music.id) { mutableStateOf(music) }
    var count by remember(music.id) { mutableLongStateOf(0L) }
    var listening by remember { mutableStateOf(false) }
    var reels by remember { mutableStateOf<IgPost?>(null) }
    val feed = remember(music.id) {
        IgFeed { next ->
            val (m, n, page) = repo.igAudio(music, next)
            if (m != null && next.isEmpty()) { known = m.copy(audio = m.audio.ifEmpty { music.audio }); count = n }
            page
        }
    }
    LaunchedEffect(feed) { feed.load() }
    IgPage(close, fromRight = true, swipeRight = true) { dismiss ->
        Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = dismiss) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back"), tint = Color.White) }
                Text(tr("Sound"), color = Color.White, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
            }
            Row(Modifier.fillMaxWidth().padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(96.dp).clip(RoundedCornerShape(10.dp)).background(Color.White.copy(alpha = 0.12f)), contentAlignment = Alignment.Center) {
                    if (known.cover.isNotEmpty()) MediaImage(repo, known.cover, 300, Modifier.fillMaxWidth().fillMaxHeight())
                    else Icon(Icons.Default.MusicNote, contentDescription = null, tint = Color.White, modifier = Modifier.size(40.dp))
                }
                Column(Modifier.weight(1f).padding(start = 16.dp)) {
                    Text(known.title.ifEmpty { tr("Original audio") }, color = Color.White, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    if (known.artist.isNotEmpty()) Text(known.artist, color = Color.White.copy(alpha = 0.8f), style = MaterialTheme.typography.bodyMedium)
                    if (count > 0) Text(tr("%1\$s reels", compactCount(count)), color = Color.White.copy(alpha = 0.6f), style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 2.dp))
                    // A song's own file is not always given: its reels then carry it.
                    if (known.audio.isNotEmpty()) androidx.compose.material3.FilledTonalButton(onClick = { listening = !listening }, modifier = Modifier.padding(top = 8.dp)) {
                        Icon(if (listening) Icons.Default.Pause else Icons.Default.PlayArrow, contentDescription = null, modifier = Modifier.size(18.dp))
                        Text(if (listening) tr("Pause") else tr("Listen"), modifier = Modifier.padding(start = 6.dp))
                    }
                }
            }
            IgSoundPlayer(known.audio, listening && reels == null)
            val grid = androidx.compose.foundation.lazy.grid.rememberLazyGridState()
            val nearEnd by remember { derivedStateOf { (grid.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0) >= grid.layoutInfo.totalItemsCount - 6 } }
            LaunchedEffect(nearEnd, feed.posts.size) { if (nearEnd) feed.load() }
            androidx.compose.foundation.lazy.grid.LazyVerticalGrid(
                androidx.compose.foundation.lazy.grid.GridCells.Fixed(3), state = grid,
                horizontalArrangement = Arrangement.spacedBy(2.dp), verticalArrangement = Arrangement.spacedBy(2.dp),
                modifier = Modifier.weight(1f).fillMaxWidth(),
            ) {
                items(feed.posts.size, key = { feed.posts[it].id }) { i ->
                    val p = feed.posts[i]
                    Box(Modifier.fillMaxWidth().aspectRatio(9f / 16).background(Color.White.copy(alpha = 0.08f)).clickable { listening = false; reels = p }) {
                        MediaImage(repo, p.thumb, THUMB_PX, Modifier.fillMaxWidth().fillMaxHeight())
                        if (p.plays > 0) Row(Modifier.align(Alignment.BottomStart).padding(6.dp), verticalAlignment = Alignment.CenterVertically) {
                            Icon(Icons.Default.PlayArrow, contentDescription = null, tint = Color.White, modifier = Modifier.size(14.dp))
                            Text(compactCount(p.plays), color = Color.White, style = shadowed(MaterialTheme.typography.labelSmall))
                        }
                    }
                }
            }
            if (feed.posts.isEmpty()) {
                val why = feed.error
                if (why != null) Box(Modifier.fillMaxWidth().padding(24.dp), contentAlignment = Alignment.Center) { Text(why, color = Color.White) }
                else if (feed.loading) SkeletonGrid(columns = 3, rows = 2)
            }
        }
    }
    reels?.let { ReelsViewer(repo, feed, it) { reels = null } }
}

// --- Publishing ---

/**
 * Publishing on the user's Instagram, as from the app's "+": a photo or a video from the
 * phone, as a post (a video becomes a reel) or a story, with a caption for posts. Several
 * photos picked at once make one carousel post, in the order picked.
 */
@Composable
fun IgPublishDialog(repo: Repo, close: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var picked by remember { mutableStateOf<android.net.Uri?>(null) }
    // The carousel's other photos (empty: one photo or video).
    var more by remember { mutableStateOf<List<android.net.Uri>>(emptyList()) }
    var video by remember { mutableStateOf(false) }
    var story by remember { mutableStateOf(false) }
    var caption by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    val pick = androidx.activity.compose.rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.PickMultipleVisualMedia(20)) { uris ->
        val isVideo = { u: android.net.Uri -> context.contentResolver.getType(u)?.startsWith("video/") == true }
        val photos = uris.filterNot(isVideo)
        when {
            uris.isEmpty() -> if (picked == null) close()
            uris.size > 1 && photos.size >= 2 -> {
                if (photos.size < uris.size) Banner.show(tr("A carousel takes photos only: the videos were left out."), long = true)
                picked = photos.first(); more = photos.drop(1); video = false; story = false
            }
            else -> { picked = uris.first(); more = emptyList(); video = isVideo(uris.first()) }
        }
    }
    LaunchedEffect(Unit) { pick.launch(androidx.activity.result.PickVisualMediaRequest(androidx.activity.result.contract.ActivityResultContracts.PickVisualMedia.ImageAndVideo)) }
    val uri = picked ?: return
    val carousel = more.isNotEmpty()
    MosaikSheet(title = tr("Share on Instagram"), onDismiss = { if (!busy) close() }) { sheet ->
            Column(Modifier.padding(horizontal = 16.dp).padding(top = 14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Box(Modifier.fillMaxWidth().heightIn(max = 220.dp).clip(RoundedCornerShape(12.dp)), contentAlignment = Alignment.Center) {
                    // The phone's own thumbnail of the photo or video.
                    val thumb by androidx.compose.runtime.produceState<android.graphics.Bitmap?>(null, uri) {
                        value = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                            runCatching { context.contentResolver.loadThumbnail(uri, android.util.Size(720, 720), null) }.getOrNull()
                        }
                    }
                    thumb?.let {
                        androidx.compose.foundation.Image(
                            it.asImageBitmap(), contentDescription = null, contentScale = androidx.compose.ui.layout.ContentScale.Crop,
                            modifier = Modifier.fillMaxWidth().aspectRatio(if (video) 9f / 16 else 4f / 5),
                        )
                    }
                    if (video) Icon(Icons.Default.PlayArrow, contentDescription = null, tint = Color.White, modifier = Modifier.size(40.dp))
                    // A carousel: how many photos it has (the first one shown).
                    if (carousel) Text(
                        tr("%1\$s photos", more.size + 1), color = Color.White, style = MaterialTheme.typography.labelMedium,
                        modifier = Modifier.align(Alignment.TopEnd).padding(8.dp).clip(RoundedCornerShape(10.dp))
                            .background(Color.Black.copy(alpha = 0.55f)).padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
                if (!carousel) Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    androidx.compose.material3.FilterChip(!story, onClick = { story = false }, label = { Text(if (video) tr("Reel") else tr("Post")) })
                    androidx.compose.material3.FilterChip(story, onClick = { story = true }, label = { Text(tr("Story")) })
                }
            }
            if (!story) SheetCard {
                SheetField(caption, { caption = it.take(2200) }, tr("Write a caption…"), singleLine = false)
            }
            if (busy) Row(Modifier.padding(start = 22.dp, end = 22.dp, top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                Text(if (video) tr("Sending the video…") else tr("Sharing…"), color = LocalSkin.current.text, modifier = Modifier.padding(start = 10.dp))
            }
            SheetButton(tr("Share"), enabled = !busy, onClick = {
                busy = true
                scope.launch {
                    runCatching {
                        // The picked files, copied where the engine can read them.
                        val files = (listOf(uri) + more).map { u ->
                            val type = context.contentResolver.getType(u).orEmpty()
                            val ext = when { video -> "mp4"; type.endsWith("png") -> "png"; type.endsWith("webp") -> "webp"; else -> "jpg" }
                            val f = java.io.File(context.cacheDir, "ig-publish-${System.nanoTime()}.$ext")
                            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                                context.contentResolver.openInputStream(u)!!.use { i -> f.outputStream().use { i.copyTo(it) } }
                            }
                            f
                        }
                        try {
                            if (carousel) repo.igPublishCarousel(files.map { it.absolutePath }, caption)
                            else repo.igPublish(files.first().absolutePath, video, story, caption)
                        } finally { files.forEach { it.delete() } }
                    }.onSuccess {
                        Banner.done(if (story) tr("Added to your story") else tr("Shared on your profile"))
                        busy = false
                        sheet.close()
                    }.onFailure {
                        busy = false
                        Banner.error(it.shown ?: tr("Instagram refused it."))
                    }
                }
            })
    }
}

// --- One's own posts ---

/** Whether the post is the user's own: its author is [me], the username of the account acting here. */
internal fun IgPost.isMine(me: String): Boolean = owner.isNotEmpty() && owner.equals(me, ignoreCase = true)

/** The username of the account [repo] acts as (a chat's or story's account: [Repo.asIgAccount]). */
@Composable
internal fun rememberIgUsername(repo: Repo): String =
    androidx.compose.runtime.produceState("", repo.igAccount) { value = repo.igMyUsername() }.value

/** "⋯" on one's own post or reel: delete it (asked first), as in Instagram. */
@Composable
internal fun IgOwnPostMenu(repo: Repo, p: IgPost, tint: Color = Color.White, deleted: () -> Unit) {
    if (!p.isMine(rememberIgUsername(repo)) || p.partial) return
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var menu by remember { mutableStateOf(false) }
    var asking by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { menu = true }) { Icon(Icons.Default.MoreVert, contentDescription = tr("More"), tint = tint) }
        androidx.compose.material3.DropdownMenu(menu, onDismissRequest = { menu = false }) {
            androidx.compose.material3.DropdownMenuItem(
                text = { Text(tr("Delete"), color = MaterialTheme.colorScheme.error) },
                onClick = { menu = false; asking = true },
            )
        }
    }
    if (asking) ConfirmSheet(
        title = if (p.kind == "reel") tr("Delete this reel?") else tr("Delete this post?"),
        message = tr("It is deleted from Instagram for everyone."),
        confirm = tr("Delete"),
        onDismiss = { asking = false },
        onConfirm = {
            if (!busy) {
                busy = true
                scope.launch {
                    runCatching { repo.igDeletePost(p.id) }
                        .onSuccess { Banner.done(tr("Deleted")); deleted() }
                        .onFailure { Banner.error(it.shown ?: tr("Instagram refused to delete it.")) }
                    busy = false
                }
            }
        },
    )
}


// --- Who liked it ---

/** The people who liked a post or reel, as under its likes on Instagram (a tap opens a profile). */
@Composable
fun IgLikersSheet(repo: Repo, post: IgPost, close: () -> Unit) =
    IgPeopleSheet(repo, post.id, tr("The author hides who liked it."), close) { repo.igLikers(post.id) to "" }

/** The people who liked a comment (from its "likes" in the comments), more as it scrolls. */
@Composable
fun IgCommentLikersSheet(repo: Repo, commentId: String, close: () -> Unit) =
    IgPeopleSheet(repo, commentId, tr("No likes to show"), close) { next -> repo.igCommentLikers(commentId, next) }

/** A sheet of people under "Likes": [load] gives a page and the next one's cursor ("" at the end). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun IgPeopleSheet(repo: Repo, key: String, empty: String, close: () -> Unit, load: suspend (String) -> Pair<List<app.omnichat.IgUserRow>, String>) {
    var people by remember(key) { mutableStateOf<List<app.omnichat.IgUserRow>?>(null) }
    var next by remember(key) { mutableStateOf("") }
    var loading by remember(key) { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var profile by remember { mutableStateOf<String?>(null) }
    val me by produceState("", repo.igAccount) { value = repo.igMyId() }
    suspend fun page() {
        loading = true
        runCatching { load(next) }
            .onSuccess { (got, more) ->
                val known = people.orEmpty().map { it.id }.toHashSet()
                val fresh = got.filter { it.id !in known }
                people = people.orEmpty() + fresh
                // A cursor that brings nobody new ends the list.
                next = if (fresh.isNotEmpty()) more else ""
            }
            .onFailure { if (people == null) error = it.shown ?: tr("Instagram didn't answer. Try again.") else next = "" }
        loading = false
    }
    LaunchedEffect(key) { page() }
    val state = rememberLazyListState()
    val nearEnd by remember { derivedStateOf { (state.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0) >= state.layoutInfo.totalItemsCount - 3 } }
    LaunchedEffect(nearEnd, next, loading) { if (nearEnd && next.isNotEmpty() && !loading) page() }
    ModalBottomSheet(onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Text(tr("Likes"), style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold, modifier = Modifier.align(Alignment.CenterHorizontally).padding(bottom = 8.dp))
        val list = people
        when {
            error != null -> Text(error!!, modifier = Modifier.padding(24.dp))
            list == null -> SkeletonRows(rows = 6, avatar = 44.dp)
            list.isEmpty() -> Text(empty, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(24.dp))
            else -> LazyColumn(Modifier.fillMaxWidth().heightIn(max = 560.dp), state = state) {
                items(list, key = { it.id }) { u ->
                    Row(
                        Modifier.fillMaxWidth().clickable { profile = u.username }.padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Avatar(repo, u.username, u.pic, "", 44.dp)
                        Column(Modifier.weight(1f).padding(start = 12.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Text(u.username, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                if (u.verified) Icon(Icons.Default.Verified, contentDescription = tr("Verified"), tint = Color(0xFF0095F6), modifier = Modifier.padding(start = 3.dp).size(14.dp))
                            }
                            if (u.name.isNotEmpty()) Text(u.name, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        if (me.isNotEmpty() && u.id != me) IgFollowButton(repo, u.id, u.username, app.omnichat.IgFollowState(u.following, false))
                    }
                }
                if (loading) item(key = "loading") {
                    Box(Modifier.fillMaxWidth().padding(16.dp), contentAlignment = Alignment.Center) { CircularProgressIndicator(Modifier.size(24.dp)) }
                }
            }
        }
    }
    profile?.let { InstagramProfileDialog(repo, it) { profile = null } }
}

// --- Stories that mention the user ---

/**
 * "Add to your story", for a story the user was mentioned in (Instagram's button): the story's
 * picture goes on the user's own story with its author's name, which mentions them back.
 */
@Composable
fun AddToMyStoryButton(repo: Repo, picture: String, ownerId: String, ownerName: String, modifier: Modifier = Modifier, light: Boolean = true, busyChanged: (Boolean) -> Unit = {}, done: (String?) -> Unit = {}) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var added by remember(picture) { mutableStateOf(false) }
    Row(
        modifier.clip(RoundedCornerShape(22.dp)).background(if (light) Color.White.copy(alpha = 0.92f) else Color.Gray.copy(alpha = 0.25f))
            .clickable(enabled = !busy && !added) {
                busy = true
                busyChanged(true)
                scope.launch {
                    runCatching { repo.igAddToMyStory(picture, ownerId, ownerName) }
                        .onSuccess { added = true; Banner.done(tr("Added to your story")); done(null) }
                        .onFailure { Banner.error(it.shown ?: tr("Instagram refused.")); done(it.shown) }
                    busy = false
                    busyChanged(false)
                }
            }
            .padding(horizontal = 16.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (busy) CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
        Text(
            if (added) tr("Added to your story") else tr("Add to your story"),
            color = if (light) Color.Black else MaterialTheme.colorScheme.onSurface,
            style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.padding(start = if (busy) 8.dp else 0.dp),
        )
    }
}

/** Under a "mentioned you in their story" message: Instagram's words, and the button while the story lasts. */
@Composable
fun StoryMentionActions(repo: Repo, share: org.json.JSONObject) {
    val url = share.optString("url")
    val ownerId = android.net.Uri.parse(url).getQueryParameter("reel_id").orEmpty()
    val storyId = share.optString("code")
    // The author's username: from the story's link (/stories/<user>/<pk>), else the card's title.
    val segs = android.net.Uri.parse(url).pathSegments
    var author by remember(storyId) { mutableStateOf(segs.getOrNull(segs.indexOf("stories") + 1)?.takeIf { "stories" in segs } ?: share.optString("author")) }
    var picture by remember(storyId) { mutableStateOf<String?>(null) }
    var gone by remember(storyId) { mutableStateOf(false) }
    LaunchedEffect(storyId) {
        if (ownerId.isEmpty() || storyId.isEmpty()) { gone = true; return@LaunchedEffect }
        val item = runCatching { repo.igMentionedStory(ownerId, storyId) }.getOrNull()
        if (item == null) gone = true else {
            item.content.optString("ig_owner_username").takeIf { it.isNotEmpty() }?.let { author = it }
            picture = item.content.optString("thumbnail_url").ifEmpty { item.mediaUrl }
        }
    }
    Column(Modifier.padding(start = 14.dp, end = 14.dp, bottom = 12.dp)) {
        Text(
            share.optString("eyebrow").ifEmpty { tr("Mentioned you in their story") },
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        val pic = picture
        if (pic != null) AddToMyStoryButton(repo, pic, ownerId, author, Modifier.padding(top = 8.dp), light = false)
        else if (gone) Text(tr("This story is no longer available."), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 6.dp))
    }
}
