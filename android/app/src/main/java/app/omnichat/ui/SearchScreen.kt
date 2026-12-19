package app.omnichat.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.outlined.Mic
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.Networks
import app.omnichat.Repo
import app.omnichat.SearchHit
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch

/** A chat opened from a search: the message to bring on screen once it is loaded. */
object ChatJump {
    /** By chat: the message to show. The chat screen takes it, open already or not. */
    val pending = kotlinx.coroutines.flow.MutableStateFlow<Map<String, String>>(emptyMap())
    fun set(roomId: String, eventId: String) { if (eventId.isNotEmpty()) pending.value = pending.value + (roomId to eventId) }
    fun take(roomId: String): String? = pending.value[roomId]?.also { pending.value = pending.value - roomId }
}

/** The engine's snippet (the words found between U+0002 and U+0003) with those words highlighted. */
fun highlighted(snippet: String, mark: SpanStyle): AnnotatedString = buildAnnotatedString {
    var rest = snippet.replace('\n', ' ')
    while (rest.isNotEmpty()) {
        val start = rest.indexOf('\u0002')
        if (start < 0) { append(rest); break }
        append(rest.substring(0, start))
        val end = rest.indexOf('\u0003', start + 1).let { if (it < 0) rest.length else it }
        withStyle(mark) { append(rest.substring(start + 1, end)) }
        rest = if (end >= rest.length) "" else rest.substring(end + 1)
    }
}

/** One result: the chat (or the chat's name itself), who wrote it, the text with the words found. */
@Composable
fun SearchHitRow(hit: SearchHit, showChat: Boolean = true, onClick: () -> Unit) {
    val skin = LocalSkin.current
    val mark = SpanStyle(color = skin.accent, fontWeight = FontWeight.Bold, background = skin.accent.copy(alpha = 0.14f))
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 10.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                if (showChat) hit.roomName.ifEmpty { tr("Unnamed chat") } else hit.senderName.ifEmpty { tr("You") },
                fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
            )
            Text(Networks.name(hit.network) + " · " + formatTime(hit.ts), style = MaterialTheme.typography.labelSmall, color = skin.textDim)
        }
        val text = hit.snippet.ifEmpty { hit.body }
        if (text.isNotEmpty()) Row(verticalAlignment = Alignment.CenterVertically) {
            if (hit.inTranscript) {
                Icon(Icons.Outlined.Mic, tr("Voice message"), tint = skin.textDim, modifier = Modifier.padding(end = 4.dp).size(15.dp))
            }
            Text(
                buildAnnotatedString {
                    if (showChat && hit.senderName.isNotEmpty()) append(hit.senderName + ": ")
                    append(highlighted(text, mark))
                },
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant,
                maxLines = 2, overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** "Older results" at the end of a list of results, while there may be more. */
@Composable
fun MoreResults(loading: Boolean, more: () -> Unit) {
    Box(Modifier.fillMaxWidth().padding(8.dp), contentAlignment = Alignment.Center) {
        if (loading) CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
        else TextButton(onClick = more) { Text(tr("Older results")) }
    }
}

/** Searching one chat's messages (and its voice messages' transcripts); a result opens the chat at that message. */
@Composable
fun ChatSearchDialog(repo: Repo, roomId: String, close: () -> Unit, open: (SearchHit) -> Unit) {
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var query by remember { mutableStateOf("") }
    // The results and the query they answer: until the search for what is typed now has
    // answered, neither the list nor its emptiness (nor its error) is that query's.
    var hits by remember { mutableStateOf<List<SearchHit>>(emptyList()) }
    var searched by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var more by remember { mutableStateOf(false) }
    var loading by remember { mutableStateOf(false) }
    var pageError by remember { mutableStateOf<String?>(null) }
    var page by remember { mutableStateOf<Job?>(null) }
    val focus = remember { FocusRequester() }
    val q = query.trim()
    LaunchedEffect(q) {
        // Back to the query shown (a letter typed then erased): nothing to search again.
        if (q == searched && error == null) return@LaunchedEffect
        // Older results still loading were the previous query's.
        page?.cancel(); page = null; loading = false; pageError = null
        if (q.isEmpty()) { hits = emptyList(); more = false; error = null; searched = ""; return@LaunchedEffect }
        delay(250)
        var failure: String? = null
        val found = try { repo.searchMessages(q, roomId, 0, PAGE) }
        catch (e: CancellationException) { throw e }
        catch (e: Exception) { failure = e.shown; emptyList() }
        ensureActive()
        hits = found.distinctBy { it.eventId }
        more = failure == null && found.size >= PAGE
        error = failure
        searched = q
    }
    fun loadMore() {
        val forQuery = searched
        val before = hits.lastOrNull()?.ts
        loading = true
        pageError = null
        page = scope.launch {
            val next = try { repo.searchMessages(forQuery, roomId, before ?: 0, PAGE) }
            catch (e: CancellationException) { throw e }
            catch (e: Exception) { pageError = e.shown; loading = false; return@launch }
            ensureActive()
            if (searched == forQuery) {
                val known = hits.mapTo(HashSet()) { it.eventId }
                hits = hits + next.filter { known.add(it.eventId) }
                more = next.size >= PAGE
            }
            loading = false
        }
    }
    // What is shown answers what is typed; otherwise its search is still running.
    val current = q.isNotEmpty() && q == searched
    val pending = q.isNotEmpty() && !current
    LaunchedEffect(Unit) { delay(60); runCatching { focus.requestFocus() } }
    AdaptiveDialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(Modifier.fillMaxSize().background(skin.background).statusBarsPadding().imePadding()) {
            Row(Modifier.padding(horizontal = 4.dp, vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = close) { Icon(Icons.AutoMirrored.Filled.ArrowBack, tr("Back"), tint = skin.text) }
                OutlinedTextField(
                    value = query, onValueChange = { query = it }, singleLine = true,
                    placeholder = { Text(tr("Search in this chat")) },
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier.weight(1f).padding(end = 12.dp).focusRequester(focus),
                )
            }
            // A thin line while the search runs, its place kept so the list doesn't jump.
            Box(Modifier.fillMaxWidth().height(2.dp)) {
                if (pending) LinearProgressIndicator(Modifier.fillMaxSize())
            }
            if (current) error?.let { e ->
                Text(e, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(24.dp).fillMaxWidth())
            }
            if (current && error == null && hits.isEmpty()) {
                Text(tr("No messages found"), color = skin.textDim, modifier = Modifier.padding(24.dp).fillMaxWidth())
            }
            LazyColumn(Modifier.fillMaxSize()) {
                items(if (q.isEmpty()) emptyList() else hits, key = { it.eventId }) { hit -> SearchHitRow(hit, showChat = false) { open(hit) } }
                if (more && current && error == null) item(key = "more") {
                    Column(Modifier.fillMaxWidth()) {
                        pageError?.let { e ->
                            Text(e, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp))
                        }
                        MoreResults(loading) { loadMore() }
                    }
                }
            }
        }
    }
}

private const val PAGE = 60L

