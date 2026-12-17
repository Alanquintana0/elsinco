package com.screener.tv.media

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.os.Build
import android.util.Log

class AudioPlayer(
    private val sampleRate: Int = 48_000,
    private val channels: Int = 2,
) {
    private var track: AudioTrack? = null
    private var lastUnderrunCount: Int = 0
    private var startedPlayback: Boolean = false
    private var prebufferBytes: Int = 0
    private var lastWriteMs: Long = 0L

    fun start() {
        if (track != null) return

        val channelMask = if (channels == 1) {
            AudioFormat.CHANNEL_OUT_MONO
        } else {
            AudioFormat.CHANNEL_OUT_STEREO
        }

        val minBuf = AudioTrack.getMinBufferSize(
            sampleRate,
            channelMask,
            AudioFormat.ENCODING_PCM_16BIT,
        ).coerceAtLeast(3840)

        // Buffer ~60ms (48kHz * 2ch * 2B = 192 B/ms) + pre-buffer de 20ms para absorber jitter Wi-Fi
        val targetBuf = minBuf.coerceAtLeast(11520)

        val attributes = AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_GAME)
            .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
            .build()

        val format = AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setSampleRate(sampleRate)
            .setChannelMask(channelMask)
            .build()

        val builder = AudioTrack.Builder()
            .setAudioAttributes(attributes)
            .setAudioFormat(format)
            .setBufferSizeInBytes(targetBuf)
            .setTransferMode(AudioTrack.MODE_STREAM)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            builder.setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
        }

        val audioTrack = builder.build()
        lastUnderrunCount = 0
        startedPlayback = false
        prebufferBytes = 0
        lastWriteMs = 0L
        track = audioTrack
        Log.i(TAG, "AudioTrack preparado (prebuffer ${PREBUFFER_TARGET_BYTES}B): ${sampleRate}Hz ${channels}ch buffer=$targetBuf bytes")
    }

    fun writePcm(pcm: ByteArray) {
        val t = track ?: return
        try {
            val nowMs = System.currentTimeMillis()
            if (startedPlayback && lastWriteMs > 0L && (nowMs - lastWriteMs) > 60L) {
                t.pause()
                t.flush()
                startedPlayback = false
                prebufferBytes = 0
            }
            t.write(pcm, 0, pcm.size, AudioTrack.WRITE_NON_BLOCKING)
            lastWriteMs = nowMs
            if (!startedPlayback) {
                prebufferBytes += pcm.size
                if (prebufferBytes >= PREBUFFER_TARGET_BYTES) {
                    t.play()
                    startedPlayback = true
                }
            }
        } catch (e: Exception) {
            Log.w(TAG, "Error escribiendo audio PCM: ${e.message}")
        }
    }

    fun consumeUnderrunDelta(): Int {
        val t = track ?: return 0
        return try {
            val current = t.underrunCount
            val delta = (current - lastUnderrunCount).coerceAtLeast(0)
            lastUnderrunCount = current
            delta
        } catch (_: Exception) {
            0
        }
    }

    fun stop() {
        val t = track ?: return
        track = null
        lastUnderrunCount = 0
        startedPlayback = false
        prebufferBytes = 0
        lastWriteMs = 0L
        try {
            t.pause()
            t.flush()
            t.release()
        } catch (_: Exception) {
        }
    }

    companion object {
        private const val TAG = "ScreenerAudioPlayer"
        private const val PREBUFFER_TARGET_BYTES = 3840 // 20 ms (4 paquetes de 5 ms)
    }
}
