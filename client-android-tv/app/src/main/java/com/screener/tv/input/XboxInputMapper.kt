package com.screener.tv.input

import android.view.InputDevice
import android.view.KeyEvent
import android.view.MotionEvent
import com.screener.tv.net.Protocol
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.roundToInt

class XboxInputMapper {
    private var keyButtons: Int = 0
    private var hatButtons: Int = 0
    private var leftTrigger: Int = 0
    private var rightTrigger: Int = 0
    private var thumbLx: Short = 0
    private var thumbLy: Short = 0
    private var thumbRx: Short = 0
    private var thumbRy: Short = 0

    fun currentState(): Protocol.GamepadState = Protocol.GamepadState(
        buttons = keyButtons or hatButtons,
        leftTrigger = leftTrigger,
        rightTrigger = rightTrigger,
        thumbLx = thumbLx,
        thumbLy = thumbLy,
        thumbRx = thumbRx,
        thumbRy = thumbRy,
    )

    fun isExitComboPressed(): Boolean {
        val all = keyButtons or hatButtons
        val combo = Protocol.BTN_LB or Protocol.BTN_RB or Protocol.BTN_BACK or Protocol.BTN_START
        return (all and combo) == combo
    }

    fun isHudToggleComboPressed(): Boolean {
        val all = keyButtons or hatButtons
        val bumpers = Protocol.BTN_LB or Protocol.BTN_RB
        return (all and bumpers) == bumpers && leftTrigger >= 180 && rightTrigger >= 180
    }

    fun onKeyEvent(event: KeyEvent): Boolean {
        if (!isGamepadSource(event.source) && !isGamepadDevice(event.device)) {
            return false
        }

        val pressed = event.action == KeyEvent.ACTION_DOWN
        if (event.action != KeyEvent.ACTION_DOWN && event.action != KeyEvent.ACTION_UP) {
            return false
        }

        val device = event.device
        val genericSony = usesGenericSonyFallback(device)
        val hasAnalogTrig = hasAnalogTriggers(device, event.source, genericSony)

        // Algunos dispositivos (Fire TV DualSense / Xbox BT) emiten L2/R2 digital Y analógico a la vez:
        // si hay eje analógico, consumimos el keyEvent sin pisar el valor analógico de 0..255.
        if (genericSony) {
            when (event.keyCode) {
                KeyEvent.KEYCODE_BUTTON_L1 -> {
                    if (!hasAnalogTrig) leftTrigger = if (pressed) 255 else 0
                    return true
                }
                KeyEvent.KEYCODE_BUTTON_R1 -> {
                    if (!hasAnalogTrig) rightTrigger = if (pressed) 255 else 0
                    return true
                }
            }
        } else {
            when (event.keyCode) {
                KeyEvent.KEYCODE_BUTTON_L2 -> {
                    if (!hasAnalogTrig) leftTrigger = if (pressed) 255 else 0
                    return true
                }
                KeyEvent.KEYCODE_BUTTON_R2 -> {
                    if (!hasAnalogTrig) rightTrigger = if (pressed) 255 else 0
                    return true
                }
            }
        }

        val bit = if (genericSony) {
            mapGenericSonyKey(event.keyCode)
        } else {
            mapStandardKey(event.keyCode)
        } ?: return false

        keyButtons = if (pressed) {
            keyButtons or bit
        } else {
            keyButtons and bit.inv()
        }
        return true
    }

    private fun mapStandardKey(keyCode: Int): Int? = when (keyCode) {
        KeyEvent.KEYCODE_BUTTON_A -> Protocol.BTN_A
        KeyEvent.KEYCODE_BUTTON_B -> Protocol.BTN_B
        KeyEvent.KEYCODE_BUTTON_X -> Protocol.BTN_X
        KeyEvent.KEYCODE_BUTTON_Y -> Protocol.BTN_Y
        KeyEvent.KEYCODE_BUTTON_L1 -> Protocol.BTN_LB
        KeyEvent.KEYCODE_BUTTON_R1 -> Protocol.BTN_RB
        KeyEvent.KEYCODE_BUTTON_THUMBL -> Protocol.BTN_L3
        KeyEvent.KEYCODE_BUTTON_THUMBR -> Protocol.BTN_R3
        KeyEvent.KEYCODE_BUTTON_START -> Protocol.BTN_START
        KeyEvent.KEYCODE_BUTTON_SELECT, KeyEvent.KEYCODE_BACK -> Protocol.BTN_BACK
        KeyEvent.KEYCODE_BUTTON_MODE -> Protocol.BTN_GUIDE
        KeyEvent.KEYCODE_BUTTON_1 -> Protocol.BTN_TOUCHPAD // Touchpad DualSense / DS4 (scancode 317)
        KeyEvent.KEYCODE_DPAD_UP -> Protocol.BTN_DPAD_UP
        KeyEvent.KEYCODE_DPAD_DOWN -> Protocol.BTN_DPAD_DOWN
        KeyEvent.KEYCODE_DPAD_LEFT -> Protocol.BTN_DPAD_LEFT
        KeyEvent.KEYCODE_DPAD_RIGHT -> Protocol.BTN_DPAD_RIGHT
        else -> null
    }

