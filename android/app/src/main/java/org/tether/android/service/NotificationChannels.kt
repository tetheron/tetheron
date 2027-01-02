// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.service

import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import org.tether.android.R

object NotificationChannels {
    const val STATUS = "status"
    const val PAIRING = "pairing"
    const val TRANSFERS = "transfers"
    const val RING = "ring"
    const val UPDATES = "updates"

    fun create(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(
            NotificationChannel(STATUS, context.getString(R.string.channel_status_name), NotificationManager.IMPORTANCE_LOW).apply {
                description = context.getString(R.string.channel_status_desc)
                setShowBadge(false)
            },
        )
        nm.createNotificationChannel(
            NotificationChannel(PAIRING, context.getString(R.string.channel_pairing_name), NotificationManager.IMPORTANCE_HIGH).apply {
                description = context.getString(R.string.channel_pairing_desc)
            },
        )
        nm.createNotificationChannel(
            NotificationChannel(TRANSFERS, context.getString(R.string.channel_transfers_name), NotificationManager.IMPORTANCE_DEFAULT).apply {
                description = context.getString(R.string.channel_transfers_desc)
            },
        )
        nm.createNotificationChannel(
            NotificationChannel(RING, context.getString(R.string.channel_ring_name), NotificationManager.IMPORTANCE_HIGH).apply {
                description = context.getString(R.string.channel_ring_desc)
                setSound(null, null)
                enableVibration(false)
                setBypassDnd(true)
            },
        )
        nm.createNotificationChannel(
            NotificationChannel(UPDATES, context.getString(R.string.channel_updates_name), NotificationManager.IMPORTANCE_LOW).apply {
                description = context.getString(R.string.channel_updates_desc)
                setShowBadge(false)
            },
        )
    }
}
