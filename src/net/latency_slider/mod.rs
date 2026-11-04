use std::cmp::Ordering as CmpOrdering;
use std::sync::atomic::{AtomicI8, Ordering};

use skyline::hooks::InlineCtx;

use crate::input_poll::InputSnapshot;

const MAX_INPUT_BUFFER: u8 = 25;
const VALUE_UNKNOWN: i8 = i8::MIN;
const VALUE_AUTO: i8 = -1;

static LAST_AUTO: AtomicI8 = AtomicI8::new(VALUE_UNKNOWN);

#[derive(Debug)]
pub struct Latency {
    buffer: AtomicI8,
}

impl Latency {
    pub fn next(&self) {
        let prev_delay = self.buffer.load(Ordering::SeqCst);
        self.buffer.store(
            (prev_delay + 1).min(MAX_INPUT_BUFFER as i8),
            Ordering::SeqCst,
        );
    }
    pub fn prev(&self) {
        let prev_delay = self.buffer.load(Ordering::SeqCst);
        self.buffer
            .store((prev_delay - 1).max(VALUE_AUTO), Ordering::SeqCst);
    }
    pub fn to_bits(&self) -> u8 {
        self.buffer.load(Ordering::SeqCst) as u8
    }
    pub fn from_bits(bits: u8) -> Self {
        Latency {
            buffer: AtomicI8::new(bits as i8),
        }
    }
    fn ord_key(&self) -> (u8, i16) {
        let value = self.buffer.load(Ordering::SeqCst);
        if value >= 0 {
            return (0, value as i16);
        }
        if value == VALUE_AUTO {
            return (1, 0);
        }
        (2, value as i16)
    }
    pub const fn auto() -> Self {
        Latency {
            buffer: AtomicI8::new(VALUE_AUTO),
        }
    }
    pub const fn unknown() -> Self {
        Latency {
            buffer: AtomicI8::new(VALUE_UNKNOWN),
        }
    }
}

impl Clone for Latency {
    fn clone(&self) -> Self {
        Latency {
            buffer: AtomicI8::new(self.buffer.load(Ordering::SeqCst)),
        }
    }
}

impl PartialEq for Latency {
    fn eq(&self, other: &Self) -> bool {
        self.buffer.load(Ordering::SeqCst) == other.buffer.load(Ordering::SeqCst)
    }
}

impl Eq for Latency {}

impl PartialOrd for Latency {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for Latency {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        self.ord_key().cmp(&other.ord_key())
    }
}

impl ToString for Latency {
    fn to_string(&self) -> String {
        let buffer = self.buffer.load(Ordering::SeqCst);
        let last_auto = LAST_AUTO.load(Ordering::SeqCst);
        match (buffer >= 0, last_auto >= 0) {
            (false, false) => String::from("Auto"),
            (false, true) => format!("Auto ({}f)", last_auto).to_string(),
            (true, _) => format!("{}f", buffer).to_string(),
        }
    }
}

pub struct LatencySliderManager {
    selected_latency: Latency,
    active_latency: Latency,
}

impl LatencySliderManager {
    const fn new() -> Self {
        LatencySliderManager {
            selected_latency: Latency::auto(),
            active_latency: Latency::unknown(),
        }
    }
    pub fn instance() -> &'static Self {
        static LATENCY_SLIDER_MANAGER: LatencySliderManager = LatencySliderManager::new();
        &LATENCY_SLIDER_MANAGER
    }
    pub fn selected_latency(&self) -> &Latency {
        &self.selected_latency
    }
    pub fn active_latency(&self) -> Option<&Latency> {
        let buffer = self.active_latency.buffer.load(Ordering::SeqCst);
        if buffer == VALUE_UNKNOWN {
            return None;
        }
        Some(&self.active_latency)
    }
    pub fn poll(
        &self,
        input_snapshot: &InputSnapshot,
        prev: ninput::Buttons,
        next: ninput::Buttons,
    ) -> bool {
        let pressed_buttons = input_snapshot.check_buttons_pressed_with_cooldown(&[prev, next]);
        if pressed_buttons == prev {
            self.selected_latency.prev();
            return true;
        } else if pressed_buttons == next {
            self.selected_latency.next();
            return true;
        }
        false
    }
}

/// The delay we tell the other players about. For "Auto" that is the number of
/// frames that was really applied, not the "auto" marker, so they see the real
/// value instead of their own guess.
pub fn broadcast_latency_bits() -> u8 {
    let manager = LatencySliderManager::instance();
    let latency = manager
        .active_latency()
        .unwrap_or_else(|| manager.selected_latency());
    if latency.buffer.load(Ordering::SeqCst) == VALUE_AUTO {
        let last_auto = LAST_AUTO.load(Ordering::SeqCst);
        if last_auto >= 0 {
            return last_auto as u8;
        }
    }
    latency.to_bits()
}

#[skyline::hook(offset = 0x16ccab8, inline)]
unsafe fn set_online_latency(ctx: &InlineCtx) {
    crate::net::mark_arena_mode_for_ssbusync();
    let reg_ptr = ctx.registers[19].x() as *mut u8;
    if reg_ptr.is_null() {
        return;
    }

    let game = *reg_ptr;
    let manager = LatencySliderManager::instance();
    let selected = manager.selected_latency.buffer.load(Ordering::SeqCst);
    manager
        .active_latency
        .buffer
        .store(selected, Ordering::SeqCst);

    // "Auto" keeps the game's own value. The game computes it right here from
    // the measured round trip time: base (1-4 frames, depends on the ping and
    // the connection) + round(rtt / 2 * 1.1 * 60 / 1000), capped at 25. Going
    // lower than that makes the game wait for remote inputs (slow motion).
    let applied = if selected >= 0 {
        selected as u8
    } else {
        LAST_AUTO.store(game as i8, Ordering::SeqCst);
        game
    };
    *reg_ptr = applied;

    // x19 points at the delay byte of the game's latency object (offset 0x41);
    // log the inputs the game used so a strange "Auto" can be explained.
    let base = *reg_ptr.add(2);
    let has_extra_frame = *reg_ptr.sub(1) != 0;
    let object_mode = (reg_ptr.sub(0x11) as *const u32).read_unaligned();
    crate::utils::log_event(&format!(
        "set online latency: game={game} (base={base} extra={has_extra_frame} mode={object_mode}) selected={selected} applied={applied}"
    ));
}

pub(crate) fn match_cleanup() {
    LatencySliderManager::instance()
        .active_latency
        .buffer
        .store(VALUE_UNKNOWN, Ordering::SeqCst);
    LAST_AUTO.store(VALUE_UNKNOWN, Ordering::SeqCst);
}

pub(super) fn install() {
    skyline::install_hook!(set_online_latency);
}
