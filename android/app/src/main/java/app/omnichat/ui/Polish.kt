package app.omnichat.ui

import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.HapticFeedbackConstants
import android.view.View
import android.widget.Toast
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ErrorOutline
import androidx.compose.material.icons.filled.Info
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextField
import androidx.compose.material3.TextFieldDefaults
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import app.omnichat.OmniApp
import app.omnichat.tr
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch

/*
 * Mosaik's shared interface pieces, in the style of the "Send later" sheet (SchedulePicker):
 * sheets that rise from the bottom on the grouped background, confirmation menus, the large title
 * that shrinks on scroll, the banner (with Undo) that replaces toasts, grey loading shapes, empty
 * states and light vibrations.
 */

// ───────────────────────────── Sheets ─────────────────────────────

/** Lets a sheet's content close it with its slide-down, then run [after]. */
class SheetControl internal constructor(private val hideThen: (() -> Unit) -> Unit) {
    fun close(after: () -> Unit = {}) = hideThen(after)
}

/**
 * A sheet that rises from the bottom, on the grouped background: a bold title and a round close
 * button at the top, then [content] (usually an [IosGroupedCard] of [IosSettingsRow]s).
 * [subtitle] is a dim line under the title ("" for none).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun MosaikSheet(
    title: String,
    onDismiss: () -> Unit,
    subtitle: String = "",
    content: @Composable ColumnScope.(SheetControl) -> Unit,
) {
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val control = remember {
        SheetControl { after ->
            scope.launch { state.hide() }.invokeOnCompletion { onDismiss(); after() }
        }
    }
    DisposableEffect(Unit) { Banner.overSheets++; onDispose { Banner.overSheets-- } }
    ModalBottomSheet(onDismissRequest = onDismiss, sheetState = state, containerColor = AppleColors.groupedBg(skin.dark)) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().imePadding().padding(bottom = 16.dp)) {
            if (title.isNotEmpty()) SheetTitle(title, subtitle) { control.close() }
            content(control)
        }
    }
}

/** The top of a sheet: bold title, round close button, optional dim line under it. */
@Composable
fun SheetTitle(title: String, subtitle: String = "", close: () -> Unit) {
    val skin = LocalSkin.current
    Row(Modifier.padding(start = 22.dp, end = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(title, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold, color = skin.text, modifier = Modifier.weight(1f))
        SheetCloseButton(close)
    }
    if (subtitle.isNotEmpty()) Text(
        subtitle, style = MaterialTheme.typography.bodyMedium, color = skin.textDim,
        modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 4.dp),
    )
}

/** The round grey ✕ at the top right of a sheet. */
@Composable
fun SheetCloseButton(close: () -> Unit) {
    val skin = LocalSkin.current
    Box(
        Modifier.size(32.dp).clip(CircleShape).background(AppleColors.cardSecondary(skin.dark)).clickable(onClick = close),
        contentAlignment = Alignment.Center,
    ) { Icon(Icons.Default.Close, contentDescription = tr("Cancel"), tint = skin.textDim, modifier = Modifier.size(18.dp)) }
}

/** A card of a sheet, inset like the settings' groups. */
@Composable
fun SheetCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) =
    IosGroupedCard(modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp), content = content)

/** A short explanation in a sheet, under its title or between its cards. */
@Composable
fun SheetText(text: String, modifier: Modifier = Modifier) = Text(
    text, style = MaterialTheme.typography.bodyMedium, color = LocalSkin.current.textDim,
    modifier = modifier.padding(start = 22.dp, end = 22.dp, top = 10.dp),
)

/**
 * The wide rounded button at the bottom of a sheet: filled in the accent colour, red when
 * [destructive], or plain on a card when not [primary].
 */
