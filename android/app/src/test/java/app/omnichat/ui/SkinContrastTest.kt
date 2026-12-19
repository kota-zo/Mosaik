package app.omnichat.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import org.junit.Assert.assertTrue
import org.junit.Test

class SkinContrastTest {
    @Test fun accentAndMessageTextStayLegible() {
        for (option in AccentOptions) for (dark in listOf(true, false)) {
            val skin = omnichatSkin(dark, option.id)
            fun check(pair: String, text: Color, fill: Color) {
                val a = text.luminance()
                val b = fill.luminance()
                val ratio = (maxOf(a, b) + 0.05f) / (minOf(a, b) + 0.05f)
                assertTrue("${option.id} dark=$dark $pair contrast $ratio", ratio >= 4.5f)
            }
            check("button", skin.onAccent, skin.accent)
            check("unread", skin.onBadge, skin.badge)
            check("sent", skin.onMine, skin.mineSolid)
            check("received", skin.onTheirs, skin.theirs)
            check("link", skin.accent, skin.surfaceHigh)
            check("secondary", skin.textDim, skin.surface)
        }
    }
}
