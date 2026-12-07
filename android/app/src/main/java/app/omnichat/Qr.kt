package app.omnichat

import android.graphics.Bitmap
import android.graphics.Color
import java.io.ByteArrayOutputStream

/** QR codes, drawn from the engine's module matrix. */
object Qr {
    /** A PNG of the code, about [size] pixels wide, with a white margin. */
    fun png(data: String, size: Int): ByteArray {
        val m = app.omnichat.rs.qrMatrix(data) ?: error("QR code too long")
        val n = m.size.toInt()
        val quiet = 4
        val scale = maxOf(1, size / (n + quiet * 2))
        val side = (n + quiet * 2) * scale
        val pixels = IntArray(side * side) { Color.WHITE }
        for (y in 0 until n) for (x in 0 until n) {
            if (!m.dark[y * n + x]) continue
            for (dy in 0 until scale) {
                val row = ((y + quiet) * scale + dy) * side
                for (dx in 0 until scale) pixels[row + (x + quiet) * scale + dx] = Color.BLACK
            }
        }
        val bmp = Bitmap.createBitmap(pixels, side, side, Bitmap.Config.ARGB_8888)
        return ByteArrayOutputStream().use { bmp.compress(Bitmap.CompressFormat.PNG, 100, it); it.toByteArray() }
    }
}
