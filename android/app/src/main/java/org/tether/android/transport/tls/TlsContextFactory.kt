// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport.tls

import org.tether.android.core.identity.Identity
import org.tether.android.core.sha256
import org.tether.android.core.toHex
import org.tether.android.transport.Protocol
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
import java.security.Principal
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.cert.X509Certificate
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLEngine
import javax.net.ssl.SSLHandshakeException
import javax.net.ssl.SSLServerSocket
import javax.net.ssl.SSLSocket
import javax.net.ssl.X509ExtendedKeyManager

/**
 * Builds the single TLS 1.3 context used for both the listening socket and dialled
 * connections. Mutual auth, ALPN `tether/1`, and the TOFU trust manager.
 */
class TlsContextFactory(private val identity: Identity) {

    private val keyManager = object : X509ExtendedKeyManager() {
        private val alias = Identity.ALIAS
        override fun getClientAliases(keyType: String?, issuers: Array<out Principal>?) = arrayOf(alias)
        override fun chooseClientAlias(keyType: Array<out String>?, issuers: Array<out Principal>?, socket: Socket?) = alias
        override fun chooseEngineClientAlias(keyType: Array<out String>?, issuers: Array<out Principal>?, engine: SSLEngine?) = alias
        override fun getServerAliases(keyType: String?, issuers: Array<out Principal>?) = arrayOf(alias)
        override fun chooseServerAlias(keyType: String?, issuers: Array<out Principal>?, socket: Socket?) = alias
        override fun chooseEngineServerAlias(keyType: String?, issuers: Array<out Principal>?, engine: SSLEngine?) = alias
        override fun getCertificateChain(alias: String?): Array<X509Certificate> = arrayOf(identity.certificate)
        override fun getPrivateKey(alias: String?): PrivateKey = identity.privateKey
    }

    val sslContext: SSLContext = SSLContext.getInstance("TLSv1.3").apply {
        init(arrayOf(keyManager), arrayOf(TetherTrustManager()), SecureRandom())
    }

    /** Creates the listening socket bound to all interfaces. Caller configures each accepted socket via [prepareServerSide]. */
    fun serverSocket(port: Int = Protocol.PORT): SSLServerSocket {
        val server = sslContext.serverSocketFactory.createServerSocket() as SSLServerSocket
        server.reuseAddress = true
        server.enabledProtocols = arrayOf("TLSv1.3")
        server.needClientAuth = true
        server.bind(InetSocketAddress("0.0.0.0", port))
        return server
    }

    /** Applies protocol/ALPN/client-auth parameters to an accepted socket and runs the handshake. */
    @Throws(IOException::class)
    fun prepareServerSide(socket: SSLSocket, handshakeTimeoutMs: Int = Protocol.HELLO_TIMEOUT_MS): SSLSocket {
        socket.useClientMode = false
        applyParameters(socket, clientAuth = true)
        socket.soTimeout = handshakeTimeoutMs
        socket.startHandshake()
        requireAlpn(socket)
        return socket
    }

    /** Dials [address] with a connect timeout, completes the handshake, and verifies ALPN. */
    @Throws(IOException::class)
    fun connect(address: InetSocketAddress, timeoutMs: Int = Protocol.CONNECT_TIMEOUT_MS): SSLSocket {
        val socket = sslContext.socketFactory.createSocket() as SSLSocket
        try {
            socket.useClientMode = true
            applyParameters(socket, clientAuth = false)
            socket.connect(address, timeoutMs)
            socket.soTimeout = timeoutMs
            socket.startHandshake()
            requireAlpn(socket)
            return socket
        } catch (e: IOException) {
            runCatching { socket.close() }
            throw e
        }
    }

    private fun applyParameters(socket: SSLSocket, clientAuth: Boolean) {
        socket.enabledProtocols = arrayOf("TLSv1.3")
        val params = socket.sslParameters
        params.protocols = arrayOf("TLSv1.3")
        params.applicationProtocols = arrayOf(Protocol.ALPN)
        if (clientAuth) params.needClientAuth = true
        socket.sslParameters = params
        socket.tcpNoDelay = true
        socket.keepAlive = true
    }

    private fun requireAlpn(socket: SSLSocket) {
        val negotiated = socket.applicationProtocol
        if (negotiated != Protocol.ALPN) {
            runCatching { socket.close() }
            throw SSLHandshakeException("peer did not negotiate ALPN ${Protocol.ALPN} (got '${negotiated ?: ""}')")
        }
    }

    companion object {
        /** Device id of the peer on an established TLS socket: SHA-256 of its SPKI DER. */
        fun peerFingerprint(socket: SSLSocket): Pair<String, X509Certificate> {
            val certs = socket.session.peerCertificates
            if (certs.size != 1) throw SSLHandshakeException("peer presented ${certs.size} certificates")
            val cert = certs[0] as X509Certificate
            return sha256(cert.publicKey.encoded).toHex() to cert
        }
    }
}
