package app.omnichat.ui

import kotlinx.coroutines.launch
import androidx.compose.ui.node.DrawModifierNode
import androidx.compose.ui.node.DelegatableNode
import androidx.compose.ui.graphics.drawscope.ContentDrawScope
import androidx.compose.foundation.interaction.PressInteraction
import androidx.compose.foundation.interaction.InteractionSource
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.IndicationNodeFactory
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.Animatable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.Modifier
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp

/**
 * How one "app" looks inside Omnichat. The unified inbox ("All") has Omnichat's own look;
 * picking a network, or opening one of its chats, switches to that network's look: its
 * colours, bubble shapes and the way its chat list reads, so each feels like home. The
 * networks' artwork is not copied; only their small glyphs mark which network is which.
 */
data class Skin(
    val id: String,
    val dark: Boolean,
    val background: Color,
    val surface: Color,
    val surfaceHigh: Color, // search field, chips, received bubbles in some skins
    val text: Color,
    val textDim: Color,
    val accent: Color,
    val onAccent: Color,
    /** Our bubbles: one colour, or a gradient (Instagram). */
    val mine: List<Color>,
    val onMine: Color,
    val theirs: Color,
    val onTheirs: Color,
    val wallpaper: Color,
    val bubbleRadius: Dp,
    /** Bubbles with a small square corner on the sender's side (WhatsApp, Telegram). */
    val tail: Boolean,
    val readTick: Color,
    val badge: Color,
    val onBadge: Color,
    val list: ListStyle,
    val chat: ChatStyle = ChatStyle.BUBBLES,
) {
    val mineBrush: Brush get() = if (mine.size > 1) Brush.linearGradient(mine) else Brush.linearGradient(listOf(mine[0], mine[0]))
    val mineSolid: Color get() = mine.last()
}

/** How a chat row reads in the list. */
enum class ListStyle {
    /** Name and time on the first line, preview and unread count on the second. */
    CLASSIC,
    /** Instagram: "preview · 1 h" on the second line, a dot instead of a count. */
    INSTAGRAM,
    /**
     * Snapchat: a status line ("New Chat · 2 min", "Delivered · 15 min") instead of a preview;
     * in the chat, "ME" and the friend's name over the texts, a coloured bar beside them.
     */
    SNAPCHAT,
    /** Discord: left server rail + rounded sheet with DMs or collapsible server channels. */
    DISCORD,
}

/** How messages render inside a chat. */
enum class ChatStyle {
    BUBBLES,
    SNAPCHAT,
    DISCORD,
}

/** Snapchat's own colours: its chat blue, the red of "ME" and its yellow. */
val SnapBlue = Color(0xFF0EADFF)
val SnapRed = Color(0xFFF23C57)
val SnapYellow = Color(0xFFFFFC00)

val LocalSkin = compositionLocalOf { omnichatSkin(true) }

// A brighter accent for links on dark surfaces, a deeper tone for white message text.
data class AccentOption(val id: String, val label: String, val dark: Color, val light: Color)

val AccentOptions = listOf(
    AccentOption("blue", "Blue", Color(0xFF67B5FF), Color(0xFF095DBF)),
    AccentOption("iris", "Iris", Color(0xFFB9A7FF), Color(0xFF6042BC)),
    AccentOption("indigo", "Indigo", Color(0xFFA7A9FF), Color(0xFF504BC9)),
    AccentOption("purple", "Purple", Color(0xFFD89AFF), Color(0xFF8C36AD)),
    AccentOption("pink", "Pink", Color(0xFFFF8CA6), Color(0xFFB72155)),
    AccentOption("orange", "Orange", Color(0xFFFFB65E), Color(0xFFA04500)),
    AccentOption("green", "Green", Color(0xFF64DA96), Color(0xFF087043)),
    AccentOption("graphite", "Titanium", Color(0xFFA3B6DE), Color(0xFF465B83)),
)

fun accentColorFor(preset: String, dark: Boolean): Color {
    val opt = AccentOptions.firstOrNull { it.id == preset } ?: AccentOptions.first()
    return if (dark) opt.dark else opt.light
}

