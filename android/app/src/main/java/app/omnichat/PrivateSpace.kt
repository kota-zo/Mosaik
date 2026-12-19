package app.omnichat

import android.app.Activity
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.SystemClock
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject

/**
 * Extra Privacy's private space: chats moved out of everything else, opened only by the way in
 * the user chose (a gesture somewhere in the app) and the phone's own authentication. The
 * engine keeps the chats apart and opens them only during a session (private_space.rs); this
 * holds the session on the app's side and closes it as soon as the user leaves the app or
 * stops touching it.
 *
 * Nothing outside the space tells it exists: a wrong gesture does nothing at all, the screens
 * outside look the same whether it was set up or not, and nothing about it is counted.
 */
object PrivateSpace {
    /** The ways in the app offers (see [Gesture]); rows of the settings' home, by ID. */
    val rows = listOf("notifications", "privacy", "chats", "messages", "storage", "devices", "help", "labs")
    val tapCounts = 5..9

    enum class Stage { CLOSED, OPEN, ENDED }

    private val hidden = MutableStateFlow<Boolean?>(null)
    val setupHidden: kotlinx.coroutines.flow.StateFlow<Boolean?> = hidden

    fun readVisibility(context: Context) {
        hidden.value = context.getSharedPreferences("appearance", Context.MODE_PRIVATE).getBoolean("hide_space", false)
    }

    fun hideSetup(context: Context, hide: Boolean) {
        if (!isOpen) return
        context.getSharedPreferences("appearance", Context.MODE_PRIVATE).edit().putBoolean("hide_space", hide).apply()
        hidden.value = hide
    }

    val stage = MutableStateFlow(Stage.CLOSED)
    val isOpen: Boolean get() = stage.value == Stage.OPEN

    private val _changes = MutableSharedFlow<Change>(extraBufferCapacity = 256)
    /** The engine's changes of the private chats, while the space is open (never on [OmniApp.changes]). */
    val changes: SharedFlow<Change> = _changes

    /** Chats shown during this session: what the app keeps of them in memory goes on close. */
    private val seen = java.util.Collections.synchronizedSet(mutableSetOf<String>())
    @Volatile private var lastTouch = 0L
    @Volatile private var lastEngineTouch = 0L
    @Volatile private var idleMs = 60_000L
    private var watch: Job? = null

    private fun engine() = PaidStore.engine()

    /**
     * A gesture of the list in [Gesture] was made. Not the way in: nothing happens. The way in:
     * the phone's authentication, then the space opens.
     */
    fun knock(context: Context, gesture: String) {
        var c: Context? = context
        while (c is android.content.ContextWrapper && c !is Activity) c = c.baseContext
        (c as? Activity)?.let { knock(it, gesture) }
    }

    fun knock(activity: Activity, gesture: String) {
        if (isOpen) return
        OmniApp.instance.scope.launch {
            val right = withContext(Dispatchers.IO) { runCatching { engine()?.privateKnock(gesture) == true }.getOrDefault(false) }
            if (!right || !AppLock.available(activity)) return@launch
            withContext(Dispatchers.Main) {
                AppLock.prompt(activity) { ok -> if (ok) open(gesture) }
            }
        }
    }

    private fun open(gesture: String) {
        OmniApp.instance.scope.launch {
            val opened = withContext(Dispatchers.IO) { runCatching { engine()!!.privateOpen(gesture) } }
            if (opened.isFailure) {
                // The way in was right but the plan has ended: the chats stay hidden and kept.
                if (opened.exceptionOrNull()?.message?.contains("premium feature") == true) stage.value = Stage.ENDED
                return@launch
            }
            idleMs = withContext(Dispatchers.IO) { runCatching { JSONObject(engine()!!.privateSettings()).optLong("idle_secs", 60) * 1000 }.getOrDefault(60_000L) }
            touch()
            stage.value = Stage.OPEN
            withContext(Dispatchers.Main) { watchScreen(true) }
            watch?.cancel()
            watch = OmniApp.instance.scope.launch {
                while (isOpen) {
                    delay(1_000)
                    if (SystemClock.elapsedRealtime() - lastTouch >= idleMs) close()
                }
            }
        }
    }

    private var screenOff: android.content.BroadcastReceiver? = null

