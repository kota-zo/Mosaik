package app.omnichat.ui.settings

import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.PhotoCamera
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.omnichat.Prefs
import app.omnichat.tr
import app.omnichat.ui.AccentOptions
import app.omnichat.ui.AppleColors
import app.omnichat.ui.IosSegmentedControl
import app.omnichat.ui.LocalSkin

// The switches shown both in the setup pages (welcome, Snapchat's first connection) and in
// Settings: one definition each, so their labels and behaviour can't drift apart.

/** System, dark or light. */
@Composable
fun ThemeModePicker() {
    val context = LocalContext.current
    val uiVer by Prefs.uiVersion.collectAsState()
    val themeMode = remember(uiVer) { Prefs.themeMode(context) }
    val modes = listOf("system", "dark", "light")
    IosSegmentedControl(
        options = listOf(tr("System"), tr("Dark"), tr("Light")),
        selectedIndex = modes.indexOf(themeMode).coerceAtLeast(0),
        onSelect = { Prefs.setThemeMode(context, modes[it]) },
    )
}

/** The accent colours, as round swatches; the chosen one is ringed and ticked. */
@Composable
fun AccentPicker(swatch: Dp = 32.dp) {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val uiVer by Prefs.uiVersion.collectAsState()
    val accentPreset = remember(uiVer) { Prefs.accentPreset(context) }
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(swatch * 0.32f),
    ) {
        AccentOptions.forEach { opt ->
            val c = if (skin.dark) opt.dark else opt.light
            val sel = opt.id == accentPreset
            Box(
                Modifier.size(swatch)
                    .clip(CircleShape)
                    .background(c)
                    .then(if (sel) Modifier.border(swatch * 0.08f, skin.text, CircleShape) else Modifier)
                    .semantics { contentDescription = opt.label }
                    .selectable(selected = sel, role = Role.RadioButton) { Prefs.setAccentPreset(context, opt.id) },
                contentAlignment = Alignment.Center,
            ) {
                if (sel) Icon(Icons.Default.Check, contentDescription = null, tint = if (skin.dark) Color(0xFF10121A) else Color.White, modifier = Modifier.size(swatch / 2))
            }
        }
    }
}

/** Snapchat: Snaps in the "All" list (off by default). */
@Composable
fun SnapsInAllSwitch() {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val uiVer by Prefs.uiVersion.collectAsState()
    val on = remember(uiVer) { Prefs.showSnapsInAll(context) }
    SettingSwitch(
        title = tr("Show Snaps in All"),
        subtitle = tr("Hidden by default to keep your main inbox clean"),
        icon = Icons.Default.PhotoCamera,
        iconColor = AppleColors.iosOrange(skin.dark),
        checked = on,
    ) { Prefs.setShowSnapsInAll(context, it) }
}

/**
 * Snapchat: "New Snap" notifications. They need Snaps shown in All (a Snap off the home
 * screen isn't notified), which turning them on also does; the text says so while Snaps are off.
 */
@Composable
fun SnapNotificationsSwitch() {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val uiVer by Prefs.uiVersion.collectAsState()
    val on = remember(uiVer) { Prefs.notifSnaps(context) }
    val inAll = remember(uiVer) { Prefs.showSnapsInAll(context) }
    SettingSwitch(
        title = tr("Snap notifications"),
        subtitle = when {
            on -> tr("Shows \"New Snap\" when a Snap arrives")
            !inAll -> tr("Off while Snaps are hidden from All; turning this on shows them there too")
            else -> tr("Disabled for incoming Snaps")
        },
        icon = Icons.Default.Notifications,
        iconColor = AppleColors.iosYellow(skin.dark),
        checked = on,
    ) { Prefs.setNotifSnaps(context, it) }
}

/** Snapchat: notifications that say "New Chat" without the message, as Snapchat's own app does. */
@Composable
fun DiscreetSnapNotificationsSwitch() {
    val context = LocalContext.current
    val skin = LocalSkin.current
    val uiVer by Prefs.uiVersion.collectAsState()
    val on = remember(uiVer) { Prefs.notifStockPrivacy(context) }
    SettingSwitch(
        title = tr("Discreet notifications"),
        subtitle = if (on) tr("Snapchat shows \"New Chat\" without revealing message text") else tr("Show message preview in notifications"),
        icon = Icons.Default.Lock,
        iconColor = AppleColors.iosRed(skin.dark),
        checked = on,
    ) { Prefs.setNotifStockPrivacy(context, it) }
}
