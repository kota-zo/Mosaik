package app.omnichat.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.outlined.Block
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import app.omnichat.OmniApp
import app.omnichat.Repo
import app.omnichat.tr
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * What is behind a chat's messages: nothing, a colour fade, a photo, or the network's own (the
 * chat's theme on Instagram). Chosen for one chat or for all of them.
 */
data class ChatBackground(
    /** "none", "colors", "photo" or "platform" (the network's own, when it has one). */
    val kind: String = "platform",
    val colors: List<Color> = emptyList(),
    val file: String = "",
    /** How much the picture is darkened (or, on a light look, lightened), 0..1. */
    val dim: Float = 0.1f,
    val blur: Float = 0f,
) {
    fun json(): JSONObject = JSONObject().put("kind", kind).put("file", file).put("dim", dim.toDouble()).put("blur", blur.toDouble())
        .put("colors", JSONArray(colors.map { it.value.shr(32).toLong() }))

    companion object {
        fun of(o: JSONObject): ChatBackground = ChatBackground(
            o.optString("kind", "platform"),
            o.optJSONArray("colors")?.let { a -> (0 until a.length()).map { Color(a.getLong(it).toInt()) } }.orEmpty(),
            o.optString("file"), o.optDouble("dim", 0.1).toFloat(), o.optDouble("blur", 0.0).toFloat(),
        )
    }
}

object Backgrounds {
    val version = MutableStateFlow(0)
    private fun prefs(context: Context) = context.getSharedPreferences("backgrounds", Context.MODE_PRIVATE)

    /** The background set for a chat ("" for all chats), null when none was set there. */
    fun own(context: Context, roomId: String): ChatBackground? =
        prefs(context).getString("b:$roomId", null)?.let { runCatching { ChatBackground.of(JSONObject(it)) }.getOrNull() }

    /** The one to show in a chat: its own, else the one of all chats. */
    fun of(context: Context, roomId: String): ChatBackground = own(context, roomId) ?: own(context, "") ?: ChatBackground()

    fun set(context: Context, roomId: String, b: ChatBackground?) {
        val before = own(context, roomId)
        prefs(context).edit().apply { if (b == null) remove("b:$roomId") else putString("b:$roomId", b.json().toString()) }.apply()
        // A replaced photo is no longer needed.
        if (before != null && before.file.isNotEmpty() && before.file != b?.file) runCatching { File(before.file).delete() }
        version.value++
    }

    /** A picked photo, kept in the app at the screen's size. */
    suspend fun keepPhoto(context: Context, uri: Uri): String? = withContext(Dispatchers.IO) {
        runCatching {
            val screen = context.resources.displayMetrics
            val bmp = ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.contentResolver, uri)) { d, info, _ ->
                d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                val k = maxOf(screen.widthPixels.toFloat() / info.size.width, screen.heightPixels.toFloat() / info.size.height)
                if (k < 1f) d.setTargetSize((info.size.width * k).toInt().coerceAtLeast(1), (info.size.height * k).toInt().coerceAtLeast(1))
            }
            val dir = File(context.filesDir, "backgrounds").apply { mkdirs() }
            val out = File(dir, "bg-${System.currentTimeMillis()}.jpg")
            out.outputStream().use { bmp.compress(Bitmap.CompressFormat.JPEG, 90, it) }
            out.absolutePath
        }.getOrNull()
    }

    /** Ready-made fades, dark enough for the messages to stay readable. */
    val fades: List<List<Color>> = listOf(
        listOf(Color(0xFF0B1026), Color(0xFF2B1B52), Color(0xFF5B2A6E)),
        listOf(Color(0xFF021B2B), Color(0xFF0A4A5C), Color(0xFF14746F)),
        listOf(Color(0xFF1A0B12), Color(0xFF4A1630), Color(0xFF8A2F3F)),
        listOf(Color(0xFF0A0F0A), Color(0xFF12351F), Color(0xFF2F6B3C)),
        listOf(Color(0xFF14100A), Color(0xFF3D2A12), Color(0xFF7A4E1D)),
        listOf(Color(0xFF060B1F), Color(0xFF0E2A6B), Color(0xFF2F62D6)),
        listOf(Color(0xFF101014), Color(0xFF26262E), Color(0xFF3B3B47)),
        listOf(Color(0xFFFDF3F0), Color(0xFFF3D9E4), Color(0xFFD9CCF2)),
        listOf(Color(0xFFEFF7FB), Color(0xFFD2E8F3), Color(0xFFBFD7EF)),
    )
}

