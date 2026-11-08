// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android

import android.app.Application
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import org.tether.android.service.NotificationChannels

class TetherApp : Application() {
    override fun onCreate() {
        super.onCreate()
        AppGraph.init(this)
        NotificationChannels.create(this)
        // UDP beacons are only sent while the app is visible (docs/protocol.md "Discovery").
        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                AppGraph.beacon.startSending()
                AppGraph.beacon.startListening()
            }

            override fun onStop(owner: LifecycleOwner) {
                AppGraph.beacon.stopSending()
                if (!AppGraph.engine.running.value) AppGraph.beacon.stopListening()
            }
        })
    }
}
