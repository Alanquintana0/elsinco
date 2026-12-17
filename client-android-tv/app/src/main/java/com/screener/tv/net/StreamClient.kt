package com.screener.tv.net

import android.util.Log
import com.screener.tv.BuildConfig
import com.screener.tv.media.AudioPlayer
import com.screener.tv.media.VideoDecoder
import com.screener.tv.media.round2
import com.screener.tv.media.summarizeSamplesMs
import org.json.JSONObject
import java.io.BufferedReader
import java.io.BufferedWriter
import java.io.InputStreamReader
import java.io.OutputStreamWriter
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.Socket
import java.net.SocketTimeoutException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.abs

class StreamClient(
    private val hostIp: String,
    private val controlPort: Int,
    private val width: Int,
    private val height: Int,
    private val fps: Int,
    private val bitrateKbps: Int,
    private val videoDecoder: VideoDecoder,
    private val onStatus: (String) -> Unit,
    private val onStats: (TelemetrySnapshot) -> Unit,
    private val onError: (String) -> Unit,
) {
    data class TelemetrySnapshot(
        val decodedFps: Int,
        val rxFrames: Int,
        val rxPackets: Int,
        val droppedFrames: Int,
        val droppedWaitingIdr: Int,
        val oooPackets: Int,
        val idrRequests: Int,
        val rttMs: Float,
        val rttMaxMs: Float,
        val reassemblyP50Ms: Float,
        val reassemblyP95Ms: Float,
        val reassemblyMaxMs: Float,
        val rxJitterP95Ms: Float,
        val decodeP50Ms: Float,
        val decodeP95Ms: Float,
        val decodeMaxMs: Float,
        val renderIntervalP50Ms: Float,
        val renderIntervalP95Ms: Float,
        val renderIntervalMaxMs: Float,
        val stuttersGt25Ms: Int,
        val stuttersGt40Ms: Int,
        val decoderQueueMax: Int,
        val audioRxPackets: Int,
        val audioSeqGaps: Int,
        val audioUnderruns: Int,
        val gamepadReady: Boolean,
    )

    private val running = AtomicBoolean(false)
    private var controlSocket: Socket? = null
    private var controlWriter: BufferedWriter? = null
    private val writerLock = Any()

    private var videoSocket: DatagramSocket? = null
    private var audioSocket: DatagramSocket? = null
    private var inputSocket: DatagramSocket? = null
    private var hostAddress: InetAddress? = null
    private var inputPort: Int = Protocol.DEFAULT_INPUT_PORT
    private var audioPlayer: AudioPlayer? = null

    private val gamepadSeqs = Array(Protocol.MAX_CONTROLLERS) { AtomicInteger(1) }
    private val mouseSeq = AtomicInteger(1)
    private val lastRttMs = AtomicLong(0)
    private val lastIdrReqMs = AtomicLong(0)

    // Contadores de telemetría por ventana de 1 segundo
    private val rxFrames = AtomicInteger(0)
    private val rxPackets = AtomicInteger(0)
    private val droppedFrames = AtomicInteger(0)
    private val oooPackets = AtomicInteger(0)
    private val idrRequests = AtomicInteger(0)
    private val audioRxPackets = AtomicInteger(0)
    private val audioSeqGaps = AtomicInteger(0)

    private val netSamplesLock = Any()
    private var reassemblySamplesMs = ArrayList<Float>(128)
    private var rxJitterSamplesMs = ArrayList<Float>(128)
    private var rttSamplesMs = ArrayList<Float>(8)
    private var lastFrameCompletedNs = 0L

    @Volatile
    private var gamepadReady = false
    @Volatile
    private var hostTelemetryEnabled = false

    private val threads = mutableListOf<Thread>()

    private class PendingFrame(
        val frameId: Long,
        val ptsUs: Long,
        val flags: Int,
        val packetCount: Int,
        val createdAtMs: Long,
        val createdAtNs: Long = System.nanoTime(),
    ) {
        val chunks: Array<ByteArray?> = arrayOfNulls(packetCount)
        var receivedCount: Int = 0
        var totalBytes: Int = 0
        var maxSeenIndex: Int = -1
    }

    fun start() {
        if (running.getAndSet(true)) return

        val mainThread = Thread({
            try {
                connectAndRun()
            } catch (e: Exception) {
                if (running.get()) {
                    Log.e(TAG, "Error en StreamClient", e)
                    onError("Error de conexión: ${e.message}")
                }
            }
        }, "screener-control")
        threads.add(mainThread)
        mainThread.start()
    }

    private fun connectAndRun() {
        onStatus("Conectando a $hostIp:$controlPort…")
        val addr = InetAddress.getByName(hostIp)
        hostAddress = addr

        val vSock = DatagramSocket(0).apply {
            receiveBufferSize = 4 * 1024 * 1024
            soTimeout = 500
        }
        val aSock = DatagramSocket(0).apply {
            receiveBufferSize = 256 * 1024
            soTimeout = 500
        }
        val iSock = DatagramSocket()
        videoSocket = vSock
        audioSocket = aSock
        inputSocket = iSock

        val sock = Socket()
        sock.tcpNoDelay = true
        sock.connect(InetSocketAddress(addr, controlPort), 4000)
        controlSocket = sock

        val reader = BufferedReader(InputStreamReader(sock.getInputStream(), Charsets.UTF_8))
        val writer = BufferedWriter(OutputStreamWriter(sock.getOutputStream(), Charsets.UTF_8))
        controlWriter = writer

        val startJson = JSONObject().apply {
            put("type", "START")
            put("video_port", vSock.localPort)
            put("audio_port", aSock.localPort)
            put("width", width)
            put("height", height)
            put("fps", fps)
            put("bitrate_kbps", bitrateKbps)
        }
        sendControlJson(startJson)

        val firstLine = reader.readLine() ?: throw IllegalStateException("Host cerró la conexión")
        val resp = JSONObject(firstLine)
        if (resp.optString("type") != "STARTED") {
            throw IllegalStateException(resp.optString("message", "Respuesta inesperada del host"))
        }

        inputPort = resp.optInt("input_port", Protocol.DEFAULT_INPUT_PORT)
        val audioRate = resp.optInt("audio_sample_rate", 48_000)
        val audioChannels = resp.optInt("audio_channels", 2)
        gamepadReady = resp.optBoolean("gamepad_ready", false)
        hostTelemetryEnabled = resp.optBoolean("telemetry_enabled", false)

        videoDecoder.start()
        audioPlayer = AudioPlayer(audioRate, audioChannels).apply { start() }

        onStatus("Conectado (${width}x$height @ ${fps}fps)")

        val vThread = Thread({ videoReceiveLoop(vSock) }, "screener-video-rx").apply {
            priority = Thread.MAX_PRIORITY
            start()
        }
        val aThread = Thread({ audioReceiveLoop(aSock) }, "screener-audio-rx").apply {
            priority = Thread.NORM_PRIORITY + 2
            start()
        }
        val pingThread = Thread({ pingAndStatsLoop() }, "screener-ping").apply { start() }
        synchronized(threads) {
            threads.add(vThread)
            threads.add(aThread)
            threads.add(pingThread)
        }

        requestIdrIfAllowed(force = true)

        while (running.get()) {
            val line = reader.readLine() ?: break
            val msg = JSONObject(line)
            when (msg.optString("type")) {
                "PONG" -> {
                    val sentTs = msg.optLong("ts", 0L)
                    if (sentTs > 0L) {
                        val rtt = (System.currentTimeMillis() - sentTs).coerceAtLeast(0L)
                        lastRttMs.set(rtt)
                        synchronized(netSamplesLock) {
                            rttSamplesMs.add(rtt.toFloat())
                        }
                    }
                }
                "ERROR" -> {
                    onError(msg.optString("message", "Error del Host PC"))
                }
            }
        }
    }

    private fun videoReceiveLoop(socket: DatagramSocket) {
        val recvBuf = ByteArray(2048)
        val packet = DatagramPacket(recvBuf, recvBuf.size)
        val expectedFrameIntervalMs = 1000f / fps.coerceAtLeast(1)

        // Buffer multi-frame (tolera paquetes UDP reordenados entre frames adyacentes en Wi-Fi)
        val pending = LinkedHashMap<Long, PendingFrame>(8)
        var lastSubmittedFrameId = -1L
        var highestSeenFrameId = -1L

        while (running.get()) {
            try {
                socket.receive(packet)
            } catch (_: SocketTimeoutException) {
                continue
            } catch (_: Exception) {
                if (!running.get()) break
                continue
            }

            val frag = Protocol.decodeVideoPacket(packet.data, packet.length) ?: continue
            rxPackets.incrementAndGet()

            // Descartar fragmentos de frames que ya fueron entregados o expirados
            if (lastSubmittedFrameId >= 0 && frag.frameId <= lastSubmittedFrameId &&
                (lastSubmittedFrameId - frag.frameId) < 10_000
            ) {
                oooPackets.incrementAndGet()
                continue
            }

            if (frag.frameId > highestSeenFrameId) {
                highestSeenFrameId = frag.frameId
            }

            val nowMs = System.currentTimeMillis()
            val entry = pending.getOrPut(frag.frameId) {
                PendingFrame(
                    frameId = frag.frameId,
                    ptsUs = frag.ptsUs,
                    flags = frag.flags,
                    packetCount = frag.packetCount,
                    createdAtMs = nowMs,
                )
            }

            if (frag.packetIndex < entry.maxSeenIndex) {
                oooPackets.incrementAndGet()
            } else {
                entry.maxSeenIndex = frag.packetIndex
            }

            if (frag.packetIndex < entry.chunks.size && entry.chunks[frag.packetIndex] == null) {
                entry.chunks[frag.packetIndex] = frag.payload
                entry.receivedCount++
                entry.totalBytes += frag.payload.size
            }

            if (entry.receivedCount == entry.packetCount) {
                pending.remove(frag.frameId)
                rxFrames.incrementAndGet()

                val completedNs = System.nanoTime()
                val reassemblyMs = (completedNs - entry.createdAtNs) / 1_000_000f
                synchronized(netSamplesLock) {
                    reassemblySamplesMs.add(reassemblyMs)
                    if (lastFrameCompletedNs > 0L && completedNs >= lastFrameCompletedNs) {
                        val deltaMs = (completedNs - lastFrameCompletedNs) / 1_000_000f
                        rxJitterSamplesMs.add(abs(deltaMs - expectedFrameIntervalMs))
                    }
                    lastFrameCompletedNs = completedNs
                }

                // ¿Saltamos algún frame anterior incompleto?
                val missedOlder = lastSubmittedFrameId >= 0 && frag.frameId > lastSubmittedFrameId + 1
                if (missedOlder) {
                    val skipped = (frag.frameId - lastSubmittedFrameId - 1).coerceAtMost(10).toInt()
                    droppedFrames.addAndGet(skipped)
                    if ((entry.flags and Protocol.VIDEO_FLAG_KEYFRAME) == 0) {
                        videoDecoder.resetForKeyframe()
                        requestIdrIfAllowed(force = false)
                    }
                }

                val iter = pending.entries.iterator()
                while (iter.hasNext()) {
                    val old = iter.next().value
                    if (old.frameId < frag.frameId) {
                        iter.remove()
                    }
                }

                val frameBytes = ByteArray(entry.totalBytes)
                var offset = 0
                for (chunk in entry.chunks) {
                    if (chunk != null) {
                        System.arraycopy(chunk, 0, frameBytes, offset, chunk.size)
                        offset += chunk.size
                    }
                }

                lastSubmittedFrameId = frag.frameId
                videoDecoder.submitFrame(frameBytes, entry.ptsUs, entry.flags)
            } else if (pending.size > 4) {
                val iter = pending.entries.iterator()
                var expiredAny = false
                while (iter.hasNext()) {
                    val old = iter.next().value
                    if (highestSeenFrameId - old.frameId >= 3 || nowMs - old.createdAtMs > 50L) {
                        iter.remove()
                        droppedFrames.incrementAndGet()
                        expiredAny = true
                    }
                }
                if (expiredAny) {
                    videoDecoder.resetForKeyframe()
                    requestIdrIfAllowed(force = false)
                }
            }
        }
    }

    private fun audioReceiveLoop(socket: DatagramSocket) {
        val recvBuf = ByteArray(2048)
        val packet = DatagramPacket(recvBuf, recvBuf.size)
        var lastAudioSeq = -1L

        while (running.get()) {
            try {
                socket.receive(packet)
            } catch (_: SocketTimeoutException) {
                continue
            } catch (_: Exception) {
                if (!running.get()) break
                continue
            }

            val audioPkt = Protocol.decodeAudioPacket(packet.data, packet.length) ?: continue
            audioRxPackets.incrementAndGet()
            if (lastAudioSeq >= 0L && audioPkt.seq > lastAudioSeq + 1L) {
                audioSeqGaps.addAndGet((audioPkt.seq - lastAudioSeq - 1L).coerceAtMost(50L).toInt())
            }
            if (audioPkt.seq > lastAudioSeq || lastAudioSeq < 0L) {
                lastAudioSeq = audioPkt.seq
            }
            audioPlayer?.writePcm(audioPkt.pcm)
        }
    }

    private fun pingAndStatsLoop() {
        while (running.get()) {
            try {
                Thread.sleep(1000)
            } catch (_: InterruptedException) {
                break
            }
            if (!running.get()) break

            val ping = JSONObject().apply {
                put("type", "PING")
                put("ts", System.currentTimeMillis())
            }
            sendControlJson(ping)

            val dec = videoDecoder.consumeTelemetry()
            val rxF = rxFrames.getAndSet(0)
            val rxP = rxPackets.getAndSet(0)
            val drops = droppedFrames.getAndSet(0)
            val ooo = oooPackets.getAndSet(0)
            val idrReqs = idrRequests.getAndSet(0)
            val audRx = audioRxPackets.getAndSet(0)
            val audGaps = audioSeqGaps.getAndSet(0)
            val audUnderruns = audioPlayer?.consumeUnderrunDelta() ?: 0

            val reassemblyList: List<Float>
            val jitterList: List<Float>
            val rttList: List<Float>
            synchronized(netSamplesLock) {
                reassemblyList = reassemblySamplesMs
                jitterList = rxJitterSamplesMs
                rttList = rttSamplesMs
                reassemblySamplesMs = ArrayList(128)
                rxJitterSamplesMs = ArrayList(128)
                rttSamplesMs = ArrayList(8)
            }

            val (reP50, reP95, reMax) = summarizeSamplesMs(reassemblyList)
            val (_, jitP95, _) = summarizeSamplesMs(jitterList)
            val rttAvg = if (rttList.isNotEmpty()) round2(rttList.average().toFloat()) else lastRttMs.get().toFloat()
            val rttMax = if (rttList.isNotEmpty()) round2(rttList.max()) else rttAvg

            val snapshot = TelemetrySnapshot(
                decodedFps = dec.decodedFps,
                rxFrames = rxF,
                rxPackets = rxP,
                droppedFrames = drops,
                droppedWaitingIdr = dec.droppedWaitingIdr,
                oooPackets = ooo,
                idrRequests = idrReqs,
                rttMs = rttAvg,
                rttMaxMs = rttMax,
                reassemblyP50Ms = reP50,
                reassemblyP95Ms = reP95,
                reassemblyMaxMs = reMax,
                rxJitterP95Ms = jitP95,
                decodeP50Ms = dec.decodeP50Ms,
                decodeP95Ms = dec.decodeP95Ms,
                decodeMaxMs = dec.decodeMaxMs,
                renderIntervalP50Ms = dec.renderP50Ms,
                renderIntervalP95Ms = dec.renderP95Ms,
                renderIntervalMaxMs = dec.renderMaxMs,
                stuttersGt25Ms = dec.stuttersGt25Ms,
                stuttersGt40Ms = dec.stuttersGt40Ms,
                decoderQueueMax = dec.queueMax,
                audioRxPackets = audRx,
                audioSeqGaps = audGaps,
                audioUnderruns = audUnderruns,
                gamepadReady = gamepadReady,
            )

            onStats(snapshot)

            if (BuildConfig.DEBUG || hostTelemetryEnabled) {
                sendTelemetryToHost(snapshot)
            }
        }
    }

    private fun sendTelemetryToHost(s: TelemetrySnapshot) {
        val statsJson = JSONObject().apply {
            put("decoded_fps", s.decodedFps)
            put("rx_frames", s.rxFrames)
            put("rx_packets", s.rxPackets)
            put("dropped_frames", s.droppedFrames)
            put("dropped_waiting_idr", s.droppedWaitingIdr)
            put("ooo_packets", s.oooPackets)
            put("idr_requests", s.idrRequests)
            put("rtt_ms", s.rttMs.toDouble())
            put("rtt_max_ms", s.rttMaxMs.toDouble())
            put("reassembly_p50_ms", s.reassemblyP50Ms.toDouble())
            put("reassembly_p95_ms", s.reassemblyP95Ms.toDouble())
            put("reassembly_max_ms", s.reassemblyMaxMs.toDouble())
            put("rx_jitter_p95_ms", s.rxJitterP95Ms.toDouble())
            put("decode_p50_ms", s.decodeP50Ms.toDouble())
            put("decode_p95_ms", s.decodeP95Ms.toDouble())
            put("decode_max_ms", s.decodeMaxMs.toDouble())
            put("render_interval_p50_ms", s.renderIntervalP50Ms.toDouble())
            put("render_interval_p95_ms", s.renderIntervalP95Ms.toDouble())
            put("render_interval_max_ms", s.renderIntervalMaxMs.toDouble())
            put("stutters_gt_25ms", s.stuttersGt25Ms)
            put("stutters_gt_40ms", s.stuttersGt40Ms)
            put("decoder_queue_max", s.decoderQueueMax)
            put("audio_rx_packets", s.audioRxPackets)
            put("audio_seq_gaps", s.audioSeqGaps)
            put("audio_underruns", s.audioUnderruns)
        }
        sendControlJson(
            JSONObject().apply {
                put("type", "TELEMETRY")
                put("stats", statsJson)
            },
        )
    }

    fun sendGamepadState(state: Protocol.GamepadState, controllerIndex: Int = 0) {
        if (!running.get()) return
        val sock = inputSocket ?: return
        val addr = hostAddress ?: return
        val slot = controllerIndex.coerceIn(0, Protocol.MAX_CONTROLLERS - 1)
        val seq = gamepadSeqs[slot].getAndIncrement()

        val payload = ByteArray(Protocol.GAMEPAD_PACKET_LEN)
        Protocol.encodeGamepadPacket(seq, state, payload, slot)

        inputSendExecutor.execute {
            try {
                val pkt = DatagramPacket(payload, payload.size, addr, inputPort)
                sock.send(pkt)
            } catch (_: Exception) {
            }
        }
    }

    fun sendMouseState(state: Protocol.MouseState) {
        if (!running.get()) return
        val sock = inputSocket ?: return
        val addr = hostAddress ?: return
        val seq = mouseSeq.getAndIncrement()

        val payload = ByteArray(Protocol.MOUSE_PACKET_LEN)
        Protocol.encodeMousePacket(seq, state, payload)

        inputSendExecutor.execute {
            try {
                val pkt = DatagramPacket(payload, payload.size, addr, inputPort)
                sock.send(pkt)
            } catch (_: Exception) {
            }
        }
    }

    private fun requestIdrIfAllowed(force: Boolean) {
        val now = System.currentTimeMillis()
        val prev = lastIdrReqMs.get()
        if (force || now - prev >= 200L) {
            lastIdrReqMs.set(now)
            idrRequests.incrementAndGet()
            sendControlJson(JSONObject().put("type", "REQUEST_IDR"))
        }
    }

    private fun sendControlJson(json: JSONObject) {
        synchronized(writerLock) {
            try {
                val w = controlWriter ?: return
                w.write(json.toString())
                w.write("\n")
                w.flush()
            } catch (_: Exception) {
            }
        }
    }

    fun stop() {
        if (!running.getAndSet(false)) return
        sendControlJson(JSONObject().put("type", "STOP"))

        try {
            controlSocket?.close()
        } catch (_: Exception) {
        }
        try {
            videoSocket?.close()
        } catch (_: Exception) {
        }
        try {
            audioSocket?.close()
        } catch (_: Exception) {
        }
        try {
            inputSocket?.close()
        } catch (_: Exception) {
        }

        audioPlayer?.stop()
        audioPlayer = null
        videoDecoder.stop()
    }

    companion object {
        private const val TAG = "ScreenerStreamClient"
        private val inputSendExecutor = java.util.concurrent.Executors.newSingleThreadExecutor { r ->
            Thread(r, "screener-input-tx").apply {
                isDaemon = true
                priority = Thread.MAX_PRIORITY
            }
        }
    }
}
