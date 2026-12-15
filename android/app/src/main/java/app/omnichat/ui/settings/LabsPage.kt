package app.omnichat.ui.settings

import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Apps
import androidx.compose.material.icons.filled.PhoneAndroid
import androidx.compose.material.icons.filled.Restore
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import app.omnichat.Prefs
import app.omnichat.Repo
import app.omnichat.shown
import app.omnichat.tr
import app.omnichat.ui.AppleColors
import app.omnichat.ui.Banner
import app.omnichat.ui.IosInsetDivider
import app.omnichat.ui.LocalSkin
import kotlinx.coroutines.launch

/** An engine Labs feature the page knows how to explain (the engine's name, its row). */
private class Lab(val name: String, val title: String, val text: String, val icon: ImageVector)

private fun knownLabs() = listOf(
    Lab(
        "messenger_backup",
        tr("Restore Messenger chats with your PIN"),
        tr("At login, your Messenger PIN brings back older encrypted chats. Wrong tries may lock the backup."),
        Icons.Default.Restore,
    ),
    Lab(
        "instagram_native",
        tr("Log in to Instagram as its Android app"),
        tr("Your Instagram account runs the way Instagram's Android app does. For now only messages: reading them, and sending texts."),
        Icons.Default.PhoneAndroid,
    ),
)

/** Settings → Labs: features being tested, each with a switch. */
@Composable
internal fun LabsPage(repo: Repo, nav: SettingsNav) {
    val skin = LocalSkin.current
    val ctx = LocalContext.current
    val scope = rememberCoroutineScope()
    var experimental by remember { mutableStateOf(Prefs.experimentalNetworks(ctx)) }
    var labs by remember { mutableStateOf<Map<String, Boolean>>(emptyMap()) }
    LaunchedEffect(Unit) { labs = runCatching { repo.labs() }.getOrDefault(emptyMap()) }
    val engineLabs = knownLabs().filter { it.name in labs }

    SettingsPageFrame(pageTitle(SettingsPages.LABS), nav.back, backLabel = nav.backLabel.ifEmpty { tr("Settings") }) {
        item { SettingsFootnote(tr("Features being tested: they may not work perfectly.")) }
        settingsGroup(key = "labs") {
            SettingSwitch(
                title = tr("Experimental networks"),
                subtitle = tr("Show more networks (Discord, Slack, LINE, Teams…). They are less tested."),
                icon = Icons.Default.Apps,
                iconColor = AppleColors.iosPurple(skin.dark),
                checked = experimental,
            ) {
                experimental = it
                Prefs.setExperimentalNetworks(ctx, it)
            }
            engineLabs.forEach { lab ->
                IosInsetDivider()
                SettingSwitch(
                    title = lab.title,
                    subtitle = lab.text,
                    icon = lab.icon,
                    iconColor = AppleColors.iosBlue(skin.dark),
                    checked = labs[lab.name] == true,
                ) { on ->
                    scope.launch {
                        runCatching { repo.setLab(lab.name, on) }
                            .onSuccess { labs = labs + (lab.name to on) }
                            .onFailure { Banner.error(it.shown ?: tr("It didn't work")) }
                    }
                }
            }
        }
    }
}
