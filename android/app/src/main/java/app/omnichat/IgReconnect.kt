package app.omnichat

import android.content.Context

/**
 * Instagram accounts still on instagram.com's web client are invited to log in again as the
 * Android app (polls, calls and more; their chats stay), then made to: [GRACE_MS] after the
 * invitation was first shown on this device, the web session is ended and the account shows
 * as signed out, to reconnect (the engine's `instagram_end_web_session`).
 *
 * The rules are pure functions of the times kept per account ([Prefs.igReconnectShown],
 * [Prefs.igReconnectDismissed]), so they are tested without a phone.
 */
object IgReconnect {
    /** From the first time the invitation was shown to the forced reconnection. */
    const val GRACE_MS = 7 * 24 * 60 * 60_000L

    /** How long a dismissed invitation stays away. */
    const val SNOOZE_MS = 24 * 60 * 60_000L

    enum class Stage {
        /** The invitation is shown. */
        INVITE,

        /** Dismissed less than [SNOOZE_MS] ago: not shown for now. */
        SNOOZED,

        /** The deadline has passed: the web session is no longer used. */
        FORCED,
    }

    /** When the reconnection is forced, for an invitation first shown at [firstShown] (0: not
     *  yet, then counted from [now], the time it is about to be shown). */
    fun deadline(firstShown: Long, now: Long): Long = (if (firstShown > 0) firstShown else now) + GRACE_MS

    /** Where an account's invitation stands at [now]. Never forced before it was shown once,
     *  and a dismissal never holds back the deadline. */
    fun stage(firstShown: Long, dismissedAt: Long, now: Long): Stage = when {
        firstShown > 0 && now >= deadline(firstShown, now) -> Stage.FORCED
        dismissedAt > 0 && now >= dismissedAt && now - dismissedAt < SNOOZE_MS -> Stage.SNOOZED
        else -> Stage.INVITE
    }

    /** The first-shown time to keep once the invitation is on screen at [now]. */
    fun shownAt(firstShown: Long, now: Long): Long = if (firstShown > 0) firstShown else now

    /** Where the account's invitation stands now on this device. */
    fun stage(context: Context, loginId: String, now: Long = System.currentTimeMillis()): Stage =
        stage(Prefs.igReconnectShown(context, loginId), Prefs.igReconnectDismissed(context, loginId), now)

    /** The invitation is on screen: its first time is kept (the deadline counts from it). */
    fun shown(context: Context, loginId: String, now: Long = System.currentTimeMillis()): Long {
        val first = Prefs.igReconnectShown(context, loginId)
        val kept = shownAt(first, now)
        if (kept != first) Prefs.setIgReconnectShown(context, loginId, kept)
        return kept
    }

    /** The invitation is dismissed: back in [SNOOZE_MS]. */
    fun dismiss(context: Context, loginId: String, now: Long = System.currentTimeMillis()) =
        Prefs.setIgReconnectDismissed(context, loginId, now)

    /** The login flow a reconnection opens: the one Mosaik recommends, else the first. */
    fun flow(net: NetworkInfo?): String? = net?.flows?.let { f -> (f.firstOrNull { it.recommended } ?: f.firstOrNull())?.id }
}
