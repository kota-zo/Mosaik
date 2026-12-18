package app.omnichat.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.insert
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import app.omnichat.tr

/**
 * Formatted messages: the HTML of `formatted_body` (`org.matrix.custom.html`: bold, italic,
 * underline, strike, code, code blocks, links, quotes, spoilers, lists) as styled text, and
 * the markers WhatsApp writes in plain text (*bold* _italic_ ~strike~ `code` ```block```
 * ||spoiler||) read the same way. A spoiler stays hidden until tapped.
 */
object RichText {
    /** Spoilers revealed (message ID and the spoiler's place), for as long as the app runs. */
    val revealed = mutableStateMapOf<String, Boolean>()

    /** Each open chat's network, to know whose plain text carries markers. */
    val networks = java.util.concurrent.ConcurrentHashMap<String, String>()

    /** Whether a message's plain text is read for markers: WhatsApp's, and one's own on the
     *  networks that turn them into their formatting when sending (shown so before the echo). */
    fun markersIn(roomId: String, msg: app.omnichat.Message): Boolean {
        val net = networks[roomId].orEmpty()
        return net == "whatsapp" || (msg.mine && net in setOf("telegram", "discord", "signal"))
    }

    /** What a network formats, as the composer's bar offers it (none: no bar). */
    fun formatsOf(network: String): Set<String> = when (network) {
        "whatsapp" -> setOf("bold", "italic", "strike", "code", "block", "quote", "bullets", "numbers")
        "telegram" -> setOf("bold", "italic", "strike", "code", "block", "quote", "spoiler", "link")
        "discord" -> setOf("bold", "italic", "strike", "code", "block", "quote", "spoiler", "link", "bullets", "numbers")
        "signal" -> setOf("bold", "italic", "strike", "code", "spoiler")
        else -> emptySet()
    }

    private const val CODE_BG_DARK = 0x33FFFFFF
    private const val CODE_BG_LIGHT = 0x1A000000

    fun html(msg: app.omnichat.Message): String? =
        msg.content.optString("formatted_body").takeIf { it.isNotEmpty() && msg.content.optString("format") == "org.matrix.custom.html" }

