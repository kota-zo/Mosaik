package app.omnichat

import android.content.Context
import android.media.MediaCodec
import android.media.MediaExtractor
import android.media.MediaFormat
import android.media.MediaMetadataRetriever
import android.media.MediaMuxer
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.withContext
import org.json.JSONArray
import java.io.File
import java.nio.ByteBuffer

/**
 * Extra Privacy: what Mosaik can do on the phone against the tracking of the platforms and of the
 * links, photos and pages that go through them. Each part can be switched off; none of it works
 * without the plan.
 */
object Shield {
    enum class Part { LINKS, METADATA, PREVIEWS, LOGIN, SCREEN, PURGE }

    val version = MutableStateFlow(0)
    private var app: Context? = null

    fun start(context: Context) { app = context.applicationContext }

    val unlocked: Boolean get() = Premium.state.value.level >= Premium.PRIVACY

    private fun prefs(context: Context) = context.getSharedPreferences("shield", Context.MODE_PRIVATE)
    /** On with the plan, except what gets in the way (no screenshots) or deletes files. */
    fun wanted(context: Context, part: Part) = prefs(context).getBoolean("on_" + part.name, part != Part.SCREEN && part != Part.PURGE)
    fun want(context: Context, part: Part, on: Boolean) {
        prefs(context).edit().putBoolean("on_" + part.name, on).apply()
        version.value++
    }

    fun on(part: Part): Boolean = unlocked && app?.let { wanted(it, part) } == true

    /** How many times a part acted, for the report of its screen. */
    fun count(context: Context, part: Part) = prefs(context).getInt("n_" + part.name, 0)
    private fun acted(part: Part, n: Int = 1) {
        val p = prefs(app ?: return)
        p.edit().putInt("n_" + part.name, p.getInt("n_" + part.name, 0) + n).apply()
    }

    // ---- Links (cleaned by the engine, which checks the plan: shield.rs) ----

    private fun engine() = PaidStore.engine()

    /** A text to send, its links without their tracking parameters. */
    fun clean(text: String): String {
        if (!on(Part.LINKS) || !text.contains("http", ignoreCase = true)) return text
        val o = runCatching { org.json.JSONObject(engine()!!.shieldCleanText(text)) }.getOrNull() ?: return text
        val n = o.optInt("n")
        if (n > 0) acted(Part.LINKS, n)
        return o.optString("text", text)
    }

    /** A link to open. */
    fun cleanToOpen(url: String): String {
        if (!on(Part.LINKS)) return url
        val out = runCatching { engine()!!.shieldCleanLink(url) }.getOrDefault(url)
        if (out != url) acted(Part.LINKS)
        return out
    }

    // ---- Photos and videos ----

    /** A file ready to send: the same picture or film, without its place, device and date. */
    suspend fun cleanFile(context: Context, path: String): String {
        if (!on(Part.METADATA)) return path
        return withContext(Dispatchers.IO) {
            val f = File(path)
            val dir = File(context.cacheDir, "clean").apply { mkdirs() }
            dir.listFiles()?.filter { it.lastModified() < System.currentTimeMillis() - 2 * 86_400_000L }?.forEach { it.delete() }
            val out = File(dir, "${System.nanoTime()}").apply { mkdirs() }.let { File(it, f.name) }
            val done = runCatching {
                when (f.extension.lowercase()) {
                    "jpg", "jpeg" -> cleanJpeg(f, out)
                    "png", "webp" -> engine()?.shieldCleanFile(f.absolutePath, out.absolutePath) == true
                    "heic", "heif" -> return@withContext heicToJpeg(f, File(out.parentFile, f.nameWithoutExtension + ".jpg"))?.also { acted(Part.METADATA) } ?: path
                    "mp4", "m4v", "mov", "3gp" -> cleanVideo(f, out)
                    else -> false
                }
            }.getOrDefault(false)
            if (done && out.length() > 0) { acted(Part.METADATA); out.absolutePath } else path
        }
    }

    /** The same for a file sent later: kept out of the cache, which Android may empty. */
    suspend fun keptClean(context: Context, path: String): String {
        val clean = cleanFile(context, path)
        if (clean == path) return path
        return withContext(Dispatchers.IO) {
            val to = File(File(path).parentFile, "clean-" + File(clean).name)
            runCatching { File(clean).copyTo(to, overwrite = true).absolutePath }.getOrDefault(path)
        }
    }