/** Cupertino Liquid Glass (Apple A) skin: true OLED black / crisp white, iOS elevated surfaces, Apple Blue accent. */
fun omnichatSkin(dark: Boolean, accentPreset: String = "blue"): Skin {
    val accent = accentColorFor(accentPreset, dark)
    return if (dark) Skin(
        "", true,
        background = Color(0xFF000000), surface = Color(0xFF191B22), surfaceHigh = Color(0xFF272A34),
        text = Color(0xFFFFFFFF), textDim = Color(0xFFB3B7C6),
        accent = accent, onAccent = Color(0xFF10121A),
        mine = listOf(accentColorFor(accentPreset, false)), onMine = Color.White,
        theirs = Color(0xFF242731), onTheirs = Color(0xFFFFFFFF), wallpaper = Color(0xFF000000),
        bubbleRadius = 19.dp, tail = true, readTick = accent,
        badge = accent, onBadge = Color(0xFF10121A), list = ListStyle.CLASSIC,
    ) else Skin(
        "", false,
        background = Color(0xFFFFFFFF), surface = Color(0xFFFFFFFF), surfaceHigh = Color(0xFFF2F2F7),
        text = Color(0xFF000000), textDim = Color(0xFF65656E),
        accent = accent, onAccent = Color.White,
        mine = listOf(accent), onMine = Color.White,
        theirs = Color(0xFFE9E9EB), onTheirs = Color(0xFF000000), wallpaper = Color(0xFFFFFFFF),
        bubbleRadius = 19.dp, tail = true, readTick = accent,
        badge = accent, onBadge = Color.White, list = ListStyle.CLASSIC,
    )
}

