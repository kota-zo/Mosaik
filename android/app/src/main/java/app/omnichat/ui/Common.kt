package app.omnichat.ui

import androidx.compose.material.icons.filled.Download
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.Row
import androidx.compose.material.icons.filled.Person
import app.omnichat.tr
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.omnichat.Networks
import app.omnichat.Repo
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.text.DateFormat
import java.util.Calendar
import java.util.Date

private val bitmapCache = object : LruCache<String, Bitmap>(48 * 1024 * 1024) {
    override fun sizeOf(key: String, value: Bitmap) = value.byteCount
}

/** Decodes a local media file, downscaled to roughly maxPx on its longest side. */
suspend fun loadBitmap(path: String, maxPx: Int): ImageBitmap? = withContext(Dispatchers.IO) {
    val key = "$path@$maxPx"
    bitmapCache.get(key)?.let { return@withContext it.asImageBitmap() }
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(path, bounds)
    if (bounds.outWidth <= 0) return@withContext null
    var sample = 1
    while (maxOf(bounds.outWidth, bounds.outHeight) / (sample * 2) >= maxPx) sample *= 2
    val bmp = BitmapFactory.decodeFile(path, BitmapFactory.Options().apply { inSampleSize = sample }) ?: return@withContext null
    bitmapCache.put(key, bmp)
    bmp.asImageBitmap()
}

/**
 * The size of the pictures already seen, kept between launches: a photo's place in a chat is
 * reserved before its file is read, so nothing above it moves when it shows.
 */
internal object PictureSizes {
    private val known = LruCache<String, Long>(4000)
    private var prefs: android.content.SharedPreferences? = null

    fun start(context: android.content.Context) {
        val p = context.getSharedPreferences("picture_sizes", android.content.Context.MODE_PRIVATE)
        prefs = p
        if (p.all.size > 4000) p.edit().clear().apply()
        else p.all.forEach { (k, v) -> if (v is Long) known.put(k, v) }
    }

    fun of(uri: String): Pair<Int, Int>? = known.get(uri)?.let { (it shr 32).toInt() to (it and 0xffffffff).toInt() }

    fun put(uri: String, w: Int, h: Int) {
        // Network addresses are long and change; only the app's own ("mxc://…") are kept.
        if (w <= 0 || h <= 0 || !uri.startsWith("mxc://")) return
        val packed = (w.toLong() shl 32) or h.toLong()
        if (known.get(uri) == packed) return
        known.put(uri, packed)
        prefs?.edit()?.putLong(uri, packed)?.apply()
    }
}

/** Decoded pictures by address and size: a picture already seen shows at once when it scrolls back. */
/** Counted in bytes: full-screen story photos are ~8 MB each. */
private val shownCache = object : LruCache<String, ImageBitmap>(64 * 1024 * 1024) {
    override fun sizeOf(key: String, value: ImageBitmap) = value.width * value.height * 4
}

/**
 * What names a picture in memory. Instagram's links carry a signature that changes at each read:
 * the same picture under a new link must not be loaded (and shown) again. The size it is asked
 * in ("stp") stays part of the name.
 */
internal fun pictureKey(uri: String, maxPx: Int): String {
    val q = uri.indexOf('?')
    if (q < 0 || !uri.startsWith("https://") || !(uri.contains("cdninstagram.com") || uri.contains("fbcdn.net"))) return "$uri@$maxPx"
    val size = uri.substring(q + 1).split('&').firstOrNull { it.startsWith("stp=") }.orEmpty()
    return uri.substring(0, q) + "?" + size + "@" + maxPx
}

/** Drops decoded pictures when Android is short of memory. */
fun trimPictures(all: Boolean) {
    if (all) { bitmapCache.evictAll(); shownCache.evictAll() }
    else { bitmapCache.trimToSize(bitmapCache.maxSize() / 3); shownCache.trimToSize(shownCache.maxSize() / 2) }
}

/** Downloads and decodes a picture ahead, so a `MediaImage` of it shows at once. */
suspend fun preloadImage(repo: Repo, uri: String, maxPx: Int, ahead: Boolean = false) {
    val key = pictureKey(uri, maxPx)
    if (uri.isEmpty() || shownCache.get(key) != null) return
    repo.mediaPath(uri, ahead)?.let { loadBitmap(it, maxPx) }?.let { shownCache.put(key, it); PictureSizes.put(uri, it.width, it.height) }
}