    // Respaldo para TVs/Android sin Vendor_054c_Product_0ce6.kl (DualSense cae en Generic.kl)
    private fun mapGenericSonyKey(keyCode: Int): Int? = when (keyCode) {
        KeyEvent.KEYCODE_BUTTON_A -> Protocol.BTN_X      // Cuadrado
        KeyEvent.KEYCODE_BUTTON_B -> Protocol.BTN_A      // Cruz
        KeyEvent.KEYCODE_BUTTON_C -> Protocol.BTN_B      // Círculo
        KeyEvent.KEYCODE_BUTTON_X -> Protocol.BTN_Y      // Triángulo
        KeyEvent.KEYCODE_BUTTON_Y -> Protocol.BTN_LB     // L1
        KeyEvent.KEYCODE_BUTTON_Z -> Protocol.BTN_RB     // R1
        KeyEvent.KEYCODE_BUTTON_L2 -> Protocol.BTN_BACK  // Create / Share
        KeyEvent.KEYCODE_BUTTON_R2 -> Protocol.BTN_START // Options
        KeyEvent.KEYCODE_BUTTON_SELECT -> Protocol.BTN_L3
        KeyEvent.KEYCODE_BUTTON_START -> Protocol.BTN_R3
        KeyEvent.KEYCODE_BUTTON_MODE -> Protocol.BTN_GUIDE
        KeyEvent.KEYCODE_BUTTON_THUMBL -> Protocol.BTN_TOUCHPAD
        KeyEvent.KEYCODE_DPAD_UP -> Protocol.BTN_DPAD_UP
        KeyEvent.KEYCODE_DPAD_DOWN -> Protocol.BTN_DPAD_DOWN
        KeyEvent.KEYCODE_DPAD_LEFT -> Protocol.BTN_DPAD_LEFT
        KeyEvent.KEYCODE_DPAD_RIGHT -> Protocol.BTN_DPAD_RIGHT
        else -> null
    }

    fun onMotionEvent(event: MotionEvent): Boolean {
        if ((event.source and InputDevice.SOURCE_JOYSTICK) != InputDevice.SOURCE_JOYSTICK &&
            (event.source and InputDevice.SOURCE_GAMEPAD) != InputDevice.SOURCE_GAMEPAD
        ) {
            return false
        }
        if (event.action != MotionEvent.ACTION_MOVE) {
            return false
        }

        val device = event.device
        val genericSony = usesGenericSonyFallback(device)

        // Stick izquierdo (Android Y+ es abajo -> XInput Y+ es arriba)
        val lx = applyDeadzone(event.getAxisValue(MotionEvent.AXIS_X))
        val ly = applyDeadzone(-event.getAxisValue(MotionEvent.AXIS_Y))
        thumbLx = floatToStickShort(lx)
        thumbLy = floatToStickShort(ly)

        if (genericSony) {
            // En Generic.kl de Sony: stick derecho está en Z/RZ y gatillos L2/R2 en RX/RY (-1..+1)
            val rx = applyDeadzone(event.getAxisValue(MotionEvent.AXIS_Z))
            val ry = applyDeadzone(-event.getAxisValue(MotionEvent.AXIS_RZ))
            thumbRx = floatToStickShort(rx)
            thumbRy = floatToStickShort(ry)

            val lt = ((event.getAxisValue(MotionEvent.AXIS_RX) + 1f) * 0.5f).coerceIn(0f, 1f)
            val rt = ((event.getAxisValue(MotionEvent.AXIS_RY) + 1f) * 0.5f).coerceIn(0f, 1f)
            leftTrigger = (lt * 255f).roundToInt()
            rightTrigger = (rt * 255f).roundToInt()
        } else {
            // Mapeo estándar (Xbox BT y DualSense con Vendor_054c_Product_0ce6.kl)
            val hasZ = device?.getMotionRange(MotionEvent.AXIS_Z, event.source) != null
            val hasRz = device?.getMotionRange(MotionEvent.AXIS_RZ, event.source) != null
            val rawRx = if (hasZ) event.getAxisValue(MotionEvent.AXIS_Z) else event.getAxisValue(MotionEvent.AXIS_RX)
            val rawRy = if (hasRz) event.getAxisValue(MotionEvent.AXIS_RZ) else event.getAxisValue(MotionEvent.AXIS_RY)
            thumbRx = floatToStickShort(applyDeadzone(rawRx))
            thumbRy = floatToStickShort(applyDeadzone(-rawRy))

            val lt = max(
                event.getAxisValue(MotionEvent.AXIS_LTRIGGER),
                event.getAxisValue(MotionEvent.AXIS_BRAKE),
            )
            val rt = max(
                event.getAxisValue(MotionEvent.AXIS_RTRIGGER),
                event.getAxisValue(MotionEvent.AXIS_GAS),
            )
            leftTrigger = (lt.coerceIn(0f, 1f) * 255f).roundToInt()
            rightTrigger = (rt.coerceIn(0f, 1f) * 255f).roundToInt()
        }

        // D-Pad como HAT (estándar en mandos Xbox y DualSense Bluetooth en Android)
        val hatX = event.getAxisValue(MotionEvent.AXIS_HAT_X)
        val hatY = event.getAxisValue(MotionEvent.AXIS_HAT_Y)
        var newHat = 0
        if (hatX < -0.5f) newHat = newHat or Protocol.BTN_DPAD_LEFT
        if (hatX > 0.5f) newHat = newHat or Protocol.BTN_DPAD_RIGHT
        if (hatY < -0.5f) newHat = newHat or Protocol.BTN_DPAD_UP
        if (hatY > 0.5f) newHat = newHat or Protocol.BTN_DPAD_DOWN
        hatButtons = newHat

        return true
    }

