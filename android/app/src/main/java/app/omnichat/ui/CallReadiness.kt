package app.omnichat.ui

import android.Manifest
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.BatteryChargingFull
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.Mic
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import app.omnichat.Prefs
import app.omnichat.Repo
import app.omnichat.tr
import kotlinx.coroutines.flow.filter

/** "Not now" holds until the app is opened again; then the missing permissions are asked again. */
private object CallReadinessMemory {
    var dismissed = false
}

/** What incoming calls need from Android and the person hasn't given yet. */
internal enum class CallNeed { NOTIFICATIONS, RINGTONE, MICROPHONE, FULL_SCREEN, BACKGROUND }

/**
 * What is missing for a call to ring, from what Android says. [notificationsOn]: the app's
 * notifications as a whole (on Android before 13 they are turned off without any permission);
 * [ringImportance]: the Calls channel's importance (below high, it rings silently or not at all).
 */
internal fun callNeeds(
    sdk: Int, notificationPermission: Boolean, notificationsOn: Boolean, ringImportance: Int?,
    microphone: Boolean, fullScreen: Boolean, batteryExempt: Boolean,
): List<CallNeed> = buildList {
    if ((sdk >= 33 && !notificationPermission) || !notificationsOn) add(CallNeed.NOTIFICATIONS)
    else if (ringImportance != null && ringImportance < android.app.NotificationManager.IMPORTANCE_HIGH) add(CallNeed.RINGTONE)
    if (!microphone) add(CallNeed.MICROPHONE)
    if (sdk >= 34 && !fullScreen) add(CallNeed.FULL_SCREEN)
    if (!batteryExempt) add(CallNeed.BACKGROUND)
}

