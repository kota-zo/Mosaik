package app.omnichat.ui

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.yield
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Collections

/** The Snap player's loads ahead, and the difference between a tap that moved on and a failure. */
class SnapWindowTest {

    private suspend fun until(what: () -> Boolean) = withTimeout(5_000) { while (!what()) delay(5) }

    @Test
    fun aCancelledLoadIsNoFailure() = runBlocking {
        val started = CompletableDeferred<Unit>()
        var outcome: Result<String>? = null
        val job = launch {
            outcome = attempt {
                started.complete(Unit)
                delay(10_000)
                "never"
            }
        }
        started.await()
        job.cancelAndJoin()
        assertEquals("a cancelled load reports nothing", null, outcome)
        assertTrue(job.isCancelled)
    }

    @Test
    fun aRealFailureIsReported() = runBlocking {
        val r = attempt<String> { throw IllegalStateException("its file couldn't be downloaded") }
        assertEquals("its file couldn't be downloaded", r.exceptionOrNull()?.message)
        // A cancellation that is not this coroutine's own (another scope's) is a failure too,
        // not a silent stop that would leave a spinner forever.
        val other = attempt<String> { throw kotlinx.coroutines.CancellationException("The coroutine scope left the composition") }
        assertTrue(other.isFailure)
    }

    @Test
    fun loadsTheOneOnScreenFirstThenTheNextInOrder() = runBlocking {
        val calls = Collections.synchronizedList(mutableListOf<Pair<Int, Boolean>>())
        val w = SnapWindow(count = 10, ready = 3, files = 5) { i, full -> calls += i to full; "s$i" }
        val run = launch(Dispatchers.Default) { w.run() }
        assertEquals(SnapWindow.Slot.Ready("s0"), w.await(0))
        until { calls.size == 6 }
        assertEquals(listOf(0 to true, 1 to true, 2 to true, 3 to true, 4 to false, 5 to false), calls.toList())
        // Decoded: the one on screen and the next three only.
        assertEquals(setOf(0, 1, 2, 3), w.slots.value.keys)
        run.cancelAndJoin()
    }

    @Test
    fun movingOnLetsGoOfWhatIsBehindAndLoadsFurther() = runBlocking {
        val calls = Collections.synchronizedList(mutableListOf<Pair<Int, Boolean>>())
        val w = SnapWindow(count = 10, ready = 3, files = 5) { i, full -> calls += i to full; "s$i" }
        val run = launch(Dispatchers.Default) { w.run() }
        until { calls.size == 6 }
        delay(50) // the last one put on disk
        calls.clear()
        w.moveTo(1)
        until { 4 in w.slots.value && calls.contains(6 to false) }
        assertFalse("behind the one on screen", 0 in w.slots.value)
        // 1..3 were ready already: only the newcomers are loaded (4 decoded from its file on disk).
        assertEquals(listOf(4 to true, 6 to false), calls.toList())
        assertEquals(setOf(1, 2, 3, 4), w.slots.value.keys)
        run.cancelAndJoin()
    }

    @Test
    fun aFailureAheadIsTriedAgainWhenItsTurnComes() = runBlocking {
        val fail = java.util.concurrent.atomic.AtomicBoolean(true)
        val w = SnapWindow(count = 3, ready = 2, files = 2) { i, _ ->
            if (i == 1 && fail.get()) error("network")
            "s$i"
        }
        val run = launch(Dispatchers.Default) { w.run() }
        until { 2 in w.slots.value }
        assertFalse("a failure ahead is not shown", 1 in w.slots.value)
        fail.set(false)
        w.moveTo(1)
        assertEquals(SnapWindow.Slot.Ready("s1"), w.await(1))
        run.cancelAndJoin()
    }

    @Test
    fun aFailureOnScreenShowsForThatSnapOnly() = runBlocking {
        val w = SnapWindow(count = 3, ready = 2, files = 2) { i, _ -> if (i == 0) error("gone") else "s$i" }
        val run = launch(Dispatchers.Default) { w.run() }
        val first = w.await(0)
        assertTrue(first is SnapWindow.Slot.Failed)
        until { 2 in w.slots.value }
        w.moveTo(1)
        assertEquals(SnapWindow.Slot.Ready("s1"), w.await(1))
        assertFalse(0 in w.slots.value)
        run.cancelAndJoin()
    }

    @Test
    fun fastTapsCutLoadsShortWithoutFailures() = runBlocking {
        // Each load takes a while; the taps come faster: nothing fails, and the Snap finally
        // on screen comes.
        val w = SnapWindow(count = 20, ready = 3, files = 6) { i, _ -> delay(30); "s$i" }
        val run = launch(Dispatchers.Default) { w.run() }
        for (i in 0..8) { w.moveTo(i); delay(5) }
        assertEquals(SnapWindow.Slot.Ready("s8"), w.await(8))
        assertTrue(w.slots.value.values.none { it is SnapWindow.Slot.Failed })
        run.cancelAndJoin()
    }

    @Test
    fun aSnapIsOpenedOnceAndClosedAfterItsOpening() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val gate = CompletableDeferred<Unit>()
        val events = Collections.synchronizedList(mutableListOf<String>())
        val o = SnapOpenings(scope, { id -> events += "open $id"; gate.await(); "path" }, { id -> events += "close $id" })
        val a = o.open("a")
        val again = o.open("a")
        assertTrue(a === again)
        // Left before the engine answered: the closing waits for the opening.
        o.close("a")
        yield(); delay(30)
        assertEquals(listOf("open a"), events.toList())
        gate.complete(Unit)
        until { events.size == 2 }
        assertEquals(listOf("open a", "close a"), events.toList())
        scope.coroutineContext[kotlinx.coroutines.Job]!!.cancelAndJoin()
    }

    @Test
    fun aRefusedOpeningIsNotClosedAndNeverOpenedNothingIsSent() = runBlocking {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val events = Collections.synchronizedList(mutableListOf<String>())
        val o = SnapOpenings<String>(scope, { id -> events += "open $id"; error("already opened") }, { id -> events += "close $id" })
        assertTrue(o.open("a").await().isFailure)
        o.close("a")
        o.close("never shown")
        delay(50)
        assertEquals(listOf("open a"), events.toList())
        scope.coroutineContext[kotlinx.coroutines.Job]!!.cancelAndJoin()
    }
}

class SnapFrameTest {
    @Test fun onlyTheCurrentRenderedVideoCounts() = runBlocking {
        val skipped = SnapFrame()
        skipped.leave()
        skipped.rendered()
        assertFalse(skipped.awaitRendered())
        val failed = SnapFrame()
        failed.failed()
        failed.rendered()
        assertFalse(failed.awaitRendered())
        val current = SnapFrame()
        current.rendered()
        assertTrue(current.awaitRendered())
        current.leave()
        assertFalse(current.awaitRendered())
    }
}