/**
 * A picture that replaces the one before it in place (a story after another): the previous
 * one stays on screen until the new one is decoded, so nothing goes black or fades in between.
 * An empty [uri] shows nothing.
 */
@Composable
fun SwapImage(repo: Repo, uri: String, maxPx: Int, modifier: Modifier, scale: ContentScale = ContentScale.Fit): Boolean {
    val key = pictureKey(uri, maxPx)
    var last by remember { mutableStateOf<ImageBitmap?>(null) }
    var now by remember(uri) { mutableStateOf(if (uri.isEmpty()) null else shownCache.get(key)) }
    LaunchedEffect(uri) {
        if (now == null && uri.isNotEmpty()) now = repo.mediaPath(uri)?.let { loadBitmap(it, maxPx) }?.also { shownCache.put(key, it) }
    }
    androidx.compose.runtime.SideEffect { if (now != null) last = now }
    val bmp = if (uri.isEmpty()) null else now ?: last
    bmp?.let { Image(it, contentDescription = null, modifier = modifier, contentScale = scale) }
    return bmp != null
}

/** `fadeIn`: a picture that wasn't ready appears with a short fade instead of popping in. */
@Composable
fun MediaImage(repo: Repo, uri: String, maxPx: Int, modifier: Modifier, scale: ContentScale = ContentScale.Crop, fadeIn: Boolean = false): Boolean {
    val key = pictureKey(uri, maxPx)
    var bmp by remember(key) { mutableStateOf(shownCache.get(key)) }
    val alpha = remember(key) { androidx.compose.animation.core.Animatable(if (bmp != null || !fadeIn) 1f else 0f) }
    // Always in the composition (not only while loading): an effect that left as soon as the
    // picture was set cancelled its own fade-in, leaving pictures invisible or half shown.
    LaunchedEffect(key) {
        if (bmp == null) {
            val t0 = android.os.SystemClock.elapsedRealtime()
            val path = repo.mediaPath(uri)
            val t1 = android.os.SystemClock.elapsedRealtime()
            val loaded = path?.let { loadBitmap(it, maxPx) }?.also { shownCache.put(key, it); PictureSizes.put(uri, it.width, it.height) }
            val t2 = android.os.SystemClock.elapsedRealtime()
            // Timing, to find where pictures are slow: getting the file, then decoding it.
            if (uri.startsWith("https://")) android.util.Log.i("omni-img", "file ${t1 - t0} ms, decode ${t2 - t1} ms, max $maxPx px, ok ${loaded != null}")
            bmp = loaded
        }
        if (bmp != null && alpha.value < 1f) alpha.animateTo(1f, androidx.compose.animation.core.tween(180))
    }
    bmp?.let { Image(it, contentDescription = null, modifier = modifier.graphicsLayer { this.alpha = alpha.value }, contentScale = scale) }
    return bmp != null
}

/** A message's photo: its place is reserved (from its message or from the last time) while it loads. */
@Composable
fun MessagePicture(repo: Repo, msg: app.omnichat.Message, maxWidth: Dp, shape: androidx.compose.ui.graphics.Shape) {
    val density = androidx.compose.ui.platform.LocalDensity.current
    val info = msg.content.optJSONObject("info")
    val size = remember(msg.mediaUrl) {
        val w = info?.optInt("w") ?: 0
        val h = info?.optInt("h") ?: 0
        PictureSizes.of(msg.mediaUrl) ?: if (w > 0 && h > 0) w to h else null
    }
    val place = if (size == null) Modifier.widthIn(max = maxWidth).heightIn(max = 340.dp) else with(density) {
        val k = minOf(1f, maxWidth.toPx() / size.first, 340.dp.toPx() / size.second)
        Modifier.size((size.first * k).toDp(), (size.second * k).toDp())
    }
    // A picture that couldn't be fetched (a WhatsApp photo gone from its servers is asked from
    // the phone meanwhile): a tap on its place tries again.
    var attempt by remember(msg.mediaUrl) { mutableStateOf(0) }
    // Photos not downloaded by themselves (Media auto-download, for the connection of the
    // moment): a tap on the place downloads one. One already on the phone, seen before (its size
    // kept, or still in memory), or the user's own, shows.
    val ctx = androidx.compose.ui.platform.LocalContext.current
    val bytes = info?.optLong("size") ?: 0L
    var tapped by remember(msg.mediaUrl) { mutableStateOf(false) }
    var onPhone by remember(msg.mediaUrl) {
        mutableStateOf<Boolean?>(if (PictureSizes.of(msg.mediaUrl) != null || shownCache.get(pictureKey(msg.mediaUrl, 1080)) != null) true else null)
    }
    val ver = app.omnichat.AutoDownload.version.intValue
    val auto = remember(ver, msg.mediaUrl) { app.omnichat.AutoDownload.now(ctx, app.omnichat.AutoDownload.Kind.PHOTO, bytes) }
    val allowed = msg.mine || tapped || auto || onPhone == true
    if (!allowed) {
        LaunchedEffect(msg.mediaUrl) { if (onPhone == null) onPhone = repo.mediaCached(msg.mediaUrl) != null }
        MediaPlaceholder(
            repo, info?.optString("thumbnail_url").orEmpty(), bytes, checking = onPhone == null,
            modifier = (if (size == null) Modifier.size(220.dp, 165.dp) else place).clip(shape),
        ) { tapped = true }
        return
    }
    Box(if (size == null) Modifier else place) {
        androidx.compose.runtime.key(attempt) {
            val shown = MediaImage(repo, msg.mediaUrl, 1080, place.clip(shape), ContentScale.Fit)
            if (!shown) Box((if (size == null) Modifier.size(220.dp, 165.dp) else place).clip(shape).background(LocalSkin.current.surfaceHigh).clickable { attempt++ })
        }
    }
}