    private fun hasAnalogTriggers(device: InputDevice?, source: Int, genericSony: Boolean): Boolean {
        if (device == null) return false
        if (genericSony) {
            return device.getMotionRange(MotionEvent.AXIS_RX, source) != null ||
                device.getMotionRange(MotionEvent.AXIS_RY, source) != null
        }
        return device.getMotionRange(MotionEvent.AXIS_LTRIGGER, source) != null ||
            device.getMotionRange(MotionEvent.AXIS_RTRIGGER, source) != null ||
            device.getMotionRange(MotionEvent.AXIS_BRAKE, source) != null ||
            device.getMotionRange(MotionEvent.AXIS_GAS, source) != null
    }

    private fun applyDeadzone(value: Float): Float {
        return if (abs(value) < DEADZONE) 0f else value.coerceIn(-1f, 1f)
    }

    private fun floatToStickShort(value: Float): Short {
        val scaled = if (value >= 0f) {
            (value * 32767f).roundToInt()
        } else {
            (value * 32768f).roundToInt()
        }
        return scaled.coerceIn(-32768, 32767).toShort()
    }

    companion object {
        private const val DEADZONE = 0.06f
        private const val SONY_VENDOR_ID = 0x054C
        private val SONY_PRODUCT_IDS = setOf(0x0CE6, 0x0DF2, 0x05C4, 0x09CC)

        fun isGamepadSource(source: Int): Boolean {
            return (source and InputDevice.SOURCE_GAMEPAD) == InputDevice.SOURCE_GAMEPAD ||
                (source and InputDevice.SOURCE_JOYSTICK) == InputDevice.SOURCE_JOYSTICK
        }

        fun isGamepadDevice(device: InputDevice?): Boolean {
            if (device == null) return false
            return isGamepadSource(device.sources)
        }

        fun isSonyPlayStationDevice(device: InputDevice?): Boolean {
            if (device == null) return false
            if (device.vendorId == SONY_VENDOR_ID && device.productId in SONY_PRODUCT_IDS) {
                return true
            }
            val lower = device.name.lowercase()
            return lower.contains("dualsense") || lower.contains("dualshock") ||
                (device.vendorId == SONY_VENDOR_ID && lower.contains("wireless controller"))
        }

        fun usesGenericSonyFallback(device: InputDevice?): Boolean {
            if (device == null || !isSonyPlayStationDevice(device)) return false
            val hasStandardTriggers =
                device.getMotionRange(MotionEvent.AXIS_LTRIGGER, InputDevice.SOURCE_JOYSTICK) != null ||
                    device.getMotionRange(MotionEvent.AXIS_BRAKE, InputDevice.SOURCE_JOYSTICK) != null
            if (hasStandardTriggers) return false

            val hasRx = device.getMotionRange(MotionEvent.AXIS_RX, InputDevice.SOURCE_JOYSTICK) != null
            val hasCz = device.hasKeys(KeyEvent.KEYCODE_BUTTON_C, KeyEvent.KEYCODE_BUTTON_Z).any { it }
            return hasRx || hasCz
        }

        fun isSonyTouchpadEvent(event: MotionEvent): Boolean {
            if (!isSonyPlayStationDevice(event.device)) return false
            val isTouchOrMouse =
                (event.source and InputDevice.SOURCE_TOUCHPAD) == InputDevice.SOURCE_TOUCHPAD ||
                    (event.source and InputDevice.SOURCE_MOUSE) == InputDevice.SOURCE_MOUSE
            return isTouchOrMouse && !isGamepadSource(event.source)
        }

        fun friendlyDeviceName(dev: InputDevice): String {
            return if (isSonyPlayStationDevice(dev)) {
                when (dev.productId) {
                    0x0CE6, 0x0DF2 -> "${dev.name} (PS5 DualSense)"
                    0x05C4, 0x09CC -> "${dev.name} (PS4 DualShock)"
                    else -> "${dev.name} (PlayStation)"
                }
            } else {
                dev.name
            }
        }

        fun connectedGamepadNames(): List<String> {
            val names = mutableListOf<String>()
            for (id in InputDevice.getDeviceIds().sorted()) {
                val dev = InputDevice.getDevice(id) ?: continue
                if (isGamepadDevice(dev) && !dev.isVirtual) {
                    names.add(friendlyDeviceName(dev))
                }
            }
            return names
        }
    }
}
