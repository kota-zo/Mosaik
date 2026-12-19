package app.omnichat.ui

import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.material.icons.filled.Close
import app.omnichat.shown
import app.omnichat.tr
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material.icons.filled.Image
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Collections
import androidx.compose.material.icons.filled.OpenInNew
import androidx.compose.material.icons.filled.FavoriteBorder
import androidx.compose.material.icons.filled.Movie
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ListItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.IgHighlight
import app.omnichat.IgNote
import app.omnichat.IgPost
import app.omnichat.IgRequest
import app.omnichat.Message
import app.omnichat.Repo
import app.omnichat.StatusGroup
import kotlinx.coroutines.launch
import org.json.JSONObject

// --- Notes ---

/**
 * Instagram notes above the chats, as in the app's inbox: the user's own note first (tap to
 * write, change or delete it), then the notes of the people they follow.
 */
@Composable
fun NotesRow(repo: Repo, notes: List<IgNote>, myPic: String = "", followRequests: Int = 0, openFollowRequests: () -> Unit = {}, changed: () -> Unit) {
    var editing by remember { mutableStateOf(false) }
    var listening by remember { mutableStateOf<IgNote?>(null) }
    val context = LocalContext.current
    val camera = remember(context) { instagramEntry(context, instants = true) }
    val mine = notes.firstOrNull { it.mine }
    Box(Modifier.fillMaxWidth().padding(top = 4.dp)) {
        // The notes scroll under the heart: they run to the screen's edge and fade out
        // where the heart sits, as Instagram does.
        LazyRow(
            Modifier.fillMaxWidth()
                .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
                .drawWithContent {
                    drawContent()
                    // Gone under the heart: a picture half seen behind it read as a bug.
                    val clear = 80.dp.toPx() // the heart and its count badge
                    val fade = 36.dp.toPx()
                    drawRect(
                        Brush.horizontalGradient(
                            0f to Color.Black,
                            ((size.width - clear - fade) / size.width) to Color.Black,
                            ((size.width - clear) / size.width) to Color.Transparent,
                            1f to Color.Transparent,
                        ),
                        blendMode = BlendMode.DstIn,
                    )
                },
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.Bottom,
            contentPadding = PaddingValues(start = 12.dp, end = 72.dp),
        ) {
            item(key = "mine") { NoteBubble(repo, mine?.label() ?: tr("+ Note"), tr("Your note"), mine?.pic?.ifEmpty { null } ?: myPic, faded = mine == null) { editing = true } }
            if (camera != null) item(key = "instagram-instants") {
                Column(
                    Modifier.width(80.dp).clip(RoundedCornerShape(16.dp)).clickable { openInstagramEntry(context, camera) },
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Box(Modifier.size(52.dp).clip(CircleShape).background(MaterialTheme.colorScheme.primaryContainer),
                        contentAlignment = Alignment.Center) {
                        Icon(Icons.Default.Collections, contentDescription = null, tint = MaterialTheme.colorScheme.onPrimaryContainer)
                    }
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(tr("Instants"), style = MaterialTheme.typography.labelSmall)
                        Spacer(Modifier.width(3.dp))
                        Icon(Icons.Default.OpenInNew, contentDescription = tr("Open in Instagram"), modifier = Modifier.size(12.dp))
                    }
                }
            }
            items(notes.filter { !it.mine }, key = { it.id }) { n ->
                NoteBubble(repo, n.label(), n.name.ifEmpty { n.username }, n.pic) { if (n.audio.isNotEmpty()) listening = n }
            }
        }
        // Follow requests: Instagram's heart, with how many wait, over the notes' right end.
        Box(Modifier.align(Alignment.CenterEnd).padding(end = 12.dp).size(52.dp)) {
            Box(
                Modifier.align(Alignment.Center).size(48.dp).clip(CircleShape).clickable(onClick = openFollowRequests),
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.Default.FavoriteBorder, contentDescription = tr("Follow requests"), modifier = Modifier.size(28.dp)) }
            // The count sits on the heart's corner, outside the round touch area (not clipped).
            if (followRequests > 0) Box(
                Modifier.align(Alignment.TopEnd).heightIn(min = 18.dp).widthIn(min = 18.dp).clip(RoundedCornerShape(9.dp))
                    .background(Color(0xFFFF3040)).padding(horizontal = 4.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    if (followRequests > 9) "9+" else "$followRequests", color = Color.White, fontWeight = FontWeight.Bold,
                    style = MaterialTheme.typography.labelSmall.copy(fontSize = 11.sp, lineHeight = 13.sp),
                )
            }
        }
    }
    if (editing) NoteDialog(repo, mine, close = { editing = false }, changed = changed)
    listening?.let { MusicNoteDialog(repo, it) { listening = null } }
}

/** What a note bubble shows: its words, and the song of a music note. */
private fun IgNote.label(): String = listOf(
    text,
    if (song.isNotEmpty()) "♪ $song" + (if (artist.isNotEmpty()) tr(" · %1\$s", artist) else "") else "",
).filter { it.isNotBlank() }.joinToString("\n").ifEmpty { "…" }

/**
 * A music note opened: the cover, the song and its artist, and the clip the author chose
 * (30 s from where they set it), as in the Instagram app.
 */
