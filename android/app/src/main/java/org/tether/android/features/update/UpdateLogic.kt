// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.update

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull

/** A `major.minor.patch` version. [preRelease] is true for a tag such as `1.2.0-rc1`. */
data class Version(val major: Int, val minor: Int, val patch: Int, val preRelease: Boolean = false) : Comparable<Version> {
    /** Orders by the three numbers only; a suffix does not count. */
    override fun compareTo(other: Version): Int =
        compareValuesBy(this, other, Version::major, Version::minor, Version::patch)

    override fun toString(): String = "$major.$minor.$patch"
}

/** A published release that can be offered to the user. */
data class LatestRelease(val version: Version, val url: String)

/** The pure part of the update check (ADR-0023): versions, the GitHub answer and the schedule. */
object UpdateLogic {
    const val LATEST_URL = "https://api.github.com/repos/tetheron/tetheron/releases/latest"
    const val RELEASES_PREFIX = "https://github.com/tetheron/tetheron/releases/"
    const val FALLBACK_RELEASE_URL = "https://github.com/tetheron/tetheron/releases/latest"

    const val SUCCESS_INTERVAL_MS = 24 * 60 * 60 * 1000L
    const val FAILURE_INTERVAL_MS = 60 * 60 * 1000L

    private val versionPattern = Regex("""v?(\d{1,9})\.(\d{1,9})\.(\d{1,9})([-+].*)?""")
    private val releasePath = Regex("""[A-Za-z0-9._/%+-]*""")

    /**
     * Reads `1.2.3`, `v1.2.3`, `1.2.3-rc1` or `1.2.3+build`. Anything else gives null.
     * The numbers are compared as numbers, so 0.10.0 is newer than 0.9.0.
     */
    fun parseVersion(text: String): Version? {
        val m = versionPattern.matchEntire(text.trim()) ?: return null
        val (major, minor, patch, suffix) = m.destructured
        return Version(major.toInt(), minor.toInt(), patch.toInt(), preRelease = suffix.startsWith("-"))
    }

    /** True when [latest] is a release newer than [current]. A pre-release is never offered. */
    fun isNewer(latest: String, current: String): Boolean {
        val l = parseVersion(latest) ?: return false
        val c = parseVersion(current) ?: return false
        return !l.preRelease && l > c
    }

    /**
     * Reads the answer of GitHub's `releases/latest`. Null when it is not a release that can be
     * offered: not JSON, a draft, a pre-release, or a tag that is not a version.
     */
    fun parseLatestRelease(body: String): LatestRelease? {
        val obj = try {
            Json.parseToJsonElement(body) as? JsonObject
        } catch (_: IllegalArgumentException) {
            null
        } ?: return null
        if (obj.boolean("draft") || obj.boolean("prerelease")) return null
        val version = obj.string("tag_name")?.let(::parseVersion)?.takeIf { !it.preRelease } ?: return null
        return LatestRelease(version, releaseUrl(obj.string("html_url")))
    }

    /** Only a page under this project's releases is opened; anything else becomes the fallback. */
    fun releaseUrl(url: String?): String {
        if (url == null || !url.startsWith(RELEASES_PREFIX)) return FALLBACK_RELEASE_URL
        val path = url.removePrefix(RELEASES_PREFIX)
        return if (releasePath.matches(path) && ".." !in path) url else FALLBACK_RELEASE_URL
    }

    /**
     * Whether a check is due at [now]: 24 hours after the last success, 1 hour after a failure
     * that came later than it. Times are epoch milliseconds, null for "never". A time in the
     * future (the clock was set back) counts as due.
     */
    fun isCheckDue(now: Long, lastSuccess: Long?, lastFailure: Long?): Boolean {
        val failedLast = lastFailure != null && (lastSuccess == null || lastFailure > lastSuccess)
        val last = (if (failedLast) lastFailure else lastSuccess) ?: return true
        val interval = if (failedLast) FAILURE_INTERVAL_MS else SUCCESS_INTERVAL_MS
        return now < last || now - last >= interval
    }

    private fun JsonObject.string(key: String): String? =
        (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content

    private fun JsonObject.boolean(key: String): Boolean =
        (this[key] as? JsonPrimitive)?.booleanOrNull == true
}
