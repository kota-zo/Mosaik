package app.omnichat

/**
 * A chat's mute and archive as the menus offer them: WhatsApp's mute lengths, what a mute's
 * end means, and the networks where a chat muted or archived here is muted or archived in the
 * network's own app too (the engine sends it there, and reads it back from there).
 */
object ChatMute {
    const val HOUR_MS = 3_600_000L

    /** The mute lengths offered, as WhatsApp does: label (English, for [tr]) and length (-1: always). */
    val choices: List<Pair<String, Long>> = listOf("8 hours" to 8 * HOUR_MS, "1 week" to 7 * 24 * HOUR_MS, "Always" to -1L)

    /** The engine's `muted_until` for a length chosen now: -1 for always, else its end (ms). */
    fun until(span: Long, now: Long): Long = if (span < 0) -1L else now + span

    /** Whether a `muted_until` (0 not muted, -1 always, else its end) still mutes at [now]. */
    fun active(mutedUntil: Long, now: Long): Boolean = mutedUntil < 0 || mutedUntil > now

    /** Networks whose own app takes (and gives back) a chat's archive. */
    private val archiveNetworks = setOf("whatsapp", "telegram", "signal", "messenger", "linkedin", "rcs")

    /** Networks whose own app takes (and gives back) a chat's mute. */
    private val muteNetworks = setOf("whatsapp", "telegram", "signal", "messenger", "linkedin", "instagram", "discord", "tiktok", "rcs")

    fun archiveSynced(network: String): Boolean = network in archiveNetworks

    fun muteSynced(network: String): Boolean = network in muteNetworks
}
