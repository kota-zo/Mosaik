package app.omnichat.ui

import androidx.compose.animation.animateColorAsState
import app.omnichat.saidText
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.ui.text.withLink
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathMeasure
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.unit.dp
import app.omnichat.tr

/**
 * A sent message's state, drawn the way each app draws it, and animated from one state to
 * the next: the clock fades into a tick, the second tick draws itself in, the colour turns
 * blue when read (WhatsApp); Signal's circles fill in.
 */
@Composable
fun DeliveryMark(skinId: String, status: String, read: Boolean, dim: Color, readColor: Color, modifier: Modifier = Modifier) {
    val pending = status == "pending"
    val failed = status == "failed"
    val delivered = read || status == "delivered" || status == "read"
    val spec = tween<Float>(260, easing = FastOutSlowInEasing)
    val clock by animateFloatAsState(if (pending) 1f else 0f, spec, label = "clock")
    val first by animateFloatAsState(if (!pending && !failed) 1f else 0f, spec, label = "tick1")
    val second by animateFloatAsState(if (delivered) 1f else 0f, tween(300, delayMillis = 60, easing = FastOutSlowInEasing), label = "tick2")
    val filled by animateFloatAsState(if (read) 1f else 0f, spec, label = "read")
    val color by animateColorAsState(if (read && skinId != "signal") readColor else dim, tween(320), label = "tickColour")
    if (skinId == "signal") {
        SignalMark(clock, first, second, filled, dim, modifier.size(width = 18.dp, height = 12.dp))
        return
    }
    Canvas(modifier.size(width = 17.dp, height = 11.dp)) {
        val w = size.width
        val h = size.height
        val stroke = Stroke(width = 1.45.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round)
        if (clock > 0.01f) {
            // The clock of a message still on its way.
            val r = h * 0.45f
            val c = Offset(w * 0.42f, h * 0.5f)
            drawCircle(dim.copy(alpha = dim.alpha * clock), r, c, style = Stroke(1.2.dp.toPx()))
            drawLine(dim.copy(alpha = dim.alpha * clock), c, Offset(c.x, c.y - r * 0.6f), 1.2.dp.toPx(), StrokeCap.Round)
            drawLine(dim.copy(alpha = dim.alpha * clock), c, Offset(c.x + r * 0.45f, c.y), 1.2.dp.toPx(), StrokeCap.Round)
        }
        // Two ticks: the second (front) one draws in when delivered.
        val back = Path().apply { moveTo(w * 0.02f, h * 0.55f); lineTo(w * 0.27f, h * 0.92f); lineTo(w * 0.70f, h * 0.08f) }
        val front = Path().apply { moveTo(w * 0.40f, h * 0.80f); lineTo(w * 0.50f, h * 0.92f); lineTo(w * 0.98f, h * 0.08f) }
        drawPartial(back, first, color, stroke)
        drawPartial(front, second, color, stroke)
    }
}

