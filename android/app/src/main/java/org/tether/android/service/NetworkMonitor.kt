// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.service

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.os.Handler
import android.os.Looper
import org.tether.android.core.TLog

/** Debounced default-network callback that nudges the engine to reconnect. */
class NetworkMonitor(context: Context, private val onChanged: () -> Unit) {
    private val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
    private val handler = Handler(Looper.getMainLooper())
    private var registered = false
    private var lastNetwork: Network? = null
    private val fire = Runnable { onChanged() }

    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onAvailable(network: Network) {
            if (network != lastNetwork) {
                lastNetwork = network
                schedule("available")
            }
        }

        override fun onLost(network: Network) {
            if (network == lastNetwork) lastNetwork = null
            schedule("lost")
        }

        override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) {
            if (network == lastNetwork) schedule("link changed")
        }
    }

    fun start() {
        if (registered) return
        try {
            cm.registerDefaultNetworkCallback(callback)
            registered = true
        } catch (e: Exception) {
            TLog.w(TAG, "network callback registration failed", e)
        }
    }

    fun stop() {
        if (!registered) return
        runCatching { cm.unregisterNetworkCallback(callback) }
        handler.removeCallbacks(fire)
        registered = false
    }

    private fun schedule(why: String) {
        TLog.d(TAG, "network $why")
        handler.removeCallbacks(fire)
        handler.postDelayed(fire, 1_500)
    }

    private companion object {
        const val TAG = "Network"
    }
}
