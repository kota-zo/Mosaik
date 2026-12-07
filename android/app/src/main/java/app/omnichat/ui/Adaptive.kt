package app.omnichat.ui

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.window.layout.FoldingFeature
import androidx.window.layout.WindowInfoTracker
import app.omnichat.tr

/**
 * The fold of a foldable phone (Galaxy Z Fold and Flip, Pixel Fold), in the window's pixels.
 * [vertical]: the fold runs top to bottom (a Fold opened like a book); [halfOpened]: the screen
 * is bent, not flat; [separating]: the system says content should not cross it.
 */
@Immutable
data class Hinge(
    val left: Int, val top: Int, val right: Int, val bottom: Int,
    val vertical: Boolean, val halfOpened: Boolean, val separating: Boolean,
)

/**
 * The window as the layouts see it: its size class (the Material breakpoints: compact width
 * under 600dp, medium under 840dp, expanded beyond; compact height under 480dp) and the fold.
 */
@Immutable
data class WindowLayout(val widthDp: Int, val heightDp: Int, val hinge: Hinge?) {
    /**
     * Room for a list with what it opens beside it: tablets and unfolded foldables (medium or
     * expanded width). Never a phone, even turned sideways (its height is then compact).
     */
    val large: Boolean get() = widthDp >= MEDIUM_WIDTH && heightDp >= MEDIUM_HEIGHT

    val expanded: Boolean get() = large && widthDp >= EXPANDED_WIDTH

    /** Opened like a book and bent (or a screen made of two): the panes meet at the fold. */
    val book: Boolean get() = hinge?.let { it.vertical && (it.halfOpened || it.separating) } == true

    /** Half opened and standing like a laptop: the top half shows, the bottom half holds the controls. */
    val tabletop: Boolean get() = hinge?.let { !it.vertical && it.halfOpened } == true

    /** Where the top half ends in tabletop posture (the fold's top edge), in dp; null otherwise. */
    fun tabletopSplit(density: Density): Pair<Dp, Dp>? {
        val h = hinge?.takeIf { tabletop } ?: return null
        return with(density) { h.top.toDp() to (h.bottom - h.top).coerceAtLeast(0).toDp() }
    }

    /**
     * The list pane's width and the gap after it when the window shows two panes, else null.
     * In book posture the list ends at the fold, so nothing sits on it.
     */
    fun panes(density: Density): Panes? {
        val width = widthDp.dp
        val h = hinge
        if (book && h != null) {
            val at = with(density) { h.left.toDp() }
            val gap = with(density) { (h.right - h.left).coerceAtLeast(0).toDp() }
            if (at >= MIN_PANE && width - at - gap >= MIN_PANE) return Panes(at, gap)
        }
        if (!large) return null
        val list = if (expanded) (width * 0.38f).coerceIn(340.dp, 520.dp) else (width * 0.42f).coerceIn(300.dp, 400.dp)
        return Panes(list, 0.dp)
    }

    private companion object {
        val MIN_PANE = 280.dp
        const val MEDIUM_WIDTH = 600
        const val EXPANDED_WIDTH = 840
        const val MEDIUM_HEIGHT = 480
    }
}

/** Two panes: the list's width, then the gap (the fold's width; 0 when flat). */
@Immutable
data class Panes(val list: Dp, val gap: Dp)

/** The window's layout for everything under the main screen (dialogs included); null in previews. */
val LocalWindowLayout = compositionLocalOf<WindowLayout?> { null }

/** The width of the list pane a screen is shown in, when it is the left one of two; else null. */
val LocalListPane = compositionLocalOf<Dp?> { null }

/** The chat open beside the list (two panes), so the list can mark its row; else null. */
val LocalOpenChat = compositionLocalOf<String?> { null }

/** The window's size and fold, kept up to date (turning, folding, resizing in multi-window). */
@Composable
fun rememberWindowLayout(): WindowLayout {
    val config = LocalConfiguration.current
    val hinge = rememberHinge()
    val w = config.screenWidthDp
    val h = config.screenHeightDp
    return remember(w, h, hinge) { WindowLayout(w, h, hinge) }
}

/** The fold as Android reports it (androidx.window), or null on a phone that doesn't fold. */
@Composable
fun rememberHinge(): Hinge? {
    val context = LocalContext.current
    val activity = remember(context) { context.findActivity() } ?: return null
    var hinge by remember { mutableStateOf<Hinge?>(null) }
    LaunchedEffect(activity) {
        runCatching {
            WindowInfoTracker.getOrCreate(activity).windowLayoutInfo(activity).collect { info ->
                hinge = info.displayFeatures.firstNotNullOfOrNull { it as? FoldingFeature }?.let { f ->
                    Hinge(
                        f.bounds.left, f.bounds.top, f.bounds.right, f.bounds.bottom,
                        vertical = f.orientation == FoldingFeature.Orientation.VERTICAL,
                        halfOpened = f.state == FoldingFeature.State.HALF_OPENED,
                        separating = f.isSeparating,
                    )
                }
            }
        }
    }
    return hinge
}

private tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}

/** The right pane when nothing is open in it yet. */
@Composable
fun EmptyDetail(settings: Boolean) {
    val dim = MaterialTheme.colorScheme.onSurfaceVariant
    Column(
        Modifier.fillMaxSize().padding(24.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(
            if (settings) Icons.Outlined.Settings else Icons.Outlined.ChatBubbleOutline,
            contentDescription = null, tint = dim.copy(alpha = 0.45f), modifier = Modifier.size(56.dp),
        )
        Spacer(Modifier.height(14.dp))
        Text(
            if (settings) tr("Choose a setting") else tr("Select a chat"),
            style = MaterialTheme.typography.titleMedium, color = dim, textAlign = TextAlign.Center,
        )
        if (!settings) Text(
            tr("Your conversations open here."),
            style = MaterialTheme.typography.bodyMedium, color = dim.copy(alpha = 0.7f), textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 4.dp),
        )
    }
}

/**
 * A page shown in a full-screen dialog: the whole screen on a phone, a centred card on a
 * tablet or an unfolded foldable (a tap beside it closes it).
 */
@Composable
fun AdaptiveDialogFrame(dismiss: () -> Unit, content: @Composable () -> Unit) {
    if (LocalWindowLayout.current?.large != true) {
        content()
    } else {
        Box(
            Modifier.fillMaxSize().pointerInput(Unit) { detectTapGestures { dismiss() } }.padding(32.dp),
            contentAlignment = Alignment.Center,
        ) {
            Box(
                Modifier.widthIn(max = 640.dp).fillMaxWidth().heightIn(max = 900.dp).fillMaxHeight()
                    .clip(RoundedCornerShape(28.dp))
                    // Taps on the card's empty parts stay on it.
                    .clickable(interactionSource = null, indication = null) {}
                    // Away from the screen's edges: no room to keep for the system bars.
                    .consumeWindowInsets(WindowInsets.systemBars.union(WindowInsets.displayCutout)),
            ) { content() }
        }
    }
}

/** A full-screen dialog whose page becomes a centred card on a large window ([AdaptiveDialogFrame]). */
@Composable
fun AdaptiveDialog(
    onDismissRequest: () -> Unit,
    properties: androidx.compose.ui.window.DialogProperties = androidx.compose.ui.window.DialogProperties(),
    content: @Composable () -> Unit,
) = androidx.compose.ui.window.Dialog(onDismissRequest, properties) { AdaptiveDialogFrame(onDismissRequest, content) }