    /** The HTML of a message as styled text. */
    fun fromHtml(html: String, linkColor: Color, dark: Boolean, key: String): AnnotatedString {
        val b = AnnotatedString.Builder()
        val codeBg = Color(if (dark) CODE_BG_DARK else CODE_BG_LIGHT)
        val quoteBar = SpanStyle(color = linkColor.copy(alpha = 0.6f), fontWeight = FontWeight.Bold)
        val linkStyle = TextLinkStyles(SpanStyle(color = linkColor, textDecoration = TextDecoration.Underline))
        // Open elements: the tag, how many styles it pushed, where it began.
        data class Open(val tag: String, val pushes: Int, val start: Int, val n: Int = 0)
        val stack = ArrayList<Open>()
        val lists = ArrayList<IntArray>() // [ordered 0/1, next number]
        var quotes = 0
        var pre = 0
        var spoilers = 0
        var skip = 0 // inside <mx-reply> (a reply's fallback, shown apart)
        fun atLineStart() = b.length == 0 || b.toAnnotatedString().text.endsWith('\n')
        fun bar() { if (quotes > 0) { b.pushStyle(quoteBar); b.append("▍ ".repeat(quotes)); b.pop() } }
        fun newline() { b.append('\n'); bar() }
        fun ensureLine() { if (!atLineStart()) newline() else if (b.length > 0 || quotes > 0) Unit }
        fun text(t: String) {
            if (skip > 0 || t.isEmpty()) return
            if (pre > 0) { t.split('\n').forEachIndexed { i, line -> if (i > 0) newline(); b.append(line) }; return }
            // Outside code blocks, HTML's whitespace (line breaks in the source) is a space.
            b.append(t.replace(Regex("[\\r\\n\\t]+"), " "))
        }
        var i = 0
        val n = html.length
        while (i < n) {
            val c = html[i]
            if (c == '<') {
                val end = html.indexOf('>', i)
                if (end < 0) { text(decode(html.substring(i))); break }
                val raw = html.substring(i + 1, end).trim()
                i = end + 1
                if (raw.startsWith("!")) continue
                val closing = raw.startsWith("/")
                val body = raw.removePrefix("/").removeSuffix("/").trim()
                val tag = body.substringBefore(' ').lowercase()
                val attrs = body.substringAfter(' ', "")
                if (tag == "mx-reply") { skip += if (closing) -1 else 1; if (skip < 0) skip = 0; continue }
                if (skip > 0) continue
                if (closing) {
                    val at = stack.indexOfLast { it.tag == tag }
                    if (at < 0) continue
                    // Close what is still open inside it too.
                    while (stack.size > at) {
                        val o = stack.removeAt(stack.size - 1)
                        repeat(o.pushes) { b.pop() }
                        when (o.tag) {
                            "blockquote" -> { quotes--; if (!atLineStart()) b.append('\n') }
                            "pre" -> { pre--; if (!atLineStart()) b.append('\n') }
                            "ul", "ol" -> { if (lists.isNotEmpty()) lists.removeAt(lists.size - 1) }
                            "p", "div", "h1", "h2", "h3", "h4", "h5", "h6", "li" -> if (!atLineStart()) newline()
                            "span" -> if (o.n == 1) {
                                spoilers--
                                val id = "$key#${o.start}"
                                val shown = revealed[id] == true
                                val endAt = b.length
                                if (endAt > o.start) {
                                    b.addStyle(
                                        if (shown) SpanStyle(background = codeBg)
                                        else SpanStyle(color = Color.Transparent, background = if (dark) Color(0xFF4E5058) else Color(0xFFB5BAC1)),
                                        o.start, endAt,
                                    )
                                    b.addLink(LinkAnnotation.Clickable("spoiler") { revealed[id] = !shown }, o.start, endAt)
                                }
                            }
                        }
                    }
                    continue
                }
                when (tag) {
                    "br" -> { if (pre > 0) newline() else newline() }
                    "b", "strong" -> { b.pushStyle(SpanStyle(fontWeight = FontWeight.Bold)); stack.add(Open(tag, 1, b.length)) }
                    "i", "em" -> { b.pushStyle(SpanStyle(fontStyle = FontStyle.Italic)); stack.add(Open(tag, 1, b.length)) }
                    "u", "ins" -> { b.pushStyle(SpanStyle(textDecoration = TextDecoration.Underline)); stack.add(Open(tag, 1, b.length)) }
                    "s", "del", "strike" -> { b.pushStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)); stack.add(Open(tag, 1, b.length)) }
                    "code" -> {
                        if (pre > 0) stack.add(Open(tag, 0, b.length))
                        else { b.pushStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = codeBg)); stack.add(Open(tag, 1, b.length)) }
                    }
                    "pre" -> {
                        ensureLine()
                        pre++
                        b.pushStyle(SpanStyle(fontFamily = FontFamily.Monospace, background = codeBg))
                        stack.add(Open(tag, 1, b.length))
                    }
                    "a" -> {
                        val href = attr(attrs, "href")
                        if (href != null && (href.startsWith("https://") || href.startsWith("http://") || href.startsWith("mailto:"))) {
                            b.pushLink(LinkAnnotation.Url(href, linkStyle)); stack.add(Open(tag, 1, b.length))
                        } else stack.add(Open(tag, 0, b.length))
                    }
                    "span" -> {
                        val spoiler = Regex("(^|\\s)data-mx-spoiler").containsMatchIn(attrs)
                        if (spoiler) spoilers++
                        stack.add(Open(tag, 0, b.length, if (spoiler) 1 else 0))
                    }
                    "blockquote" -> {
                        ensureLine()
                        quotes++
                        bar()
                        b.pushStyle(SpanStyle(color = Color.Unspecified))
                        stack.add(Open(tag, 1, b.length))
                    }
                    "ul", "ol" -> {
                        ensureLine()
                        val start = attr(attrs, "start")?.toIntOrNull() ?: 1
                        lists.add(intArrayOf(if (tag == "ol") 1 else 0, start))
                        stack.add(Open(tag, 0, b.length))
                    }
                    "li" -> {
                        ensureLine()
                        val l = lists.lastOrNull()
                        val depth = (lists.size - 1).coerceAtLeast(0)
                        b.append("    ".repeat(depth))
                        if (l != null && l[0] == 1) { b.append("${l[1]}. "); l[1]++ } else b.append("• ")
                        stack.add(Open(tag, 0, b.length))
                    }
                    "p", "div" -> { ensureLine(); stack.add(Open(tag, 0, b.length)) }
                    "h1", "h2", "h3", "h4", "h5", "h6" -> { ensureLine(); b.pushStyle(SpanStyle(fontWeight = FontWeight.Bold)); stack.add(Open(tag, 1, b.length)) }
                    "img" -> text(attr(attrs, "alt") ?: "")
                    else -> {}
                }
                continue
            }
            val next = html.indexOf('<', i).let { if (it < 0) n else it }
            text(decode(html.substring(i, next)))
            i = next
        }
        while (stack.isNotEmpty()) { val o = stack.removeAt(stack.size - 1); repeat(o.pushes) { b.pop() } }
        // No empty last line (a block's end).
        var out = b.toAnnotatedString()
        while (out.text.endsWith('\n')) out = out.subSequence(0, out.length - 1)
        return out
    }

    private fun attr(attrs: String, name: String): String? =
        Regex("(?:^|\\s)$name\\s*=\\s*(\"([^\"]*)\"|'([^']*)'|([^\\s>]+))").find(attrs)?.let { m ->
            decode(m.groupValues[2].ifEmpty { m.groupValues[3].ifEmpty { m.groupValues[4] } })
        }

    private val named = mapOf("amp" to "&", "lt" to "<", "gt" to ">", "quot" to "\"", "apos" to "'", "nbsp" to "\u00A0", "#39" to "'")

    fun decode(s: String): String {
        if ('&' !in s) return s
        val out = StringBuilder(s.length)
        var i = 0
        while (i < s.length) {
            val c = s[i]
            if (c == '&') {
                val semi = s.indexOf(';', i)
                if (semi in (i + 2)..(i + 10)) {
                    val name = s.substring(i + 1, semi)
                    val v = named[name] ?: when {
                        name.startsWith("#x") || name.startsWith("#X") -> name.substring(2).toIntOrNull(16)?.let { String(Character.toChars(it)) }
                        name.startsWith("#") -> name.substring(1).toIntOrNull()?.let { String(Character.toChars(it)) }
                        else -> null
                    }
                    if (v != null) { out.append(v); i = semi + 1; continue }
                }
            }
            out.append(c)
            i++
        }
        return out.toString()
    }

    private fun esc(s: String) = s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;").replace("\"", "&quot;")

    /** Plain text with markers as HTML (null when it has none): the same rules as the
     *  engine's (richtext.rs). */
    fun markersToHtml(text: String): String? {
        if (text.none { it in "*_~`|>[-." }) return null
        val out = StringBuilder()
        var rest = text
        var any = false
        // Code blocks first: they can span lines.
        while (true) {
            val open = rest.indexOf("```")
            if (open < 0) break
            val close = rest.indexOf("```", open + 3)
            if (close < 0) break
            val inner = rest.substring(open + 3, close)
            if (inner.isBlank()) break
            out.append(lines(rest.substring(0, open)))
            out.append("<pre><code>").append(esc(inner.removePrefix("\n").removeSuffix("\n"))).append("</code></pre>")
            any = true
            rest = rest.substring(close + 3).removePrefix("\n")
        }
        out.append(lines(rest))
        val html = out.toString()
        return if (any || html != esc(text).replace("\n", "<br>")) html else null
    }

    private fun lines(s: String): String {
        if (s.isEmpty()) return ""
        val ls = s.split('\n')
        val out = StringBuilder()
        var i = 0
        while (i < ls.size) {
            // "- x" and "1. x" lines: a list (the same rules as the engine's markers).
            val first = listItem(ls[i])
            if (first != null) {
                val numbered = first.first != null
                out.append(if (numbered) (if (first.first == 1) "<ol>" else "<ol start=\"${first.first}\">") else "<ul>")
                while (i < ls.size) {
                    val it = listItem(ls[i]) ?: break
                    if ((it.first != null) != numbered) break
                    out.append("<li>").append(inline(it.second)).append("</li>")
                    i++
                }
                out.append(if (numbered) "</ol>" else "</ul>")
                continue
            }
            if (ls[i].startsWith("> ") || ls[i] == ">") {
                out.append("<blockquote>")
                var first = true
                while (i < ls.size && (ls[i].startsWith("> ") || ls[i] == ">")) {
                    if (!first) out.append("<br>")
                    out.append(inline(ls[i].drop(2)))
                    first = false
                    i++
                }
                out.append("</blockquote>")
                continue
            }
            out.append(inline(ls[i]))
            if (i < ls.size - 1) out.append("<br>")
            i++
        }
        return out.toString()
    }

    /** "- x" or "3. x" at a line's start: (its number or null, the item). */
    private fun listItem(line: String): Pair<Int?, String>? {
        if (line.startsWith("- ") && line.length > 2 && line.substring(2).isNotBlank()) return null to line.substring(2)
        val digits = line.takeWhile { it.isDigit() }
        if (digits.length in 1..9 && line.startsWith("$digits. ") && line.length > digits.length + 2) return digits.toInt() to line.substring(digits.length + 2)
        return null
    }

    /** "[label](https://…)" at `k`: the label, the address and where it ends. */
    private fun linkAt(s: String, k: Int): Triple<String, String, Int>? {
        if (s[k] != '[') return null
        val close = s.indexOf("](", k)
        if (close < 0) return null
        val label = s.substring(k + 1, close)
        if (label.isBlank() || label.any { it == '[' || it == ']' || it == '\n' }) return null
        val end = s.indexOf(')', close + 2)
        if (end < 0) return null
        val url = s.substring(close + 2, end)
        val lower = url.lowercase()
        if (!(lower.startsWith("https://") || lower.startsWith("http://")) || url.length <= 8 || url.any { it == ' ' || it == '(' }) return null
        return Triple(label, url, end + 1)
    }

    private fun inline(s: String): String {
        val out = StringBuilder()
        var k = 0
        while (k < s.length) {
            val c = s[k]
            val prev = if (k > 0) s[k - 1] else null
            val link = linkAt(s, k)
            if (link != null) {
                out.append("<a href=\"").append(esc(link.second)).append("\">").append(inline(link.first)).append("</a>")
                k = link.third
                continue
            }
            if (c == '`') {
                val e = s.indexOf('`', k + 1)
                if (e > k + 1) { out.append("<code>").append(esc(s.substring(k + 1, e))).append("</code>"); k = e + 1; continue }
            }
            if (s.startsWith("||", k)) {
                val e = s.indexOf("||", k + 2)
                if (e > k + 2) { out.append("<span data-mx-spoiler>").append(inline(s.substring(k + 2, e))).append("</span>"); k = e + 2; continue }
            }
            if ((c == '*' || c == '_' || c == '~') && !(prev != null && (prev.isLetterOrDigit() || prev == c))) {
                val next = s.getOrNull(k + 1)
                if (next != null && !next.isWhitespace() && next != c) {
                    var e = k + 2
                    var found = -1
                    while (e < s.length) {
                        if (s[e] == c && !s[e - 1].isWhitespace() && !(s.getOrNull(e + 1)?.let { it.isLetterOrDigit() || it == c } ?: false)) { found = e; break }
                        e++
                    }
                    if (found > 0) {
                        val tag = when (c) { '*' -> "b"; '_' -> "i"; else -> "s" }
                        out.append("<$tag>").append(inline(s.substring(k + 1, found))).append("</$tag>")
                        k = found + 1
                        continue
                    }
                }
            }
            out.append(esc(c.toString()))
            k++
        }
        return out.toString()
    }

    private val bare = Regex("""(?<![\w@/])((?:https?://|www\.)[^\s<>"]+[^\s<>".,;:!?)\]'])""")

    /** Web addresses in a styled text that aren't links yet become links. */
    fun linkify(text: AnnotatedString, linkColor: Color): AnnotatedString {
        val found = bare.findAll(text.text).toList()
        if (found.isEmpty()) return text
        val style = TextLinkStyles(SpanStyle(color = linkColor, textDecoration = TextDecoration.Underline))
        val b = AnnotatedString.Builder(text)
        for (m in found) {
            if (text.getLinkAnnotations(m.range.first, m.range.last + 1).isNotEmpty()) continue
            val url = m.value.let { if (it.startsWith("www.")) "https://$it" else it }
            b.addLink(LinkAnnotation.Url(url, style), m.range.first, m.range.last + 1)
        }
        return b.toAnnotatedString()
    }

    /** Discord's times (`<t:…>`, sent written in UTC) in the phone's language and time zone. */
    fun localTimes(msg: app.omnichat.Message, s: String): String {
        val times = msg.content.optJSONObject("com.omnichat.discord")?.optJSONArray("times") ?: return s
        var out = s
        for (i in 0 until times.length()) {
            val t = times.optJSONObject(i) ?: continue
            val shown = t.optString("t").takeIf { it.isNotEmpty() } ?: continue
            val ms = t.optLong("ts")
            val style = when (t.optString("s")) {
                "t" -> java.text.DateFormat.getTimeInstance(java.text.DateFormat.SHORT)
                "T" -> java.text.DateFormat.getTimeInstance(java.text.DateFormat.MEDIUM)
                "d" -> java.text.DateFormat.getDateInstance(java.text.DateFormat.SHORT)
                "D" -> java.text.DateFormat.getDateInstance(java.text.DateFormat.LONG)
                "F" -> java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.FULL, java.text.DateFormat.SHORT)
                "R" -> null
                else -> java.text.DateFormat.getDateTimeInstance(java.text.DateFormat.LONG, java.text.DateFormat.SHORT)
            }
            val local = style?.format(java.util.Date(ms))
                ?: android.text.format.DateUtils.getRelativeTimeSpanString(ms, System.currentTimeMillis(), android.text.format.DateUtils.MINUTE_IN_MILLIS).toString()
            out = out.replace(shown, local)
        }
        return out
    }

    /** Tag of Compose's inline content (what `appendInlineContent` writes). */
    private const val INLINE_TAG = "androidx.compose.foundation.text.inlineContent"

    /** Discord's custom emoji: their ":name:" in the text marked to be drawn as pictures. */
    fun markEmojis(msg: app.omnichat.Message, text: AnnotatedString): AnnotatedString {
        val emojis = msg.content.optJSONObject("com.omnichat.discord")?.optJSONArray("emojis") ?: return text
        if (emojis.length() == 0) return text
        val b = AnnotatedString.Builder(text)
        for (i in 0 until emojis.length()) {
            val e = emojis.optJSONObject(i) ?: continue
            val t = e.optString("t").takeIf { it.length > 2 } ?: continue
            var at = text.text.indexOf(t)
            while (at >= 0) {
                b.addStringAnnotation(INLINE_TAG, "dcemoji:" + e.optString("id") + (if (e.optBoolean("a")) ":a" else ""), at, at + t.length)
                at = text.text.indexOf(t, at + t.length)
            }
        }
        return b.toAnnotatedString()
    }

    /** The pictures for the emoji marked by [markEmojis]. */
    fun emojiContent(repo: app.omnichat.Repo, text: AnnotatedString, sizeSp: Float = 20f): Map<String, androidx.compose.foundation.text.InlineTextContent> {
        val ids = text.getStringAnnotations(INLINE_TAG, 0, text.length).map { it.item }.filter { it.startsWith("dcemoji:") }.toSet()
        if (ids.isEmpty()) return emptyMap()
        val unit = androidx.compose.ui.unit.TextUnit(sizeSp, androidx.compose.ui.unit.TextUnitType.Sp)
        return ids.associateWith { key ->
            val parts = key.removePrefix("dcemoji:").split(':')
            val ext = if (parts.getOrNull(1) == "a") "gif" else "webp"
            androidx.compose.foundation.text.InlineTextContent(
                androidx.compose.ui.text.Placeholder(unit, unit, androidx.compose.ui.text.PlaceholderVerticalAlign.TextCenter),
            ) { alt ->
                val shown = MediaImage(repo, "https://cdn.discordapp.com/emojis/${parts[0]}.$ext?size=48", 64, Modifier.size(22.dp), androidx.compose.ui.layout.ContentScale.Fit)
                if (!shown) androidx.compose.material3.Text(alt, fontSize = androidx.compose.ui.unit.TextUnit(sizeSp * 0.5f, androidx.compose.ui.unit.TextUnitType.Sp), maxLines = 1)
            }
        }
    }
}