fun skinFor(network: String, dark: Boolean): Skin = when (network) {
    "whatsapp" -> if (dark) Skin(
        network, true,
        background = Color(0xFF0B141A), surface = Color(0xFF0B141A), surfaceHigh = Color(0xFF1F2C34),
        text = Color(0xFFE9EDEF), textDim = Color(0xFF8696A0),
        accent = Color(0xFF21C063), onAccent = Color(0xFF0B141A),
        mine = listOf(Color(0xFF134D37)), onMine = Color(0xFFE9EDEF),
        theirs = Color(0xFF1F2C34), onTheirs = Color(0xFFE9EDEF), wallpaper = Color(0xFF0B141A),
        bubbleRadius = 10.dp, tail = true, readTick = Color(0xFF53BDEB),
        badge = Color(0xFF21C063), onBadge = Color(0xFF0B141A), list = ListStyle.CLASSIC,
    ) else Skin(
        network, false,
        background = Color.White, surface = Color.White, surfaceHigh = Color(0xFFF0F2F5),
        text = Color(0xFF111B21), textDim = Color(0xFF667781),
        accent = Color(0xFF1DAA61), onAccent = Color.White,
        mine = listOf(Color(0xFFD9FDD3)), onMine = Color(0xFF111B21),
        theirs = Color.White, onTheirs = Color(0xFF111B21), wallpaper = Color(0xFFEFEAE2),
        bubbleRadius = 10.dp, tail = true, readTick = Color(0xFF53BDEB),
        badge = Color(0xFF25D366), onBadge = Color.White, list = ListStyle.CLASSIC,
    )
    "instagram" -> if (dark) Skin(
        network, true,
        background = Color.Black, surface = Color.Black, surfaceHigh = Color(0xFF262626),
        text = Color(0xFFF5F5F5), textDim = Color(0xFFA8A8A8),
        accent = Color(0xFF8C8CFF), onAccent = Color.White,
        mine = listOf(Color(0xFFA033FF), Color(0xFF5C5CFF), Color(0xFF3797F0)), onMine = Color.White,
        theirs = Color(0xFF262626), onTheirs = Color(0xFFF5F5F5), wallpaper = Color.Black,
        bubbleRadius = 22.dp, tail = false, readTick = Color(0xFFA8A8A8),
        badge = Color(0xFF3797F0), onBadge = Color.White, list = ListStyle.INSTAGRAM,
    ) else Skin(
        network, false,
        background = Color.White, surface = Color.White, surfaceHigh = Color(0xFFEFEFEF),
        text = Color(0xFF0C1014), textDim = Color(0xFF737373),
        accent = Color(0xFF5C5CFF), onAccent = Color.White,
        mine = listOf(Color(0xFFA033FF), Color(0xFF5C5CFF), Color(0xFF3797F0)), onMine = Color.White,
        theirs = Color(0xFFEFEFEF), onTheirs = Color(0xFF0C1014), wallpaper = Color.White,
        bubbleRadius = 22.dp, tail = false, readTick = Color(0xFF737373),
        badge = Color(0xFF3797F0), onBadge = Color.White, list = ListStyle.INSTAGRAM,
    )
    "telegram" -> if (dark) Skin(
        network, true,
        background = Color(0xFF181818), surface = Color(0xFF212121), surfaceHigh = Color(0xFF2C2C2C),
        text = Color.White, textDim = Color(0xFF9E9E9E),
        accent = Color(0xFF8774E1), onAccent = Color.White,
        mine = listOf(Color(0xFF8774E1)), onMine = Color.White,
        theirs = Color(0xFF212121), onTheirs = Color.White, wallpaper = Color(0xFF0F0F0F),
        bubbleRadius = 16.dp, tail = true, readTick = Color.White,
        badge = Color(0xFF8774E1), onBadge = Color.White, list = ListStyle.CLASSIC,
    ) else Skin(
        network, false,
        background = Color.White, surface = Color.White, surfaceHigh = Color(0xFFF1F1F4),
        text = Color.Black, textDim = Color(0xFF8D8E90),
        accent = Color(0xFF3390EC), onAccent = Color.White,
        mine = listOf(Color(0xFFE3FEE0)), onMine = Color.Black,
        theirs = Color.White, onTheirs = Color.Black, wallpaper = Color(0xFFA6C48A),
        bubbleRadius = 16.dp, tail = true, readTick = Color(0xFF4FAE4E),
        badge = Color(0xFF3390EC), onBadge = Color.White, list = ListStyle.CLASSIC,
    )
    "signal" -> if (dark) Skin(
        network, true,
        background = Color(0xFF1B1C1F), surface = Color(0xFF1B1C1F), surfaceHigh = Color(0xFF2E2F33),
        text = Color(0xFFE2E2E6), textDim = Color(0xFFA6A7AC),
        accent = Color(0xFF2C6BED), onAccent = Color.White,
        mine = listOf(Color(0xFF2C6BED)), onMine = Color.White,
        theirs = Color(0xFF303135), onTheirs = Color(0xFFE2E2E6), wallpaper = Color(0xFF121316),
        bubbleRadius = 18.dp, tail = false, readTick = Color(0xFFE2E2E6),
        badge = Color(0xFF2C6BED), onBadge = Color.White, list = ListStyle.CLASSIC,
    ) else Skin(
        network, false,
        background = Color.White, surface = Color.White, surfaceHigh = Color(0xFFF0F0F2),
        text = Color(0xFF1B1C1F), textDim = Color(0xFF5E5F66),
        accent = Color(0xFF2C6BED), onAccent = Color.White,
        mine = listOf(Color(0xFF2C6BED)), onMine = Color.White,
        theirs = Color(0xFFE9E9EB), onTheirs = Color(0xFF1B1C1F), wallpaper = Color.White,
        bubbleRadius = 18.dp, tail = false, readTick = Color.White,
        badge = Color(0xFF2C6BED), onBadge = Color.White, list = ListStyle.CLASSIC,
    )
    "snapchat" -> if (dark) Skin(
        network, true,
        background = Color.Black, surface = Color.Black, surfaceHigh = Color(0xFF1E1E1E),
        text = Color.White, textDim = Color(0xFFA5A5A5),
        accent = SnapYellow, onAccent = Color.Black,
        // Bubbles are not drawn on Snapchat: these colour the "ME" and friend labels and bars.
        mine = listOf(SnapRed), onMine = Color.White,
        theirs = SnapBlue, onTheirs = Color.White, wallpaper = Color.Black,
        bubbleRadius = 4.dp, tail = false, readTick = SnapBlue,
        badge = SnapRed, onBadge = Color.White, list = ListStyle.SNAPCHAT, chat = ChatStyle.SNAPCHAT,
    ) else Skin(
        network, false,
        background = Color.White, surface = Color.White, surfaceHigh = Color(0xFFF0F0F0),
        text = Color.Black, textDim = Color(0xFF7A7A7A),
        accent = SnapYellow, onAccent = Color.Black,
        mine = listOf(SnapRed), onMine = Color.White,
        theirs = SnapBlue, onTheirs = Color.White, wallpaper = Color.White,
        bubbleRadius = 4.dp, tail = false, readTick = SnapBlue,
        badge = SnapRed, onBadge = Color.White, list = ListStyle.SNAPCHAT, chat = ChatStyle.SNAPCHAT,
    )
    "discord" -> if (dark) Skin(
        network, true,
        background = Color(0xFF141519), surface = Color(0xFF1C1D22), surfaceHigh = Color(0xFF26272F),
        text = Color(0xFFF2F3F5), textDim = Color(0xFF949BA4),
        accent = Color(0xFF5865F2), onAccent = Color.White,
        mine = listOf(Color(0xFF5865F2)), onMine = Color.White,
        theirs = Color(0xFF26272F), onTheirs = Color(0xFFF2F3F5), wallpaper = Color(0xFF1C1D22),
        bubbleRadius = 14.dp, tail = false, readTick = Color(0xFF949BA4),
        badge = Color(0xFFF23F43), onBadge = Color.White, list = ListStyle.DISCORD, chat = ChatStyle.DISCORD,
    ) else Skin(
        network, false,
        background = Color(0xFFE3E5E8), surface = Color.White, surfaceHigh = Color(0xFFF2F3F5),
        text = Color(0xFF060607), textDim = Color(0xFF4E5058),
        accent = Color(0xFF5865F2), onAccent = Color.White,
        mine = listOf(Color(0xFF5865F2)), onMine = Color.White,
        theirs = Color(0xFFE3E5E8), onTheirs = Color(0xFF060607), wallpaper = Color.White,
        bubbleRadius = 14.dp, tail = false, readTick = Color(0xFF4E5058),
        badge = Color(0xFFF23F43), onBadge = Color.White, list = ListStyle.DISCORD, chat = ChatStyle.DISCORD,
    )
    "messenger" -> if (dark) Skin(
        network, true,
        background = Color.Black, surface = Color.Black, surfaceHigh = Color(0xFF303030),
        text = Color.White, textDim = Color(0xFFB0B3B8),
        accent = Color(0xFF0A7CFF), onAccent = Color.White,
        mine = listOf(Color(0xFFA334FA), Color(0xFF0695FF)), onMine = Color.White,
        theirs = Color(0xFF303030), onTheirs = Color.White, wallpaper = Color.Black,
        bubbleRadius = 20.dp, tail = false, readTick = Color(0xFFB0B3B8),
        badge = Color(0xFF0A7CFF), onBadge = Color.White, list = ListStyle.CLASSIC,
    ) else omnichatSkin(false).copy(id = network, accent = Color(0xFF0A7CFF), mine = listOf(Color(0xFFA334FA), Color(0xFF0695FF)), badge = Color(0xFF0A7CFF))
    else -> omnichatSkin(dark).copy(id = network)
}

