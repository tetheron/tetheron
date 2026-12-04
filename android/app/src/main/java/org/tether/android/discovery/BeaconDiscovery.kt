// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.discovery

import android.content.Context
import android.net.wifi.WifiManager
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.tether.android.core.TLog
import org.tether.android.transport.Protocol
import org.tether.proto.v1.Beacon
import org.tether.proto.v1.DeviceKind
import java.io.IOException
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.Inet4Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.SocketException

/**
 * UDP beacon per docs/reference/protocol.md "Discovery": listen on 0.0.0.0:7360 for `Beacon`
 * datagrams (holding a multicast lock so the Wi-Fi driver delivers broadcasts) and,
 * while the app is in the foreground, broadcast our own beacon every 5 s.
 */
class BeaconDiscovery(
    context: Context,
    private val repository: DiscoveryRepository,
    private val scope: CoroutineScope,
    private val localId: () -> String,
    private val localName: () -> String,
) {
    private val wifi = context.applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
    private val multicastLock = wifi.createMulticastLock("tether-beacon").apply { setReferenceCounted(false) }

    private var listenJob: Job? = null
    private var sendJob: Job? = null
    @Volatile private var listenSocket: DatagramSocket? = null

    @Synchronized
    fun startListening() {
        if (listenJob?.isActive == true) return
        runCatching { multicastLock.acquire() }
        listenJob = scope.launch(Dispatchers.IO) { listenLoop() }
    }

    @Synchronized
    fun stopListening() {
        listenJob?.cancel()
        listenJob = null
        listenSocket?.close()
        listenSocket = null
        runCatching { if (multicastLock.isHeld) multicastLock.release() }
    }

    /** Beacons are only sent while the app is visible (battery). */
    @Synchronized
    fun startSending() {
        if (sendJob?.isActive == true) return
        sendJob = scope.launch(Dispatchers.IO) { sendLoop() }
    }

    @Synchronized
    fun stopSending() {
        sendJob?.cancel()
        sendJob = null
    }

    private suspend fun listenLoop() {
        var backoff = 1_000L
        while (scope.isActive && listenJob?.isActive == true) {
            try {
                DatagramSocket(null).use { socket ->
                    socket.reuseAddress = true
                    socket.broadcast = true
                    socket.bind(InetSocketAddress("0.0.0.0", Protocol.PORT))
                    listenSocket = socket
                    backoff = 1_000L
                    val buf = ByteArray(2048)
                    while (scope.isActive && !socket.isClosed) {
                        val packet = DatagramPacket(buf, buf.size)
                        socket.receive(packet)
                        handle(packet)
                    }
                }
            } catch (e: SocketException) {
                if (listenJob?.isActive != true) return
                TLog.w(TAG, "beacon socket error: ${e.message}; retry in ${backoff}ms")
            } catch (e: IOException) {
                TLog.w(TAG, "beacon receive error: ${e.message}")
            } finally {
                listenSocket = null
            }
            delay(backoff)
            backoff = (backoff * 2).coerceAtMost(30_000L)
        }
    }

    private fun handle(packet: DatagramPacket) {
        val beacon = try {
            Beacon.ADAPTER.decode(packet.data.copyOfRange(packet.offset, packet.offset + packet.length))
        } catch (_: Exception) {
            return
        }
        val id = beacon.device_id.lowercase()
        if (id.length != 64 || id == localId()) return
        if (beacon.protocol_version != 0 && beacon.protocol_version != Protocol.VERSION) return
        if (beacon.kind == DeviceKind.DEVICE_KIND_PHONE || beacon.kind == DeviceKind.DEVICE_KIND_TABLET) return
        val port = if (beacon.tcp_port in 1..65535) beacon.tcp_port else Protocol.PORT
        val address = InetSocketAddress(packet.address, port)
        repository.report(id, beacon.name, beacon.kind, listOf(address), DiscoverySource.BEACON)
    }

    private suspend fun sendLoop() {
        try {
            DatagramSocket().use { socket ->
                socket.broadcast = true
                while (scope.isActive && sendJob?.isActive == true) {
                    val payload = Beacon.ADAPTER.encode(
                        Beacon(
                            device_id = localId(),
                            name = localName(),
                            kind = DeviceKind.DEVICE_KIND_PHONE,
                            tcp_port = Protocol.PORT,
                            protocol_version = Protocol.VERSION,
                        ),
                    )
                    for (target in broadcastTargets()) {
                        try {
                            socket.send(DatagramPacket(payload, payload.size, target, Protocol.PORT))
                        } catch (e: IOException) {
                            TLog.d(TAG, "beacon send to $target failed: ${e.message}")
                        }
                    }
                    delay(Protocol.BEACON_INTERVAL_MS)
                }
            }
        } catch (e: SocketException) {
            TLog.w(TAG, "beacon sender stopped: ${e.message}")
        }
    }

    /** 255.255.255.255 plus every IPv4 subnet broadcast address of an up, non-loopback interface. */
    private fun broadcastTargets(): List<InetAddress> {
        val targets = LinkedHashSet<InetAddress>()
        targets += InetAddress.getByName("255.255.255.255")
        try {
            NetworkInterface.getNetworkInterfaces()?.toList()?.forEach { nif ->
                if (!nif.isUp || nif.isLoopback || nif.isPointToPoint) return@forEach
                nif.interfaceAddresses.forEach { ia ->
                    val b = ia.broadcast
                    if (b is Inet4Address) targets += b
                }
            }
        } catch (_: SocketException) {
        }
        return targets.toList()
    }

    private companion object {
        const val TAG = "Beacon"
    }
}