@Composable
private fun MusicNoteDialog(repo: Repo, note: IgNote, close: () -> Unit) {
    var playing by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val player = remember { android.media.MediaPlayer() }
    androidx.compose.runtime.DisposableEffect(note.id) {
        player.setAudioAttributes(
            android.media.AudioAttributes.Builder().setUsage(android.media.AudioAttributes.USAGE_MEDIA)
                .setContentType(android.media.AudioAttributes.CONTENT_TYPE_MUSIC).build(),
        )
        player.setOnPreparedListener { it.seekTo(note.startMs.toInt()); it.start(); playing = true }
        player.setOnCompletionListener { playing = false }
        player.setOnErrorListener { _, what, _ -> error = tr("Can't play this song (%1\$s)", what); playing = false; true }
        runCatching { player.setDataSource(note.audio); player.prepareAsync() }.onFailure { error = it.shown }
        onDispose { runCatching { player.stop() }; player.release() }
    }
    // Stop at the end of the clip.
    LaunchedEffect(playing) {
        if (playing) {
            kotlinx.coroutines.delay(30_000)
            runCatching { player.pause() }
            playing = false
        }
    }
    val skin = LocalSkin.current
    MosaikSheet(title = note.name.ifEmpty { note.username }, onDismiss = close) { _ ->
        Column(horizontalAlignment = Alignment.CenterHorizontally, modifier = Modifier.fillMaxWidth().padding(horizontal = 22.dp, vertical = 12.dp)) {
            if (note.cover.isNotEmpty()) MediaImage(repo, note.cover, 600, Modifier.size(180.dp).clip(RoundedCornerShape(8.dp)), ContentScale.Crop)
            Text(note.song, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.padding(top = 8.dp))
            if (note.artist.isNotEmpty()) Text(note.artist, style = MaterialTheme.typography.bodyMedium, color = skin.textDim)
            if (note.text.isNotEmpty()) Text(note.text, color = skin.text, modifier = Modifier.padding(top = 8.dp))
            error?.let { Text(it, color = MaterialTheme.colorScheme.error, style = MaterialTheme.typography.bodySmall) }
        }
        SheetButton(if (playing) tr("Pause") else tr("Play"), onClick = {
            if (playing) { runCatching { player.pause() }; playing = false }
            else { runCatching { player.seekTo(note.startMs.toInt()); player.start() }; playing = true }
        })
    }
}

@Composable
private fun NoteBubble(repo: Repo, text: String, name: String, pic: String, faded: Boolean = false, onClick: () -> Unit) {
    // As in Instagram: a large photo, the note's bubble resting on its top edge.
    Column(Modifier.width(80.dp).clickable(onClick = onClick), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.width(80.dp).height(104.dp)) {
            Box(Modifier.align(Alignment.BottomCenter)) { Avatar(repo, name, pic, "", 66.dp) }
            Surface(
                shape = RoundedCornerShape(14.dp),
                color = MaterialTheme.colorScheme.surfaceContainerHighest,
                shadowElevation = 2.dp,
                modifier = Modifier.align(Alignment.TopCenter).widthIn(min = 44.dp, max = 80.dp),
            ) {
                Text(
                    text, maxLines = 3, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center,
                    style = MaterialTheme.typography.labelSmall.copy(lineHeight = 13.sp),
                    color = if (faded) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 5.dp),
                )
            }
        }
        Text(
            name, style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis,
            color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(top = 3.dp),
        )
    }
}

@Composable
private fun NoteDialog(repo: Repo, mine: IgNote?, close: () -> Unit, changed: () -> Unit) {
    val scope = rememberCoroutineScope()
    var text by remember { mutableStateOf(mine?.text.orEmpty()) }
    var error by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    MosaikSheet(title = tr("Your note"), onDismiss = close) { sheet ->
        fun run(block: suspend () -> Unit) {
            busy = true
            scope.launch {
                runCatching { block() }.onSuccess { sheet.close { changed() } }.onFailure { error = it.shown; busy = false }
            }
        }
        SheetText(tr("Seen for 24 h by the followers you follow back."))
        SheetCard {
            SheetField(text, { if (it.length <= 60) text = it }, tr("Share a thought…"))
        }
        SheetText(tr("%1\$s/60", text.length))
        error?.let { SheetText(it) }
        SheetButton(tr("Share"), onClick = { run { repo.igSetNote(text) } }, enabled = !busy && text.isNotBlank() && text != mine?.text)
        if (mine != null) SheetButton(tr("Delete"), onClick = { run { repo.igDeleteNote(mine.id) } }, destructive = true, primary = false, enabled = !busy)
    }
}

// --- Message requests ---

/** The "Message requests" entry of the inbox. */
@Composable
fun RequestsEntry(count: Int, onClick: () -> Unit) {
    ListItem(
        headlineContent = { Text(tr("Instagram message requests")) },
        supportingContent = { Text(if (count == 1) tr("1 request") else tr("%1\$s requests", count)) },
        modifier = Modifier.clickable(onClick = onClick),
    )
}

/**
 * Instagram message requests: who wrote and their first words, with Accept (the chat
 * joins the inbox) and Delete. Opening the list tells no one.
 */
