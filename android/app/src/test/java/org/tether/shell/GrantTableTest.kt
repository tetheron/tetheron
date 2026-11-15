// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.shell

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class GrantTableTest {
    private fun item(name: String) = GrantTable.find(name)!!

    @Test
    fun `item names are exactly the ones in shell proto`() {
        assertEquals(
            listOf(
                "notification_listener", "battery_whitelist", "runtime_permissions", "manage_external_storage",
                "read_logs", "system_alert_window", "sensitive_notifications", "manage_ongoing_calls",
                "write_secure_settings",
            ),
            GrantTable.ITEMS.map { it.name },
        )
        assertNull(GrantTable.find("run_command"))
        assertNull(GrantTable.find(""))
    }

    @Test
    fun `apply commands are fixed argv arrays`() {
        assertEquals(
            listOf(
                listOf(
                    "cmd", "notification", "allow_listener",
                    "org.tether.android/org.tether.android.features.notifications.NotificationListener",
                ),
            ),
            GrantTable.applyCommands(item("notification_listener")),
        )
        assertEquals(
            listOf(listOf("dumpsys", "deviceidle", "whitelist", "+org.tether.android")),
            GrantTable.applyCommands(item("battery_whitelist")),
        )
        assertEquals(
            listOf(listOf("appops", "set", "org.tether.android", "MANAGE_EXTERNAL_STORAGE", "allow")),
            GrantTable.applyCommands(item("manage_external_storage")),
        )
        assertEquals(
            listOf(listOf("appops", "set", "org.tether.android", "SYSTEM_ALERT_WINDOW", "allow")),
            GrantTable.applyCommands(item("system_alert_window")),
        )
        // signature|role permission: app-op, not pm grant.
        assertEquals(
            listOf(listOf("appops", "set", "org.tether.android", "RECEIVE_SENSITIVE_NOTIFICATIONS", "allow")),
            GrantTable.applyCommands(item("sensitive_notifications")),
        )
        assertEquals(
            listOf(listOf("appops", "set", "org.tether.android", "MANAGE_ONGOING_CALLS", "allow")),
            GrantTable.applyCommands(item("manage_ongoing_calls")),
        )
        assertEquals(
            listOf(listOf("pm", "grant", "org.tether.android", "android.permission.READ_LOGS")),
            GrantTable.applyCommands(item("read_logs")),
        )
        assertEquals(
            listOf(listOf("pm", "grant", "org.tether.android", "android.permission.WRITE_SECURE_SETTINGS")),
            GrantTable.applyCommands(item("write_secure_settings")),
        )
    }

    @Test
    fun `runtime permissions become one pm grant each and odd names are dropped`() {
        val commands = GrantTable.applyCommands(
            item("runtime_permissions"),
            listOf("android.permission.READ_SMS", "android.permission.CAMERA", "bad name; rm -rf /"),
        )
        assertEquals(
            listOf(
                listOf("pm", "grant", "org.tether.android", "android.permission.READ_SMS"),
                listOf("pm", "grant", "org.tether.android", "android.permission.CAMERA"),
            ),
            commands,
        )
        assertTrue(GrantTable.applyCommands(item("runtime_permissions")).isEmpty())
    }

    @Test
    fun `read commands`() {
        assertEquals(
            listOf("appops", "get", "org.tether.android", "MANAGE_ONGOING_CALLS"),
            GrantTable.readCommand(item("manage_ongoing_calls")),
        )
        assertNotNull(GrantTable.readCommand(item("notification_listener")))
        assertNotNull(GrantTable.readCommand(item("battery_whitelist")))
        // Permission state comes from PackageManager.
        assertNull(GrantTable.readCommand(item("read_logs")))
        assertNull(GrantTable.readCommand(item("runtime_permissions")))
    }

    @Test
    fun `app op output as printed by the Galaxy A55`() {
        val allow = "MANAGE_ONGOING_CALLS: allow; time=+57m17s314ms ago; rejectTime=+1h37m44s437ms ago\n"
        assertEquals("allow", GrantTable.appOpMode("MANAGE_ONGOING_CALLS", allow))
        assertTrue(GrantTable.parseState(item("manage_ongoing_calls"), allow))

        val ignore = "RECEIVE_SENSITIVE_NOTIFICATIONS: ignore; rejectTime=+1h36m46s70ms ago\n"
        assertEquals("ignore", GrantTable.appOpMode("RECEIVE_SENSITIVE_NOTIFICATIONS", ignore))
        assertFalse(GrantTable.parseState(item("sensitive_notifications"), ignore))
    }

    @Test
    fun `app op edge cases`() {
        assertEquals("", GrantTable.appOpMode("SYSTEM_ALERT_WINDOW", "No operations.\n"))
        assertEquals("default", GrantTable.appOpMode("SYSTEM_ALERT_WINDOW", "SYSTEM_ALERT_WINDOW: default\n"))
        assertEquals("allow", GrantTable.appOpMode("SYSTEM_ALERT_WINDOW", "SYSTEM_ALERT_WINDOW: allow\n"))
        // Uid mode is checked first by the platform; both must allow.
        val mixed = "Uid mode: MANAGE_EXTERNAL_STORAGE: ignore\nMANAGE_EXTERNAL_STORAGE: allow\n"
        assertEquals("ignore", GrantTable.appOpMode("MANAGE_EXTERNAL_STORAGE", mixed))
        val both = "Uid mode: MANAGE_EXTERNAL_STORAGE: allow\nMANAGE_EXTERNAL_STORAGE: allow; time=+1s ago\n"
        assertEquals("allow", GrantTable.appOpMode("MANAGE_EXTERNAL_STORAGE", both))
        // Another op's line does not count.
        assertEquals("", GrantTable.appOpMode("READ_SMS", "READ_SMS_EXTRA: allow\nCAMERA: allow\n"))
        assertEquals("", GrantTable.appOpMode("CAMERA", "Error: Unknown operation string: CAMERA\n"))
    }

    @Test
    fun `notification listener list`() {
        val listed = "com.google.android.projection.gearhead/com.google.android.gearhead.notifications." +
            "SharedNotificationListenerManager\$ListenerService:org.tether.android/org.tether.android.features." +
            "notifications.NotificationListener:com.sec.android.app.launcher/com.android.launcher3.notification." +
            "NotificationListener\n"
        assertTrue(GrantTable.parseListeners(listed))
        assertTrue(GrantTable.parseListeners("org.tether.android/.features.notifications.NotificationListener"))
        assertFalse(GrantTable.parseListeners("null\n"))
        assertFalse(GrantTable.parseListeners(""))
        assertFalse(GrantTable.parseListeners("org.tether.android.evil/org.tether.android.features.notifications.NotificationListener"))
        assertFalse(GrantTable.parseListeners("com.other/org.tether.android.Other"))
    }

    @Test
    fun `device idle whitelist`() {
        val out = "system-excidle,com.android.providers.downloads,10094\nsystem,com.google.android.gms,10217\n" +
            "user,org.tether.android,10526\n"
        assertTrue(GrantTable.parseWhitelist(out))
        assertFalse(GrantTable.parseWhitelist("system,com.google.android.gms,10217\nuser,org.tether.android.x,10527\n"))
        assertFalse(GrantTable.parseWhitelist(""))
    }

    @Test
    fun `runtime permissions block of dumpsys package`() {
        val dump = """
            |    install permissions:
            |      android.permission.INTERNET: granted=true
            |    User 0: ceDataInode=1 installed=true hidden=false
            |      runtime permissions:
            |        android.permission.READ_SMS: granted=true, flags=[ USER_SET|USER_SENSITIVE_WHEN_GRANTED]
            |        android.permission.RECEIVE_MMS: granted=false, flags=[ USER_SENSITIVE_WHEN_GRANTED]
            |        android.permission.CAMERA: granted=true
            |      disabledComponents:
            |        org.example.Foo
            |    User 150: ceDataInode=0 installed=false
            |      runtime permissions:
            |        android.permission.READ_SMS: granted=false
        """.trimMargin()
        assertEquals(
            mapOf(
                "android.permission.READ_SMS" to true,
                "android.permission.RECEIVE_MMS" to false,
                "android.permission.CAMERA" to true,
            ),
            GrantTable.parseRuntimePermissions(dump),
        )
        assertTrue(GrantTable.parseRuntimePermissions("nothing here").isEmpty())
    }
}
