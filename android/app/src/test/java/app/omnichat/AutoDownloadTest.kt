package app.omnichat

import app.omnichat.AutoDownload.Choices
import app.omnichat.AutoDownload.Connection
import app.omnichat.AutoDownload.Kind
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Media auto-download: what downloads by itself, by connection, kind and settings. */
class AutoDownloadTest {
    private val d = AutoDownload.DEFAULTS
    private val all = AutoDownload.CHOOSABLE

    @Test
    fun whatsAppDefaults() {
        // Mobile data: photos only.
        assertTrue(AutoDownload.allows(Kind.PHOTO, Connection.MOBILE, d))
        for (k in listOf(Kind.AUDIO, Kind.VIDEO, Kind.DOCUMENT)) assertFalse("$k on mobile", AutoDownload.allows(k, Connection.MOBILE, d))
        // Wi-Fi: everything.
        for (k in all) assertTrue("$k on Wi-Fi", AutoDownload.allows(k, Connection.WIFI, d))
        // Roaming: nothing.
        for (k in all) assertFalse("$k roaming", AutoDownload.allows(k, Connection.ROAMING, d))
    }

    @Test
    fun voiceMessagesAlwaysDownload() {
        val none = Choices(emptySet(), emptySet(), emptySet())
        for (c in Connection.values()) {
            assertTrue(AutoDownload.allows(Kind.VOICE, c, none))
            assertTrue(AutoDownload.allows(Kind.VOICE, c, none, dataSaver = true, bytes = 1L shl 40))
        }
    }

    @Test
    fun everyConnectionFollowsItsOwnChoice() {
        val choices = Choices(mobile = setOf(Kind.VIDEO), wifi = setOf(Kind.DOCUMENT), roaming = setOf(Kind.AUDIO))
        for (c in listOf(Connection.MOBILE, Connection.WIFI, Connection.ROAMING)) for (k in all) {
            assertEquals("$k on $c", k in choices.of(c), AutoDownload.allows(k, c, choices))
        }
        // Offline follows mobile data.
        assertTrue(AutoDownload.allows(Kind.VIDEO, Connection.OFFLINE, choices))
        assertFalse(AutoDownload.allows(Kind.DOCUMENT, Connection.OFFLINE, choices))
    }

    @Test
    fun dataSaverHoldsBackCountedNetworksOnly() {
        val every = Choices(all.toSet(), all.toSet(), all.toSet())
        for (k in all) {
            assertFalse(AutoDownload.allows(k, Connection.MOBILE, every, dataSaver = true))
            assertFalse(AutoDownload.allows(k, Connection.ROAMING, every, dataSaver = true))
            assertTrue(AutoDownload.allows(k, Connection.WIFI, every, dataSaver = true))
        }
    }

    @Test
    fun largeVideosAndDocumentsWaitForATap() {
        val big = AutoDownload.LARGE_BYTES + 1
        assertFalse(AutoDownload.allows(Kind.VIDEO, Connection.WIFI, d, bytes = big))
        assertFalse(AutoDownload.allows(Kind.DOCUMENT, Connection.WIFI, d, bytes = big))
        assertTrue(AutoDownload.allows(Kind.VIDEO, Connection.WIFI, d, bytes = AutoDownload.LARGE_BYTES))
        assertTrue(AutoDownload.allows(Kind.PHOTO, Connection.WIFI, d, bytes = big))
        assertTrue(AutoDownload.allows(Kind.AUDIO, Connection.WIFI, d, bytes = big))
    }

    @Test
    fun connectionFromTheNetwork() {
        assertEquals(Connection.OFFLINE, AutoDownload.classify(online = false, cellular = true, roaming = true, metered = true))
        assertEquals(Connection.ROAMING, AutoDownload.classify(online = true, cellular = true, roaming = true, metered = true))
        assertEquals(Connection.MOBILE, AutoDownload.classify(online = true, cellular = true, roaming = false, metered = true))
        // A counted Wi-Fi (a phone's hotspot) counts as mobile data.
        assertEquals(Connection.MOBILE, AutoDownload.classify(online = true, cellular = false, roaming = false, metered = true))
        assertEquals(Connection.WIFI, AutoDownload.classify(online = true, cellular = false, roaming = false, metered = false))
        // Wi-Fi never roams (Android leaves NOT_ROAMING off some networks that aren't cellular).
        assertEquals(Connection.WIFI, AutoDownload.classify(online = true, cellular = false, roaming = true, metered = false))
    }

    @Test
    fun migrationFromThePhotosSetting() {
        assertEquals(d, AutoDownload.migrate(null))
        assertEquals(d, AutoDownload.migrate("something else"))
        assertEquals(Choices(setOf(Kind.PHOTO), all.toSet(), setOf(Kind.PHOTO)), AutoDownload.migrate("always"))
        assertEquals(Choices(emptySet(), all.toSet(), emptySet()), AutoDownload.migrate("wifi"))
        assertEquals(Choices(emptySet(), emptySet(), emptySet()), AutoDownload.migrate("never"))
        // "On Wi-Fi only": no photo on mobile data, photos on Wi-Fi.
        val wifi = AutoDownload.migrate("wifi")
        assertFalse(AutoDownload.allows(Kind.PHOTO, Connection.MOBILE, wifi))
        assertTrue(AutoDownload.allows(Kind.PHOTO, Connection.WIFI, wifi))
    }

    @Test
    fun choicesAreStoredAndReadBack() {
        for (set in listOf(emptySet(), setOf(Kind.PHOTO), setOf(Kind.VIDEO, Kind.AUDIO), all.toSet())) {
            assertEquals(set, AutoDownload.decode(AutoDownload.encode(set)))
        }
        assertEquals("photo,audio,video,document", AutoDownload.encode(all.toSet()))
        assertEquals(emptySet<Kind>(), AutoDownload.decode(""))
        // Voice is never stored as a choice.
        assertEquals(setOf(Kind.PHOTO), AutoDownload.decode("photo,voice,junk"))
    }

    @Test
    fun kindOfMessages() {
        val plain = JSONObject()
        assertEquals(Kind.PHOTO, AutoDownload.kindOf("m.image", plain))
        assertEquals(Kind.VIDEO, AutoDownload.kindOf("m.video", plain))
        assertEquals(Kind.DOCUMENT, AutoDownload.kindOf("m.file", plain))
        assertEquals(Kind.AUDIO, AutoDownload.kindOf("m.audio", plain))
        assertEquals(Kind.VOICE, AutoDownload.kindOf("m.audio", JSONObject().put("org.matrix.msc3245.voice", JSONObject())))
        assertNull(AutoDownload.kindOf("m.text", plain))
    }
}
