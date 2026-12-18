package app.omnichat

import android.annotation.SuppressLint
import android.content.Context
import android.location.Location
import android.location.LocationListener
import android.location.LocationManager
import android.os.Looper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch

/**
 * Live locations shared from here (Telegram): the phone's position sent to the chat as it
 * moves, every 30 s at most, until the time chosen ends or the user stops it. It follows the
 * position while the app runs; Telegram shows the last position it got until the end time.
 */
object LiveShare {
    private class Share(val roomId: String, val eventId: String, val until: Long, val listener: LocationListener)

    private val shares = HashMap<String, Share>()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var lastSent = HashMap<String, Long>()

    /** Whether this message is a live location shared from here, still going. */
    fun active(eventId: String): Boolean = synchronized(shares) { shares[eventId]?.let { it.until > System.currentTimeMillis() } == true }

    @SuppressLint("MissingPermission")
    fun start(context: Context, repo: Repo, roomId: String, eventId: String, until: Long) {
        val lm = context.getSystemService(Context.LOCATION_SERVICE) as? LocationManager ?: return
        val listener = object : LocationListener {
            override fun onLocationChanged(loc: Location) {
                if (System.currentTimeMillis() >= until) { stop(context, repo, eventId, send = false); return }
                val now = System.currentTimeMillis()
                if (now - (lastSent[eventId] ?: 0L) < 30_000) return
                lastSent[eventId] = now
                scope.launch { runCatching { repo.moveLiveLocation(roomId, eventId, loc.latitude, loc.longitude) } }
            }
            @Deprecated("Deprecated in Java") override fun onStatusChanged(provider: String?, status: Int, extras: android.os.Bundle?) {}
            override fun onProviderEnabled(provider: String) {}
            override fun onProviderDisabled(provider: String) {}
        }
        synchronized(shares) { shares[eventId] = Share(roomId, eventId, until, listener) }
        for (p in listOf(LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER)) {
            runCatching { if (lm.isProviderEnabled(p)) lm.requestLocationUpdates(p, 30_000L, 20f, listener, Looper.getMainLooper()) }
        }
    }

    /** Stops following the position; `send`: tells the chat the sharing ended. */
    fun stop(context: Context, repo: Repo, eventId: String, send: Boolean = true) {
        val s = synchronized(shares) { shares.remove(eventId) }
        val lm = context.getSystemService(Context.LOCATION_SERVICE) as? LocationManager
        if (s != null) runCatching { lm?.removeUpdates(s.listener) }
        if (send && s != null) scope.launch { runCatching { repo.stopLiveLocation(s.roomId, eventId) } }
    }
}
