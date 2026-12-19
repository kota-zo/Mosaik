package app.omnichat

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class NotificationsTest {
    private val first = Notifier.Line("OK", 1000L, "Alex", "alex", eventId = "a")
    private val second = first.copy(eventId = "b")
    private val reaction = Notifier.Line("Reacted ❤️ to: secret", 1001L, "Alex", "react:Alex")
    private val reply = Notifier.Line("My reply", 1002L, null, "me")

    @Test
    fun hashCollisionCannotRedirectAReplyOrDismissTheOtherChat() {
        assertEquals("Aa".hashCode(), "BB".hashCode())
        assertFalse(Notifier.roomTag("Aa") == Notifier.roomTag("BB"))
        assertEquals(Notifier.roomTag("Aa"), Notifier.roomTag("Aa"))
    }

    @Test
    fun identicalPreviewsFromTheSameSenderRemainDistinctAndTranscriptsFindTheirMessage() {
        assertEquals(-1, Notifier.messageIndex(listOf(first), "b"))
        val lines = listOf(first, reaction, second, reply)
        assertEquals(2, Notifier.messageIndex(lines, "b"))
        assertEquals(0, Notifier.messageIndex(lines, "a"))
        assertEquals(2, lines.count { it.received })
    }

    @Test
    fun lockingRedactsAllCachedLinesIncludingLateTranscriptsAndReplies() {
        val privacy = Notifier.Privacy(locked = true, network = "snapchat", stockPrivacy = true)
        assertFalse(privacy.showContent)
        for (line in listOf(first, second.copy(text = "🎤 secret"), reply, first.copy(snap = true))) {
            assertEquals(tr("New message"), privacy.preview(line))
        }
        assertEquals(tr("New message"), privacy.preview(reaction))
    }

    @Test
    fun discreetSnapchatAlsoHidesReactionTargetsAndDisallowsReply() {
        val privacy = Notifier.Privacy(locked = false, network = "snapchat", stockPrivacy = true)
        assertFalse(privacy.showContent)
        assertEquals(tr("New reaction"), privacy.preview(reaction))
        assertEquals(tr("New Chat"), privacy.preview(first))
        assertEquals(tr("New Snap"), privacy.preview(first.copy(snap = true)))
        for (open in listOf(Notifier.Privacy(false, "snapchat", false), Notifier.Privacy(false, "signal", true))) {
            assertTrue(open.showContent)
            assertEquals(reaction.text, open.preview(reaction))
            assertEquals(first.text, open.preview(first))
        }
    }
}