private fun missingForCalls(context: Context): List<CallNeed> {
    val nm = context.getSystemService(android.app.NotificationManager::class.java)
    // Made now, so a channel turned down shows here before a call goes unheard.
    val ring = app.omnichat.Calls.ensureRingChannel(context)
    val power = context.getSystemService(android.os.PowerManager::class.java)
    return callNeeds(
        sdk = Build.VERSION.SDK_INT,
        notificationPermission = Build.VERSION.SDK_INT < 33 ||
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED,
        notificationsOn = nm?.areNotificationsEnabled() != false,
        ringImportance = ring?.importance,
        microphone = ContextCompat.checkSelfPermission(context, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED,
        fullScreen = Build.VERSION.SDK_INT < 34 || nm?.canUseFullScreenIntent() == true,
        batteryExempt = power?.isIgnoringBatteryOptimizations(context.packageName) != false,
    )
}

/**
 * Asks, as soon as an account whose calls ring in Mosaik is connected, for what an incoming
 * call needs (notifications, microphone, the full-screen call screen, running in the
 * background), each with its own button, so nobody has to look for the setting. Refused
 * now, asked again the next time the app opens.
 */
@Composable
fun CallReadiness(repo: Repo) {
    val context = LocalContext.current
    var callApps by remember { mutableStateOf<List<String>>(emptyList()) }
    var tick by remember { mutableIntStateOf(0) }
    var dismissed by remember { mutableStateOf(CallReadinessMemory.dismissed) }
    LaunchedEffect(Unit) {
        suspend fun load() {
            val nets = runCatching { repo.networks() }.getOrNull() ?: return
            callApps = nets.filter { it.logins.isNotEmpty() && !it.paused && it.id in app.omnichat.incomingCallNetworks && Prefs.callsOn(context, it.id) }
                .map { it.id }
        }
        load()
        // An account connected meanwhile (the first WhatsApp login of a new install): asked
        // now, not only at the next start, when its first call could already go unheard.
        app.omnichat.OmniApp.instance.changes.filter { it.kind == "accounts" }.collect { load() }
    }
    // Back from Android's settings: what was given is crossed off.
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle) {
        val obs = androidx.lifecycle.LifecycleEventObserver { _, e -> if (e == androidx.lifecycle.Lifecycle.Event.ON_RESUME) tick++ }
        lifecycle.addObserver(obs)
        onDispose { lifecycle.removeObserver(obs) }
    }
    val missing = remember(tick, callApps) { if (callApps.isEmpty()) emptyList() else missingForCalls(context) }
    // A permission Android won't ask again (refused twice): its settings page instead.
    var asked by remember { mutableStateOf(setOf<CallNeed>()) }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { tick++ }
    fun appSettings() = runCatching {
        context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:" + context.packageName)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
    fun give(need: CallNeed) {
        when (need) {
            CallNeed.NOTIFICATIONS -> if (need in asked) runCatching {
                context.startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }.onFailure { appSettings() } else if (Build.VERSION.SDK_INT >= 33) ask.launch(Manifest.permission.POST_NOTIFICATIONS)
            CallNeed.RINGTONE -> runCatching {
                context.startActivity(
                    Intent(Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
                        .putExtra(Settings.EXTRA_CHANNEL_ID, app.omnichat.Calls.RING_CHANNEL).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                )
            }.onFailure { appSettings() }
            CallNeed.MICROPHONE -> if (need in asked) appSettings() else ask.launch(Manifest.permission.RECORD_AUDIO)
            CallNeed.FULL_SCREEN -> if (Build.VERSION.SDK_INT >= 34) runCatching {
                context.startActivity(Intent(Settings.ACTION_MANAGE_APP_USE_FULL_SCREEN_INTENT, Uri.parse("package:" + context.packageName)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }.onFailure { appSettings() }
            CallNeed.BACKGROUND -> app.omnichat.BatteryGuide.requestExemption(context)
        }
        asked = asked + need
    }
    if (dismissed || missing.isEmpty()) return
    val names = callApps.joinToString(", ") { app.omnichat.Networks.name(it) }
    val skin = LocalSkin.current
    fun notNow() { CallReadinessMemory.dismissed = true; dismissed = true }
    MosaikSheet(
        title = tr("Receive your calls"),
        subtitle = tr("For %1\$s calls to ring in Mosaik, even with the phone locked, Android needs:", names),
        onDismiss = { notNow() },
    ) { sheet ->
        SheetCard {
            missing.forEachIndexed { i, need ->
                val (title, why) = when (need) {
                    CallNeed.NOTIFICATIONS -> tr("Notifications") to tr("to ring when a call comes")
                    CallNeed.RINGTONE -> tr("Call ringtone") to tr("so calls ring out loud")
                    CallNeed.MICROPHONE -> tr("Microphone") to tr("so the other person hears you")
                    CallNeed.FULL_SCREEN -> tr("Full-screen calls") to tr("to show the call over the lock screen")
                    CallNeed.BACKGROUND -> tr("Background activity") to tr("so Android doesn't stop Mosaik while it waits for calls")
                }
                val (icon, color) = when (need) {
                    CallNeed.NOTIFICATIONS, CallNeed.RINGTONE -> Icons.Default.Notifications to AppleColors.iosRed(skin.dark)
                    CallNeed.MICROPHONE -> Icons.Default.Mic to AppleColors.iosOrange(skin.dark)
                    CallNeed.FULL_SCREEN -> Icons.Default.Call to AppleColors.iosGreen(skin.dark)
                    CallNeed.BACKGROUND -> Icons.Default.BatteryChargingFull to AppleColors.iosBlue(skin.dark)
                }
                IosSettingsRow(
                    title = title, subtitle = why, icon = icon, iconColor = color, showChevron = false,
                    trailing = {
                        Box(
                            Modifier.clip(CircleShape).background(skin.accent).clickable { give(need) }.padding(horizontal = 14.dp, vertical = 6.dp),
                        ) { Text(tr("Allow"), color = Color.White, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyMedium) }
                    },
                )
                if (i < missing.lastIndex) IosInsetDivider(startIndent = 55.dp)
            }
        }
        SheetText(tr("You can choose which apps ring in Mosaik in Settings → Calls."))
        SheetButton(tr("Not now"), primary = false, onClick = { sheet.close() })
    }
}
