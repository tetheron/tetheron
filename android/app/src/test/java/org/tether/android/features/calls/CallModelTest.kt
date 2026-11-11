// SPDX-License-Identifier: GPL-3.0-or-later
package org.tether.android.features.calls

import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.tether.proto.v1.AudioRoute
import org.tether.proto.v1.Call
import org.tether.proto.v1.CallDirection
import org.tether.proto.v1.CallStatus

class CallModelTest {
    // ---- Mapping ---------------------------------------------------------------------

    @Test
    fun `telecom states map to wire statuses`() {
        assertEquals(CallStatus.CALL_STATUS_RINGING, CallMapping.status(android.telecom.Call.STATE_RINGING))
        assertEquals(CallStatus.CALL_STATUS_RINGING, CallMapping.status(android.telecom.Call.STATE_SIMULATED_RINGING))
        assertEquals(CallStatus.CALL_STATUS_DIALING, CallMapping.status(android.telecom.Call.STATE_DIALING))
        assertEquals(CallStatus.CALL_STATUS_DIALING, CallMapping.status(android.telecom.Call.STATE_CONNECTING))
        assertEquals(CallStatus.CALL_STATUS_DIALING, CallMapping.status(android.telecom.Call.STATE_SELECT_PHONE_ACCOUNT))
        assertEquals(CallStatus.CALL_STATUS_ACTIVE, CallMapping.status(android.telecom.Call.STATE_ACTIVE))
        assertEquals(CallStatus.CALL_STATUS_HOLDING, CallMapping.status(android.telecom.Call.STATE_HOLDING))
        assertEquals(CallStatus.CALL_STATUS_ENDED, CallMapping.status(android.telecom.Call.STATE_DISCONNECTED))
        assertEquals(CallStatus.CALL_STATUS_ENDED, CallMapping.status(android.telecom.Call.STATE_DISCONNECTING))
        assertNull("call screening is invisible", CallMapping.status(android.telecom.Call.STATE_AUDIO_PROCESSING))
        assertNull(CallMapping.status(99))
    }

    @Test
    fun `directions and routes map`() {
        assertEquals(CallDirection.CALL_DIRECTION_INCOMING, CallMapping.direction(android.telecom.Call.Details.DIRECTION_INCOMING))
        assertEquals(CallDirection.CALL_DIRECTION_OUTGOING, CallMapping.direction(android.telecom.Call.Details.DIRECTION_OUTGOING))
        assertEquals(CallDirection.CALL_DIRECTION_UNSPECIFIED, CallMapping.direction(android.telecom.Call.Details.DIRECTION_UNKNOWN))
        assertEquals(AudioRoute.AUDIO_ROUTE_BLUETOOTH, CallMapping.routeForEndpoint(android.telecom.CallEndpoint.TYPE_BLUETOOTH))
        assertEquals(AudioRoute.AUDIO_ROUTE_SPEAKER, CallMapping.routeForEndpoint(android.telecom.CallEndpoint.TYPE_SPEAKER))
        assertEquals(AudioRoute.AUDIO_ROUTE_PHONE, CallMapping.routeForEndpoint(android.telecom.CallEndpoint.TYPE_EARPIECE))
        assertEquals(AudioRoute.AUDIO_ROUTE_PHONE, CallMapping.routeForEndpoint(android.telecom.CallEndpoint.TYPE_WIRED_HEADSET))
        assertEquals(AudioRoute.AUDIO_ROUTE_UNSPECIFIED, CallMapping.routeForEndpoint(android.telecom.CallEndpoint.TYPE_STREAMING))
        assertEquals(listOf(android.telecom.CallEndpoint.TYPE_BLUETOOTH), CallMapping.endpointTypesFor(AudioRoute.AUDIO_ROUTE_BLUETOOTH))
        assertEquals(AudioRoute.AUDIO_ROUTE_BLUETOOTH, CallMapping.routeForAudioDevice(android.media.AudioDeviceInfo.TYPE_BLUETOOTH_SCO))
        assertEquals(AudioRoute.AUDIO_ROUTE_SPEAKER, CallMapping.routeForAudioDevice(android.media.AudioDeviceInfo.TYPE_BUILTIN_SPEAKER))
        assertEquals(AudioRoute.AUDIO_ROUTE_PHONE, CallMapping.routeForAudioDevice(android.media.AudioDeviceInfo.TYPE_BUILTIN_EARPIECE))
    }

    @Test
    fun `dial numbers are validated`() {
        assertTrue(CallMapping.isDialable("+91 98765 43210"))
        assertTrue(CallMapping.isDialable("*#06#1"))
        assertTrue(CallMapping.isDialable("(555) 123-4567,,1"))
        assertFalse(CallMapping.isDialable(""))
        assertFalse(CallMapping.isDialable("*#*#"))
        assertFalse(CallMapping.isDialable("tel:123"))
        assertFalse(CallMapping.isDialable("1".repeat(65)))
    }

