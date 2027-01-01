// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.discovery

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import org.tether.android.core.TLog
import org.tether.android.transport.Protocol
import java.net.InetSocketAddress
import java.util.concurrent.Executor
import java.util.concurrent.Executors

/**
 * DNS-SD via [NsdManager]: registers `_tether._tcp` for this phone and browses for
 * desktops. Uses the API 34 `registerServiceInfoCallback` resolver (the old
 * `resolveService` is deprecated).
 */
class NsdDiscovery(
    context: Context,
    private val repository: DiscoveryRepository,
    private val localId: () -> String,
    private val localName: () -> String,
) {
    private val nsd = context.getSystemService(Context.NSD_SERVICE) as NsdManager
    private val executor: Executor = Executors.newSingleThreadExecutor { r -> Thread(r, "tether-nsd") }
    private val resolveCallbacks = HashMap<String, NsdManager.ServiceInfoCallback>()

    @Volatile private var registration: NsdManager.RegistrationListener? = null
    @Volatile private var discovery: NsdManager.DiscoveryListener? = null

    @Synchronized
    fun start() {
        startRegistration()
        startDiscovery()
    }

    @Synchronized
    fun stop() {
        discovery?.let { runCatching { nsd.stopServiceDiscovery(it) } }
        discovery = null
        registration?.let { runCatching { nsd.unregisterService(it) } }
        registration = null
        synchronized(resolveCallbacks) {
            resolveCallbacks.values.forEach { runCatching { nsd.unregisterServiceInfoCallback(it) } }
            resolveCallbacks.clear()
        }
    }

    /** Re-announce after a name change or network change. */
    @Synchronized
    fun restart() {
        stop()
        start()
    }

    private fun startRegistration() {
        if (registration != null) return
        val info = NsdServiceInfo().apply {
            serviceName = localName().take(60).ifBlank { "Tetheron phone" }
            serviceType = Protocol.SERVICE_TYPE
            port = Protocol.PORT
            setAttribute("id", localId())
            setAttribute("name", localName().take(100))
            setAttribute("kind", "phone")
            setAttribute("pv", Protocol.VERSION.toString())
        }
        val listener = object : NsdManager.RegistrationListener {
            override fun onServiceRegistered(serviceInfo: NsdServiceInfo) {
                TLog.i(TAG, "registered as '${serviceInfo.serviceName}'")
            }

            override fun onRegistrationFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
                TLog.w(TAG, "registration failed: $errorCode")
                registration = null
            }

            override fun onServiceUnregistered(serviceInfo: NsdServiceInfo) = Unit
            override fun onUnregistrationFailed(serviceInfo: NsdServiceInfo, errorCode: Int) = Unit
        }
        registration = listener
        try {
            nsd.registerService(info, NsdManager.PROTOCOL_DNS_SD, listener)
        } catch (e: Exception) {
            TLog.w(TAG, "registerService threw", e)
            registration = null
        }
    }

    private fun startDiscovery() {
        if (discovery != null) return
        val listener = object : NsdManager.DiscoveryListener {
            override fun onDiscoveryStarted(serviceType: String) = TLog.d(TAG, "browsing $serviceType")
            override fun onDiscoveryStopped(serviceType: String) = Unit
            override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
                TLog.w(TAG, "browse failed: $errorCode")
                discovery = null
            }

            override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) = Unit

            override fun onServiceFound(serviceInfo: NsdServiceInfo) {
                if (serviceInfo.serviceName.isNullOrEmpty()) return
                resolve(serviceInfo)
            }

            override fun onServiceLost(serviceInfo: NsdServiceInfo) {
                synchronized(resolveCallbacks) {
                    resolveCallbacks.remove(serviceInfo.serviceName)?.let {
                        runCatching { nsd.unregisterServiceInfoCallback(it) }
                    }
                }
            }
        }
        discovery = listener
        try {
            nsd.discoverServices(Protocol.SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener)
        } catch (e: Exception) {
            TLog.w(TAG, "discoverServices threw", e)
            discovery = null
        }
    }

    private fun resolve(found: NsdServiceInfo) {
        val callback = object : NsdManager.ServiceInfoCallback {
            override fun onServiceInfoCallbackRegistrationFailed(errorCode: Int) {
                TLog.d(TAG, "resolve registration failed for ${found.serviceName}: $errorCode")
                synchronized(resolveCallbacks) { resolveCallbacks.remove(found.serviceName) }
            }

            override fun onServiceUpdated(serviceInfo: NsdServiceInfo) = publish(serviceInfo)

            override fun onServiceLost() {
                synchronized(resolveCallbacks) { resolveCallbacks.remove(found.serviceName) }
            }

            override fun onServiceInfoCallbackUnregistered() = Unit
        }
        synchronized(resolveCallbacks) {
            if (resolveCallbacks.containsKey(found.serviceName)) return
            resolveCallbacks[found.serviceName] = callback
        }
        try {
            nsd.registerServiceInfoCallback(found, executor, callback)
        } catch (e: Exception) {
            TLog.d(TAG, "registerServiceInfoCallback threw for ${found.serviceName}: ${e.message}")
            synchronized(resolveCallbacks) { resolveCallbacks.remove(found.serviceName) }
        }
    }

    private fun publish(info: NsdServiceInfo) {
        val attrs = info.attributes ?: emptyMap()
        fun attr(k: String) = attrs[k]?.let { String(it, Charsets.UTF_8) }
        val id = attr("id")?.lowercase().orEmpty()
        if (id.isEmpty() || id == localId()) return
        if (attr("pv") != null && attr("pv") != Protocol.VERSION.toString()) return
        val kind = Protocol.kindFromLabel(attr("kind"))
        val port = if (info.port > 0) info.port else Protocol.PORT
        val addresses = info.hostAddresses.map { InetSocketAddress(it, port) }
        if (addresses.isEmpty()) return
        val name = attr("name") ?: info.serviceName ?: id.take(8)
        repository.report(id, name, kind, addresses, DiscoverySource.MDNS)
    }

    private companion object {
        const val TAG = "Nsd"
    }
}