/**
 * The place of media not downloaded by itself (Media auto-download): its thumbnail blurred when
 * the network sent one, and a pill with its size (or "Download"); a tap downloads it. While
 * [checking] whether it is on the phone already, the place only.
 */
@Composable
fun MediaPlaceholder(repo: Repo, thumb: String, bytes: Long, checking: Boolean, modifier: Modifier, onTap: () -> Unit) {
    val ctx = androidx.compose.ui.platform.LocalContext.current
    Box(modifier.background(LocalSkin.current.surfaceHigh).clickable(enabled = !checking, onClick = onTap), contentAlignment = Alignment.Center) {
        if (thumb.isNotEmpty()) MediaImage(repo, thumb, 240, Modifier.matchParentSize().blur(14.dp), ContentScale.Crop)
        if (!checking) DownloadPill(if (bytes > 0) android.text.format.Formatter.formatShortFileSize(ctx, bytes) else app.omnichat.tr("Download"))
    }
}

/** A download arrow and a label (the size) on a dark pill: media waiting for a tap. */
@Composable
fun DownloadPill(label: String, busy: Boolean = false) {
    Row(
        Modifier.clip(androidx.compose.foundation.shape.RoundedCornerShape(50)).background(androidx.compose.ui.graphics.Color.Black.copy(alpha = 0.45f)).padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (busy) androidx.compose.material3.CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = androidx.compose.ui.graphics.Color.White)
        else androidx.compose.material3.Icon(androidx.compose.material.icons.Icons.Default.Download, contentDescription = null, tint = androidx.compose.ui.graphics.Color.White, modifier = Modifier.size(18.dp))
        Text(label, color = androidx.compose.ui.graphics.Color.White, style = MaterialTheme.typography.labelMedium, modifier = Modifier.padding(start = 6.dp))
    }
}

internal fun avatarColor(name: String) = avatarPalette[(name.hashCode() and 0x7fffffff) % avatarPalette.size]

private val avatarPalette = listOf(
    androidx.compose.ui.graphics.Color(0xFF6C5CE7), androidx.compose.ui.graphics.Color(0xFF00A884),
    androidx.compose.ui.graphics.Color(0xFFE17055), androidx.compose.ui.graphics.Color(0xFF0984E3),
    androidx.compose.ui.graphics.Color(0xFFD63031), androidx.compose.ui.graphics.Color(0xFFE84393),
    androidx.compose.ui.graphics.Color(0xFF00B894), androidx.compose.ui.graphics.Color(0xFFFDA43A),
    androidx.compose.ui.graphics.Color(0xFF6D8299), androidx.compose.ui.graphics.Color(0xFF8E44AD),
)

/** The first letter of a name; fancy letters (𝖌, 𝓂) as plain ones, an emoji whole. */
private fun initialOf(name: String): String {
    val plain = java.text.Normalizer.normalize(name.trim(), java.text.Normalizer.Form.NFKC)
    if (plain.isEmpty()) return "?"
    var i = 0
    while (i < plain.length) {
        val c = plain.codePointAt(i)
        if (Character.isLetterOrDigit(c)) return String(Character.toChars(c)).uppercase()
        i += Character.charCount(c)
    }
    return String(Character.toChars(plain.codePointAt(0)))
}

