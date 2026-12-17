package com.screener.tv.input

import android.content.Context
import android.hardware.input.InputManager
import android.os.Handler
import android.view.InputDevice
import com.screener.tv.net.Protocol

class MultiGamepadManager(
    context: Context,
    private val onSlotDisconnected: (slot: Int) -> Unit,
    private val onSlotsChanged: (activeEntries: List<SlotEntry>) -> Unit,
) : InputManager.InputDeviceListener {

    class SlotEntry(
        val slot: Int,
        val deviceId: Int,
        val displayName: String,
        val mapper: XboxInputMapper = XboxInputMapper(),
    )

    private val inputManager = context.getSystemService(Context.INPUT_SERVICE) as InputManager
    private val lock = Any()
    private val byDeviceId = HashMap<Int, SlotEntry>()
    private val slots = arrayOfNulls<SlotEntry>(Protocol.MAX_CONTROLLERS)
    private var registered = false

    fun register(handler: Handler) {
        if (registered) return
        registered = true
        inputManager.registerInputDeviceListener(this, handler)

        val snapshot: List<SlotEntry>
        synchronized(lock) {
            for (id in InputDevice.getDeviceIds().sorted()) {
                val dev = InputDevice.getDevice(id) ?: continue
                assignLocked(dev)
            }
            snapshot = activeSlotsLocked()
        }
        onSlotsChanged(snapshot)
    }

    fun unregister() {
        if (!registered) return
        registered = false
        inputManager.unregisterInputDeviceListener(this)
        synchronized(lock) {
            byDeviceId.clear()
            slots.fill(null)
        }
    }

    fun resolveForDevice(device: InputDevice?): SlotEntry? {
        if (device == null || device.isVirtual || !XboxInputMapper.isGamepadDevice(device)) {
            return null
        }
        var assignedNew = false
        val entry: SlotEntry?
        val snapshot: List<SlotEntry>?
        synchronized(lock) {
            val existing = byDeviceId[device.id]
            if (existing != null) {
                entry = existing
                snapshot = null
            } else {
                entry = assignLocked(device)
                assignedNew = entry != null
                snapshot = if (assignedNew) activeSlotsLocked() else null
            }
        }
        if (assignedNew && snapshot != null) {
            onSlotsChanged(snapshot)
        }
        return entry
    }

    fun activeSlots(): List<SlotEntry> = synchronized(lock) { activeSlotsLocked() }

    fun activeCount(): Int = synchronized(lock) { slots.count { it != null } }

    fun slotByIndex(slot: Int): SlotEntry? = synchronized(lock) {
        if (slot in slots.indices) slots[slot] else null
    }

    override fun onInputDeviceAdded(deviceId: Int) {
        val dev = InputDevice.getDevice(deviceId) ?: return
        if (dev.isVirtual || !XboxInputMapper.isGamepadDevice(dev)) return
        val snapshot: List<SlotEntry>?
        synchronized(lock) {
            val added = assignLocked(dev)
            snapshot = if (added != null) activeSlotsLocked() else null
        }
        if (snapshot != null) {
            onSlotsChanged(snapshot)
        }
    }

    override fun onInputDeviceRemoved(deviceId: Int) {
        val removedSlot: Int
        val snapshot: List<SlotEntry>
        synchronized(lock) {
            val entry = byDeviceId.remove(deviceId) ?: return
            slots[entry.slot] = null
            removedSlot = entry.slot
            snapshot = activeSlotsLocked()
        }
        onSlotDisconnected(removedSlot)
        onSlotsChanged(snapshot)
    }

    override fun onInputDeviceChanged(deviceId: Int) {
        // Sin cambios necesarios al vuelo
    }

    private fun assignLocked(dev: InputDevice): SlotEntry? {
        if (dev.isVirtual || !XboxInputMapper.isGamepadDevice(dev)) return null
        byDeviceId[dev.id]?.let { return it }

        val freeSlot = slots.indexOfFirst { it == null }
        if (freeSlot < 0) return null

        val entry = SlotEntry(
            slot = freeSlot,
            deviceId = dev.id,
            displayName = XboxInputMapper.friendlyDeviceName(dev),
        )
        slots[freeSlot] = entry
        byDeviceId[dev.id] = entry
        return entry
    }

    private fun activeSlotsLocked(): List<SlotEntry> {
        val list = ArrayList<SlotEntry>(Protocol.MAX_CONTROLLERS)
        for (entry in slots) {
            if (entry != null) list.add(entry)
        }
        return list
    }
}
