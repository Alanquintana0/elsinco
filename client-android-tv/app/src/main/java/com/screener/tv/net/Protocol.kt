package com.screener.tv.net

import java.nio.ByteBuffer
import java.nio.ByteOrder

object Protocol {
    const val DISCOVERY_PORT = 47999
    const val DEFAULT_CONTROL_PORT = 48000
    const val DEFAULT_VIDEO_PORT = 48001
    const val DEFAULT_INPUT_PORT = 48002
    const val DEFAULT_AUDIO_PORT = 48003

    val DISCOVERY_REQUEST: ByteArray = "SCREENER_DISCOVER_V1".toByteArray(Charsets.UTF_8)
    const val DISCOVERY_RESPONSE_MAGIC = "SCREENER_HOST_V1"

    const val VIDEO_MAGIC: Short = 0x5356 // "SV"
    const val AUDIO_MAGIC: Short = 0x5341 // "SA"
    const val GAMEPAD_MAGIC: Short = 0x5347 // "SG"
    const val MOUSE_MAGIC: Short = 0x534D // "SM"

    const val VIDEO_HEADER_LEN = 22
    const val AUDIO_HEADER_LEN = 16
    const val GAMEPAD_PACKET_LEN = 22
    const val MOUSE_PACKET_LEN = 18
    const val MAX_CONTROLLERS = 4

    const val MOUSE_BTN_LEFT = 0x01
    const val MOUSE_BTN_RIGHT = 0x02

    const val VIDEO_FLAG_KEYFRAME = 0x01
    const val VIDEO_FLAG_CODEC_CONFIG = 0x02

    // Máscara de bits XInput / ViGEmBus (idéntica a host-windows/src/protocol.rs)
    const val BTN_DPAD_UP = 0x0001
    const val BTN_DPAD_DOWN = 0x0002
    const val BTN_DPAD_LEFT = 0x0004
    const val BTN_DPAD_RIGHT = 0x0008
    const val BTN_START = 0x0010
    const val BTN_BACK = 0x0020
    const val BTN_L3 = 0x0040
    const val BTN_R3 = 0x0080
    const val BTN_LB = 0x0100
    const val BTN_RB = 0x0200
    const val BTN_GUIDE = 0x0400
    const val BTN_TOUCHPAD = 0x0800
    const val BTN_A = 0x1000
    const val BTN_B = 0x2000
    const val BTN_X = 0x4000
    const val BTN_Y = 0x8000

    data class VideoFragment(
        val frameId: Long,
        val ptsUs: Long,
        val packetIndex: Int,
        val packetCount: Int,
        val flags: Int,
        val payload: ByteArray,
    )

    data class AudioPacket(
        val seq: Long,
        val ptsUs: Long,
        val pcm: ByteArray,
    )

    data class GamepadState(
        val buttons: Int = 0,
        val leftTrigger: Int = 0,
        val rightTrigger: Int = 0,
        val thumbLx: Short = 0,
        val thumbLy: Short = 0,
        val thumbRx: Short = 0,
        val thumbRy: Short = 0,
    )

    data class MouseState(
        val absX: Int,
        val absY: Int,
        val buttons: Int = 0,
        val scrollY: Short = 0,
        val scrollX: Short = 0,
    )

    fun decodeVideoPacket(data: ByteArray, length: Int): VideoFragment? {
        if (length < VIDEO_HEADER_LEN) return null
        val buf = ByteBuffer.wrap(data, 0, length).order(ByteOrder.BIG_ENDIAN)
        val magic = buf.short
        if (magic != VIDEO_MAGIC) return null

        val frameId = buf.int.toLong() and 0xFFFFFFFFL
        val ptsUs = buf.long
        val packetIndex = buf.short.toInt() and 0xFFFF
        val packetCount = buf.short.toInt() and 0xFFFF
        val flags = buf.get().toInt() and 0xFF
        buf.get() // reserved
        val payloadLen = buf.short.toInt() and 0xFFFF

        if (packetCount <= 0 || packetIndex >= packetCount) return null
        if (VIDEO_HEADER_LEN + payloadLen > length) return null

        val payload = ByteArray(payloadLen)
        buf.get(payload)

        return VideoFragment(
            frameId = frameId,
            ptsUs = ptsUs,
            packetIndex = packetIndex,
            packetCount = packetCount,
            flags = flags,
            payload = payload,
        )
    }

    fun decodeAudioPacket(data: ByteArray, length: Int): AudioPacket? {
        if (length < AUDIO_HEADER_LEN) return null
        val buf = ByteBuffer.wrap(data, 0, length).order(ByteOrder.BIG_ENDIAN)
        val magic = buf.short
        if (magic != AUDIO_MAGIC) return null

        val seq = buf.int.toLong() and 0xFFFFFFFFL
        val ptsUs = buf.long
        val payloadLen = buf.short.toInt() and 0xFFFF

        if (AUDIO_HEADER_LEN + payloadLen > length) return null
        val pcm = ByteArray(payloadLen)
        buf.get(pcm)
        return AudioPacket(seq = seq, ptsUs = ptsUs, pcm = pcm)
    }

    fun encodeGamepadPacket(
        seq: Int,
        state: GamepadState,
        out: ByteArray,
        controllerIndex: Int = 0,
    ) {
        val buf = ByteBuffer.wrap(out, 0, GAMEPAD_PACKET_LEN).order(ByteOrder.BIG_ENDIAN)
        buf.putShort(GAMEPAD_MAGIC)
        buf.putInt(seq)
        buf.putShort(state.buttons.toShort())
        buf.put(state.leftTrigger.coerceIn(0, 255).toByte())
        buf.put(state.rightTrigger.coerceIn(0, 255).toByte())
        buf.putShort(state.thumbLx)
        buf.putShort(state.thumbLy)
        buf.putShort(state.thumbRx)
        buf.putShort(state.thumbRy)
        buf.putInt(controllerIndex.coerceIn(0, MAX_CONTROLLERS - 1))
    }

    fun encodeMousePacket(seq: Int, state: MouseState, out: ByteArray) {
        val buf = ByteBuffer.wrap(out, 0, MOUSE_PACKET_LEN).order(ByteOrder.BIG_ENDIAN)
        buf.putShort(MOUSE_MAGIC)
        buf.putInt(seq)
        buf.putShort(state.absX.coerceIn(0, 65535).toShort())
        buf.putShort(state.absY.coerceIn(0, 65535).toShort())
        buf.put(state.buttons.toByte())
        buf.put(1.toByte()) // flags: move_active
        buf.putShort(state.scrollY)
        buf.putShort(state.scrollX)
        buf.putShort(0) // reserved
    }
}
