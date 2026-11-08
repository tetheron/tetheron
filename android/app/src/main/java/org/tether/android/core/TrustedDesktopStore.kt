// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.core

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.Json
import java.io.File
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.util.Base64

/** A desktop this phone has paired with. Persisted as JSON in the app's files dir. */
@Serializable
data class TrustedDesktop(
    /** 64-char lowercase hex SHA-256 of the desktop certificate's SPKI. */
    val id: String,
    val name: String,
    /** tether.v1.DeviceKind numeric value. */
    val kind: Int,
    /** PEM-encoded certificate (DER inside). Pinned: only this key is accepted for [id]. */
    val certPem: String,
    val pairedAt: Long,
    /** Last addresses ("host:port") this desktop was reached at, most recent first. */
    val lastAddresses: List<String> = emptyList(),
    val lastSeen: Long = 0L,
) {
    fun certificate(): X509Certificate {
        val body = certPem.lineSequence()
            .filter { it.isNotBlank() && !it.startsWith("-----") }
            .joinToString("")
        val der = Base64.getMimeDecoder().decode(body)
        return CertificateFactory.getInstance("X.509")
            .generateCertificate(der.inputStream()) as X509Certificate
    }

    companion object {
        fun pemOf(der: ByteArray): String {
            val b64 = Base64.getMimeEncoder(64, "\n".toByteArray()).encodeToString(der)
            return "-----BEGIN CERTIFICATE-----\n$b64\n-----END CERTIFICATE-----\n"
        }
    }
}

@Serializable
private data class TrustFile(val version: Int = 1, val desktops: List<TrustedDesktop> = emptyList())

/**
 * Trusted-desktop records. Loaded asynchronously at construction; writers await
 * [ready] implicitly through [mutex]. The [desktops] flow is what the UI observes.
 */
class TrustedDesktopStore(private val file: File, scope: CoroutineScope) {
    private val json = Json { ignoreUnknownKeys = true; prettyPrint = true; encodeDefaults = true }
    private val mutex = Mutex()
    private val _desktops = MutableStateFlow<List<TrustedDesktop>>(emptyList())
    val desktops: StateFlow<List<TrustedDesktop>> = _desktops.asStateFlow()
    private val loaded = CompletableDeferred<Unit>()

    init {
        scope.launch(Dispatchers.IO) {
            try {
                if (file.exists()) {
                    _desktops.value = json.decodeFromString<TrustFile>(file.readText()).desktops
                }
            } catch (e: Exception) {
                TLog.e(TAG, "failed to read trust store; starting empty", e)
            } finally {
                loaded.complete(Unit)
            }
        }
    }

    suspend fun awaitLoaded() = loaded.await()

    fun get(id: String): TrustedDesktop? = _desktops.value.firstOrNull { it.id == id }

    fun isTrusted(id: String): Boolean = get(id) != null

    suspend fun add(desktop: TrustedDesktop) = update { list ->
        list.filterNot { it.id == desktop.id } + desktop
    }

    suspend fun remove(id: String) = update { list -> list.filterNot { it.id == id } }

    suspend fun rename(id: String, name: String) = update { list ->
        list.map { if (it.id == id) it.copy(name = name) else it }
    }

    /** Records a successful contact: bumps lastSeen and moves [address] to the front. */
    suspend fun recordContact(id: String, address: String?, name: String? = null) = update { list ->
        list.map {
            if (it.id != id) it else it.copy(
                lastSeen = System.currentTimeMillis(),
                name = name ?: it.name,
                lastAddresses = if (address == null) it.lastAddresses
                else (listOf(address) + it.lastAddresses.filterNot { a -> a == address }).take(5),
            )
        }
    }

    private suspend fun update(transform: (List<TrustedDesktop>) -> List<TrustedDesktop>) {
        loaded.await()
        mutex.withLock {
            val next = transform(_desktops.value)
            _desktops.value = next
            withContext(Dispatchers.IO) {
                try {
                    val tmp = File(file.parentFile, file.name + ".tmp")
                    tmp.writeText(json.encodeToString(TrustFile(desktops = next)))
                    if (!tmp.renameTo(file)) {
                        file.writeText(json.encodeToString(TrustFile(desktops = next)))
                        tmp.delete()
                    }
                } catch (e: Exception) {
                    TLog.e(TAG, "failed to write trust store", e)
                }
            }
        }
    }

    private companion object {
        const val TAG = "Trust"
    }
}
