package app.omnichat

import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * Every web view the app makes says it dealt with its page's process ending: otherwise Android
 * ends the whole app when that process dies (reported: the app closed right after an Instagram
 * login, the login page still open while the new account synced).
 */
class WebViewGoneTest {
    @Test
    fun everyWebViewHandlesItsPageProcessEnding() {
        val src = File("src/main/java/app/omnichat")
        assertTrue("sources not found from ${File(".").absolutePath}", src.isDirectory)
        val made = Regex("""(?<![\w.])WebView\(""")
        val wrong = src.walkTopDown().filter { it.isFile && it.extension == "kt" }.mapNotNull { f ->
            val text = f.readText()
            val views = made.findAll(text).count()
            val handled = Regex("""override fun onRenderProcessGone\(""").findAll(text).count()
            if (views > handled) "${f.name}: $views web views, $handled handle their page process ending" else null
        }.toList()
        assertTrue(wrong.joinToString("\n"), wrong.isEmpty())
    }
}
