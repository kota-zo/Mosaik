package app.omnichat.ui

import app.omnichat.Message
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Received Snaps downloaded ahead as they arrive: which ones, how many, and retries. */
class SnapPrefetchTest {
    private val now = 1_000_000_000_000L

    private fun snap(id: String, ts: Long, video: Boolean = false, vo: String = "replayed", mine: Boolean = false, opened: Boolean = false, saved: Boolean = false, url: String = "mxc://omni.local/$id"): Message {
        val c = JSONObject()
            .put("msgtype", if (video) "m.video" else "m.image")
            .put("com.omnichat.view_once", vo)
            .put("com.omnichat.snap", JSONObject().put("kind", if (video) "video" else "photo").put("opened", opened).put("saved", saved).put("viewable", true))
        if (url.isNotEmpty()) c.put("url", url)
        return Message(id, "bob", "Bob", mine, ts, c, false, false, "", "", emptyList())
    }

    @Test
    fun onlyReceivedSnapsStillToWatch() {
        val messages = listOf(
            snap("new", now - 1000),
            snap("removed", now).copy(deleted = true),
            snap("future", now + 120_000),
            snap("mine", now - 900, vo = "sent", mine = true),
            snap("opened", now - 800, opened = true),
            snap("phone", now - 700, vo = "phone_only"),
            snap("saved", now - 600, saved = true),
            snap("nourl", now - 500, url = ""),
            snap("old", now - SnapPrefetch.MAX_AGE_MS - 1),
            Message("text", "bob", "Bob", false, now, JSONObject().put("msgtype", "m.text").put("body", "hi"), false, false, "", "", emptyList()),
        )
        assertEquals(listOf("mxc://omni.local/new"), SnapPrefetch.pick(messages, metered = false, now = now) { false })
    }

    @Test
    fun boundedOldestFirstAndNotTwice() {
        val messages = (1..10).map { snap("s$it", now - 10_000 + it) }.reversed()
        val picked = SnapPrefetch.pick(messages, metered = false, now = now) { it == "mxc://omni.local/s1" }
        assertEquals(SnapPrefetch.PER_CHAT, picked.size)
        assertEquals("mxc://omni.local/s2", picked.first())
        assertFalse("already on the phone", "mxc://omni.local/s1" in picked)
    }

    @Test
    fun videosWaitForWifi() {
        val messages = listOf(snap("p", now - 2), snap("v", now - 1, video = true))
        assertEquals(listOf("mxc://omni.local/p"), SnapPrefetch.pick(messages, metered = true, now = now) { false })
        assertEquals(2, SnapPrefetch.pick(messages, metered = false, now = now) { false }.size)
    }

    @Test
    fun eachFileOnceAndTheLineIsBounded() {
        val q = SnapPrefetch.Queue(max = 3, tries = 3, retryMs = longArrayOf(5_000, 30_000))
        assertTrue(q.offer("a"))
        assertFalse("waiting already", q.offer("a"))
        assertTrue(q.offer("b"))
        assertTrue(q.offer("c"))
        assertFalse("full", q.offer("d"))
        assertEquals("a", q.next(0))
        assertFalse("under way", q.offer("a"))
        assertFalse("leave space for an in-flight retry", q.offer("d"))
        assertTrue(q.finished("a", ok = true, now = 0))
        assertFalse("done", q.offer("a"))
        assertEquals(2, q.size())
    }

    @Test
    fun aFailureIsTriedAgainLaterThenLeft() {
        val q = SnapPrefetch.Queue(max = 5, tries = 3, retryMs = longArrayOf(5_000, 30_000))
        q.offer("x")
        assertEquals("x", q.next(0))
        assertTrue(q.finished("x", ok = false, now = 0))
        assertNull("not before its wait", q.next(4_999))
        assertEquals(1L, q.wait(4_999))
        assertEquals("x", q.next(5_000))
        assertTrue(q.finished("x", ok = false, now = 5_000))
        assertNull(q.next(34_999))
        assertEquals("x", q.next(35_000))
        assertFalse("third failure: given up", q.finished("x", ok = false, now = 35_000))
        assertNull(q.wait(35_000))
        assertFalse("not fetched again", q.offer("x"))
    }

    @Test
    fun aRetryDoesNotHoldBackOthers() {
        val q = SnapPrefetch.Queue()
        q.offer("x")
        q.offer("y")
        assertEquals("x", q.next(0))
        q.finished("x", ok = false, now = 0)
        assertEquals("y", q.next(1))
    }
}
