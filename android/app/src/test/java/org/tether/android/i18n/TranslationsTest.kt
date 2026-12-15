// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.i18n

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * The translation policy (docs/contributing/translating.md): a language listed in
 * `res/xml/locales_config.xml` is complete; one that is not listed may be partial but has no
 * mistakes. Reads the resource files from the source tree.
 */
class TranslationsTest {
    private val res: File = generateSequence(File("").absoluteFile) { it.parentFile }
        .flatMap { sequenceOf(File(it, "src/main/res"), File(it, "app/src/main/res")) }
        .first { File(it, "values/strings.xml").isFile }
    private val base = TranslationCheck.parse(File(res, "values/strings.xml").readText())
    private val listed = TranslationCheck.listedLocales(File(res, "xml/locales_config.xml").readText())
    private val files = TranslationCheck.translationFiles(res)

    @Test
    fun englishIsListed() {
        assertTrue("locales_config.xml must list en", "en" in listed)
        assertEquals("locales_config.xml lists a language twice", listed.distinct(), listed)
    }

    @Test
    fun listedLanguagesHaveAFolder() {
        val missing = listed.filter { it != "en" && it !in files }
        assertTrue("locales_config.xml lists languages without a values-<lang>/strings.xml: $missing", missing.isEmpty())
    }

    @Test
    fun listedLanguagesAreComplete() {
        val problems = listed.filter { it in files }.flatMap { lang ->
            TranslationCheck.problems(base, TranslationCheck.parse(files.getValue(lang).readText())).map { "$lang: $it" }
        }
        assertTrue(problems.joinToString("\n", "Listed in locales_config.xml but not complete:\n"), problems.isEmpty())
    }

    @Test
    fun unlistedLanguagesHaveNoMistakes() {
        val problems = files.filterKeys { it !in listed }.flatMap { (lang, file) ->
            TranslationCheck.problems(base, TranslationCheck.parse(file.readText()), requireComplete = false).map { "$lang: $it" }
        }
        assertTrue(problems.joinToString("\n", "Mistakes in translations:\n"), problems.isEmpty())
    }

    @Test
    fun englishPluralsHaveOneAndOther() {
        val bad = base.filterValues { it.plural && it.items.keys != setOf("one", "other") }.keys
        assertTrue("English plurals need exactly the quantities one and other: $bad", bad.isEmpty())
    }

    // ---- The checker itself, on small fixtures: it has to fail when it should. ----

    private val fixture = TranslationCheck.parse(
        """
        <resources>
            <string name="app" translatable="false">Tetheron</string>
            <string name="hello">Connected to %1${'$'}s</string>
            <string name="battery">Battery %1${'$'}d%%</string>
            <plurals name="files">
                <item quantity="one">%1${'$'}d file to %2${'$'}s</item>
                <item quantity="other">%1${'$'}d files to %2${'$'}s</item>
            </plurals>
        </resources>
        """.trimIndent(),
    )

    private fun check(body: String, requireComplete: Boolean = true) =
        TranslationCheck.problems(fixture, TranslationCheck.parse("<resources>$body</resources>"), requireComplete)

    private val complete = """
        <string name="hello">Verbunden mit %1${'$'}s</string>
        <string name="battery">Akku %1${'$'}d %%</string>
        <plurals name="files">
            <item quantity="one">%1${'$'}d Datei an %2${'$'}s</item>
            <item quantity="other">%1${'$'}d Dateien an %2${'$'}s</item>
        </plurals>
    """

    @Test
    fun acceptsACompleteTranslation() {
        assertEquals(emptyList<String>(), check(complete))
    }

    @Test
    fun acceptsReorderedArgumentsAndMoreQuantities() {
        val body = complete.replace(
            """<item quantity="one">%1${'$'}d Datei an %2${'$'}s</item>""",
            """<item quantity="one">An %2${'$'}s: %1${'$'}d Datei</item><item quantity="few">An %2${'$'}s: %1${'$'}d Dateien</item>""",
        )
        assertEquals(emptyList<String>(), check(body))
    }

    @Test
    fun reportsMissingKeys() {
        val body = """<string name="hello">Verbunden mit %1${'$'}s</string>"""
        assertEquals(listOf("battery: missing", "files: missing"), check(body))
        assertEquals(emptyList<String>(), check(body, requireComplete = false))
    }

    @Test
    fun reportsExtraAndUntranslatableKeys() {
        val body = complete + """<string name="old">Alt</string><string name="app">Tetheron</string>"""
        assertEquals(listOf("app: must not be translated", "old: not in the English strings"), check(body))
    }

    @Test
    fun reportsWrongPlaceholders() {
        assertEquals(
            listOf("hello: placeholders [], expected [1:s]"),
            check(complete.replace("Verbunden mit %1${'$'}s", "Verbunden")),
        )
        assertEquals(
            listOf("hello: placeholders [1:d], expected [1:s]"),
            check(complete.replace("Verbunden mit %1${'$'}s", "Verbunden mit %1${'$'}d")),
        )
        assertEquals(
            listOf("battery: placeholders [1:d, 2:s], expected [1:d]"),
            check(complete.replace("Akku %1${'$'}d %%", "Akku %1${'$'}d %2${'$'}s")),
        )
        assertEquals(
            listOf("files[one]: placeholders [2:s], expected [1:d, 2:s]"),
            check(complete.replace("%1${'$'}d Datei an", "Eine Datei an")),
        )
    }

    @Test
    fun reportsWrongKindEmptyTextAndMissingOther() {
        assertEquals(
            listOf("files: is a string but the English one is a plurals"),
            check(complete.substringBefore("<plurals") + """<string name="files">%1${'$'}d %2${'$'}s</string>"""),
        )
        assertEquals(
            listOf("hello: empty", "hello: placeholders [], expected [1:s]"),
            check(complete.replace("Verbunden mit %1${'$'}s", " ")),
        )
        assertEquals(
            listOf("files: has no quantity \"other\""),
            check(complete.replace("""<item quantity="other">%1${'$'}d Dateien an %2${'$'}s</item>""", "")),
        )
    }

    @Test
    fun readsPlaceholdersAndFolderNames() {
        assertEquals(setOf("1:s", "2:d"), TranslationCheck.placeholders("%s of %d, 100%% %n"))
        assertEquals(setOf("1:f"), TranslationCheck.placeholders("%1${'$'}.1f GB"))
        assertEquals("ru", TranslationCheck.localeOfFolder("values-ru"))
        assertEquals("pt-BR", TranslationCheck.localeOfFolder("values-pt-rBR"))
        assertEquals("sr-Latn", TranslationCheck.localeOfFolder("values-b+sr+Latn"))
        assertEquals(null, TranslationCheck.localeOfFolder("values-night"))
        assertEquals(null, TranslationCheck.localeOfFolder("values-v31"))
        assertEquals(null, TranslationCheck.localeOfFolder("values"))
        assertEquals(
            listOf("en", "it"),
            TranslationCheck.listedLocales(
                """<locale-config xmlns:android="http://schemas.android.com/apk/res/android"><locale android:name="en"/><locale android:name="it"/></locale-config>""",
            ),
        )
    }
}
