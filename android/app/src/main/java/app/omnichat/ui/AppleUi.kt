package app.omnichat.ui

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * Apple A · Cupertino Liquid Glass visual tokens and reusable components.
 * Follows iOS 26 HIG proportions: insetGrouped lists, 0.5dp hairlines, vibrant 28dp icon
 * squircles, tactile iOS green switches, segmented controls and floating Liquid Glass capsules.
 */
object AppleColors {
    fun groupedBg(dark: Boolean) = if (dark) Color(0xFF000000) else Color(0xFFF2F2F7)
    fun card(dark: Boolean) = if (dark) Color(0xFF1C1C1E) else Color(0xFFFFFFFF)
    fun cardSecondary(dark: Boolean) = if (dark) Color(0xFF2C2C2E) else Color(0xFFE5E5EA)
    fun searchFill(dark: Boolean) = if (dark) Color(0x3D767680) else Color(0x1F767680)
    fun separator(dark: Boolean) = if (dark) Color(0x75545458) else Color(0x263C3C43)
    fun iosBlue(dark: Boolean) = if (dark) Color(0xFF0A84FF) else Color(0xFF007AFF)
    fun iosGreen(dark: Boolean) = if (dark) Color(0xFF30D158) else Color(0xFF34C759)
    fun iosRed(dark: Boolean) = if (dark) Color(0xFFFF453A) else Color(0xFFFF3B30)
    fun iosOrange(dark: Boolean) = if (dark) Color(0xFFFF9F0A) else Color(0xFFFF9500)
    fun iosPurple(dark: Boolean) = if (dark) Color(0xFFBF5AF2) else Color(0xFFAF52DE)
    fun iosIndigo(dark: Boolean) = if (dark) Color(0xFF5E5CE6) else Color(0xFF5856D6)
    fun iosPink(dark: Boolean) = if (dark) Color(0xFFFF375F) else Color(0xFFFF2D55)
    fun iosYellow(dark: Boolean) = if (dark) Color(0xFFFFD60A) else Color(0xFFFFCC00)
    fun glassFill(dark: Boolean) = if (dark) Color(0xD41E1E22) else Color(0xE8FFFFFF)
    fun glassBorder(dark: Boolean) = if (dark) Color(0x36FFFFFF) else Color(0x1F000000)
    fun glassHighlight(dark: Boolean) = if (dark) Color(0x22FFFFFF) else Color(0xCCFFFFFF)
}

/** Floating iOS 26 Liquid Glass capsule container with specular highlight border and soft elevation. */
@Composable
fun LiquidGlassCapsule(
    modifier: Modifier = Modifier,
    dark: Boolean = LocalSkin.current.dark,
    content: @Composable BoxScope.() -> Unit,
) {
    val shape = RoundedCornerShape(999.dp)
    Box(
        modifier = modifier
            .shadow(elevation = if (dark) 16.dp else 10.dp, shape = shape, ambientColor = Color.Black.copy(alpha = if (dark) 0.55f else 0.14f), spotColor = Color.Black.copy(alpha = if (dark) 0.55f else 0.14f))
            .clip(shape)
            .background(AppleColors.glassFill(dark))
            .background(
                Brush.verticalGradient(
                    listOf(AppleColors.glassHighlight(dark).copy(alpha = if (dark) 0.14f else 0.55f), Color.Transparent),
                ),
            )
            .border(0.75.dp, AppleColors.glassBorder(dark), shape),
        content = content,
    )
}

/** Detached circular Liquid Glass action button (iOS 26 compose / action style). */
@Composable
fun LiquidGlassCircleButton(
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    size: Dp = 54.dp,
    dark: Boolean = LocalSkin.current.dark,
    content: @Composable BoxScope.() -> Unit,
) {
    LiquidGlassCapsule(
        modifier = modifier.size(size).clickable(onClick = onClick),
        dark = dark,
    ) {
        Box(Modifier.matchParentSize(), contentAlignment = Alignment.Center, content = content)
    }
}

/** iOS insetGrouped rounded container card. */
@Composable
fun IosGroupedCard(
    modifier: Modifier = Modifier,
    dark: Boolean = LocalSkin.current.dark,
    cornerRadius: Dp = 16.dp,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(cornerRadius))
            .background(AppleColors.card(dark)),
        content = content,
    )
}

