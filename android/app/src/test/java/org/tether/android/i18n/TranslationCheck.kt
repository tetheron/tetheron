// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.i18n

import org.w3c.dom.Element
import java.io.File
import javax.xml.parsers.DocumentBuilderFactory

/**
 * Compares a translated `strings.xml` with the English one. Works on the XML text, so it runs
 * as a plain JVM test without a device or the Android resource compiler.
 */
object TranslationCheck {
    /** One `<string>` (a single item under the key "") or `<plurals>` (one item per quantity). */
    data class Entry(val plural: Boolean, val translatable: Boolean, val items: Map<String, String>)

    fun parse(xml: String): Map<String, Entry> {
        val root = DocumentBuilderFactory.newInstance().newDocumentBuilder()
            .parse(xml.byteInputStream()).documentElement
        val out = LinkedHashMap<String, Entry>()
        val nodes = root.childNodes
        for (i in 0 until nodes.length) {
            val e = nodes.item(i) as? Element ?: continue
            val translatable = e.getAttribute("translatable") != "false"
            when (e.tagName) {
                "string" -> out[e.getAttribute("name")] = Entry(false, translatable, mapOf("" to e.textContent))
                "plurals" -> {
                    val items = LinkedHashMap<String, String>()
                    val children = e.getElementsByTagName("item")
                    for (j in 0 until children.length) {
                        val item = children.item(j) as Element
                        items[item.getAttribute("quantity")] = item.textContent
                    }
                    out[e.getAttribute("name")] = Entry(true, translatable, items)
                }
            }
        }
        return out
    }

    /**
     * The format arguments a text uses, as "position:type" (`%2$d` gives "2:d"). Arguments
     * without a position are numbered in order. `%%` is a literal percent sign, not an argument.
     */
    fun placeholders(text: String): Set<String> {
        val out = sortedSetOf<String>()
        var next = 1
        for (m in PLACEHOLDER.findAll(text)) {
            val type = m.groupValues[2]
            if (type == "%" || type == "n") continue
            val position = m.groupValues[1].removeSuffix("$").toIntOrNull() ?: next++
            out += "$position:$type"
        }
        return out
    }

    /**
     * Problems of [translated] against [base]; empty when it can be offered. With
     * [requireComplete] false, missing keys are allowed (a translation in progress) and only
     * mistakes are reported.
     */
    fun problems(base: Map<String, Entry>, translated: Map<String, Entry>, requireComplete: Boolean = true): List<String> {
        val out = ArrayList<String>()
        for ((name, b) in base) {
            val t = translated[name]
            if (t == null) {
                if (b.translatable && requireComplete) out += "$name: missing"
                continue
            }
            if (!b.translatable) {
                out += "$name: must not be translated"
                continue
            }
            if (t.plural != b.plural) {
                out += "$name: is a ${kind(t)} but the English one is a ${kind(b)}"
                continue
            }
            if (t.plural && "other" !in t.items) out += "$name: has no quantity \"other\""
            // Every form takes the same arguments, so each has to accept what the English text passes.
            val expected = b.items.values.flatMapTo(sortedSetOf()) { placeholders(it) }
            for ((quantity, text) in t.items) {
                val where = if (t.plural) "$name[$quantity]" else name
                if (text.isBlank()) out += "$where: empty"
                val found = placeholders(text)
                if (found != expected) out += "$where: placeholders $found, expected $expected"
            }
        }
        for (name in translated.keys) if (name !in base) out += "$name: not in the English strings"
        return out
    }

    private fun kind(e: Entry) = if (e.plural) "plurals" else "string"

    /** Languages in `locales_config.xml`, as written there ("en", "ru", "pt-BR"). */
    fun listedLocales(xml: String): List<String> {
        val root = DocumentBuilderFactory.newInstance().newDocumentBuilder()
            .parse(xml.byteInputStream()).documentElement
        val nodes = root.getElementsByTagName("locale")
        return (0 until nodes.length).map { (nodes.item(it) as Element).getAttribute("android:name") }
    }

    /** `values-ru` → "ru", `values-pt-rBR` → "pt-BR", `values-b+sr+Latn` → "sr-Latn"; null if not a language folder. */
    fun localeOfFolder(folder: String): String? {
        val q = folder.removePrefix("values-")
        if (q == folder) return null
        if (q.startsWith("b+")) return q.removePrefix("b+").replace('+', '-')
        val m = LEGACY_FOLDER.matchEntire(q) ?: return null
        return m.groupValues[1] + m.groupValues[2].let { if (it.isEmpty()) "" else "-$it" }
    }

    /** Translated string files in a `res` directory, by language. */
    fun translationFiles(res: File): Map<String, File> =
        res.listFiles().orEmpty()
            .filter { it.isDirectory && File(it, "strings.xml").isFile }
            .mapNotNull { dir -> localeOfFolder(dir.name)?.let { it to File(dir, "strings.xml") } }
            .toMap()

    private val PLACEHOLDER = Regex("""%(\d+\$)?[-#+ 0,(]*\d*(?:\.\d+)?([a-zA-Z%])""")
    private val LEGACY_FOLDER = Regex("""([a-z]{2,3})(?:-r([A-Z]{2}))?""")
}