@Composable
fun SheetButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    destructive: Boolean = false,
    primary: Boolean = true,
    enabled: Boolean = true,
) {
    val skin = LocalSkin.current
    val haptics = rememberHaptics()
    val color = if (destructive) AppleColors.iosRed(skin.dark) else skin.accent
    Box(
        modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp)
            .padding(top = 12.dp)
            .height(50.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(if (primary) color else AppleColors.card(skin.dark))
            .alpha(if (enabled) 1f else 0.45f)
            .clickable(enabled = enabled) { haptics.tick(); onClick() },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyLarge,
            color = if (primary) Color.White else color, maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
    }
}

/**
 * A grave choice (delete, leave, sign out...): a menu from the bottom with the question, the
 * action in red at the bottom of its card, and Cancel apart below it.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ConfirmSheet(
    title: String,
    message: String = "",
    confirm: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
    destructive: Boolean = true,
    cancel: String = tr("Cancel"),
) {
    val skin = LocalSkin.current
    val scope = rememberCoroutineScope()
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val haptics = rememberHaptics()
    fun hide(after: () -> Unit) { scope.launch { state.hide() }.invokeOnCompletion { after() } }
    DisposableEffect(Unit) { Banner.overSheets++; onDispose { Banner.overSheets-- } }
    ModalBottomSheet(
        onDismissRequest = onDismiss, sheetState = state, containerColor = Color.Transparent,
        dragHandle = null, tonalElevation = 0.dp,
    ) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(horizontal = 10.dp, vertical = 8.dp)) {
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(16.dp)).background(AppleColors.card(skin.dark))) {
                Column(
                    Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 14.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text(title, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold, color = skin.textDim, textAlign = TextAlign.Center)
                    if (message.isNotEmpty()) Text(
                        message, style = MaterialTheme.typography.bodySmall, color = skin.textDim, textAlign = TextAlign.Center,
                        modifier = Modifier.padding(top = 4.dp),
                    )
                }
                Box(Modifier.fillMaxWidth().height(0.5.dp).background(AppleColors.separator(skin.dark)))
                Box(
                    Modifier.fillMaxWidth().height(56.dp).clickable {
                        haptics.confirm()
                        hide { onDismiss(); onConfirm() }
                    },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        confirm, style = MaterialTheme.typography.titleMedium,
                        color = if (destructive) AppleColors.iosRed(skin.dark) else skin.accent,
                    )
                }
            }
            Box(
                Modifier.padding(top = 8.dp).fillMaxWidth().height(56.dp).clip(RoundedCornerShape(16.dp))
                    .background(AppleColors.card(skin.dark)).clickable { hide(onDismiss) },
                contentAlignment = Alignment.Center,
            ) { Text(cancel, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = skin.accent) }
        }
    }
}

/**
 * A sheet asking for a line of text (a name, a link...): the field on a card, focused, and the
 * button under it, active once the text is acceptable ([valid]).
 */
@Composable
fun TextSheet(
    title: String,
    initial: String = "",
    placeholder: String = "",
    confirm: String = tr("Save"),
    message: String = "",
    keyboard: KeyboardType = KeyboardType.Text,
    singleLine: Boolean = true,
    valid: (String) -> Boolean = { it.isNotBlank() },
    onConfirm: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var text by remember { mutableStateOf(initial) }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { delay(150); runCatching { focus.requestFocus() } }
    MosaikSheet(title = title, onDismiss = onDismiss) { sheet ->
        if (message.isNotEmpty()) SheetText(message)
        SheetCard {
            SheetField(
                text, { text = it }, placeholder, Modifier.focusRequester(focus),
                keyboard = keyboard, singleLine = singleLine,
                onDone = { if (valid(text)) sheet.close { onConfirm(text) } },
            )
        }
        SheetButton(confirm, onClick = { sheet.close { onConfirm(text) } }, enabled = valid(text))
    }
}