@Composable
fun Avatar(repo: Repo, name: String, avatar: String, network: String, size: Dp = 48.dp, shape: androidx.compose.ui.graphics.Shape = CircleShape) {
    Box(Modifier.size(size)) {
        // Without a photo: the initial on a colour picked from the name, so people are told apart.
        val tint = avatarPalette[(name.hashCode() and 0x7fffffff) % avatarPalette.size]
        Box(
            Modifier.size(size).clip(shape).background(tint),
            contentAlignment = Alignment.Center,
        ) {
            val shown = avatar.isNotEmpty() && MediaImage(repo, avatar, 160, Modifier.size(size))
            // A bare phone number (an SMS from someone not in the contacts): a silhouette, not its first digit.
            if (!shown && name.count { it.isDigit() } >= 3 && name.all { it.isDigit() || it in "+ ()-." }) {
                androidx.compose.material3.Icon(
                    androidx.compose.material.icons.Icons.Default.Person, contentDescription = null,
                    tint = androidx.compose.ui.graphics.Color.White, modifier = Modifier.size(size * 0.6f),
                )
            } else if (!shown) {
                Text(
                    initialOf(name),
                    color = androidx.compose.ui.graphics.Color.White,
                    fontWeight = FontWeight.Bold,
                    // Inside the circle whatever the phone's font size.
                    fontSize = (size * 0.4f).fixedSp(),
                )
            }
        }
        if (network.isNotEmpty()) {
            // The network: a small rounded square with its glyph, so it is never mistaken
            // for the round green "online" dot.
            val badge = size * 0.36f
            Box(
                Modifier.size(badge).align(Alignment.BottomEnd).clip(RoundedCornerShape(badge * 0.3f))
                    .border(1.5.dp, MaterialTheme.colorScheme.background, RoundedCornerShape(badge * 0.3f))
                    .background(networkBrush(network)),
                contentAlignment = Alignment.Center,
            ) {
                val logo = networkLogo(network)
                val glyphTint = if (network == "snapchat") androidx.compose.ui.graphics.Color(0xFF111111) else androidx.compose.ui.graphics.Color.White
                if (network == "snapchat") SnapGhost(Modifier.size(badge * 0.94f))
                else if (network == "tiktok") TikTokGlyph(badge * 0.62f)
                else if (logo != null) androidx.compose.material3.Icon(logo, contentDescription = Networks.name(network), tint = glyphTint, modifier = Modifier.size(badge * 0.62f))
                else Text(
                    Networks.name(network).take(1), color = glyphTint,
                    fontWeight = FontWeight.Bold, fontSize = (badge.value * 0.55f).sp,
                )
            }
        }
    }
}

/** The hour only, as in a message bubble (the day is in the separator above). */
fun clockTime(ts: Long): String = if (ts <= 0) "" else DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(ts))

fun formatTime(ts: Long): String {
    if (ts <= 0) return ""
    val now = Calendar.getInstance()
    val then = Calendar.getInstance().apply { timeInMillis = ts }
    return if (now.get(Calendar.YEAR) == then.get(Calendar.YEAR) && now.get(Calendar.DAY_OF_YEAR) == then.get(Calendar.DAY_OF_YEAR)) {
        DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(ts))
    } else {
        DateFormat.getDateInstance(DateFormat.SHORT).format(Date(ts))
    }
}


/**
 * A network's icon: its glyph on its colour, in a rounded square ("" is Omnichat itself,
 * a gradient diamond).
 */
@Composable
fun NetworkIcon(network: String, size: Dp = 40.dp) {
    if (network.isEmpty()) {
        Box(Modifier.size(size).clip(RoundedCornerShape(size * 0.28f)).background(androidx.compose.ui.graphics.Color(0xFF271663)), contentAlignment = Alignment.Center) {
            Image(androidx.compose.ui.res.painterResource(app.omnichat.R.drawable.ic_launcher_fg), "Mosaik",
                Modifier.requiredSize(size * 1.42f))
        }
        return
    }
    val brush = networkBrush(network)
    Box(Modifier.size(size).clip(RoundedCornerShape(size * 0.28f)).background(brush), contentAlignment = Alignment.Center) {
        val logo = networkLogo(network)
        val glyphTint = if (network == "snapchat") androidx.compose.ui.graphics.Color(0xFF111111) else androidx.compose.ui.graphics.Color.White
        if (network == "snapchat") SnapGhost(Modifier.size(size))
        else if (network == "tiktok") TikTokGlyph(size * 0.58f)
        else if (logo != null) androidx.compose.material3.Icon(logo, contentDescription = Networks.name(network), tint = glyphTint, modifier = Modifier.size(size * 0.58f))
        else Text(
            Networks.name(network).take(1),
            color = glyphTint, fontWeight = FontWeight.Bold, fontSize = (size.value * 0.42f).sp,
        )
    }
}

