package com.screener.tv

import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowManager
import android.widget.TextView
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import com.screener.tv.input.MultiGamepadManager
import com.screener.tv.input.XboxInputMapper
import com.screener.tv.media.VideoDecoder
import com.screener.tv.net.Protocol
import com.screener.tv.net.StreamClient
import com.screener.tv.ui.VirtualCursorView
import java.util.Locale
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlin.math.sign

class StreamActivity : AppCompatActivity(), SurfaceHolder.Callback {

    private lateinit var surfaceView: SurfaceView
    private lateinit var tvHudStats: TextView
    private lateinit var virtualCursorView: VirtualCursorView
    private lateinit var tvCursorModeBadge: TextView
    private lateinit var gamepadManager: MultiGamepadManager

    private val mainHandler = Handler(Looper.getMainLooper())

    private var streamClient: StreamClient? = null
    private var videoDecoder: VideoDecoder? = null

    private var hostIp: String = ""
    private var controlPort: Int = Protocol.DEFAULT_CONTROL_PORT
    private var streamWidth: Int = 1920
    private var streamHeight: Int = 1080
    private var streamFps: Int = 60
    private var bitrateKbps: Int = 15_000

    private class ShortcutComboState {
        var comboWasPressed = false
        var hudComboPending = false
        var hudComboConsumed = false
        var comboTapCount = 0
        var lastComboTapMs = 0L
        var holdRunnable: Runnable? = null
    }

    private val slotShortcuts = Array(Protocol.MAX_CONTROLLERS) { ShortcutComboState() }

    // Estado del Cursor Virtual (asignado al jugador/slot que ejecutó el 4x combo)
    private var virtualMouseEnabled = false
    private var mouseOwnerSlot = -1
    private var waitTriggersReleaseBeforeClick = false
    private var cursorX = 0.5f
    private var cursorY = 0.5f
    private var lastMouseTickMs = 0L
    private var lastMouseButtons = 0
    private var scrollAccumY = 0f
    private var scrollAccumX = 0f

    private val virtualMouseTick = object : Runnable {
        override fun run() {
            if (!virtualMouseEnabled || mouseOwnerSlot < 0) return

            val owner = gamepadManager.slotByIndex(mouseOwnerSlot)
            if (owner == null) {
                disableVirtualMouse(showToast = false)
                return
            }

            val now = SystemClock.uptimeMillis()
            val dt = ((now - lastMouseTickMs).coerceIn(4L, 50L)) / 1000f
            lastMouseTickMs = now

            val state = owner.mapper.currentState()

            if (waitTriggersReleaseBeforeClick) {
                if (state.leftTrigger < 40 && state.rightTrigger < 40) {
                    waitTriggersReleaseBeforeClick = false
                }
            }

            val lx = stickToUnit(state.thumbLx)
            val ly = stickToUnit(state.thumbLy)
            var moved = false
            if (lx != 0f || ly != 0f) {
                val curvedX = sign(lx) * (0.35f * abs(lx) + 0.65f * lx * lx)
                val curvedY = sign(ly) * (0.35f * abs(ly) + 0.65f * ly * ly)
                val speedX = 0.95f
                val speedY = 0.95f * (16f / 9f)
                val newX = (cursorX + curvedX * speedX * dt).coerceIn(0f, 1f)
                val newY = (cursorY - curvedY * speedY * dt).coerceIn(0f, 1f)
                if (newX != cursorX || newY != cursorY) {
                    cursorX = newX
                    cursorY = newY
                    moved = true
                }
            }

            val rx = stickToUnit(state.thumbRx)
            val ry = stickToUnit(state.thumbRy)
            var scrollY = 0
            var scrollX = 0
            if (ry != 0f) {
                scrollAccumY += ry * 960f * dt
                if (abs(scrollAccumY) >= 24f) {
                    scrollY = scrollAccumY.roundToInt().coerceIn(-600, 600)
                    scrollAccumY -= scrollY
                }
            } else {
                scrollAccumY = 0f
            }
            if (rx != 0f) {
                scrollAccumX += rx * 720f * dt
                if (abs(scrollAccumX) >= 24f) {
                    scrollX = scrollAccumX.roundToInt().coerceIn(-600, 600)
                    scrollAccumX -= scrollX
                }
            } else {
                scrollAccumX = 0f
            }

            val ownerComboPressed = slotShortcuts[mouseOwnerSlot].comboWasPressed
            val leftDown = !waitTriggersReleaseBeforeClick && !ownerComboPressed && state.rightTrigger >= 140
            val rightDown = !waitTriggersReleaseBeforeClick && !ownerComboPressed && state.leftTrigger >= 140
            var mouseButtons = 0
            if (leftDown) mouseButtons = mouseButtons or Protocol.MOUSE_BTN_LEFT
            if (rightDown) mouseButtons = mouseButtons or Protocol.MOUSE_BTN_RIGHT

            val buttonsChanged = mouseButtons != lastMouseButtons
            lastMouseButtons = mouseButtons

            virtualCursorView.updateCursor(cursorX, cursorY, leftDown, rightDown)

            if (moved || buttonsChanged || scrollY != 0 || scrollX != 0) {
                val absX = (cursorX * 65535f).roundToInt().coerceIn(0, 65535)
                val absY = (cursorY * 65535f).roundToInt().coerceIn(0, 65535)
                streamClient?.sendMouseState(
                    Protocol.MouseState(
                        absX = absX,
                        absY = absY,
                        buttons = mouseButtons,
                        scrollY = scrollY.toShort(),
                        scrollX = scrollX.toShort(),
                    ),
                )
            }

            mainHandler.postDelayed(this, 16L)
        }
    }