@Composable
fun InstagramRequestsDialog(repo: Repo, initial: List<IgRequest>, close: () -> Unit, changed: () -> Unit) {
    val scope = rememberCoroutineScope()
    val requests = remember { mutableStateListOf<IgRequest>().apply { addAll(initial) } }
    var error by remember { mutableStateOf<String?>(null) }
    var profileOf by remember { mutableStateOf<String?>(null) }
    fun answer(r: IgRequest, accept: Boolean) {
        scope.launch {
            runCatching { repo.igAnswerRequest(r.threadId, accept) }
                .onSuccess { requests.remove(r); changed() }
                .onFailure { error = it.shown }
        }
    }
    AdaptiveDialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).systemBarsPadding()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = close) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back")) }
                Text(tr("Message requests"), style = MaterialTheme.typography.titleMedium)
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(horizontal = 16.dp)) }
            LazyColumn(Modifier.fillMaxSize()) {
                if (requests.isEmpty()) item { Text(tr("No requests."), Modifier.padding(24.dp)) }
                val (shown, hidden) = requests.partition { !it.hidden }
                listOf("" to shown, tr("Hidden requests") to hidden).forEach { (title, list) ->
                    if (title.isNotEmpty() && list.isNotEmpty()) item(key = title) {
                        Text(title, style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary, modifier = Modifier.padding(16.dp, 12.dp, 16.dp, 4.dp))
                    }
                    items(list, key = { it.threadId }) { r ->
                        val first = r.users.firstOrNull()
                        Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp)) {
                            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.clickable { first?.let { profileOf = it.username } }) {
                                Avatar(repo, r.title, first?.pic.orEmpty(), "", 44.dp)
                                Column(Modifier.padding(start = 12.dp).weight(1f)) {
                                    Text(r.title, fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    if (first != null && !r.group) Text("@" + first.username, style = MaterialTheme.typography.labelMedium)
                                    if (r.preview.isNotEmpty()) Text(r.preview, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
                                }
                                if (r.ts > 0) Text(formatTime(r.ts), style = MaterialTheme.typography.labelSmall)
                            }
                            Row(Modifier.align(Alignment.End)) {
                                TextButton(onClick = { answer(r, false) }) { Text(tr("Delete")) }
                                TextButton(onClick = { answer(r, true) }) { Text(tr("Accept")) }
                            }
                        }
                    }
                }
            }
        }
    }
    profileOf?.let { InstagramProfileDialog(repo, it) { profileOf = null } }
}

// --- Pinned messages ---

/** The pinned messages of a chat, newest pin first: tap to see it, ✕ to unpin. */
@Composable
fun PinnedBar(pinned: List<Message>, open: (Message) -> Unit, unpin: (Message) -> Unit) {
    var index by remember(pinned.size) { mutableStateOf(0) }
    val msg = pinned.getOrNull(index) ?: return
    Row(
        Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surfaceVariant)
            .clickable { open(msg); index = (index + 1) % pinned.size }.padding(horizontal = 12.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("📌", Modifier.padding(end = 8.dp))
        Column(Modifier.weight(1f)) {
            Text(
                if (pinned.size > 1) tr("Pinned message %1\$s of %2\$s", index + 1, pinned.size) else tr("Pinned message"),
                style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.primary,
            )
            Text(tr("%1\$s: %2\$s", msg.senderName, msg.preview()), maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall)
        }
        TextButton(onClick = { unpin(msg) }) { Text(tr("Unpin")) }
    }
}

// --- Shared posts and reels ---

// The optional segment before is a username (instagram.com/<user>/p/<code>), never "share":
// a /share/reel/<token> link would otherwise read its token as a shortcode (another post).
private val postUrl = Regex("""instagram\.com/(?:(?!share/)[^/\s?#]+/)?(p|reel|reels|tv|share(?:/(?:p|reel|reels))?)/([A-Za-z0-9_-]+)""")

/**
 * The card of a shared post, reel, profile or story, as the engine fills it: kind, code,
 * url, image, video, w, h, author, author_avatar, caption, gone (and, once the post has been
 * read: id, likes, comments, ts, carousel).
 */
fun Message.igShare(): JSONObject? = content.optJSONObject("com.omnichat.ig_share")

/**
 * ("p" or "reel", shortcode) when the message is a shared Instagram post or reel. The
 * shortcode is empty when the share carries no instagram.com link (the card then opens the
 * share's own link, if any).
 */
fun Message.igPostRef(): Pair<String, String>? {
    igShare()?.let { s ->
        when (s.optString("kind")) {
            "reel" -> return "reel" to s.optString("code")
            "post", "carousel" -> return "p" to s.optString("code")
        }
    }
    // The Go engine's fields.
    val xma = content.optJSONObject("fi.mau.omnichat.xma")
    val links = listOf(
        content.optString("external_url"), xma?.optString("cta_url").orEmpty(), xma?.optString("action_url").orEmpty(), body,
    )
    val kindHint = xma?.optString("content_type").orEmpty().lowercase()
    val video = msgType == "m.video" || xma?.optString("playable").orEmpty().isNotEmpty() || "clip" in kindHint || "reel" in kindHint
    links.firstNotNullOfOrNull { postUrl.find(it) }?.let { m ->
        val seg = m.groupValues[1]
        return (if ((seg == "p" || seg == "share/p") && !video) "p" else "reel") to m.groupValues[2]
    }
    // No link: a post share still has its author (and often its caption) above the picture.
    val isShare = content.has("fi.mau.omnichat.post_author") || content.has("com.beeper.meta.full_post_title") || xma != null
    if (!isShare || (msgType != "m.image" && msgType != "m.video")) return null
    return (if (video) "reel" else "p") to ""
}

/** The username when the message shares an Instagram profile. */
fun Message.igProfileRef(): String? = igShare()?.takeIf { it.optString("kind") == "profile" }?.optString("code")?.ifEmpty { null }