/** Resolved dark/light state honoring the user's Theme setting ("system", "dark", "light"). */
@Composable
fun resolvedDarkTheme(): Boolean {
    val context = androidx.compose.ui.platform.LocalContext.current
    val ver = app.omnichat.Prefs.uiVersion.collectAsState().value
    val sysDark = isSystemInDarkTheme()
    val mode = remember(ver) { app.omnichat.Prefs.themeMode(context) }
    return when (mode) {
        "dark" -> true
        "light" -> false
        else -> sysDark
    }
}

/** Applies a skin to everything inside: Material colours and [LocalSkin], with smooth colour interpolation. */
@Composable
fun SkinTheme(network: String, content: @Composable () -> Unit) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val ver = app.omnichat.Prefs.uiVersion.collectAsState().value
    val dark = resolvedDarkTheme()
    val applyEverywhere = remember(ver) { app.omnichat.Prefs.applyMosaikEverywhere(context) }
    val accentPreset = remember(ver) { app.omnichat.Prefs.accentPreset(context) }
    val target = remember(network, dark, applyEverywhere, accentPreset) {
        if (network.isEmpty() || applyEverywhere) omnichatSkin(dark, accentPreset) else skinFor(network, dark)
    }
    // Colours change at once: animating them redrew every screen at each frame of the change
    // (the screens' own fades cover it).
    SkinTheme(target, content)
}

