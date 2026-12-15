// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.notifications

import org.junit.Assert.assertEquals
import org.junit.Test

class NotificationTextTest {
    @Test
    fun `app name is the label, else the label carried by the notification, else the package`() {
        assertEquals("Signal", NotificationText.appName("Signal", "ignored", "org.thoughtcrime.securesms"))
        assertEquals("Work Mail", NotificationText.appName(null, "Work Mail", "com.example.mail"))
        assertEquals("Work Mail", NotificationText.appName("  ", " Work Mail ", "com.example.mail"))
        assertEquals("com.example.mail", NotificationText.appName(null, null, "com.example.mail"))
        assertEquals("com.example.mail", NotificationText.appName("", "", "com.example.mail"))
    }

    @Test
    fun `first non-blank picks in order`() {
        assertEquals("Family", NotificationText.firstNonBlank(null, "", "Family", "Other"))
        assertEquals("", NotificationText.firstNonBlank(null, " "))
    }
}