/** A text field that sits flat on a sheet's card. */
@Composable
fun SheetField(
    value: String,
    onChange: (String) -> Unit,
    placeholder: String = "",
    modifier: Modifier = Modifier,
    keyboard: KeyboardType = KeyboardType.Text,
    singleLine: Boolean = true,
    onDone: (() -> Unit)? = null,
) {
    val skin = LocalSkin.current
    TextField(
        value = value,
        onValueChange = onChange,
        placeholder = { if (placeholder.isNotEmpty()) Text(placeholder, color = skin.textDim) },
        singleLine = singleLine,
        maxLines = if (singleLine) 1 else 6,
        keyboardOptions = KeyboardOptions(keyboardType = keyboard, imeAction = if (onDone != null && singleLine) ImeAction.Done else ImeAction.Default),
        keyboardActions = KeyboardActions(onDone = { onDone?.invoke() }),
        colors = TextFieldDefaults.colors(
            focusedContainerColor = Color.Transparent, unfocusedContainerColor = Color.Transparent,
            focusedIndicatorColor = Color.Transparent, unfocusedIndicatorColor = Color.Transparent,
            focusedTextColor = skin.text, unfocusedTextColor = skin.text, cursorColor = skin.accent,
        ),
        modifier = modifier.fillMaxWidth(),
    )
}

// ───────────────────────────── Large title ─────────────────────────────

/**
 * A page with the large bold title of the Settings, which gives way on scroll to the small title
 * in the bar at the top. [content] fills the list under the title; [trailing] sits at the top
 * right (an action). [grouped] puts the page on the grouped grey background (cards on it), else on
 * the skin's own background.
 */
@Composable
fun LargeTitlePage(
    title: String,
    back: (() -> Unit)?,
    backLabel: String = "",
    trailing: (@Composable () -> Unit)? = null,
    grouped: Boolean = true,
    listState: LazyListState = rememberLazyListState(),
    horizontalPadding: Dp = if (grouped) 16.dp else 0.dp,
    header: (@Composable () -> Unit)? = null,
    overlay: (@Composable androidx.compose.foundation.layout.BoxScope.() -> Unit)? = null,
    content: LazyListScope.() -> Unit,
) {
    val skin = LocalSkin.current
    val bg = if (grouped) AppleColors.groupedBg(skin.dark) else skin.background
    val collapsed by remember { derivedStateOf { listState.firstVisibleItemIndex > 0 || listState.firstVisibleItemScrollOffset > 60 } }
    val smallAlpha by androidx.compose.animation.core.animateFloatAsState(if (collapsed) 1f else 0f, tween(160), label = "smallTitle")
    Box(Modifier.fillMaxSize().background(bg)) {
        Column(Modifier.fillMaxSize()) {
            Box {
                IosNavHeader(title = "", backLabel = backLabel, onBack = back, trailing = trailing, containerColor = bg)
                Text(
                    title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold, color = skin.text,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.align(Alignment.BottomCenter).padding(horizontal = 84.dp).padding(bottom = 14.dp).alpha(smallAlpha),
                )
                if (smallAlpha > 0f) Box(
                    Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(0.5.dp)
                        .alpha(smallAlpha).background(AppleColors.separator(skin.dark)),
                )
            }
            header?.invoke()
            LazyColumn(
                Modifier.fillMaxSize().padding(horizontal = horizontalPadding),
                state = listState,
                contentPadding = WindowInsets.navigationBars.asPaddingValues(),
            ) {
                item(key = "large-title") {
                    Text(
                        title, style = MaterialTheme.typography.headlineLarge, fontWeight = FontWeight.Bold, color = skin.text,
                        modifier = Modifier.padding(start = if (grouped) 4.dp else 16.dp, end = 16.dp, bottom = 6.dp)
                            .alpha(1f - smallAlpha * 0.6f),
                    )
                }
                content()
                item(key = "large-title-end") { Spacer(Modifier.height(32.dp)) }
            }
        }
        overlay?.invoke(this)
    }
}

// ───────────────────────────── Empty states ─────────────────────────────

