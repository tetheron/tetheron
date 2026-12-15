// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.i18n

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * Text the user sees comes from `res/values/strings.xml`, so that it can be translated. Android
 * lint finds hard-coded text in XML and View code only; this looks for it in the places the app
 * shows text from Kotlin: Compose, toasts and notifications.
 */
class HardcodedTextTest {
    /** A call or named argument that shows text, followed by a string literal. */
    private val shown = Regex(
        """(?:\bText\(\s*|\b(?:title|label|text|subtitle|contentDescription|primaryLabel|secondaryLabel|actionLabel|body|placeholder|supportingText)\s*=\s*""" +
            """|\bToast\.makeText\([^,()]+,\s*|\btoast\(\s*|\.setContent(?:Title|Text)\(\s*|\.setSubText\(\s*|\.bigText\(\s*|\.addAction\([^,()]+,\s*""" +
            """|\bStatus\.(?:Busy|Error)\(\s*)"((?:[^"\\]|\\.)*)"""",
    )
    private val template = Regex("""\$\{[^}]*\}|\$\w+""")

    /** Literals that show text: those with a letter outside `$name` and `${...}` templates. */
    private fun findings(source: String): List<String> =
        shown.findAll(source).map { it.groupValues[1] }.filter { it.replace(template, "").any(Char::isLetter) }.toList()

    @Test
    fun noHardcodedTextInKotlin() {
        val root = generateSequence(File("").absoluteFile) { it.parentFile }
            .flatMap { sequenceOf(File(it, "src/main/java/org/tether/android"), File(it, "app/src/main/java/org/tether/android")) }
            .first { it.isDirectory }
        val found = root.walkTopDown().filter { it.extension == "kt" }.flatMap { file ->
            findings(file.readText()).map { "${file.relativeTo(root)}: \"$it\"" }
        }.toList()
        assertTrue(
            found.joinToString("\n", "Move this text to res/values/strings.xml (docs/contributing/translating.md):\n"),
            found.isEmpty(),
        )
    }

    @Test
    fun findsHardcodedText() {
        val q = '"'
        assertEquals(listOf("Add PC"), findings("Text(${q}Add PC$q)"))
        assertEquals(listOf("Searching… "), findings("Text(\n    ${q}Searching… $q +\n    ${q}more$q,\n)"))
        assertEquals(listOf("Back"), findings("Icon(icon, contentDescription = ${q}Back$q)"))
        assertEquals(listOf("Unpair \${d.name}?"), findings("title = ${q}Unpair \${d.name}?$q"))
        assertEquals(listOf("No PC connected"), findings("toast(${q}No PC connected$q)"))
        assertEquals(listOf("Declined"), findings("builder.setContentTitle(${q}Declined$q)"))
        assertEquals(listOf("Cancel"), findings("builder.addAction(0, ${q}Cancel$q, cancel)"))
    }

    @Test
    fun ignoresResourcesAndTextWithoutWords() {
        val q = '"'
        assertEquals(emptyList<String>(), findings("Text(stringResource(R.string.home_add_pc))"))
        assertEquals(emptyList<String>(), findings("Text(${q}\$addr · \$via$q)"))
        assertEquals(emptyList<String>(), findings("Text(${q}\${i + 1}.$q)"))
        assertEquals(emptyList<String>(), findings("TLog.w(TAG, ${q}flow failed$q)"))
    }
}
