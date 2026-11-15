// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.enhance

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import org.tether.android.AppGraph
import org.tether.android.core.TLog
import org.tether.android.service.TetherService

/**
 * Receives the one-time link token the desktop sends through adb:
 *
 *     adb shell am broadcast -n org.tether.android/.enhance.AdbLinkReceiver --es token <token>
 *
 * The manifest guards it with `android.permission.DUMP`, which only shell and system
 * hold, so no ordinary app can inject a token. The token is opaque here; it is echoed
 * to the connected desktop(s) as `AdbLink`.
 */
class AdbLinkReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val token = intent.getStringExtra(EXTRA_TOKEN)
        if (token == null || !TOKEN.matches(token)) {
            TLog.w("Enhance", "adb link broadcast without a usable token")
            return
        }
        AppGraph.enhance.onAdbLink(token)
        // The broadcast may be what started the process. The token is then kept for a minute;
        // bring the link up so it can be delivered (allowed from the background while the app
        // is exempt from battery optimisation; otherwise the desktop simply retries later).
        if (!AppGraph.engine.running.value) {
            runCatching { TetherService.start(context.applicationContext) }
                .onFailure { TLog.w("Enhance", "cannot start the service for the adb link: ${it.message}") }
        }
    }

    private companion object {
        const val EXTRA_TOKEN = "token"
        val TOKEN = Regex("[A-Za-z0-9._-]{8,128}")
    }
}
