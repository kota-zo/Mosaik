package app.omnichat.ui

import app.omnichat.Member
import app.omnichat.Repo

/** No network lookup until the user actually opens the picture. */
internal data class ProfilePhoto(
    val preview: String,
    val network: String,
    val roomId: String,
    val member: Member? = null,
    val roomPhoto: Boolean = false,
) {
    suspend fun larger(repo: Repo): String? {
        val ids = member?.identifiers.orEmpty()
        return when (network) {
            "whatsapp", "telegram" -> repo.profilePhoto(roomId, if (roomPhoto) "" else member?.userId ?: return null)
            "discord" -> discordLargeAvatar(preview)
            "instagram" -> {
                val name = instagramUsername(ids) ?: return null
                // Resolve from this room even when the selected account changes behind the dialog.
                val login = repo.room(roomId)?.loginId?.takeIf { it.isNotBlank() } ?: return null
                val key = "$login/$name"
                (IgProfileMemory.profile(key) ?: repo.asIgAccount(login).igProfile(name).also { IgProfileMemory.keep(key, it) }).picHd
            }
            "tiktok" -> {
                val name = tiktokUsername(ids) ?: return null
                val key = "tiktok/$name"
                (IgProfileMemory.profile(key) ?: repo.ttProfile(name).also { IgProfileMemory.keep(key, it) }).picHd
            }
            else -> null
        }?.takeIf { it.isNotBlank() && it != preview }
    }
}

// Only resize the public avatar URLs produced by the Discord bridge. Signed attachments stay untouched.
private val discordAvatar = Regex("""https://cdn\.discordapp\.com/(?:avatars|channel-icons|icons)/[0-9]+/[A-Za-z0-9_]+\.(?:png|webp|jpg|gif)\?size=([0-9]+)""")

internal fun discordLargeAvatar(uri: String): String? {
    val size = discordAvatar.matchEntire(uri)?.groupValues?.get(1)?.toIntOrNull() ?: return null
    return if (size in 1..1023) uri.substringBefore('?') + "?size=1024" else null
}
