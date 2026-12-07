package app.omnichat

import app.omnichat.ui.settings.SettingsPages
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class PrivateSpaceTest {
    /** The ways in the app offers are the ones the engine accepts (private_space.rs, valid_gesture). */
    @Test
    fun waysInMatchTheEngine() {
        val engineRow = Regex("^row:[a-z_]{1,24}$")
        for (id in PrivateSpace.rows) assertTrue(id, engineRow.matches(Gesture.row(id)))
        // Each row is one the settings' home shows (its long press is the gesture).
        val home = setOf(
            SettingsPages.NOTIFICATIONS, SettingsPages.PRIVACY, SettingsPages.CHATS, SettingsPages.MESSAGES,
            SettingsPages.STORAGE, SettingsPages.DEVICES, SettingsPages.HELP, SettingsPages.LABS,
        )
        assertEquals(home, PrivateSpace.rows.toSet())
        assertEquals(5..9, PrivateSpace.tapCounts)
        assertEquals("version:7", Gesture.taps(7))
        assertEquals("title", Gesture.TITLE)
        assertEquals("about", Gesture.ABOUT)
    }
}
