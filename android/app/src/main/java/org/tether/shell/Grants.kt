// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import android.content.Context
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.content.pm.PermissionInfo
import org.tether.proto.v1.GrantItem
import org.tether.proto.v1.GrantRequest
import org.tether.proto.v1.GrantResult

/**
 * Executes [GrantTable]: fixed `pm` / `appops` / `cmd` / `dumpsys` commands as the shell
 * uid, then reports the state read back, never the exit code. Permission state comes
 * from PackageManager; app-ops, the listener list and the idle allowlist from the same
 * command-line tools that set them.
 */
internal class Grants(context: Context) {
    private val pm: PackageManager = context.packageManager

    /** The app is installed and both read paths answer. */
    fun probe(): Boolean = try {
        pm.getPackageInfo(GrantTable.PACKAGE, PackageManager.GET_PERMISSIONS)
        val op = GrantTable.find("manage_ongoing_calls")!!
        Exec.run(GrantTable.readCommand(op)!!).ok
    } catch (t: Throwable) {
        ShellLog.w("grants unavailable", t)
        false
    }

    fun handle(request: GrantRequest): GrantResult {
        val names = request.items.ifEmpty { GrantTable.ITEMS.map { it.name } }
        val results = names.map { name ->
            val item = GrantTable.find(name)
            if (item == null) {
                GrantItem(name = name, granted = false, detail = "unknown_item")
            } else {
                try {
                    process(item, request.apply)
                } catch (t: Throwable) {
                    GrantItem(name = name, granted = false, detail = ShellLog.describe(t))
                }
            }
        }
        return GrantResult(request_id = request.request_id, items = results)
    }

    private fun process(item: GrantTable.Item, apply: Boolean): GrantItem {
        var detail = ""
        var missing = if (item.kind == GrantTable.Kind.RUNTIME_PERMISSIONS) missingRuntimePermissions() else emptyList()
        var granted = read(item, missing)
        if (apply && !granted) {
            val errors = ArrayList<String>()
            for (command in GrantTable.applyCommands(item, missing)) {
                val result = Exec.run(command)
                if (!result.ok) errors += "${command.drop(1).joinToString(" ")}: ${result.output.trim().lineSequence().firstOrNull().orEmpty()}"
            }
            if (item.kind == GrantTable.Kind.RUNTIME_PERMISSIONS) missing = missingRuntimePermissions()
            granted = read(item, missing)
            if (!granted) detail = errors.joinToString("; ").take(500)
        }
        if (!granted && detail.isEmpty() && missing.isNotEmpty()) {
            detail = "missing: " + missing.joinToString(",") { it.removePrefix("android.permission.") }
        }
        return GrantItem(name = item.name, granted = granted, detail = detail)
    }

    private fun read(item: GrantTable.Item, missing: List<String>): Boolean = when (item.kind) {
        GrantTable.Kind.RUNTIME_PERMISSIONS -> missing.isEmpty()
        GrantTable.Kind.PERMISSION ->
            pm.checkPermission(item.arg, GrantTable.PACKAGE) == PackageManager.PERMISSION_GRANTED
        else -> {
            val result = Exec.run(GrantTable.readCommand(item)!!)
            result.ok && GrantTable.parseState(item, result.output)
        }
    }

    /** Dangerous permissions the app declares and does not hold. */
    private fun missingRuntimePermissions(): List<String> {
        val info: PackageInfo = try {
            pm.getPackageInfo(GrantTable.PACKAGE, PackageManager.GET_PERMISSIONS)
        } catch (t: Throwable) {
            ShellLog.w("package info unavailable, using dumpsys", t)
            val dump = Exec.run(listOf("dumpsys", "package", GrantTable.PACKAGE), 20_000)
            if (!dump.ok) throw IllegalStateException("dumpsys package failed")
            return GrantTable.parseRuntimePermissions(dump.output).filterValues { !it }.keys.toList()
        }
        val names = info.requestedPermissions ?: return emptyList()
        val flags = info.requestedPermissionsFlags ?: IntArray(names.size)
        val missing = ArrayList<String>()
        for (i in names.indices) {
            if (flags[i] and PackageInfo.REQUESTED_PERMISSION_GRANTED != 0) continue
            val dangerous = try {
                pm.getPermissionInfo(names[i], 0).protection == PermissionInfo.PROTECTION_DANGEROUS
            } catch (e: PackageManager.NameNotFoundException) {
                false
            }
            if (dangerous) missing += names[i]
        }
        return missing
    }
}