/** The network's own theme of a chat (Instagram): a picture or colours behind, and the bubbles' colours. */
data class PlatformTheme(
    val image: String, val colors: List<Color>,
    val mine: List<Color> = emptyList(), val onMine: Color? = null, val theirs: Color? = null, val onTheirs: Color? = null,
)

private fun parseTheme(json: String, dark: Boolean): PlatformTheme? = runCatching {
    val o = JSONObject(json).getJSONObject(if (dark) "dark" else "light")
    val mine = o.optJSONArray("bubble")?.let { a -> (0 until a.length()).mapNotNull { i -> parseColor(a.optString(i)) } }.orEmpty()
    PlatformTheme(
        o.optString("image"), listOfNotNull(parseColor(o.optString("color"))), mine,
        parseColor(o.optString("bubbleText")), parseColor(o.optString("theirs")), parseColor(o.optString("theirsText")),
    ).takeIf { it.image.isNotEmpty() || it.colors.isNotEmpty() || it.mine.isNotEmpty() }
}.getOrNull()

/** The themes read so far, so a chat opens with its own at once. */
private val themes = java.util.concurrent.ConcurrentHashMap<String, String>()

@Composable
private fun platformTheme(repo: Repo, roomId: String): PlatformTheme? {
    val dark = LocalSkin.current.dark
    var json by remember(roomId) { mutableStateOf(themes[roomId].orEmpty()) }
    LaunchedEffect(roomId) {
        if (roomId.isEmpty()) return@LaunchedEffect
        suspend fun read() { json = repo.chatTheme(roomId).orEmpty().also { themes[roomId] = it } }
        read()
        OmniApp.instance.changes.collect { if (it.kind == "theme" && it.roomId == roomId) read() }
    }
    return remember(json, dark) { if (json.isEmpty()) null else parseTheme(json, dark) }
}

/** A chat in the colours of its theme on the network (its bubbles; its background is drawn behind). */
@Composable
fun ChatThemed(repo: Repo, roomId: String, network: String, content: @Composable () -> Unit) {
    if (network != "instagram") { content(); return }
    val context = LocalContext.current
    val ver by Backgrounds.version.collectAsState()
    val wanted = remember(roomId, ver) { Backgrounds.of(context, roomId).kind == "platform" }
    val t = platformTheme(repo, roomId).takeIf { wanted }
    val skin = LocalSkin.current
    val themed = remember(skin, t) {
        if (t == null) skin else skin.copy(
            mine = t.mine.ifEmpty { skin.mine }, onMine = t.onMine ?: skin.onMine,
            theirs = t.theirs ?: skin.theirs, onTheirs = t.onTheirs ?: skin.onTheirs,
        )
    }
    androidx.compose.runtime.CompositionLocalProvider(LocalSkin provides themed) { content() }
}

/** "#RRGGBB", "AARRGGBB"… as Instagram writes colours. */
private fun parseColor(s: String): Color? {
    val h = s.removePrefix("#").removePrefix("0x")
    return when (h.length) {
        6 -> h.toLongOrNull(16)?.let { Color(0xFF000000 or it) }
        8 -> h.toLongOrNull(16)?.let { Color(it) }
        else -> null
    }
}

