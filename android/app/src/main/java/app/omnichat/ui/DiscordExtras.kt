package app.omnichat.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.automirrored.filled.VolumeUp
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.HeadsetOff
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.MicOff
import androidx.compose.material.icons.filled.Videocam
import androidx.compose.material3.Checkbox
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import app.omnichat.Message
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/*
 * Discord beyond plain text: embeds (all of a message's), bots' buttons and menus (pressed as
 * Discord's app does), V2 layouts, files hidden as spoilers, bots' commands typed after "/",
 * stickers, and a server's voice channels (who is in, joining one). The engine's side is
 * dc_rich.rs / dc_interact.rs / engine_dc.rs.
 */

private const val SPOILER_KEY = "page.codeberg.everypizza.msc4193.spoiler"

/** Discord's own colours for its buttons (primary, secondary, success, danger, link). */
private fun buttonColor(style: Int) = when (style) {
    1 -> Color(0xFF5865F2)
    3 -> Color(0xFF248046)
    4 -> Color(0xFFDA373C)
    else -> Color(0xFF4E5058)
}

private fun parseColor(hex: String, fallback: Color): Color =
    runCatching { Color(android.graphics.Color.parseColor(hex)) }.getOrDefault(fallback)

/** A picture or video hidden until tapped (a file sent as a spoiler). */
@Composable
fun SpoilerCover(msg: Message, content: @Composable () -> Unit) {
    if (!msg.content.optBoolean(SPOILER_KEY)) return content()
    val key = msg.id + "#media"
    val shown = RichText.revealed[key] == true
    if (shown) return content()
    Box(contentAlignment = Alignment.Center) {
        // Blurred where Android can (12+), else covered.
        Box(Modifier.blur(36.dp)) { content() }
        Box(
            Modifier.matchParentSize()
                .background(if (android.os.Build.VERSION.SDK_INT >= 31) Color.Black.copy(alpha = 0.25f) else Color(0xFF2B2D31))
                .clickable(onClickLabel = tr("Show the spoiler")) { RichText.revealed[key] = true },
        )
        Text(
            tr("SPOILER"), color = Color.White, fontWeight = FontWeight.Bold, style = MaterialTheme.typography.labelLarge,
            modifier = Modifier.clip(RoundedCornerShape(50)).background(Color.Black.copy(alpha = 0.6f)).padding(horizontal = 12.dp, vertical = 6.dp),
        )
    }
}

private fun discordOf(msg: Message): JSONObject? = msg.content.optJSONObject("com.omnichat.discord")

/** Whether the message's text was made from its embeds or bot layout (shown there, not twice). */
fun discordBodyIsSummary(msg: Message): Boolean = discordOf(msg)?.optBoolean("summary") == true

