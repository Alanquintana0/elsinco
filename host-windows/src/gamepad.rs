use std::net::UdpSocket;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

use tracing::{debug, info, warn};
use vigem_client::{Client, DS4Report, DualShock4Wired, TargetId, XButtons, XGamepad, Xbox360Wired};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN,
    MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS,
};

use crate::config::GamepadMode;
use crate::protocol::{
    GamepadPacket, MousePacket, BTN_A, BTN_B, BTN_BACK, BTN_DPAD_DOWN, BTN_DPAD_LEFT,
    BTN_DPAD_RIGHT, BTN_DPAD_UP, BTN_GUIDE, BTN_L3, BTN_LB, BTN_R3, BTN_RB, BTN_START,
    BTN_TOUCHPAD, BTN_X, BTN_Y, GAMEPAD_PACKET_LEN, MAX_CONTROLLERS, MOUSE_BTN_LEFT,
    MOUSE_BTN_RIGHT, MOUSE_PACKET_LEN,
};
use crate::telemetry::InputTelemetryCounters;

pub struct GamepadService {
    pub ready: bool,
    pub handle: std::thread::JoinHandle<()>,
}

enum VirtualPad {
    Xbox360(Xbox360Wired<Arc<Client>>),
    DualShock4(DualShock4Wired<Arc<Client>>),
    Mock,
}

impl VirtualPad {
    fn plug_in(client: &Option<Arc<Client>>, mode: GamepadMode, slot_num: usize) -> Self {
        let Some(client) = client else {
            if slot_num == 1 {
                warn!(
                    "ViGEmBus no detectado. Instala ViGEmBus para habilitar los mandos virtuales: \
                     https://github.com/nefarius/ViGEmBus/releases"
                );
            }
            return Self::Mock;
        };

        match mode {
            GamepadMode::Xbox => {
                let mut target = Xbox360Wired::new(client.clone(), TargetId::XBOX360_WIRED);
                match target.plugin() {
                    Ok(()) => {
                        if let Err(err) = target.wait_ready() {
                            warn!(
                                "ViGEmBus Jugador {} (Xbox 360) wait_ready devolvió: {}",
                                slot_num, err
                            );
                        }
                        info!(
                            "Mando virtual Jugador {} (Xbox 360 ViGEmBus) conectado y listo.",
                            slot_num
                        );
                        Self::Xbox360(target)
                    }
                    Err(err) => {
                        warn!(
                            "No se pudo conectar el mando virtual Jugador {} Xbox 360 ({}).",
                            slot_num, err
                        );
                        Self::Mock
                    }
                }
            }
            GamepadMode::Ds4 => {
                let mut target = DualShock4Wired::new(client.clone(), TargetId::DUALSHOCK4_WIRED);
                match target.plugin() {
                    Ok(()) => {
                        if let Err(err) = target.wait_ready() {
                            warn!(
                                "ViGEmBus Jugador {} (DualShock 4) wait_ready devolvió: {}",
                                slot_num, err
                            );
                        }
                        info!(
                            "Mando virtual Jugador {} (DualShock 4 ViGEmBus) conectado y listo.",
                            slot_num
                        );
                        Self::DualShock4(target)
                    }
                    Err(err) => {
                        warn!(
                            "No se pudo conectar el mando virtual Jugador {} DualShock 4 ({}).",
                            slot_num, err
                        );
                        Self::Mock
                    }
                }
            }
        }
    }

    fn is_real(&self) -> bool {
        !matches!(self, Self::Mock)
    }