/**
 * The composer's formatting bar, shown while text is selected: each button puts the
 * selection between markers (or takes them away when they are already there).
 */
@Composable
fun FormatBar(state: TextFieldState, skin: Skin, network: String, modifier: Modifier = Modifier) {
    val sel = state.selection
    val formats = RichText.formatsOf(network)
    if (sel.collapsed || formats.isEmpty()) return
    fun wrap(open: String, close: String = open) {
        val s = sel.min
        val e = sel.max
        val t = state.text
        val wrapped = s >= open.length && e + close.length <= t.length && t.substring(s - open.length, s) == open && t.substring(e, e + close.length) == close
        state.edit {
            if (wrapped) {
                replace(e, e + close.length, "")
                replace(s - open.length, s, "")
                selection = TextRange(s - open.length, e - open.length)
            } else {
                insert(e, close)
                insert(s, open)
                selection = TextRange(s + open.length, e + open.length)
            }
        }
    }
    fun block() {
        val s = sel.min
        val e = sel.max
        state.edit {
            insert(e, "\n```")
            insert(s, "```\n")
            selection = TextRange(s + 4, e + 4)
        }
    }
    fun quote() {
        val t = state.text.toString()
        val s = t.lastIndexOf('\n', (sel.min - 1).coerceAtLeast(0)).let { if (it < 0 || sel.min == 0) 0 else it + 1 }
        val lines = t.substring(s, sel.max).split('\n')
        val quoted = lines.joinToString("\n") { "> $it" }
        state.edit {
            replace(s, sel.max, quoted)
            selection = TextRange(s, s + quoted.length)
        }
    }
    // Each selected line as a list item ("- " or "1. ", "2. "…), or back to plain lines.
    fun list(numbered: Boolean) {
        val t = state.text.toString()
        val s = t.lastIndexOf('\n', (sel.min - 1).coerceAtLeast(0)).let { if (it < 0 || sel.min == 0) 0 else it + 1 }
        val lines = t.substring(s, sel.max).split('\n')
        val mark = { i: Int -> if (numbered) "${i + 1}. " else "- " }
        val already = lines.withIndex().all { (i, l) -> l.startsWith(mark(i)) }
        val out = lines.withIndex().joinToString("\n") { (i, l) -> if (already) l.removePrefix(mark(i)) else mark(i) + l }
        state.edit {
            replace(s, sel.max, out)
            selection = TextRange(s, s + out.length)
        }
    }
    // The selection as a link's label: "[label](https://)", the address selected to type over.
    fun link() {
        val s = sel.min
        val e = sel.max
        val label = state.text.substring(s, e)
        val isUrl = label.startsWith("https://") || label.startsWith("http://")
        state.edit {
            if (isUrl) {
                replace(s, e, "[$label]($label)")
                selection = TextRange(s + 1, s + 1 + label.length)
            } else {
                insert(e, "](https://)")
                insert(s, "[")
                selection = TextRange(e + 3, e + 11)
            }
        }
    }
    data class Item(val key: String, val label: String, val desc: String, val style: SpanStyle, val act: () -> Unit)
    val items = listOf(
        Item("bold", "B", tr("Bold"), SpanStyle(fontWeight = FontWeight.Bold)) { wrap("*") },
        Item("italic", "I", tr("Italic"), SpanStyle(fontStyle = FontStyle.Italic)) { wrap("_") },
        Item("strike", "S", tr("Strikethrough"), SpanStyle(textDecoration = TextDecoration.LineThrough)) { wrap("~") },
        Item("code", "</>", tr("Code"), SpanStyle(fontFamily = FontFamily.Monospace)) { wrap("`") },
        Item("block", "{ }", tr("Code block"), SpanStyle(fontFamily = FontFamily.Monospace)) { block() },
        Item("quote", "❝", tr("Quote"), SpanStyle()) { quote() },
        Item("bullets", "•", tr("Bulleted list"), SpanStyle(fontWeight = FontWeight.Bold)) { list(false) },
        Item("numbers", "1.", tr("Numbered list"), SpanStyle()) { list(true) },
        Item("link", "🔗", tr("Link"), SpanStyle()) { link() },
        Item("spoiler", "▒", tr("Spoiler"), SpanStyle()) { wrap("||") },
    ).filter { it.key in formats }
    Row(
        modifier.padding(horizontal = 8.dp, vertical = 2.dp).clip(RoundedCornerShape(14.dp)).background(skin.surfaceHigh).padding(horizontal = 4.dp)
            .horizontalScroll(androidx.compose.foundation.rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        items.forEach { item ->
            Box(
                Modifier.clip(RoundedCornerShape(10.dp)).clickable(onClickLabel = item.desc, onClick = item.act).padding(horizontal = 12.dp, vertical = 8.dp),
                contentAlignment = Alignment.Center,
            ) {
                androidx.compose.material3.Text(
                    AnnotatedString(item.label, item.style),
                    color = skin.text,
                    style = androidx.compose.material3.MaterialTheme.typography.titleSmall,
                    modifier = Modifier.semantics { contentDescription = item.desc },
                )
            }
        }
    }
}
