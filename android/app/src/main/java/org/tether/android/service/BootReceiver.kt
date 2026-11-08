// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import org.tether.android.AppGraph
import org.tether.android.core.TLog

/** Restarts the service after boot or an app update when the user has paired PCs and "run on boot" is on. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        val result = goAsync()
        CoroutineScope(Dispatchers.Default).launch {
            try {
                val settings = AppGraph.settings.current()
                AppGraph.trust.awaitLoaded()
                val paired = AppGraph.trust.desktops.value.isNotEmpty()
                if (settings.runOnBoot && paired) {
                    TLog.i(TAG, "starting service after ${intent.action}")
                    TetherService.start(context.applicationContext)
                }
            } finally {
                result.finish()
            }
        }
    }

    private companion object {
        const val TAG = "Boot"
    }
}