    fn update(&mut self, pkt: &GamepadPacket) {
        match self {
            Self::Xbox360(target) => {
                let report = XGamepad {
                    buttons: XButtons {
                        raw: to_xbox_buttons(pkt.buttons),
                    },
                    left_trigger: pkt.left_trigger,
                    right_trigger: pkt.right_trigger,
                    thumb_lx: pkt.thumb_lx,
                    thumb_ly: pkt.thumb_ly,
                    thumb_rx: pkt.thumb_rx,
                    thumb_ry: pkt.thumb_ry,
                };
                if let Err(err) = target.update(&report) {
                    warn!("Error actualizando mando virtual Xbox 360 ViGEm: {}", err);
                }
            }
            Self::DualShock4(target) => {
                let report = to_ds4_report(pkt);
                if let Err(err) = target.update(&report) {
                    warn!("Error actualizando mando virtual DS4 ViGEm: {}", err);
                }
            }
            Self::Mock => {}
        }
    }

    fn reset_neutral(&mut self) {
        self.update(&GamepadPacket::default());
    }
}

struct PadSlot {
    pad: Option<VirtualPad>,
    last_seq: Option<u32>,
    last_packet_at: Instant,
    active: bool,
}

impl PadSlot {
    fn empty() -> Self {
        Self {
            pad: None,
            last_seq: None,
            last_packet_at: Instant::now(),
            active: false,
        }
    }
}

/// Convierte la máscara de botones de Screener a XInput; el clic del Touchpad PS5 actúa como View/Back.
pub fn to_xbox_buttons(raw: u16) -> u16 {
    let mut out = raw & !BTN_TOUCHPAD;
    if (raw & BTN_TOUCHPAD) != 0 {
        out |= BTN_BACK;
    }
    out
}

/// Convierte un paquete GamepadPacket (convención XInput + Touchpad) a un reporte HID DualShock 4.
pub fn to_ds4_report(pkt: &GamepadPacket) -> DS4Report {
    let up = (pkt.buttons & BTN_DPAD_UP) != 0;
    let down = (pkt.buttons & BTN_DPAD_DOWN) != 0;
    let left = (pkt.buttons & BTN_DPAD_LEFT) != 0;
    let right = (pkt.buttons & BTN_DPAD_RIGHT) != 0;

    // Nibble inferior de DS4Report.buttons: 0=N, 1=NE, 2=E, 3=SE, 4=S, 5=SW, 6=W, 7=NW, 8=Neutral
    let dpad_nibble: u16 = match (up, right, down, left) {
        (true, false, false, false) => 0x0,
        (true, true, false, false) => 0x1,
        (false, true, false, false) => 0x2,
        (false, true, true, false) => 0x3,
        (false, false, true, false) => 0x4,
        (false, false, true, true) => 0x5,
        (false, false, false, true) => 0x6,
        (true, false, false, true) => 0x7,
        _ => 0x8,
    };

    let mut ds4_buttons = dpad_nibble;
    if (pkt.buttons & BTN_X) != 0 {
        ds4_buttons |= 0x0010; // Square
    }
    if (pkt.buttons & BTN_A) != 0 {
        ds4_buttons |= 0x0020; // Cross
    }
    if (pkt.buttons & BTN_B) != 0 {
        ds4_buttons |= 0x0040; // Circle
    }
    if (pkt.buttons & BTN_Y) != 0 {
        ds4_buttons |= 0x0080; // Triangle
    }
    if (pkt.buttons & BTN_LB) != 0 {
        ds4_buttons |= 0x0100; // L1
    }
    if (pkt.buttons & BTN_RB) != 0 {
        ds4_buttons |= 0x0200; // R1
    }
    if pkt.left_trigger > 20 {
        ds4_buttons |= 0x0400; // L2 digital
    }
    if pkt.right_trigger > 20 {
        ds4_buttons |= 0x0800; // R2 digital
    }
    if (pkt.buttons & BTN_BACK) != 0 {
        ds4_buttons |= 0x1000; // Share / Create
    }
    if (pkt.buttons & BTN_START) != 0 {
        ds4_buttons |= 0x2000; // Options
    }
    if (pkt.buttons & BTN_L3) != 0 {
        ds4_buttons |= 0x4000; // L3
    }
    if (pkt.buttons & BTN_R3) != 0 {
        ds4_buttons |= 0x8000; // R3
    }

    let mut special = 0u8;
    if (pkt.buttons & BTN_GUIDE) != 0 {
        special |= 0x01; // Botón PS
    }
    if (pkt.buttons & BTN_TOUCHPAD) != 0 {
        special |= 0x02; // Clic del Touchpad
    }

    DS4Report {
        thumb_lx: ((pkt.thumb_lx as i32 + 32768) >> 8).clamp(0, 255) as u8,
        thumb_ly: ((32767 - pkt.thumb_ly as i32) >> 8).clamp(0, 255) as u8,
        thumb_rx: ((pkt.thumb_rx as i32 + 32768) >> 8).clamp(0, 255) as u8,
        thumb_ry: ((32767 - pkt.thumb_ry as i32) >> 8).clamp(0, 255) as u8,
        buttons: ds4_buttons,
        special,
        trigger_l: pkt.left_trigger,
        trigger_r: pkt.right_trigger,
    }
}