/** Where a shared post opens: its instagram.com page, or the share's own link. */
private fun Message.igPostLink(ref: Pair<String, String>): String {
    igShare()?.optString("url")?.takeIf { it.startsWith("https://") }?.let { return it }
    if (ref.second.isNotEmpty()) return "https://www.instagram.com/${ref.first}/${ref.second}/"
    val xma = content.optJSONObject("fi.mau.omnichat.xma")
    return listOf(content.optString("external_url"), xma?.optString("cta_url").orEmpty(), xma?.optString("action_url").orEmpty(), xma?.optString("native_url").orEmpty())
        .firstOrNull { it.startsWith("http") || it.startsWith("instagram://") }.orEmpty()
}

/** The shared post as the post viewer shows it, once the engine has read it (same fields). */
private fun JSONObject.asIgPost(url: String): IgPost? {
    if (optString("id").isEmpty() || optString("image").isEmpty()) return null
    val copy = JSONObject(toString()).put("url", url)
    if (copy.optString("owner").isEmpty()) copy.put("owner", copy.optString("author"))
    if (copy.optString("owner_pic").isEmpty()) copy.put("owner_pic", copy.optString("author_avatar"))
    // Refresh in the background if a reel has no video yet or if the signed CDN link is expiring.
    val img = copy.optString("image")
    val expiryHex = Regex("""[?&]oe=([0-9a-fA-F]+)""").find(img)?.groupValues?.getOrNull(1)
    val expired = expiryHex?.toLongOrNull(16)?.let { it < System.currentTimeMillis() / 1000 + 3600 } == true
    if (expired || (copy.optString("kind") == "reel" && copy.optString("video").isEmpty())) {
        copy.put("partial", true)
    }
    return IgPost.parse(copy)
}

/**
 * A post or reel known only by its link (a share, an address in a message), for the post
 * viewer: it shows what is known at once and reads the rest by the shortcode.
 */
fun igPostOfLink(
    kind: String, code: String, url: String, image: String = "", video: String = "", w: Int = 0, h: Int = 0,
    owner: String = "", ownerPic: String = "", caption: String = "",
): IgPost = IgPost(
    id = code, code = code, url = url, kind = kind, image = image, video = video, caption = caption, likes = 0, comments = 0,
    ts = 0, pinned = false, carousel = emptyList(), thumb = image, w = w, h = h, owner = owner, ownerPic = ownerPic, partial = true,
)

/**
 * Instagram post and reel addresses tapped in [content] (message text, link previews) open in
 * the post viewer, in the app; other addresses go where they did.
 */
@Composable
fun InstagramLinksInApp(repo: Repo, content: @Composable () -> Unit) {
    val system = androidx.compose.ui.platform.LocalUriHandler.current
    var post by remember { mutableStateOf<IgPost?>(null) }
    var tiktok by remember { mutableStateOf<String?>(null) }
    val handler = remember(system) {
        object : androidx.compose.ui.platform.UriHandler {
            override fun openUri(uri: String) {
                val p = igPostOfUrl(uri)
                val tt = tiktokVideoOf(uri)
                if (p != null) post = p
                else if (tt != null) tiktok = tt
                else runCatching { system.openUri(app.omnichat.Shield.cleanToOpen(uri)) }
            }
        }
    }
    androidx.compose.runtime.CompositionLocalProvider(androidx.compose.ui.platform.LocalUriHandler provides handler) { content() }
    post?.let { PostViewer(repo, it) { post = null } }
    tiktok?.let { TikTokViewer(repo, it) { tiktok = null } }
}

/** The post or reel an instagram.com address points at, or null for any other address. */
fun igPostOfUrl(url: String): IgPost? {
    val m = postUrl.find(url) ?: return null
    if (!Regex("""^https?://(www\.|m\.)?instagram\.com/""").containsMatchIn(url)) return null
    val seg = m.groupValues[1]
    val code = m.groupValues[2]
    val kind = if (seg == "p" || seg == "share/p") "post" else "reel"
    val target = if (seg.startsWith("share")) url else "https://www.instagram.com/${if (kind == "post") "p" else "reel"}/$code/"
    val idOrUrl = if (seg.startsWith("share")) url else code
    return igPostOfLink(kind, idOrUrl, target)
}

private val cardColor @Composable get() = if (androidx.compose.foundation.isSystemInDarkTheme()) Color(0xFF262626) else Color(0xFFEFEFEF)

/**
 * A post or reel shared in a chat, as the Instagram app shows it: a card with the author
 * (photo and name), the picture in its proportions (reel and carousel marks), then the
 * author and caption. A reel plays when tapped, a post opens in the post viewer (or on
 * Instagram when not read yet).
 */
