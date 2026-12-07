package app.omnichat

import android.app.Application
import android.util.Log
import app.omnichat.engine.EngineApi
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.File

/**
 * Groups the changes that arrive while the collector is busy into one list.
 *
 * Collectors of [OmniApp.changes] must never be slow: the engine emits with tryEmit, and
 * once the slowest collector is behind, new changes are dropped for everyone (that is how
 * the inbox and open chats stopped updating during a sync). Here the shared flow is drained
 * immediately into an unbounded queue on a background dispatcher, the FIRST event emits
 * immediately (0 ms delay), and any burst arriving while the collector is still processing
 * coalesces into a single follow-up batch instead of buffering separate stalls.
 */
fun Flow<Change>.batched(): Flow<List<Change>> = flow {
    coroutineScope {
        val queue = Channel<Change>(Channel.UNLIMITED)
        val producer = launch(Dispatchers.Default) {
            try {
                collect { queue.send(it) }
            } finally {
                queue.close()
            }
        }
        try {
            while (true) {
                val first = queue.receiveCatching().getOrNull() ?: break
                val batch = mutableListOf(first)
                while (true) batch += queue.tryReceive().getOrNull() ?: break
                emit(batch)
            }
        } finally {
            producer.cancel()
        }
    }
}

/** One change pushed by the Go engine. */
data class Change(val kind: String, val roomId: String, val eventId: String, val network: String, val data: String)

class OmniApp : Application() {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _changes = MutableSharedFlow<Change>(extraBufferCapacity = 512)
    val changes: SharedFlow<Change> = _changes

    /** What a chat's screen hears: the changes, and those of the private space while it is open. */
    val chatChanges: kotlinx.coroutines.flow.Flow<Change> get() = kotlinx.coroutines.flow.merge(changes, PrivateSpace.changes)

    /** Tells the screens an account was added, removed, turned off or on. */
    fun accountsChanged() { _changes.tryEmit(Change("accounts", "", "", "", "")) }

    /** Tells the chat info screen its contact activity has a new line. */
    fun activityChanged(roomId: String) { _changes.tryEmit(Change("activity", roomId, "", "", "")) }

    /** Test hook (TestAutoAnswer): a change as if the engine had sent it. */
    internal fun testChange(c: Change) { _changes.tryEmit(c) }
    private val ready = CompletableDeferred<EngineApi>()

    /** Suspends until the engine is open; it's opened once per process. */
    suspend fun core(): EngineApi = ready.await()

    /** The engine when it is already open (from its own callbacks), else null: never waits. */
    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    fun coreIfOpen(): EngineApi? = if (ready.isCompleted) ready.getCompleted() else null


    /** One change from the engine, to the screens (never throws back into native code). */
    private fun deliver(changeJSON: String) {
        try {
            val o = JSONObject(changeJSON)
            if (o.optString("kind") == "call") Calls.onChange(this@OmniApp, o.opt("data")?.toString() ?: "")
            if (o.optString("kind") == "ig_unfollow") app.omnichat.ui.IgUnfollows.onChange(this@OmniApp, o.opt("data")?.toString() ?: "")
            // Here, in order and before any screen reads them: the chat's own settings follow it.
            if (o.optString("kind") == "room_merged") RoomMerges.onChange(this@OmniApp, o.opt("data")?.toString() ?: "")
            // The private space: a new message told without anything of it, and the changes of its
            // chats only to its own screens (never to the inbox, notifications, logs or counts).
            if (o.optString("kind") == "private_notify") { PrivateSpace.notifyNeutral(this@OmniApp); return }
            if (o.optBoolean("private")) {
                PrivateSpace.deliver(Change(o.optString("kind"), o.optString("room_id"), o.optString("event_id"), o.optString("network"), o.opt("data")?.toString() ?: ""))
                return
            }
            val delivered = _changes.tryEmit(
                Change(
                    o.optString("kind"), o.optString("room_id"), o.optString("event_id"),
                    o.optString("network"), o.opt("data")?.toString() ?: "",
                ),
            )
            if (!delivered) Log.w(TAG, "Change dropped: a collector is too slow")
        } catch (e: Throwable) {
            Log.w(TAG, "Bad change from engine")
        }
    }

    override fun onTrimMemory(level: Int) {
        super.onTrimMemory(level)
        // In the background for a while, or Android is short: what only made things faster goes.
        @Suppress("DEPRECATION")
        if (level >= TRIM_MEMORY_BACKGROUND || level == TRIM_MEMORY_RUNNING_CRITICAL) app.omnichat.ui.Preloader.trim(hard = true)
        else if (level >= TRIM_MEMORY_RUNNING_LOW) app.omnichat.ui.Preloader.trim(hard = false)
    }