/** Crisp 0.5dp iOS hairline inset divider. */
@Composable
fun IosInsetDivider(
    startIndent: Dp = 56.dp,
    dark: Boolean = LocalSkin.current.dark,
) {
    Box(
        Modifier
            .fillMaxWidth()
            .padding(start = startIndent)
            .height(0.5.dp)
            .background(AppleColors.separator(dark)),
    )
}

/** Uppercase muted Apple grouped section title. */
@Composable
fun IosSectionHeader(
    text: String,
    modifier: Modifier = Modifier,
) {
    Text(
        text = text.uppercase(),
        style = MaterialTheme.typography.labelSmall,
        fontWeight = FontWeight.Medium,
        letterSpacing = 0.5.sp,
        color = LocalSkin.current.textDim,
        modifier = modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp, bottom = 6.dp),
    )
}

/** Vibrant 28dp rounded-square iOS Settings icon tile. */
@Composable
fun IosIconSquircle(
    icon: ImageVector,
    color: Color,
    modifier: Modifier = Modifier,
    size: Dp = 29.dp,
) {
    Box(
        modifier = modifier
            .size(size)
            .clip(RoundedCornerShape(7.5.dp))
            .background(color),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription = null, tint = Color.White, modifier = Modifier.size(size * 0.58f))
    }
}

