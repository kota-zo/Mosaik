package app.omnichat

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Typeface
import android.net.Uri
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/** An account a story can be posted with (engine `story_targets`). */
data class StoryTarget(
    val network: String, val networkName: String, val loginId: String, val name: String, val default: Boolean,
    val supported: Boolean, val photo: Boolean, val video: Boolean, val text: Boolean,
    val music: Boolean, val mentions: Boolean, val closeFriends: Boolean, val reason: String,
) {
    val key get() = "$network/$loginId"
    companion object {
        fun parse(o: JSONObject) = StoryTarget(
            o.optString("network"), o.optString("network_name"), o.optString("login_id"), o.optString("name"), o.optBoolean("default"),
            o.optBoolean("supported"), o.optBoolean("photo"), o.optBoolean("video"), o.optBoolean("text"),
            o.optBoolean("music"), o.optBoolean("mentions"), o.optBoolean("close_friends"), o.optString("reason"),
        )
    }
}

/** A song of Instagram's catalogue (engine `instagram_music_search`). */
data class StoryTrack(
    val id: String, val clusterId: String, val title: String, val artist: String, val durationMs: Long,
    val cover: String, val preview: String, val highlights: List<Long>, val explicit: Boolean, val uses: String, val session: String,
) {
    /** What `post_story` takes of it, the clip starting at [startMs]. */
    fun json(startMs: Long) = JSONObject()
        .put("id", id).put("cluster_id", clusterId).put("title", title).put("artist", artist)
        .put("start_ms", startMs).put("clip_ms", 15_000).put("session", session)
    companion object {
        fun parse(o: JSONObject) = StoryTrack(
            o.optString("id"), o.optString("cluster_id"), o.optString("title"), o.optString("artist"), o.optLong("duration_ms"),
            o.optString("cover"), o.optString("preview"),
            o.optJSONArray("highlights")?.let { a -> (0 until a.length()).map { a.optLong(it) } }.orEmpty(),
            o.optBoolean("explicit"), o.optString("uses"), o.optString("session"),
        )
    }
}

/** Someone to mention on an Instagram story (engine `instagram_mention_search`). */
data class StoryPerson(val userId: String, val username: String, val name: String, val pic: String) {
    companion object {
        fun parse(o: JSONObject) = StoryPerson(o.optString("user_id"), o.optString("username"), o.optString("name"), o.optString("pic"))
    }
}

/** How a story's picture is made from what was chosen. */
data class StoryLook(
    val fill: Boolean = true,
    val text: String = "",
    val textColor: Int = android.graphics.Color.WHITE,
    val background: Int = 0xFF2E6EA0.toInt(),
)

/**
 * Draws a story's picture, 1080×1920: the photo (filling the frame, cropped, or whole on the
 * background colour), the text in the middle, and the names of the people mentioned near the
 * bottom (Instagram makes them tappable where the picture shows them). Returns the JPEG and,
 * for each person, where their name is (fractions of the picture), as `post_story` takes them.
 */
object StoryRender {
    const val W = 1080
    const val H = 1920

