// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui

import androidx.annotation.StringRes
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import android.content.Context
import org.tether.android.AppGraph
import org.tether.android.R
import org.tether.android.core.TLog
import org.tether.android.discovery.DiscoveredDesktop
import org.tether.android.pairing.HostPort
import org.tether.android.pairing.PairingReason
import org.tether.android.pairing.PairingState
import org.tether.android.pairing.QrPairing
import org.tether.android.transport.Session
import java.net.InetSocketAddress
import java.net.UnknownHostException

/**
 * Drives the UI-initiated connect / pair flows on the app scope so they survive
 * navigation and rotation. Screens observe [status].
 */
class PairingFlowController(private val scope: CoroutineScope) {
    sealed interface Status {
        data object Idle : Status
        data class Busy(val message: String) : Status
        data class Error(val message: String) : Status

        /** Connected to a desktop that was already paired; nothing to pair. */
        data class Connected(val name: String) : Status
    }

    private val _status = MutableStateFlow<Status>(Status.Idle)
    val status: StateFlow<Status> = _status.asStateFlow()
    private var job: Job? = null

    fun clear() {
        _status.value = Status.Idle
    }

    /** Connect; start SAS pairing unless the desktop is already trusted. */
    fun connectAndPair(target: DiscoveredDesktop) = run(text(R.string.find_pc_connecting, target.name)) {
        val session = connect(target.addresses, target.id.ifEmpty { null }, target.name)
        afterConnect(session, qr = null)
    }

    fun pairWithQr(qr: QrPairing) = run(if (qr.name.isBlank()) text(R.string.find_pc_connecting_unnamed) else text(R.string.find_pc_connecting, qr.name)) {
        val addresses = resolve(qr.addresses)
        if (addresses.isEmpty()) throw UnknownHostException(text(R.string.find_pc_error_qr_no_address))
        val session = connect(addresses, qr.deviceId, qr.name)
        afterConnect(session, qr)
    }

    fun connectManual(text: String) {
        val hp = HostPort.parse(text)
        if (hp == null) {
            _status.value = Status.Error(text(R.string.find_pc_error_address))
            return
        }
        run(text(R.string.find_pc_connecting, hp.toString())) {
            val addresses = resolve(listOf(hp))
            if (addresses.isEmpty()) throw UnknownHostException(text(R.string.find_pc_error_resolve, hp.host))
            AppGraph.discovery.addManual(addresses.first())
            val session = connect(addresses, null, hp.host)
            afterConnect(session, qr = null)
        }
    }

    private fun run(busyMessage: String, block: suspend () -> Unit) {
        job?.cancel()
        job = scope.launch {
            _status.value = Status.Busy(busyMessage)
            try {
                block()
            } catch (e: Exception) {
                TLog.w(TAG, "flow failed: ${e.message}")
                _status.value = Status.Error(e.message ?: text(R.string.find_pc_error_failed))
            }
        }
    }

    private suspend fun connect(addresses: List<InetSocketAddress>, expectedId: String?, name: String): Session {
        val result = AppGraph.engine.connectTo(addresses, expectedId)
        return result.getOrElse { e ->
            throw java.io.IOException(text(R.string.find_pc_error_unreachable, name, e.message ?: text(R.string.find_pc_error_no_response)))
        }
    }

    private suspend fun afterConnect(session: Session, qr: QrPairing?) {
        if (session.isPaired) {
            _status.value = Status.Connected(session.peer?.name ?: text(R.string.common_pc_fallback))
            return
        }
        AppGraph.pairing.reset()
        AppGraph.pairing.start(session, qr)
        // Refused before anything was sent (the PC is too old for code pairing, wrong PC behind
        // the QR code): no pairing screen comes up, so the reason is shown where the user is.
        val failed = AppGraph.pairing.state.value as? PairingState.Failed
        if (failed != null) {
            AppGraph.pairing.reset()
            _status.value = Status.Error(failed.message(AppGraph.app))
            return
        }
        _status.value = Status.Idle
    }

    private suspend fun resolve(hostPorts: List<HostPort>): List<InetSocketAddress> = withContext(Dispatchers.IO) {
        hostPorts.mapNotNull { hp ->
            try {
                InetSocketAddress(hp.host, hp.port).takeUnless { it.isUnresolved }
            } catch (_: Exception) {
                null
            }
        }
    }

    /** Status texts are shown as they are by the screens, so they are resolved here. */
    private fun text(@StringRes id: Int, vararg args: Any): String = AppGraph.app.getString(id, *args)

    private companion object {
        const val TAG = "UiFlow"
    }
}

/** What to tell the user about a pairing that did not complete. */
fun PairingState.Failed.message(context: Context): String {
    val name = peer?.name
    val start = name ?: context.getString(R.string.pair_peer_fallback)
    val mid = name ?: context.getString(R.string.pair_peer_fallback_mid)
    return when (reason) {
        // From the PC: this phone's version is the old one. Found here: the PC's is.
        PairingReason.UPGRADE ->
            context.getString(if (fromPeer) R.string.pair_fail_upgrade_phone else R.string.pair_fail_upgrade_pc, start)
        PairingReason.RATE -> context.getString(R.string.pair_fail_rate)
        PairingReason.MISMATCH ->
            context.getString(if (qr) R.string.pair_fail_mismatch_qr else R.string.pair_fail_mismatch_code)
        PairingReason.BUSY -> context.getString(R.string.pair_fail_busy, start)
        PairingReason.TIMEOUT -> context.getString(R.string.pair_fail_timeout)
        PairingReason.USER ->
            if (fromPeer) context.getString(R.string.pair_fail_user_pc, mid) else context.getString(R.string.pair_fail_user_phone)
        PairingReason.DISCONNECTED -> context.getString(R.string.pair_fail_disconnected, mid)
        PairingReason.IDENTITY -> context.getString(R.string.pair_fail_identity)
        PairingReason.PROTOCOL -> context.getString(R.string.pair_fail_protocol, start)
        else -> context.getString(R.string.pair_fail_other, reason.take(40))
    }
}
