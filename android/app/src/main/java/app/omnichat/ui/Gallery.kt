package app.omnichat.ui

import app.omnichat.shown
import app.omnichat.tr
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Link
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material.icons.outlined.Download
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Tab
import androidx.compose.material3.TabRow
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.Message
import app.omnichat.Premium
import app.omnichat.Repo
import kotlinx.coroutines.launch
import org.json.JSONObject

/** A chat's photos and videos, files, voice notes and links, as "Media, links and docs". */
@OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)
@Composable
fun GalleryScreen(repo: Repo, roomId: String, back: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val tabs = listOf("media" to "Media", "files" to "Docs", "audio" to "Audio", "links" to "Links")
    var tab by remember { mutableStateOf(0) }
    var items by remember { mutableStateOf<List<JSONObject>?>(null) }
    var network by remember { mutableStateOf(repo.knownNetwork(roomId).orEmpty()) }
    var menuFor by remember { mutableStateOf<JSONObject?>(null) }
    var viewing by remember { mutableStateOf<String?>(null) }
    var playing by remember { mutableStateOf<String?>(null) }
    // The document being fetched to open it (the first open downloads it).
    var opening by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(roomId) { if (network.isEmpty()) network = repo.roomNetwork(roomId) }
    LaunchedEffect(tab) {
        items = null
        items = runCatching { repo.roomMedia(roomId, tabs[tab].first) }.getOrDefault(emptyList())
    }
    fun save(m: JSONObject) {
        if (!Upsell.has(Upsell.Perk.SAVE_MEDIA)) { Upsell.ask(Upsell.Perk.SAVE_MEDIA); return }
        scope.launch {
            runCatching { repo.saveMessageMedia(context, m.toMessage()) }
                .onSuccess { Banner.done(tr("Saved to your phone")) }.onFailure { Banner.error(it.shown ?: tr("It didn't work")) }
        }
    }
    /** A photo opens in the viewer, a video plays full screen. */
    fun view(m: JSONObject) {
        val msg = m.toMessage()
        if (msg.content.optString("msgtype") == "m.video") playing = msg.mediaUrl
        else viewing = msg.content.optString("url")
    }
    /** A document opens in the app that reads it; saving it stays a separate action. */
    fun open(m: JSONObject) {
        if (opening != null) return
        val msg = m.toMessage()
        opening = msg.id
        scope.launch {
            val path = runCatching { repo.mediaPath(msg.mediaUrl) }.getOrNull()
            opening = null
            if (path == null) Banner.error(tr("It didn't work"))
            else openFile(context, path, msg.content.optJSONObject("info")?.optString("mimetype"))
        }
    }
    SkinTheme(network) {
        val skin = LocalSkin.current
        LargeTitlePage(title = tr("Media, links and docs"), back = back, grouped = false) {
            item(key = "tabs") {
                TabRow(selectedTabIndex = tab) {
                    tabs.forEachIndexed { i, (_, label) -> Tab(selected = tab == i, onClick = { tab = i }, text = { Text(tr(label)) }) }
                }
            }
            val list = items
            val kind = tabs[tab].first
            when {
                list == null -> item(key = "loading") {
                    if (kind == "media") SkeletonGrid(columns = 3, rows = 5) else SkeletonRows(rows = 6, avatar = 0.dp)
                }
                list.isEmpty() -> item(key = "empty") {
                    EmptyState(
                        when (kind) {
                            "media" -> Icons.Default.PhotoLibrary
                            "files" -> Icons.Default.Description
                            "audio" -> Icons.Default.Mic
                            else -> Icons.Default.Link
                        },
                        tr("Nothing here yet"),
                    )
                }
                kind == "media" -> items(list.chunked(3), key = { row -> row.first().getString("id") }) { row ->
                    Row(Modifier.fillMaxWidth()) {
                        row.forEach { m ->
                            val c = m.optJSONObject("content") ?: JSONObject()
                            Box(
                                Modifier.weight(1f).aspectRatio(1f).padding(1.dp).background(MaterialTheme.colorScheme.surfaceVariant)
                                    .combinedClickable(onClick = { view(m) }, onLongClick = { menuFor = m }),
                                contentAlignment = Alignment.Center,
                            ) {
                                val isVideo = c.optString("msgtype") == "m.video"
                                val thumb = c.optJSONObject("info")?.optString("thumbnail_url").orEmpty()
                                // Photos as Media auto-download lets them come on this connection, or
                                // already on the phone; the others wait for a tap (it opens them).
                                val url = c.optString("url")
                                val ver = app.omnichat.AutoDownload.version.intValue
                                val auto = remember(ver, url) {
                                    app.omnichat.AutoDownload.now(context, app.omnichat.AutoDownload.Kind.PHOTO, c.optJSONObject("info")?.optLong("size") ?: 0L)
                                }
                                var onPhone by remember(url) { mutableStateOf(false) }
                                if (!isVideo && !auto) LaunchedEffect(url) { onPhone = repo.mediaCached(url) != null }
                                val shown = if (!isVideo) (auto || onPhone) && MediaImage(repo, url, 360, Modifier.fillMaxSize(), ContentScale.Crop)
                                else thumb.isNotEmpty() && MediaImage(repo, thumb, 360, Modifier.fillMaxSize(), ContentScale.Crop)
                                if (!shown) Icon(
                                    if (isVideo) Icons.Default.Videocam else Icons.Default.PhotoCamera, contentDescription = null,
                                    tint = skin.textDim, modifier = Modifier.size(28.dp),
                                )
                                if (isVideo) Icon(
                                    Icons.Default.PlayArrow, contentDescription = tr("Video"), tint = Color.White,
                                    modifier = Modifier.align(Alignment.Center).size(36.dp),
                                )
                                DropdownMenu(expanded = menuFor == m, onDismissRequest = { menuFor = null }) {
                                    DropdownMenuItem(text = { Text(tr("View")) }, onClick = { menuFor = null; view(m) })
                                    DropdownMenuItem(text = { Text(tr("Save to phone")) }, onClick = { menuFor = null; save(m) })
                                }
                            }
                        }
                        repeat(3 - row.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
                else -> items(list, key = { it.getString("id") }) { m ->
                    val c = m.optJSONObject("content") ?: JSONObject()
                    val meta = (if (m.optBoolean("mine")) tr("You") else m.optString("sender_name")) + " · " + formatTime(m.optLong("ts"))
                    val metaStyle = MaterialTheme.typography.labelSmall
                    val metaColor = MaterialTheme.colorScheme.onSurfaceVariant
                    when (kind) {
                        // Voice notes and audio files play right here, as in the chat; saving is its own button.
                        "audio" -> Row(
                            Modifier.fillMaxWidth().padding(start = 16.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f)) {
                                // Outside a bubble: our own notes in the page's colours too.
                                AudioMessage(repo, m.toMessage(mine = false))
                                Text(meta, style = metaStyle, color = metaColor, modifier = Modifier.padding(top = 2.dp))
                            }
                            IconButton(onClick = { save(m) }) {
                                Icon(Icons.Outlined.Download, contentDescription = tr("Save to phone"), tint = skin.textDim)
                            }
                        }
                        // Documents open in the app that reads them; long press or the button saves them.
                        "files" -> Row(
                            Modifier.fillMaxWidth().combinedClickable(onClick = { open(m) }, onLongClick = { menuFor = m })
                                .padding(start = 16.dp, end = 4.dp, top = 6.dp, bottom = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Column(Modifier.weight(1f).padding(vertical = 4.dp)) {
                                IconText(Icons.Default.AttachFile, c.optString("filename").ifEmpty { c.optString("body") }, skin.text, maxLines = 3)
                                Text(meta, style = metaStyle, color = metaColor)
                            }
                            Box(contentAlignment = Alignment.Center) {
                                if (opening == m.getString("id")) CircularProgressIndicator(Modifier.padding(12.dp).size(24.dp), strokeWidth = 2.dp)
                                else IconButton(onClick = { save(m) }) {
                                    Icon(Icons.Outlined.Download, contentDescription = tr("Save to phone"), tint = skin.textDim)
                                }
                                DropdownMenu(expanded = menuFor == m, onDismissRequest = { menuFor = null }) {
                                    DropdownMenuItem(text = { Text(tr("View")) }, onClick = { menuFor = null; open(m) })
                                    DropdownMenuItem(text = { Text(tr("Save to phone")) }, onClick = { menuFor = null; save(m) })
                                }
                            }
                        }
                        else -> Column(
                            Modifier.fillMaxWidth().combinedClickable(onClick = {
                                Regex("https?://\\S+").find(c.optString("body"))?.value?.let { url ->
                                    Links.open(context, app.omnichat.Shield.cleanToOpen(url))
                                }
                            }).padding(horizontal = 16.dp, vertical = 10.dp),
                        ) {
                            Text(c.optString("body"), maxLines = 3, overflow = TextOverflow.Ellipsis)
                            Text(meta, style = metaStyle, color = metaColor)
                        }
                    }
                    HorizontalDivider()
                }
            }
        }
        viewing?.let { url -> PhotoViewer(repo, url) { viewing = null } }
        playing?.let { url -> VideoPlayerDialog(repo, url) { playing = null } }
    }
}

/** A gallery item as a Message, for the players and the save helper. */
private fun JSONObject.toMessage(mine: Boolean = optBoolean("mine")) = Message(
    getString("id"), optString("sender"), optString("sender_name"), mine, optLong("ts"),
    optJSONObject("content") ?: JSONObject(), false, false, "", "", emptyList(),
)
