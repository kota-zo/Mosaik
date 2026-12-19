package app.omnichat.ui

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.async
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.mapNotNull
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Runs [block] and gives its result or its failure; a coroutine cancelled meanwhile (a tap
 * that moved on, a screen that closed) is no failure: the cancellation goes on as usual and
 * nothing is reported. Unlike `runCatching`, which takes a cancellation for an error.
 */
internal suspend inline fun <T> attempt(block: () -> T): Result<T> = try {
    Result.success(block())
} catch (e: Throwable) {
    currentCoroutineContext().ensureActive()
    Result.failure(e)
}

/**
 * What the Snap player holds ready: the Snap on screen and the next ones, loaded one at a time
 * in the order they play (the one on screen first, so the next ones never slow it down), so a
 * tap shows the next one at once. Only files and decoded pictures: nothing here tells Snapchat
 * a Snap was seen ([SnapOpenings] does, once a Snap is on screen).
 *
 * Bounded: the next [ready] are kept in memory (a decoded picture weighs ~8 MB), those after
 * them up to [files] ahead only on disk, and what falls behind the Snap on screen is let go.
 * A load cut short by a tap is no failure: it is done again if still wanted (the engine joins
 * a download already under way). A failure shows for the Snap on screen only; one ahead is
 * tried again when its turn comes.
 */
internal class SnapWindow<T : Any>(
    private val count: Int,
    private val ready: Int = READY,
    private val files: Int = FILES,
    /** Loads the Snap at an index: decoded ([full]) or only its file on disk. */
    private val load: suspend (index: Int, full: Boolean) -> T,
) {
    sealed interface Slot<out T> {
        data class Ready<T>(val value: T) : Slot<T>
        data class Failed(val error: Throwable) : Slot<Nothing>
    }

    private val focus = MutableStateFlow(0)
    private val held = MutableStateFlow<Map<Int, Slot<T>>>(emptyMap())
    private val onDisk = java.util.Collections.synchronizedSet(HashSet<Int>())

    /** The Snaps held, by index. */
    val slots: StateFlow<Map<Int, Slot<T>>> get() = held

    /** The indexes kept decoded when [at] is on screen. */
    fun kept(at: Int): IntRange = at..minOf(count - 1, at + ready)

    /** The Snap at [index] is the one on screen now: what is behind it is let go. */
    fun moveTo(index: Int) {
        focus.value = index
        held.update { m -> m.filterKeys { it in kept(index) } }
    }

    /** The loads, until the player closes (each move of the Snap on screen starts them over). */
    suspend fun run() {
        focus.collectLatest { at ->
            for (i in at..minOf(count - 1, at + files)) {
                val full = i in kept(at)
                if (if (full) held.value[i] != null else i in onDisk) continue
                attempt { load(i, full) }
                    .onSuccess { v -> if (full) put(i, Slot.Ready(v)) else onDisk += i }
                    // Ahead: tried again when it is on screen, and shown failed only then.
                    .onFailure { e -> if (i == at) put(i, Slot.Failed(e)) }
            }
        }
    }

    /** The Snap at [index], once it is loaded or failed. */
    suspend fun await(index: Int): Slot<T> = held.mapNotNull { it[index] }.first()

    private fun put(index: Int, slot: Slot<T>) {
        // Moved on meanwhile: what fell behind is not kept.
        held.update { m -> if (index in kept(focus.value)) m + (index to slot) else m }
    }

    companion object {
        /** Decoded ahead, in memory: the next three. */
        const val READY = 3
        /** On disk ahead: up to the sixth next. */
        const val FILES = 6
    }
}

/**
 * The engine told of the Snaps a player shows: each one once, when it is on screen (only then
 * does Snapchat hear of it), and closed after its opening is through. The calls run in [scope]
 * (the app's), not the screen's: a tap that moves on, or the player closing, leaves them to
 * finish, so an opening is never lost half-way nor closed before it is done.
 */
internal class SnapOpenings<R>(
    private val scope: CoroutineScope,
    private val open: suspend (eventId: String) -> R,
    private val close: suspend (eventId: String) -> Unit,
) {
    private val openings = HashMap<String, Deferred<Result<R>>>()

    /** Tells the engine the Snap is watched (at most once); its answer. */
    fun open(eventId: String): Deferred<Result<R>> = synchronized(openings) {
        openings.getOrPut(eventId) { scope.async { attempt { open.invoke(eventId) } } }
    }

    /** The Snap left the screen: closed once its opening went through (nothing when it failed or never began). */
    fun close(eventId: String) {
        val opening = synchronized(openings) { openings[eventId] } ?: return
        scope.launch { if (opening.await().isSuccess) close.invoke(eventId) }
    }
}

/** A new gate for each item: an old decoder callback cannot open its successor. */
internal class SnapFrame {
    private val result = kotlinx.coroutines.CompletableDeferred<Boolean>()
    var active = true
        private set

    fun rendered() { if (active) result.complete(true) }
    fun failed() { result.complete(false) }
    fun leave() { active = false; failed() }
    suspend fun awaitRendered(): Boolean =
        kotlinx.coroutines.withTimeoutOrNull(15_000L) { result.await() } == true && active
}
