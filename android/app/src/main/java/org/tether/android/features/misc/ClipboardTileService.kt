// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.misc

import android.app.PendingIntent
import android.content.Intent
import android.service.quicksettings.Tile
import android.service.quicksettings.TileService
import org.tether.android.AppGraph

/** Quick Settings "Send clipboard" tile; the click opens [ClipboardSendActivity], which does the reading. */
class ClipboardTileService : TileService() {
    override fun onStartListening() {
        super.onStartListening()
        qsTile?.let { tile ->
            val connected = runCatching { AppGraph.clipboard.targets().size }.getOrDefault(0)
            tile.state = if (connected > 0) Tile.STATE_ACTIVE else Tile.STATE_INACTIVE
            tile.label = getString(org.tether.android.R.string.tile_send_clipboard)
            tile.subtitle = if (connected > 0) {
                resources.getQuantityString(org.tether.android.R.plurals.tile_connected, connected, connected)
            } else {
                getString(org.tether.android.R.string.tile_not_connected)
            }
            tile.updateTile()
        }
    }

    override fun onClick() {
        super.onClick()
        val intent = Intent(this, ClipboardSendActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
        val pi = PendingIntent.getActivity(this, 30, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        startActivityAndCollapse(pi)
    }
}
