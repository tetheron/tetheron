// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.pairing

import org.tether.android.core.hmacSha256
import org.tether.android.core.sha256
import java.security.SecureRandom

/**
 * Short authentication string, nonce commitment and QR proof, exactly per docs/reference/protocol.md "Pairing".
 * Pure JVM; covered by unit tests with the spec's vectors.
 */
object Sas {
    private val PREFIX = "tether-sas-v2".toByteArray(Charsets.US_ASCII)
    const val NONCE_BYTES = 32

    /**
     * sort the two (device_id, nonce) pairs by device_id (ASCII);
     * digest = SHA-256("tether-sas-v2" || fp_lo || fp_hi || nonce_lo || nonce_hi);
     * sas = (first 4 bytes as u32 BE) mod 1_000_000, zero padded to 6 digits.
     */
    fun compute(fpA: String, nonceA: ByteArray, fpB: String, nonceB: ByteArray): String {
        require(nonceA.size == NONCE_BYTES && nonceB.size == NONCE_BYTES) { "nonces must be 32 bytes" }
        val (lo, hi) = if (fpA.compareTo(fpB) <= 0) (fpA to nonceA) to (fpB to nonceB) else (fpB to nonceB) to (fpA to nonceA)
        val digest = sha256(
            PREFIX,
            lo.first.toByteArray(Charsets.US_ASCII),
            hi.first.toByteArray(Charsets.US_ASCII),
            lo.second,
            hi.second,
        )
        val value = ((digest[0].toLong() and 0xff) shl 24) or
            ((digest[1].toLong() and 0xff) shl 16) or
            ((digest[2].toLong() and 0xff) shl 8) or
            (digest[3].toLong() and 0xff)
        return (value % 1_000_000L).toString().padStart(6, '0')
    }

    private val COMMIT_PREFIX = "tether-pair-commit-v1".toByteArray(Charsets.US_ASCII)

    /**
     * Code pairing (ADR-0020): what the initiator sends before it has seen the responder's nonce.
     * commitment = SHA-256("tether-pair-commit-v1" || initiator device id (64 ASCII hex) || nonce).
     */
    fun commitment(initiatorDeviceId: String, nonce: ByteArray): ByteArray {
        require(nonce.size == NONCE_BYTES) { "nonce must be 32 bytes" }
        return sha256(COMMIT_PREFIX, initiatorDeviceId.toByteArray(Charsets.US_ASCII), nonce)
    }

    /** qr_proof = HMAC-SHA256(key = secret, msg = ASCII device_id of the requester). */
    fun qrProof(secret: ByteArray, requesterDeviceId: String): ByteArray =
        hmacSha256(secret, requesterDeviceId.toByteArray(Charsets.US_ASCII))

    fun randomNonce(): ByteArray = ByteArray(NONCE_BYTES).also { SecureRandom().nextBytes(it) }
}
