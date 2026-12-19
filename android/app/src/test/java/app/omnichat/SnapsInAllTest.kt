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
        lastChatTs: Long = lastTs,
    ) = Room(
        "!a:omni.local", "snapchat", "Ana", "", true, lastTs, 0, false, false, preview, "", false,
        lastIsSnap = lastIsSnap, hasChat = hasChat, snapsNew = snapsNew, chatsNew = chatsNew, lastChatTs = lastChatTs,
    )

    private val day = 24L * 3600_000L
    private val now = System.currentTimeMillis()

    @Test
    fun aChatWithOnlySnapsForThreeDaysLeavesAll() {
        // Talked two days ago: still in "All", even if Snaps came since.
        assertTrue(snapchat(now - 2 * day).shownInAll(false))
        assertTrue(snapchat(now, lastIsSnap = true, lastChatTs = now - 2 * day).shownInAll(false))
        // Four days without a chat, a Snap a minute ago: only in the Snapchat tab.
        val streak = snapchat(now - 60_000L, lastIsSnap = true, snapsNew = 1, lastChatTs = now - 4 * day)
        assertFalse(streak.shownInAll(false))
        assertTrue(streak.shownInAll(true))
        // Still there when a chat waits to be read, or when marked unread or pinned.
        assertTrue(streak.copy(chatsNew = 1).shownInAll(false))
        assertTrue(streak.copy(markedUnread = true).shownInAll(false))
        assertTrue(streak.copy(pinned = true).shownInAll(false))
        // An engine that doesn't say when (a computer paired to an older phone): shown.
        assertTrue(streak.copy(lastChatTs = -1).shownInAll(false))
    }

    @Test
    fun snapsAfterARecentChatChangeNothing() {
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
