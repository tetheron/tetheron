// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.core.identity

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyInfo
import android.security.keystore.KeyProperties
import org.tether.android.core.TLog
import org.tether.android.core.sha256
import org.tether.android.core.toHex
import java.math.BigInteger
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.SecureRandom
import java.security.cert.X509Certificate
import java.security.spec.ECGenParameterSpec
import java.util.Calendar
import java.util.Date
import javax.security.auth.x500.X500Principal

/**
 * The phone's long-lived identity: an EC P-256 key pair held in AndroidKeyStore
 * with a self-signed certificate. The device id is the lowercase hex SHA-256 of
 * the certificate's SubjectPublicKeyInfo DER (`cert.publicKey.encoded`), exactly
 * as the desktop computes it (docs/reference/protocol.md, "Transport").
 */
class Identity private constructor(
    val certificate: X509Certificate,
    val privateKey: PrivateKey,
) {
    val deviceId: String = sha256(certificate.publicKey.encoded).toHex()
    val certificateDer: ByteArray get() = certificate.encoded

    companion object {
        const val ALIAS = "tether-identity"
        private const val KEYSTORE = "AndroidKeyStore"
        private const val TAG = "Identity"

        /**
         * Loads the identity, generating it on first use. Blocking (key generation
         * can take hundreds of milliseconds); call from [kotlinx.coroutines.Dispatchers.IO].
         */
        fun load(): Identity {
            val ks = KeyStore.getInstance(KEYSTORE).apply { load(null) }
            if (ks.containsAlias(ALIAS) && supportsTlsSigning(ks) == false) {
                // Keys created by early builds only allowed SHA-256. Conscrypt signs the TLS
                // CertificateVerify through a NONEwithECDSA upcall, which such keys reject with
                // KeyStoreException "Incompatible digest". Regenerate (nothing can be paired yet).
                // Only a *positive* "lacks DIGEST_NONE" answer regenerates: a transient KeyStore
                // error must never throw away an identity that paired desktops trust.
                TLog.w(TAG, "identity key lacks DIGEST_NONE; regenerating")
                ks.deleteEntry(ALIAS)
            }
            if (!ks.containsAlias(ALIAS)) {
                TLog.i(TAG, "generating new identity key")
                generate()
            }
            val entry = ks.getEntry(ALIAS, null) as? KeyStore.PrivateKeyEntry
                ?: error("keystore entry '$ALIAS' is not a private key")
            val cert = entry.certificate as X509Certificate
            return Identity(cert, entry.privateKey).also {
                TLog.i(TAG, "device id ${it.deviceId}")
            }
        }

        /** True/false when the KeyInfo could be read; null when KeyStore failed (keep the key). */
        private fun supportsTlsSigning(ks: KeyStore): Boolean? = try {
            val key = ks.getKey(ALIAS, null) as PrivateKey
            val info = KeyFactory.getInstance(key.algorithm, KEYSTORE).getKeySpec(key, KeyInfo::class.java)
            info.digests.contains(KeyProperties.DIGEST_NONE)
        } catch (e: Exception) {
            TLog.w(TAG, "cannot inspect the identity key; keeping it", e)
            null
        }

        private fun generate() {
            val now = Calendar.getInstance()
            val notBefore = now.time
            val notAfter: Date = (now.clone() as Calendar).apply { add(Calendar.YEAR, 20) }.time
            val serial = BigInteger(64, SecureRandom()).setBit(0)
            val spec = KeyGenParameterSpec.Builder(
                ALIAS,
                KeyProperties.PURPOSE_SIGN or KeyProperties.PURPOSE_VERIFY,
            )
                .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                // DIGEST_NONE is required: Conscrypt hands TLS 1.3 CertificateVerify signing to
                // AndroidKeyStore as a pre-hashed NONEwithECDSA operation.
                .setDigests(KeyProperties.DIGEST_NONE, KeyProperties.DIGEST_SHA256)
                .setCertificateSubject(X500Principal("CN=Tether"))
                .setCertificateSerialNumber(serial)
                .setCertificateNotBefore(notBefore)
                .setCertificateNotAfter(notAfter)
                .build()
            val kpg = KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, KEYSTORE)
            kpg.initialize(spec)
            kpg.generateKeyPair()
        }
    }
}
