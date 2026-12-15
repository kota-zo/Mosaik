package app.omnichat

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ChristmasTest {
    @Test
    fun onlyChristmasKeepsUsageCountsWithPrivacyFeatures() {
        val gift = Premium.State(active = true, plan = "privacy_christmas", tier = "privacy")
        assertEquals(Premium.PRIVACY, gift.level)
        assertFalse(gift.privateAnalytics)
        assertTrue(gift.copy(plan = "privacy_yearly").privateAnalytics)
        assertTrue(gift.copy(plan = "privacy_gift").privateAnalytics)
        assertFalse(gift.copy(active = false).christmas)
    }
}
