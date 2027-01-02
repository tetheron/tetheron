// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdateLogicTest {
    private val hour = 60 * 60 * 1000L
    private val t0 = 1_800_000_000_000L

    // ---- Versions ----

    @Test
    fun `parses plain and prefixed versions`() {
        assertEquals(Version(0, 6, 0), UpdateLogic.parseVersion("0.6.0"))
        assertEquals(Version(1, 2, 3), UpdateLogic.parseVersion("v1.2.3"))
        assertEquals(Version(10, 20, 30), UpdateLogic.parseVersion(" 10.20.30\n"))
    }

    @Test
    fun `reads a suffix but does not order by it`() {
        assertEquals(Version(1, 2, 0, preRelease = true), UpdateLogic.parseVersion("v1.2.0-rc1"))
        assertEquals(Version(1, 2, 0), UpdateLogic.parseVersion("1.2.0+build.5"))
        assertEquals(0, UpdateLogic.parseVersion("1.2.0-rc1")!!.compareTo(UpdateLogic.parseVersion("1.2.0")!!))
        assertEquals("1.2.0", UpdateLogic.parseVersion("v1.2.0-rc1").toString())
    }

    @Test
    fun `garbage is not a version`() {
        for (text in listOf("", "v", "1", "1.2", "1.2.3.4", "1.2.x", "a.b.c", "1.2.3rc1", "V1.2.3", "-1.2.3", "1..3", "1.2.99999999999", "latest")) {
            assertNull(text, UpdateLogic.parseVersion(text))
        }
    }

    @Test
    fun `compares numbers, not text`() {
        assertTrue(UpdateLogic.isNewer("0.10.0", "0.9.0"))
        assertFalse(UpdateLogic.isNewer("0.9.0", "0.10.0"))
        assertTrue(UpdateLogic.isNewer("v1.0.0", "0.99.99"))
        assertTrue(UpdateLogic.isNewer("0.6.1", "0.6.0"))
        assertTrue(UpdateLogic.isNewer("0.7.0", "0.6.9"))
        assertFalse(UpdateLogic.isNewer("0.6.0", "0.6.0"))
        assertFalse(UpdateLogic.isNewer("0.5.9", "0.6.0"))
    }

    @Test
    fun `a pre-release or garbage is never newer`() {
        assertFalse(UpdateLogic.isNewer("0.7.0-rc1", "0.6.0"))
        assertTrue(UpdateLogic.isNewer("0.7.0+build", "0.6.0"))
        assertTrue(UpdateLogic.isNewer("0.7.0", "0.6.0-debug"))
        assertFalse(UpdateLogic.isNewer("0.6.0", "0.6.0-rc1"))
        assertFalse(UpdateLogic.isNewer("newest", "0.6.0"))
        assertFalse(UpdateLogic.isNewer("0.7.0", "unknown"))
    }

    // ---- The GitHub answer ----

    private fun release(
        tag: String = "v0.7.0",
        url: String = "https://github.com/tetheron/tetheron/releases/tag/v0.7.0",
        draft: Boolean = false,
        prerelease: Boolean = false,
    ) = """{"id": 1, "tag_name": "$tag", "html_url": "$url", "draft": $draft, "prerelease": $prerelease,
        |"name": "Tetheron", "assets": [{"name": "tether-android-0.7.0.apk", "size": 1}], "body": "notes"}""".trimMargin()

    @Test
    fun `reads tag and page of a release`() {
        assertEquals(
            LatestRelease(Version(0, 7, 0), "https://github.com/tetheron/tetheron/releases/tag/v0.7.0"),
            UpdateLogic.parseLatestRelease(release()),
        )
    }

    @Test
    fun `ignores drafts and pre-releases`() {
        assertNull(UpdateLogic.parseLatestRelease(release(draft = true)))
        assertNull(UpdateLogic.parseLatestRelease(release(prerelease = true)))
        assertNull(UpdateLogic.parseLatestRelease(release(tag = "v0.7.0-rc1")))
    }

    @Test
    fun `ignores answers that are not a release`() {
        assertNull(UpdateLogic.parseLatestRelease(""))
        assertNull(UpdateLogic.parseLatestRelease("<html>sign in</html>"))
        assertNull(UpdateLogic.parseLatestRelease("[]"))
        assertNull(UpdateLogic.parseLatestRelease("""{"message": "Not Found"}"""))
        assertNull(UpdateLogic.parseLatestRelease(release(tag = "nightly")))
        assertNull(UpdateLogic.parseLatestRelease("""{"tag_name": 7, "html_url": "x"}"""))
        assertNull(UpdateLogic.parseLatestRelease("""{"tag_name": "v0.7.0", "draft": """))
    }

    @Test
    fun `missing draft and prerelease fields count as false`() {
        assertEquals(
            LatestRelease(Version(0, 7, 0), UpdateLogic.FALLBACK_RELEASE_URL),
            UpdateLogic.parseLatestRelease("""{"tag_name": "0.7.0"}"""),
        )
    }

    @Test
    fun `only a page of this project's releases is kept`() {
        val fallback = UpdateLogic.FALLBACK_RELEASE_URL
        assertEquals("https://github.com/tetheron/tetheron/releases/tag/v0.7.0", UpdateLogic.releaseUrl("https://github.com/tetheron/tetheron/releases/tag/v0.7.0"))
        assertEquals(fallback, UpdateLogic.releaseUrl(null))
        assertEquals(fallback, UpdateLogic.releaseUrl("https://example.org/tetheron/tetheron/releases/tag/v0.7.0"))
        assertEquals(fallback, UpdateLogic.releaseUrl("http://github.com/tetheron/tetheron/releases/tag/v0.7.0"))
        assertEquals(fallback, UpdateLogic.releaseUrl("https://github.com/tetheron/tetheron/releases"))
        assertEquals(fallback, UpdateLogic.releaseUrl("https://github.com/someone/else/releases/tag/v0.7.0"))
        assertEquals(fallback, UpdateLogic.releaseUrl("https://github.com/tetheron/tetheron/releases/../../../someone/else"))
        assertEquals(fallback, UpdateLogic.releaseUrl("https://github.com/tetheron/tetheron/releases/tag/v0.7.0?next=https://example.org"))
        assertEquals(fallback, UpdateLogic.releaseUrl("javascript:alert(1)"))
        assertEquals(fallback, UpdateLogic.parseLatestRelease(release(url = "https://example.org/x"))!!.url)
    }

    // ---- The schedule ----

    @Test
    fun `due when never checked`() {
        assertTrue(UpdateLogic.isCheckDue(t0, null, null))
    }

    @Test
    fun `due 24 hours after a success`() {
        assertFalse(UpdateLogic.isCheckDue(t0 + 1, t0, null))
        assertFalse(UpdateLogic.isCheckDue(t0 + 24 * hour - 1, t0, null))
        assertTrue(UpdateLogic.isCheckDue(t0 + 24 * hour, t0, null))
    }

    @Test
    fun `due 1 hour after a failure`() {
        assertFalse(UpdateLogic.isCheckDue(t0 + hour - 1, null, t0))
        assertTrue(UpdateLogic.isCheckDue(t0 + hour, null, t0))
        // A failure after a success: the hour counts, not the day.
        assertFalse(UpdateLogic.isCheckDue(t0 + 30 * hour + 1, t0, t0 + 30 * hour))
        assertTrue(UpdateLogic.isCheckDue(t0 + 31 * hour, t0, t0 + 30 * hour))
    }

    @Test
    fun `a success after a failure waits the full day`() {
        assertFalse(UpdateLogic.isCheckDue(t0 + 3 * hour, t0 + hour, t0))
        assertTrue(UpdateLogic.isCheckDue(t0 + 25 * hour, t0 + hour, t0))
    }

    @Test
    fun `due when the clock was set back`() {
        assertTrue(UpdateLogic.isCheckDue(t0 - 1, t0, null))
        assertTrue(UpdateLogic.isCheckDue(t0 - 1, null, t0))
    }
}
