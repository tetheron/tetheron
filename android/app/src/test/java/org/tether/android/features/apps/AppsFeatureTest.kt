// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.apps

import org.junit.Assert.assertEquals
import org.junit.Test
import org.tether.proto.v1.AppInfo

class AppsFeatureTest {
    @Test
    fun `apps are sorted by label ignoring case, package breaks ties`() {
        val apps = listOf(
            AppInfo(package_ = "org.b", label = "zebra"),
            AppInfo(package_ = "org.z", label = "Calculator"),
            AppInfo(package_ = "org.a", label = "calculator"),
            AppInfo(package_ = "org.c", label = "Alarm"),
            AppInfo(package_ = "org.d", label = ""),
        )
        assertEquals(
            listOf("org.d", "org.c", "org.a", "org.z", "org.b"),
            AppsFeature.sortApps(apps).map { it.package_ },
        )
    }
}