/** Nothing to show: an icon in a soft circle, one sentence and, when useful, one action. */
@Composable
fun EmptyState(
    icon: ImageVector,
    text: String,
    modifier: Modifier = Modifier,
    action: String = "",
    onAction: (() -> Unit)? = null,
) {
    val skin = LocalSkin.current
    Column(
        modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 48.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Box(
            Modifier.size(72.dp).clip(CircleShape).background(skin.accent.copy(alpha = 0.12f)),
            contentAlignment = Alignment.Center,
        ) { Icon(icon, contentDescription = null, tint = skin.accent, modifier = Modifier.size(34.dp)) }
        Text(
            text, style = MaterialTheme.typography.bodyLarge, color = skin.textDim, textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 16.dp).widthIn(max = 320.dp),
        )
        if (action.isNotEmpty() && onAction != null) Box(
            Modifier.padding(top = 18.dp).clip(CircleShape).background(skin.accent).clickable(onClick = onAction)
                .padding(horizontal = 20.dp, vertical = 10.dp),
        ) { Text(action, color = skin.onAccent, fontWeight = FontWeight.SemiBold) }
    }
}

// ───────────────────────────── Banner ─────────────────────────────

/**
 * Mosaik's banner, in place of Android's toasts: it slides down from the top with an icon, the
 * text and, for an action that can be taken back, an Undo button. Callable from anywhere, any
 * thread. With no screen of the app in front (a service, a call), a plain toast shows instead.
 */
object Banner {
    enum class Kind { INFO, DONE, ERROR }

    class Shown(val id: Long, val text: String, val kind: Kind, val icon: ImageVector?, val undo: (() -> Unit)?, val long: Boolean)

    internal val current = MutableStateFlow<Shown?>(null)
    @Volatile internal var hosts = 0
    /** Sheets open (their own windows, over the banner): a toast shows over them instead. */
    @Volatile internal var overSheets = 0
    /** The host shown last (a full-screen viewer's over the app's): only it vibrates. */
    internal val top = MutableStateFlow(0)
    private var hostIds = 0
    internal fun newHostId(): Int = synchronized(this) { ++hostIds }
    private var next = 0L

    /** Shows [text]; with [undo], an Undo button that runs it. [long] keeps it up longer. */
    fun show(text: String, kind: Kind = Kind.INFO, undo: (() -> Unit)? = null, long: Boolean = false, icon: ImageVector? = null) {
        if (text.isBlank()) return
        if (hosts <= 0 || overSheets > 0) {
            val ctx = OmniApp.instance
            Handler(Looper.getMainLooper()).post { Toast.makeText(ctx, text, if (long) Toast.LENGTH_LONG else Toast.LENGTH_SHORT).show() }
            return
        }
        synchronized(this) { next++ }
        current.value = Shown(next, text, kind, icon, undo, long)
    }

    fun done(text: String, undo: (() -> Unit)? = null) = show(text, Kind.DONE, undo)
    fun error(text: String) = show(text, Kind.ERROR, long = true)
    fun hide() { current.value = null }
}

