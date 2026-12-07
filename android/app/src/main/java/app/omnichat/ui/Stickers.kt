package app.omnichat.ui

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.ImageDecoder
import android.graphics.RectF
import android.graphics.drawable.AnimatedImageDrawable
import android.os.Build
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.outlined.Face
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.launch
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Star
import androidx.compose.material.icons.outlined.StarOutline
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.Dialog
import app.omnichat.Message
import app.omnichat.Repo
import app.omnichat.tr
import com.airbnb.lottie.LottieCompositionFactory
import com.airbnb.lottie.LottieDrawable
import com.airbnb.lottie.compose.LottieAnimation
import com.airbnb.lottie.compose.LottieCompositionSpec
import com.airbnb.lottie.compose.LottieConstants
import com.airbnb.lottie.compose.rememberLottieComposition
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import java.io.File
import java.util.zip.GZIPInputStream
import java.util.zip.ZipInputStream

/** A sticker, from any network: shown on its own, without a bubble, moving when it moves. */
fun Message.isSticker() = content.optString("type") == "m.sticker" && mediaUrl.isNotEmpty() && !redacted

/** What a sticker's file is, told from its first bytes (networks' types are not always right). */
private sealed interface StickerFile {
    /** A still picture (WebP, PNG, JPEG). */
    data class Still(val path: String) : StickerFile
    /** An animated WebP or GIF. */
    data class Moving(val path: String) : StickerFile
    /** A Lottie drawing: Discord's JSON, Telegram's TGS (gzip), WhatsApp's WAS (zip). */
    data class Drawn(val json: String, val path: String) : StickerFile
    /** Telegram's WebM. */
    data class Filmed(val path: String) : StickerFile
}

private fun readSticker(path: String): StickerFile? = runCatching {
    val head = ByteArray(32)
    val n = File(path).inputStream().use { it.read(head) }
    fun at(i: Int, s: String) = n >= i + s.length && s.indices.all { head[i + it] == s[it].code.toByte() }
    when {
        at(0, "RIFF") && at(8, "WEBP") -> if (at(12, "VP8X") && head[20].toInt() and 2 != 0) StickerFile.Moving(path) else StickerFile.Still(path)
        at(0, "GIF8") -> StickerFile.Moving(path)
        n > 2 && head[0] == 0x1f.toByte() && head[1] == 0x8b.toByte() ->
            StickerFile.Drawn(GZIPInputStream(File(path).inputStream()).use { it.readBytes().decodeToString() }, path)
        at(0, "PK") -> ZipInputStream(File(path).inputStream()).use { zip ->
            var json: String? = null
            generateSequence { zip.nextEntry }.forEach { e ->
                if (e.name.endsWith(".json") && e.size < 4_000_000) {
                    val text = zip.readBytes().decodeToString()
                    if (text.contains("\"layers\"") && (json == null || text.length > json.length)) json = text
                }
            }
            json?.let { StickerFile.Drawn(it, path) }
        }
        n > 4 && head[0] == 0x1A.toByte() && head[1] == 0x45.toByte() && head[2] == 0xDF.toByte() -> StickerFile.Filmed(path)
        at(0, "{") -> StickerFile.Drawn(File(path).readText(), path)
        else -> StickerFile.Still(path)
    }
}.getOrNull()

@Composable
fun StickerView(repo: Repo, uri: String, modifier: Modifier, moving: Boolean = true) {
    var file by remember(uri) { mutableStateOf<StickerFile?>(null) }
    LaunchedEffect(uri) {
        if (file == null) file = withContext(Dispatchers.IO) { repo.mediaPath(uri)?.let { readSticker(it) } }
    }
    Box(modifier, contentAlignment = Alignment.Center) {
        when (val f = file) {
            null -> Unit
            is StickerFile.Still -> MediaImage(repo, uri, 512, Modifier.fillMaxSize(), ContentScale.Fit)
            is StickerFile.Moving ->
                if (!moving || Build.VERSION.SDK_INT < 28) MediaImage(repo, uri, 512, Modifier.fillMaxSize(), ContentScale.Fit)
                else MovingPicture(f.path)
            is StickerFile.Drawn -> {
                val drawing by rememberLottieComposition(LottieCompositionSpec.JsonString(f.json))
                LottieAnimation(drawing, Modifier.fillMaxSize(), iterations = if (moving) LottieConstants.IterateForever else 1)
            }
            is StickerFile.Filmed -> LoopingVideo(f.path)
        }
    }
}

