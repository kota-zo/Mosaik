package app.omnichat.ui

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.ImageDecoder
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Path
import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.sin

/** How the picture is cut for a sticker. */
enum class StickerShape { SQUARE, ROUND, WHOLE }

/**
 * The sticker maker's drawing: the part of a picture inside a square frame (moved and zoomed
 * by the user, or the whole picture), cut to its shape, with a white outline around what is
 * not transparent, on a transparent 512 px square.
 */
object StickerDraw {
    const val SIZE = 512
    private const val STROKE = 12f

    /**
     * `frame`: the square frame's side on screen, `scale` and `dx`/`dy`: the user's zoom and
     * move of the picture (1 and 0 fill the frame with the picture's middle).
     */
    fun render(picture: Bitmap, shape: StickerShape, outline: Boolean, frame: Float, scale: Float, dx: Float, dy: Float): Bitmap {
        val pad = if (outline) STROKE + 4f else 0f
        val inner = SIZE - 2 * pad
        val cut = Bitmap.createBitmap(SIZE, SIZE, Bitmap.Config.ARGB_8888)
        val c = Canvas(cut)
        val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
        val m = Matrix()
        if (shape == StickerShape.WHOLE) {
            val k = min(inner / picture.width, inner / picture.height)
            m.postScale(k, k)
            m.postTranslate((SIZE - picture.width * k) / 2, (SIZE - picture.height * k) / 2)
        } else {
            // On screen, the picture's middle sits at the frame's middle moved by (dx, dy).
            val k = max(frame / picture.width, frame / picture.height) * scale
            m.postScale(k, k)
            m.postTranslate(frame / 2 + dx - picture.width * k / 2, frame / 2 + dy - picture.height * k / 2)
            m.postScale(inner / frame, inner / frame)
            m.postTranslate(pad, pad)
            val clip = Path()
            if (shape == StickerShape.ROUND) clip.addCircle(SIZE / 2f, SIZE / 2f, inner / 2, Path.Direction.CW)
            else clip.addRoundRect(pad, pad, pad + inner, pad + inner, inner * 0.08f, inner * 0.08f, Path.Direction.CW)
            c.clipPath(clip)
        }
        c.drawBitmap(picture, m, paint)
        if (!outline) return cut
        // The outline: the sticker's shape in white, drawn around it at the stroke's distance.
        val out = Bitmap.createBitmap(SIZE, SIZE, Bitmap.Config.ARGB_8888)
        val o = Canvas(out)
        val mask = cut.extractAlpha()
        val white = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = android.graphics.Color.WHITE } // an alpha-only bitmap is drawn in the paint's colour
        for (r in listOf(STROKE / 2, STROKE)) {
            for (i in 0 until 24) {
                val a = 2 * PI * i / 24
                o.drawBitmap(mask, (cos(a) * r).toFloat(), (sin(a) * r).toFloat(), white)
            }
        }
        o.drawBitmap(cut, 0f, 0f, paint)
        mask.recycle()
        cut.recycle()
        return out
    }

    /** A WebP of at most 100 KB (WhatsApp's limit for still stickers), lowering the quality. */
    fun save(bitmap: Bitmap, file: File): File {
        for (q in listOf(85, 70, 55, 40)) {
            file.outputStream().use { bitmap.compress(Bitmap.CompressFormat.WEBP_LOSSY, q, it) }
            if (file.length() <= 100_000) break
        }
        return file
    }
}

private fun load(context: android.content.Context, uri: Uri): Bitmap? = runCatching {
    ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.contentResolver, uri)) { d, info, _ ->
        d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
        val big = max(info.size.width, info.size.height)
        if (big > 2048) d.setTargetSampleSize(big / 2048 + 1)
    }
}.getOrNull()