/** Signal: a ring while sending, a ring with a tick once sent, two once delivered, filled once read. */
@Composable
private fun SignalMark(clock: Float, sent: Float, delivered: Float, read: Float, dim: Color, modifier: Modifier) {
    val angle = if (clock > 0.01f) {
        val spin = rememberInfiniteTransition(label = "signalSending")
        spin.animateFloat(0f, 360f, infiniteRepeatable(tween(1200, easing = LinearEasing)), label = "angle").value
    } else 0f
    Canvas(modifier) {
        val r = size.height * 0.42f
        val ring = Stroke(1.2.dp.toPx())
        val second = Offset(size.width - r - 1f, size.height / 2)
        val firstC = Offset(if (delivered > 0f) second.x - r * 1.1f * delivered else second.x, size.height / 2)
        if (clock > 0.01f) {
            // Sending: a dashed ring that turns.
            drawArc(dim.copy(alpha = dim.alpha * clock), angle, 270f, false, Offset(second.x - r, second.y - r), androidx.compose.ui.geometry.Size(r * 2, r * 2), style = ring)
        }
        if (sent > 0.01f) {
            listOfNotNull(if (delivered > 0.01f) firstC else null, second).forEach { c ->
                if (read > 0.01f) drawCircle(dim.copy(alpha = dim.alpha * read), r, c)
                drawCircle(dim.copy(alpha = dim.alpha * sent), r, c, style = ring)
            }
            val tickColor = if (read > 0.5f) Color.White else dim
            val p = Path().apply {
                moveTo(second.x - r * 0.45f, second.y)
                lineTo(second.x - r * 0.1f, second.y + r * 0.35f)
                lineTo(second.x + r * 0.45f, second.y - r * 0.3f)
            }
            drawPartial(p, sent, tickColor, Stroke(1.1.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}

private fun DrawScope.drawPartial(path: Path, fraction: Float, color: Color, stroke: Stroke) {
    if (fraction <= 0.01f) return
    if (fraction >= 0.99f) {
        drawPath(path, color, style = stroke)
        return
    }
    val m = PathMeasure().apply { setPath(path, false) }
    val part = Path()
    m.getSegment(0f, m.length * fraction, part, true)
    drawPath(part, color, style = stroke)
}

/**
 * WhatsApp's bubble: rounded, with a small pointed tail at the top corner on the sender's side.
 * The tail's width is always kept free on that side, so bubbles with and without one line up.
 */
class TailBubbleShape(private val mine: Boolean, private val radius: androidx.compose.ui.unit.Dp, private val tail: Boolean) : androidx.compose.ui.graphics.Shape {
    override fun createOutline(size: androidx.compose.ui.geometry.Size, layoutDirection: androidx.compose.ui.unit.LayoutDirection, density: androidx.compose.ui.unit.Density): androidx.compose.ui.graphics.Outline {
        val r = with(density) { radius.toPx() }
        val tw = with(density) { TAIL_WIDTH.toPx() }
        val left = if (mine) 0f else tw
        val right = if (mine) size.width - tw else size.width
        val cr = androidx.compose.ui.geometry.CornerRadius(r)
        val none = androidx.compose.ui.geometry.CornerRadius.Zero
        val body = Path().apply {
            addRoundRect(androidx.compose.ui.geometry.RoundRect(
                left, 0f, right, size.height,
                topLeftCornerRadius = if (!mine && tail) none else cr, topRightCornerRadius = if (mine && tail) none else cr,
                bottomRightCornerRadius = cr, bottomLeftCornerRadius = cr,
            ))
        }
        if (!tail) return androidx.compose.ui.graphics.Outline.Generic(body)
        val th = tw * 1.4f
        val small = with(density) { 1.5.dp.toPx() }
        val tip = Path().apply {
            // A triangle from the bubble's top corner out to the edge, its outer tip slightly rounded.
            if (mine) {
                moveTo(right - 1f, 0f); lineTo(size.width - small, 0f)
                quadraticTo(size.width, 0f, size.width - small, small)
                lineTo(right - 1f, th)
            } else {
                moveTo(left + 1f, 0f); lineTo(small, 0f)
                quadraticTo(0f, 0f, small, small)
                lineTo(left + 1f, th)
            }
            close()
        }
        return androidx.compose.ui.graphics.Outline.Generic(Path.combine(androidx.compose.ui.graphics.PathOperation.Union, body, tip))
    }

    companion object { val TAIL_WIDTH = 7.dp }
}

/**
 * Mosaik's own bubbles (the default look): rounded, joined within a block, and the last one of
 * a block ends in a small curved tail on its outer side, as on iOS.
 */
class SoftTailShape(private val mine: Boolean, private val radius: androidx.compose.ui.unit.Dp, private val first: Boolean, private val last: Boolean) : androidx.compose.ui.graphics.Shape {
    override fun createOutline(size: androidx.compose.ui.geometry.Size, layoutDirection: androidx.compose.ui.unit.LayoutDirection, density: androidx.compose.ui.unit.Density): androidx.compose.ui.graphics.Outline {
        val w = size.width
        val h = size.height
        val r = with(density) { radius.toPx() }.coerceAtMost(h / 2f)
        val joint = with(density) { 5.dp.toPx() }
        val tw = with(density) { TAIL_WIDTH.toPx() }
        // Drawn as if it were ours (tail on the right), then mirrored for theirs.
        val x = { v: Float -> if (mine) v else w - v }
        val right = w - tw
        val outerTop = if (first) r else joint
        val outerBottom = if (last) r else joint
        val cr = { v: Float -> androidx.compose.ui.geometry.CornerRadius(v) }
        val body = Path().apply {
            addRoundRect(androidx.compose.ui.geometry.RoundRect(
                if (mine) 0f else tw, 0f, if (mine) right else w, h,
                topLeftCornerRadius = cr(if (mine) r else outerTop), topRightCornerRadius = cr(if (mine) outerTop else r),
                bottomRightCornerRadius = cr(if (mine) outerBottom else r), bottomLeftCornerRadius = cr(if (mine) r else outerBottom),
            ))
        }
        if (!last) return androidx.compose.ui.graphics.Outline.Generic(body)
        val tail = Path().apply {
            moveTo(x(right - 1f), h - r)
            cubicTo(x(right - 1f), h - r * 0.3f, x(right + tw * 0.35f), h - 0.6f, x(w), h)
            cubicTo(x(right - tw * 0.2f), h + 0.4f, x(right - tw * 1.1f), h - 0.8f, x(right - tw * 1.9f), h - r * 0.32f)
            close()
        }
        return androidx.compose.ui.graphics.Outline.Generic(Path.combine(androidx.compose.ui.graphics.PathOperation.Union, body, tail))
    }

    companion object { val TAIL_WIDTH = 6.dp }
}

/** The other person is typing: a bubble with three dots that rise and fall in turn. */
@Composable
fun TypingBubble(bubble: Color, dot: Color, modifier: Modifier = Modifier, whatsapp: Boolean = false) {
    val t = rememberInfiniteTransition(label = "typing")
    val phase by t.animateFloat(0f, 1f, infiniteRepeatable(tween(1200, easing = LinearEasing), RepeatMode.Restart), label = "phase")
    val shape = if (whatsapp) TailBubbleShape(false, 10.dp, true) else RoundedCornerShape(18.dp)
    Row(
        modifier.clip(shape).background(bubble)
            .padding(start = if (whatsapp) 10.dp + TailBubbleShape.TAIL_WIDTH else 14.dp, end = if (whatsapp) 10.dp else 14.dp, top = if (whatsapp) 11.dp else 12.dp, bottom = if (whatsapp) 11.dp else 12.dp),
        horizontalArrangement = Arrangement.spacedBy(if (whatsapp) 3.dp else 5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        repeat(3) { i ->
            // Each dot rises for a third of the cycle, one after the other.
            val local = ((phase - i * 0.16f) % 1f + 1f) % 1f
            val lift = if (local < 0.35f) kotlin.math.sin(local / 0.35f * Math.PI).toFloat() else 0f
            Box(
                Modifier.size(if (whatsapp) 6.dp else 7.dp)
                    .graphicsLayer { translationY = -lift * (if (whatsapp) 2.dp else 4.dp).toPx(); alpha = 0.45f + 0.55f * lift }
                    .clip(CircleShape).background(dot),
            )
        }
    }
}

/**
 * A message's text as shown: markdown links "[label](url)" (as some networks send them)
 * become their label, and every web address is a link.
 */
fun messageText(msg: app.omnichat.Message, linkColor: Color, dark: Boolean = true, markers: Boolean = false): androidx.compose.ui.text.AnnotatedString =
    // A Snapchat message Mosaik can't decrypt yet: said in the app's language, in every style.
    if (msg.content.optJSONObject("com.omnichat.snap")?.optString("kind") == "encrypted")
        androidx.compose.ui.text.AnnotatedString(app.omnichat.tr("Encrypted for your phone. Open Snapchat on your phone, then reopen this chat to read it here."))
    // A text the engine wrote (a message Mosaik doesn't show yet, a notice, "Contact: Ana"): in
    // the app's language.
    else msg.saidText?.let { linkedText(it, linkColor) }
        ?: discordPills(msg, RichText.markEmojis(msg, formattedText(msg, linkColor, dark, markers)), dark)

/** The message's formatting (its HTML, or the markers of its plain text when `markers`), else
 *  its text with links. */
private fun formattedText(msg: app.omnichat.Message, linkColor: Color, dark: Boolean, markers: Boolean): androidx.compose.ui.text.AnnotatedString {
    val html = RichText.html(msg) ?: if (markers) RichText.markersToHtml(msg.body) else null
    if (html != null) return runCatching { RichText.linkify(RichText.fromHtml(RichText.localTimes(msg, html), linkColor, dark, msg.id), linkColor) }
        .getOrElse { linkedText(RichText.localTimes(msg, msg.body), linkColor) }
    return linkedText(RichText.localTimes(msg, msg.body), linkColor)
}

/** Discord: mentions (@person, @role in its colour, @everyone, #channel) as tinted pills. */
private fun discordPills(msg: app.omnichat.Message, text: androidx.compose.ui.text.AnnotatedString, dark: Boolean): androidx.compose.ui.text.AnnotatedString {
    val pills = msg.content.optJSONObject("com.omnichat.discord")?.optJSONArray("pills") ?: return text
    if (pills.length() == 0) return text
    val b = androidx.compose.ui.text.AnnotatedString.Builder(text)
    val plain = text.text
    for (i in 0 until pills.length()) {
        val p = pills.optJSONObject(i) ?: continue
        val t = p.optString("t").takeIf { it.length > 1 } ?: continue
        val role = p.optString("c").takeIf { it.startsWith("#") }?.let { runCatching { Color(android.graphics.Color.parseColor(it)) }.getOrNull() }
        val fg = role ?: if (dark) Color(0xFFC9CDFB) else Color(0xFF505CDC)
        val bg = (role ?: Color(0xFF5865F2)).copy(alpha = if (role != null) 0.12f else 0.3f)
        val style = androidx.compose.ui.text.SpanStyle(color = fg, background = bg, fontWeight = androidx.compose.ui.text.font.FontWeight.Medium)
        var at = plain.indexOf(t)
        while (at >= 0) {
            b.addStyle(style, at, at + t.length)
            at = plain.indexOf(t, at + t.length)
        }
    }
    return b.toAnnotatedString()
}

private fun linkedText(body: String, linkColor: Color): androidx.compose.ui.text.AnnotatedString {
    val md = Regex("""\[([^\]\n]+)]\((https?://[^)\s]+)\)""")
    val bare = Regex("""(?<![\w@/])((?:https?://|www\.)[^\s<>"]+[^\s<>".,;:!?)\]'])""")
    val style = androidx.compose.ui.text.SpanStyle(color = linkColor, textDecoration = androidx.compose.ui.text.style.TextDecoration.Underline)
    return androidx.compose.ui.text.buildAnnotatedString {
        var i = 0
        // First the markdown links, then bare addresses in the text between them.
        fun plain(text: String) {
            var j = 0
            for (m in bare.findAll(text)) {
                append(text.substring(j, m.range.first))
                val url = m.value.let { if (it.startsWith("www.")) "https://$it" else it }
                withLink(androidx.compose.ui.text.LinkAnnotation.Url(url, androidx.compose.ui.text.TextLinkStyles(style))) { append(m.value) }
                j = m.range.last + 1
            }
            append(text.substring(j))
        }
        for (m in md.findAll(body)) {
            plain(body.substring(i, m.range.first))
            val label = m.groupValues[1]
            val url = m.groupValues[2]
            withLink(androidx.compose.ui.text.LinkAnnotation.Url(url, androidx.compose.ui.text.TextLinkStyles(style))) {
                // "[https://x](https://x)": the address once.
                append(label)
            }
            i = m.range.last + 1
        }
        plain(body.substring(i))
    }
}

@Composable
fun LinkText(text: androidx.compose.ui.text.AnnotatedString, style: androidx.compose.ui.text.TextStyle, inline: Map<String, androidx.compose.foundation.text.InlineTextContent> = emptyMap()) {
    androidx.compose.material3.Text(text, style = style, inlineContent = inline)
}

/**
 * A text with its time and ticks at the end of the last line when they fit there, else on a
 * line of their own at the right, as in WhatsApp and Telegram.
 */
@Composable
fun TextWithMeta(text: androidx.compose.ui.text.AnnotatedString, style: androidx.compose.ui.text.TextStyle, inline: Map<String, androidx.compose.foundation.text.InlineTextContent> = emptyMap(), meta: @Composable () -> Unit) {
    // The lines are measured here, at the width given, each time: a layout kept from an earlier
    // pass (or an intrinsic one) could be narrower than the text drawn, and the bubble then cut
    // the ends of its lines.
    val measurer = androidx.compose.ui.text.rememberTextMeasurer(cacheSize = 4)
    androidx.compose.ui.layout.Layout(content = {
        androidx.compose.material3.Text(text, style = style, inlineContent = inline)
        Box { meta() }
    }) { measurables, constraints ->
        val t = measurables[0].measure(constraints)
        val m = measurables[1].measure(androidx.compose.ui.unit.Constraints())
        val tl = measurer.measure(text, style, constraints = androidx.compose.ui.unit.Constraints(maxWidth = constraints.maxWidth))
        val gap = 8.dp.roundToPx()
        // A little room for glyphs that reach past their advance (italics, emoji).
        val slack = 2.dp.roundToPx()
        val lastRight = kotlin.math.ceil(tl.getLineRight(tl.lineCount - 1)).toInt()
        // A wrapped text fills the whole width; the bubble follows its widest line instead.
        val widest = ((0 until tl.lineCount).maxOfOrNull { kotlin.math.ceil(tl.getLineRight(it)).toInt() } ?: t.width)
            .plus(slack).coerceAtMost(maxOf(t.width, constraints.maxWidth))
        val inline = lastRight + gap + m.width <= constraints.maxWidth
        val width = if (inline) maxOf(widest, lastRight + gap + m.width) else maxOf(widest, m.width)
        val height = if (inline) t.height else t.height + m.height
        layout(width.coerceIn(constraints.minWidth, constraints.maxWidth), height) {
            t.place(0, 0)
            m.place(width - m.width, height - m.height - if (inline) 1.dp.roundToPx() else 0)
        }
    }
}

/** Tap an emoji to react, or hold it / tap the count to see who reacted. */
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
fun ReactionPill(repo: app.omnichat.Repo, reactions: List<app.omnichat.Reaction>, skin: Skin, onReact: (String) -> Unit) {
    val total = reactions.sumOf { it.count }
    val details = androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(false) }
    val available = LocalShowMember.current != null && reactions.any { r -> r.senders.any { it.isNotBlank() } }
    if (details.value && available) ReactionMembers(repo, reactions) { details.value = false }
    val mineAny = reactions.any { it.mine }
    androidx.compose.material3.Surface(
        shape = RoundedCornerShape(50),
        color = if (skin.id == "telegram" && mineAny) skin.accent else skin.surfaceHigh,
        border = androidx.compose.foundation.BorderStroke(1.5.dp, skin.wallpaper),
        shadowElevation = if (skin.id == "whatsapp") 1.dp else 0.dp,
    ) {
        Row(Modifier.padding(horizontal = 6.dp, vertical = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            reactions.sortedByDescending { it.count }.take(3).forEach { r ->
                Box(
                    Modifier.clip(CircleShape)
                        .combinedClickable(
                            role = Role.Button,
                            onClickLabel = if (r.mine) tr("Remove") else tr("Add"),
                            onClick = { onReact(r.key) },
                            onLongClickLabel = if (available) tr("Reactions") else null,
                            onLongClick = if (available) ({ details.value = true }) else null,
                        )
                        .semantics { selected = r.mine }
                        .size(30.dp),
                    contentAlignment = Alignment.Center,
                ) { ReactionEmoji(repo, r.key, 16.dp, 14f) }
            }
            if (total > 1 || available) {
                val action = if (!available) Modifier else Modifier
                    .clickable(role = Role.Button, onClickLabel = tr("Reactions")) { details.value = true }
                    .widthIn(min = 40.dp).heightIn(min = 30.dp)
                Box(action.padding(horizontal = 4.dp), contentAlignment = Alignment.Center) {
                    androidx.compose.material3.Text(
                        "$total", style = androidx.compose.material3.MaterialTheme.typography.labelSmall,
                        color = if (skin.id == "telegram" && mineAny) skin.onAccent else skin.textDim,
                    )
                }
            }
        }
    }
}

/** A reaction's emoji. A custom Discord emoji (kept as "name:id") is drawn from Discord's
 *  CDN, or written ":name:" while it isn't there; never its raw key. */
@Composable
fun ReactionEmoji(repo: app.omnichat.Repo, key: String, size: androidx.compose.ui.unit.Dp, fontSp: Float) {
    val customId = key.substringAfterLast(':', "").takeIf { ':' in key && it.isNotEmpty() && it.all(Char::isDigit) }
    if (customId != null) {
        val shown = MediaImage(repo, "https://cdn.discordapp.com/emojis/$customId.webp?size=48", 64,
            Modifier.size(size).clearAndSetSemantics { contentDescription = key.substringBefore(':') },
            androidx.compose.ui.layout.ContentScale.Fit)
        if (!shown) androidx.compose.material3.Text(":${key.substringBefore(':')}:", fontSize = androidx.compose.ui.unit.TextUnit(fontSp * 0.8f, androidx.compose.ui.unit.TextUnitType.Sp), maxLines = 1, softWrap = false)
    } else {
        androidx.compose.material3.Text(key, fontSize = androidx.compose.ui.unit.TextUnit(fontSp, androidx.compose.ui.unit.TextUnitType.Sp), maxLines = 1, softWrap = false)
    }
}