/** An animated WebP or GIF (Android 9 and later). */
@androidx.annotation.RequiresApi(28)
@Composable
private fun MovingPicture(path: String) {
    var picture by remember(path) { mutableStateOf<android.graphics.drawable.Drawable?>(null) }
    LaunchedEffect(path) {
        picture = withContext(Dispatchers.IO) {
            runCatching {
                ImageDecoder.decodeDrawable(ImageDecoder.createSource(File(path))) { d, info, _ ->
                    val big = maxOf(info.size.width, info.size.height)
                    if (big > 512) d.setTargetSize(info.size.width * 512 / big, info.size.height * 512 / big)
                }
            }.getOrNull()
        }
    }
    DisposableEffect(picture) { onDispose { (picture as? AnimatedImageDrawable)?.stop() } }
    AndroidView(
        factory = { android.widget.ImageView(it).apply { scaleType = android.widget.ImageView.ScaleType.FIT_CENTER } },
        update = { v ->
            if (v.drawable !== picture) {
                v.setImageDrawable(picture)
                (picture as? AnimatedImageDrawable)?.apply { repeatCount = AnimatedImageDrawable.REPEAT_INFINITE; start() }
            }
        },
        modifier = Modifier.fillMaxSize(),
    )
}

/** A short silent film in a loop (Telegram's video stickers). */
@Composable
private fun LoopingVideo(path: String) {
    AndroidView(
        factory = { ctx ->
            android.view.TextureView(ctx).apply {
                isOpaque = false
                surfaceTextureListener = object : android.view.TextureView.SurfaceTextureListener {
                    private var player: android.media.MediaPlayer? = null
                    override fun onSurfaceTextureAvailable(st: android.graphics.SurfaceTexture, w: Int, h: Int) {
                        player = runCatching {
                            android.media.MediaPlayer().apply {
                                setDataSource(path)
                                setSurface(android.view.Surface(st))
                                isLooping = true
                                setVolume(0f, 0f)
                                setOnPreparedListener { it.start() }
                                prepareAsync()
                            }
                        }.getOrNull()
                    }
                    override fun onSurfaceTextureSizeChanged(st: android.graphics.SurfaceTexture, w: Int, h: Int) = Unit
                    override fun onSurfaceTextureDestroyed(st: android.graphics.SurfaceTexture): Boolean { player?.release(); player = null; return true }
                    override fun onSurfaceTextureUpdated(st: android.graphics.SurfaceTexture) = Unit
                }
            }
        },
        modifier = Modifier.fillMaxSize(),
    )
}

/** A sticker in a chat. Its place never changes while it loads. */
@Composable
fun StickerMessage(repo: Repo, msg: Message, size: Dp = 150.dp) {
    StickerView(repo, msg.mediaUrl, Modifier.padding(vertical = 2.dp).size(size))
}

/** Stickers kept by the user, newest first. */
object KeptStickers {
    private const val KEY = "kept"
    private fun prefs(context: Context) = context.getSharedPreferences("stickers", Context.MODE_PRIVATE)
    fun all(context: Context): List<String> = runCatching {
        val a = JSONArray(prefs(context).getString(KEY, "[]"))
        (0 until a.length()).map { a.getString(it) }
    }.getOrDefault(emptyList())
    fun toggle(context: Context, uri: String): Boolean {
        val now = all(context)
        val kept = uri !in now
        val next = if (kept) (listOf(uri) + now).take(200) else now - uri
        prefs(context).edit().putString(KEY, JSONArray(next).toString()).apply()
        return kept
    }
}

