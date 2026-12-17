package com.screener.tv

import android.content.Context
import android.content.Intent
import android.graphics.Color
import android.hardware.input.InputManager
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.KeyEvent
import android.view.LayoutInflater
import android.view.View
import android.view.ViewGroup
import android.view.animation.PathInterpolator
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.Button
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageButton
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.appcompat.app.AppCompatActivity
import com.screener.tv.input.XboxInputMapper
import com.screener.tv.net.DiscoveredHost
import com.screener.tv.net.DiscoveryClient
import com.screener.tv.net.Protocol
import java.util.Locale

class MainActivity : AppCompatActivity() {

    private data class HostCardModel(
        val ip: String,
        val name: String,
        val specs: String,
        val subtitle: String,
        val controlPort: Int,
        val isOnline: Boolean,
    )

    private lateinit var mainContent: LinearLayout
    private lateinit var viewGamepadDot: View
    private lateinit var tvGamepadStatus: TextView
    private lateinit var tvLatencyStatus: TextView
    private lateinit var tvOnlineCount: TextView
    private lateinit var hostsContainer: LinearLayout
    private lateinit var btnBitrate10: Button
    private lateinit var btnBitrate15: Button
    private lateinit var btnBitrate25: Button
    private lateinit var btnScan: Button
    private lateinit var btnOpenIpModal: Button

    private lateinit var manualIpOverlay: FrameLayout
    private lateinit var btnCloseIpModal: ImageButton
    private lateinit var etHostIp: EditText
    private lateinit var btnCancelIpModal: Button
    private lateinit var btnConnectManual: Button

    private lateinit var inputManager: InputManager
    private val mainHandler = Handler(Looper.getMainLooper())
    private val focusInterpolator = PathInterpolator(0.2f, 0f, 0f, 1f)

    private var selectedBitrateKbps = 15_000
    private var lastFocusedBeforeModal: View? = null

    private val inputDeviceListener = object : InputManager.InputDeviceListener {
        override fun onInputDeviceAdded(deviceId: Int) = refreshGamepadStatus()
        override fun onInputDeviceRemoved(deviceId: Int) = refreshGamepadStatus()
        override fun onInputDeviceChanged(deviceId: Int) = refreshGamepadStatus()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.activity_main)

        mainContent = findViewById(R.id.mainContent)
        viewGamepadDot = findViewById(R.id.viewGamepadDot)
        tvGamepadStatus = findViewById(R.id.tvGamepadStatus)
        tvLatencyStatus = findViewById(R.id.tvLatencyStatus)
        tvOnlineCount = findViewById(R.id.tvOnlineCount)
        hostsContainer = findViewById(R.id.hostsContainer)
        btnBitrate10 = findViewById(R.id.btnBitrate10)
        btnBitrate15 = findViewById(R.id.btnBitrate15)
        btnBitrate25 = findViewById(R.id.btnBitrate25)
        btnScan = findViewById(R.id.btnScan)
        btnOpenIpModal = findViewById(R.id.btnOpenIpModal)

        manualIpOverlay = findViewById(R.id.manualIpOverlay)
        btnCloseIpModal = findViewById(R.id.btnCloseIpModal)
        etHostIp = findViewById(R.id.etHostIp)
        btnCancelIpModal = findViewById(R.id.btnCancelIpModal)
        btnConnectManual = findViewById(R.id.btnConnectManual)

        inputManager = getSystemService(Context.INPUT_SERVICE) as InputManager

        val prefs = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        selectedBitrateKbps = prefs.getInt(KEY_BITRATE, 15_000)
        updateBitrateButtons()

        setupBottomBarFocusAnimations()

        btnBitrate10.setOnClickListener { selectBitrate(10_000) }
        btnBitrate15.setOnClickListener { selectBitrate(15_000) }
        btnBitrate25.setOnClickListener { selectBitrate(25_000) }
        btnScan.setOnClickListener { startLanScan() }
        btnOpenIpModal.setOnClickListener { openManualIpModal() }

