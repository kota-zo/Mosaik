package app.omnichat

import app.omnichat.engine.EngineApi
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertSame
import org.junit.Test

/** Instagram screens opened from a chat or a story act as that chat's or story's account. */
class RepoIgAccountTest {
    /** An engine that only records the account each Instagram call was made with. */
    private class Recorder {
        val logins = mutableListOf<String>()
        val calls = mutableListOf<String>()
        val core: EngineApi = java.lang.reflect.Proxy.newProxyInstance(
            EngineApi::class.java.classLoader, arrayOf(EngineApi::class.java),
        ) { _, method, args ->
            calls += method.name + args.orEmpty().joinToString(",", "(", ")")
            if (method.name.startsWith("instagram")) logins += args!![0] as String
            when (method.returnType) {
                String::class.java -> ""
                java.lang.Boolean.TYPE -> false
                else -> null
            }
        } as EngineApi
    }

    @Test
    fun aViewActsAsItsAccountWhateverTheCurrentOne() = runBlocking {
        val rec = Recorder()
        val repo = Repo(rec.core).apply { igAccount = "A" }
        val b = repo.asIgAccount("B")
        b.igAnswerFollow("u1", true)
        repo.igAnswerFollow("u2", true)
        // The Instagram view switches account: the view keeps its own.
        repo.igAccount = "C"
        b.igDeleteNote("n1")
        repo.igDeleteNote("n2")
        assertEquals(listOf("B", "A", "B", "C"), rec.logins)
    }

    @Test
    fun viewsAreMadeOnceAndAnUnknownAccountKeepsTheRepo() {
        val repo = Repo(Recorder().core)
        val b = repo.asIgAccount("B")
        assertSame(b, repo.asIgAccount("B"))
        assertSame(repo, repo.asIgAccount(""))
        assertSame(b, b.asIgAccount(""))
        assertSame(b, b.asIgAccount("B"))
        // A view's view is the root's view of that account.
        assertSame(repo.asIgAccount("C"), b.asIgAccount("C"))
        assertNotSame(repo, b)
    }

    @Test
    fun aStoryReplyGoesFromTheStorysAccount() = runBlocking {
        val rec = Recorder()
        val repo = Repo(rec.core)
        repo.directRoom("instagram", "u1", "B")
        repo.directRoom("whatsapp", "u2")
        assertEquals(listOf("startChatAs(instagram,B,u1)", "directRoom(whatsapp,u2)"), rec.calls)
    }

    @Test
    fun theSnapchatAccountIsShared() {
        val repo = Repo(Recorder().core)
        val b = repo.asIgAccount("B")
        b.snapAccount = "s1"
        assertEquals("s1", repo.snapAccount)
        repo.snapAccount = "s2"
        assertEquals("s2", b.snapAccount)
    }
}
