package app.omnichat

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Typeface
import java.io.File

/**
 * The picture of a story added to the user's own story (Instagram's "Add to your story" on a
 * story that mentions them): the story as a card over a blurred, darkened copy of itself, and
 * its author's name in a label under it, where the mention goes.
 */
object StoryReshare {
    private const val W = 1080
    private const val H = 1920

    /** Writes the picture (JPEG) and returns it with the label's place: x, y (centre), width, height, in fractions. */
    fun compose(context: Context, source: String, author: String): Pair<File, DoubleArray> {
        val src = BitmapFactory.decodeFile(source) ?: throw IllegalStateException(tr("This story is no longer available."))
        val out = Bitmap.createBitmap(W, H, Bitmap.Config.ARGB_8888)
        val c = Canvas(out)
        val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)

        // The background: the story itself, made tiny then stretched back (a blur), darkened.
        val tiny = Bitmap.createScaledBitmap(src, 27, 48, true)
        val blurred = Bitmap.createScaledBitmap(tiny, W, H, true)
        c.drawBitmap(blurred, 0f, 0f, paint)
        c.drawColor(Color.argb(110, 0, 0, 0))

        // The story as a card, rounded, in the upper part.
        val maxW = W * 0.78f
        val maxH = H * 0.66f
        val scale = minOf(maxW / src.width, maxH / src.height)
        val cw = src.width * scale
        val ch = src.height * scale
        val left = (W - cw) / 2f
        val top = H * 0.40f - ch / 2f
        val card = RectF(left, top, left + cw, top + ch)
        val radius = 36f
        c.save()
        c.clipPath(Path().apply { addRoundRect(card, radius, radius, Path.Direction.CW) })
        c.drawBitmap(src, Rect(0, 0, src.width, src.height), card, paint)
        c.restore()

        // The author's name in a white label under the card: the mention.
        val text = "@$author"
        val tp = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.BLACK; textSize = 46f; typeface = Typeface.DEFAULT_BOLD }
        val tw = tp.measureText(text).coerceAtMost(W * 0.8f)
        val padX = 34f
        val lh = 92f
        val lw = tw + padX * 2
        val ly = card.bottom + 60f
        val label = RectF((W - lw) / 2f, ly, (W + lw) / 2f, ly + lh)
        c.drawRoundRect(label, lh / 2, lh / 2, Paint(Paint.ANTI_ALIAS_FLAG).apply { color = Color.WHITE })
        val fm = tp.fontMetrics
        c.drawText(text, label.left + padX, label.centerY() - (fm.ascent + fm.descent) / 2, tp)

        val file = File(context.cacheDir, "story-reshare-${System.currentTimeMillis()}.jpg")
        file.outputStream().use { out.compress(Bitmap.CompressFormat.JPEG, 90, it) }
        listOf(src, tiny, blurred, out).forEach { if (!it.isRecycled) it.recycle() }
        val place = doubleArrayOf(
            label.centerX().toDouble() / W, label.centerY().toDouble() / H,
            label.width().toDouble() / W, label.height().toDouble() / H,
        )
        return file to place
    }
}