struct VirtualMouse {
    prev_buttons: u8,
}

impl VirtualMouse {
    fn new() -> Self {
        Self { prev_buttons: 0 }
    }

    fn apply(&mut self, pkt: &MousePacket) {
        let mut inputs: Vec<INPUT> = Vec::with_capacity(4);

        let mut move_flags = MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_MOVE;

        let prev_left = (self.prev_buttons & MOUSE_BTN_LEFT) != 0;
        let curr_left = (pkt.buttons & MOUSE_BTN_LEFT) != 0;
        if curr_left && !prev_left {
            move_flags |= MOUSEEVENTF_LEFTDOWN;
        } else if !curr_left && prev_left {
            move_flags |= MOUSEEVENTF_LEFTUP;
        }

        let prev_right = (self.prev_buttons & MOUSE_BTN_RIGHT) != 0;
        let curr_right = (pkt.buttons & MOUSE_BTN_RIGHT) != 0;
        if curr_right && !prev_right {
            move_flags |= MOUSEEVENTF_RIGHTDOWN;
        } else if !curr_right && prev_right {
            move_flags |= MOUSEEVENTF_RIGHTUP;
        }

        inputs.push(make_mouse_input(
            pkt.abs_x as i32,
            pkt.abs_y as i32,
            0,
            move_flags,
        ));

        if pkt.scroll_y != 0 {
            inputs.push(make_mouse_input(
                0,
                0,
                pkt.scroll_y as i32 as u32,
                MOUSEEVENTF_WHEEL,
            ));
        }

        if pkt.scroll_x != 0 {
            inputs.push(make_mouse_input(
                0,
                0,
                pkt.scroll_x as i32 as u32,
                MOUSEEVENTF_HWHEEL,
            ));
        }

        self.prev_buttons = pkt.buttons;

        unsafe {
            SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
        }
    }

    fn release_buttons(&mut self) {
        if self.prev_buttons == 0 {
            return;
        }
        let mut flags = MOUSE_EVENT_FLAGS(0);
        if (self.prev_buttons & MOUSE_BTN_LEFT) != 0 {
            flags |= MOUSEEVENTF_LEFTUP;
        }
        if (self.prev_buttons & MOUSE_BTN_RIGHT) != 0 {
            flags |= MOUSEEVENTF_RIGHTUP;
        }
        self.prev_buttons = 0;
        let input = [make_mouse_input(0, 0, 0, flags)];
        unsafe {
            SendInput(&input, std::mem::size_of::<INPUT>() as i32);
        }
    }
}