    private val gamepadKeepalive = object : Runnable {
        override fun run() {
            val client = streamClient
            if (client != null) {
                for (entry in gamepadManager.activeSlots()) {
                    if (virtualMouseEnabled && entry.slot == mouseOwnerSlot) {
                        continue
                    }
                    client.sendGamepadState(entry.mapper.currentState(), entry.slot)
                }
            }
            mainHandler.postDelayed(this, 250)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        setContentView(R.layout.activity_stream)

        hostIp = intent.getStringExtra(EXTRA_HOST_IP).orEmpty()
        controlPort = intent.getIntExtra(EXTRA_CONTROL_PORT, Protocol.DEFAULT_CONTROL_PORT)
        streamWidth = intent.getIntExtra(EXTRA_WIDTH, 1920)
        streamHeight = intent.getIntExtra(EXTRA_HEIGHT, 1080)
        streamFps = intent.getIntExtra(EXTRA_FPS, 60)
        bitrateKbps = intent.getIntExtra(EXTRA_BITRATE_KBPS, 15_000)

        if (hostIp.isEmpty()) {
            finish()
            return
        }

        surfaceView = findViewById(R.id.surfaceView)
        tvHudStats = findViewById(R.id.tvHudStats)
        virtualCursorView = findViewById(R.id.virtualCursorView)
        tvCursorModeBadge = findViewById(R.id.tvCursorModeBadge)
        surfaceView.holder.addCallback(this)
        surfaceView.requestFocus()

        gamepadManager = MultiGamepadManager(
            context = this,
            onSlotDisconnected = { slot ->
                streamClient?.sendGamepadState(Protocol.GamepadState(), slot)
                if (virtualMouseEnabled && mouseOwnerSlot == slot) {
                    disableVirtualMouse(showToast = true)
                }
                resetSlotShortcut(slot)
            },
            onSlotsChanged = { entries ->
                if (entries.size > 1) {
                    val summary = entries.joinToString(" | ") { "P${it.slot + 1}" }
                    Toast.makeText(this, "Mandos activos: $summary", Toast.LENGTH_SHORT).show()
                }
            },
        )
        gamepadManager.register(mainHandler)

        requestPreferred60HzMode()
        hideSystemUi()
    }

    private fun requestPreferred60HzMode() {
        try {
            @Suppress("DEPRECATION")
            val activeDisplay = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                display
            } else {
                windowManager.defaultDisplay
            } ?: return

            val currentMode = activeDisplay.mode
            val targetFps = streamFps.toFloat()
            val bestMode = activeDisplay.supportedModes
                .filter { it.physicalWidth == currentMode.physicalWidth && it.physicalHeight == currentMode.physicalHeight }
                .minByOrNull { abs(it.refreshRate - targetFps) }
                ?: return

            if (bestMode.modeId != currentMode.modeId &&
                abs(bestMode.refreshRate - targetFps) < abs(currentMode.refreshRate - targetFps)
            ) {
                window.attributes = window.attributes.apply {
                    preferredDisplayModeId = bestMode.modeId
                }
            }
        } catch (_: Exception) {
        }
    }

