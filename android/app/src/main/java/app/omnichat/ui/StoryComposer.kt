package app.omnichat.ui

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.MusicNote
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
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
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.Repo
import app.omnichat.StoryLook
import app.omnichat.StoryPerson
import app.omnichat.StoryRender
import app.omnichat.StoryTarget
import app.omnichat.StoryTrack
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/** The colours a text story or the frame around a photo can have. */
private val storyColours = listOf(0xFF2E6EA0, 0xFF111111, 0xFFD62976, 0xFF962FBF, 0xFF1BB841, 0xFFFA7E1E, 0xFFF5F5F5).map { it.toInt() }

/** Where one target's posting is. */
private sealed class Sent {
    data object Waiting : Sent()
    data object Posting : Sent()
    data object Done : Sent()
    data class Failed(val why: String) : Sent()
}

/**
 * One story posted to several accounts at once: a photo, a video or text on a colour, a simple
 * editor (whole or filling the frame, text over it), then the accounts to post it with (each
 * network's default account chosen first; [network] alone when opened from its stories), with
 * Instagram's music, mentions and close friends. Posted one account after the other, with a
 * short pause between them, each with its progress, its error and a retry.
 */
@Composable
fun StoryComposer(repo: Repo, network: String = "", close: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var media by remember { mutableStateOf<Uri?>(null) }
    var video by remember { mutableStateOf(false) }
    var look by remember { mutableStateOf(StoryLook()) }
    var editingText by remember { mutableStateOf(false) }
    val targets = remember { mutableStateListOf<StoryTarget>() }
    val chosen = remember { mutableStateMapOf<String, Boolean>() }
    val state = remember { mutableStateMapOf<String, Sent>() }
    var track by remember { mutableStateOf<Pair<StoryTrack, Long>?>(null) }
    val people = remember { mutableStateListOf<StoryPerson>() }
    var closeFriends by remember { mutableStateOf(false) }
    var picking by remember { mutableStateOf<String?>(null) }
    var posting by remember { mutableStateOf(false) }
    // The files posted (made once, used for every target), deleted when the composer closes.
    var prepared by remember { mutableStateOf<JSONObject?>(null) }
    val made = remember { mutableListOf<java.io.File>() }
    DisposableEffect(Unit) { onDispose { made.forEach { it.delete() } } }

    LaunchedEffect(Unit) {
        val list = runCatching { repo.storyTargets() }.getOrDefault(emptyList())
        targets.addAll(list)
        list.filter { it.supported && it.default && (network.isEmpty() || it.network == network) }.forEach { chosen[it.key] = true }
    }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) {
            media = uri
            video = context.contentResolver.getType(uri)?.startsWith("video/") == true
            prepared = null
        }
    }
    val selected = targets.filter { chosen[it.key] == true && it.supported }
    val igLogin = selected.firstOrNull { it.network == "instagram" }?.loginId
    val textOnly = media == null

    fun story(): JSONObject = prepared ?: run {
        val o = JSONObject()
        val m = media
        if (m == null || !video) {
            // A photo, or text on a colour: drawn once into the story's picture.
            val (file, places) = StoryRender.render(context, m, look, if (people.isEmpty() || igLogin == null) emptyList() else people.toList())
            made += file
            o.put("path", file.absolutePath).put("mentions", places)
        } else {
            val f = java.io.File(context.cacheDir, "story-${System.nanoTime()}.mp4")
            context.contentResolver.openInputStream(m)!!.use { i -> f.outputStream().use { i.copyTo(it) } }
            made += f
            val info = StoryRender.videoInfo(context, f.absolutePath)
            made += java.io.File(info.optString("cover"))
            o.put("path", f.absolutePath).put("video", true).put("w", info.optInt("w")).put("h", info.optInt("h"))
                .put("duration_ms", info.optLong("duration_ms")).put("cover", info.optString("cover"))
            o.put("text", look.text.trim())
        }
        o.put("close_friends", closeFriends)
        track?.let { (t, start) -> if (!video) o.put("music", t.json(start)) }
        o.also { prepared = it }
    }

    suspend fun send(t: StoryTarget, base: JSONObject) {
        state[t.key] = Sent.Posting
        // A WhatsApp text status stays text (the others post its picture).
        val s = if (t.network == "whatsapp" && textOnly) JSONObject().put("text", look.text.trim()).put("bg_argb", look.background.toLong() and 0xFFFFFFFFL)
            else JSONObject(base.toString()).apply {
                if (t.network != "instagram") { remove("music"); remove("mentions") }
                if (!t.closeFriends) remove("close_friends")
                if (!has("text")) put("text", "")
            }
        runCatching { repo.postStory(t, s) }
            .onSuccess { state[t.key] = Sent.Done }
            .onFailure { state[t.key] = Sent.Failed(it.shown ?: tr("It didn't work.")) }
    }

    fun postAll(list: List<StoryTarget>) {
        posting = true
        list.forEach { state[it.key] = Sent.Waiting }
        scope.launch {
            val base = runCatching {
                val wasReady = prepared != null
                withContext(Dispatchers.IO) { story() }.also { b ->
                    // Without the photo's or video's place, device and date: once, for every account.
                    val path = b.optString("path")
                    if (!wasReady && path.isNotEmpty()) b.put("path", repo.storyFile(path).also { if (it != path) made += java.io.File(it) })
                }
            }.getOrElse {
                list.forEach { t -> state[t.key] = Sent.Failed(it.shown ?: tr("This photo or video can't be read.")) }
                return@launch
            }
            list.forEachIndexed { i, t ->
                // A pause between accounts, a little different each time, as a person would take.
                if (i > 0) delay(1500L + (0..2500).random())
                send(t, base)
            }
        }
    }

    Dialog(onDismissRequest = { if (!posting || state.values.none { it == Sent.Posting || it == Sent.Waiting }) close() },
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.background) {
            Column(Modifier.fillMaxSize().systemBarsPadding()) {
                Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = close, enabled = state.values.none { it == Sent.Posting || it == Sent.Waiting }) { Icon(Icons.Default.Close, contentDescription = tr("Close")) }
                    Text(tr("New story"), style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                }
                if (posting) {
                    Progress(targets.filter { state.containsKey(it.key) }, state, retry = { t ->
                        scope.launch { val base = prepared ?: return@launch; send(t, base) }
                    }, done = close)
                    return@Column
                }
                Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Preview(media, video, look, people, track?.first, editingText) { editingText = true }
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
                        FilterChip(false, onClick = { pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo)) },
                            label = { Text(if (media == null) tr("Photo or video") else tr("Change")) })
                        if (media != null && !video) FilterChip(look.fill, onClick = { look = look.copy(fill = !look.fill); prepared = null }, label = { Text(tr("Fill")) })
                        if (media != null) FilterChip(false, onClick = { media = null; video = false; prepared = null }, label = { Text(tr("Text only")) })
                    }
                    OutlinedTextField(
                        look.text, { look = look.copy(text = it.take(300)); prepared = null },
                        placeholder = { Text(if (video) tr("Caption (WhatsApp and Telegram)") else tr("Text on the story")) },
                        modifier = Modifier.fillMaxWidth(), maxLines = 4,
                    )
                    if (!video) LazyRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        items(storyColours) { c ->
                            Box(Modifier.size(30.dp).clip(CircleShape).background(Color(c))
                                .border(if (look.background == c) 3.dp else 1.dp, MaterialTheme.colorScheme.outline, CircleShape)
                                .clickable { look = look.copy(background = c, textColor = if (c == storyColours.last()) android.graphics.Color.BLACK else android.graphics.Color.WHITE); prepared = null })
                        }
                    }
                    if (igLogin != null) InstagramExtras(
                        track, people, closeFriends, video,
                        music = { picking = "music" }, mention = { picking = "mention" },
                        dropMusic = { track = null; prepared = null }, dropPerson = { people.remove(it); prepared = null },
                        setCloseFriends = { closeFriends = it; prepared = null },
                    )
                    Text(tr("Share to"), style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(top = 4.dp))
                    if (targets.isEmpty()) Text(tr("No account can post a story yet."), color = MaterialTheme.colorScheme.onSurfaceVariant)
                    targets.forEach { t ->
                        val ok = t.supported && (if (textOnly) true else if (video) t.video else t.photo)
                        Row(
                            Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).clickable(enabled = ok) { chosen[t.key] = chosen[t.key] != true }.padding(vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Checkbox(chosen[t.key] == true && ok, onCheckedChange = { chosen[t.key] = it }, enabled = ok)
                            NetworkIcon(t.network, 28.dp)
                            Column(Modifier.padding(start = 10.dp).weight(1f)) {
                                Text(t.name.ifEmpty { t.networkName }, maxLines = 1, overflow = TextOverflow.Ellipsis,
                                    color = if (ok) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant)
                                Text(
                                    when {
                                        !t.supported -> tr(t.reason)
                                        t.default -> t.networkName + " · " + tr("Default account")
                                        else -> t.networkName
                                    },
                                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
                }
                val ready = selected.isNotEmpty() && (media != null || look.text.isNotBlank())
                Button(
                    onClick = { postAll(selected.filter { textOnly || if (video) it.video else it.photo }) }, enabled = ready,
                    modifier = Modifier.fillMaxWidth().padding(16.dp),
                ) { Text(if (selected.size > 1) tr("Share to %1\$s accounts", selected.size) else tr("Share")) }
            }
        }
    }
    when (picking) {
        "music" -> igLogin?.let { MusicPicker(repo, it, close = { picking = null }) { t, start -> track = t to start; prepared = null; picking = null } }
        "mention" -> igLogin?.let { MentionPicker(repo, it, close = { picking = null }) { p ->
            if (people.none { x -> x.userId == p.userId } && people.size < 5) people.add(p)
            prepared = null; picking = null
        } }
    }
    // Straight to the phone's photos when opened, as Instagram does (cancelled: a text story).
    LaunchedEffect(Unit) { pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageAndVideo)) }
}

