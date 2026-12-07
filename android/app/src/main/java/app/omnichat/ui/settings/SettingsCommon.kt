package app.omnichat.ui.settings

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.dp
import app.omnichat.tr
import app.omnichat.ui.AppleColors
import app.omnichat.ui.IosGroupedCard
import app.omnichat.ui.IosNavHeader
import app.omnichat.ui.IosSectionHeader
import app.omnichat.ui.IosSettingsRow
import app.omnichat.ui.IosSwitch
import app.omnichat.ui.LocalSkin
import app.omnichat.ui.Upsell
import app.omnichat.ui.lockedTier

/**
 * The settings: a short top-level list ([SettingsScreen]) whose entries open their own page
 * ([SettingsPageScreen]). Pages are named by these ids; a network's page is "net.<network>".
 */
object SettingsPages {
    const val NOTIFICATIONS = "notifications"
    /** The focus modes (a sub-page of Notifications & calls). */
    const val FOCUS = "focus"
    const val PRIVACY = "privacy"
    const val CHATS = "chats"
    const val MESSAGES = "messages"
    const val STORAGE = "storage"
    const val HELP = "help"
    /** The computers paired with this phone (they get its accounts). */
    const val DEVICES = "devices"
    /** The networks not connected yet, each opening its page. */
    const val MORE_NETWORKS = "networks"
    /** Features being tested, each with a switch. */
    const val LABS = "labs"

    fun network(id: String) = "net.$id"
    fun networkOf(page: String): String? = page.takeIf { it.startsWith("net.") }?.removePrefix("net.")
}

/**
 * Where the settings lead. Built by the activity for the screen it is shown on, so that each
 * screen opened from a page comes back to that page.
 */
class SettingsNav(
    val back: () -> Unit,
    val openPage: (String) -> Unit,
    val openAccounts: () -> Unit,
    val openProfile: (network: String, loginId: String) -> Unit,
    val openScheduled: () -> Unit,
    val openStarred: () -> Unit,
    val openAbout: () -> Unit,
    val openPremium: () -> Unit,
    val openShield: () -> Unit,
    val openFolders: () -> Unit,
    val openWork: () -> Unit,
    val openWelcome: () -> Unit,
    val openInvite: () -> Unit = {},
    /** The back button's label when the page was opened from elsewhere ("": Settings). */
    val backLabel: String = "",
)

/** A settings page: the back button to Settings, its title, then its groups. */
@Composable
internal fun SettingsPageFrame(
    title: String, back: () -> Unit, backLabel: String = tr("Settings"),
    listState: androidx.compose.foundation.lazy.LazyListState = androidx.compose.foundation.lazy.rememberLazyListState(),
    content: LazyListScope.() -> Unit,
) {
    val skin = LocalSkin.current
    Column(Modifier.fillMaxSize().background(AppleColors.groupedBg(skin.dark))) {
        IosNavHeader(title = title, backLabel = backLabel, onBack = back)
        LazyColumn(
            Modifier.fillMaxSize().padding(horizontal = 16.dp),
            state = listState,
            contentPadding = WindowInsets.navigationBars.asPaddingValues(),
        ) {
            content()
            item { Spacer(Modifier.height(32.dp)) }
        }
    }
}

/** One grouped card, with its header above and its explanation below (both optional). */
internal fun LazyListScope.settingsGroup(
    header: String = "",
    footer: String = "",
    key: String? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    item(key = key?.let { "$it.h" }) { if (header.isNotEmpty()) IosSectionHeader(header) else Spacer(Modifier.height(18.dp)) }
    item(key = key) { IosGroupedCard(content = content) }
    if (footer.isNotEmpty()) item(key = key?.let { "$it.f" }) { SettingsFootnote(footer) }
}

/** The small text under a group that says what it does. */
@Composable
internal fun SettingsFootnote(text: String) {
    Text(
        text,
        style = MaterialTheme.typography.bodySmall,
        color = LocalSkin.current.textDim,
        modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 6.dp),
    )
}

/**
 * A setting that is on or off: the whole row toggles it, as the switch does. One that needs a
 * plan the user lacks ([perk]) stays readable, carries its plan's tag, shows off (never a switch
 * that looks on but does nothing) and opens that feature's sheet when touched. One that can't be
 * used for another reason ([enabled] false) is dimmed and does nothing.
 */
@Composable
internal fun SettingSwitch(
    title: String,
    subtitle: String = "",
    icon: ImageVector? = null,
    iconColor: Color = LocalSkin.current.accent,
    checked: Boolean,
    enabled: Boolean = true,
    perk: Upsell.Perk? = null,
    leading: (@Composable () -> Unit)? = null,
    onChange: (Boolean) -> Unit,
) {
    val plan = perk?.let { lockedTier(it) } ?: 0
    fun touch(to: Boolean) = when {
        plan > 0 -> Upsell.ask(perk!!)
        enabled -> onChange(to)
        else -> Unit
    }
    Box(Modifier.alpha(if (enabled || plan > 0) 1f else 0.45f)) {
        IosSettingsRow(
            title = title,
            subtitle = subtitle,
            icon = icon,
            iconColor = iconColor,
            leading = leading,
            plan = plan,
            trailing = { IosSwitch(enabled && plan == 0 && checked, { touch(it) }) },
            onClick = { touch(!checked) },
        )
    }
}