@Composable
fun PostCard(repo: Repo, msg: Message, ref: Pair<String, String>) {
    val context = LocalContext.current
    var playing by remember { mutableStateOf(false) }
    var viewing by remember { mutableStateOf<IgPost?>(null) }
    val share = msg.igShare()
    // A link pasted in another network's chat (a WhatsApp group): only its address is known,
    // so the post is read from Instagram (when connected) for its picture, author and caption.
    var looked by remember(ref) { mutableStateOf<IgPost?>(null) }
    if (share == null && ref.second.isNotEmpty() && msg.content.optString("msgtype") == "m.text") {
        androidx.compose.runtime.LaunchedEffect(ref) {
            looked = runCatching { repo.igMedia(ref.second) }.getOrNull()?.takeIf { it.image.isNotEmpty() || it.owner.isNotEmpty() }
        }
    }
    val found = looked
    val s = { k: String ->
        share?.optString(k).orEmpty().ifEmpty {
            when (k) {
                "author" -> found?.owner.orEmpty()
                "author_avatar" -> found?.ownerPic.orEmpty()
                "caption" -> found?.caption.orEmpty()
                "image" -> found?.image.orEmpty()
                "video" -> found?.video.orEmpty()
                else -> ""
            }
        }
    }
    // The Go engine's fields, when the message came from it.
    val title = msg.content.optString("com.beeper.meta.full_post_title")
    val caption = s("caption").ifEmpty { msg.content.optString("com.beeper.meta.caption_body_text") }
    val author = s("author").ifEmpty { msg.content.optString("fi.mau.omnichat.post_author") }
        .ifEmpty { title.substringBefore(' ').takeIf { title.isNotEmpty() && caption.isNotEmpty() }.orEmpty() }
    val authorPic = s("author_avatar").ifEmpty { msg.content.optString("fi.mau.omnichat.post_author_avatar") }
    val image = s("image")
        .ifEmpty { msg.content.optJSONArray("com.beeper.linkpreviews")?.optJSONObject(0)?.optString("og:image").orEmpty() }
        .ifEmpty { if (msg.msgType == "m.image") msg.mediaUrl else msg.content.optJSONObject("info")?.optString("thumbnail_url").orEmpty() }
    val video = s("video").ifEmpty { if (msg.msgType == "m.video") msg.mediaUrl else "" }
    val kind = s("kind").ifEmpty { if (ref.first == "reel") "reel" else "post" }
    val gone = share?.optBoolean("gone") == true
    // The engine reads the post after the message came: its author's place is kept meanwhile.
    val loading = share != null && !gone && share.optString("id").isEmpty() && ref.second.isNotEmpty()
    val (w, h) = (share?.optInt("w") ?: found?.w ?: 0) to (share?.optInt("h") ?: found?.h ?: 0)
    val ratio = (if (w > 0 && h > 0) w.toFloat() / h else if (kind == "reel") 9f / 16 else 4f / 5).coerceIn(0.6f, 1.91f)
    val url = msg.igPostLink(ref)
    val open = { if (url.isNotEmpty()) Links.open(context, app.omnichat.Shield.cleanToOpen(url)); Unit }
    Column(
        Modifier.width(250.dp).clip(RoundedCornerShape(20.dp)).background(cardColor).clickable {
            // Opened here, in the post viewer: read in full when only its card is known yet.
            val post = share?.asIgPost(url) ?: found ?: ref.second.takeIf { it.isNotEmpty() && !gone }?.let { code ->
                val lookup = if (ref.first == "share" || url.contains("/share/")) url else code
                igPostOfLink(if (kind == "post") "post" else kind, lookup, url, image, video, w, h, author, authorPic, caption)
            }
            when {
                post != null -> viewing = post
                video.isNotEmpty() -> playing = true
                else -> open()
            }
        },
    ) {
        if (author.isNotEmpty() || loading) Row(Modifier.padding(horizontal = 12.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            if (author.isNotEmpty()) {
                Avatar(repo, author, authorPic, "", 32.dp)
                Text(author, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(start = 10.dp))
            } else {
                Box(Modifier.size(32.dp).clip(CircleShape).background(Color.Gray.copy(alpha = 0.3f)))
                Box(Modifier.padding(start = 10.dp).width(96.dp).height(12.dp).clip(RoundedCornerShape(6.dp)).background(Color.Gray.copy(alpha = 0.3f)))
            }
        }
        // The picture's place is sized before it arrives, so the chat doesn't jump.
        Box(
            Modifier.fillMaxWidth().aspectRatio(ratio).background(Brush.verticalGradient(listOf(Color(0xFF3A3A3A), Color(0xFF161616)))),
            contentAlignment = Alignment.Center,
        ) {
            val shown = image.isNotEmpty() && MediaImage(repo, image, 1080, Modifier.fillMaxSize(), ContentScale.Crop, fadeIn = true)
            if (!shown) Icon(
                if (kind == "reel") Icons.Default.Movie else Icons.Default.Image, contentDescription = null,
                tint = Color.White.copy(alpha = 0.85f), modifier = Modifier.size(44.dp),
            )
            if (shown && video.isNotEmpty() && kind == "reel") Box(Modifier.size(56.dp).clip(CircleShape).background(Color.Black.copy(alpha = 0.45f)), contentAlignment = Alignment.Center) {
                Icon(Icons.Default.PlayArrow, contentDescription = tr("Play"), tint = Color.White, modifier = Modifier.size(34.dp))
            }
            // The reel / carousel mark in the corner, as on Instagram.
            if (kind == "reel" || kind == "carousel") Icon(
                if (kind == "reel") Icons.Default.Movie else Icons.Default.Collections, contentDescription = if (kind == "reel") tr("Reel") else null, tint = Color.White,
                modifier = Modifier.align(Alignment.TopEnd).padding(10.dp).size(22.dp),
            )
        }
        val text = caption.ifEmpty { title.takeIf { it != author }.orEmpty() }
        if (text.isNotEmpty()) Text(
            androidx.compose.ui.text.buildAnnotatedString {
                if (author.isNotEmpty()) {
                    pushStyle(androidx.compose.ui.text.SpanStyle(fontWeight = FontWeight.SemiBold)); append(author); pop()
                    append(" ")
                }
                append(text.removePrefix(author).trimStart(' ', ':'))
            },
            maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
        )
        // Nothing known about the post: say what it is and where it opens, as Instagram's
        // own card does for a post it cannot preview.
        val unavailable = gone && image.isEmpty()
        if (text.isEmpty() && (author.isEmpty() || unavailable) && !loading) Text(
            when {
                unavailable -> tr("This post is unavailable")
                kind == "reel" -> tr("View reel on Instagram")
                else -> tr("View post on Instagram")
            },
            style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.SemiBold,
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
        )
        // Words sent with the link, if any.
        val words = msg.body.lines().filter { it.isNotBlank() && !postUrl.containsMatchIn(it) && it != caption && it != title && !it.startsWith("http") }
        words.forEach { Text(it, modifier = Modifier.padding(start = 14.dp, end = 14.dp, bottom = 10.dp)) }
        // A story that mentions the user: "Add to your story", as on Instagram.
        if (share?.optBoolean("mention") == true) StoryMentionActions(repo, share)
    }
    if (playing) VideoPlayerDialog(repo, video) { playing = false }
    viewing?.let { PostViewer(repo, it) { viewing = null } }
}

/** A profile shared in a chat: its photo, name and a button to see it, as on Instagram. */
@Composable
fun ProfileShareCard(repo: Repo, msg: Message, username: String) {
    var open by remember { mutableStateOf(false) }
    val share = msg.igShare()
    val name = share?.optString("author").orEmpty().ifEmpty { username }
    val pic = share?.optString("image").orEmpty().ifEmpty { share?.optString("author_avatar").orEmpty() }
    Column(
        Modifier.width(220.dp).clip(RoundedCornerShape(20.dp)).background(cardColor).clickable { open = true }.padding(16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Avatar(repo, name, pic, "", 72.dp)
        Text(name, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 8.dp))
        if (name != username) Text("@$username", style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Box(
            Modifier.padding(top = 12.dp).fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(Color.Gray.copy(alpha = 0.25f)).padding(vertical = 8.dp),
            contentAlignment = Alignment.Center,
        ) { Text(tr("View profile"), fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyMedium) }
    }
    if (open) InstagramProfileDialog(repo, username) { open = false }
}

// --- Profile highlights and posts ---

/**
 * The highlights under an account's bio, as on Instagram: round covers with their name;
 * tap one to watch it (no "seen" is sent). Nothing shows while loading or when there are none.
 */
@Composable
fun HighlightsRow(repo: Repo, userId: String) {
    var highlights by remember(userId) { mutableStateOf<List<IgHighlight>>(emptyList()) }
    var open by remember { mutableStateOf<Int?>(null) }
    // Covers are read before the row appears, so it comes in whole instead of filling in.
    LaunchedEffect(userId) {
        runCatching { repo.igHighlights(userId) }.onSuccess { list ->
            list.take(6).forEach { preloadImage(repo, it.cover, 240) }
            highlights = list
        }
    }
    if (highlights.isEmpty()) return
    val groups = remember(highlights) {
        highlights.map { StatusGroup("", it.id, it.title, it.cover, "instagram", true, 0, emptyList()) }
    }
    LazyRow(horizontalArrangement = Arrangement.spacedBy(14.dp), modifier = Modifier.padding(vertical = 10.dp)) {
        items(highlights.size, key = { highlights[it].id }) { i ->
            val h = highlights[i]
            Column(Modifier.width(68.dp).clickable { open = i }, horizontalAlignment = Alignment.CenterHorizontally) {
                Box(
                    Modifier.size(66.dp).border(1.dp, MaterialTheme.colorScheme.outlineVariant, CircleShape).padding(4.dp)
                        .clip(CircleShape).background(MaterialTheme.colorScheme.surfaceVariant),
                ) { MediaImage(repo, h.cover, 240, Modifier.fillMaxSize(), ContentScale.Crop, fadeIn = true) }
                Text(h.title, style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 4.dp))
            }
        }
    }
    open?.let { start ->
        StoryViewer(repo, groups, start) { open = null }
    }
}

// --- Follow requests ---

/** People asking to follow the account, with Confirm and Delete as on Instagram. */
@Composable
fun FollowRequestsDialog(repo: Repo, initial: List<app.omnichat.IgUser>, close: () -> Unit, changed: () -> Unit) {
    val scope = rememberCoroutineScope()
    val users = remember { mutableStateListOf<app.omnichat.IgUser>().apply { addAll(initial) } }
    var error by remember { mutableStateOf<String?>(null) }
    var profileOf by remember { mutableStateOf<app.omnichat.IgUser?>(null) }
    fun answer(u: app.omnichat.IgUser, approve: Boolean) {
        scope.launch {
            runCatching { repo.igAnswerFollow(u.id, approve) }
                .onSuccess { users.remove(u); changed() }
                .onFailure { error = it.shown }
        }
    }
    AdaptiveDialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Column(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background).systemBarsPadding()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = close) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = tr("Back")) }
                Text(tr("Follow requests"), style = MaterialTheme.typography.titleMedium)
            }
            error?.let { Text(it, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(horizontal = 16.dp)) }
            LazyColumn(Modifier.fillMaxSize()) {
                if (users.isEmpty()) item { Text(tr("No requests."), Modifier.padding(24.dp)) }
                items(users, key = { it.id }) { u ->
                    ListItem(
                        leadingContent = { Avatar(repo, u.username, u.pic, "", 44.dp) },
                        headlineContent = { Text(u.username, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        supportingContent = { if (u.fullName.isNotEmpty()) Text(u.fullName, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                        trailingContent = {
                            Row {
                                androidx.compose.material3.Button(onClick = { answer(u, true) }) { Text(tr("Confirm")) }
                                TextButton(onClick = { answer(u, false) }) { Text(tr("Delete")) }
                            }
                        },
                        modifier = Modifier.clickable { profileOf = u },
                    )
                }
            }
        }
    }
    profileOf?.let { InstagramProfileDialog(repo, it.id, it.username) { profileOf = null } }
}


/**
 * A TikTok video shared in a chat (its link, with the cover TikTok sent): the cover in its
 * proportions with a play mark, its author and title, as TikTok's app shows it. A tap plays it.
 */
fun Message.tiktokShare(): Pair<String, JSONObject>? {
    val link = body.lines().firstOrNull { tiktokVideoOf(it.trim()) != null }?.trim() ?: return null
    val id = tiktokVideoOf(link) ?: return null
    val preview = content.optJSONArray("com.beeper.linkpreviews")?.optJSONObject(0) ?: JSONObject()
    return id to preview
}

@Composable
fun TikTokShareCard(repo: Repo, msg: Message, share: Pair<String, JSONObject>) {
    var playing by remember { mutableStateOf(false) }
    val (id, p) = share
    // TikTok's cover links expire: when the message's one doesn't load, a fresh one is asked.
    var cover by remember(id) { mutableStateOf(p.optString("og:image")) }
    var coverShown by remember(id) { mutableStateOf(false) }
    androidx.compose.runtime.LaunchedEffect(id) {
        if (cover.isNotEmpty()) kotlinx.coroutines.delay(4_000)
        if (!coverShown) runCatching { repo.tiktokVideo(id) }.getOrNull()?.optString("cover")
            ?.takeIf { it.isNotEmpty() && it != cover }?.let { cover = it }
    }
    val (w, h) = p.optInt("og:image:width") to p.optInt("og:image:height")
    val ratio = (if (w > 0 && h > 0) w.toFloat() / h else 9f / 16).coerceIn(0.5f, 1.91f)
    val author = p.optString("og:description").takeIf { it.startsWith("@") }.orEmpty()
    val title = p.optString("og:title")
    Column(Modifier.width(220.dp).clip(RoundedCornerShape(18.dp)).background(cardColor).clickable { playing = true }) {
        Box(
            Modifier.fillMaxWidth().aspectRatio(ratio).background(Brush.verticalGradient(listOf(Color(0xFF3A3A3A), Color(0xFF161616)))),
            contentAlignment = Alignment.Center,
        ) {
            if (cover.isNotEmpty()) coverShown = MediaImage(repo, cover, 1080, Modifier.fillMaxSize(), ContentScale.Crop, fadeIn = true)
            Box(Modifier.size(56.dp).clip(CircleShape).background(Color.Black.copy(alpha = 0.45f)), contentAlignment = Alignment.Center) {
                Icon(Icons.Default.PlayArrow, contentDescription = tr("Play"), tint = Color.White, modifier = Modifier.size(34.dp))
            }
            if (author.isNotEmpty()) Text(
                author, color = Color.White, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.labelLarge, maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.align(Alignment.BottomStart).fillMaxWidth()
                    .background(Brush.verticalGradient(listOf(Color.Transparent, Color.Black.copy(alpha = 0.6f)))).padding(horizontal = 10.dp, vertical = 8.dp),
            )
        }
        if (title.isNotEmpty()) Text(
            title, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 9.dp),
        )
        // Words sent with the link, if any.
        msg.body.lines().filter { it.isNotBlank() && tiktokVideoOf(it.trim()) == null }.forEach {
            Text(it, modifier = Modifier.padding(start = 12.dp, end = 12.dp, bottom = 9.dp))
        }
    }
    if (playing) TikTokViewer(repo, id, cover) { playing = false }
}