    // ---- Tracker ---------------------------------------------------------------------

    private var nextId = 0
    private val tracker = CallTracker { "id${++nextId}" }

    private fun raw(key: Any, status: CallStatus, start: Long = 10, number: String = "123") =
        RawCall(key, number, status, CallDirection.CALL_DIRECTION_INCOMING, start, 0, 1)

    @Test
    fun `ids are stable across updates`() {
        tracker.update(listOf(raw("a", CallStatus.CALL_STATUS_RINGING)))
        val first = tracker.snapshot().single().id
        tracker.commit()
        tracker.update(listOf(raw("a", CallStatus.CALL_STATUS_ACTIVE)))
        val second = tracker.snapshot().single()
        assertEquals(first, second.id)
        assertEquals(CallStatus.CALL_STATUS_ACTIVE, second.raw.status)
        assertEquals("a", tracker.keyFor(first))
    }

    @Test
    fun `vanished call is emitted ENDED exactly once`() {
        tracker.update(listOf(raw("a", CallStatus.CALL_STATUS_ACTIVE)))
        tracker.commit()
        tracker.update(emptyList())
        val ended = tracker.snapshot().single()
        assertEquals(CallStatus.CALL_STATUS_ENDED, ended.raw.status)
        assertEquals("id1", ended.id)
        assertFalse(tracker.hasLiveCalls)
        tracker.commit()
        tracker.update(emptyList())
        assertTrue(tracker.snapshot().isEmpty())
    }

    @Test
    fun `lingering disconnected telecom call is not repeated`() {
        tracker.update(listOf(raw("a", CallStatus.CALL_STATUS_ACTIVE)))
        tracker.commit()
        tracker.update(listOf(raw("a", CallStatus.CALL_STATUS_ENDED)))
        assertEquals(CallStatus.CALL_STATUS_ENDED, tracker.snapshot().single().raw.status)
        tracker.commit()
        tracker.update(listOf(raw("a", CallStatus.CALL_STATUS_ENDED)))
        assertTrue(tracker.snapshot().isEmpty())
        tracker.update(emptyList()) // onCallRemoved
        assertTrue(tracker.snapshot().isEmpty())
    }

    @Test
    fun `a call that rings and ends before a push still appears once`() {
        tracker.update(listOf(raw("a", CallStatus.CALL_STATUS_RINGING)))
        tracker.update(emptyList())
        val snap = tracker.snapshot()
        assertEquals(1, snap.size)
        assertEquals(CallStatus.CALL_STATUS_ENDED, snap[0].raw.status)
    }

    @Test
    fun `two calls are ordered by start time`() {
        tracker.update(listOf(raw("b", CallStatus.CALL_STATUS_RINGING, start = 20), raw("a", CallStatus.CALL_STATUS_HOLDING, start = 5)))
        assertEquals(listOf("a", "b"), tracker.snapshot().map { it.raw.key })
    }

    // ---- Push policy -----------------------------------------------------------------

    private fun call(id: String, status: CallStatus) = Call(id = id, status = status)

    @Test
    fun `identical states are not re-sent`() {
        val flags = true to true
        val s = listOf(call("1", CallStatus.CALL_STATUS_RINGING))
        assertFalse("nothing to say before the first call", CallStatePolicy.shouldSend(null, emptyList(), null, flags))
        assertTrue(CallStatePolicy.shouldSend(null, s, null, flags))
        assertFalse(CallStatePolicy.shouldSend(s, s.toList(), flags, flags))
        assertTrue("flag change is a change", CallStatePolicy.shouldSend(s, s, flags, true to false))
        assertTrue(CallStatePolicy.shouldSend(s, listOf(call("1", CallStatus.CALL_STATUS_ACTIVE)), flags, flags))
    }

    @Test
    fun `no empty list after the ENDED frame`() {
        val flags = true to true
        val ended = listOf(call("1", CallStatus.CALL_STATUS_ENDED))
        assertFalse(CallStatePolicy.shouldSend(ended, emptyList(), flags, flags))
        assertTrue(CallStatePolicy.shouldSend(listOf(call("1", CallStatus.CALL_STATUS_ACTIVE)), emptyList(), flags, flags))
    }

    // ---- Telephony fallback ----------------------------------------------------------

    private var key = 0
    private val model = TelephonyCallModel(subId = 2) { "k${++key}" }