/** The story as it will look, 9:16. */
@Composable
private fun Preview(media: Uri?, video: Boolean, look: StoryLook, people: List<StoryPerson>, track: StoryTrack?, editing: Boolean, edit: () -> Unit) {
    val context = LocalContext.current
    val thumb by produceState<android.graphics.Bitmap?>(null, media) {
        value = media?.let { withContext(Dispatchers.IO) { StoryRender.thumb(context, it) } }
    }
    Box(
        Modifier.fillMaxWidth(0.62f).aspectRatio(9f / 16).clip(RoundedCornerShape(16.dp)).background(Color(look.background)).clickable(onClick = edit),
        contentAlignment = Alignment.Center,
    ) {
        thumb?.let { Image(it.asImageBitmap(), contentDescription = null, contentScale = if (look.fill || video) ContentScale.Crop else ContentScale.Fit, modifier = Modifier.fillMaxSize()) }
        if (video) Icon(Icons.Default.PlayArrow, contentDescription = null, tint = Color.White, modifier = Modifier.size(48.dp))
        if (look.text.isNotBlank() && !video) Text(
            look.text, color = Color(look.textColor), fontWeight = FontWeight.Bold, fontSize = 20.sp, textAlign = TextAlign.Center,
            modifier = Modifier.padding(14.dp),
        )
        track?.let {
            Text("♫ ${it.title} · ${it.artist}", color = Color.White, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.align(Alignment.TopCenter).padding(10.dp).clip(RoundedCornerShape(10.dp)).background(Color.Black.copy(alpha = 0.5f)).padding(horizontal = 8.dp, vertical = 3.dp))
        }
        if (!video && people.isNotEmpty()) Column(Modifier.align(Alignment.BottomCenter).padding(bottom = 26.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            people.forEach {
                Text("@" + it.username, color = Color(0xFF8A3AB9), fontWeight = FontWeight.Bold, fontSize = 12.sp,
                    modifier = Modifier.padding(2.dp).clip(RoundedCornerShape(6.dp)).background(Color.White.copy(alpha = 0.9f)).padding(horizontal = 6.dp, vertical = 2.dp))
            }
        }
        if (media == null && look.text.isBlank()) Text(tr("Pick a photo or a video, or write a text"), color = Color.White, textAlign = TextAlign.Center, modifier = Modifier.padding(16.dp))
    }
}

/** Instagram's own: a song, people mentioned, close friends only. */
@Composable
private fun InstagramExtras(
    track: Pair<StoryTrack, Long>?, people: List<StoryPerson>, closeFriends: Boolean, video: Boolean,
    music: () -> Unit, mention: () -> Unit, dropMusic: () -> Unit, dropPerson: (StoryPerson) -> Unit, setCloseFriends: (Boolean) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(tr("On Instagram"), style = MaterialTheme.typography.titleMedium)
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (!video) FilterChip(track != null, onClick = { if (track == null) music() else dropMusic() },
                leadingIcon = { Icon(Icons.Default.MusicNote, contentDescription = null, modifier = Modifier.size(18.dp)) },
                label = { Text(track?.first?.title ?: tr("Music"), maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = 160.dp)) })
            FilterChip(false, onClick = mention, label = { Text(tr("Mention")) }, leadingIcon = { Text("@") })
        }
        if (people.isNotEmpty()) LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            items(people) { p -> FilterChip(true, onClick = { dropPerson(p) }, label = { Text("@" + p.username) }, trailingIcon = { Icon(Icons.Default.Close, contentDescription = tr("Remove"), modifier = Modifier.size(16.dp)) }) }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(tr("Close friends only"), modifier = Modifier.weight(1f))
            Switch(closeFriends, onCheckedChange = setCloseFriends)
        }
    }
}