    override fun surfaceCreated(holder: SurfaceHolder) {
        val decoder = VideoDecoder(holder.surface, streamWidth, streamHeight, streamFps)
        videoDecoder = decoder

        val client = StreamClient(
            hostIp = hostIp,
            controlPort = controlPort,
            width = streamWidth,
            height = streamHeight,
            fps = streamFps,
            bitrateKbps = bitrateKbps,
            videoDecoder = decoder,
            onStatus = { status ->
                runOnUiThread { tvHudStats.text = status }
            },
            onStats = { s ->
                runOnUiThread {
                    val padCount = gamepadManager.activeCount().coerceAtLeast(1)
                    val padLabel = if (s.gamepadReady) "Pads:$padCount" else "Sin ViGEm"
                    tvHudStats.setTextColor(
                        when {
                            s.droppedFrames > 0 || s.stuttersGt40Ms > 0 -> Color.parseColor("#FCA5A5")
                            s.stuttersGt25Ms > 0 || s.renderIntervalP95Ms > 22f -> Color.parseColor("#FDE047")
                            else -> Color.parseColor("#F5F5F7")
                        },
                    )
                    if (BuildConfig.DEBUG) {
                        val line1 = "${streamWidth}x$streamHeight | ${s.decodedFps} FPS | RTT ${s.rttMs.roundToInt()}ms | Dec ${fmt1(s.decodeP50Ms)}ms | Jit ${fmt1(s.rxJitterP95Ms)}ms"
                        val line2 = "Pace p95:${fmt1(s.renderIntervalP95Ms)} max:${fmt1(s.renderIntervalMaxMs)} | Stut:${s.stuttersGt25Ms} | Drop:${s.droppedFrames} | OOO:${s.oooPackets} | AudU:${s.audioUnderruns} | $padLabel"
                        tvHudStats.text = "$line1\n$line2"
                    } else {
                        tvHudStats.text = "${streamWidth}x$streamHeight | ${s.decodedFps} FPS | ${s.rttMs.roundToInt()}ms | $padLabel"
                    }
                }
            },
            onError = { err ->
                runOnUiThread {
                    Toast.makeText(this, err, Toast.LENGTH_LONG).show()
                    finish()
                }
            },
        )
        streamClient = client
        client.start()
        mainHandler.postDelayed(gamepadKeepalive, 250)
    }

