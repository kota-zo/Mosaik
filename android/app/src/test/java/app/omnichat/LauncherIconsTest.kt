package app.omnichat

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.Assert.*
import org.junit.Test
import org.w3c.dom.Element

class LauncherIconsTest {
    @Test fun everySelectableIconOpensTheSameActivityAndOnlyIrisStartsEnabled() {
        val src = File("src/main")
        val xml = DocumentBuilderFactory.newInstance().newDocumentBuilder()
        val manifest = xml.parse(src.resolve("AndroidManifest.xml"))
        val aliases = manifest.getElementsByTagName("activity-alias")
        val enabled = mutableListOf<String>()
        val names = mutableSetOf<String>()
        for (index in 0 until aliases.length) {
            val alias = aliases.item(index) as Element
            val name = alias.getAttribute("android:name").removePrefix(".Launcher")
            names.add(name)
            if (alias.getAttribute("android:enabled") != "false") enabled.add(name)
            assertEquals(".MainActivity", alias.getAttribute("android:targetActivity"))
            assertEquals("true", alias.getAttribute("android:exported"))
            assertEquals("android.intent.category.LAUNCHER",
                (alias.getElementsByTagName("category").item(0) as Element).getAttribute("android:name"))
            val resource = alias.getAttribute("android:icon").removePrefix("@mipmap/")
            val icon = xml.parse(src.resolve("res/mipmap-anydpi-v26/$resource.xml"))
            for (layer in listOf("foreground", "background", "monochrome")) {
                val drawable = (icon.getElementsByTagName(layer).item(0) as Element)
                    .getAttribute("android:drawable").removePrefix("@drawable/")
                assertTrue("$name $layer", src.resolve("res/drawable/$drawable.xml").isFile)
            }
        }
        assertEquals(listOf("Iris"), enabled)
        assertEquals(setOf("Iris", "Plum", "Lagoon", "Riviera", "Sorbet", "Classic"), names)
    }
}