/** Where the banner shows: placed once over the whole app (MainActivity). */
@Composable
fun BannerHost() {
    val skin = LocalSkin.current
    val haptics = rememberHaptics()
    // Counted only while the app is in front: behind it, toasts take over.
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle) {
        var counted = false
        fun sync() {
            val front = lifecycle.currentState.isAtLeast(androidx.lifecycle.Lifecycle.State.STARTED)
            if (front && !counted) { Banner.hosts++; counted = true }
            if (!front && counted) { Banner.hosts--; counted = false; Banner.hide() }
        }
        sync()
        val obs = androidx.lifecycle.LifecycleEventObserver { _, _ -> sync() }
        lifecycle.addObserver(obs)
        onDispose { lifecycle.removeObserver(obs); if (counted) Banner.hosts-- }
    }
    val me = remember { Banner.newHostId() }
    DisposableEffect(me) {
        val before = Banner.top.value
        Banner.top.value = me
        onDispose { if (Banner.top.value == me) Banner.top.value = before }
    }
    val shown by Banner.current.collectAsState()
    var last by remember { mutableStateOf<Banner.Shown?>(null) }
    if (shown != null) last = shown
    LaunchedEffect(shown?.id) {
        val s = shown ?: return@LaunchedEffect
        if (s.kind == Banner.Kind.ERROR && Banner.top.value == me) haptics.reject()
        delay(if (s.undo != null) 5_000 else if (s.long) 4_000 else 2_600)
        if (Banner.current.value?.id == s.id) Banner.hide()
    }
    Box(Modifier.fillMaxWidth().statusBarsPadding().padding(top = 6.dp), contentAlignment = Alignment.TopCenter) {
        AnimatedVisibility(
            visible = shown != null,
            enter = slideInVertically(spring(dampingRatio = 0.75f, stiffness = 500f)) { -it * 2 } + fadeIn(),
            exit = slideOutVertically(tween(180)) { -it * 2 } + fadeOut(tween(180)),
        ) {
            val s = last ?: return@AnimatedVisibility
            val tint = when (s.kind) {
                Banner.Kind.DONE -> AppleColors.iosGreen(skin.dark)
                Banner.Kind.ERROR -> AppleColors.iosRed(skin.dark)
                Banner.Kind.INFO -> skin.accent
            }
            val icon = s.icon ?: when (s.kind) {
                Banner.Kind.DONE -> Icons.Default.CheckCircle
                Banner.Kind.ERROR -> Icons.Default.ErrorOutline
                Banner.Kind.INFO -> Icons.Default.Info
            }
            LiquidGlassCapsule(
                Modifier.padding(horizontal = 16.dp).widthIn(max = 520.dp)
                    .pointerInput(s.id) { detectVerticalDragGestures { _, drag -> if (drag < -8f) Banner.hide() } }
                    .clickable { Banner.hide() },
            ) {
                Row(Modifier.padding(start = 14.dp, end = if (s.undo != null) 6.dp else 18.dp, top = 10.dp, bottom = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                    Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(22.dp))
                    Spacer(Modifier.width(10.dp))
                    Text(
                        s.text, color = skin.text, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium,
                        maxLines = 3, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                    )
                    val undo = s.undo
                    if (undo != null) {
                        Spacer(Modifier.width(8.dp))
                        Box(
                            Modifier.clip(CircleShape).background(skin.accent.copy(alpha = 0.14f))
                                .clickable { haptics.tick(); Banner.hide(); undo() }
                                .padding(horizontal = 14.dp, vertical = 7.dp),
                        ) { Text(tr("Undo"), color = skin.accent, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyMedium) }
                    }
                }
            }
        }
    }
}

// ───────────────────────────── Loading shapes ─────────────────────────────

/** A soft light that sweeps over grey shapes while their content loads. */
@Composable
fun Modifier.shimmer(): Modifier {
    val skin = LocalSkin.current
    val base = if (skin.dark) Color(0xFF2C2C2E) else Color(0xFFE5E5EA)
    val light = if (skin.dark) Color(0xFF3A3A3C) else Color(0xFFF2F2F7)
    val t = rememberInfiniteTransition(label = "shimmer")
    val x by t.animateFloat(-1f, 2f, infiniteRepeatable(tween(1_200, easing = LinearEasing), RepeatMode.Restart), label = "shimmerX")
    return drawWithContent {
        val w = size.width
        drawRect(
            Brush.linearGradient(
                listOf(base, light, base),
                start = Offset(w * x - w * 0.6f, 0f),
                end = Offset(w * x, size.height),
            ),
        )
    }
}

/** One grey shape of [width] × [height] (fraction of the line when [fraction] > 0). */
@Composable
fun SkeletonBox(modifier: Modifier = Modifier, height: Dp = 12.dp, width: Dp = Dp.Unspecified, fraction: Float = 0f, round: Boolean = false) {
    var m = modifier.height(height)
    m = when {
        fraction > 0f -> m.fillMaxWidth(fraction)
        width != Dp.Unspecified -> m.width(width)
        else -> m.fillMaxWidth()
    }
    Box(m.clip(if (round) CircleShape else RoundedCornerShape(6.dp)).shimmer())
}

