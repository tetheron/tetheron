// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.pairing

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Test
import org.tether.android.core.hexToBytes
import org.tether.android.core.toHex

/** Test vectors from docs/reference/protocol.md, "Pairing > Test vectors". */
class SasTest {
    private val fp1 = "5b7ad2d123b4cbc97dddc13b75f67df2f68a9150930c9476d059ea53e9b0c915"
    private val fp2 = "ad75ecdda3a53bf1323b6f6ab6c3ba3c74acf0effb7fc6402e521ab36868a837"
    private val nonce1 = "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f".hexToBytes()
    private val nonce2 = "202122232425262728292a2b2c2d2e2f303132333435363738393a3b3c3d3e3f".hexToBytes()

    @Test
    fun `vector 1 yields 574987`() {
        assertEquals("574987", Sas.compute(fp1, nonce1, fp2, nonce2))
    }

    @Test
    fun `argument order does not matter`() {
        assertEquals(Sas.compute(fp1, nonce1, fp2, nonce2), Sas.compute(fp2, nonce2, fp1, nonce1))
    }

    @Test
    fun `vector 2 all-zero and all-ff fingerprints yield 477672`() {
        val fpA = "00".repeat(32)
        val fpB = "ff".repeat(32)
        val zero = ByteArray(32)
        assertEquals("477672", Sas.compute(fpA, zero, fpB, zero))
        assertEquals("477672", Sas.compute(fpB, zero, fpA, zero))
    }

    @Test
    fun `nonces are bound to their fingerprint`() {
        // Swapping which nonce belongs to which device must change the result.
        assertNotEquals(Sas.compute(fp1, nonce1, fp2, nonce2), Sas.compute(fp1, nonce2, fp2, nonce1))
    }

    @Test
    fun `sas is always six digits`() {
        val sas = Sas.compute(fp1, Sas.randomNonce(), fp2, Sas.randomNonce())
        assertEquals(6, sas.length)
        assertEquals(true, sas.all { it.isDigit() })
    }

    @Test
    fun `commitment vectors`() {
        assertEquals("66a4afea77ccb7ea321fc850087c37d356be3802a57f8c885fbdceb0cdb5670d", Sas.commitment(fp1, nonce1).toHex())
        assertEquals("8ed40feca49d245f35fdc2266e6cb4c50ce0fa6a9da4da6f1462148b4224fb65", Sas.commitment(fp2, nonce2).toHex())
    }

    @Test
    fun `commitment binds the device id and the nonce`() {
        assertNotEquals(Sas.commitment(fp1, nonce1).toHex(), Sas.commitment(fp2, nonce1).toHex())
        assertNotEquals(Sas.commitment(fp1, nonce1).toHex(), Sas.commitment(fp1, nonce2).toHex())
        assertEquals(32, Sas.commitment(fp1, nonce1).size)
    }

    @Test
    fun `qr proof vector`() {
        val secret = "000102030405060708090a0b0c0d0e0f".hexToBytes()
        assertEquals(
            "9c62474aca6bd1420e62c94879ee5cb6a2c8fd7ac73d6c451d0c30f5b7596565",
            Sas.qrProof(secret, fp2).toHex(),
        )
    }
}