    /** A JPEG without its EXIF, XMP, IPTC and comments (by the engine); the rotation, which shows, is put back. */
    private fun cleanJpeg(from: File, to: File): Boolean {
        val turn = runCatching { android.media.ExifInterface(from.absolutePath).getAttributeInt(android.media.ExifInterface.TAG_ORIENTATION, 1) }.getOrDefault(1)
        if (engine()?.shieldCleanFile(from.absolutePath, to.absolutePath) != true) return false
        if (turn > 1) runCatching {
            android.media.ExifInterface(to.absolutePath).apply { setAttribute(android.media.ExifInterface.TAG_ORIENTATION, turn.toString()); saveAttributes() }
        }
        return true
    }

    private fun heicToJpeg(from: File, to: File): String? = runCatching {
        val bmp = android.graphics.ImageDecoder.decodeBitmap(android.graphics.ImageDecoder.createSource(from)) { d, _, _ -> d.allocator = android.graphics.ImageDecoder.ALLOCATOR_SOFTWARE }
        to.outputStream().use { bmp.compress(android.graphics.Bitmap.CompressFormat.JPEG, 95, it) }
        to.absolutePath
    }.getOrNull()

    /** Copies a film's picture and sound as they are into a new file, which has no place, device or date. */
    private fun cleanVideo(from: File, to: File): Boolean {
        val ex = MediaExtractor()
        var mux: MediaMuxer? = null
        try {
            ex.setDataSource(from.absolutePath)
            mux = MediaMuxer(to.absolutePath, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
            val turn = MediaMetadataRetriever().run {
                try { setDataSource(from.absolutePath); extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)?.toIntOrNull() ?: 0 } finally { release() }
            }
            mux.setOrientationHint(turn)
            val tracks = mutableMapOf<Int, Int>()
            var biggest = 1 shl 20
            for (t in 0 until ex.trackCount) {
                val f = ex.getTrackFormat(t)
                val mime = f.getString(MediaFormat.KEY_MIME).orEmpty()
                if (!mime.startsWith("video/") && !mime.startsWith("audio/")) continue
                tracks[t] = mux.addTrack(f)
                if (f.containsKey(MediaFormat.KEY_MAX_INPUT_SIZE)) biggest = maxOf(biggest, f.getInteger(MediaFormat.KEY_MAX_INPUT_SIZE))
                ex.selectTrack(t)
            }
            if (tracks.isEmpty()) return false
            mux.start()
            val buf = ByteBuffer.allocate(biggest)
            val info = MediaCodec.BufferInfo()
            while (true) {
                info.size = ex.readSampleData(buf, 0)
                if (info.size < 0) break
                info.offset = 0
                info.presentationTimeUs = ex.sampleTime
                info.flags = if (ex.sampleFlags and MediaExtractor.SAMPLE_FLAG_SYNC != 0) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                tracks[ex.sampleTrackIndex]?.let { mux.writeSampleData(it, buf, info) }
                ex.advance()
            }
            mux.stop()
            return true
        } finally {
            runCatching { mux?.release() }
            ex.release()
        }
    }

    // ---- The platforms' sign-in pages ----

    /** Whether a request of a sign-in page only serves to follow the visitor. */
    fun isTracker(url: String): Boolean {
        if (!on(Part.LOGIN)) return false
        val hit = runCatching { engine()!!.shieldIsTracker(url) }.getOrDefault(false)
        if (hit) acted(Part.LOGIN)
        return hit
    }

    // ---- Pictures of links ----

    /** A link's picture on someone else's server: loading it tells that server the message was seen. */
    fun hidesPreview(image: String): Boolean {
        if (!image.startsWith("http") || !on(Part.PREVIEWS)) return false
        return runCatching { engine()!!.shieldHidesPreview(image) }.getOrDefault(false)
    }

    // ---- Locked chats ----

    private val opened = java.util.Collections.synchronizedSet(mutableSetOf<String>())
    /** The locked chats as the engine keeps them (null: not read yet). */
    @Volatile private var locks: Set<String>? = null

