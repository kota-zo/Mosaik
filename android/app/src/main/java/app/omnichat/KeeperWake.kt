package app.omnichat

import android.content.Context
import android.os.PowerManager
import app.omnichat.engine.EngineApi
import app.omnichat.engine.RustEngine
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Keeps the CPU awake while the chat keeper goes over a chat's history (engine_chat.rs), so it
 * goes on with the screen off: the foreground service keeps the process alive, but in Doze the
 * CPU sleeps and the keeper's thread with it. Held only while the engine says the keeper has
 * work (`keeperBusy`), with a timeout, looked at again each minute; released as soon as it is
 * done, waiting or paused.
 */
object KeeperWake {
    private const val HOLD_MS = 10 * 60_000L
    private const val CHECK_MS = 60_000L
    private var lock: PowerManager.WakeLock? = null
    private var watch: Job? = null

    /** Looks at the keeper now: holds the lock while it has work, lets it go otherwise. */
    fun check(context: Context, core: EngineApi?) {
        if (busy(core)) hold(context.applicationContext, core) else release()
    }

    /** Whether the keeper is going over a chat's history now. */
    fun busy(core: EngineApi?): Boolean =
        (core as? RustEngine)?.let { runCatching { it.engine.keeperBusy() }.getOrDefault(false) } ?: false

    @Synchronized
    private fun hold(context: Context, core: EngineApi?) {
        val l = lock ?: context.getSystemService(PowerManager::class.java)
            ?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Mosaik:chat-keeper")
            ?.apply { setReferenceCounted(false) }
            ?.also { lock = it }
            ?: return
        // Not counted: acquiring again only moves the timeout on.
        runCatching { l.acquire(HOLD_MS) }
        if (watch?.isActive != true) {
            watch = OmniApp.instance.scope.launch {
                while (true) {
                    delay(CHECK_MS)
                    if (!busy(core)) break
                    hold(context, core)
                }
                release()
            }
        }
    }

    @Synchronized
    fun release() {
        val w = watch
        watch = null
        lock?.let { l -> if (l.isHeld) runCatching { l.release() } }
        // Last: the watch may be the caller.
        w?.cancel()
    }
}