        manualIpOverlay.setOnClickListener { closeManualIpModal() }
        btnCloseIpModal.setOnClickListener { closeManualIpModal() }
        btnCancelIpModal.setOnClickListener { closeManualIpModal() }
        btnConnectManual.setOnClickListener { submitManualIp() }
        etHostIp.setOnEditorActionListener { _, actionId, _ ->
            if (actionId == EditorInfo.IME_ACTION_DONE) {
                submitManualIp()
                true
            } else {
                false
            }
        }

        refreshGamepadStatus()
        startLanScan()
    }

    override fun onStart() {
        super.onStart()
        inputManager.registerInputDeviceListener(inputDeviceListener, mainHandler)
    }

    override fun onResume() {
        super.onResume()
        refreshGamepadStatus()
    }

    override fun onStop() {
        super.onStop()
        inputManager.unregisterInputDeviceListener(inputDeviceListener)
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (manualIpOverlay.visibility == View.VISIBLE &&
            event.action == KeyEvent.ACTION_DOWN &&
            (event.keyCode == KeyEvent.KEYCODE_BACK || event.keyCode == KeyEvent.KEYCODE_BUTTON_B)
        ) {
            closeManualIpModal()
            return true
        }
        return super.dispatchKeyEvent(event)
    }

    private fun setupBottomBarFocusAnimations() {
        val pillButtons = listOf(btnBitrate10, btnBitrate15, btnBitrate25, btnScan, btnOpenIpModal)
        pillButtons.forEach { btn ->
            btn.setOnFocusChangeListener { v, hasFocus ->
                animateFocusScale(v, hasFocus, focusedScale = 1.04f)
                if (v == btnBitrate10 || v == btnBitrate15 || v == btnBitrate25) {
                    updateBitrateButtons()
                }
            }
        }
    }

    private fun selectBitrate(kbps: Int) {
        selectedBitrateKbps = kbps
        getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putInt(KEY_BITRATE, kbps)
            .apply()
        updateBitrateButtons()
    }

    private fun updateBitrateButtons() {
        applyBitratePillStyle(btnBitrate10, selectedBitrateKbps == 10_000)
        applyBitratePillStyle(btnBitrate15, selectedBitrateKbps == 15_000)
        applyBitratePillStyle(btnBitrate25, selectedBitrateKbps == 25_000)
        updateHostCardDownNavigation()
    }

    private fun applyBitratePillStyle(btn: Button, selected: Boolean) {
        if (selected) {
            btn.setBackgroundResource(R.drawable.bg_pill_selected)
            btn.setTextColor(COLOR_ON_PRIMARY)
        } else {
            btn.setBackgroundResource(R.drawable.bg_pill_action)
            btn.setTextColor(if (btn.isFocused) COLOR_ON_SURFACE else COLOR_ON_SURFACE_VARIANT)
        }
    }

    private fun activeBitrateButtonId(): Int = when (selectedBitrateKbps) {
        10_000 -> R.id.btnBitrate10
        25_000 -> R.id.btnBitrate25
        else -> R.id.btnBitrate15
    }

    private fun updateHostCardDownNavigation() {
        val downId = activeBitrateButtonId()
        for (i in 0 until hostsContainer.childCount) {
            val child = hostsContainer.getChildAt(i)
            if (child.isFocusable) {
                child.nextFocusDownId = downId
            }
        }
    }

    private fun refreshGamepadStatus() {
        val pads = XboxInputMapper.connectedGamepadNames().take(Protocol.MAX_CONTROLLERS)
        if (pads.isEmpty()) {
            viewGamepadDot.setBackgroundResource(R.drawable.dot_status_offline)
            tvGamepadStatus.setTextColor(COLOR_ON_SURFACE_VARIANT)
            tvGamepadStatus.text = getString(R.string.gamepad_none)
        } else {
            viewGamepadDot.setBackgroundResource(R.drawable.dot_status_online)
            tvGamepadStatus.setTextColor(COLOR_ON_SURFACE)
            tvGamepadStatus.text = if (pads.size == 1) {
                formatSingleGamepadLabel(pads.first())
            } else {
                "${pads.size} PADS BT"
            }
        }
    }

    private fun formatSingleGamepadLabel(rawName: String): String {
        val lower = rawName.lowercase(Locale.ROOT)
        return when {
            lower.contains("xbox") -> "XBOX BT"
            lower.contains("dualsense") || lower.contains("ps5") -> "PS5 DUALSENSE"
            lower.contains("dualshock") || lower.contains("ps4") -> "PS4 DUALSHOCK"
            else -> rawName.trim().uppercase(Locale.ROOT).take(16)
        }
    }

    private fun startLanScan() {
        btnScan.isEnabled = false
        btnScan.text = getString(R.string.btn_rescan_active)
        tvOnlineCount.text = getString(R.string.status_scanning_short)
        tvLatencyStatus.text = "LAN"
        renderStatusCard(
            title = getString(R.string.status_scanning_card_title),
            subtitle = getString(R.string.status_scanning_card_sub),
            badge = getString(R.string.status_scanning_short),
        )

        Thread({
            val hosts = DiscoveryClient.discoverHosts(timeoutMs = 1800)
            runOnUiThread {
                if (isFinishing || isDestroyed) return@runOnUiThread
                btnScan.isEnabled = true
                btnScan.text = getString(R.string.btn_rescan)
                renderDiscoveredHosts(hosts)
            }
        }, "screener-scan").start()
    }

    private fun renderStatusCard(title: String, subtitle: String, badge: String) {
        hostsContainer.removeAllViews()
        val card = LayoutInflater.from(this).inflate(R.layout.item_host_card, hostsContainer, false)
        card.isFocusable = false
        card.isClickable = false
        card.setBackgroundResource(R.drawable.bg_host_card_offline)
        card.findViewById<View>(R.id.viewStatusDot).setBackgroundResource(R.drawable.dot_status_offline)
        card.findViewById<TextView>(R.id.tvStatusLabel).apply {
            text = badge
            setTextColor(COLOR_ON_SURFACE_VARIANT)
        }
        card.findViewById<TextView>(R.id.tvOctet).text = "—"
        card.findViewById<TextView>(R.id.tvHostName).text = title
        card.findViewById<TextView>(R.id.tvHostSpecs).text = "UDP :${Protocol.DISCOVERY_PORT}"
        card.findViewById<TextView>(R.id.tvHostSub).text = subtitle
        card.findViewById<TextView>(R.id.tvHostIp).text = "—"
        card.findViewById<TextView>(R.id.tvHostAction).visibility = View.GONE
        hostsContainer.addView(card)
        setBottomBarFocusUp(View.NO_ID)
    }

    private fun renderDiscoveredHosts(hosts: List<DiscoveredHost>) {
        hostsContainer.removeAllViews()

        val cards = mutableListOf<HostCardModel>()
        hosts.forEach { host ->
            cards.add(
                HostCardModel(
                    ip = host.ip,
                    name = host.name,
                    specs = "${host.width}×${host.height} • ${host.fps}Hz",
                    subtitle = "Wi-Fi LAN • ${host.rttMs} ms",
                    controlPort = host.controlPort,
                    isOnline = true,
                ),
            )
        }

        val lastSavedIp = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_LAST_IP, "")
            .orEmpty()
            .trim()
        if (lastSavedIp.isNotEmpty() && hosts.none { it.ip == lastSavedIp }) {
            cards.add(
                HostCardModel(
                    ip = lastSavedIp,
                    name = getString(R.string.saved_host_name),
                    specs = "1920×1080 • 60Hz",
                    subtitle = getString(R.string.saved_host_sub),
                    controlPort = Protocol.DEFAULT_CONTROL_PORT,
                    isOnline = false,
                ),
            )
        }

        tvOnlineCount.text = if (cards.isEmpty()) {
            "00 ONLINE"
        } else {
            String.format(Locale.US, "%02d / %02d ONLINE", hosts.size, cards.size)
        }
        tvLatencyStatus.text = if (hosts.isNotEmpty()) {
            "${hosts.minOf { it.rttMs }} ms"
        } else {
            "LAN"
        }

        if (cards.isEmpty()) {
            renderStatusCard(
                title = getString(R.string.status_empty_title),
                subtitle = getString(R.string.status_empty_sub),
                badge = "OFFLINE",
            )
            if (manualIpOverlay.visibility != View.VISIBLE) {
                btnScan.requestFocus()
            }
            return
        }

        val inflater = LayoutInflater.from(this)
        var firstCardId = View.NO_ID
        val downId = activeBitrateButtonId()

        cards.forEachIndexed { idx, model ->
            val card = inflater.inflate(R.layout.item_host_card, hostsContainer, false)
            val cardId = View.generateViewId()
            card.id = cardId
            if (idx == 0) {
                firstCardId = cardId
            }

            val viewDot = card.findViewById<View>(R.id.viewStatusDot)
            val tvStatus = card.findViewById<TextView>(R.id.tvStatusLabel)
            val tvOctet = card.findViewById<TextView>(R.id.tvOctet)
            val tvName = card.findViewById<TextView>(R.id.tvHostName)
            val tvSpecs = card.findViewById<TextView>(R.id.tvHostSpecs)
            val tvSub = card.findViewById<TextView>(R.id.tvHostSub)
            val tvIp = card.findViewById<TextView>(R.id.tvHostIp)
            val tvAction = card.findViewById<TextView>(R.id.tvHostAction)

            viewDot.setBackgroundResource(
                if (model.isOnline) R.drawable.dot_status_online else R.drawable.dot_status_offline,
            )
            tvStatus.text = getString(
                if (model.isOnline) R.string.status_online else R.string.status_saved,
            )
            tvStatus.setTextColor(if (model.isOnline) COLOR_ON_SURFACE else COLOR_ON_SURFACE_VARIANT)
            tvOctet.text = extractLastOctet(model.ip)
            tvName.text = model.name
            tvSpecs.text = model.specs
            tvSub.text = model.subtitle
            tvIp.text = model.ip
            tvAction.setText(R.string.btn_connect_short)

            applyCardFocusVisuals(card, tvAction, model.isOnline, hasFocus = false, animate = false)

            card.nextFocusDownId = downId
            card.setOnFocusChangeListener { _, hasFocus ->
                applyCardFocusVisuals(card, tvAction, model.isOnline, hasFocus = hasFocus, animate = true)
            }
            card.setOnClickListener {
                launchStream(model.ip, model.controlPort)
            }

            val lp = LinearLayout.LayoutParams(card.layoutParams as LinearLayout.LayoutParams).apply {
                marginStart = if (idx == 0) 0 else dp(20)
            }
            hostsContainer.addView(card, lp)

            if (idx == 0 && manualIpOverlay.visibility != View.VISIBLE) {
                card.requestFocus()
            }
        }

        setBottomBarFocusUp(firstCardId)
    }

    private fun applyCardFocusVisuals(
        card: View,
        tvAction: TextView,
        isOnline: Boolean,
        hasFocus: Boolean,
        animate: Boolean,
    ) {
        if (hasFocus) {
            card.setBackgroundResource(R.drawable.bg_host_card_focused)
            card.elevation = dpF(16f)
            tvAction.setBackgroundResource(R.drawable.bg_pill_primary)
            tvAction.setTextColor(COLOR_ON_PRIMARY)
        } else {
            card.setBackgroundResource(
                if (isOnline) R.drawable.bg_host_card_online else R.drawable.bg_host_card_offline,
            )
            card.elevation = 0f
            tvAction.setBackgroundResource(
                if (isOnline) R.drawable.bg_pill_secondary else R.drawable.bg_pill_muted,
            )
            tvAction.setTextColor(COLOR_ON_SURFACE)
        }

        if (animate) {
            animateFocusScale(card, hasFocus, focusedScale = 1.03f)
        } else {
            card.scaleX = if (hasFocus) 1.03f else 1f
            card.scaleY = if (hasFocus) 1.03f else 1f
        }
    }

    private fun animateFocusScale(view: View, hasFocus: Boolean, focusedScale: Float) {
        val target = if (hasFocus) focusedScale else 1f
        view.animate()
            .scaleX(target)
            .scaleY(target)
            .setDuration(120L)
            .setInterpolator(focusInterpolator)
            .start()
    }

    private fun setBottomBarFocusUp(upTargetId: Int) {
        btnBitrate10.nextFocusUpId = upTargetId
        btnBitrate15.nextFocusUpId = upTargetId
        btnBitrate25.nextFocusUpId = upTargetId
        btnScan.nextFocusUpId = upTargetId
        btnOpenIpModal.nextFocusUpId = upTargetId
    }

    private fun openManualIpModal() {
        lastFocusedBeforeModal = currentFocus
        mainContent.descendantFocusability = ViewGroup.FOCUS_BLOCK_DESCENDANTS
        manualIpOverlay.visibility = View.VISIBLE

        val savedIp = getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .getString(KEY_LAST_IP, "")
            .orEmpty()
        etHostIp.setText(savedIp)
        etHostIp.setSelection(etHostIp.text?.length ?: 0)
        etHostIp.requestFocus()
    }

    private fun closeManualIpModal() {
        if (manualIpOverlay.visibility != View.VISIBLE) return
        val imm = getSystemService(Context.INPUT_METHOD_SERVICE) as? InputMethodManager
        imm?.hideSoftInputFromWindow(etHostIp.windowToken, 0)

        manualIpOverlay.visibility = View.GONE
        mainContent.descendantFocusability = ViewGroup.FOCUS_AFTER_DESCENDANTS
        val restoreTarget = lastFocusedBeforeModal
        lastFocusedBeforeModal = null
        if (restoreTarget != null && restoreTarget.isAttachedToWindow && restoreTarget.isFocusable) {
            restoreTarget.requestFocus()
        } else {
            btnOpenIpModal.requestFocus()
        }
    }

    private fun submitManualIp() {
        val ip = etHostIp.text.toString().trim()
        if (ip.isEmpty()) {
            Toast.makeText(this, "Escribe la IP de tu PC o presiona Buscar", Toast.LENGTH_SHORT).show()
            etHostIp.requestFocus()
            return
        }
        closeManualIpModal()
        launchStream(ip, Protocol.DEFAULT_CONTROL_PORT)
    }

    private fun extractLastOctet(ip: String): String {
        val idx = ip.lastIndexOf('.')
        return if (idx >= 0 && idx < ip.length - 1) ip.substring(idx) else ip
    }

    private fun dp(value: Int): Int = (value * resources.displayMetrics.density).toInt()

    private fun dpF(value: Float): Float = value * resources.displayMetrics.density

    private fun launchStream(ip: String, controlPort: Int) {
        getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            .edit()
            .putString(KEY_LAST_IP, ip)
            .apply()

        val intent = Intent(this, StreamActivity::class.java).apply {
            putExtra(StreamActivity.EXTRA_HOST_IP, ip)
            putExtra(StreamActivity.EXTRA_CONTROL_PORT, controlPort)
            putExtra(StreamActivity.EXTRA_WIDTH, 1920)
            putExtra(StreamActivity.EXTRA_HEIGHT, 1080)
            putExtra(StreamActivity.EXTRA_FPS, 60)
            putExtra(StreamActivity.EXTRA_BITRATE_KBPS, selectedBitrateKbps)
        }
        startActivity(intent)
    }

    companion object {
        private const val PREFS_NAME = "screener_tv_prefs"
        private const val KEY_LAST_IP = "last_host_ip"
        private const val KEY_BITRATE = "bitrate_kbps"

        private val COLOR_ON_PRIMARY = Color.parseColor("#0E0E10")
        private val COLOR_ON_SURFACE = Color.parseColor("#F5F5F7")
        private val COLOR_ON_SURFACE_VARIANT = Color.parseColor("#A1A1AA")
    }
}
