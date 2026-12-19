package app.omnichat.ui

import app.omnichat.Member
import app.omnichat.Message
import app.omnichat.tr
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class MemberSheetTest {
    private val id = "@instagram_123:omni.local"
    private val member = Member(id, "Ada", "", "join", false, emptyList())

    @Test fun resolveNamesWithoutExposingBridgeIds() {
        assertEquals("Ada", participantLabel(id, member, "Older name", false))
        assertEquals("Ada", participantLabel(id, member.copy(name = tr("Someone")), " Ada ", false))
        val handle = member.copy(name = "", identifiers = listOf("instagram:", "instagram:ada"))
        assertEquals("@ada", participantLabel(id, handle, id, false))
        val unknown = participantLabel(id, null, id, false)
        assertEquals(tr("Unknown"), unknown)
        assertFalse(canOpenParticipant(id, null, unknown, false))
        assertFalse(canOpenParticipant("", null, "Ada", false))
        assertTrue(canOpenParticipant(id, null, "Ada", false))
        assertTrue(canOpenParticipant(id, member.copy(avatar = "photo"), unknown, false))
    }

    @Test fun neverOfferToOpenSelfWhileTheRosterLoads() {
        for (self in listOf("@me:omni.local", "me")) {
            assertEquals(tr("You"), participantLabel(self, null, "", false))
            assertFalse(canOpenParticipant(self, null, tr("You"), false))
        }
        assertFalse(canOpenParticipant(id, member.copy(me = true), "Ada", false))
        assertFalse(canOpenParticipant(id, member, "Ada", true))
    }

    @Test fun recentMessagesOnlyIncludeFiveVisibleTextsFromThisSender() {
        fun content() = JSONObject().put("msgtype", "m.text").put("body", "hello")
        val base = Message("other", id, "Ada", false, 20L, content(), false, false, "", "", emptyList())
        val hidden = listOf(
            base.copy(sender = "another"),
            base.copy(sender = ""),
            base.copy(id = ""),
            base.copy(deleted = true),
            base.copy(redacted = true),
            base.copy(content = content().put("com.omnichat.view_once", true)),
            base.copy(content = content().put("msgtype", "m.image")),
            base.copy(content = content().put("body", " ")),
        )
        val texts = (1L..6L).map { base.copy(id = it.toString(), ts = it) }
        assertEquals(listOf("6", "5", "4", "3", "2"), recentMemberMessages(hidden + texts, id).map { it.id })
        assertTrue(recentMemberMessages(hidden, "").isEmpty())
    }
}