/** Each target's progress, its error and a retry; "Done" once nothing is left to post. */
@Composable
private fun Progress(list: List<StoryTarget>, state: Map<String, Sent>, retry: (StoryTarget) -> Unit, done: () -> Unit) {
    Column(Modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        LazyColumn(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            items(list, key = { it.key }) { t ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    NetworkIcon(t.network, 32.dp)
                    Column(Modifier.padding(start = 12.dp).weight(1f)) {
                        Text(t.name.ifEmpty { t.networkName }, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        val s = state[t.key]
                        Text(
                            when (s) {
                                Sent.Waiting -> tr("Waiting…")
                                Sent.Posting -> tr("Posting…")
                                Sent.Done -> tr("Posted")
                                is Sent.Failed -> s.why
                                null -> ""
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = if (s is Sent.Failed) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    when (state[t.key]) {
                        Sent.Posting -> CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                        Sent.Done -> Text("✓", color = Color(0xFF1BB841), fontSize = 20.sp)
                        is Sent.Failed -> IconButton(onClick = { retry(t) }) { Icon(Icons.Default.Refresh, contentDescription = tr("Try again")) }
                        else -> {}
                    }
                }
            }
        }
        Button(onClick = done, enabled = state.values.none { it == Sent.Posting || it == Sent.Waiting }, modifier = Modifier.fillMaxWidth()) { Text(tr("Done")) }
    }
}

/** Instagram's music: its suggestions, its trends, a search; a song heard, then its clip chosen. */
@Composable
private fun MusicPicker(repo: Repo, login: String, close: () -> Unit, use: (StoryTrack, Long) -> Unit) {
    val context = LocalContext.current
    var tab by remember { mutableStateOf("for_you") }
    var query by remember { mutableStateOf("") }
    var list by remember { mutableStateOf<List<StoryTrack>?>(null) }
    var error by remember { mutableStateOf<String?>(null) }
    var playing by remember { mutableStateOf<String?>(null) }
    var picked by remember { mutableStateOf<StoryTrack?>(null) }
    val player = remember { android.media.MediaPlayer() }
    DisposableEffect(Unit) { onDispose { runCatching { player.release() } } }
    fun play(t: StoryTrack) {
        runCatching {
            player.reset()
            if (playing == t.id) { playing = null; return }
            player.setDataSource(context, Uri.parse(t.preview))
            player.setOnPreparedListener { it.start() }
            player.setOnCompletionListener { playing = null }
            player.prepareAsync()
            playing = t.id
        }.onFailure { Banner.error(tr("This song can't be played.")) }
    }
    LaunchedEffect(tab, query) {
        list = null; error = null
        if (query.isNotBlank()) delay(400)
        runCatching { if (query.isNotBlank()) repo.igMusicSearch(login, query) else repo.igMusicSuggestions(login, tab) }
            .onSuccess { list = it }.onFailure { error = it.shown ?: tr("Instagram didn't send the songs"); list = emptyList() }
    }
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxWidth(0.94f).fillMaxHeight(0.86f), shape = RoundedCornerShape(20.dp)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(tr("Add music"), style = MaterialTheme.typography.titleLarge)
                OutlinedTextField(query, { query = it }, placeholder = { Text(tr("Search for a song")) }, singleLine = true, modifier = Modifier.fillMaxWidth())
                if (query.isBlank()) Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    FilterChip(tab == "for_you", onClick = { tab = "for_you" }, label = { Text(tr("For you")) })
                    FilterChip(tab == "trending", onClick = { tab = "trending" }, label = { Text(tr("Popular")) })
                    FilterChip(tab == "saved", onClick = { tab = "saved" }, label = { Text(tr("Saved")) })
                }
                Box(Modifier.weight(1f).fillMaxWidth()) {
                    val l = list
                    when {
                        l == null -> SkeletonRows(rows = 6, avatar = 46.dp)
                        l.isEmpty() -> Text(error ?: tr("No songs."), modifier = Modifier.align(Alignment.Center), color = MaterialTheme.colorScheme.onSurfaceVariant)
                        else -> LazyColumn(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            items(l, key = { it.id }) { t ->
                                Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable { picked = t; if (playing != t.id) play(t) }.padding(6.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Avatar(repo, t.title, t.cover, "", 46.dp, RoundedCornerShape(6.dp))
                                    Column(Modifier.padding(start = 10.dp).weight(1f)) {
                                        Text(t.title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.SemiBold)
                                        Text(listOf(t.artist, t.uses, if (t.durationMs > 0) clock(t.durationMs) else "").filter { it.isNotEmpty() }.joinToString(" · "), maxLines = 1, overflow = TextOverflow.Ellipsis,
                                            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                                    }
                                    if (t.preview.isNotEmpty()) IconButton(onClick = { play(t) }) {
                                        Icon(if (playing == t.id) Icons.Default.Stop else Icons.Default.PlayArrow, contentDescription = tr("Listen"))
                                    }
                                }
                            }
                        }
                    }
                }
                TextButton(onClick = close, modifier = Modifier.align(Alignment.End)) { Text(tr("Cancel")) }
            }
        }
    }
    picked?.let { t -> ClipPicker(t, close = { picked = null }) { start -> runCatching { player.reset() }; use(t, start) } }
}

