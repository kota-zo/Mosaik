package app.omnichat

import app.omnichat.ui.CallNeed
import app.omnichat.ui.callNeeds
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Why an incoming call might not ring, as the app tells and asks for it (reported: a WhatsApp call that didn't ring). */
class CallRingingTest {
    private fun call(id: String, state: String, reason: String = "", outgoing: Boolean = false) =
        CallInfo(id, "whatsapp", state, "Alice", false, reason, outgoing)

    @Test
    fun ringsOutLoudOnlyWithNotificationsAndAHighChannel() {
        assertTrue(Calls.ringAudible(true, null)) // made at the first call, high
        assertTrue(Calls.ringAudible(true, 4))
        assertFalse(Calls.ringAudible(true, 3)) // turned down: no sound, no heads-up
        assertFalse(Calls.ringAudible(true, 0)) // turned off
        assertFalse(Calls.ringAudible(false, 4)) // the app's notifications off
    }

    @Test
    fun aCallThatRangHereAndEndedUnansweredIsMissed() {
        assertTrue(Calls.missedHere(call("a", "ringing"), call("a", "ended", "missed")))
        // Answered elsewhere, declined, or hung up: not missed.
        assertFalse(Calls.missedHere(call("a", "ringing"), call("a", "ended", "answered_elsewhere")))
        assertFalse(Calls.missedHere(call("a", "ringing"), call("a", "ended", "declined")))
        // Answered here first, or ours: not missed.
        assertFalse(Calls.missedHere(call("a", "connected"), call("a", "ended", "missed")))
        assertFalse(Calls.missedHere(call("a", "ringing", outgoing = true), call("a", "ended", "missed", outgoing = true)))
        // Another call, or none shown.
        assertFalse(Calls.missedHere(call("b", "ringing"), call("a", "ended", "missed")))
        assertFalse(Calls.missedHere(null, call("a", "ended", "missed")))
        assertTrue(Calls.missedId("x") in 7100..(7100 + 0x3FF))
    }

    @Test
    fun whatACallNeedsToRing() {
        // All given.
        assertEquals(emptyList<CallNeed>(), callNeeds(34, true, true, 4, true, true, true))
        // Notifications turned off on Android 12 (no permission there): asked for, not missed.
        assertEquals(listOf(CallNeed.NOTIFICATIONS), callNeeds(31, false, false, 4, true, true, true))
        // The Calls channel turned down or off: its settings are asked for.
        assertEquals(listOf(CallNeed.RINGTONE), callNeeds(34, true, true, 3, true, true, true))
        assertEquals(listOf(CallNeed.RINGTONE), callNeeds(34, true, true, 0, true, true, true))
        // Not made yet: it is made high at the first call.
        assertEquals(emptyList<CallNeed>(), callNeeds(34, true, true, null, true, true, true))
        // The rest, each on its own.
        assertEquals(listOf(CallNeed.NOTIFICATIONS, CallNeed.MICROPHONE, CallNeed.FULL_SCREEN, CallNeed.BACKGROUND), callNeeds(34, false, true, 4, false, false, false))
        // No full-screen permission before Android 14.
        assertEquals(emptyList<CallNeed>(), callNeeds(33, true, true, 4, true, false, true))
    }
}
