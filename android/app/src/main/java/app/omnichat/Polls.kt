package app.omnichat

import org.json.JSONArray
import org.json.JSONObject

/**
 * Polls as the engine gives them (`poll_state`, engine_poll.rs): the same for every network.
 * What a network allows (quizzes, emoji, a duration, closing, seeing the voters) comes with
 * the poll ([PollState.can]) and with the chat's caps ([PollLimits]), so the screens never
 * offer what the network would refuse.
 */
data class PollVoter(val id: String, val name: String, val me: Boolean)

data class PollAnswer(
    val id: String, val text: String,
    /** An emoji before the answer (Discord): the character, or a picture for a server's own. */
    val emoji: String, val emojiUrl: String,
    val count: Int, val mine: Boolean,
    /** A quiz's right answer, once it is known (null: not a quiz, or not known yet). */
    val correct: Boolean?,
    val voters: List<PollVoter>,
)

/** What the user may do with this poll here. */
data class PollCan(val vote: Boolean, val change: Boolean, val retract: Boolean, val close: Boolean, val voters: Boolean)

data class PollState(
    val question: String,
    val answers: List<PollAnswer>,
    val multiple: Boolean,
    val closed: Boolean,
    val quiz: Boolean,
    /** People who voted (Telegram and Instagram count them; elsewhere, those whose vote is known). */
    val total: Int,
    val mine: List<String>,
    /** Whether the names of who voted are known (Telegram's anonymous polls, Instagram: no). */
    val votersKnown: Boolean,
    /** When it ends by itself (Discord), ms; 0 when it doesn't. */
    val expires: Long,
    val network: String,
    /** The user made it. */
    val minePoll: Boolean,
    val can: PollCan,
) {
    /** The answers to send for a tap on [answer]: a single-choice poll takes it (or takes the
     *  vote back when it was the one chosen), a multiple-choice poll adds or removes it. Null
     *  when the tap may do nothing here (a vote that can't be changed or taken back). */
    fun tap(answer: String): List<String>? {
        if (!can.vote) return null
        val had = answer in mine
        val next = when {
            multiple && had -> mine - answer
            multiple -> mine + answer
            had -> emptyList()
            else -> listOf(answer)
        }
        if (next.isEmpty() && !can.retract) return null
        if (mine.isNotEmpty() && next.isNotEmpty() && !can.change) return null
        return next
    }

    /** The poll as it will be once [next] is the user's vote: shown at once, before the network
     *  answers (put back as it was if the vote fails). */
    fun withMine(next: List<String>): PollState {
        val before = mine.toSet()
        val after = next.toSet()
        val answers = answers.map { a ->
            val delta = (if (a.id in after) 1 else 0) - (if (a.id in before) 1 else 0)
            if (delta == 0) a
            else {
                val me = PollVoter("me", "", true)
                a.copy(
                    count = (a.count + delta).coerceAtLeast(0), mine = a.id in after,
                    voters = if (delta > 0) a.voters.filterNot { it.me } + me else a.voters.filterNot { it.me },
                )
            }
        }
        val total = total + (if (after.isNotEmpty()) 1 else 0) - (if (before.isNotEmpty()) 1 else 0)
        return copy(answers = answers, mine = next, total = total.coerceAtLeast(0))
    }

    companion object {
        fun parse(o: JSONObject): PollState {
            val can = o.optJSONObject("can")
            return PollState(
                o.optString("question"),
                o.optJSONArray("answers").objectList().map { a ->
                    val e = a.optJSONObject("emoji")
                    PollAnswer(
                        a.optString("id"), a.optString("text"),
                        e?.optString("name").orEmpty(), e?.optString("url").orEmpty(),
                        a.optInt("count"), a.optBoolean("mine"),
                        if (a.has("correct")) a.optBoolean("correct") else null,
                        a.optJSONArray("voters").objectList().map(::voter),
                    )
                },
                o.optBoolean("multiple"), o.optBoolean("closed"), o.optBoolean("quiz"), o.optInt("total"),
                o.optJSONArray("mine").strings(), o.optBoolean("voters_known"),
                if (o.isNull("expires")) 0L else o.optLong("expires"),
                o.optString("network"), o.optBoolean("mine_poll"),
                PollCan(
                    can?.optBoolean("vote") == true, can?.optBoolean("change") == true, can?.optBoolean("retract") == true,
                    can?.optBoolean("close") == true, can?.optBoolean("voters") == true,
                ),
            )
        }

        fun voter(o: JSONObject) = PollVoter(o.optString("id"), o.optString("name"), o.optBoolean("me"))
    }
}

