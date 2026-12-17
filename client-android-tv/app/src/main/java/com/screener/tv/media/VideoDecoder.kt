package com.screener.tv.media

import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.util.Log
import android.view.Surface
import com.screener.tv.net.Protocol
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.roundToInt

data class DecoderTelemetry(
    val decodedFps: Int,
    val decodeP50Ms: Float,
    val decodeP95Ms: Float,
    val decodeMaxMs: Float,
    val renderP50Ms: Float,
    val renderP95Ms: Float,
    val renderMaxMs: Float,
    val stuttersGt25Ms: Int,
    val stuttersGt40Ms: Int,
    val queueMax: Int,
    val droppedWaitingIdr: Int,
)

internal fun summarizeSamplesMs(samples: List<Float>): Triple<Float, Float, Float> {
    if (samples.isEmpty()) return Triple(0f, 0f, 0f)
    val sorted = samples.sorted()
    val n = sorted.size
    val p50 = sorted[((n - 1) * 0.50f).roundToInt().coerceIn(0, n - 1)]
    val p95 = sorted[((n - 1) * 0.95f).roundToInt().coerceIn(0, n - 1)]
    val max = sorted[n - 1]
    return Triple(round2(p50), round2(p95), round2(max))
}

internal fun round2(v: Float): Float = (v * 100f).roundToInt() / 100f