    /** Reads the locked chats from the engine (at start, after a merge). */
    fun reloadLocks(engine: app.omnichat.rs.Engine? = PaidStore.engine()) {
        val e = engine ?: return
        val read = runCatching { JSONArray(e.chatLocks()).let { a -> (0 until a.length()).map { a.getString(it) }.toSet() } }.getOrNull() ?: return
        locks = read
        mirror(read)
        version.value++
    }

    /**
     * A copy of the engine's list (IDs only), read while the engine isn't open yet: a locked chat
     * never shows unlocked for that moment. The engine stays the one that says what may be locked.
     */
    private fun mirror(ids: Set<String>) {
        app?.let { prefs(it).edit().putString("locked_mirror", JSONArray(ids.toList()).toString()).apply() }
    }

    private fun mirrored(context: Context): Set<String> = runCatching {
        val a = JSONArray(prefs(context).getString("locked_mirror", "[]"))
        (0 until a.length()).map { a.getString(it) }.toSet()
    }.getOrDefault(emptySet())

    /** Locks older versions kept here, until the engine holds them (PaidStore.migrate). */
    private fun oldLocks(context: Context): Set<String> = runCatching {
        val a = JSONArray(prefs(context).getString("locked", "[]"))
        (0 until a.length()).map { a.getString(it) }.toSet()
    }.getOrDefault(emptySet())

    fun lockedChats(context: Context): Set<String> {
        if (locks == null) reloadLocks()
        return (locks ?: mirrored(context)) + oldLocks(context)
    }

    /**
     * A chat locked stays locked whatever the plan: when Extra Privacy ends (or before the plan
     * is known), its messages must not show to whoever holds the phone. Only locking a new chat
     * needs the plan (checked by the engine); removing a lock never does.
     */
    fun isLocked(context: Context, roomId: String) = roomId in lockedChats(context)

    /** False when the engine refused (locking without Extra Privacy). */
    fun setLocked(context: Context, roomId: String, on: Boolean): Boolean {
        val e = PaidStore.engine() ?: return false
        if (runCatching { e.setChatLock(roomId, on) }.isFailure) return false
        if (!on && roomId in oldLocks(context)) prefs(context).edit().putString("locked", JSONArray((oldLocks(context) - roomId).toList()).toString()).apply()
        locks = (locks ?: mirrored(context)).let { if (on) it + roomId else it - roomId }.also { mirror(it) }
        opened.remove(roomId)
        version.value++
        return true
    }

    /** Whether a locked chat must be unlocked again before it shows. */
    fun mustUnlock(context: Context, roomId: String) = isLocked(context, roomId) && roomId !in opened
    fun unlockedNow(roomId: String) { opened.add(roomId); version.value++ }
    /** The app left the screen: every locked chat locks again. */
    fun relock() { if (opened.isNotEmpty()) { opened.clear(); version.value++ } }

    // ---- What stays on the phone ----

    fun purgeDays(context: Context) = prefs(context).getInt("purge_days", 30)
    fun setPurgeDays(context: Context, days: Int) { prefs(context).edit().putInt("purge_days", days).apply(); version.value++ }

    /** Once a day: the photos and videos of chats not looked at for a while leave the phone (they are read again when opened). */
    suspend fun purgeIfDue(context: Context, repo: Repo) {
        if (!on(Part.PURGE)) return
        val p = prefs(context)
        if (System.currentTimeMillis() - p.getLong("purged_at", 0) < 86_400_000L) return
        p.edit().putLong("purged_at", System.currentTimeMillis()).apply()
        val n = runCatching { repo.purgeMedia(purgeDays(context)) }.getOrDefault(0)
        if (n > 0) acted(Part.PURGE, n)
    }

    /** With the plan, nothing is collected, and what was is deleted from Mosaik's server (once; again until it worked). */
    suspend fun eraseCollected(context: Context, repo: Repo) {
        if (!Premium.state.value.privateAnalytics) return
        Analytics.drop()
        // A development build has no plan on the server.
        if (Premium.state.value.dev) return
        val p = prefs(context)
        if (p.getBoolean("erased", false)) return
        runCatching { repo.eraseCollected() }.onSuccess { p.edit().putBoolean("erased", true).apply() }
    }
}
