// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.ui

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.tether.android.AppGraph
import org.tether.android.core.TLog
import org.tether.android.discovery.DiscoveredDesktop
import org.tether.android.pairing.HostPort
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
    fun connectAndPair(target: DiscoveredDesktop) = run("Connecting to ${target.name}…") {
        val session = connect(target.addresses, target.id.ifEmpty { null }, target.name)
        afterConnect(session, qr = null)
    }

    fun pairWithQr(qr: QrPairing) = run("Connecting to ${qr.name.ifBlank { "your PC" }}…") {
        val addresses = resolve(qr.addresses)
        if (addresses.isEmpty()) throw UnknownHostException("The QR code contains no reachable address")
        val session = connect(addresses, qr.deviceId, qr.name)
        afterConnect(session, qr)
    }

    fun connectManual(text: String) {
        val hp = HostPort.parse(text)
        if (hp == null) {
            _status.value = Status.Error("Enter an address like 192.168.1.20 or myhost:7360")
            return
        }
        run("Connecting to $hp…") {
            val addresses = resolve(listOf(hp))
            if (addresses.isEmpty()) throw UnknownHostException("Could not resolve ${hp.host}")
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
                _status.value = Status.Error(e.message ?: "Connection failed")
            }
        }
    }

    private suspend fun connect(addresses: List<InetSocketAddress>, expectedId: String?, name: String): Session {
        val result = AppGraph.engine.connectTo(addresses, expectedId)
        return result.getOrElse { e ->
            throw java.io.IOException("Could not reach $name: ${e.message ?: "no response"}")
        }
    }

    private suspend fun afterConnect(session: Session, qr: QrPairing?) {
        if (session.isPaired) {
            _status.value = Status.Connected(session.peer?.name ?: "PC")
            return
        }
        AppGraph.pairing.reset()
        AppGraph.pairing.start(session, qr)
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

    private companion object {
        const val TAG = "UiFlow"
    }
}
