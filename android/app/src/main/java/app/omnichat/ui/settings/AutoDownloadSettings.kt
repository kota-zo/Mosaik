package app.omnichat.ui.settings

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.FlightTakeoff
import androidx.compose.material.icons.filled.SignalCellularAlt
import androidx.compose.material.icons.filled.Wifi
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import app.omnichat.AutoDownload
import app.omnichat.AutoDownload.Connection
import app.omnichat.AutoDownload.Kind
import app.omnichat.tr
import app.omnichat.ui.AppleColors
import app.omnichat.ui.IosInsetDivider
import app.omnichat.ui.IosSettingsRow
import app.omnichat.ui.LocalSkin
import app.omnichat.ui.MosaikSheet
import app.omnichat.ui.SheetButton
import app.omnichat.ui.SheetCard
import app.omnichat.ui.SheetText

/** A connection's row title, as WhatsApp words it. */
@Composable
internal fun connectionTitle(c: Connection) = when (c) {
    Connection.WIFI -> tr("When connected on Wi-Fi")
    Connection.ROAMING -> tr("When roaming")
    else -> tr("When using mobile data")
}

@Composable
private fun kindName(k: Kind) = when (k) {
    Kind.PHOTO -> tr("Photos")
    Kind.AUDIO -> tr("Audio")
    Kind.VIDEO -> tr("Videos")
    Kind.DOCUMENT -> tr("Documents")
    Kind.VOICE -> tr("Voice messages")
}

/** "No media", "All media", or the kinds chosen ("Photos, Videos"). */
@Composable
private fun summary(kinds: Set<Kind>): String = when {
    kinds.isEmpty() -> tr("No media")
    kinds.containsAll(AutoDownload.CHOOSABLE) -> tr("All media")
    else -> AutoDownload.CHOOSABLE.filter { it in kinds }.map { kindName(it) }.joinToString(", ")
}

/**
 * Settings, Storage & data: "Media auto-download", one row per connection (mobile data, Wi-Fi,
 * roaming), each opening the kinds of media that download by themselves on it.
 */
internal fun LazyListScope.autoDownloadGroup(open: (Connection) -> Unit) {
    settingsGroup(
        header = tr("Media auto-download"), key = "autodownload",
        footer = tr("Voice messages always download. Other media shows its size: a tap downloads it. With Android's Data Saver on, only voice messages download on mobile data."),
    ) {
        val ctx = LocalContext.current
        val skin = LocalSkin.current
        val ver = AutoDownload.version.intValue
        val choices = remember(ver) { AutoDownload.choices(ctx) }
        listOf(
            Triple(Connection.MOBILE, Icons.Default.SignalCellularAlt, AppleColors.iosGreen(skin.dark)),
            Triple(Connection.WIFI, Icons.Default.Wifi, AppleColors.iosBlue(skin.dark)),
            Triple(Connection.ROAMING, Icons.Default.FlightTakeoff, AppleColors.iosOrange(skin.dark)),
        ).forEachIndexed { i, (c, icon, color) ->
            if (i > 0) IosInsetDivider()
            IosSettingsRow(
                title = connectionTitle(c),
                subtitle = summary(choices.of(c)),
                icon = icon,
                iconColor = color,
                onClick = { open(c) },
            )
        }
    }
}

/** The kinds of media that download by themselves on [connection]: ticked or not, saved on Done. */
@Composable
internal fun AutoDownloadSheet(connection: Connection, close: () -> Unit) {
    val ctx = LocalContext.current
    val skin = LocalSkin.current
    var kinds by remember { mutableStateOf(AutoDownload.choices(ctx).of(connection)) }
    MosaikSheet(title = connectionTitle(connection), onDismiss = close) { sheet ->
        SheetText(tr("Media that downloads by itself on this connection."))
        SheetCard {
            Column {
                AutoDownload.CHOOSABLE.forEachIndexed { i, k ->
                    if (i > 0) IosInsetDivider()
                    IosSettingsRow(
                        title = kindName(k),
                        showChevron = false,
                        trailing = if (k in kinds) { { Icon(Icons.Default.Check, contentDescription = null, tint = skin.accent, modifier = Modifier.size(20.dp)) } } else null,
                        onClick = { kinds = if (k in kinds) kinds - k else kinds + k },
                    )
                }
            }
        }
        SheetButton(tr("Done"), onClick = { sheet.close { AutoDownload.set(ctx, connection, kinds) } })
    }
}
