package app.omnichat.ui.settings

import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import app.omnichat.R
import app.omnichat.tr
import app.omnichat.ui.Banner
import app.omnichat.ui.LocalSkin

private enum class AppIcon(val bg: Int, val fg: Int) {
    Iris(R.drawable.ic_launcher_bg, R.drawable.ic_launcher_fg),
    Plum(R.drawable.ic_plum_bg, R.drawable.ic_plum_fg),
    Lagoon(R.drawable.ic_lagoon_bg, R.drawable.ic_lagoon_fg),
    Riviera(R.drawable.ic_riviera_bg, R.drawable.ic_riviera_fg),
    Sorbet(R.drawable.ic_sorbet_bg, R.drawable.ic_sorbet_fg),
    Classic(R.drawable.ic_classic_bg, R.drawable.ic_classic_fg);

    fun component(context: Context) = ComponentName(context.packageName, "app.omnichat.Launcher$name")

    fun active(context: Context) = when (context.packageManager.getComponentEnabledSetting(component(context))) {
        PackageManager.COMPONENT_ENABLED_STATE_DEFAULT -> this == Iris
        PackageManager.COMPONENT_ENABLED_STATE_ENABLED -> true
        else -> false
    }

    fun select(context: Context) {
        val pm = context.packageManager
        val flags = PackageManager.DONT_KILL_APP
        val states = entries.sortedByDescending { it == this }.map {
            it.component(context) to if (it == this) PackageManager.COMPONENT_ENABLED_STATE_ENABLED
            else PackageManager.COMPONENT_ENABLED_STATE_DISABLED
        }
        if (Build.VERSION.SDK_INT >= 33) {
            pm.setComponentEnabledSettings(states.map { (component, state) ->
                PackageManager.ComponentEnabledSetting(component, state, flags)
            })
        } else {
            // Keep one launcher available throughout, even if a device interrupts the change.
            states.forEach { (component, state) -> pm.setComponentEnabledSetting(component, state, flags) }
        }
    }
}

@Composable
internal fun AppIconPicker() {
    val context = LocalContext.current
    val skin = LocalSkin.current
    var selected by remember { mutableStateOf(AppIcon.entries.firstOrNull { it.active(context) } ?: AppIcon.Iris) }
    Column(Modifier.fillMaxWidth().padding(14.dp).selectableGroup(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(tr("App icon"), style = MaterialTheme.typography.titleSmall, color = skin.text)
        AppIcon.entries.chunked(3).forEach { icons ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                icons.forEach { icon ->
                    val active = selected == icon
                    val shape = RoundedCornerShape(14.dp)
                    Column(
                        Modifier.weight(1f).clip(shape)
                            .background(if (active) skin.accent.copy(alpha = 0.08f) else Color.Transparent)
                            .border(1.dp, if (active) skin.accent else Color.Transparent, shape)
                            .selectable(active, role = Role.RadioButton) {
                                if (!active) runCatching { icon.select(context) }
                                    .onSuccess { selected = icon }
                                    .onFailure { Banner.error(tr("It didn't work")) }
                            }.padding(vertical = 8.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Box(Modifier.size(50.dp).clip(shape)) {
                            Image(painterResource(icon.bg), null, Modifier.fillMaxSize())
                            Image(painterResource(icon.fg), null, Modifier.requiredSize(71.dp))
                        }
                        Spacer(Modifier.height(4.dp))
                        Text(tr(icon.name), style = MaterialTheme.typography.labelMedium, color = skin.text)
                    }
                }
            }
        }
        Text(tr("Android may take a moment to update your home screen. Themed icons use your system colours."),
            style = MaterialTheme.typography.bodySmall, color = skin.textDim)
    }
}
