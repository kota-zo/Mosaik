package app.omnichat

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * Every text the app shows has its translation in the five tables, with the same %1$s… as its
 * English original: the app's own texts (each `tr("…")` of the code) and the engine's
 * (EngineTexts). A text left out shows in English whatever the chosen language.
 */
class I18nTablesTest {
    private val tables = mapOf(
        "fr" to I18nFr.table, "de" to I18nDe.table, "es" to I18nEs.table, "it" to I18nIt.table, "pt" to I18nPt.table,
    )

    private fun placeholders(s: String): List<String> =
        Regex("%(\\d+\\$)?[sd]").findAll(s).map { it.value }.sorted().toList()

    @Test
    fun tablesHaveTheSameTexts() {
        val all = tables.values.flatMap { it.keys }.toSet()
        for ((lang, table) in tables) {
            val missing = all - table.keys
            assertTrue("$lang lacks ${missing.size}: ${missing.take(20)}", missing.isEmpty())
        }
    }

    @Test
    fun translationsKeepTheirPlaceholders() {
        val wrong = tables.flatMap { (lang, table) ->
            table.filter { (k, v) -> placeholders(k) != placeholders(v) }.map { "$lang: ${it.key} -> ${it.value}" }
        }
        assertTrue(wrong.joinToString("\n"), wrong.isEmpty())
    }

    @Test
    fun everyTextOfTheCodeIsTranslated() {
        val src = File("src/main/java/app/omnichat")
        assertTrue("sources not found from ${File(".").absolutePath}", src.isDirectory)
        val literal = "\"((?:[^\"\\\\\\n]|\\\\.)*)\""
        val call = Regex("\\btr\\(\\s*((?:$literal\\s*\\+?\\s*)+)")
        val keys = mutableMapOf<String, String>()
        src.walkTopDown()
            .filter { it.isFile && it.extension == "kt" && !it.name.startsWith("I18n") && "/rs/" !in it.path }
            .forEach { f ->
                val text = f.readText()
                for (m in call.findAll(text)) {
                    val key = Regex(literal).findAll(m.groupValues[1]).joinToString("") { unescape(it.groupValues[1]) }
                    if ("\${" in key || !Regex("[A-Za-z]{2}").containsMatchIn(key)) continue
                    keys.getOrPut(key) { "${f.name}:${text.substring(0, m.range.first).count { it == '\n' } + 1}" }
                }
            }
        assertTrue("no tr() found", keys.size > 500)
        val missing = tables.flatMap { (lang, table) -> keys.filterKeys { it !in table }.map { "$lang ${it.value}: ${it.key}" } }
        assertTrue("${missing.size} untranslated:\n" + missing.take(40).joinToString("\n"), missing.isEmpty())
    }

    @Test
    fun engineTextsAreTranslated() {
        val texts = EngineTexts.messages + EngineTexts.errors + EngineTexts.templates
        val missing = tables.flatMap { (lang, table) -> texts.filter { it !in table }.map { "$lang: $it" } }
        assertTrue(missing.joinToString("\n"), missing.isEmpty())
    }

    @Test
    fun engineTemplatesAreReadBack() {
        assertEquals(
            "Start a chat with %1\$s first, then add them to a group." to listOf("ana.b"),
            EngineTexts.match("Start a chat with ana.b first, then add them to a group."),
        )
        assertNull(EngineTexts.match("Something else"))
    }

    private fun unescape(s: String): String {
        val out = StringBuilder()
        var i = 0
        while (i < s.length) {
            val c = s[i]
            if (c == '\\' && i + 1 < s.length) {
                when (val n = s[i + 1]) {
                    'n' -> out.append('\n')
                    't' -> out.append('\t')
                    'u' -> { out.append(s.substring(i + 2, i + 6).toInt(16).toChar()); i += 4 }
                    else -> out.append(n)
                }
                i += 2
            } else {
                out.append(c); i++
            }
        }
        return out.toString()
    }
}
