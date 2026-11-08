// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.pairing

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import org.tether.android.core.hexToBytes
import org.tether.android.core.toHex

class QrPairingUriTest {
    private val id = "ad75ecdda3a53bf1323b6f6ab6c3ba3c74acf0effb7fc6402e521ab36868a837"

    // 000102..0f as base64url without padding
    private val secretB64 = "AAECAwQFBgcICQoLDA0ODw"

    @Test
    fun `parses the documented form`() {
        val uri = "tether://pair?v=1&id=$id&n=My%20Linux%20PC&a=192.168.1.20:7360&a=10.0.0.5:7360&s=$secretB64"
        val qr = QrPairing.parse(uri)
        assertNotNull(qr)
        qr!!
        assertEquals(1, qr.version)
        assertEquals(id, qr.deviceId)
        assertEquals("My Linux PC", qr.name)
        assertEquals(listOf(HostPort("192.168.1.20", 7360), HostPort("10.0.0.5", 7360)), qr.addresses)
        assertArrayEquals("000102030405060708090a0b0c0d0e0f".hexToBytes(), qr.secret)
    }

    @Test
    fun `accepts padded secret, uppercase id and ipv6 addresses`() {
        val uri = "tether://pair?v=1&id=${id.uppercase()}&n=pc&a=[fe80::1]:7360&a=host.local&s=AAECAwQFBgcICQoLDA0ODw=="
        val qr = QrPairing.parse(uri)!!
        assertEquals(id, qr.deviceId)
        assertEquals(listOf(HostPort("fe80::1", 7360), HostPort("host.local", 7360)), qr.addresses)
        assertEquals(16, qr.secret.size)
    }

    @Test
    fun `rejects wrong scheme, version, id or missing secret`() {
        assertNull(QrPairing.parse("https://pair?v=1&id=$id&a=1.2.3.4:7360&s=$secretB64"))
        assertNull(QrPairing.parse("tether://pair?v=2&id=$id&a=1.2.3.4:7360&s=$secretB64"))
        assertNull(QrPairing.parse("tether://pair?v=1&id=abc&a=1.2.3.4:7360&s=$secretB64"))
        assertNull(QrPairing.parse("tether://pair?v=1&id=$id&a=1.2.3.4:7360"))
        assertNull(QrPairing.parse("tether://other?v=1&id=$id&s=$secretB64"))
        assertNull(QrPairing.parse("not a uri"))
    }

    @Test
    fun `qr proof for the parsed secret matches the spec vector`() {
        val qr = QrPairing.parse("tether://pair?v=1&id=$id&s=$secretB64")!!
        assertEquals(
            "9c62474aca6bd1420e62c94879ee5cb6a2c8fd7ac73d6c451d0c30f5b7596565",
            Sas.qrProof(qr.secret, id).toHex(),
        )
    }

    @Test
    fun `host port parsing`() {
        assertEquals(HostPort("192.168.0.2", 7360), HostPort.parse("192.168.0.2"))
        assertEquals(HostPort("192.168.0.2", 7000), HostPort.parse("192.168.0.2:7000"))
        assertEquals(HostPort("fe80::1", 7360), HostPort.parse("fe80::1"))
        assertEquals(HostPort("fe80::1", 8000), HostPort.parse("[fe80::1]:8000"))
        assertNull(HostPort.parse(""))
        assertNull(HostPort.parse("host:99999"))
        assertNull(HostPort.parse("[fe80::1"))
    }
}