fn make_mouse_input(dx: i32, dy: i32, mouse_data: u32, flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

pub fn spawn_gamepad_thread(
    input_port: u16,
    gamepad_mode: GamepadMode,
    shutdown: Arc<AtomicBool>,
    counters: Arc<InputTelemetryCounters>,
) -> std::io::Result<GamepadService> {
    let bind_addr = format!("0.0.0.0:{}", input_port);
    let socket = UdpSocket::bind(&bind_addr)?;
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;

    let vigem_client = match Client::connect() {
        Ok(c) => Some(Arc::new(c)),
        Err(err) => {
            warn!("No se pudo conectar con ViGEmBus ({})", err);
            None
        }
    };

    // Enchufar Jugador 1 al iniciar; Jugadores 2-4 se conectan bajo demanda para evitar mandos fantasma.
    let mut slots: [PadSlot; MAX_CONTROLLERS] = std::array::from_fn(|_| PadSlot::empty());
    slots[0].pad = Some(VirtualPad::plug_in(&vigem_client, gamepad_mode, 1));
    let ready = slots[0].pad.as_ref().is_some_and(|p| p.is_real());
    update_active_controller_count(&slots, &counters);

    let mut mouse = VirtualMouse::new();

    info!(
        "Receptor Multi-Mando ({:?}, hasta {} jugadores) + Cursor Virtual en UDP {} (ViGEmBus activo: {})",
        gamepad_mode, MAX_CONTROLLERS, bind_addr, ready
    );

    let handle = std::thread::Builder::new()
        .name("screener-input".into())
        .spawn(move || {
            let mut buf = [0u8; 64];
            let mut last_mouse_seq: Option<u32> = None;
            let mut last_mouse_at = Instant::now();
            let mut mouse_active = false;

            while !shutdown.load(Ordering::Relaxed) {
                match socket.recv_from(&mut buf) {
                    Ok((len, _peer)) if len >= MOUSE_PACKET_LEN => {
                        let slice = &buf[..len];
                        if len >= GAMEPAD_PACKET_LEN {
                            if let Some(pkt) = GamepadPacket::decode(slice) {
                                let Some(slot_idx) = pkt.slot_index() else {
                                    continue;
                                };
                                let slot = &mut slots[slot_idx];
                                let is_newer = is_seq_newer(slot.last_seq, pkt.seq);
                                if is_newer || pkt.seq == 0 {
                                    if slot.pad.is_none() {
                                        slot.pad = Some(VirtualPad::plug_in(
                                            &vigem_client,
                                            gamepad_mode,
                                            slot_idx + 1,
                                        ));
                                        info!(
                                            "Mando virtual Jugador {} conectado bajo demanda",
                                            slot_idx + 1
                                        );
                                    }
                                    slot.last_seq = Some(pkt.seq);
                                    slot.last_packet_at = Instant::now();
                                    slot.active = true;
                                    counters.gamepad_packets.fetch_add(1, Ordering::Relaxed);
                                    debug!(
                                        "Gamepad P{} seq={} buttons=0x{:04X} LT={} RT={}",
                                        slot_idx + 1,
                                        pkt.seq,
                                        pkt.buttons,
                                        pkt.left_trigger,
                                        pkt.right_trigger
                                    );
                                    if let Some(ref mut pad) = slot.pad {
                                        pad.update(&pkt);
                                    }
                                    update_active_controller_count(&slots, &counters);
                                } else {
                                    counters.gamepad_ooo.fetch_add(1, Ordering::Relaxed);
                                }
                                continue;
                            }
                        }

                        if let Some(mpkt) = MousePacket::decode(slice) {
                            let is_newer = is_seq_newer(last_mouse_seq, mpkt.seq);
                            if is_newer || mpkt.seq == 0 {
                                last_mouse_seq = Some(mpkt.seq);
                                last_mouse_at = Instant::now();
                                mouse_active = true;
                                counters.mouse_packets.fetch_add(1, Ordering::Relaxed);
                                debug!(
                                    "Mouse seq={} pos=({},{}) btn=0x{:02X} scroll=({},{})",
                                    mpkt.seq,
                                    mpkt.abs_x,
                                    mpkt.abs_y,
                                    mpkt.buttons,
                                    mpkt.scroll_x,
                                    mpkt.scroll_y
                                );
                                mouse.apply(&mpkt);
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock
                            || e.kind() == std::io::ErrorKind::TimedOut =>
                    {
                        let mut changed = false;
                        for (idx, slot) in slots.iter_mut().enumerate() {
                            if slot.active && slot.last_packet_at.elapsed() > Duration::from_millis(1500) {
                                if let Some(ref mut pad) = slot.pad {
                                    pad.reset_neutral();
                                }
                                slot.active = false;
                                slot.last_seq = None;
                            }
                            if idx >= 1
                                && slot.pad.is_some()
                                && !slot.active
                                && slot.last_packet_at.elapsed() > Duration::from_secs(15)
                            {
                                slot.pad = None;
                                changed = true;
                                info!("Mando virtual Jugador {} desconectado por inactividad", idx + 1);
                            }
                        }
                        if changed {
                            update_active_controller_count(&slots, &counters);
                        }
                        if mouse_active && last_mouse_at.elapsed() > Duration::from_millis(1500) {
                            mouse.release_buttons();
                            mouse_active = false;
                            last_mouse_seq = None;
                        }
                    }
                    Err(e) => {
                        warn!("Error recibiendo paquete de entrada: {}", e);
                    }
                }
            }

            for slot in slots.iter_mut() {
                if let Some(ref mut pad) = slot.pad {
                    pad.reset_neutral();
                }
                slot.pad = None;
            }
            counters.active_controllers.store(0, Ordering::Relaxed);
            mouse.release_buttons();
        })?;

    Ok(GamepadService { ready, handle })
}

fn update_active_controller_count(slots: &[PadSlot; MAX_CONTROLLERS], counters: &InputTelemetryCounters) {
    let count = slots
        .iter()
        .filter(|s| s.pad.as_ref().is_some_and(|p| p.is_real()))
        .count() as u32;
    counters.active_controllers.store(count, Ordering::Relaxed);
}

fn is_seq_newer(prev: Option<u32>, seq: u32) -> bool {
    match prev {
        None => true,
        Some(p) => {
            let diff = seq.wrapping_sub(p);
            diff > 0 && diff < 0x8000_0000
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xbox_touchpad_maps_to_back() {
        assert_eq!(to_xbox_buttons(BTN_TOUCHPAD), BTN_BACK);
        assert_eq!(to_xbox_buttons(BTN_A | BTN_TOUCHPAD), BTN_A | BTN_BACK);
    }

    #[test]
    fn ds4_neutral_and_dpad_hat() {
        let neutral = to_ds4_report(&GamepadPacket::default());
        assert_eq!(neutral.buttons, 0x0008);
        assert_eq!(neutral.thumb_lx, 128);
        assert_eq!(neutral.thumb_ly, 127);
        assert_eq!(neutral.thumb_rx, 128);
        assert_eq!(neutral.thumb_ry, 127);
        assert_eq!(neutral.special, 0);

        let up_right = to_ds4_report(&GamepadPacket {
            buttons: BTN_DPAD_UP | BTN_DPAD_RIGHT,
            ..Default::default()
        });
        assert_eq!(up_right.buttons & 0x0F, 0x1);
    }

    #[test]
    fn ds4_buttons_sticks_and_special() {
        let r = to_ds4_report(&GamepadPacket {
            buttons: BTN_A | BTN_Y | BTN_LB | BTN_GUIDE | BTN_TOUCHPAD,
            left_trigger: 200,
            right_trigger: 0,
            thumb_lx: 32767,
            thumb_ly: 32767,
            thumb_rx: -32768,
            thumb_ry: -32768,
            ..Default::default()
        });
        assert_eq!(r.buttons & 0x0F, 0x8);
        assert_ne!(r.buttons & 0x0020, 0);
        assert_ne!(r.buttons & 0x0080, 0);
        assert_ne!(r.buttons & 0x0100, 0);
        assert_ne!(r.buttons & 0x0400, 0);
        assert_eq!(r.buttons & 0x0800, 0);
        assert_eq!(r.special, 0x03);
        assert_eq!(r.thumb_lx, 255);
        assert_eq!(r.thumb_ly, 0);
        assert_eq!(r.thumb_rx, 0);
        assert_eq!(r.thumb_ry, 255);
        assert_eq!(r.trigger_l, 200);
    }
}