object StickerOut {
    /**
     * A sticker's file ready for a network: WhatsApp and Snapchat take a 512 px WebP (an animated
     * one as it is on WhatsApp), Instagram a PNG; Discord and Telegram take the file itself.
     */
    suspend fun ready(context: Context, path: String, network: String): File = withContext(Dispatchers.IO) {
        val file = readSticker(path) ?: throw IllegalStateException(tr("Can't read this sticker."))
        val dir = File(context.cacheDir, "stickers").apply { mkdirs() }
        dir.listFiles()?.filter { it.lastModified() < System.currentTimeMillis() - 86_400_000 }?.forEach { it.delete() }
        fun named(ext: String) = File(dir, "sticker-${System.nanoTime()}.$ext")
        val webp = File(path).inputStream().use { s -> val h = ByteArray(12); s.read(h) == 12 && h.copyOfRange(8, 12).decodeToString() == "WEBP" }
        when {
            file is StickerFile.Moving && webp && network == "whatsapp" -> File(path).copyTo(named("webp"))
            file is StickerFile.Moving && network in setOf("discord", "telegram") -> File(path).copyTo(named(if (webp) "webp" else "gif"))
            file is StickerFile.Filmed && network == "telegram" -> File(path).copyTo(named("webm"))
            else -> {
                val picture = picture(context, file) ?: throw IllegalStateException(tr("Can't read this sticker."))
                val png = network == "instagram"
                val square = Bitmap.createBitmap(512, 512, Bitmap.Config.ARGB_8888)
                val k = minOf(512f / picture.width, 512f / picture.height)
                val w = picture.width * k
                val h = picture.height * k
                Canvas(square).drawBitmap(
                    picture, null, RectF((512 - w) / 2, (512 - h) / 2, (512 + w) / 2, (512 + h) / 2),
                    android.graphics.Paint(android.graphics.Paint.FILTER_BITMAP_FLAG or android.graphics.Paint.ANTI_ALIAS_FLAG),
                )
                val out = named(if (png) "png" else "webp")
                @Suppress("DEPRECATION")
                out.outputStream().use { s ->
                    if (png) square.compress(Bitmap.CompressFormat.PNG, 100, s)
                    // WhatsApp refuses still stickers above 100 KB.
                    else square.compress(if (Build.VERSION.SDK_INT >= 30) Bitmap.CompressFormat.WEBP_LOSSY else Bitmap.CompressFormat.WEBP, 80, s)
                }
                out
            }
        }
    }

    private fun picture(context: Context, file: StickerFile): Bitmap? = when (file) {
        is StickerFile.Still -> android.graphics.BitmapFactory.decodeFile(file.path)
        is StickerFile.Moving -> android.graphics.BitmapFactory.decodeFile(file.path)
        is StickerFile.Filmed -> android.media.MediaMetadataRetriever().run {
            try { setDataSource(file.path); getFrameAtTime(0) } finally { release() }
        }
        is StickerFile.Drawn -> LottieCompositionFactory.fromJsonStringSync(file.json, null).value?.let { c ->
            val d = LottieDrawable()
            d.composition = c
            d.progress = 0.3f
            val b = Bitmap.createBitmap(512, 512, Bitmap.Config.ARGB_8888)
            d.setBounds(0, 0, 512, 512)
            d.draw(Canvas(b))
            b
        }
    }
}

/** The composer's panel: every emoji, or the stickers kept and lately seen. */
@Composable
fun ExpressionPanel(repo: Repo, modifier: Modifier, pickEmoji: (String) -> Unit, pickSticker: ((String) -> Unit)?) {
    val skin = LocalSkin.current
    var tab by remember { mutableIntStateOf(lastTab) }
    // A chat that takes no stickers: the emoji only.
    if (pickSticker == null) {
        EmojiPanel(modifier, pickEmoji)
        return
    }
    Column(modifier) {
        Row(
            Modifier.padding(horizontal = 12.dp, vertical = 6.dp).clip(RoundedCornerShape(14.dp)).background(skin.surfaceHigh).padding(3.dp),
            horizontalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            listOf(tr("Emoji"), tr("Stickers")).forEachIndexed { i, label ->
                Box(
                    Modifier.weight(1f).clip(RoundedCornerShape(11.dp))
                        .background(if (tab == i) skin.textDim.copy(alpha = 0.28f) else Color.Transparent)
                        .clickable(interactionSource = null, indication = null) { tab = i; lastTab = i }.padding(vertical = 6.dp),
                    contentAlignment = Alignment.Center,
                ) { Text(label, color = if (tab == i) skin.text else skin.textDim, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.labelLarge) }
            }
        }
        if (tab == 0) EmojiPanel(Modifier.fillMaxWidth().weight(1f), pickEmoji)
        else StickerTray(repo, Modifier.fillMaxWidth().weight(1f), pickSticker)
    }
}

