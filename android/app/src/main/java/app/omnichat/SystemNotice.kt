package app.omnichat

import org.json.JSONObject

/**
 * A group's system line (someone added, removed or joining, a call, a new name or icon), as the engine
 * stores it: `com.omnichat.notice` = { kind, target?, target_name?, text? }. Its author is the
 * message's sender; `target` is the person concerned, already named by the engine (never an ID).
 */
val Message.systemNotice: JSONObject? get() = if (redacted) null else content.optJSONObject("com.omnichat.notice")

private const val ME_ID = "@me:omni.local"

/**
 * A system line as one sentence, in the words of the network's app: [who] did it (the sender's
 * name as the engine gives it, never empty), [mine] when the user did. The person concerned is
 * "you" when it is the user (the engine gives them no name), else `target_name`, which the engine
 * always fills ("Someone" in the app's language when nothing names them: names.rs, the one source).
 */
fun noticeSentence(n: JSONObject, mine: Boolean, who: String): String {
    val target = n.optString("target")
    val targetMe = target == ME_ID
    val targetName = n.optString("target_name")
    val text = n.optString("text")
    fun said(mineText: String, theirs: String) = if (mine) tr(mineText) else tr(theirs, who)
    return when (n.optString("kind")) {
        "member_added" -> when {
            targetMe && !mine -> tr("%1\$s added you to the group", who)
            targetName.isEmpty() -> said("You added someone to the group", "%1\$s added someone to the group")
            mine -> tr("You added %1\$s to the group", targetName)
            else -> tr("%1\$s added %2\$s to the group", who, targetName)
        }
        "member_removed" -> when {
            targetMe && !mine -> tr("%1\$s removed you from the group", who)
            targetName.isEmpty() -> said("You removed someone from the group", "%1\$s removed someone from the group")
            mine -> tr("You removed %1\$s from the group", targetName)
            else -> tr("%1\$s removed %2\$s from the group", who, targetName)
        }
        "member_left" -> said("You left the group", "%1\$s left the group")
        "member_joined" -> said("You joined the group", "%1\$s joined the group")
        "call_started" -> said("You started a call", "%1\$s started a call")
        "group_renamed" -> when {
            text.isEmpty() -> said("You changed the group name", "%1\$s changed the group name")
            mine -> tr("You changed the group name: %1\$s", text)
            else -> tr("%1\$s changed the group name: %2\$s", who, text)
        }
        "group_icon" -> said("You changed the group icon", "%1\$s changed the group icon")
        // A kind of a later version: who did it, and that the group changed.
        else -> said("You updated the group", "%1\$s updated the group")
    }
}

/**
 * A text the engine wrote in a message (rust/omnicore/src/said.rs): `{t, a, r}`, the English
 * template, the parts that fill it and the person's own words after it, written here in the
 * app's language. A template without parts unknown as a whole is looked up line by line
 * ("Shared a story\nStory unavailable"). The parts and `r` are never translated.
 */
fun engineSaid(said: JSONObject?): String? {
    if (said == null) return null
    val t = said.optString("t").ifEmpty { return null }
    val a = said.optJSONArray("a")
    val args = Array<Any?>(a?.length() ?: 0) { a!!.optString(it) }
    val text = if (args.isNotEmpty()) tr(t, *args) else tr(t).takeIf { it != t } ?: t.split('\n').joinToString("\n") { tr(it) }
    return text + said.optString("r")
}

/**
 * The message's text when the engine wrote it, in the app's language: a marked text, else a
 * notice or a stand-in for a message not shown here, looked up as it is. Null when the text is
 * the person's own, or when nothing in it has a translation (it is then shown as it is, with its
 * formatting).
 */
val Message.saidText: String?
    get() {
        if (redacted) return null
        engineSaid(content.optJSONObject("com.omnichat.i18n"))?.let { return it }
        if (msgType != "m.notice" && !content.optBoolean("com.omnichat.unsupported")) return null
        val shown = engineSaid(JSONObject().put("t", body))
        return shown?.takeIf { it != body }
    }