/** Makes a sticker from a photo of the gallery and adds it to the user's own pack. */
@Composable
fun StickerMakerDialog(repo: Repo, close: () -> Unit, made: (String) -> Unit) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    var picture by remember { mutableStateOf<Bitmap?>(null) }
    var shape by remember { mutableStateOf(StickerShape.SQUARE) }
    var outline by remember { mutableStateOf(true) }
    var scale by remember { mutableFloatStateOf(1f) }
    var dx by remember { mutableFloatStateOf(0f) }
    var dy by remember { mutableFloatStateOf(0f) }
    var frame by remember { mutableFloatStateOf(1f) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val pick = rememberLauncherForActivityResult(ActivityResultContracts.PickVisualMedia()) { uri ->
        if (uri == null) { if (picture == null) close(); return@rememberLauncherForActivityResult }
        scope.launch {
            picture = withContext(Dispatchers.IO) { load(context, uri) }
            if (picture == null) error = tr("Can't read this picture.")
            scale = 1f; dx = 0f; dy = 0f
        }
    }
    LaunchedEffect(Unit) { pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }
    val p = picture ?: return
    Dialog(onDismissRequest = close) {
        Column(
            Modifier.clip(RoundedCornerShape(26.dp)).background(skin.surfaceHigh).padding(18.dp),
            horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(tr("New sticker"), color = skin.text, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.titleMedium)
            // The frame: what the sticker will hold, drawn as it will be made (the drawing is
            // kept, not recycled: the screen draws it after this frame's code has run).
            val shown = remember(p, shape, outline, frame, scale, dx, dy) { StickerDraw.render(p, shape, outline, frame, scale, dx, dy).asImageBitmap() }
            Canvas(
                Modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(12.dp)).background(Color(0xFF7A7A7A))
                    .onSizeChanged { frame = it.width.toFloat().coerceAtLeast(1f) }
                    .pointerInput(shape) {
                        if (shape != StickerShape.WHOLE) detectTransformGestures { _, pan, zoom, _ ->
                            scale = (scale * zoom).coerceIn(1f, 8f); dx += pan.x; dy += pan.y
                        }
                    },
            ) {
                drawImage(shown, dstSize = IntSize(size.width.toInt(), size.height.toInt()), filterQuality = FilterQuality.Medium)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf(StickerShape.SQUARE to tr("Square"), StickerShape.ROUND to tr("Round"), StickerShape.WHOLE to tr("Whole picture")).forEach { (s, label) ->
                    Box(
                        Modifier.clip(RoundedCornerShape(16.dp)).background(if (shape == s) skin.accent else skin.textDim.copy(alpha = 0.2f))
                            .clickable { shape = s }.padding(horizontal = 12.dp, vertical = 7.dp),
                    ) { Text(label, color = if (shape == s) skin.onAccent else skin.text, style = MaterialTheme.typography.labelLarge) }
                }
            }
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(tr("White outline"), color = skin.text, modifier = Modifier.weight(1f))
                Switch(outline, { outline = it })
            }
            if (shape != StickerShape.WHOLE) Text(tr("Move and pinch the picture to frame it."), color = skin.textDim, style = MaterialTheme.typography.labelSmall)
            error?.let { Text(it, color = Color(0xFFE5484D), style = MaterialTheme.typography.labelMedium) }
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Box(Modifier.clip(RoundedCornerShape(20.dp)).background(skin.textDim.copy(alpha = 0.2f)).clickable { pick.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)) }.padding(horizontal = 16.dp, vertical = 10.dp)) {
                    Text(tr("Other photo"), color = skin.text, fontWeight = FontWeight.SemiBold)
                }
                Box(
                    Modifier.clip(RoundedCornerShape(20.dp)).background(skin.accent).clickable(enabled = !busy) {
                        busy = true
                        scope.launch {
                            runCatching {
                                val uri = withContext(Dispatchers.IO) {
                                    val b = StickerDraw.render(p, shape, outline, frame, scale, dx, dy)
                                    val dir = File(context.cacheDir, "stickers").apply { mkdirs() }
                                    val f = StickerDraw.save(b, File(dir, "made-${System.nanoTime()}.webp"))
                                    b.recycle()
                                    repo.addMySticker(f.absolutePath).also { f.delete() }
                                }
                                made(uri)
                                close()
                            }.onFailure { error = it.shown; busy = false }
                        }
                    }.padding(horizontal = 16.dp, vertical = 10.dp),
                ) { Text(tr("Add to my stickers"), color = skin.onAccent, fontWeight = FontWeight.SemiBold) }
            }
        }
    }
}
