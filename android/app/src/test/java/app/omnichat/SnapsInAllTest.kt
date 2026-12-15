package app.omnichat

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SnapsInAllTest {
    private fun snapchat(
        lastTs: Long,
        hasChat: Boolean = true,
        lastIsSnap: Boolean = false,
        snapsNew: Int = 0,
        chatsNew: Int = 0,
        preview: String = "salut",
    ) = Room(
        "!a:omni.local", "snapchat", "Ana", "", true, lastTs, 0, false, false, preview, "", false,
        lastIsSnap = lastIsSnap, hasChat = hasChat, snapsNew = snapsNew, chatsNew = chatsNew,
    )

    private val day = 24L * 3600_000L
    private val now = System.currentTimeMillis()

    @Test
    fun chatsWithTextShowInAllAsAnyOther() {
        // Talked two days ago: still in "All" (no 24 h cut), as a WhatsApp chat of last week.
        assertTrue(snapchat(now - 2 * day).shownInAll(false))
        assertTrue(snapchat(now - 30 * day).shownInAll(false))
        // The latest thing is a Snap, opened or not: the chat stays in "All".
        assertTrue(snapchat(now - 3600_000L, lastIsSnap = true, preview = "Snap").shownInAll(false))
        assertTrue(snapchat(now - 3600_000L, lastIsSnap = true, snapsNew = 2, preview = "📷 Photo").shownInAll(false))
        // Its new Snaps are not counted as unread in "All"; its new chats are.
        assertFalse(snapchat(now, lastIsSnap = true, snapsNew = 2).unreadInAll(false))
        assertTrue(snapchat(now, chatsNew = 1).unreadInAll(false))
    }

    @Test
    fun snapsOnlyStayInTheSnapchatTab() {
        val snaps = snapchat(now, hasChat = false, lastIsSnap = true, snapsNew = 1, preview = "Snap")
        assertFalse(snaps.shownInAll(false))
        assertTrue(snaps.isSnapOnly)
        // Unless the user shows Snaps in "All".
        assertTrue(snaps.shownInAll(true))
        assertTrue(snaps.unreadInAll(true))
        // Other networks are never concerned.
        assertTrue(snaps.copy(network = "whatsapp").shownInAll(false))
    }
}
