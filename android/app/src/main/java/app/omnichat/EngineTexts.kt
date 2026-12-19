package app.omnichat

/**
 * Texts the engine (rust/omnicore) and Mosaik's server write in English and the app shows:
 * error messages, mostly. A fixed text is looked up in the tables as it is ([tr]); one with a
 * part that changes (a name, a number) is one of [templates], read back here to translate it.
 * The desktop app reads this list too (desktop/tools/gen-i18n.py), and a test checks that every
 * template is in all the tables.
 */
object EngineTexts {
    /** What the engine writes in messages: notices, stand-ins for messages not shown here, the
     *  kinds of messages in a list's line, and the templates of its marked texts (said.rs). */
    val messages = listOf(
        "Message not supported here yet: open Messenger to see it.",
        "Waiting for the phone to download this file.",
        "Message not supported here yet: open TikTok to see it.",
        "Message not supported here yet: open LinkedIn to see it.",
        "Message not supported here yet: open WhatsApp to see it.",
        "This message couldn't be decrypted on this phone yet.",
        "Mentioned this chat in a status",
        "Sent a payment (open WhatsApp on your phone to see it)",
        "Requested a payment (open WhatsApp on your phone to see it)",
        "You received a one-time code. For your security, only WhatsApp on your phone shows it.",
        "Shared the recent messages with new members",
        "This Meta AI message can only be viewed in WhatsApp on your phone.",
        "View once message: open WhatsApp on your phone to see it.",
        "You sent a view once message from another device.",
        "Photo (open Messenger to see it)",
        "Video (open Messenger to see it)",
        "Voice message (open Messenger to see it)",
        "File (open Messenger to see it)",
        "Sticker (open Messenger to see it)",
        "Photo: %1\$s",
        "Video: %1\$s",
        "Voice message: %1\$s",
        "File: %1\$s",
        "Sticker: %1\$s",
        "Poll: %1\$s",
        "Location: %1\$s",
        "Contact: %1\$s",
        "Contacts: %1\$s",
        "Event: %1\$s",
        "Event: %1\$s (canceled)",
        "Invitation to join the WhatsApp group %1\$s",
        "Sticker pack: %1\$s",
        "Sticker pack",
        "Shared a LIVE",
        "📖 Story",
        "🎁 Giveaway",
        "🎁 Giveaway results",
        "Forwarded from %1\$s:",
        "Forwarded:",
        "Video meeting: %1\$s",
        "Video meeting",
        "Missed call",
        "Voice call",
        "This content isn't available.",
        "This story can't be shown here yet.",
        "Encrypted message",
        "Encrypted message (open on Snapchat)",
        "Shared a story",
        "Story unavailable",
        "Shared a video",
        "Sticker",
        "Shared content",
        "Message to open on Snapchat",
        "Location",
        "Live location",
        "Missed video call",
        "Missed voice call",
        "Video call ended",
        "Voice call ended",
        "Started a video call",
        "Started a voice call",
        "Saved to camera roll",
        "Started a group call",
        "Sent a payment (open Signal on your phone to see it)",
        "Sent a badge (open Signal on your phone to see it)",
        "Attachment deleted",
        "Media not transferred (older than 45 days)",
        "Safety number changed",
        "Disappearing messages turned off",
        "Disappearing messages set to 30 seconds",
        "Disappearing messages set to 5 minutes",
        "Disappearing messages set to 1 hour",
        "Disappearing messages set to 8 hours",
        "Disappearing messages set to 1 day",
        "Disappearing messages set to 1 week",
        "Disappearing messages set to 4 weeks",
        "Disappearing messages set to 90 days",
        "Disappearing messages timer changed",
        "Unsupported message",
        "Pinned a message",
        "Unpinned a message",
        "Kept a message",
        "Unkept a message",
        "Added a member",
        "Removed a member",
        "Left the group",
        "Joined the group",
        "Started a call",
        "Incoming call",
        "Incoming video call",
        "Call ended",
        "Changed the group name",
        "Changed the group icon",
        "Message deleted",
        "💟 Sticker",
        "📷 Photo",
        "🎥 Video",
        "🎤 Audio",
        "📍 Location",
    )