    override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
        // El SurfaceView escala automáticamente el frame 1080p al panel 4K
    }

    override fun surfaceDestroyed(holder: SurfaceHolder) {
        stopStreaming()
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        val entry = gamepadManager.resolveForDevice(event.device)
        if (entry != null && entry.mapper.onKeyEvent(event)) {
            updateShortcutCombos(entry)
            if (entry.mapper.isExitComboPressed()) {
                Toast.makeText(this, "Desconectando de $hostIp…", Toast.LENGTH_SHORT).show()
                finish()
                return true
            }
            if (!(virtualMouseEnabled && entry.slot == mouseOwnerSlot)) {
                streamClient?.sendGamepadState(entry.mapper.currentState(), entry.slot)
            }
            return true
        }

        if (event.action == KeyEvent.ACTION_DOWN &&
            (event.keyCode == KeyEvent.KEYCODE_BACK || event.keyCode == KeyEvent.KEYCODE_ESCAPE)
        ) {
            finish()
            return true
        }

        return super.dispatchKeyEvent(event)
    }

    override fun dispatchGenericMotionEvent(event: MotionEvent): Boolean {
        if (XboxInputMapper.isSonyTouchpadEvent(event)) {
            return true
        }
        val entry = gamepadManager.resolveForDevice(event.device)
        if (entry != null && entry.mapper.onMotionEvent(event)) {
            updateShortcutCombos(entry)
            if (!(virtualMouseEnabled && entry.slot == mouseOwnerSlot)) {
                streamClient?.sendGamepadState(entry.mapper.currentState(), entry.slot)
            }
            return true
        }
        return super.dispatchGenericMotionEvent(event)
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (XboxInputMapper.isSonyTouchpadEvent(event)) {
            return true
        }
        return super.dispatchTouchEvent(event)
    }

    private fun updateShortcutCombos(entry: MultiGamepadManager.SlotEntry) {
        val shortcut = slotShortcuts[entry.slot]
        val nowPressed = entry.mapper.isHudToggleComboPressed()
        val nowMs = SystemClock.uptimeMillis()

        if (nowPressed && !shortcut.comboWasPressed) {
            if (nowMs - shortcut.lastComboTapMs > COMBO_MULTI_TAP_WINDOW_MS) {
                shortcut.comboTapCount = 1
            } else {
                shortcut.comboTapCount++
            }
            shortcut.lastComboTapMs = nowMs

            if (shortcut.comboTapCount >= 4) {
                shortcut.comboTapCount = 0
                shortcut.holdRunnable?.let { mainHandler.removeCallbacks(it) }
                shortcut.hudComboPending = false
                shortcut.hudComboConsumed = true
                toggleVirtualMouseMode(entry.slot)
            } else if (!shortcut.hudComboPending && !shortcut.hudComboConsumed) {
                shortcut.hudComboPending = true
                val holdTask = Runnable {
                    shortcut.hudComboPending = false
                    shortcut.hudComboConsumed = true
                    shortcut.comboTapCount = 0
                    tvHudStats.visibility = if (tvHudStats.visibility == View.VISIBLE) {
                        View.GONE
                    } else {
                        View.VISIBLE
                    }
                }
                shortcut.holdRunnable = holdTask
                mainHandler.postDelayed(holdTask, 1000L)
            }
        } else if (!nowPressed && shortcut.comboWasPressed) {
            if (shortcut.hudComboPending) {
                shortcut.holdRunnable?.let { mainHandler.removeCallbacks(it) }
                shortcut.hudComboPending = false
            }
            shortcut.hudComboConsumed = false
        }

        shortcut.comboWasPressed = nowPressed
    }

    private fun toggleVirtualMouseMode(ownerSlot: Int) {
        if (!virtualMouseEnabled) {
            virtualMouseEnabled = true
            mouseOwnerSlot = ownerSlot
            // Poner solo el mando del jugador que activó el cursor en neutral; los demás jugadores siguen jugando
            streamClient?.sendGamepadState(Protocol.GamepadState(), ownerSlot)
            waitTriggersReleaseBeforeClick = true
            lastMouseButtons = 0
            scrollAccumX = 0f
            scrollAccumY = 0f
            lastMouseTickMs = SystemClock.uptimeMillis()

            virtualCursorView.visibility = View.VISIBLE
            tvCursorModeBadge.visibility = View.VISIBLE
            virtualCursorView.updateCursor(cursorX, cursorY, leftDown = false, rightDown = false)

            streamClient?.sendMouseState(
                Protocol.MouseState(
                    absX = (cursorX * 65535f).roundToInt().coerceIn(0, 65535),
                    absY = (cursorY * 65535f).roundToInt().coerceIn(0, 65535),
                    buttons = 0,
                ),
            )
            mainHandler.removeCallbacks(virtualMouseTick)
            mainHandler.post(virtualMouseTick)
            Toast.makeText(this, "Cursor Virtual activado (P${ownerSlot + 1})", Toast.LENGTH_SHORT).show()
        } else {
            disableVirtualMouse(showToast = true)
        }
    }

    private fun disableVirtualMouse(showToast: Boolean) {
        if (!virtualMouseEnabled) return
        virtualMouseEnabled = false
        mouseOwnerSlot = -1
        mainHandler.removeCallbacks(virtualMouseTick)
        virtualCursorView.visibility = View.GONE
        tvCursorModeBadge.visibility = View.GONE
        streamClient?.sendMouseState(
            Protocol.MouseState(
                absX = (cursorX * 65535f).roundToInt().coerceIn(0, 65535),
                absY = (cursorY * 65535f).roundToInt().coerceIn(0, 65535),
                buttons = 0,
            ),
        )
        lastMouseButtons = 0
        if (showToast) {
            Toast.makeText(this, "Cursor Virtual desactivado", Toast.LENGTH_SHORT).show()
        }
    }

    private fun resetSlotShortcut(slot: Int) {
        if (slot !in slotShortcuts.indices) return
        val s = slotShortcuts[slot]
        s.holdRunnable?.let { mainHandler.removeCallbacks(it) }
        s.holdRunnable = null
        s.comboWasPressed = false
        s.hudComboPending = false
        s.hudComboConsumed = false
        s.comboTapCount = 0
    }

    private fun fmt1(v: Float): String = String.format(Locale.US, "%.1f", v)

    private fun stickToUnit(raw: Short): Float {
        val v = if (raw >= 0) raw / 32767f else raw / 32768f
        return if (abs(v) < 0.08f) 0f else v.coerceIn(-1f, 1f)
    }

    override fun onDestroy() {
        super.onDestroy()
        gamepadManager.unregister()
        stopStreaming()
    }

    private fun stopStreaming() {
        mainHandler.removeCallbacks(gamepadKeepalive)
        mainHandler.removeCallbacks(virtualMouseTick)
        for (i in slotShortcuts.indices) {
            resetSlotShortcut(i)
        }
        virtualMouseEnabled = false
        mouseOwnerSlot = -1
        streamClient?.stop()
        streamClient = null
        videoDecoder?.stop()
        videoDecoder = null
    }

    @Suppress("DEPRECATION")
    private fun hideSystemUi() {
        window.decorView.systemUiVisibility = (
            View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                or View.SYSTEM_UI_FLAG_FULLSCREEN
                or View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                or View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                or View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION
                or View.SYSTEM_UI_FLAG_LAYOUT_STABLE
            )
    }

    companion object {
        private const val COMBO_MULTI_TAP_WINDOW_MS = 2200L
        const val EXTRA_HOST_IP = "host_ip"
        const val EXTRA_CONTROL_PORT = "control_port"
        const val EXTRA_WIDTH = "width"
        const val EXTRA_HEIGHT = "height"
        const val EXTRA_FPS = "fps"
        const val EXTRA_BITRATE_KBPS = "bitrate_kbps"
    }
}