    override fun onCreate() {
        super.onCreate()
        instance = this
        // The language the user chose, before any text is read.
        I18n.apply(this)
        CrashReports.install(this)
        scope.launch(kotlinx.coroutines.Dispatchers.IO) { app.omnichat.ui.PictureSizes.start(this@OmniApp) }
        scope.launch { runCatching { Storage.sweepShared(this@OmniApp) } }
        // The lock counts the whole app: going from a chat to a call screen is not leaving.
        registerActivityLifecycleCallbacks(object : ActivityLifecycleCallbacks {
            private var started = 0
            override fun onActivityStarted(a: android.app.Activity) { started++ }
            override fun onActivityStopped(a: android.app.Activity) {
                started--
                if (started <= 0) {
                    started = 0
                    AppLock.left()
                    Shield.relock()
                    scope.launch { Analytics.flush() }
                }
            }
            override fun onActivityCreated(a: android.app.Activity, b: android.os.Bundle?) {}
            override fun onActivityResumed(a: android.app.Activity) { if (a is MainActivity) Notifier.mainShown = true }
            override fun onActivityPaused(a: android.app.Activity) { if (a is MainActivity) Notifier.mainShown = false }
            override fun onActivitySaveInstanceState(a: android.app.Activity, b: android.os.Bundle) {}
            override fun onActivityDestroyed(a: android.app.Activity) {}
        })
        Shield.start(this)
        ActivityLog.start(this, scope)
        Analytics.init(this, scope)
        scope.launch {
            try {
                if (BuildConfig.ENGINE == "rust") {
                    // The Rust engine (omnicore): its own data folder, the same changes protocol.
                    val dir = File(filesDir, "core-rs").apply { mkdirs() }
                    // Mosaik's version, before anything connects (Telegram's session list, Signal).
                    app.omnichat.rs.setAppVersion(BuildConfig.VERSION_NAME)
                    // The phone's data key, before the engine opens anything: its databases and
                    // session files are kept encrypted with it (those of older versions are
                    // converted at this open). Without it they stay as they are.
                    DataKey.get(this@OmniApp)?.let { k -> runCatching { app.omnichat.rs.setStorageKey(k) }.onFailure { Log.w(TAG, "Data key refused by the engine") } }
                    launch(kotlinx.coroutines.Dispatchers.IO) { runCatching { Drafts.sealAll(this@OmniApp); Transcriber.sealAll(this@OmniApp) } }
                    val engine: EngineApi = app.omnichat.engine.RustEngine(
                        app.omnichat.rs.Engine.open(dir.absolutePath, object : app.omnichat.rs.ChangeListener {
                            override fun onChange(changeJson: String) = deliver(changeJson)
                        }),
                    )
                    // Before connecting: Instagram names groups in the phone's language.
                    (engine as? app.omnichat.engine.RustEngine)?.engine?.setLocale(I18n.engineLocales())
                    // The name a paired computer shows for this phone.
                    (engine as? app.omnichat.engine.RustEngine)?.engine?.let { e ->
                        val name = runCatching { android.provider.Settings.Global.getString(contentResolver, android.provider.Settings.Global.DEVICE_NAME) }.getOrNull()
                        runCatching { e.linkSetName(name?.takeIf { it.isNotBlank() } ?: android.os.Build.MODEL) }
                    }
                    // The settings a paired computer can take (ComputerPrefs).
                    (engine as? app.omnichat.engine.RustEngine)?.engine?.let { ComputerPrefs.start(this@OmniApp, it) }
                    // The phone's SMS, when the user turned them on.
                    if (BuildConfig.SMS) (engine as? app.omnichat.engine.RustEngine)?.engine?.let { runCatching { SmsBridge.start(this@OmniApp, it) } }
                    // The plan is known before anyone can use the engine: until then every
                    // check read "free", so a locked chat (Extra Privacy) showed its text in the
                    // first notifications after a start, and opened without its fingerprint.
                    runCatching { Premium.refresh(engine) }
                    // Likewise the locked chats, before anything shows or notifies.
                    (engine as? app.omnichat.engine.RustEngine)?.engine?.let { Shield.reloadLocks(it) }
                    ready.complete(engine)
                    // What older versions kept in the app for the paid features moves into the engine.
                    scope.launch { runCatching { PaidStore.migrate(this@OmniApp) } }
                    // The app stays up for weeks (its service): the licence is checked and its
                    // token renewed through the hours, not only at start, and the screens follow.
                    scope.launch {
                        while (true) {
                            kotlinx.coroutines.delay(3_600_000)
                            runCatching { Premium.refresh(engine) }
                        }
                    }
                    scope.launch { changes.filter { it.kind == "premium" }.collect { runCatching { Premium.refresh(engine) } } }
                    runCatching { engine.start() }.onFailure { Log.w(TAG, "Some networks failed to start") }
                    return@launch
                }
                val core: EngineApi = GoSide.open(this@OmniApp) { deliver(it) }
                ready.complete(core)
                scope.launch { Premium.refresh(core) }
                try {
                    core.start()
                } catch (e: Exception) {
                    Log.w(TAG, "Some networks failed to start", if (GoSide.callTestLogging()) null else e)
                }
            } catch (e: Throwable) {
                Log.e(TAG, "Engine failed to open", if (GoSide.callTestLogging()) null else e)
                ready.completeExceptionally(e)
            }
        }
    }

    companion object {
        const val TAG = "Omnichat"
        lateinit var instance: OmniApp
            private set
    }
}
