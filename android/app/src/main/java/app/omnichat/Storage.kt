package app.omnichat

import android.content.Context
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File

/** What Mosaik takes on the phone, and the copies it can make again. */
object Storage {
    data class Use(val media: Long, val messages: Long, val models: Long, val cache: Long) { val total get() = media + messages + models + cache }

    private fun size(f: File): Long = if (f.isFile) f.length() else f.listFiles()?.sumOf { size(it) } ?: 0L
    // Files waiting to be sent are in "outgoing": never touched. The rest is remade when needed.
    private val disposable = listOf("share", "clean", "export", "updates", "camera", "stickers", "story-video")

    suspend fun use(context: Context): Use = withContext(Dispatchers.IO) {
        val core = File(context.filesDir, "core-rs")
        val db = core.listFiles()?.filter { it.isFile }?.sumOf { it.length() } ?: 0L
        val remote = size(File(core, "cache/remote"))
        val models = size(File(context.filesDir, "models"))
        Use((size(core) - db - remote).coerceAtLeast(0), db, models, size(context.cacheDir) + remote)
    }

    /**
     * Copies made only to hand to another app (chat exports, saved-media copies, bug reports,
     * shared pictures) go a day later: the share sheet has long read them by then.
     */
    suspend fun sweepShared(context: Context, maxAgeMs: Long = 86_400_000L) = withContext(Dispatchers.IO) {
        val before = System.currentTimeMillis() - maxAgeMs
        fun sweep(dir: File, match: (File) -> Boolean = { true }) {
            dir.walkBottomUp().filter { it.isFile && it.lastModified() < before && match(it) }.forEach { it.delete() }
        }
        for (engine in listOf("core-rs", "core")) {
            sweep(File(context.filesDir, "$engine/exports"))
            sweep(File(context.filesDir, "$engine/export"))
        }
        sweep(File(context.filesDir, "core/logs")) { it.name.startsWith("mosaik-report-") }
        sweep(File(context.cacheDir, "export"))
        sweep(File(context.cacheDir, "share"))
        context.cacheDir.listFiles()?.filter { it.isFile && it.name.startsWith("story-reshare-") && it.lastModified() < before }?.forEach { it.delete() }
    }

    /** Empties what can be fetched or made again; no message, received photo or file goes. */
    suspend fun clear(context: Context, repo: Repo) = withContext(Dispatchers.IO) {
        repo.purgeMedia(0)
        val before = System.currentTimeMillis() - 3_600_000L
        disposable.forEach { d -> File(context.cacheDir, d).walkBottomUp().filter { it.isFile && it.lastModified() < before }.forEach { it.delete() } }
    }
}
