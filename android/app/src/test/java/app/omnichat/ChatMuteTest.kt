package app.omnichat

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChatMuteTest {
    @Test
    fun lengthsAndEnds() {
        val now = 1_700_000_000_000L
        assertEquals(listOf("8 hours", "1 week", "Always"), ChatMute.choices.map { it.first })
        assertEquals(now + 8 * ChatMute.HOUR_MS, ChatMute.until(ChatMute.choices[0].second, now))
        assertEquals(-1L, ChatMute.until(-1L, now))
        assertTrue(ChatMute.active(-1L, now))
        assertTrue(ChatMute.active(now + 1, now))
        assertFalse(ChatMute.active(now, now))
        assertFalse(ChatMute.active(0L, now))
    }

    @Test
    fun networksThatSync() {
        assertTrue(ChatMute.archiveSynced("whatsapp") && ChatMute.muteSynced("whatsapp"))
        // Instagram and Discord have no archive for chats; Snapchat nothing here.
        assertFalse(ChatMute.archiveSynced("instagram") || ChatMute.archiveSynced("discord"))
        assertTrue(ChatMute.muteSynced("instagram"))
        assertFalse(ChatMute.archiveSynced("snapchat") || ChatMute.muteSynced("snapchat"))
    }
}
