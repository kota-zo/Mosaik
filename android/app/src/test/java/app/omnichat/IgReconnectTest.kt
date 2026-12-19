package app.omnichat

import app.omnichat.IgReconnect.Stage
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class IgReconnectTest {
    private val hour = 60 * 60_000L
    private val day = 24 * hour
    private val t0 = 1_800_000_000_000L

    @Test
    fun theFirstShowingStartsTheSevenDays() {
        // Never shown: invited, and the deadline it would show counts from now.
        assertEquals(Stage.INVITE, IgReconnect.stage(0, 0, t0))
        assertEquals(t0 + 7 * day, IgReconnect.deadline(0, t0))
        // Shown once: kept, not moved by later showings.
        assertEquals(t0, IgReconnect.shownAt(0, t0))
        assertEquals(t0, IgReconnect.shownAt(t0, t0 + 3 * day))
        assertEquals(t0 + 7 * day, IgReconnect.deadline(t0, t0 + 3 * day))
    }

    @Test
    fun aDismissalHidesItForADay() {
        val dismissed = t0 + day
        assertEquals(Stage.SNOOZED, IgReconnect.stage(t0, dismissed, dismissed))
        assertEquals(Stage.SNOOZED, IgReconnect.stage(t0, dismissed, dismissed + 23 * hour))
        assertEquals(Stage.INVITE, IgReconnect.stage(t0, dismissed, dismissed + day))
        // A clock set back before the dismissal: shown rather than hidden for longer.
        assertEquals(Stage.INVITE, IgReconnect.stage(t0, dismissed, dismissed - hour))
    }

    @Test
    fun afterSevenDaysTheReconnectionIsForced() {
        assertEquals(Stage.INVITE, IgReconnect.stage(t0, 0, t0 + 7 * day - 1))
        assertEquals(Stage.FORCED, IgReconnect.stage(t0, 0, t0 + 7 * day))
        // A dismissal doesn't hold back the deadline.
        assertEquals(Stage.FORCED, IgReconnect.stage(t0, t0 + 7 * day - hour, t0 + 7 * day))
        // Never shown on this phone: never forced, however long the account was on the web.
        assertEquals(Stage.INVITE, IgReconnect.stage(0, 0, t0 + 30 * day))
    }

    @Test
    fun theReconnectionOpensTheRecommendedLogin() {
        fun net(vararg flows: Pair<String, Boolean>) =
            NetworkInfo("instagram", "Instagram", "", "", emptyList(), flows.map { Flow(it.first, it.first, "", "same_device", it.second) })
        assertEquals("native", IgReconnect.flow(net("cookies" to false, "native" to true)))
        assertEquals("cookies", IgReconnect.flow(net("cookies" to false)))
        assertNull(IgReconnect.flow(net()))
        assertNull(IgReconnect.flow(null))
    }
}