/** Tactile Apple iOS green pill toggle switch. */
@Composable
fun IosSwitch(
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    dark: Boolean = LocalSkin.current.dark,
) {
    val trackColor by animateColorAsState(
        targetValue = if (checked) AppleColors.iosGreen(dark) else if (dark) Color(0xFF39393D) else Color(0xFFE9E9EB),
        animationSpec = tween(180),
        label = "iosSwitchTrack",
    )
    val thumbOffset by animateDpAsState(
        targetValue = if (checked) 20.dp else 0.dp,
        animationSpec = spring(dampingRatio = 0.78f, stiffness = 550f),
        label = "iosSwitchThumb",
    )
    val interaction = remember { MutableInteractionSource() }
    // A light vibration when it turns, by its own knob or by its whole row (not when first shown).
    val haptics = rememberHaptics()
    val first = remember { androidx.compose.runtime.mutableStateOf(true) }
    androidx.compose.runtime.LaunchedEffect(checked) { if (first.value) first.value = false else haptics.toggle(checked) }
    Box(
        modifier = modifier
            .width(48.dp)
            .height(28.dp)
            .clip(CircleShape)
            .background(trackColor)
            .clickable(interactionSource = interaction, indication = null) { onCheckedChange(!checked) }
            .padding(2.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        Box(
            Modifier
                .offset(x = thumbOffset)
                .size(24.dp)
                .shadow(2.dp, CircleShape)
                .clip(CircleShape)
                .background(Color.White),
        )
    }
}

/** Standard iOS insetGrouped row with icon squircle, title, subtitle, value/chevron or switch. */
@Composable
fun IosSettingsRow(
    title: String,
    subtitle: String = "",
    icon: ImageVector? = null,
    iconColor: Color = LocalSkin.current.accent,
    leading: (@Composable () -> Unit)? = null,
    valueText: String = "",
    plan: Int = 0,
    showChevron: Boolean = true,
    trailing: (@Composable () -> Unit)? = null,
    onClick: (() -> Unit)? = null,
    titleMaxLines: Int = Int.MAX_VALUE,
    subtitleMaxLines: Int = Int.MAX_VALUE,
    onLongClick: (() -> Unit)? = null,
) {
    val skin = LocalSkin.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .then(
                when {
                    onLongClick != null -> Modifier.combinedClickable(onClick = onClick ?: {}, onLongClick = onLongClick)
                    onClick != null -> Modifier.clickable(onClick = onClick)
                    else -> Modifier
                },
            )
            .padding(horizontal = 14.dp, vertical = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (leading != null) {
            leading()
            Spacer(Modifier.width(12.dp))
        } else if (icon != null) {
            IosIconSquircle(icon, iconColor)
            Spacer(Modifier.width(12.dp))
        }
        Column(Modifier.weight(1f).padding(end = 8.dp)) {
            Text(
                title,
                style = MaterialTheme.typography.bodyLarge,
                fontWeight = FontWeight.Normal,
                color = skin.text,
                maxLines = titleMaxLines,
                overflow = TextOverflow.Ellipsis,
            )
            if (subtitle.isNotEmpty()) {
                Text(
                    subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = skin.textDim,
                    maxLines = subtitleMaxLines,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(top = 1.dp),
                )
            }
        }
        // The plan the row needs (see PlanTag), always just before its control.
        if (plan > 0) PlanTag(plan, Modifier.padding(end = 6.dp))
        if (trailing != null) {
            Spacer(Modifier.width(8.dp))
            trailing()
        } else {
            if (valueText.isNotEmpty()) {
                Text(
                    valueText,
                    style = MaterialTheme.typography.bodyMedium,
                    color = skin.textDim,
                    maxLines = 1,
                    modifier = Modifier.padding(end = 4.dp),
                )
            }
            if (showChevron) {
                Icon(
                    Icons.AutoMirrored.Filled.KeyboardArrowRight,
                    contentDescription = null,
                    tint = skin.textDim.copy(alpha = 0.55f),
                    modifier = Modifier.size(20.dp),
                )
            }
        }
    }
}

/** Apple UISegmentedControl-style selector. */
@Composable
fun IosSegmentedControl(
    options: List<String>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    modifier: Modifier = Modifier,
    dark: Boolean = LocalSkin.current.dark,
) {
    val skin = LocalSkin.current
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(11.dp))
            .background(AppleColors.cardSecondary(dark))
            .padding(3.dp),
        horizontalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        options.forEachIndexed { idx, label ->
            val selected = idx == selectedIndex
            Box(
                modifier = Modifier
                    .weight(1f)
                    .then(
                        if (selected) Modifier.shadow(if (dark) 0.dp else 2.dp, RoundedCornerShape(8.5.dp))
                        else Modifier
                    )
                    .clip(RoundedCornerShape(8.5.dp))
                    .background(if (selected) AppleColors.card(dark) else Color.Transparent)
                    .clickable { onSelect(idx) }
                    .padding(vertical = 8.dp, horizontal = 6.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    label,
                    style = MaterialTheme.typography.labelLarge,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                    color = if (selected) skin.text else skin.textDim,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** Full-width crisp Apple rounded-14dp primary button. */
@Composable
fun IosPrimaryButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    loading: Boolean = false,
) {
    val skin = LocalSkin.current
    val bg = if (enabled) skin.accent else skin.accent.copy(alpha = 0.4f)
    Box(
        modifier = modifier
            .fillMaxWidth()
            .height(52.dp)
            .clip(RoundedCornerShape(14.dp))
            .background(bg)
            .clickable(enabled = enabled && !loading, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        if (loading) {
            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp, color = skin.onAccent)
        } else {
            Text(text, color = skin.onAccent, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
        }
    }
}

/** Clean Apple top bar with blue back button, centered title, and optional trailing content. */
@Composable
fun IosNavHeader(
    title: String,
    backLabel: String = "",
    onBack: (() -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
    containerColor: Color = Color.Transparent,
) {
    val skin = LocalSkin.current
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .background(containerColor)
            .statusBarsPadding()
            .height(50.dp)
            .padding(horizontal = 8.dp),
    ) {
        if (onBack != null) {
            Row(
                modifier = Modifier
                    .align(Alignment.CenterStart)
                    .clip(RoundedCornerShape(10.dp))
                    .clickable(onClick = onBack)
                    .padding(horizontal = 6.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = null, tint = skin.accent, modifier = Modifier.size(22.dp))
                // A long title keeps its place: the arrow alone then says back.
                if (backLabel.isNotEmpty() && title.length + 2 * backLabel.length < 34) {
                    Spacer(Modifier.width(2.dp))
                    Text(backLabel, color = skin.accent, style = MaterialTheme.typography.bodyLarge, fontWeight = FontWeight.Medium)
                }
            }
        }
        if (title.isNotEmpty()) {
            Text(
                title,
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
                color = skin.text,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.align(Alignment.Center).padding(horizontal = 84.dp),
            )
        }
        if (trailing != null) {
            Box(Modifier.align(Alignment.CenterEnd).padding(end = 6.dp)) { trailing() }
        }
    }
}

/** Green lock trust badge ("Local" / "Encrypted") used on high-trust login & privacy screens. */
@Composable
fun IosTrustBadge(
    label: String,
    modifier: Modifier = Modifier,
    dark: Boolean = LocalSkin.current.dark,
) {
    val green = AppleColors.iosGreen(dark)
    Row(
        modifier = modifier
            .clip(CircleShape)
            .background(green.copy(alpha = 0.14f))
            .padding(horizontal = 9.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Icon(Icons.Default.Lock, contentDescription = null, tint = green, modifier = Modifier.size(12.dp))
        Text(label, color = green, style = MaterialTheme.typography.labelSmall, fontWeight = FontWeight.SemiBold)
    }
}