/** Behind the messages of a chat. Draws nothing when the chat has no background. */
@Composable
fun ChatBackgroundLayer(repo: Repo, roomId: String) {
    val context = LocalContext.current
    val ver by Backgrounds.version.collectAsState()
    val b = remember(roomId, ver) { Backgrounds.of(context, roomId) }
    val theme = if (b.kind == "platform") platformTheme(repo, roomId) else null
    BackgroundArt(repo, b, theme, Modifier.fillMaxSize())
}

@Composable
private fun BackgroundArt(repo: Repo, b: ChatBackground, theme: PlatformTheme?, modifier: Modifier) {
    val dark = LocalSkin.current.dark
    val veil = (if (dark) Color.Black else Color.White).copy(alpha = b.dim.coerceIn(0f, 0.9f))
    val soft = if (b.blur > 0f) Modifier.blur((b.blur * 24).dp) else Modifier
    when {
        b.kind == "photo" && b.file.isNotEmpty() -> Box(modifier) {
            var bmp by remember(b.file) { mutableStateOf<ImageBitmap?>(null) }
            LaunchedEffect(b.file) { bmp = loadBitmap(b.file, 2048) }
            bmp?.let { Image(it, null, Modifier.fillMaxSize().then(soft), contentScale = ContentScale.Crop) }
            Box(Modifier.fillMaxSize().background(veil))
        }
        b.kind == "colors" && b.colors.isNotEmpty() -> Box(modifier.background(brush(b.colors)))
        b.kind == "platform" && theme != null -> Box(modifier) {
            if (theme.colors.isNotEmpty()) Box(Modifier.fillMaxSize().background(brush(theme.colors)))
            if (theme.image.isNotEmpty()) MediaImage(repo, theme.image, 2048, Modifier.fillMaxSize().then(soft), ContentScale.Crop)
            Box(Modifier.fillMaxSize().background(veil))
        }
    }
}

private fun brush(colors: List<Color>): Brush =
    if (colors.size == 1) Brush.verticalGradient(listOf(colors[0], colors[0])) else Brush.linearGradient(colors)