/** What a network's polls allow (the chat's `caps.poll`, polls.rs `caps`). */
data class PollLimits(
    val create: Boolean = false,
    val multiple: Boolean = false,
    /** Several answers can always be chosen (Messenger). */
    val multipleOnly: Boolean = false,
    val quiz: Boolean = false,
    /** Voters' names shown to everyone, a choice when making it (Telegram). */
    val publicChoice: Boolean = false,
    val maxOptions: Int = 12, val maxQuestion: Int = 255, val maxOption: Int = 100,
    /** How long it may last, in hours (Discord); empty when it doesn't end by itself. */
    val durations: List<Int> = emptyList(),
    /** An emoji per answer (Discord). */
    val emoji: Boolean = false,
    /** Lengths counted in UTF-16 units (Messenger counts them so). */
    val utf16: Boolean = false,
) {
    /** A text's length as the network counts it. */
    fun length(s: String): Int = if (utf16) s.length else s.codePointCount(0, s.length)

    companion object {
        fun parse(o: JSONObject?, network: String = ""): PollLimits {
            if (o == null) return PollLimits()
            return PollLimits(
                o.optBoolean("create"), o.optBoolean("multiple"), o.optBoolean("multiple_only"), o.optBoolean("quiz"),
                o.optBoolean("public_choice"), o.optInt("max_options", 12), o.optInt("max_question", 255), o.optInt("max_option", 100),
                o.optJSONArray("durations").let { a -> if (a == null) emptyList() else (0 until a.length()).map { a.optInt(it) } },
                o.optBoolean("emoji"), network == "messenger",
            )
        }
    }
}

/** A poll to make, as the dialog fills it (engine_poll.rs `create_poll`). */
data class NewPollSpec(
    val question: String,
    val answers: List<String>,
    val multiple: Boolean = false,
    /** A quiz's right answer (its place), or -1. */
    val quiz: Int = -1,
    val public: Boolean = false,
    val hours: Int = 0,
    val emojis: List<String> = emptyList(),
) {
    fun json(): String = JSONObject()
        .put("question", question.trim())
        .put("answers", JSONArray(answers.map { it.trim() }))
        .put("multiple", multiple)
        .apply { if (quiz >= 0) put("quiz", quiz) }
        .put("public", public)
        .put("hours", hours)
        .put("emojis", JSONArray(emojis))
        .toString()

    /** What stops it from being sent, in English for [tr]; null when it can go. */
    fun problem(limits: PollLimits): String? = when {
        question.isBlank() -> "The poll needs a question."
        limits.length(question.trim()) > limits.maxQuestion -> "The question is too long."
        answers.size < 2 -> "A poll needs at least two answers."
        answers.size > limits.maxOptions -> "Too many answers."
        answers.any { it.isBlank() } -> "An answer is empty."
        answers.any { limits.length(it.trim()) > limits.maxOption } -> "An answer is too long."
        answers.map { it.trim().lowercase() }.toSet().size != answers.size -> "Two answers are the same."
        quiz >= 0 && quiz >= answers.size -> "Pick the right answer."
        else -> null
    }
}

private fun JSONArray?.objectList(): List<JSONObject> = if (this == null) emptyList() else (0 until length()).mapNotNull { optJSONObject(it) }
private fun JSONArray?.strings(): List<String> = if (this == null) emptyList() else (0 until length()).map { optString(it) }