    fun render(context: Context, photo: Uri?, look: StoryLook, mentions: List<StoryPerson>): Pair<File, JSONArray> {
        val out = Bitmap.createBitmap(W, H, Bitmap.Config.ARGB_8888)
        val c = Canvas(out)
        c.drawColor(look.background)
        photo?.let { decode(context, it) }?.let { src ->
            val scale = if (look.fill) maxOf(W.toFloat() / src.width, H.toFloat() / src.height) else minOf(W.toFloat() / src.width, H.toFloat() / src.height)
            val w = src.width * scale
            val h = src.height * scale
            c.drawBitmap(src, null, RectF((W - w) / 2, (H - h) / 2, (W + w) / 2, (H + h) / 2), Paint(Paint.FILTER_BITMAP_FLAG))
            src.recycle()
        }
        if (look.text.isNotBlank()) drawText(c, look.text.trim(), look.textColor)
        val places = JSONArray()
        val tag = Paint(Paint.ANTI_ALIAS_FLAG).apply { textSize = 52f; typeface = Typeface.DEFAULT_BOLD }
        val box = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = 0xE6FFFFFF.toInt() }
        var y = H - 260f - (mentions.size - 1) * 110f
        for (p in mentions) {
            val label = "@" + p.username
            val tw = tag.measureText(label)
            val r = RectF(W / 2f - tw / 2 - 30, y - 62, W / 2f + tw / 2 + 30, y + 28)
            c.drawRoundRect(r, 20f, 20f, box)
            tag.color = 0xFF8A3AB9.toInt()
            c.drawText(label, W / 2f - tw / 2, y, tag)
            places.put(JSONObject().put("user_id", p.userId).put("x", r.centerX() / W.toDouble()).put("y", r.centerY() / H.toDouble())
                .put("width", r.width() / W.toDouble()).put("height", r.height() / H.toDouble()))
            y += 110f
        }
        val f = File(context.cacheDir, "story-${System.nanoTime()}.jpg")
        f.outputStream().use { out.compress(Bitmap.CompressFormat.JPEG, 92, it) }
        out.recycle()
        return f to places
    }

    /** The photo, turned upright, at most a little over the story's size. */
    private fun decode(context: Context, uri: Uri): Bitmap? = runCatching {
        val src = android.graphics.ImageDecoder.createSource(context.contentResolver, uri)
        android.graphics.ImageDecoder.decodeBitmap(src) { d, info, _ ->
            d.allocator = android.graphics.ImageDecoder.ALLOCATOR_SOFTWARE
            val s = info.size
            val k = maxOf(1, minOf(s.width / W, s.height / H))
            if (k > 1) d.setTargetSize(s.width / k, s.height / k)
        }
    }.getOrNull()

    /** Text in the middle, wrapped, bold, with a soft shadow so it reads on any photo. */
    private fun drawText(c: Canvas, text: String, color: Int) {
        val p = android.text.TextPaint(Paint.ANTI_ALIAS_FLAG).apply {
            this.color = color; textSize = if (text.length > 80) 64f else 88f; typeface = Typeface.DEFAULT_BOLD
            setShadowLayer(8f, 0f, 2f, 0x66000000)
        }
        val layout = android.text.StaticLayout.Builder.obtain(text, 0, text.length, p, W - 160)
            .setAlignment(android.text.Layout.Alignment.ALIGN_CENTER).build()
        c.save()
        c.translate(80f, (H - layout.height) / 2f)
        layout.draw(c)
        c.restore()
    }

    /** A video's size (turned as it plays), length and first picture (JPEG), for `post_story`. */
    fun videoInfo(context: Context, path: String): JSONObject {
        val r = android.media.MediaMetadataRetriever()
        try {
            r.setDataSource(path)
            val rot = r.extractMetadata(android.media.MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)?.toIntOrNull() ?: 0
            var w = r.extractMetadata(android.media.MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)?.toIntOrNull() ?: 0
            var h = r.extractMetadata(android.media.MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)?.toIntOrNull() ?: 0
            if (rot == 90 || rot == 270) { val t = w; w = h; h = t }
            val ms = r.extractMetadata(android.media.MediaMetadataRetriever.METADATA_KEY_DURATION)?.toLongOrNull() ?: 0
            val frame = r.getFrameAtTime(0) ?: throw IllegalStateException(tr("This video can't be read."))
            val cover = File(context.cacheDir, "story-cover-${System.nanoTime()}.jpg")
            cover.outputStream().use { frame.compress(Bitmap.CompressFormat.JPEG, 90, it) }
            return JSONObject().put("w", w).put("h", h).put("duration_ms", ms).put("cover", cover.absolutePath)
        } finally { r.release() }
    }

    /** A small picture of the photo for the editor's preview. */
    fun thumb(context: Context, uri: Uri): Bitmap? = runCatching {
        context.contentResolver.loadThumbnail(uri, android.util.Size(720, 1280), null)
    }.getOrNull()
}