    @Test
    fun `incoming call rings, is answered and ends`() {
        model.onState(TelephonyCallModel.IDLE, 0)
        model.onNumber(TelephonyCallModel.RINGING, "+4912345", 50) // broadcast before the callback
        model.onState(TelephonyCallModel.RINGING, 100)
        val ringing = model.calls().single()
        assertEquals(CallStatus.CALL_STATUS_RINGING, ringing.status)
        assertEquals(CallDirection.CALL_DIRECTION_INCOMING, ringing.direction)
        assertEquals("+4912345", ringing.number)
        assertEquals(2, ringing.subId)
        model.onState(TelephonyCallModel.OFFHOOK, 900)
        val active = model.calls().single()
        assertEquals(ringing.key, active.key)
        assertEquals(CallStatus.CALL_STATUS_ACTIVE, active.status)
        assertEquals(900L, active.connectedMs)
        model.onState(TelephonyCallModel.IDLE, 2000)
        assertTrue(model.calls().isEmpty())
    }

    @Test
    fun `number arriving after the callback fills the ringing call`() {
        model.onState(TelephonyCallModel.IDLE, 0)
        model.onState(TelephonyCallModel.RINGING, 100)
        assertEquals("", model.calls().single().number)
        model.onNumber(TelephonyCallModel.RINGING, "555", 120)
        assertEquals("555", model.calls().single().number)
    }

    @Test
    fun `stale number hints are ignored`() {
        model.onState(TelephonyCallModel.IDLE, 0)
        model.onNumber(TelephonyCallModel.RINGING, "555", 0)
        model.onState(TelephonyCallModel.RINGING, 10_000)
        assertEquals("", model.calls().single().number)
    }

    @Test
    fun `outgoing call uses the pending dial number`() {
        model.onState(TelephonyCallModel.IDLE, 0)
        model.notePendingDial("0800123", 10)
        model.onState(TelephonyCallModel.OFFHOOK, 200)
        val c = model.calls().single()
        assertEquals("0800123", c.number)
        assertEquals(CallDirection.CALL_DIRECTION_OUTGOING, c.direction)
        assertEquals(CallStatus.CALL_STATUS_ACTIVE, c.status)
    }

    @Test
    fun `already offhook at registration has unknown direction`() {
        model.onState(TelephonyCallModel.OFFHOOK, 5)
        assertEquals(CallDirection.CALL_DIRECTION_UNSPECIFIED, model.calls().single().direction)
    }

    @Test
    fun `call waiting puts the first call on hold when answered`() {
        model.onState(TelephonyCallModel.IDLE, 0)
        model.onState(TelephonyCallModel.RINGING, 10)
        model.onState(TelephonyCallModel.OFFHOOK, 20)
        model.onState(TelephonyCallModel.RINGING, 30)
        assertEquals(listOf(CallStatus.CALL_STATUS_ACTIVE, CallStatus.CALL_STATUS_RINGING), model.calls().map { it.status })
        model.onState(TelephonyCallModel.OFFHOOK, 40)
        assertEquals(listOf(CallStatus.CALL_STATUS_HOLDING, CallStatus.CALL_STATUS_ACTIVE), model.calls().map { it.status })
    }

    @Test
    fun `repeated identical states are ignored`() {
        model.onState(TelephonyCallModel.IDLE, 0)
        model.onState(TelephonyCallModel.RINGING, 10)
        val k = model.calls().single().key
        model.onState(TelephonyCallModel.RINGING, 20)
        assertEquals(k, model.calls().single().key)
    }

    // ---- Throttle --------------------------------------------------------------------

    @Test
    fun `throttle runs first request at once and coalesces the rest`() {
        val scope = TestScope(StandardTestDispatcher())
        val runs = ArrayList<Long>()
        val throttle = PushThrottle(scope, 200, clock = { scope.testScheduler.currentTime }) { runs += scope.testScheduler.currentTime }
        throttle.request()
        scope.runCurrent()
        assertEquals(listOf(0L), runs)
        scope.advanceTimeBy(50)
        repeat(5) { throttle.request() }
        scope.runCurrent()
        assertEquals("coalesced and delayed", 1, runs.size)
        scope.advanceTimeBy(151)
        assertEquals(listOf(0L, 200L), runs)
        scope.advanceTimeBy(1_000)
        assertEquals("no extra runs without requests", 2, runs.size)
        throttle.request()
        scope.runCurrent()
        assertEquals(1_201L, runs.last())
    }

    @Test
    fun `throttle survives a failing action`() {
        val scope = TestScope(StandardTestDispatcher())
        var calls = 0
        var errors = 0
        val throttle = PushThrottle(scope, 200, clock = { scope.testScheduler.currentTime }, onError = { errors++ }) {
            calls++
            error("boom")
        }
        throttle.request()
        scope.runCurrent()
        throttle.request()
        scope.advanceTimeBy(300)
        assertEquals(2, calls)
        assertEquals(2, errors)
    }
}