    /** The screen going off closes the space, even while a picker is in front. */
    private fun watchScreen(on: Boolean) {
        val app = OmniApp.instance
        screenOff?.let { runCatching { app.unregisterReceiver(it) } }
        screenOff = null
        if (!on) return
        screenOff = object : android.content.BroadcastReceiver() {
            override fun onReceive(c: Context, i: Intent) { close() }
        }.also { androidx.core.content.ContextCompat.registerReceiver(app, it, android.content.IntentFilter(Intent.ACTION_SCREEN_OFF), androidx.core.content.ContextCompat.RECEIVER_NOT_EXPORTED) }
    }

    /** The user is still there (any touch in the space). */
    fun touch() {
        val now = SystemClock.elapsedRealtime()
        lastTouch = now
        if (now - lastEngineTouch < 10_000L) return
        lastEngineTouch = now
        OmniApp.instance.scope.launch(Dispatchers.IO) {
            // The engine ended the session itself (it outlasted its delay): the space closes too.
            if (runCatching { engine()?.privateTouch() }.getOrNull() == false) withContext(Dispatchers.Main) { close() }
        }
    }

    /** The delay without a touch, as changed inside the space. */
    fun setIdle(secs: Long) { idleMs = secs * 1000 }

    /** A private chat shown in the space: forgotten from memory when it closes. */
    fun saw(roomId: String) { seen.add(roomId) }

    /** Closes the space (left the app, the screen went off, no touch for a while, closed by hand). */
    fun close() {
        if (stage.value == Stage.CLOSED) return
        stage.value = Stage.CLOSED
        OmniApp.instance.scope.launch(Dispatchers.Main) { watchScreen(false) }
        watch?.cancel()
        watch = null
        val ids = synchronized(seen) { seen.toList().also { seen.clear() } }
        app.omnichat.ui.ChatMemory.forget(ids)
        OmniApp.instance.scope.launch(Dispatchers.IO) { runCatching { engine()?.privateClose() } }
    }

    /** A change marked private by the engine: to the space's own screens only. */
    internal fun deliver(c: Change) {
        if (isOpen) _changes.tryEmit(c)
    }

    /** A message in a private chat, with neutral notifications chosen: "Mosaik", nothing more. */
    fun notifyNeutral(context: Context) {
        if (isOpen && Notifier.mainShown) return
        val open = PendingIntent.getActivity(
            context, NEUTRAL_ID, Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val public = NotificationCompat.Builder(context, EngineService.CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setContentTitle("Mosaik")
            .setContentText(tr("New message"))
            .build()
        val n = NotificationCompat.Builder(context, EngineService.CHANNEL_MESSAGES)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setContentTitle("Mosaik")
            .setContentText(tr("New message"))
            .setContentIntent(open)
            .setAutoCancel(true)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setPublicVersion(public)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(NEUTRAL_ID, n)
        } catch (_: SecurityException) {
            // Notification permission not granted.
        }
    }

    /** A chat just moved in: what showed it outside goes (its notification, its shortcuts). */
    fun movedIn(context: Context, roomId: String) {
        // The public inbox is not composed while a move happens.
        app.omnichat.ui.InboxMemory.apply {
            rooms.value = rooms.value?.filterNot { it.id == roomId }
            archived.value = archived.value?.filterNot { it.id == roomId }
            for (network in networkRooms.keys.toList()) {
                networkRooms[network] = networkRooms[network].orEmpty().filterNot { it.id == roomId }
            }
        }
        app.omnichat.ui.ChatMemory.forget(listOf(roomId))
        Notifier.clear(context, roomId)
        runCatching {
            val sm = context.getSystemService(android.content.pm.ShortcutManager::class.java)
            sm?.removeDynamicShortcuts(listOf("room_${roomId.hashCode()}"))
            sm?.disableShortcuts(listOf("pin_$roomId"))
        }
    }

    private const val NEUTRAL_ID = 7_301
}

/**
 * The ways in, as the engine knows them, and how each is told to the user (inside the space and
 * in its set-up only).
 */
object Gesture {
    fun row(id: String) = "row:$id"
    fun taps(n: Int) = "version:$n"
    const val TITLE = "title"
    const val ABOUT = "about"

    fun rowName(id: String): String = app.omnichat.ui.settings.pageTitle(id)

    fun describe(g: String): String = when {
        g == TITLE -> tr("Long press on the \"Settings\" title")
        g == ABOUT -> tr("Long press on the version in About")
        g.startsWith("row:") -> tr("Long press on \"%1\$s\" in Settings", rowName(g.removePrefix("row:")))
        g.startsWith("version:") -> tr("Tap %1\$s times on the version in About", g.removePrefix("version:"))
        else -> ""
    }
}