/** TikTok's note as its app draws it: white, with a cyan and a red edge, on black. */
@Composable
fun TikTokGlyph(size: Dp) {
    val logo = networkLogo("tiktok") ?: return
    val shift = size * 0.045f
    Box(Modifier.size(size)) {
        androidx.compose.material3.Icon(logo, null, tint = androidx.compose.ui.graphics.Color(0xFF25F4EE), modifier = Modifier.matchParentSize().offset(-shift, -shift))
        androidx.compose.material3.Icon(logo, null, tint = androidx.compose.ui.graphics.Color(0xFFFE2C55), modifier = Modifier.matchParentSize().offset(shift, shift))
        androidx.compose.material3.Icon(logo, Networks.name("tiktok"), tint = androidx.compose.ui.graphics.Color.White, modifier = Modifier.matchParentSize())
    }
}

/** The network's colour; Instagram's is its gradient, TikTok's icon sits on black. */
fun networkBrush(network: String): androidx.compose.ui.graphics.Brush = if (network == "tiktok") {
    androidx.compose.ui.graphics.SolidColor(androidx.compose.ui.graphics.Color(0xFF010101))
} else if (network == "instagram") {
    androidx.compose.ui.graphics.Brush.linearGradient(
        listOf(androidx.compose.ui.graphics.Color(0xFFFEDA75), androidx.compose.ui.graphics.Color(0xFFFA7E1E), androidx.compose.ui.graphics.Color(0xFFD62976), androidx.compose.ui.graphics.Color(0xFF962FBF), androidx.compose.ui.graphics.Color(0xFF4F5BD5)),
        start = androidx.compose.ui.geometry.Offset(0f, Float.POSITIVE_INFINITY), end = androidx.compose.ui.geometry.Offset(Float.POSITIVE_INFINITY, 0f),
    )
} else androidx.compose.ui.graphics.SolidColor(Networks.color(network))

/** "Today", "Yesterday", the weekday this week, or the date: the label between days in a chat. */
fun dayLabel(ts: Long): String {
    val then = java.util.Calendar.getInstance().apply { timeInMillis = ts }
    val now = java.util.Calendar.getInstance()
    val days = ((startOfDay(now) - startOfDay(then)) / 86_400_000L).toInt()
    return when {
        days == 0 -> tr("Today")
        days == 1 -> tr("Yesterday")
        days in 2..6 -> java.text.SimpleDateFormat("EEEE", java.util.Locale.getDefault()).format(java.util.Date(ts)).replaceFirstChar { it.uppercase() }
        then.get(java.util.Calendar.YEAR) == now.get(java.util.Calendar.YEAR) ->
            java.text.SimpleDateFormat("d MMMM", java.util.Locale.getDefault()).format(java.util.Date(ts))
        else -> java.text.DateFormat.getDateInstance(java.text.DateFormat.LONG).format(java.util.Date(ts))
    }
}

fun sameDay(a: Long, b: Long): Boolean {
    val ca = java.util.Calendar.getInstance().apply { timeInMillis = a }
    val cb = java.util.Calendar.getInstance().apply { timeInMillis = b }
    return startOfDay(ca) == startOfDay(cb)
}

private fun startOfDay(c: java.util.Calendar): Long = (c.clone() as java.util.Calendar).apply {
    set(java.util.Calendar.HOUR_OF_DAY, 0); set(java.util.Calendar.MINUTE, 0); set(java.util.Calendar.SECOND, 0); set(java.util.Calendar.MILLISECOND, 0)
}.timeInMillis

/** A text size that ignores the phone's font scale: for text inside a fixed-size shape (a
 *  badge, an icon's initials), which a larger system font would push out of it. */
@Composable
fun Dp.fixedSp(): androidx.compose.ui.unit.TextUnit = with(androidx.compose.ui.platform.LocalDensity.current) { this@fixedSp.toSp() }
