pub mod latency_slider;
pub mod ldn;
pub mod pia;
pub mod stats;

use std::sync::atomic::{AtomicU64, AtomicU8, AtomicUsize, Ordering};

use crate::net::ldn::interface::{get_network_role, NetworkRole};
use skyline::hooks::InlineCtx;
use skyline::nn::ui2d::Pane;
use ssbu_pia_interface::StationConnectionManager;

static mut LOCAL_ONLINE_CSS_NUM_PANES_ADJUSTED: bool = false;
static mut CURRENT_ARENA_ID: String = String::new();

static ONLINE_ARENA_PANE_HANDLE: AtomicU64 = AtomicU64::new(0);
static LOCAL_ROOM_PANE_HANDLE: AtomicU64 = AtomicU64::new(0);

static MATCH_CONNECTION_STATUS: AtomicU8 = AtomicU8::new(MatchConnectionStatus::Offline as u8);
static MATCH_STATUS: AtomicU8 = AtomicU8::new(MatchStatus::Inactive as u8);

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchConnectionStatus {
    Offline = 0,
    OnlineLocal = 1,
    OnlineArena = 2,
    OnlineQuickPlay = 3,
}

impl MatchConnectionStatus {
    fn from_bits(bits: u8) -> Self {
        match bits {
            1 => Self::OnlineLocal,
            2 => Self::OnlineArena,
            3 => Self::OnlineQuickPlay,
            _ => Self::Offline,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchStatus {
    Inactive = 0,
    Singles = 1,
    Doubles = 2,
    Training = 3,
}

extern "C" {
    #[link_name = "\u{1}_ZN3app9smashball16is_training_modeEv"]
    fn is_training_mode() -> bool;

    #[link_name = "\u{1}_ZN3app7fighter23get_fighter_entry_countEv"]
    fn get_fighter_entry_count() -> i32;
}

#[skyline::hook(offset = 0x235aaa0, inline)]
unsafe fn main_menu_init(_: &InlineCtx) {
    // Quickplay keeps its tracked state only while a pia connection is alive:
    // matchmaking can pass through this hook briefly, but once the connection
    // is gone we really are back at the main menu and must not stay "online".
    if is_online_quickplay_mode() && is_connected() {
        log_status("main menu init (kept quickplay)");
        return;
    }
    LOCAL_ROOM_PANE_HANDLE.store(0, Ordering::SeqCst);
    ONLINE_ARENA_PANE_HANDLE.store(0, Ordering::SeqCst);
    MATCH_CONNECTION_STATUS.store(MatchConnectionStatus::Offline as u8, Ordering::SeqCst);
    update_match_status(MatchStatus::Inactive, false);
    log_status("main menu init");
}

// The three online scene hooks sit inside the game's scene factories (13.0.5),
// right where each factory stores the vtable of the scene it creates:
//   0x22d9d10 -> OnlineMeleeAnyScene      (quickplay and elite smash)
//   0x22d9c40 -> OnlineMeleeParallelScene (background matchmaking)
//   0x22d9b50 -> OnlineMeleeRoomTopScene  (battle arenas)
//   0x22d7078 -> OnlineTournamentEntranceScene (online tourney, see below)
// Same offsets as upstream 1.4.3; libssbusync hooks the same spots 4 bytes
// later. Quickplay is then reported to ssbusync as an arena (see
// `mark_arena_mode_for_ssbusync`) so it doesn't block the render profiles.
#[skyline::hook(offset = 0x22d9d10, inline)]
unsafe fn online_melee_any_init(_: &InlineCtx) {
    LOCAL_ROOM_PANE_HANDLE.store(0, Ordering::SeqCst);
    ONLINE_ARENA_PANE_HANDLE.store(0, Ordering::SeqCst);
    MATCH_CONNECTION_STATUS.store(
        MatchConnectionStatus::OnlineQuickPlay as u8,
        Ordering::SeqCst,
    );
    update_match_status(MatchStatus::Inactive, false);
    mark_arena_mode_for_ssbusync();
    crate::ui::native::request_css_layout_dump();
    log_status("quickplay init");
}

#[skyline::hook(offset = 0x22d9c40, inline)]
unsafe fn online_bg_matchmaking_init(_: &InlineCtx) {
    LOCAL_ROOM_PANE_HANDLE.store(0, Ordering::SeqCst);
    ONLINE_ARENA_PANE_HANDLE.store(0, Ordering::SeqCst);
    MATCH_CONNECTION_STATUS.store(
        MatchConnectionStatus::OnlineQuickPlay as u8,
        Ordering::SeqCst,
    );
    update_match_status(MatchStatus::Inactive, false);
    mark_arena_mode_for_ssbusync();
    crate::ui::native::request_css_layout_dump();
    log_status("background matchmaking init");
}

// Online Tourney (every variant goes through its entrance scene). Same kind of
// spot as the hooks above: the factory of OnlineTournamentEntranceScene
// (0x22d6fd0) storing its vtable (0x50b94b8). Tracked like quickplay.
#[skyline::hook(offset = 0x22d7078, inline)]
unsafe fn online_tourney_init(_: &InlineCtx) {
    LOCAL_ROOM_PANE_HANDLE.store(0, Ordering::SeqCst);
    ONLINE_ARENA_PANE_HANDLE.store(0, Ordering::SeqCst);
    MATCH_CONNECTION_STATUS.store(
        MatchConnectionStatus::OnlineQuickPlay as u8,
        Ordering::SeqCst,
    );
    update_match_status(MatchStatus::Inactive, false);
    mark_arena_mode_for_ssbusync();
    crate::ui::native::request_css_layout_dump();
    log_status("online tourney init");
}

#[skyline::hook(offset = 0x22d9b50, inline)]
unsafe fn online_arena_menu_init(_: &InlineCtx) {
    MATCH_CONNECTION_STATUS.store(MatchConnectionStatus::OnlineArena as u8, Ordering::SeqCst);
    log_status("arena menu init");
}

#[skyline::hook(offset = 0x18881f0, inline)]
unsafe fn online_arena_room_update(_: &skyline::hooks::InlineCtx) {
    let pane_handle = ONLINE_ARENA_PANE_HANDLE.load(Ordering::SeqCst) as *mut u64 as *mut Pane;
    if !pane_handle.is_null() {
        crate::ui::native::update_online_arena_ui(pane_handle, CURRENT_ARENA_ID.clone());
    }
}

#[skyline::hook(offset = 0x1887b1c, inline)]
unsafe fn online_arena_room_init(ctx: &skyline::hooks::InlineCtx) {
    let panel = *((*((ctx.registers[0].x() + 8) as *const u64) + 0x10) as *const u64);
    ONLINE_ARENA_PANE_HANDLE.store(panel, Ordering::SeqCst);
    CURRENT_ARENA_ID = String::from_utf16_lossy(std::slice::from_raw_parts(
        ctx.registers[3].x() as *const u16,
        5,
    ));
    update_match_status(MatchStatus::Inactive, false);
}

// called on local online menu init
#[skyline::hook(offset = 0x1bd45e0, inline)]
unsafe fn online_local_menu_init(ctx: &InlineCtx) {
    LOCAL_ONLINE_CSS_NUM_PANES_ADJUSTED = false;
    let handle = *((*((ctx.registers[0].x() + 8) as *const u64) + 0x10) as *const u64);
    LOCAL_ROOM_PANE_HANDLE.store(handle, Ordering::SeqCst);
    MATCH_CONNECTION_STATUS.store(MatchConnectionStatus::OnlineLocal as u8, Ordering::SeqCst);
    update_match_status(MatchStatus::Inactive, false);
    log_status("local online menu init");
}

#[skyline::hook(offset = 0x1bd7a80, inline)]
unsafe fn online_local_menu_update(_: &InlineCtx) {
    let pane_handle = LOCAL_ROOM_PANE_HANDLE.load(Ordering::SeqCst) as *mut u64 as *mut Pane;
    if !pane_handle.is_null() {
        crate::ui::native::update_local_online_ui(pane_handle);
    }
}

#[skyline::hook(offset = 0x1a26200)]
unsafe fn css_player_pane_num_changed(param_1: i64, prev_num: i32, changed_by_player: u32) {
    if is_local_online_mode()
        && !LOCAL_ONLINE_CSS_NUM_PANES_ADJUSTED
        && changed_by_player == 0
        && get_network_role() == NetworkRole::Host
    {
        LOCAL_ONLINE_CSS_NUM_PANES_ADJUSTED = true;
        *((param_1 + 0x160) as *mut i32) = 2;
    }
    update_match_status(MatchStatus::Inactive, false);
    call_original!(param_1, prev_num, changed_by_player);
}

#[skyline::hook(offset = 0x1a12f60)]
unsafe fn update_css(arg: u64) {
    if is_online_area() {
        // The banner is the CSS title text (`set_txt_title_00`). When it
        // can't be reached we fall back to a small overlay panel with the same
        // controls.
        let l1 = *((arg + 0xe58) as *const u64);
        let l2 = if l1 == 0 {
            0
        } else {
            *((l1 + 0x10) as *const u64)
        };
        let banner_pane1_ptr = l2 as *mut Pane;
        let drawn =
            !banner_pane1_ptr.is_null() && crate::ui::native::update_css_ui(banner_pane1_ptr);
        if !drawn {
            crate::ui::native::poll_css_controls();
        }
        // Elite Smash hides that title and shows its own header instead
        let visible = if crate::ui::native::is_css_elite_active(arg) {
            drawn && crate::ui::native::update_elite_banner(arg)
        } else {
            drawn
        };
        if !visible {
            crate::ui::overlay::request_css_fallback_panel();
        }
    }
    call_original!(arg);
}

// 13.0.5: the stage pointer lives in x24 at this spot. Reading it from x0
// (as 1.4.1 did) clashes with HDR's stage_config hook and crashes the game.
#[skyline::hook(offset = 0x25d9320, inline)]
unsafe fn on_stage_presetup(ctx: &InlineCtx) {
    let stage_base = ctx.registers[24].x();
    let stage_id = *((stage_base + 8) as *mut u32);

    let is_training_mode = is_training_mode();
    let is_waiting_room_stage = stage_id == 311;

    crate::utils::log_event(&format!(
        "stage presetup: stage_id={stage_id} training={is_training_mode}"
    ));

    // result stage (normal) == 310
    // result stage (sephiroth) == 354
    let is_result_stage = stage_id == 310 || stage_id == 354;
    if is_result_stage {
        update_match_status(MatchStatus::Inactive, false);
        return;
    }

    if is_training_mode || is_waiting_room_stage {
        update_match_status(MatchStatus::Training, true);
        return;
    }

    let fighter_entry_count = get_fighter_entry_count();
    let match_status = if fighter_entry_count > 2 {
        MatchStatus::Doubles
    } else {
        MatchStatus::Singles
    };
    mark_arena_mode_for_ssbusync();
    update_match_status(match_status, true);
}

fn update_match_status(match_status: MatchStatus, force_update: bool) {
    // A match we never saw the menu for: only call it quickplay if there is a
    // real pia connection, otherwise it's just an offline match.
    if matches!(match_status, MatchStatus::Singles | MatchStatus::Doubles)
        && MATCH_CONNECTION_STATUS.load(Ordering::SeqCst) == MatchConnectionStatus::Offline as u8
        && is_connected()
    {
        crate::utils::log_event("untracked online match detected, assuming quickplay");
        MATCH_CONNECTION_STATUS.store(
            MatchConnectionStatus::OnlineQuickPlay as u8,
            Ordering::SeqCst,
        );
    }

    let prev = MATCH_STATUS.swap(match_status as u8, Ordering::SeqCst);
    if prev != match_status as u8 || force_update {
        crate::utils::log_event(&format!("match status -> {match_status:?}"));
        if match_status != MatchStatus::Inactive {
            crate::render::profile::match_init();
            crate::perf_scaler::match_init();
            stats::match_init();
        } else {
            stats::match_cleanup();
            latency_slider::match_cleanup();
            crate::perf_scaler::match_cleanup();
            crate::render::profile::match_cleanup();
        }
    }
}

#[inline]
pub fn is_local_online_mode() -> bool {
    MATCH_CONNECTION_STATUS.load(Ordering::SeqCst) == MatchConnectionStatus::OnlineLocal as u8
}

#[inline]
pub fn is_online_arena_mode() -> bool {
    MATCH_CONNECTION_STATUS.load(Ordering::SeqCst) == MatchConnectionStatus::OnlineArena as u8
}

#[inline]
pub fn is_online_quickplay_mode() -> bool {
    MATCH_CONNECTION_STATUS.load(Ordering::SeqCst) == MatchConnectionStatus::OnlineQuickPlay as u8
}

#[inline]
pub fn is_valid_online_mode() -> bool {
    #[cfg(feature = "dummy_connection")]
    return true;

    #[cfg(not(feature = "dummy_connection"))]
    return is_online_arena_mode() || is_local_online_mode() || is_online_quickplay_mode();
}

/// True while the player is in some online menu or match: either one of the
/// tracked online modes, or a live pia connection (covers modes we don't
/// track explicitly, like Elite Smash).
#[inline]
pub fn is_online_area() -> bool {
    is_valid_online_mode() || is_connected()
}

#[inline]
pub fn is_connected() -> bool {
    return StationConnectionManager::is_connected();
}

#[inline]
pub fn is_in_game() -> bool {
    MATCH_STATUS.load(Ordering::SeqCst) != MatchStatus::Inactive as u8
}

#[inline]
pub fn is_in_real_game() -> bool {
    let match_status = MATCH_STATUS.load(Ordering::SeqCst);
    match_status == MatchStatus::Singles as u8 || match_status == MatchStatus::Doubles as u8
}

#[inline]
pub fn get_match_status() -> MatchStatus {
    match MATCH_STATUS.load(Ordering::SeqCst) {
        1 => MatchStatus::Singles,
        2 => MatchStatus::Doubles,
        3 => MatchStatus::Training,
        _ => MatchStatus::Inactive,
    }
}

const SSBUSYNC_MARK_ARENA_MODE_SYMBOL: &[u8] = b"ssbusync_restrict_mark_arena_mode\0";
static MARK_ARENA_MODE_ADDR: AtomicUsize = AtomicUsize::new(0);

fn mark_arena_mode_addr() -> Option<usize> {
    match MARK_ARENA_MODE_ADDR.load(Ordering::Acquire) {
        0 => {
            let addr = crate::utils::lookup_symbol_addr(SSBUSYNC_MARK_ARENA_MODE_SYMBOL)
                .unwrap_or(usize::MAX);
            MARK_ARENA_MODE_ADDR.store(addr, Ordering::Release);
            if addr == usize::MAX {
                None
            } else {
                Some(addr)
            }
        }
        usize::MAX => None,
        addr => Some(addr),
    }
}

/// How ssbusync's online restriction works (read from libssbusync.nro, the
/// build shipped with this mod):
///
/// - It keeps one restriction byte: bit 0 = pia connected, bit 1 = local
///   online, bit 2 = arena. The byte is cleared on the main menu, on
///   background matchmaking and from a hook in the game's scene manager that
///   runs many times per second.
/// - A request for non-vanilla render flags is rejected only while that byte
///   is exactly "connected" (1): connected online with no arena/local mark,
///   which is the quickplay / elite smash case.
/// - `ssbusync_restrict_mark_arena_mode` only sets bit 2 (one atomic OR, no
///   logging), so quickplay passes as an arena and the profiles are accepted.
pub fn mark_arena_mode_for_ssbusync() {
    if let Some(addr) = mark_arena_mode_addr() {
        let func: extern "C" fn() = unsafe { std::mem::transmute(addr) };
        func();
    }
}

/// Called every frame. Because ssbusync clears the byte many times per second,
/// the arena mark is put back every frame while online, so there is never a
/// window where a profile change could be rejected. Marking costs a single
/// atomic OR on ssbusync's side.
pub fn enforce_ssbusync_arena_mark() {
    if is_online_area() || is_in_real_game() {
        mark_arena_mode_for_ssbusync();
    }
}

#[inline]
pub fn is_in_valid_online_game() -> bool {
    is_valid_online_mode() && is_in_real_game() && is_connected()
}

fn log_status(what: &str) {
    crate::utils::log_event(&format!(
        "{what}: connection={:?} match={:?} pia_connected={}",
        MatchConnectionStatus::from_bits(MATCH_CONNECTION_STATUS.load(Ordering::SeqCst)),
        get_match_status(),
        is_connected()
    ));
}

pub(super) fn install() {
    skyline::install_hooks!(
        main_menu_init,
        online_melee_any_init,
        online_bg_matchmaking_init,
        online_tourney_init,
        online_arena_menu_init,
        online_arena_room_init,
        online_arena_room_update,
        online_local_menu_init,
        online_local_menu_update,
        update_css,
        css_player_pane_num_changed,
        on_stage_presetup,
    );
    latency_slider::install();
    ldn::install();
    pia::install();
}
