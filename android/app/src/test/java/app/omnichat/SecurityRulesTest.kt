package app.omnichat

import app.omnichat.ui.Links
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SecurityRulesTest {
    @Test
    fun linksOpenOnlyAsWebMailPhoneOrMap() {
        for (ok in listOf(
            "https://example.com", "http://example.com/a?b=c#d", "HTTPS://Example.com:8443/x", " https://example.com ",
            "mailto:a@example.com", "tel:+41000000000", "geo:46.2,6.1?q=46.2,6.1", "https://[2001:db8::1]/",
        )) assertTrue(ok, Links.safe(ok))
        for (bad in listOf(
            "", "example.com", "intent://scan/#Intent;scheme=zxing;end", "content://chat.mosaik.files/cache/x",
            "file:///data/data/chat.mosaik/files/core-rs/x.db", "javascript:alert(1)", "mosaik://invite?code=ABCD",
            "omnichat://premium?session=cs_x", "market://details?id=x", "https://bank.example@evil.example/",
            "https://good.example\\@evil.example/", "https:///nohost", "https:example.com", "sms:+41000000000",
        )) assertFalse(bad, Links.safe(bad))
    }

    @Test
    fun appLockRule() {
        val delay = 60_000L
        // Never unlocked since the start: locked.
        assertTrue(AppLock.mustLock(1_000_000, false, 0, 0, delay))
        // Unlocked, away for less than the delay: open; longer: locked.
        assertFalse(AppLock.mustLock(1_000_000, true, 1_000_000 - 30_000, 0, delay))
        assertTrue(AppLock.mustLock(1_000_000, true, 1_000_000 - 90_000, 0, delay))
        // Back from a picker the app opened within 10 minutes: open.
        assertFalse(AppLock.mustLock(1_000_000, true, 1_000_000 - 90_000, 1_000_000 - 120_000, delay))
        assertTrue(AppLock.mustLock(1_000_000, true, 1_000_000 - 900_000, 1_000_000 - 700_000, delay))
    }

    @Test
    fun updaterComparesVersionsAsSemver() {
        assertTrue(GitHubUpdater.isNewer("1.0.0", "1.0.0-beta.4"))
        assertTrue(GitHubUpdater.isNewer("v1.0.0-beta.10", "1.0.0-beta.9"))
        assertTrue(GitHubUpdater.isNewer("1.0.0-beta.1", "1.0.0-test"))
        assertFalse(GitHubUpdater.isNewer("1.0.0-beta.4", "1.0.0-beta.4"))
        assertFalse(GitHubUpdater.isNewer("0.9.9", "1.0.0-beta.4"))
        assertEquals(false, GitHubUpdater.isNewer("1.0.0-beta.3", "1.0.0"))
    }
}