/** The grey outline of a list of rows (a photo and two lines each), while the list loads. */
@Composable
fun SkeletonRows(rows: Int = 8, modifier: Modifier = Modifier, avatar: Dp = 52.dp) {
    Column(modifier.fillMaxWidth()) {
        repeat(rows) { i ->
            Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                if (avatar > 0.dp) {
                    SkeletonBox(Modifier.size(avatar), height = avatar, width = avatar, round = true)
                    Spacer(Modifier.width(12.dp))
                }
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    SkeletonBox(height = 13.dp, fraction = listOf(0.55f, 0.4f, 0.65f, 0.5f)[i % 4])
                    SkeletonBox(height = 11.dp, fraction = listOf(0.85f, 0.7f, 0.9f, 0.6f)[i % 4])
                }
            }
        }
    }
}

/** The grey outline of a grid of pictures (gallery, posts), [columns] across. */
@Composable
fun SkeletonGrid(columns: Int = 3, rows: Int = 4, modifier: Modifier = Modifier, gap: Dp = 2.dp) {
    BoxWithConstraints(modifier.fillMaxWidth()) {
        val side = (maxWidth - gap * (columns - 1)) / columns
        Column(verticalArrangement = Arrangement.spacedBy(gap)) {
            repeat(rows) {
                Row(horizontalArrangement = Arrangement.spacedBy(gap)) {
                    repeat(columns) { Box(Modifier.size(side).shimmer()) }
                }
            }
        }
    }
}

/** The grey outline of a profile: the photo, the name and a few lines. */
@Composable
fun SkeletonProfile(modifier: Modifier = Modifier) {
    Column(modifier.fillMaxWidth().padding(24.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        SkeletonBox(Modifier.size(96.dp), height = 96.dp, width = 96.dp, round = true)
        Spacer(Modifier.height(16.dp))
        SkeletonBox(height = 18.dp, width = 160.dp)
        Spacer(Modifier.height(10.dp))
        SkeletonBox(height = 12.dp, width = 220.dp)
        Spacer(Modifier.height(24.dp))
        SkeletonRows(rows = 3, avatar = 0.dp)
    }
}

// ───────────────────────────── Vibrations ─────────────────────────────

/**
 * Light vibrations, through the view so that they follow the phone's settings (touch feedback
 * off: nothing).
 */
class Haptics internal constructor(private val view: View) {
    private fun go(constant: Int) { view.performHapticFeedback(constant) }

    /** A light tick: a choice in a sheet, a button. */
    fun tick() = go(HapticFeedbackConstants.KEYBOARD_TAP)
    /** A message sent, an action confirmed. */
    fun confirm() = go(if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.KEYBOARD_TAP)
    /** Something refused or failed. */
    fun reject() = go(if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT else HapticFeedbackConstants.LONG_PRESS)
    /** A long press that opens a menu. */
    fun longPress() = go(HapticFeedbackConstants.LONG_PRESS)
    /** A switch turned on or off. */
    fun toggle(on: Boolean) = go(
        if (Build.VERSION.SDK_INT >= 34) (if (on) HapticFeedbackConstants.TOGGLE_ON else HapticFeedbackConstants.TOGGLE_OFF)
        else HapticFeedbackConstants.CLOCK_TICK,
    )
    /** A threshold crossed (pull to refresh, swipe to reply). */
    fun threshold() = go(if (Build.VERSION.SDK_INT >= 34) HapticFeedbackConstants.GESTURE_THRESHOLD_ACTIVATE else HapticFeedbackConstants.CLOCK_TICK)
}

@Composable
fun rememberHaptics(): Haptics {
    val view = LocalView.current
    return remember(view) { Haptics(view) }
}