class VideoDecoder(
    private val surface: Surface,
    private val width: Int,
    private val height: Int,
    private val fps: Int = 60,
) {
    private var codec: MediaCodec? = null
    private val running = AtomicBoolean(false)
    private var outputThread: Thread? = null

    @Volatile
    private var waitingForKeyframe = true

    private val decodedFrames = AtomicLong(0)
    private val droppedWaitingIdr = AtomicInteger(0)
    private val inFlightCount = AtomicInteger(0)
    private val maxQueueDepth = AtomicInteger(0)
    private val stuttersGt25Ms = AtomicInteger(0)
    private val stuttersGt40Ms = AtomicInteger(0)

    private val statsLock = Any()
    private val enqueueTimesNs = object : LinkedHashMap<Long, Long>(64, 0.75f, false) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Long, Long>?): Boolean = size > 64
    }
    private var decodeLatenciesMs = ArrayList<Float>(128)
    private var renderIntervalsMs = ArrayList<Float>(128)
    private var lastRenderNs = 0L

    fun start() {
        if (running.getAndSet(true)) return

        val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height).apply {
            setInteger(MediaFormat.KEY_FRAME_RATE, fps)
            setInteger(MediaFormat.KEY_PRIORITY, 0)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
            }
            try {
                setInteger(MediaFormat.KEY_OPERATING_RATE, fps * 2)
            } catch (_: Exception) {
            }
        }

        val decoder = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
        try {
            decoder.configure(format, surface, null, 0)
        } catch (e: Exception) {
            Log.w(TAG, "Reintentando configuración MediaCodec sin hints extra: ${e.message}")
            val fallback = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height)
            decoder.configure(fallback, surface, null, 0)
        }
        decoder.start()
        codec = decoder
        waitingForKeyframe = true
        synchronized(statsLock) {
            enqueueTimesNs.clear()
            decodeLatenciesMs.clear()
            renderIntervalsMs.clear()
            lastRenderNs = 0L
        }

        outputThread = Thread({ drainOutputLoop(decoder) }, "screener-video-out").apply {
            priority = Thread.MAX_PRIORITY
            start()
        }
        Log.i(TAG, "VideoDecoder H.264 hardware iniciado (${width}x$height @ ${fps}fps)")
    }

    fun submitFrame(data: ByteArray, ptsUs: Long, flags: Int) {
        if (!running.get()) return
        val decoder = codec ?: return

        val isKeyframe = (flags and Protocol.VIDEO_FLAG_KEYFRAME) != 0
        if (waitingForKeyframe) {
            if (!isKeyframe) {
                droppedWaitingIdr.incrementAndGet()
                return
            }
            waitingForKeyframe = false
        }

        try {
            val inputIndex = decoder.dequeueInputBuffer(8_000)
            if (inputIndex >= 0) {
                val inputBuf = decoder.getInputBuffer(inputIndex) ?: return
                inputBuf.clear()
                if (data.size <= inputBuf.capacity()) {
                    inputBuf.put(data)
                    val codecFlags = if (isKeyframe) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0
                    val enqueuedAtNs = System.nanoTime()
                    synchronized(statsLock) {
                        enqueueTimesNs[ptsUs] = enqueuedAtNs
                    }
                    decoder.queueInputBuffer(inputIndex, 0, data.size, ptsUs, codecFlags)
                    val depth = inFlightCount.incrementAndGet()
                    updateMaxQueueDepth(depth)
                } else {
                    decoder.queueInputBuffer(inputIndex, 0, 0, ptsUs, 0)
                }
            }
        } catch (e: Exception) {
            Log.w(TAG, "Error encolando frame en MediaCodec: ${e.message}")
            waitingForKeyframe = true
        }
    }

    fun resetForKeyframe() {
        waitingForKeyframe = true
    }

    fun consumeTelemetry(): DecoderTelemetry {
        val fpsCount = decodedFrames.getAndSet(0).toInt()
        val waitingIdr = droppedWaitingIdr.getAndSet(0)
        val queueMax = maxQueueDepth.getAndSet(inFlightCount.get().coerceAtLeast(0))
        val st25 = stuttersGt25Ms.getAndSet(0)
        val st40 = stuttersGt40Ms.getAndSet(0)

        val decSamples: List<Float>
        val renSamples: List<Float>
        synchronized(statsLock) {
            decSamples = decodeLatenciesMs
            renSamples = renderIntervalsMs
            decodeLatenciesMs = ArrayList(128)
            renderIntervalsMs = ArrayList(128)
        }

        val (decP50, decP95, decMax) = summarizeSamplesMs(decSamples)
        val (renP50, renP95, renMax) = summarizeSamplesMs(renSamples)

        return DecoderTelemetry(
            decodedFps = fpsCount,
            decodeP50Ms = decP50,
            decodeP95Ms = decP95,
            decodeMaxMs = decMax,
            renderP50Ms = renP50,
            renderP95Ms = renP95,
            renderMaxMs = renMax,
            stuttersGt25Ms = st25,
            stuttersGt40Ms = st40,
            queueMax = queueMax,
            droppedWaitingIdr = waitingIdr,
        )
    }

    private fun updateMaxQueueDepth(depth: Int) {
        while (true) {
            val prev = maxQueueDepth.get()
            if (depth <= prev || maxQueueDepth.compareAndSet(prev, depth)) break
        }
    }

    private fun drainOutputLoop(decoder: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        val peekInfo = MediaCodec.BufferInfo()
        while (running.get()) {
            try {
                var outIndex = decoder.dequeueOutputBuffer(info, 5_000)
                if (outIndex >= 0) {
                    // Drenar cualquier frame más nuevo ya decodificado para no acumular cola en SurfaceFlinger
                    while (true) {
                        val nextIdx = decoder.dequeueOutputBuffer(peekInfo, 0)
                        if (nextIdx < 0) break
                        decoder.releaseOutputBuffer(outIndex, false)
                        val prev = inFlightCount.decrementAndGet()
                        if (prev < 0) inFlightCount.set(0)
                        synchronized(statsLock) {
                            enqueueTimesNs.remove(info.presentationTimeUs)
                        }
                        outIndex = nextIdx
                        info.presentationTimeUs = peekInfo.presentationTimeUs
                    }

                    val nowNs = System.nanoTime()
                    val depthBeforeRelease = inFlightCount.get()
                    val tooCloseWhileQueued = synchronized(statsLock) {
                        depthBeforeRelease >= 2 && lastRenderNs > 0L && (nowNs - lastRenderNs) < 9_000_000L
                    }

                    if (tooCloseWhileQueued) {
                        decoder.releaseOutputBuffer(outIndex, false)
                        val prev = inFlightCount.decrementAndGet()
                        if (prev < 0) inFlightCount.set(0)
                        synchronized(statsLock) {
                            enqueueTimesNs.remove(info.presentationTimeUs)
                        }
                    } else {
                        decoder.releaseOutputBuffer(outIndex, true)
                        decodedFrames.incrementAndGet()

                        val prev = inFlightCount.decrementAndGet()
                        if (prev < 0) inFlightCount.set(0)

                        synchronized(statsLock) {
                            val enqNs = enqueueTimesNs.remove(info.presentationTimeUs)
                            if (enqNs != null && nowNs >= enqNs) {
                                decodeLatenciesMs.add((nowNs - enqNs) / 1_000_000f)
                            }
                            if (lastRenderNs > 0L && nowNs >= lastRenderNs) {
                                val dtMs = (nowNs - lastRenderNs) / 1_000_000f
                                renderIntervalsMs.add(dtMs)
                                if (dtMs > 25f) stuttersGt25Ms.incrementAndGet()
                                if (dtMs > 40f) stuttersGt40Ms.incrementAndGet()
                            }
                            lastRenderNs = nowNs
                        }
                    }
                }
            } catch (_: IllegalStateException) {
                if (!running.get()) break
            } catch (e: Exception) {
                if (!running.get()) break
                Log.w(TAG, "Error en salida MediaCodec: ${e.message}")
            }
        }
    }

    fun stop() {
        if (!running.getAndSet(false)) return
        try {
            outputThread?.join(500)
        } catch (_: InterruptedException) {
        }
        outputThread = null
        try {
            codec?.stop()
        } catch (_: Exception) {
        }
        try {
            codec?.release()
        } catch (_: Exception) {
        }
        codec = null
    }

    companion object {
        private const val TAG = "ScreenerVideoDecoder"
    }
}