/** Choosing the background of a chat ([roomId] "" for all chats). */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BackgroundSheet(repo: Repo, roomId: String, close: () -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    val ver by Backgrounds.version.collectAsState()
    val own = remember(roomId, ver) { Backgrounds.own(context, roomId) }
    val now = own ?: Backgrounds.of(context, roomId)
    val theme = platformTheme(repo, roomId)
    fun use(b: ChatBackground?) = Backgrounds.set(context, roomId, b)
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri != null) scope.launch {
            Backgrounds.keepPhoto(context, uri)?.let { use(ChatBackground("photo", file = it, dim = if (now.kind == "photo") now.dim else 0.3f, blur = now.blur)) }
        }
    }
    ModalBottomSheet(
        onDismissRequest = close, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = AppleColors.groupedBg(skin.dark),
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).navigationBarsPadding()) {
            Text(
                if (roomId.isEmpty()) tr("Background of all chats") else tr("Chat background"),
                style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold, color = skin.text,
            )
            // How it looks, with two messages over it.
            Box(
                Modifier.padding(vertical = 14.dp).fillMaxWidth().height(210.dp).clip(RoundedCornerShape(20.dp)).background(skin.wallpaper)
                    .border(0.5.dp, AppleColors.separator(skin.dark), RoundedCornerShape(20.dp)),
            ) {
                BackgroundArt(repo, now, theme, Modifier.fillMaxSize())
                Column(Modifier.fillMaxSize().padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp, Alignment.Bottom)) {
                    Text(
                        tr("What do you think of this one?"), color = skin.onTheirs, style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.clip(RoundedCornerShape(18.dp)).background(skin.theirs).padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                    Text(
                        tr("Looks great"), color = skin.onMine, style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.align(Alignment.End).clip(RoundedCornerShape(18.dp)).background(skin.mineSolid).padding(horizontal = 12.dp, vertical = 8.dp),
                    )
                }
            }
            Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                @Composable
                fun Tile(chosen: Boolean, label: String, go: () -> Unit, art: @Composable () -> Unit) = Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    Box(
                        Modifier.size(64.dp, 92.dp).clip(RoundedCornerShape(16.dp)).background(skin.surfaceHigh)
                            .border(if (chosen) 2.dp else 0.5.dp, if (chosen) skin.accent else AppleColors.separator(skin.dark), RoundedCornerShape(16.dp))
                            .clickable(onClick = go),
                        contentAlignment = Alignment.Center,
                    ) {
                        art()
                        if (chosen) Box(Modifier.align(Alignment.BottomEnd).padding(5.dp).size(18.dp).clip(RoundedCornerShape(9.dp)).background(skin.accent), contentAlignment = Alignment.Center) {
                            Icon(Icons.Default.Check, null, tint = skin.onAccent, modifier = Modifier.size(13.dp))
                        }
                    }
                    if (label.isNotEmpty()) Text(label, style = MaterialTheme.typography.labelSmall, color = skin.textDim, modifier = Modifier.padding(top = 4.dp))
                }
                Tile(now.kind == "none" || (now.kind == "platform" && theme == null), tr("None"), { use(ChatBackground("none")) }) { Icon(Icons.Outlined.Block, null, tint = skin.textDim) }
                theme?.let { t ->
                    Tile(now.kind == "platform", tr("From the network"), { use(ChatBackground("platform", dim = now.dim, blur = now.blur)) }) {
                        BackgroundArt(repo, ChatBackground("platform", dim = 0.1f), t, Modifier.fillMaxSize())
                    }
                }
                Tile(now.kind == "photo", tr("Photo"), { pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }) {
                    if (now.kind == "photo") BackgroundArt(repo, now.copy(dim = 0.1f, blur = 0f), null, Modifier.fillMaxSize())
                    else Icon(Icons.Outlined.Image, null, tint = skin.textDim)
                }
                Backgrounds.fades.forEach { c ->
                    Tile(now.kind == "colors" && now.colors == c, "", { use(ChatBackground("colors", colors = c)) }) { Box(Modifier.fillMaxSize().background(brush(c))) }
                }
            }
            if (now.kind == "photo" || (now.kind == "platform" && theme != null)) {
                @Composable
                fun Level(label: String, value: Float, set: (Float) -> Unit) {
                    var at by remember(label, roomId) { mutableStateOf(value) }
                    Text(label, style = MaterialTheme.typography.labelLarge, color = skin.text, modifier = Modifier.padding(top = 14.dp))
                    Slider(
                        at, { at = it }, onValueChangeFinished = { set(at) },
                        colors = SliderDefaults.colors(thumbColor = skin.accent, activeTrackColor = skin.accent, inactiveTrackColor = skin.surfaceHigh),
                    )
                }
                Level(if (skin.dark) tr("Darken") else tr("Lighten"), now.dim) { use(now.copy(dim = it)) }
                if (android.os.Build.VERSION.SDK_INT >= 31) Level(tr("Blur"), now.blur) { use(now.copy(blur = it)) }
            }
            if (own != null) {
                Spacer(Modifier.height(6.dp))
                Text(
                    if (roomId.isEmpty()) tr("Reset") else tr("Same as the other chats"),
                    color = AppleColors.iosRed(skin.dark), fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.clip(RoundedCornerShape(12.dp)).clickable { use(null) }.padding(horizontal = 4.dp, vertical = 12.dp),
                )
            }
            if (roomId.isNotEmpty()) Text(
                tr("Only you see it, unless it comes from the network."), style = MaterialTheme.typography.labelSmall, color = skin.textDim,
                modifier = Modifier.padding(vertical = 10.dp),
            )
            Spacer(Modifier.height(12.dp).width(1.dp))
        }
    }
}