@Composable
fun SkinTheme(skin: Skin, content: @Composable () -> Unit) {
    val scheme = androidx.compose.runtime.remember(skin) { colorSchemeOf(skin) }
    CompositionLocalProvider(LocalSkin provides skin) {
        MaterialTheme(colorScheme = scheme, typography = MaterialTheme.typography) {
            // Mosaik's own look: touched things dim like on iOS, instead of Material's wave.
            if (skin.id.isEmpty()) CompositionLocalProvider(LocalIndication provides IosPress, content = content)
            else content()
        }
    }
}

/** iOS's touch: a light veil while the finger is down, fading when it lifts. No wave. */
private object IosPress : IndicationNodeFactory {
    override fun create(interactionSource: InteractionSource): DelegatableNode = Node(interactionSource)
    override fun equals(other: Any?) = other === this
    override fun hashCode() = 7

    private class Node(private val source: InteractionSource) : Modifier.Node(), DrawModifierNode {
        private val veil = Animatable(0f)
        override fun onAttach() {
            coroutineScope.launch {
                source.interactions.collect { i ->
                    when (i) {
                        is PressInteraction.Press -> launch { veil.animateTo(1f, tween(60)) }
                        is PressInteraction.Release, is PressInteraction.Cancel -> launch { veil.animateTo(0f, tween(260)) }
                        else -> Unit
                    }
                }
            }
        }
        override fun ContentDrawScope.draw() {
            drawContent()
            val v = veil.value
            if (v > 0f) drawRect(Color(0xFF8E8E93), alpha = 0.16f * v)
        }
    }
}

/** Material's colours for a skin (built once per skin, not on every recomposition). */
private fun colorSchemeOf(skin: Skin): androidx.compose.material3.ColorScheme {
    val base = if (skin.dark) darkColorScheme() else lightColorScheme()
    return base.copy(
        primary = skin.accent, onPrimary = skin.onAccent,
        secondary = skin.accent, onSecondary = skin.onAccent,
        primaryContainer = skin.mineSolid, onPrimaryContainer = skin.onMine,
        secondaryContainer = skin.surfaceHigh, onSecondaryContainer = skin.text,
        background = skin.background, onBackground = skin.text,
        surface = skin.surface, onSurface = skin.text,
        surfaceVariant = skin.surfaceHigh, onSurfaceVariant = skin.textDim,
        surfaceContainer = skin.surface, surfaceContainerHigh = skin.surfaceHigh,
        surfaceContainerHighest = skin.surfaceHigh, surfaceContainerLow = skin.surface,
        outline = skin.textDim, outlineVariant = skin.surfaceHigh,
    )
}

/**
 * An outlined button in the app's colour. Material's own became grey on a grey outline
 * (Material 3 Expressive), which reads as a disabled button on every card.
 */
@Composable
fun AccentOutlinedButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    content: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit,
) {
    val accent = MaterialTheme.colorScheme.primary
    androidx.compose.material3.OutlinedButton(
        onClick = onClick, modifier = modifier, enabled = enabled,
        colors = androidx.compose.material3.ButtonDefaults.outlinedButtonColors(contentColor = accent),
        border = androidx.compose.foundation.BorderStroke(1.dp, if (enabled) accent.copy(alpha = 0.55f) else MaterialTheme.colorScheme.outlineVariant),
        content = content,
    )
}
