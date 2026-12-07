package app.omnichat

import app.omnichat.engine.EngineApi
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** A poll received by the engine reaches the chat screen's model, and its state is read right. */
class PollsTest {
    /** The timeline and poll_state the engine answers for a received WhatsApp poll (see
     *  engine_poll.rs `a_received_poll_reaches_the_chat_screen`). */
    private val timeline = """[{"id":"${'$'}poll:omni.local","sender":"@whatsapp_33622222222:omni.local","mine":false,
        "type":"org.matrix.msc3381.poll.start","ts":1000,"edited":false,"redacted":false,"sender_name":"Ana",
        "content":{"org.matrix.msc3381.poll.start":{"kind":"org.matrix.msc3381.poll.disclosed","max_selections":3,
          "question":{"org.matrix.msc1767.text":"Lunch?"},
          "answers":[{"id":"0","org.matrix.msc1767.text":"Pizza"},{"id":"1","org.matrix.msc1767.text":"Sushi"},{"id":"2","org.matrix.msc1767.text":"Salad"}]},
          "org.matrix.msc1767.text":"Lunch?"}}]"""
    private val state = """{"question":"Lunch?","multiple":true,"max":3,"closed":false,"quiz":false,"public":true,"total":2,
        "mine":["2"],"voters_known":true,"expires":null,"network":"whatsapp","mine_poll":false,
        "answers":[{"id":"0","text":"Pizza","count":1,"mine":false,"voters":[{"id":"@whatsapp_33633333333:omni.local","name":"Bo","me":false}]},
                   {"id":"1","text":"Sushi","count":0,"mine":false,"voters":[]},
                   {"id":"2","text":"Salad","count":2,"mine":true,"voters":[{"id":"@whatsapp_33633333333:omni.local","name":"Bo","me":false},{"id":"@me","name":"","me":true}]}],
        "can":{"vote":true,"change":true,"retract":true,"close":false,"voters":true},
        "limits":{"create":true,"multiple":true,"max_options":12}}"""

    private fun engine(answers: Map<String, String>, calls: MutableList<String> = mutableListOf()): EngineApi =
        java.lang.reflect.Proxy.newProxyInstance(EngineApi::class.java.classLoader, arrayOf(EngineApi::class.java)) { _, method, args ->
            calls += method.name + args.orEmpty().joinToString(",", "(", ")")
            answers[method.name] ?: when (method.returnType) {
                String::class.java -> ""
                java.lang.Boolean.TYPE -> false
                else -> null
            }
        } as EngineApi

    @Test
    fun aReceivedPollIsAPollOnTheChatScreen() = runBlocking {
        val repo = Repo(engine(mapOf("timeline" to timeline, "pollState" to state)))
        val msg = repo.timeline("!room", 0, 50).single()
        // What the chat screen checks to draw it with the poll card (ui/Extras.kt isPoll).
        assertTrue(msg.content.has("org.matrix.msc3381.poll.start"))
        assertEquals("📊 Lunch?", msg.preview())
        val s = repo.pollState(msg.id)
        assertNotNull(s)
        s!!
        assertEquals("Lunch?", s.question)
        assertEquals(listOf(1, 0, 2), s.answers.map { it.count })
        assertEquals(listOf("2"), s.mine)
        assertTrue(s.multiple && s.can.vote && s.votersKnown)
        assertEquals(listOf("Bo", ""), s.answers[2].voters.map { it.name })
        assertEquals(0L, s.expires)
    }

    @Test
    fun aTapVotesChangesOrTakesBack() {
        val s = PollState.parse(JSONObject(state))
        assertEquals(listOf("2", "0"), s.tap("0"))
        assertEquals(emptyList<String>(), s.tap("2"))
        val single = s.copy(multiple = false)
        assertEquals(listOf("1"), single.tap("1"))
        // Where a vote can't be taken back or changed, the tap does nothing.
        assertNull(single.copy(can = s.can.copy(retract = false)).tap("2"))
        assertNull(single.copy(can = s.can.copy(change = false)).tap("1"))
        assertNull(s.copy(can = s.can.copy(vote = false)).tap("1"))
    }

    @Test
    fun aVoteShowsAtOnce() {
        val s = PollState.parse(JSONObject(state)).copy(multiple = false)
        val after = s.withMine(listOf("1"))
        assertEquals(listOf(1, 1, 1), after.answers.map { it.count })
        assertEquals(listOf("1"), after.mine)
        assertEquals(2, after.total)
        assertTrue(after.answers[1].voters.any { it.me })
        assertFalse(after.answers[2].voters.any { it.me })
        val none = s.withMine(emptyList())
        assertEquals(1, none.total)
    }

    @Test
    fun aNewPollIsCheckedAgainstTheNetwork() {
        val messenger = PollLimits.parse(JSONObject("""{"create":true,"multiple":true,"multiple_only":true,"max_options":20,"max_question":140,"max_option":140}"""), "messenger")
        assertTrue(messenger.multipleOnly && messenger.utf16)
        assertNull(NewPollSpec("Q", listOf("a", "b")).problem(messenger))
        assertEquals("Two answers are the same.", NewPollSpec("Q", listOf("Oui", "oui ")).problem(messenger))
        assertEquals("An answer is too long.", NewPollSpec("Q", listOf("a", "x".repeat(141))).problem(messenger))
        assertEquals("A poll needs at least two answers.", NewPollSpec("Q", listOf("a")).problem(messenger))
        val discord = PollLimits.parse(JSONObject("""{"create":true,"durations":[1,24],"emoji":true}"""), "discord")
        assertEquals(listOf(1, 24), discord.durations)
        val json = JSONObject(NewPollSpec(" Q ", listOf("a", "b"), quiz = 1, hours = 24, emojis = listOf("🍕", "")).json())
        assertEquals("Q", json.getString("question"))
        assertEquals(1, json.getInt("quiz"))
        assertEquals("🍕", json.getJSONArray("emojis").getString(0))
        assertFalse(JSONObject(NewPollSpec("Q", listOf("a", "b")).json()).has("quiz"))
    }
}
