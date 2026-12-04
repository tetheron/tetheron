// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.transport.tls

import android.annotation.SuppressLint
import java.net.Socket
import java.security.cert.CertificateException
import java.security.cert.X509Certificate
import javax.net.ssl.SSLEngine
import javax.net.ssl.X509ExtendedTrustManager

/**
 * Verification per docs/reference/protocol.md: the peer must present exactly one self-signed
 * certificate with an EC key. Dates, names and chains are never checked. Whether the
 * key is *trusted* (paired) is decided after the handshake from the fingerprint, by
 * the session layer; this class only makes sure the handshake can complete so the
 * TOFU "unpaired" state is reachable.
 */
// Intentional: Tether pins raw public keys (docs/reference/protocol.md). Chains, names and dates are
// meaningless for self-signed device certificates; trust is decided by fingerprint after the handshake.
@SuppressLint("CustomX509TrustManager")
class TetherTrustManager : X509ExtendedTrustManager() {

    private fun verify(chain: Array<out X509Certificate>?) {
        if (chain == null || chain.size != 1) {
            throw CertificateException("peer must present exactly one certificate (got ${chain?.size ?: 0})")
        }
        val cert = chain[0]
        if (cert.publicKey.algorithm != "EC") {
            throw CertificateException("peer key must be EC, got ${cert.publicKey.algorithm}")
        }
        try {
            cert.verify(cert.publicKey)
        } catch (e: Exception) {
            throw CertificateException("peer certificate is not self-signed", e)
        }
    }

    override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?) = verify(chain)
    override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?, socket: Socket?) = verify(chain)
    override fun checkClientTrusted(chain: Array<out X509Certificate>?, authType: String?, engine: SSLEngine?) = verify(chain)
    override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?) = verify(chain)
    override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?, socket: Socket?) = verify(chain)
    override fun checkServerTrusted(chain: Array<out X509Certificate>?, authType: String?, engine: SSLEngine?) = verify(chain)

    /** Empty: we do not restrict the CAs a client may use; any self-signed key is accepted. */
    override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
}