/** A Discord message's embeds and its bot's buttons, menus and layout, under its text. */
@Composable
fun DiscordExtras(repo: Repo, roomId: String, msg: Message) {
    val d = discordOf(msg) ?: return
    val embeds = d.optJSONArray("embeds")
    val blocks = d.optJSONArray("components")
    if ((embeds == null || embeds.length() == 0) && (blocks == null || blocks.length() == 0)) return
    val skin = LocalSkin.current
    Column(Modifier.padding(top = 4.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (embeds != null) for (i in 0 until embeds.length()) embeds.optJSONObject(i)?.let { EmbedCard(repo, msg, it, i, skin) }
        if (blocks != null && blocks.length() > 0) ComponentBlocks(repo, roomId, msg, blocks, skin)
    }
}

@Composable
private fun EmbedCard(repo: Repo, msg: Message, e: JSONObject, index: Int, skin: Skin) {
    val uri = LocalUriHandler.current
    val bar = parseColor(e.optString("color"), if (skin.dark) Color(0xFF1E1F22) else Color(0xFFD7D9DC))
    val linkColor = Color(0xFF00A8FC)
    Row(
        Modifier.widthIn(max = 420.dp).height(IntrinsicSize.Min).clip(RoundedCornerShape(4.dp))
            .background(if (skin.dark) Color(0xFF2B2D31) else Color(0xFFF2F3F5)),
    ) {
        Box(Modifier.width(4.dp).fillMaxHeight().background(bar))
        Column(Modifier.weight(1f, fill = false).padding(start = 10.dp, end = 12.dp, top = 8.dp, bottom = 10.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(verticalAlignment = Alignment.Top) {
                Column(Modifier.weight(1f, fill = false), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    e.optString("provider").takeIf { it.isNotEmpty() }?.let { Text(it, style = MaterialTheme.typography.labelSmall, color = skin.textDim) }
                    e.optJSONObject("author")?.let { a ->
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            a.optString("icon").takeIf { it.startsWith("https://") }?.let { MediaImage(repo, it, 64, Modifier.size(20.dp).clip(CircleShape)) ; Spacer(Modifier.width(6.dp)) }
                            val url = a.optString("url").takeIf { it.startsWith("https://") }
                            Text(
                                a.optString("name"), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold, color = skin.text,
                                modifier = if (url != null) Modifier.clickable { runCatching { uri.openUri(url) } } else Modifier,
                            )
                        }
                    }
                    e.optString("title").takeIf { it.isNotEmpty() }?.let { t ->
                        val url = e.optString("url").takeIf { it.startsWith("https://") || it.startsWith("http://") }
                        Text(
                            t, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Bold, color = if (url != null) linkColor else skin.text,
                            modifier = if (url != null) Modifier.clickable { runCatching { uri.openUri(url) } } else Modifier,
                        )
                    }
                    RichPart(e.optString("description"), e.optString("description_html"), msg.id + "#e$index", skin, linkColor)
                }
                e.optJSONObject("thumbnail")?.optString("url")?.takeIf { it.isNotEmpty() }?.let {
                    Spacer(Modifier.width(10.dp))
                    MediaImage(repo, it, 240, Modifier.size(80.dp).clip(RoundedCornerShape(4.dp)), ContentScale.Crop)
                }
            }
            e.optJSONArray("fields")?.let { fields ->
                @OptIn(ExperimentalLayoutApi::class)
                FlowRow(horizontalArrangement = Arrangement.spacedBy(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    for (i in 0 until fields.length()) {
                        val f = fields.optJSONObject(i) ?: continue
                        val inline = f.optBoolean("inline")
                        Column(if (inline) Modifier.widthIn(min = 80.dp, max = 180.dp) else Modifier.fillMaxWidth()) {
                            Text(f.optString("name"), style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Bold, color = skin.text)
                            RichPart(f.optString("value"), f.optString("value_html"), msg.id + "#e$index.f$i", skin, linkColor)
                        }
                    }
                }
            }
            e.optJSONObject("image")?.optString("url")?.takeIf { it.isNotEmpty() }?.let {
                MediaImage(repo, it, 1080, Modifier.widthIn(max = 380.dp).heightIn(max = 300.dp).clip(RoundedCornerShape(4.dp)), ContentScale.Fit)
            }
            e.optString("video").takeIf { it.startsWith("https://") }?.let { v ->
                Text("▶ " + tr("Play the video"), color = linkColor, style = MaterialTheme.typography.labelLarge, modifier = Modifier.clickable { runCatching { uri.openUri(v) } })
            }
            e.optJSONObject("footer")?.let { f ->
                Row(verticalAlignment = Alignment.CenterVertically) {
                    f.optString("icon").takeIf { it.startsWith("https://") }?.let { MediaImage(repo, it, 48, Modifier.size(16.dp).clip(CircleShape)); Spacer(Modifier.width(6.dp)) }
                    Text(f.optString("text"), style = MaterialTheme.typography.labelSmall, color = skin.textDim)
                }
            }
        }
    }
}

/** A piece of Discord text: its HTML when it has formatting, else as it is. */
@Composable
private fun RichPart(text: String, html: String, key: String, skin: Skin, linkColor: Color) {
    if (text.isEmpty()) return
    val shown = if (html.isNotEmpty()) runCatching { RichText.linkify(RichText.fromHtml(html, linkColor, skin.dark, key), linkColor) }.getOrNull() else null
    if (shown != null) Text(shown, style = MaterialTheme.typography.bodyMedium, color = skin.text)
    else Text(RichText.linkify(androidx.compose.ui.text.AnnotatedString(text), linkColor), style = MaterialTheme.typography.bodyMedium, color = skin.text)
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ComponentBlocks(repo: Repo, roomId: String, msg: Message, blocks: JSONArray, skin: Skin) {
    val scope = rememberCoroutineScope()
    val context = androidx.compose.ui.platform.LocalContext.current
    val uri = LocalUriHandler.current
    // The button or menu being sent (its custom_id), so it can't be pressed twice meanwhile.
    var busy by remember(msg.id) { mutableStateOf<String?>(null) }
    fun press(type: Int, customId: String, values: List<String>?) {
        if (busy != null) return
        busy = customId
        scope.launch {
            runCatching { repo.discordPress(roomId, msg.id, type, customId, values) }
                .onFailure { Banner.error(it.shown ?: tr("This interaction failed")) }
            // Discord's app waits for the bot's answer; a short pause shows it was sent.
            delay(800)
            busy = null
        }
    }
    val linkColor = Color(0xFF00A8FC)
    Column(Modifier.widthIn(max = 420.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        for (i in 0 until blocks.length()) {
            val b = blocks.optJSONObject(i) ?: continue
            val accent = b.optString("accent").takeIf { it.isNotEmpty() }?.let { parseColor(it, skin.accent) }
            val inner: @Composable () -> Unit = {
                when {
                    b.has("row") -> FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        val row = b.optJSONArray("row") ?: JSONArray()
                        for (k in 0 until row.length()) {
                            val c = row.optJSONObject(k) ?: continue
                            when (c.optInt("type")) {
                                2 -> DiscordButton(repo, c, busy == c.optString("custom_id")) {
                                    val url = c.optString("url")
                                    if (c.optInt("style") == 5 && url.isNotEmpty()) runCatching { uri.openUri(url) }
                                    else if (c.optString("custom_id").isNotEmpty()) press(2, c.optString("custom_id"), null)
                                }
                                else -> DiscordSelect(repo, roomId, c, skin, busy == c.optString("custom_id")) { values -> press(c.optInt("type"), c.optString("custom_id"), values) }
                            }
                        }
                    }
                    b.has("text") -> RichPart(b.optString("text"), b.optString("text_html"), msg.id + "#c$i", skin, linkColor)
                    b.has("media") -> Row(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                        val media = b.optJSONArray("media") ?: JSONArray()
                        for (k in 0 until minOf(media.length(), 4)) {
                            val url = media.optJSONObject(k)?.optString("url").orEmpty()
                            if (url.isNotEmpty()) MediaImage(repo, url, 720, Modifier.weight(1f, fill = false).heightIn(max = 220.dp).clip(RoundedCornerShape(4.dp)), ContentScale.Fit)
                        }
                    }
                    b.has("file") -> Row(verticalAlignment = Alignment.CenterVertically) {
                        androidx.compose.material3.Icon(androidx.compose.material.icons.Icons.Default.AttachFile, contentDescription = null, tint = skin.text, modifier = Modifier.size(16.dp))
                        Spacer(Modifier.width(4.dp))
                        Text(b.optString("file"), color = skin.text, style = MaterialTheme.typography.bodyMedium)
                    }
                    b.optBoolean("separator") -> Box(Modifier.fillMaxWidth().height(1.dp).background(skin.textDim.copy(alpha = 0.3f)))
                }
            }
            if (accent != null) Row(Modifier.height(IntrinsicSize.Min)) {
                Box(Modifier.width(3.dp).fillMaxHeight().background(accent))
                Spacer(Modifier.width(8.dp))
                Box { inner() }
            } else inner()
        }
    }
}

@Composable
private fun DiscordButton(repo: Repo, c: JSONObject, busy: Boolean, onClick: () -> Unit) {
    val style = c.optInt("style", 2)
    val disabled = c.optBoolean("disabled") || style == 6
    Row(
        Modifier.heightIn(min = 32.dp).clip(RoundedCornerShape(8.dp)).background(buttonColor(style))
            .alpha(if (disabled || busy) 0.5f else 1f)
            .clickable(enabled = !disabled && !busy, onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        c.optJSONObject("emoji")?.let { e ->
            if (e.has("id")) ReactionEmoji(repo, e.optString("name") + ":" + e.optString("id"), 18.dp, 16f) else Text(e.optString("name"))
            if (c.optString("label").isNotEmpty()) Spacer(Modifier.width(6.dp))
        }
        Text(c.optString("label"), color = Color.White, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (style == 5) Text(" ↗", color = Color.White, style = MaterialTheme.typography.labelLarge)
    }
}

/** A bot's menu: one pick at once, or several with OK. Menus of people, roles and channels
 *  (types 5 to 8) have no options of their own: the engine lists the server's roles and
 *  channels and the people seen in the chat when the menu is opened. */
@Composable
private fun DiscordSelect(repo: Repo, roomId: String, c: JSONObject, skin: Skin, busy: Boolean, pick: (List<String>) -> Unit) {
    val kind = c.optInt("type")
    val scope = rememberCoroutineScope()
    var loaded by remember(c.optString("custom_id")) { mutableStateOf<JSONArray?>(null) }
    val options = if (kind == 3) c.optJSONArray("options") ?: JSONArray() else loaded ?: JSONArray()
    val usable = kind in 3..8 && kind != 4 && !c.optBoolean("disabled") && (kind != 3 || options.length() > 0)
    val max = c.optInt("max_values", 1).coerceAtLeast(1)
    var open by remember { mutableStateOf(false) }
    val chosen = remember { mutableStateListOf<String>() }
    fun openMenu() {
        chosen.clear()
        if (kind == 3 || loaded != null) { open = true; return }
        scope.launch {
            loaded = runCatching { repo.discordSelectChoices(roomId, kind, c.optJSONArray("channel_types")) }.getOrDefault(JSONArray())
            open = true
        }
    }
    if (open && options.length() == 0) {
        MosaikSheet(title = c.optString("placeholder").ifEmpty { tr("Make a selection") }, onDismiss = { open = false }) { sheet ->
            SheetText(tr("Nothing to pick here yet"))
            SheetButton(tr("OK"), onClick = { sheet.close() })
        }
    }
    Box {
        Row(
            Modifier.widthIn(min = 200.dp, max = 360.dp).clip(RoundedCornerShape(6.dp))
                .background(if (skin.dark) Color(0xFF1E1F22) else Color(0xFFE3E5E8))
                .alpha(if (usable && !busy) 1f else 0.5f)
                .clickable(enabled = usable && !busy) { openMenu() }
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                c.optString("placeholder").ifEmpty { tr("Make a selection") },
                color = skin.textDim, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
            )
            Text(" ▾", color = skin.textDim)
        }
        if (open && max == 1 && options.length() > 0) DropdownMenu(expanded = true, onDismissRequest = { open = false }) {
            for (k in 0 until options.length()) {
                val o = options.optJSONObject(k) ?: continue
                DropdownMenuItem(
                    text = {
                        Column {
                            Text(o.optString("label"))
                            o.optString("description").takeIf { it.isNotEmpty() }?.let { Text(it, style = MaterialTheme.typography.labelSmall, color = skin.textDim) }
                        }
                    },
                    onClick = { open = false; pick(listOf(o.optString("value"))) },
                )
            }
        }
    }
    if (open && max > 1 && options.length() > 0) {
        val haptics = rememberHaptics()
        MosaikSheet(title = c.optString("placeholder").ifEmpty { tr("Make a selection") }, onDismiss = { open = false }) { sheet ->
            SheetCard(Modifier.heightIn(max = 460.dp)) {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    var first = true
                    for (k in 0 until options.length()) {
                        val o = options.optJSONObject(k) ?: continue
                        val v = o.optString("value")
                        if (!first) IosInsetDivider(startIndent = 16.dp)
                        first = false
                        IosSettingsRow(
                            title = o.optString("label"),
                            subtitle = o.optString("description"),
                            showChevron = false,
                            trailing = { Checkbox(checked = v in chosen, onCheckedChange = null) },
                            onClick = { haptics.tick(); if (v in chosen) chosen.remove(v) else if (chosen.size < max) chosen.add(v) },
                        )
                    }
                }
            }
            SheetButton(tr("OK"), enabled = chosen.size >= c.optInt("min_values", 1), onClick = { sheet.close { pick(chosen.toList()) } })
        }
    }
}

// ---- Bots' commands typed after "/" ----

/** A bot's command as the composer lists it. */
data class DiscordCommand(val id: String, val name: String, val description: String, val app: String, val options: JSONArray)

/** The commands of a Discord chat, loaded the first time "/" is typed. */
class DiscordCommands {
    var list by mutableStateOf<List<DiscordCommand>?>(null)
    var loading by mutableStateOf(false)

    suspend fun load(repo: Repo, roomId: String) {
        if (list != null || loading) return
        loading = true
        list = runCatching {
            val a = repo.discordCommands(roomId)
            (0 until a.length()).mapNotNull { a.optJSONObject(it) }.map {
                DiscordCommand(it.optString("id"), it.optString("name"), it.optString("description"), it.optString("app_name"), it.optJSONArray("options") ?: JSONArray())
            }
        }.getOrDefault(emptyList())
        loading = false
    }

    /** The command a draft runs ("/name …"), with what follows its name. */
    fun typed(draft: String): Pair<DiscordCommand, String>? {
        if (!draft.startsWith("/")) return null
        val name = draft.drop(1).substringBefore(' ').substringBefore('\n')
        val c = list?.firstOrNull { it.name == name } ?: return null
        return c to draft.drop(1 + name.length).trim()
    }
}

/** Suggestions while "/" and a command's start are typed; its options once it is chosen. */
@Composable
fun DiscordCommandBar(repo: Repo, roomId: String, draft: String, commands: DiscordCommands, skin: Skin, choose: (String) -> Unit) {
    if (!draft.startsWith("/")) return
    LaunchedEffect(roomId) { commands.load(repo, roomId) }
    val typed = commands.typed(draft)
    val query = draft.drop(1).substringBefore(' ')
    val box = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 2.dp).clip(RoundedCornerShape(14.dp)).background(skin.surfaceHigh)
    if (typed != null && draft.contains(' ')) {
        // Down the sub-commands already typed ("/cmd group sub …"), to the options left.
        var opts = typed.first.options
        var path = "/" + typed.first.name
        var rest = typed.second
        while (true) {
            val word = rest.substringBefore(' ')
            val sub = (0 until opts.length()).mapNotNull { opts.optJSONObject(it) }
                .firstOrNull { it.optInt("type") in 1..2 && it.optString("name").equals(word, ignoreCase = true) && rest.contains(' ') } ?: break
            path += " " + sub.optString("name")
            opts = sub.optJSONArray("options") ?: JSONArray()
            rest = rest.substringAfter(' ').trimStart()
        }
        if (opts.length() == 0) return
        Column(box.padding(horizontal = 16.dp, vertical = 8.dp)) {
            Text(path, color = skin.accent, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
            for (i in 0 until opts.length()) {
                val o = opts.optJSONObject(i) ?: continue
                // A sub-command is typed by its name, an option as "name:value".
                val sub = o.optInt("type") in 1..2
                Text(
                    o.optString("name") + (if (sub) " …" else ":") + (if (o.optBoolean("required")) " *" else "") + "  " + o.optString("description"),
                    color = skin.textDim, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
        return
    }
    val list = commands.list
    if (list == null) {
        if (commands.loading) Text(tr("Loading commands…"), color = skin.textDim, style = MaterialTheme.typography.bodySmall, modifier = box.padding(horizontal = 16.dp, vertical = 10.dp))
        return
    }
    val matching = list.filter { it.name.startsWith(query, ignoreCase = true) }.take(8)
    if (matching.isEmpty()) return
    Column(box.heightIn(max = 280.dp).verticalScroll(rememberScrollState())) {
        matching.forEach { c ->
            Column(Modifier.fillMaxWidth().clickable { choose("/" + c.name + " ") }.padding(horizontal = 16.dp, vertical = 8.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("/" + c.name, color = skin.text, style = MaterialTheme.typography.labelLarge, fontWeight = FontWeight.SemiBold)
                    if (c.app.isNotEmpty()) Text("  " + c.app, color = skin.textDim, style = MaterialTheme.typography.labelSmall)
                }
                if (c.description.isNotEmpty()) Text(c.description, color = skin.textDim, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

// ---- Stickers ----

/** Discord's stickers for this chat (the server's, then Discord's packs); one tap sends. */
@Composable
fun DiscordStickerSheet(repo: Repo, roomId: String, skin: Skin, close: () -> Unit, failed: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    var list by remember(roomId) { mutableStateOf<List<JSONObject>?>(null) }
    LaunchedEffect(roomId) {
        list = runCatching { repo.discordStickers(roomId).let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) } } }
            .onFailure { failed(it.shown ?: tr("Can't load the stickers")) }.getOrDefault(emptyList())
    }
    MosaikSheet(title = tr("Discord stickers"), onDismiss = close) { sheet ->
            val l = list
            when {
                l == null -> SheetText(tr("Loading…"))
                l.isEmpty() -> SheetText(tr("No stickers here"))
                else -> LazyVerticalGrid(GridCells.Adaptive(76.dp), Modifier.heightIn(max = 420.dp).padding(horizontal = 12.dp, vertical = 8.dp)) {
                    items(l, key = { it.optString("id") }) { s ->
                        Box(
                            Modifier.padding(4.dp).size(72.dp).clip(RoundedCornerShape(8.dp)).clickable {
                                // Sent from the app's scope: this sheet is gone once it has slid down.
                                app.omnichat.OmniApp.instance.scope.launch(kotlinx.coroutines.Dispatchers.Main) {
                                    runCatching { repo.discordSendSticker(roomId, s.optString("id")) }.onFailure { failed(it.shown ?: tr("Couldn't send the sticker")) }
                                }
                                sheet.close()
                            },
                            contentAlignment = Alignment.Center,
                        ) {
                            // Lottie stickers aren't drawn here: their name instead.
                            val shown = s.optInt("format") != 3 && MediaImage(repo, s.optString("url"), 240, Modifier.size(68.dp), ContentScale.Fit)
                            if (!shown) Text(s.optString("name"), color = skin.text, style = MaterialTheme.typography.labelSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
            }
    }
}

// ---- Voice channels ----

/** A server's voice channels with who is in each; joining one opens the call screen. */
@Composable
fun DiscordVoiceSheet(repo: Repo, roomId: String, skin: Skin, close: () -> Unit) {
    val context = androidx.compose.ui.platform.LocalContext.current
    var channels by remember(roomId) { mutableStateOf<List<JSONObject>?>(null) }
    var error by remember(roomId) { mutableStateOf<String?>(null) }
    LaunchedEffect(roomId) {
        // Kept fresh while open: people come and go.
        while (true) {
            runCatching { repo.discordVoiceChannels(roomId) }
                .onSuccess { o -> val a = o.optJSONArray("channels") ?: JSONArray(); channels = (0 until a.length()).mapNotNull { a.optJSONObject(it) }; error = null }
                .onFailure { error = it.shown ?: tr("No voice channels here") }
            delay(4000)
        }
    }
    MosaikSheet(title = tr("Voice channels"), onDismiss = close) { sheet ->
            val l = channels
            Column(Modifier.heightIn(max = 460.dp).verticalScroll(rememberScrollState()).padding(horizontal = 22.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                when {
                    error != null && l == null -> Text(error.orEmpty(), color = skin.textDim)
                    l == null -> SkeletonRows(rows = 4, avatar = 22.dp)
                    l.isEmpty() -> Text(tr("No voice channels here"), color = skin.textDim)
                    else -> {
                        var category = ""
                        l.forEach { c ->
                            val cat = c.optString("category")
                            if (cat.isNotEmpty() && cat != category) {
                                category = cat
                                Text(cat.uppercase(), color = skin.textDim, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold)
                            }
                            Column {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    androidx.compose.material3.Icon(
                                        if (c.optInt("kind") == 13) androidx.compose.material.icons.Icons.Default.Mic else androidx.compose.material.icons.Icons.AutoMirrored.Filled.VolumeUp,
                                        contentDescription = null, tint = skin.textDim, modifier = Modifier.size(18.dp),
                                    )
                                    Spacer(Modifier.width(6.dp))
                                    Text(c.optString("name"), color = skin.text, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
                                    TextButton(onClick = {
                                        sheet.close { app.omnichat.CallActivity.joinVoice(context, roomId, c.optString("id"), c.optString("name")) }
                                    }) { Text(tr("Join")) }
                                }
                                val members = c.optJSONArray("members") ?: JSONArray()
                                for (k in 0 until members.length()) {
                                    val m = members.optJSONObject(k) ?: continue
                                    Row(Modifier.padding(start = 20.dp, top = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                                        val avatar = m.optString("avatar")
                                        if (avatar.isNotEmpty()) MediaImage(repo, avatar, 64, Modifier.size(22.dp).clip(CircleShape))
                                        else Box(Modifier.size(22.dp).clip(CircleShape).background(avatarColor(m.optString("name"))))
                                        Spacer(Modifier.width(8.dp))
                                        Text(m.optString("name").ifEmpty { tr("Someone") }, color = skin.text, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f, fill = false))
                                        if (m.optBoolean("stream")) Text(" " + tr("LIVE"), color = Color(0xFFDA373C), style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.Bold)
                                        if (m.optBoolean("video")) androidx.compose.material3.Icon(androidx.compose.material.icons.Icons.Default.Videocam, contentDescription = null, tint = skin.textDim, modifier = Modifier.padding(start = 4.dp).size(14.dp))
                                        val icon = if (m.optBoolean("deaf")) androidx.compose.material.icons.Icons.Filled.HeadsetOff
                                            else if (m.optBoolean("mute")) androidx.compose.material.icons.Icons.Filled.MicOff else null
                                        if (icon != null) androidx.compose.material3.Icon(icon, contentDescription = null, tint = skin.textDim, modifier = Modifier.padding(start = 4.dp).size(14.dp))
                                    }
                                }
                            }
                        }
                    }
                }
            }
    }
}

// ---- Bots' forms (modals) ----

/** Shows the forms a bot opens in this chat (a "discord_modal" change) and sends them filled. */
@Composable
fun DiscordModalHost(repo: Repo, roomId: String, skin: Skin) {
    var modal by remember(roomId) { mutableStateOf<JSONObject?>(null) }
    LaunchedEffect(roomId) {
        app.omnichat.OmniApp.instance.changes.collect { ch ->
            if (ch.kind == "discord_modal" && ch.roomId == roomId) runCatching { modal = JSONObject(ch.data) }
        }
    }
    val m = modal ?: return
    val scope = rememberCoroutineScope()
    val context = androidx.compose.ui.platform.LocalContext.current
    val fields = m.optJSONArray("fields") ?: JSONArray()
    val values = remember(m.optString("id")) {
        androidx.compose.runtime.mutableStateMapOf<String, String>().apply {
            for (i in 0 until fields.length()) fields.optJSONObject(i)?.let { put(it.optString("custom_id"), it.optString("value")) }
        }
    }
    var sending by remember(m.optString("id")) { mutableStateOf(false) }
    MosaikSheet(title = m.optString("title"), subtitle = m.optString("app_name"), onDismiss = { if (!sending) modal = null }) { sheet ->
            Column(Modifier.heightIn(max = 520.dp).verticalScroll(rememberScrollState()).padding(horizontal = 22.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                val texts = m.optJSONArray("texts") ?: JSONArray()
                for (i in 0 until texts.length()) Text(texts.optString(i), style = MaterialTheme.typography.bodyMedium, color = skin.text)
                for (i in 0 until fields.length()) {
                    val f = fields.optJSONObject(i) ?: continue
                    val key = f.optString("custom_id")
                    val max = f.optInt("max", 4000)
                    androidx.compose.material3.OutlinedTextField(
                        value = values[key].orEmpty(),
                        onValueChange = { if (it.length <= max) values[key] = it },
                        label = { Text(f.optString("label") + if (f.optBoolean("required", true)) " *" else "") },
                        placeholder = f.optString("placeholder").takeIf { it.isNotEmpty() }?.let { p -> { Text(p) } },
                        supportingText = f.optString("description").takeIf { it.isNotEmpty() }?.let { d -> { Text(d) } },
                        singleLine = !f.optBoolean("long"),
                        minLines = if (f.optBoolean("long")) 3 else 1,
                        enabled = !sending,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
                if (m.optInt("other") > 0) Text(tr("Part of this form can only be filled in Discord's app"), style = MaterialTheme.typography.bodySmall, color = skin.textDim)
            }
            SheetButton(tr("Submit"), enabled = !sending, onClick = {
                sending = true
                scope.launch {
                    val body = JSONObject().apply { values.forEach { (k, v) -> put(k, v) } }
                    runCatching { repo.discordSubmitModal(roomId, m.optString("id"), body) }
                        .onSuccess { sending = false; sheet.close() }
                        .onFailure { Banner.error(it.shown ?: tr("This interaction failed")) }
                    sending = false
                }
            })
    }
}
