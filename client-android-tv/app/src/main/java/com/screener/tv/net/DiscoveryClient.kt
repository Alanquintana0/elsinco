package com.screener.tv.net

import org.json.JSONObject
import java.net.DatagramPacket
import java.net.DatagramSocket
import java.net.InetAddress
import java.net.NetworkInterface
import java.net.SocketTimeoutException

data class DiscoveredHost(
    val ip: String,
    val name: String,
    val controlPort: Int,
    val inputPort: Int,
    val width: Int,
    val height: Int,
    val fps: Int,
    val rttMs: Int = 0,
)

object DiscoveryClient {
    fun discoverHosts(timeoutMs: Int = 1800): List<DiscoveredHost> {
        val found = LinkedHashMap<String, DiscoveredHost>()
        var socket: DatagramSocket? = null
        try {
            socket = DatagramSocket().apply {
                broadcast = true
                soTimeout = 350
            }

            val startNs = System.nanoTime()
            val targets = collectBroadcastAddresses()
            for (addr in targets) {
                try {
                    val req = DatagramPacket(
                        Protocol.DISCOVERY_REQUEST,
                        Protocol.DISCOVERY_REQUEST.size,
                        addr,
                        Protocol.DISCOVERY_PORT,
                    )
                    socket.send(req)
                } catch (_: Exception) {
                    // Ignorar interfaces que no permitan broadcast
                }
            }

            val deadline = System.currentTimeMillis() + timeoutMs
            val recvBuf = ByteArray(1024)
            while (System.currentTimeMillis() < deadline) {
                val pkt = DatagramPacket(recvBuf, recvBuf.size)
                try {
                    socket.receive(pkt)
                    val ip = pkt.address?.hostAddress ?: continue
                    val jsonStr = String(pkt.data, 0, pkt.length, Charsets.UTF_8)
                    val json = JSONObject(jsonStr)
                    if (json.optString("magic") == Protocol.DISCOVERY_RESPONSE_MAGIC) {
                        val rttMs = ((System.nanoTime() - startNs) / 1_000_000L).toInt().coerceAtLeast(1)
                        found[ip] = DiscoveredHost(
                            ip = ip,
                            name = json.optString("name", ip),
                            controlPort = json.optInt("control_port", Protocol.DEFAULT_CONTROL_PORT),
                            inputPort = json.optInt("input_port", Protocol.DEFAULT_INPUT_PORT),
                            width = json.optInt("width", 1920),
                            height = json.optInt("height", 1080),
                            fps = json.optInt("fps", 60),
                            rttMs = rttMs,
                        )
                    }
                } catch (_: SocketTimeoutException) {
                    // Continuar hasta agotar timeoutMs
                } catch (_: Exception) {
                    // Paquete no válido
                }
            }
        } finally {
            socket?.close()
        }
        return found.values.toList()
    }

    private fun collectBroadcastAddresses(): List<InetAddress> {
        val result = LinkedHashSet<InetAddress>()
        try {
            result.add(InetAddress.getByName("255.255.255.255"))
            val interfaces = NetworkInterface.getNetworkInterfaces() ?: return result.toList()
            while (interfaces.hasMoreElements()) {
                val iface = interfaces.nextElement()
                if (!iface.isUp || iface.isLoopback) continue
                for (ifaceAddr in iface.interfaceAddresses) {
                    val bcast = ifaceAddr.broadcast
                    if (bcast != null) {
                        result.add(bcast)
                    }
                }
            }
        } catch (_: Exception) {
            // Usar al menos 255.255.255.255
        }
        return result.toList()
    }
}