    /** Fixed error texts of the engine and of Mosaik's server that reach the user. */
    val errors = listOf(
        "This person's privacy settings don't let you add them to groups.",
        "This person left the group recently and can't be added again yet.",
        "WhatsApp didn't make this change.",
        "Mosaik couldn't reach WhatsApp to ask for a code. Check the internet connection, then try again, or link with the QR code.",
        "Google asked for an extra security check that can't be done here right now. Open Google Messages on your phone, then try again later.",
        "Google doesn't let this account pair with Google Messages for web. This happens with work, school and supervised accounts: try a personal Google account.",
        "WhatsApp had a problem on its side: try again in a few minutes, or link with the QR code.",
        "not available",
        "not found",
        "server error",
        "empty report",
        "open the invitation page to confirm",
        "Calls on this network aren't supported yet.",
        "This isn't a Signal user.",
        "This number isn't one of your Signal contacts.",
        "Can't read the file.",
        "Discord did not finish the login",
        "Discord asks you to verify your account. Open Discord to do it.",
        "This file is too big for Discord.",
        "Discord doesn't know this emoji.",
        "You don't have permission to do that on Discord.",
        "Discord doesn't let you message this person.",
        "Messages can't be sent in this channel.",
        "This message is too long for Discord.",
        "Discord asks for a captcha. Send this one from the Discord app.",
        "Instagram did not answer",
        "Instagram did not remove this follower",
        "Instagram did not take it. Try again later.",
        "Instagram did not take the repost",
        "Instagram did not take you out of the group",
        "Instagram is limiting this account. Try again later.",
        "Instagram didn't send the notes",
        "Instagram is still processing the video; it may appear later",
        "Log in to TikTok again in Mosaik to see your profile.",
        "Messenger asked to log in again",
        "Not available on this network yet.",
        "Not available on this network.",
        "Not available on this version yet.",
        "Snapchat stories are not available yet.",
        "Telegram calls are only to people",
        "Telegram didn't start the call",
        "This chat isn't here any more.",
        "This login has ended: start it again.",
        "TikTok asked to log in again",
        "a call is already in progress",
        "a carousel has 2 to 20 photos",
        "a post must be a photo (JPEG, PNG or WebP)",
        "a private chat has no name of its own",
        "a private chat has no picture of its own",
        "an Instagram group needs at least two other people",
        "choose at least one person",
        "no computer is paired with this phone",
        "no phone is paired with this computer",
        "not logged in to LinkedIn",
        "Unblock this person in LinkedIn's settings.",
        "not logged in to Messenger",
        "not logged in to TikTok",
        "not a TikTok username",
        "not a WhatsApp group link",
        "only a group can be renamed on Instagram",
        "the camera turns on once the call is answered",
        "the phone changed networks",
        "the phone did not accept the Telegram login in time",
        "the phone no longer has this media",
        "the video can't be read",
        "this account isn't here any more",
        "this account isn't logged in",
        "this call isn't ringing any more",
        "this command isn't there any more",
        "this form has expired; run the command again",
        "this is a 1:1 chat: start a group instead",
        "this network doesn't let captions be changed",
        "this network doesn't let messages be changed",
        "this network's sticker packs can't be kept yet",
        "this person is not known here yet",
        "this person's Instagram ID is not known here yet",
        "this processor can't run the model",
        "this voice channel isn't there",
        "too large to send to the computer",
        "video calls on this network aren't supported yet",
        "this invitation code can't be used",
        "invitation refused",
        "the check did not pass, try again",
        "the payment provider refused the request, try again later",
        "this licence took too many new phones this month; write to us if it is yours",
        "this offer hasn't started",
        "this offer isn't for this phone",
        "this payment is not a Mosaik plan",
        "too many attempts from this connection today, try again tomorrow",
        "too many changes today, try again tomorrow",
        "too many new phones from this connection today, try again tomorrow",
        "too many requests from this connection today, try again tomorrow",
        "too many sends, try again later",
        "too many trials from this connection today, try again tomorrow",
        "unknown phone",
        "Wait a moment before checking again.",
        "You blocked this person. Unblock them to send a message.",
        "This person doesn't accept your messages.",
        "You can't send messages in this chat.",
        "This chat doesn't allow this kind of message.",
        "This person doesn't accept voice messages.",
        "This person's privacy settings don't allow it.",
        "This person asks for Telegram Stars to receive messages.",
        "This topic is closed.",
        "This account was deleted.",
        "You can't delete or change this message.",
        "This message is too long for Telegram.",
        "This message is too old to be changed.",
        "Slow mode is on: wait a little before sending again.",
        "Telegram couldn't take this message.",
        "This sticker's format can't be sent on Telegram.",
        "No Telegram account has this number.",
        "Too many number lookups. Wait a moment, then try again.",
    )

    /** Engine and server texts with parts that change, as their tables' keys. */
    val templates = listOf(
        "Start a chat with %1\$s first, then add them to a group.",
        "account limit: %1\$s per network on this plan",
    )

    private val patterns by lazy {
        templates.map { t ->
            val parts = Regex("%(\\d)\\\$s").split(t).map { Regex.escape(it) }
            t to Regex(parts.joinToString("(.+?)") + "", RegexOption.DOT_MATCHES_ALL)
        }
    }

    /** A template's parts in [text], when it is written from one; null otherwise. */
    fun match(text: String): Pair<String, List<String>>? {
        for ((t, re) in patterns) {
            val m = re.matchEntire(text) ?: continue
            return t to m.groupValues.drop(1)
        }
        return null
    }

    /**
     * An error message in the app's language. [fromEngine]: written by the engine or the system
     * in English (not by the app, whose own messages are already translated): when no
     * translation is known, the app's language is not English, and the text is not already in
     * it, a plain "It didn't work" is shown and the English text goes to the log.
     */
    fun error(text: String, fromEngine: Boolean): String {
        val table = I18n.table ?: return text
        // As it is, or with the capital or the final dot the tables have (the engine's and the
        // server's messages often start in lower case and end without a dot).
        val cap = text.replaceFirstChar { it.uppercaseChar() }
        for (k in listOf(text, "$text.", text.removeSuffix("."), cap, "$cap.", cap.removeSuffix("."))) table[k]?.let { return it }
        match(text)?.let { (t, args) -> if (table.containsKey(t)) return tr(t, *args.toTypedArray()) }
        if (!fromEngine || text in values(table)) return text
        android.util.Log.i("Mosaik", "untranslated error: $text")
        return tr("It didn't work")
    }

    private var valuesOf: Pair<Map<String, String>, Set<String>>? = null

    private fun values(table: Map<String, String>): Set<String> =
        valuesOf?.takeIf { it.first === table }?.second ?: table.values.toSet().also { valuesOf = table to it }
}