private var lastTab = 0

/** The tray's tabs: favourites and recent stickers, then each pack kept, then the sticker maker. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun StickerTray(repo: Repo, modifier: Modifier, pick: (String) -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var kept by remember { mutableStateOf(KeptStickers.all(context)) }
    var recent by remember { mutableStateOf<List<String>?>(null) }
    var packs by remember { mutableStateOf<List<Repo.StickerPack>>(emptyList()) }
    var shown by remember { mutableStateOf(lastPack) }
    var making by remember { mutableStateOf(false) }
    var removing by remember { mutableStateOf<Pair<Repo.StickerPack, String>?>(null) }
    suspend fun reload() { packs = runCatching { repo.stickerPacks() }.getOrDefault(emptyList()) }
    LaunchedEffect(Unit) { recent = runCatching { repo.recentStickers() }.getOrDefault(emptyList()); reload() }
    val pack = packs.firstOrNull { it.id == shown }
    @Composable
    fun Cell(uri: String, own: Repo.StickerPack? = null) = Box(
        Modifier.aspectRatio(1f).clip(RoundedCornerShape(14.dp)).combinedClickable(
            onClick = { pick(uri) },
            onLongClick = {
                if (own != null) removing = own to uri
                else { KeptStickers.toggle(context, uri); kept = KeptStickers.all(context) }
            },
        ).padding(6.dp),
    ) { StickerView(repo, uri, Modifier.fillMaxSize(), moving = false) }
    @Composable
    fun Tab(selected: Boolean, onLong: (() -> Unit)? = null, go: () -> Unit, content: @Composable () -> Unit) = Box(
        Modifier.size(40.dp).clip(RoundedCornerShape(10.dp))
            .background(if (selected) skin.textDim.copy(alpha = 0.28f) else Color.Transparent)
            .combinedClickable(onClick = go, onLongClick = onLong).padding(5.dp),
        contentAlignment = Alignment.Center,
    ) { content() }
    Column(modifier) {
        LazyRow(Modifier.fillMaxWidth().padding(horizontal = 8.dp), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            item { Tab(pack == null, go = { shown = ""; lastPack = "" }) { Icon(Icons.Outlined.StarOutline, tr("Favourites"), tint = skin.text) } }
            items(packs, key = { it.id }) { p ->
                Tab(pack?.id == p.id, onLong = { removing = p to "" }, go = { shown = p.id; lastPack = p.id }) {
                    val first = p.stickers.firstOrNull()
                    if (first != null) StickerView(repo, first, Modifier.fillMaxSize(), moving = false)
                    else Icon(Icons.Outlined.Face, p.title, tint = skin.text)
                }
            }
            item { Tab(false, go = { making = true }) { Icon(Icons.Filled.Add, tr("New sticker"), tint = skin.text) } }
        }
        Box(Modifier.fillMaxWidth().weight(1f)) {
            if (pack != null) {
                LazyVerticalGrid(GridCells.Adaptive(82.dp), Modifier.fillMaxSize().padding(horizontal = 8.dp)) {
                    item(span = { GridItemSpan(maxLineSpan) }) { Heading(if (pack.mine) tr("My stickers") else pack.title) }
                    items(pack.stickers, key = { "p$it" }) { Cell(it, pack.takeIf { p -> p.mine }) }
                    if (pack.mine) item(span = { GridItemSpan(maxLineSpan) }) {
                        Text(
                            if (pack.stickers.isEmpty()) tr("Make stickers from your photos with +.") else tr("Hold a sticker to remove it."),
                            color = skin.textDim, style = MaterialTheme.typography.labelSmall, modifier = Modifier.padding(8.dp),
                        )
                    }
                }
            } else {
                val others = recent.orEmpty().filter { it !in kept }
                if (recent != null && kept.isEmpty() && others.isEmpty()) {
                    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                        Text(tr("Stickers you receive will show here."), color = skin.textDim, style = MaterialTheme.typography.bodyMedium)
                    }
                } else LazyVerticalGrid(GridCells.Adaptive(82.dp), Modifier.fillMaxSize().padding(horizontal = 8.dp)) {
                    if (kept.isNotEmpty()) {
                        item(span = { GridItemSpan(maxLineSpan) }) { Heading(tr("Favourites")) }
                        items(kept, key = { "k$it" }) { Cell(it) }
                    }
                    if (others.isNotEmpty()) {
                        item(span = { GridItemSpan(maxLineSpan) }) { Heading(tr("Recent")) }
                        items(others, key = { "r$it" }) { Cell(it) }
                    }
                    item(span = { GridItemSpan(maxLineSpan) }) {
                        Text(
                            tr("Hold a sticker to add it to your favourites or remove it."), color = skin.textDim,
                            style = MaterialTheme.typography.labelSmall, modifier = Modifier.padding(8.dp),
                        )
                    }
                }
            }
        }
    }
    if (making) StickerMakerDialog(repo, close = { making = false }) {
        scope.launch { reload(); packs.firstOrNull { it.mine }?.let { shown = it.id; lastPack = it.id } }
    }
    removing?.let { (p, uri) ->
        ConfirmSheet(
            title = if (uri.isEmpty()) tr("Remove this sticker pack?") else tr("Remove this sticker?"),
            message = if (uri.isEmpty()) (if (p.mine) tr("My stickers") else p.title) else "",
            confirm = tr("Remove"),
            onConfirm = {
                scope.launch {
                    runCatching { repo.removeSticker(p.id, uri) }
                    if (uri.isEmpty() && shown == p.id) { shown = ""; lastPack = "" }
                    reload()
                }
            },
            onDismiss = { removing = null },
        )
    }
}

private var lastPack = ""

@Composable
private fun Heading(text: String) = Text(
    text, color = LocalSkin.current.textDim, style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold,
    modifier = Modifier.padding(start = 6.dp, top = 8.dp, bottom = 2.dp),
)

/** A sticker tapped in a chat: larger, to keep it or send it here. */
@Composable
fun StickerDialog(repo: Repo, uri: String, close: () -> Unit, send: (() -> Unit)?, addPack: (() -> Unit)? = null) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var kept by remember(uri) { mutableStateOf(uri in KeptStickers.all(context)) }
    Dialog(onDismissRequest = close) {
        Column(
            Modifier.clip(RoundedCornerShape(26.dp)).background(skin.surfaceHigh).padding(20.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            StickerView(repo, uri, Modifier.size(220.dp))
            Row(Modifier.padding(top = 16.dp), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                @Composable
                fun Action(text: String, strong: Boolean, icon: (@Composable () -> Unit)? = null, go: () -> Unit) = Row(
                    Modifier.clip(RoundedCornerShape(20.dp)).background(if (strong) skin.accent else skin.textDim.copy(alpha = 0.2f))
                        .clickable(onClick = go).padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    icon?.invoke()
                    Text(text, color = if (strong) skin.onAccent else skin.text, fontWeight = FontWeight.SemiBold)
                }
                Action(
                    if (kept) tr("Remove") else tr("Keep"), false,
                    { Icon(if (kept) Icons.Filled.Star else Icons.Outlined.StarOutline, null, tint = skin.text, modifier = Modifier.size(18.dp)) },
                ) { kept = KeptStickers.toggle(context, uri) }
                if (send != null) Action(tr("Send"), true) { send(); close() }
            }
            if (addPack != null) Row(Modifier.padding(top = 10.dp)) {
                Text(
                    tr("Add the whole pack"), color = skin.accent, fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.clip(RoundedCornerShape(16.dp)).clickable { addPack(); close() }.padding(horizontal = 12.dp, vertical = 8.dp),
                )
            }
        }
    }
}
