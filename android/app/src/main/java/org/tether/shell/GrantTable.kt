// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

/**
 * The fixed list of grants from shell.proto (`GrantRequest`): what to execute and how to
 * read the state back. Nothing outside this table can be run through the socket.
 * Pure JVM code (unit tested).
 */
object GrantTable {
    const val PACKAGE = "org.tether.android"
    const val LISTENER = "$PACKAGE/$PACKAGE.features.notifications.NotificationListener"
    private const val LISTENER_SHORT = "$PACKAGE/.features.notifications.NotificationListener"

    enum class Kind {
        NOTIFICATION_LISTENER,
        BATTERY_WHITELIST,

        /** `pm grant` for every dangerous permission the app declares. */
        RUNTIME_PERMISSIONS,

        /** `appops set <pkg> <arg> allow`. */
        APP_OP,

        /** `pm grant <pkg> <arg>` (development permissions). */
        PERMISSION,
    }

    class Item(val name: String, val kind: Kind, val arg: String = "")

    val ITEMS: List<Item> = listOf(
        Item("notification_listener", Kind.NOTIFICATION_LISTENER),
        Item("battery_whitelist", Kind.BATTERY_WHITELIST),
        Item("runtime_permissions", Kind.RUNTIME_PERMISSIONS),
        Item("manage_external_storage", Kind.APP_OP, "MANAGE_EXTERNAL_STORAGE"),
        Item("read_logs", Kind.PERMISSION, "android.permission.READ_LOGS"),
        Item("system_alert_window", Kind.APP_OP, "SYSTEM_ALERT_WINDOW"),
        // signature|role: `pm grant` cannot grant it, the app-op is what the platform checks.
        Item("sensitive_notifications", Kind.APP_OP, "RECEIVE_SENSITIVE_NOTIFICATIONS"),
        Item("manage_ongoing_calls", Kind.APP_OP, "MANAGE_ONGOING_CALLS"),
        Item("write_secure_settings", Kind.PERMISSION, "android.permission.WRITE_SECURE_SETTINGS"),
    )

    fun find(name: String): Item? = ITEMS.firstOrNull { it.name == name }

    /**
     * Commands (argv arrays, never a shell string) that apply [item]. For
     * [Kind.RUNTIME_PERMISSIONS] one command per entry of [missing].
     */
    fun applyCommands(item: Item, missing: List<String> = emptyList()): List<List<String>> = when (item.kind) {
        Kind.NOTIFICATION_LISTENER -> listOf(listOf("cmd", "notification", "allow_listener", LISTENER))
        Kind.BATTERY_WHITELIST -> listOf(listOf("dumpsys", "deviceidle", "whitelist", "+$PACKAGE"))
        Kind.RUNTIME_PERMISSIONS -> missing.filter(::isPermissionName).map { listOf("pm", "grant", PACKAGE, it) }
        Kind.APP_OP -> listOf(listOf("appops", "set", PACKAGE, item.arg, "allow"))
        Kind.PERMISSION -> listOf(listOf("pm", "grant", PACKAGE, item.arg))
    }

    /**
     * Command whose output [parseState] understands, or null when the state is read through
     * PackageManager instead (permission items).
     */
    fun readCommand(item: Item): List<String>? = when (item.kind) {
        Kind.NOTIFICATION_LISTENER -> listOf("settings", "get", "secure", "enabled_notification_listeners")
        Kind.BATTERY_WHITELIST -> listOf("dumpsys", "deviceidle", "whitelist")
        Kind.APP_OP -> listOf("appops", "get", PACKAGE, item.arg)
        Kind.RUNTIME_PERMISSIONS, Kind.PERMISSION -> null
    }

    fun parseState(item: Item, output: String): Boolean = when (item.kind) {
        Kind.NOTIFICATION_LISTENER -> parseListeners(output)
        Kind.BATTERY_WHITELIST -> parseWhitelist(output)
        Kind.APP_OP -> appOpMode(item.arg, output) == "allow"
        Kind.RUNTIME_PERMISSIONS, Kind.PERMISSION -> false
    }

    /** `settings get secure enabled_notification_listeners`: colon-separated components. */
    fun parseListeners(output: String): Boolean =
        output.trim().split(':').any { it == LISTENER || it == LISTENER_SHORT }

    /** `dumpsys deviceidle whitelist`: lines of `<type>,<package>,<uid>`. */
    fun parseWhitelist(output: String): Boolean =
        output.lineSequence().any { line ->
            val parts = line.trim().split(',')
            parts.size >= 2 && parts[1] == PACKAGE
        }

    /**
     * Effective mode from `appops get <pkg> <op>`. Lines look like
     * `OP: allow; time=...` and, for uid-scoped state, `Uid mode: OP: ignore`. The platform
     * checks the uid mode first and the package mode second, so the result is "allow" only
     * when every line says so. Returns "" for `No operations.` or unknown output.
     */
    fun appOpMode(op: String, output: String): String {
        val modes = output.lineSequence().mapNotNull { raw ->
            val line = raw.trim().removePrefix("Uid mode:").trim()
            if (!line.startsWith("$op:")) return@mapNotNull null
            line.substring(op.length + 1).trim().takeWhile { it.isLetter() || it == '_' }.ifEmpty { null }
        }.toList()
        if (modes.isEmpty()) return ""
        return modes.firstOrNull { it != "allow" } ?: "allow"
    }

    /**
     * Fallback when PackageManager is unusable: the `runtime permissions:` block of
     * `dumpsys package <pkg>` (`android.permission.X: granted=true, flags=[...]`), first user.
     */
    fun parseRuntimePermissions(dumpsys: String): Map<String, Boolean> {
        val result = LinkedHashMap<String, Boolean>()
        var inBlock = false
        for (raw in dumpsys.lineSequence()) {
            val line = raw.trim()
            if (line == "runtime permissions:") {
                if (result.isNotEmpty()) break
                inBlock = true
                continue
            }
            if (!inBlock) continue
            val match = PERMISSION_LINE.matchEntire(line)
            if (match == null) {
                if (result.isNotEmpty()) break
                inBlock = false
                continue
            }
            result[match.groupValues[1]] = match.groupValues[2] == "true"
        }
        return result
    }

    /** Guards argv: only plain permission names ever reach `pm grant`. */
    fun isPermissionName(name: String): Boolean = PERMISSION_NAME.matches(name)

    private val PERMISSION_LINE = Regex("""([A-Za-z0-9_.]+): granted=(true|false).*""")
    private val PERMISSION_NAME = Regex("""[A-Za-z0-9_.]{3,200}""")
}
