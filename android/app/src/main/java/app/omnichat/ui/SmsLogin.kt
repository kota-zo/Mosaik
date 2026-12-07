package app.omnichat.ui

import android.content.Intent
import android.net.Uri
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Contacts
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.PhoneAndroid
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import app.omnichat.OmniApp
import app.omnichat.SmsBridge
import app.omnichat.SmsDefault
import app.omnichat.tr
import kotlinx.coroutines.launch

/**
 * Adding the phone's SMS: no login, only Android's permissions. Says plainly what Mosaik does
 * with them before Android asks.
 */
@Composable
fun SmsLogin(done: () -> Unit) {
    val skin = LocalSkin.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var refused by remember { mutableStateOf(false) }

    fun turnOn() {
        busy = true
        scope.launch {
            SmsBridge.enable(context)
            OmniApp.instance.accountsChanged()
            done()
        }
    }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        if (SmsBridge.granted(context)) turnOn() else refused = true
    }

    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark)).navigationBarsPadding()) {
        IosNavHeader(title = "", backLabel = tr("Accounts"), onBack = done, trailing = { IosTrustBadge(tr("Local")) })
        Column(
            Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 6.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            NetworkIcon("sms", 60.dp)
            Text(tr("Add your SMS"), style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold, color = skin.text)
            Text(
                tr("Your text messages join your other chats. They stay on this phone: Mosaik reads them here and sends them through your SIM, like your SMS app."),
                style = MaterialTheme.typography.bodyMedium, color = skin.textDim, textAlign = TextAlign.Center,
            )
            IosGroupedCard {
                Point(Icons.Filled.PhoneAndroid, tr("Your SMS app stays"), tr("It keeps your messages and notifies you. Mosaik doesn't notify SMS, so you don't get each one twice."))
                Point(Icons.Filled.Contacts, tr("Names from your contacts"), tr("Mosaik looks up who a number is in your contacts. Nothing leaves the phone."))
                Point(Icons.Filled.PhotoLibrary, tr("Photos and group MMS"), tr("You see them here. To write to a group, make Mosaik your SMS app (Settings → SMS); photos are sent from your SMS app for now."))
            }
            Spacer(Modifier.height(4.dp))
            if (refused) {
                Text(
                    tr("Android didn't give Mosaik access to your SMS. In the app's settings, tap ⋮ then \"Allow restricted settings\" if it's there, then allow SMS."),
                    style = MaterialTheme.typography.bodyMedium, color = AppleColors.iosRed(skin.dark), textAlign = TextAlign.Center,
                )
                IosPrimaryButton(text = tr("Open settings"), onClick = {
                    refused = false
                    context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                })
                TextButton(onClick = { if (SmsBridge.granted(context)) turnOn() else ask.launch(SmsBridge.permissions) }) {
                    Text(tr("Try again"), color = skin.accent)
                }
            } else {
                IosPrimaryButton(text = tr("Allow and add"), loading = busy, onClick = {
                    if (SmsBridge.granted(context)) turnOn() else ask.launch(SmsBridge.permissions)
                })
            }
            Spacer(Modifier.height(12.dp))
        }
    }
}

@Composable
private fun Point(icon: ImageVector, title: String, text: String) {
    val skin = LocalSkin.current
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 11.dp), verticalAlignment = Alignment.Top) {
        Icon(icon, contentDescription = null, tint = skin.accent, modifier = Modifier.size(22.dp).padding(top = 2.dp))
        Spacer(Modifier.width(12.dp))
        Column {
            Text(title, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.SemiBold, color = skin.text)
            Text(text, style = MaterialTheme.typography.bodyMedium, color = skin.textDim)
        }
    }
}

/**
 * Settings → SMS: Mosaik as the phone's SMS app, or not (Android's own choice, in its dialog;
 * given back in Android's default apps).
 */
@Composable
fun SmsAppRow() {
    val skin = LocalSkin.current
    val context = LocalContext.current
    var isDefault by remember { mutableStateOf(SmsBridge.isDefaultApp(context)) }
    val owner = androidx.compose.ui.platform.LocalLifecycleOwner.current
    androidx.compose.runtime.DisposableEffect(owner) {
        val o = androidx.lifecycle.LifecycleEventObserver { _, e -> if (e == androidx.lifecycle.Lifecycle.Event.ON_RESUME) isDefault = SmsBridge.isDefaultApp(context) }
        owner.lifecycle.addObserver(o)
        onDispose { owner.lifecycle.removeObserver(o) }
    }
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) {
        isDefault = SmsBridge.isDefaultApp(context)
        if (isDefault) SmsBridge.refresh(context)
    }
    IosGroupedCard {
        IosSettingsRow(
            title = tr("Use Mosaik as your SMS app"),
            subtitle = if (isDefault) tr("Mosaik receives, notifies and stores your SMS and MMS. To give it back, choose another SMS app in Android's default apps.")
            else tr("Mosaik then notifies your SMS, marks them read on the phone and can write to groups. Your SMS stay on the phone."),
            icon = Icons.Filled.PhoneAndroid,
            iconColor = AppleColors.iosGreen(skin.dark),
            valueText = if (isDefault) tr("On") else "",
            onClick = {
                if (isDefault) context.startActivity(SmsDefault.defaultAppsIntent().addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                else SmsDefault.requestIntent(context)?.let { ask.launch(it) }
            },
        )
    }
}
