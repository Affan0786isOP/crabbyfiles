//! PS/2 controller (8042) initialization and IRQ1 scancode intake.
//!
//! Decoding is in `crabby_kernel_core::ps2` (host-tested); this file
//! is port I/O only. Scope: first port (keyboard) with translation
//! to set-1 scancodes and IRQ1 enabled; second port (mouse) left
//! disabled and its IRQ masked in the controller config. Every wait
//! is bounded — a missing controller must degrade to "no keyboard",
//! never hang the boot.

use crabby_kernel_core::ps2::ScancodeRing;

use super::{inb, outb};

const DATA: u16 = 0x60;
const STATUS: u16 = 0x64;
const COMMAND: u16 = 0x64;

static mut RING: ScancodeRing<64> = ScancodeRing::new();

fn wait_input_empty() -> bool {
    for _ in 0..100_000 {
        if unsafe { inb(STATUS) } & 0x02 == 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn wait_output_full() -> bool {
    for _ in 0..100_000 {
        if unsafe { inb(STATUS) } & 0x01 != 0 {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

fn send_command(cmd: u8) -> bool {
    if !wait_input_empty() {
        return false;
    }
    unsafe { outb(COMMAND, cmd) };
    true
}

fn send_data(byte: u8) -> bool {
    if !wait_input_empty() {
        return false;
    }
    unsafe { outb(DATA, byte) };
    true
}

fn read_data() -> Option<u8> {
    if wait_output_full() {
        Some(unsafe { inb(DATA) })
    } else {
        None
    }
}

fn flush_output() {
    for _ in 0..64 {
        if unsafe { inb(STATUS) } & 0x01 == 0 {
            break;
        }
        let _ = unsafe { inb(DATA) };
    }
}

pub struct Ps2Setup {
    pub controller_present: bool,
    pub self_test_ok: bool,
    pub config: u8,
    pub keyboard_ack: bool,
}

/// Initialize the controller and keyboard. Interrupts must be off;
/// the caller unmasks IRQ1 in the IOAPIC afterwards.
pub fn init() -> Ps2Setup {
    let mut setup = Ps2Setup {
        controller_present: false,
        self_test_ok: false,
        config: 0,
        keyboard_ack: false,
    };
    // A floating bus reads 0xFF; a real controller almost never has
    // every status bit set at once. This is a presence heuristic,
    // reported as such, not proof.
    if unsafe { inb(STATUS) } == 0xFF {
        return setup;
    }
    setup.controller_present = true;

    send_command(0xAD); // disable first port
    send_command(0xA7); // disable second port
    flush_output();

    // Controller self-test (resets config; we program it after).
    if send_command(0xAA) {
        setup.self_test_ok = read_data() == Some(0x55);
    }
    flush_output();

    // Read-modify-write the configuration byte:
    //   bit 0: IRQ1 enable        -> 1
    //   bit 1: IRQ12 enable       -> 0 (no mouse)
    //   bit 4: first port clock   -> 0 (enabled)
    //   bit 5: second port clock  -> 1 (disabled)
    //   bit 6: set-1 translation  -> 1
    let config = if send_command(0x20) {
        read_data().unwrap_or(0)
    } else {
        0
    };
    let config = (config | 0x01 | 0x20 | 0x40) & !0x02 & !0x10;
    setup.config = config;
    if send_command(0x60) {
        send_data(config);
    }

    send_command(0xAE); // enable first port
    flush_output();

    // Keyboard: enable scanning (0xF4), expect ACK (0xFA). Some
    // keyboards also send a BAT result (0xAA) first; accept either
    // order by reading up to two bytes.
    if send_data(0xF4) {
        for _ in 0..2 {
            match read_data() {
                Some(0xFA) => {
                    setup.keyboard_ack = true;
                    break;
                }
                Some(_) => continue,
                None => break,
            }
        }
    }
    flush_output();
    setup
}

/// IRQ1 handler body: drain the output buffer into the ring. Runs
/// with IF cleared (interrupt gate); bounded so a stuck controller
/// cannot livelock the CPU in the handler.
pub fn handle_irq() {
    // Drain until empty (bounded at ring capacity x4): with
    // edge-triggered IRQ1, leaving bytes queued strands the
    // keyboard with OBF asserted and no new edge.
    for _ in 0..256 {
        if unsafe { inb(STATUS) } & 0x01 == 0 {
            break;
        }
        let byte = unsafe { inb(DATA) };
        unsafe {
            (*core::ptr::addr_of_mut!(RING)).push(byte);
        }
    }
}

/// Pop one raw scancode. The caller must mask interrupts around
/// this (single-producer IRQ / single-consumer main ring).
pub fn pop_scancode() -> Option<u8> {
    unsafe { (*core::ptr::addr_of_mut!(RING)).pop() }
}

/// Main-loop poll fallback: drain any bytes the IRQ path
/// missed. Caller masks interrupts (same ring discipline).
pub fn poll() {
    handle_irq();
}

pub fn dropped_scancodes() -> u64 {
    unsafe { (*core::ptr::addr_of!(RING)).dropped }
}
