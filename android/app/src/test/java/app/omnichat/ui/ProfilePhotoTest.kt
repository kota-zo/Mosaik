package app.omnichat.ui

import app.omnichat.Member
import app.omnichat.Repo
import app.omnichat.engine.EngineApi
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ProfilePhotoTest {
    @Test fun onlyResizePublicDiscordAvatars() {
        val path = "https://cdn.discordapp.com/avatars/123/a_12.png"
        assertEquals("$path?size=1024", discordLargeAvatar("$path?size=256"))
        assertNull(discordLargeAvatar("$path?size=2048"))
        assertNull(discordLargeAvatar("$path?size=256&signature=x"))
        assertNull(discordLargeAvatar("https://cdn.discordapp.com/attachments/123/a.png?size=256"))
        assertNull(discordLargeAvatar("https://example.org/avatars/123/a.png?size=256"))
    }

    @Test fun requestsRoomAndMemberSeparatelyAndIgnoresSamePhoto() = runBlocking {
        val requests = mutableListOf<String>()
        val engine = java.lang.reflect.Proxy.newProxyInstance(
            EngineApi::class.java.classLoader, arrayOf(EngineApi::class.java),
        ) { _, method, args ->
            check(method.name == "profilePhoto")
            requests += args!!.joinToString("/")
            "large"
        } as EngineApi
        val repo = Repo(engine)
        val member = Member("person", "", "small", "join", false, emptyList())
        val request = ProfilePhoto("small", "whatsapp", "room", member)
        assertEquals("large", request.larger(repo))
        assertEquals("large", request.copy(roomPhoto = true).larger(repo))
        assertNull(request.copy(network = "telegram", preview = "large").larger(repo))
        assertNull(request.copy(member = null).larger(repo))
        assertNull(request.copy(network = "signal").larger(repo))
        assertEquals(listOf("room/person", "room/", "room/person"), requests)
    }
}
