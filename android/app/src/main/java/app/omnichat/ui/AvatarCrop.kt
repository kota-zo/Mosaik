package app.omnichat.ui

import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.net.Uri
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import app.omnichat.tr
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File

/**
 * Choosing the part of a photo that becomes a profile picture, as the apps do: the photo
 * under a round window, moved with a finger and zoomed with two. "Done" gives a square
 * JPEG file of what the window shows.
 */
@Composable
fun AvatarCropDialog(uri: Uri, close: () -> Unit, done: (path: String) -> Unit) {
    val context = LocalContext.current
    var bitmap by remember { mutableStateOf<Bitmap?>(null) }
    var failed by remember { mutableStateOf(false) }
    LaunchedEffect(uri) {
        bitmap = withContext(Dispatchers.IO) {
            runCatching {
                // ImageDecoder applies the photo's rotation; large photos are read smaller.
                ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.contentResolver, uri)) { d, info, _ ->
                    val longest = maxOf(info.size.width, info.size.height)
                    if (longest > 2400) d.setTargetSampleSize((longest + 2399) / 2400)
                    d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                }
            }.getOrNull()
        }
        if (bitmap == null) failed = true
    }
    var zoom by remember { mutableFloatStateOf(1f) }
    var pan by remember { mutableStateOf(Offset.Zero) }
    var view by remember { mutableStateOf(IntSize.Zero) }

    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        Column(Modifier.fillMaxSize().background(Color.Black).systemBarsPadding()) {
            Row(Modifier.fillMaxWidth().padding(8.dp), horizontalArrangement = Arrangement.SpaceBetween, verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = close) { Text(tr("Cancel"), color = Color.White) }
                Text(tr("Move and zoom"), color = Color.White, style = MaterialTheme.typography.titleMedium)
                TextButton(enabled = bitmap != null && view != IntSize.Zero, onClick = {
                    val b = bitmap ?: return@TextButton
                    val path = cropToFile(context.cacheDir, b, view, zoom, pan) ?: return@TextButton
                    done(path)
                }) { Text(tr("Done"), color = Color.White) }
            }
            BoxWithConstraints(Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) {
                val b = bitmap
                when {
                    failed -> Text(tr("Can't open this photo."), color = Color.White)
                    b == null -> CircularProgressIndicator(color = Color.White)
                    else -> {
                        val image = remember(b) { b.asImageBitmap() }
                        Canvas(
                            Modifier.fillMaxSize()
                                .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
                                .pointerInput(b) {
                                    detectTransformGestures { _, move, scale, _ ->
                                        zoom = (zoom * scale).coerceIn(1f, 6f)
                                        pan = clampPan(pan + move, b, size, zoom)
                                    }
                                },
                        ) {
                            view = IntSize(size.width.toInt(), size.height.toInt())
                            val (s, topLeft) = placement(b, view, zoom, pan)
                            drawImage(
                                image, dstOffset = IntOffset(topLeft.x.toInt(), topLeft.y.toInt()),
                                dstSize = IntSize((b.width * s).toInt(), (b.height * s).toInt()),
                            )
                            // Dim everything outside the round window.
                            val d = window(view)
                            drawRect(Color.Black.copy(alpha = 0.6f))
                            drawCircle(Color.Black, d / 2, center, blendMode = BlendMode.DstOut)
                            drawImage(
                                image, dstOffset = IntOffset(topLeft.x.toInt(), topLeft.y.toInt()),
                                dstSize = IntSize((b.width * s).toInt(), (b.height * s).toInt()),
                                blendMode = BlendMode.DstOver,
                            )
                            drawCircle(Color.White.copy(alpha = 0.85f), d / 2, center, style = Stroke(1.5.dp.toPx()))
                        }
                    }
                }
            }
        }
    }
}

/** The round window's diameter. */
private fun window(view: IntSize) = minOf(view.width, view.height) * 0.86f

/** The photo's scale and top-left corner: it always covers the window. */
private fun placement(b: Bitmap, view: IntSize, zoom: Float, pan: Offset): Pair<Float, Offset> {
    val s = window(view) / minOf(b.width, b.height) * zoom
    val left = view.width / 2f - b.width * s / 2 + pan.x
    val top = view.height / 2f - b.height * s / 2 + pan.y
    return s to Offset(left, top)
}

private fun clampPan(pan: Offset, b: Bitmap, view: IntSize, zoom: Float): Offset {
    val s = window(view) / minOf(b.width, b.height) * zoom
    val maxX = ((b.width * s - window(view)) / 2).coerceAtLeast(0f)
    val maxY = ((b.height * s - window(view)) / 2).coerceAtLeast(0f)
    return Offset(pan.x.coerceIn(-maxX, maxX), pan.y.coerceIn(-maxY, maxY))
}

private fun cropToFile(dir: File, b: Bitmap, view: IntSize, zoom: Float, pan: Offset): String? = runCatching {
    val (s, topLeft) = placement(b, view, zoom, pan)
    val d = window(view)
    val x = ((view.width / 2f - d / 2 - topLeft.x) / s).toInt().coerceIn(0, b.width - 1)
    val y = ((view.height / 2f - d / 2 - topLeft.y) / s).toInt().coerceIn(0, b.height - 1)
    val side = (d / s).toInt().coerceAtMost(minOf(b.width - x, b.height - y)).coerceAtLeast(1)
    val square = Bitmap.createBitmap(b, x, y, side, side)
    val out = if (side > 1080) Bitmap.createScaledBitmap(square, 1080, 1080, true) else square
    val file = File(dir, "avatar-${System.currentTimeMillis()}.jpg")
    file.outputStream().use { out.compress(Bitmap.CompressFormat.JPEG, 92, it) }
    file.absolutePath
}.getOrNull()