/** The video ID of a TikTok video link (tiktok.com/@user/video/<id>), or null. */
fun tiktokVideoOf(url: String): String? =
    Regex("""^https?://(www\.|m\.)?tiktok\.com/@[^/]*/video/(\d+)""").find(url)?.groupValues?.get(2)

/**
 * A shared TikTok, watched here: the video itself, from TikTok's embed player (no login), in
 * Mosaik's own player, with its author and text. With the TikTok login of Mosaik, it is liked,
 * commented and saved here as in the For You viewer (tiktok.com's page sends these); without
 * it, liking it is TikTok's: its app, or its page.
 */
@Composable
fun TikTokViewer(repo: Repo, videoId: String, cover0: String = "", close: () -> Unit) {
    val context = androidx.compose.ui.platform.LocalContext.current
    var info by remember { mutableStateOf<org.json.JSONObject?>(null) }
    var failed by remember { mutableStateOf<String?>(null) }
    // The video as tiktok.com's page has it (whether the user liked it), for its actions.
    var post by remember(videoId) { mutableStateOf<app.omnichat.IgPost?>(null) }
    var commenting by remember(videoId) { mutableStateOf(false) }
    var itemTried by remember(videoId) { mutableStateOf(false) }
    androidx.compose.runtime.LaunchedEffect(videoId) {
        runCatching { repo.tiktokVideo(videoId) }.onSuccess { info = it }.onFailure { failed = it.shown }
    }
    androidx.compose.runtime.LaunchedEffect(videoId) {
        if (repo.rustEngine && app.omnichat.TikTokPage.hasSession()) runCatching { repo.ttItem(videoId) }.onSuccess { post = it }
        itemTried = true
    }
    val pageUrl = "https://www.tiktok.com/@${info?.optString("username").orEmpty()}/video/$videoId"
    // The author's name opens their TikTok profile.
    var profileOf by remember { mutableStateOf<String?>(null) }
    androidx.compose.ui.window.Dialog(
        onDismissRequest = close,
        properties = androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            val v = info
            // While it loads, and if it can't play: the cover the chat already had.
            val p = post
            val coverNow = v?.optString("cover")?.takeIf { it.isNotEmpty() } ?: p?.image?.takeIf { it.isNotEmpty() } ?: cover0
            if (coverNow.isNotEmpty()) MediaImage(repo, coverNow, 1080, Modifier.fillMaxSize(), ContentScale.Fit)
            // TikTok's embed player refuses some videos (friends only, age-restricted, photo
            // posts): then what tiktok.com's page gives with the user's login.
            if (v == null && failed != null && p != null) {
                if (p.video.isNotEmpty()) IgVideo(p.video, play = true, modifier = Modifier.fillMaxSize(), fit = true)
                else if (p.media.size > 1) {
                    val pager = androidx.compose.foundation.pager.rememberPagerState { p.media.size }
                    androidx.compose.foundation.pager.HorizontalPager(pager, Modifier.fillMaxSize()) { i ->
                        MediaImage(repo, p.media[i].image, 1440, Modifier.fillMaxSize(), ContentScale.Fit)
                    }
                }
                Box(
                    Modifier.align(Alignment.BottomEnd).windowInsetsPadding(androidx.compose.foundation.layout.WindowInsets.navigationBars).padding(10.dp),
                ) { IgActions(repo, p, vertical = true) { commenting = true } }
            }
            if (v != null) {
                IgVideo(v.optString("url"), play = true, modifier = Modifier.fillMaxSize(), fit = true)
                Row(
                    Modifier.align(Alignment.BottomStart).fillMaxWidth()
                        .background(Brush.verticalGradient(listOf(Color.Transparent, Color.Black.copy(alpha = 0.7f))))
                        .windowInsetsPadding(androidx.compose.foundation.layout.WindowInsets.navigationBars)
                        .padding(start = 16.dp, end = 10.dp, top = 14.dp, bottom = 14.dp),
                    verticalAlignment = Alignment.Bottom,
                ) {
                    Column(Modifier.weight(1f)) {
                        val author = v.optString("username")
                        Text(
                            "@" + author.ifEmpty { v.optString("author") }, color = Color.White, fontWeight = FontWeight.SemiBold,
                            modifier = if (author.isNotEmpty() && repo.rustEngine) Modifier.clickable { profileOf = author } else Modifier,
                        )
                        val desc = v.optString("desc")
                        if (desc.isNotEmpty()) Text(desc, color = Color.White.copy(alpha = 0.9f), style = MaterialTheme.typography.bodyMedium, maxLines = 4, overflow = TextOverflow.Ellipsis)
                        if (post == null) Text(
                            "♥ " + v.optLong("likes") + "   💬 " + v.optLong("comments"),
                            color = Color.White.copy(alpha = 0.8f), style = MaterialTheme.typography.labelMedium, modifier = Modifier.padding(top = 6.dp),
                        )
                    }
                    // Like, comments, favourites, as on TikTok's side of a video.
                    post?.let { p -> IgActions(repo, p, vertical = true) { commenting = true } }
                }
            } else if (failed != null && p == null && !(repo.rustEngine && app.omnichat.TikTokPage.hasSession() && !itemTried)) {
                Text(failed.orEmpty(), color = Color.White, textAlign = androidx.compose.ui.text.style.TextAlign.Center, modifier = Modifier.align(Alignment.Center).padding(24.dp))
            } else if (failed == null || p == null) {
                androidx.compose.material3.CircularProgressIndicator(Modifier.align(Alignment.Center), color = Color.White)
            }
            Box(
                Modifier.align(Alignment.TopStart).windowInsetsPadding(androidx.compose.foundation.layout.WindowInsets.statusBars).padding(10.dp).size(38.dp).clip(CircleShape)
                    .background(Color.Black.copy(alpha = 0.55f)).clickable(onClick = close),
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.Default.Close, contentDescription = tr("Close"), tint = Color.White, modifier = Modifier.size(22.dp))
            }
            // Without the page, liking is done in TikTok (its app when installed, else its page).
            if (post == null) Text(
                tr("Like on TikTok"),
                color = Color.White, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.align(Alignment.TopEnd).windowInsetsPadding(androidx.compose.foundation.layout.WindowInsets.statusBars)
                    .padding(10.dp).clip(RoundedCornerShape(19.dp)).background(Color.Black.copy(alpha = 0.55f))
                    .clickable {
                        val open = android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(pageUrl))
                        val app = listOf("com.zhiliaoapp.musically", "com.ss.android.ugc.trill").firstOrNull {
                            runCatching { context.packageManager.getPackageInfo(it, 0) }.isSuccess
                        }
                        if (app != null) open.setPackage(app)
                        runCatching { context.startActivity(open) }
                    }
                    .padding(horizontal = 14.dp, vertical = 9.dp),
            )
        }
        if (commenting) post?.let { p -> IgCommentsSheet(repo, p) { commenting = false } }
    }
    profileOf?.let { TikTokProfilePage(repo, it) { profileOf = null } }
}

// A handoff only. Never pass an account, chat, token or attachment to another app.
internal fun instagramEntry(context: android.content.Context, instants: Boolean): android.content.Intent? {
    val pm = context.packageManager
    val route = if (instants) "instagram://quick_snap_creation_camera" else "instagram://direct-inbox"
    val direct = android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(route))
        .setPackage("com.instagram.android")
    if (direct.resolveActivity(pm) != null) return direct
    return if (instants) pm.getLaunchIntentForPackage("com.instagram.moonshot") else null
}

internal fun openInstagramEntry(context: android.content.Context, intent: android.content.Intent) {
    runCatching { context.startActivity(intent) }.onFailure { Banner.error(tr("Couldn't open")) }
}