/** Where the song's 15 seconds start: Instagram's suggested moments, or any point of it. */
@Composable
private fun ClipPicker(t: StoryTrack, close: () -> Unit, use: (Long) -> Unit) {
    val max = (t.durationMs - 15_000).coerceAtLeast(0)
    var start by remember { mutableStateOf(t.highlights.firstOrNull()?.coerceIn(0, max) ?: 0L) }
    val haptics = rememberHaptics()
    MosaikSheet(title = t.title, onDismiss = close) { sheet ->
        SheetText(tr("The story plays 15 seconds from %1\$s.", clock(start)))
        if (max > 0 || t.highlights.isNotEmpty()) SheetCard {
            Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (max > 0) Slider(start.toFloat(), { start = it.toLong() }, valueRange = 0f..max.toFloat())
                if (t.highlights.isNotEmpty()) LazyRow(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    items(t.highlights.filter { it <= max }) { h -> FilterChip(start == h, onClick = { haptics.tick(); start = h }, label = { Text(clock(h)) }) }
                }
            }
        }
        SheetButton(tr("Use"), onClick = { sheet.close { use(start) } })
    }
}

/** Someone to mention, found by name. */
@Composable
private fun MentionPicker(repo: Repo, login: String, close: () -> Unit, use: (StoryPerson) -> Unit) {
    var query by remember { mutableStateOf("") }
    var found by remember { mutableStateOf<List<StoryPerson>>(emptyList()) }
    var busy by remember { mutableStateOf(false) }
    LaunchedEffect(query) {
        if (query.isBlank()) { found = emptyList(); return@LaunchedEffect }
        delay(400)
        busy = true
        found = runCatching { repo.igMentionSearch(login, query) }.getOrDefault(emptyList())
        busy = false
    }
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Surface(Modifier.fillMaxWidth(0.94f).heightIn(max = 560.dp), shape = RoundedCornerShape(20.dp)) {
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(tr("Mention someone"), style = MaterialTheme.typography.titleLarge)
                OutlinedTextField(query, { query = it }, placeholder = { Text(tr("Search")) }, singleLine = true, modifier = Modifier.fillMaxWidth(),
                    trailingIcon = { if (busy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp) })
                LazyColumn(Modifier.heightIn(max = 400.dp)) {
                    items(found, key = { it.userId }) { p ->
                        Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).clickable { use(p) }.padding(6.dp), verticalAlignment = Alignment.CenterVertically) {
                            Avatar(repo, p.name.ifEmpty { p.username }, p.pic, "", 40.dp)
                            Column(Modifier.padding(start = 10.dp)) {
                                Text(p.username, fontWeight = FontWeight.SemiBold)
                                if (p.name.isNotEmpty()) Text(p.name, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            }
                        }
                    }
                }
                TextButton(onClick = close, modifier = Modifier.align(Alignment.End)) { Text(tr("Cancel")) }
            }
        }
    }
}

private fun clock(ms: Long): String {
    val s = ms.coerceAtLeast(0) / 1000
    return "%d:%02d".format(s / 60, s % 60)
}

/** "Your story" with a "+", first in a stories row: posts a story to the chosen accounts. */
@Composable
fun AddStoryBubble(big: Boolean, onClick: () -> Unit) {
    Column(Modifier.width(if (big) 80.dp else 64.dp).clickable(onClick = onClick), horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.size(if (big) 76.dp else 60.dp).padding(4.dp).clip(CircleShape).background(MaterialTheme.colorScheme.surfaceVariant), contentAlignment = Alignment.Center) {
            Icon(Icons.Default.Add, contentDescription = tr("Add to your story"), tint = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.size(30.dp))
        }
        Text(tr("Your story"), style = MaterialTheme.typography.labelSmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}
