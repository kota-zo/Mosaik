package app.omnichat

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import app.omnichat.ui.SnapPrefetch
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Keeps the engine's network connections alive while the app is in the background.
 * None of these networks offer push to third-party apps, so an open connection is the
 * only way to get messages on time. Message notifications are posted from here.
 */
class EngineService : Service() {
    private var job: Job? = null
    /** The reconnection waiting for the network's callbacks to settle. */
    @Volatile private var resetJob: Job? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        createChannels(this)
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
        )
        val ongoing = NotificationCompat.Builder(this, CHANNEL_SERVICE)
            .setSmallIcon(R.drawable.ic_stat_chat)
            .setContentTitle(tr("Mosaik is connected"))
            .setContentText(tr("Receiving messages from your accounts"))
            .setContentIntent(open)
            .setOngoing(true)
            .setPriority(NotificationCompat.PRIORITY_MIN)
            .build()
        // Android 12+ refuses a foreground start from the background (a sticky restart after
        // the app was killed, a boot without an exemption): stop quietly, the app starts it
        // again when opened, instead of crashing.
        if (runCatching { ServiceCompat.startForeground(this, ONGOING_ID, ongoing, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE) }.isFailure) {
            stopSelf()
            return
        }
        notification = ongoing
        running = this
        if (Calls.inCall()) setCallMode(true)
        val app = application as OmniApp
        job = app.scope.launch {
            val core = app.core()
            ScheduledAlarm.set(this@EngineService, core.nextScheduled())
            // Snapchat's save in chat runs in the engine (engine_chat.rs): it gets the options.
            Prefs.pushSnapAutoSave(this@EngineService)
            // A chat's history still to go over (the app was closed meanwhile): on with the screen off.
            KeeperWake.check(this@EngineService, core)
            launch { runCatching { Transcriber.handOver(this@EngineService, core) } }
            // Received Snaps come down as they arrive: a tap shows them at once.
            SnapPrefetch.start(this@EngineService, core)
            app.changes.batched().collect { batch ->
                SnapPrefetch.arrived(this@EngineService, core, batch)
                if (batch.any { it.kind == "scheduled" }) ScheduledAlarm.set(this@EngineService, core.nextScheduled())
                if (batch.any { it.kind == "chat_keeper" }) KeeperWake.check(this@EngineService, core)
                // One notification per chat for a burst, with each of its messages.
                batch.filter { it.kind == "notify" }
                    .groupBy { it.roomId }
                    .forEach { (room, list) -> runCatching { Notifier.show(this@EngineService, room, list.map { it.eventId }) } }
                // Reactions to the user's messages, as the official apps notify them.
                batch.filter { it.kind == "notify_reaction" }.forEach { c ->
                    val d = runCatching { org.json.JSONObject(c.data) }.getOrNull() ?: return@forEach
                    runCatching { Notifier.showReaction(this@EngineService, c.roomId, c.eventId, d.optString("key"), d.optString("sender_name")) }
                }
                // The away message (off until switched on); not in the way of the notifications.
                if (AwayMessage.settings(this@EngineService).on) batch.filter { it.kind == "notify" }.groupBy { it.roomId }.forEach { (room, list) ->
                    app.scope.launch { runCatching { AwayMessage.onMessages(this@EngineService, Repo(core), room, list.map { it.eventId }) } }
                }
                // A chat read elsewhere (another device, or the app's own screen): its
                // notification goes (or keeps only what is still unread), as in the official apps.
                batch.filter { it.kind == "room" && Notifier.showing(it.roomId) }.map { it.roomId }.distinct().forEach { id ->
                    val r = runCatching { Repo(core).room(id) }.getOrNull()
                    if (r != null) runCatching { Notifier.syncRead(this@EngineService, r) }
                }
            }
        }
        watchNetwork()
    }

    private var networkCallback: ConnectivityManager.NetworkCallback? = null

    /**
     * Like the official apps, reconnect as soon as the phone changes networks (Wi-Fi to
     * mobile data and back, VPN, airplane mode off). Sockets opened on the old network
     * otherwise look alive until a keepalive times out, and messages arrive minutes late.
     */
    private fun watchNetwork() {
        val cm = getSystemService(ConnectivityManager::class.java) ?: return
        val callback = object : ConnectivityManager.NetworkCallback() {
            // The network the connections started on (none when the phone was offline: then
            // the first network to come is a change, and connections waiting out a back-off
            // must not wait any longer).
            private var current: Network? = cm.activeNetwork
            private var addresses: Set<String> = emptySet()

            override fun onAvailable(network: Network) {
                val previous = current
                current = network
                // The first callback reports the network we already started on.
                if (previous == network) return
                addresses = emptySet()
                reset()
            }

            // Same network, an address gone (a DHCP renewal, another access point of the same
            // Wi-Fi): the sockets bound to it are gone too. A new address alone (IPv6 privacy
            // addresses come and go) leaves the sockets as they are.
            override fun onLinkPropertiesChanged(network: Network, lp: LinkProperties) {
                if (network != current) return
                val now = lp.linkAddresses.map { it.address.hostAddress.orEmpty() }.toSet()
                val before = addresses
                addresses = now
                if (before.isNotEmpty() && (before - now).isNotEmpty()) reset()
            }

            // A change comes as a burst of callbacks (the network, then its addresses): one
            // reconnection once they settle, not one per callback.
            private fun reset() {
                resetJob?.cancel()
                resetJob = (application as OmniApp).scope.launch {
                    delay(600)
                    val core = (application as OmniApp).core()
                    core.resetConnections()
                    // A paired computer: found again at once on the new network.
                    runCatching { (core as? app.omnichat.engine.RustEngine)?.engine?.linkWake() }
                }
            }
        }
        runCatching { cm.registerDefaultNetworkCallback(callback) }.onSuccess { networkCallback = callback }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int = START_STICKY

    private var notification: Notification? = null
    private var callMode = false

    /**
     * During a call the service also holds the microphone type: without it Android 11 and later
     * give the call silence from the microphone as soon as the screen goes off or another app
     * comes in front. Android allows adding it only while the app is in front with the
     * microphone permission; otherwise the service keeps its usual type.
     */
    fun setCallMode(on: Boolean) {
        val n = notification ?: return
        if (on == callMode) return
        val mic = on && android.os.Build.VERSION.SDK_INT >= 30 &&
            ContextCompat.checkSelfPermission(this, android.Manifest.permission.RECORD_AUDIO) == android.content.pm.PackageManager.PERMISSION_GRANTED
        if (on && !mic) return
        val type = if (mic) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
        else ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        if (runCatching { ServiceCompat.startForeground(this, ONGOING_ID, n, type) }.isSuccess) callMode = on
    }

    override fun onDestroy() {
        if (running === this) running = null
        job?.cancel()
        KeeperWake.release()
        networkCallback?.let { cb -> runCatching { getSystemService(ConnectivityManager::class.java)?.unregisterNetworkCallback(cb) } }
        super.onDestroy()
    }

    companion object {
        const val CHANNEL_SERVICE = "service"
        const val CHANNEL_MESSAGES = "messages"
        private const val ONGOING_ID = 1

        fun start(context: Context) {
            ContextCompat.startForegroundService(context, Intent(context, EngineService::class.java))
        }

        /** The running service, once it is in the foreground (main thread only). */
        private var running: EngineService? = null

        /** A call started or ended: the service takes or gives back the microphone (see [setCallMode]). */
        fun callMode(on: Boolean) {
            android.os.Handler(android.os.Looper.getMainLooper()).post { running?.setCallMode(on) }
        }

        fun createChannels(context: Context) {
            val nm = context.getSystemService(NotificationManager::class.java)
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL_SERVICE, tr("Connection"), NotificationManager.IMPORTANCE_MIN).apply {
                    description = tr("Shown while Mosaik keeps your accounts connected")
                },
            )
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL_MESSAGES, tr("Messages"), NotificationManager.IMPORTANCE_HIGH),
            )
        }
    }
}

class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        // Android may refuse a background foreground-service start; the app starts it when opened.
        runCatching { EngineService.start(context) }
        OmniApp.instance.scope.launch { runCatching { Reminders.rearm(context) } }
        runCatching { SnoozeStore.rearm(context) }
    }
}
