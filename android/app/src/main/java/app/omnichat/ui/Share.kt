package app.omnichat.ui

import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.location.Location
import android.location.LocationManager
import android.net.Uri
import android.os.Build
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import app.omnichat.Message
import app.omnichat.saidText
import app.omnichat.tr
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.coroutines.resume

/** A shared place: tapping it opens the maps app. */
@Composable
fun LocationMessage(msg: Message) {
    val context = LocalContext.current
    val geo = msg.content.optString("geo_uri")
    val coords = geo.removePrefix("geo:").substringBefore(";").substringBefore("?")
    Column(Modifier.clickable(enabled = geo.isNotEmpty()) {
        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("geo:$coords?q=$coords"))) }
    }) {
        // WhatsApp's live location: the message moves as the position does.
        val live = msg.content.optJSONObject("com.omnichat.live_location")
        val title = msg.saidText ?: if (msg.body == "Live location" || msg.body == "Location") tr(msg.body) else msg.body.ifEmpty { tr("Location") }
        Text("📍 " + title, style = MaterialTheme.typography.bodyMedium)
        if (live != null) {
            val speed = live.optDouble("speed_mps", 0.0)
            Text(
                tr("Shared live") + if (speed > 0.5) " · " + tr("%1\$s km/h", (speed * 3.6).toInt()) else "",
                style = MaterialTheme.typography.labelSmall,
            )
        }
        if (coords.isNotEmpty()) Text(coords + " · " + tr("open in maps"), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.primary)
    }
}

/** The phone's current position (a fresh fix when possible, else the last known one). */
@SuppressLint("MissingPermission")
suspend fun currentLocation(context: Context): Location? {
    val lm = context.getSystemService(LocationManager::class.java) ?: return null
    val providers = listOf(LocationManager.FUSED_PROVIDER, LocationManager.GPS_PROVIDER, LocationManager.NETWORK_PROVIDER)
        .filter { runCatching { lm.isProviderEnabled(it) }.getOrDefault(false) }
    if (Build.VERSION.SDK_INT >= 30) {
        for (p in providers) {
            val fix = withTimeoutOrNull(10_000) {
                suspendCancellableCoroutine<Location?> { cont ->
                    lm.getCurrentLocation(p, null, context.mainExecutor) { cont.resume(it) }
                }
            }
            if (fix != null) return fix
        }
    }
    return providers.mapNotNull { runCatching { lm.getLastKnownLocation(it) }.getOrNull() }.maxByOrNull { it.time }
}
