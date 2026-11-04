use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicU8, Ordering};

use serde::{de::IntoDeserializer, Deserialize, Deserializer};
use ssbu_pia_interface::StationConnectionManager;
use ultelier::sync_guest::{self, profile::DockedProfile, BufferMode, IndexMode, ResolutionLevel};

use crate::{
    input_poll::InputSnapshot,
    net::{get_match_status, is_connected, is_in_game, MatchStatus},
    render::RENDER_CONFIG,
    utils::is_emulator,
};

/// Layout of the config shared with external plugins through
/// `ssbu_online_deluxe_set_render_config` (`repr(C)`, so the field order and
/// types can't change).
///
/// Offline play is always Vanilla now, so `menu` and `offline_match` are still
/// parsed to keep that layout (and old config files) working, but they are
/// ignored.
#[repr(C)]
#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct RenderProfileConfig {
    #[allow(dead_code)]
    menu: RenderProfile,
    #[allow(dead_code)]
    offline_match: OfflineMatchRenderProfiles,
    online_match: OnlineMatchRenderProfiles,
}

#[repr(C)]
#[derive(Debug, Default, Deserialize, Clone)]
#[serde(default)]
pub struct OfflineMatchRenderProfiles {
    #[allow(dead_code)]
    singles: RenderProfile,
    #[allow(dead_code)]
    doubles: RenderProfile,
}

#[repr(C)]
#[derive(Debug, Deserialize, Clone)]
#[serde(default)]
pub struct OnlineMatchRenderProfiles {
    singles: RenderProfile,
    doubles: RenderProfile,
}

impl Default for OnlineMatchRenderProfiles {
    fn default() -> Self {
        let default_singles_preset = if is_emulator() {
            RenderProfilePreset::LessLagUltra
        } else {
            RenderProfilePreset::LessLag
        };
        Self {
            singles: RenderProfile {
                preset: default_singles_preset,
                fps_boost_status: FPSBoostStatus::Unspecified,
            },
            doubles: RenderProfile {
                preset: RenderProfilePreset::LessLagDoubles,
                fps_boost_status: FPSBoostStatus::Unspecified,
            },
        }
    }
}

#[repr(u8)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FPSBoostStatus {
    #[default]
    Unspecified = 0,
    Enabled = 1,
    Disabled = 2,
}

#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct RenderProfile {
    preset: RenderProfilePreset,
    fps_boost_status: FPSBoostStatus,
}

impl RenderProfile {
    pub fn new(preset: RenderProfilePreset, boost_enabled: bool) -> Self {
        let fps_boost_status = if boost_enabled {
            FPSBoostStatus::Enabled
        } else {
            FPSBoostStatus::Disabled
        };
        Self {
            preset,
            fps_boost_status,
        }
    }
    pub fn from_settings(rps: &RenderProfileSettings) -> Self {
        let preset = match (
            rps.buffer_mode,
            rps.index_mode,
            rps.vsync_enabled,
            rps.render_opts_enabled,
        ) {
            (BufferMode::Triple, IndexMode::TwoBehind, true, false) => RenderProfilePreset::Vanilla,
            (BufferMode::Double, IndexMode::OneBehind, false, true) => RenderProfilePreset::LessLag,
            (BufferMode::Double, IndexMode::Immediate, false, true) => {
                RenderProfilePreset::LessLagUltra
            }
            (BufferMode::Triple, IndexMode::OneBehind, false, true) => {
                RenderProfilePreset::LessLagDoubles
            }
            _ => RenderProfilePreset::Custom,
        };
        Self::new(preset, rps.boost_enabled)
    }
    pub fn boost_enabled(&self) -> bool {
        self.fps_boost_status == FPSBoostStatus::Enabled
    }
}

impl<'de> Deserialize<'de> for RenderProfile {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let render_profile_string = String::deserialize(deserializer)?;
        let render_profile_str = render_profile_string.trim();

        let boost_enabled = render_profile_str.ends_with("+") && is_emulator();
        let render_profile_str = render_profile_str.trim_end_matches("+");
        let preset = RenderProfilePreset::deserialize(render_profile_str.into_deserializer())?;

        Ok(Self::new(preset, boost_enabled))
    }
}

impl std::fmt::Display for RenderProfile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let preset_str = match self.preset {
            RenderProfilePreset::Vanilla => "Vanilla",
            RenderProfilePreset::LessLag => "LessLag",
            RenderProfilePreset::LessLagUltra => "LLUltra",
            RenderProfilePreset::LessLagDoubles => "LLDoubles",
            RenderProfilePreset::Custom => "Custom",
        };
        let boost_enabled_str = match self.boost_enabled() {
            true => "++",
            false => "",
        };
        write!(f, "{}{}", preset_str, boost_enabled_str)
    }
}

#[repr(u8)]
#[derive(Debug, Default, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RenderProfilePreset {
    #[default]
    Vanilla = 0,
    LessLag = 1,
    #[serde(alias = "LLUltra")]
    LessLagUltra = 2,
    #[serde(alias = "LLDoubles")]
    LessLagDoubles = 3,
    Custom = 4,
}

#[derive(Debug, Clone)]
pub struct RenderProfileSettings {
    buffer_mode: BufferMode,
    index_mode: IndexMode,
    default_resolution_level: ResolutionLevel,
    dynamic_res_enabled: bool,
    vsync_enabled: bool,
    render_opts_enabled: bool,
    boost_enabled: bool,
}

impl RenderProfileSettings {
    pub const fn vanilla() -> Self {
        RenderProfileSettings {
            buffer_mode: BufferMode::Triple,
            index_mode: IndexMode::TwoBehind,
            default_resolution_level: ResolutionLevel::Res1920x1080,
            dynamic_res_enabled: false,
            vsync_enabled: true,
            render_opts_enabled: false,
            boost_enabled: false,
        }
    }
    pub fn less_lag() -> Self {
        let is_emulator = is_emulator();
        RenderProfileSettings {
            buffer_mode: BufferMode::Double,
            index_mode: IndexMode::OneBehind,
            default_resolution_level: ResolutionLevel::Res1920x1080,
            dynamic_res_enabled: !is_emulator,
            vsync_enabled: false,
            render_opts_enabled: true,
            boost_enabled: false,
        }
    }
    pub fn less_lag_ultra() -> Self {
        let is_emulator = is_emulator();
        // Consoles render at 1024x576 so the frame fits in time with immediate
        // indexing and no vsync; ssbusync then crops the window so the TV
        // stretches it to full screen (see `maybe_fix_display_crop`).
        let default_res = match is_emulator {
            true => ResolutionLevel::Res1920x1080,
            false => ResolutionLevel::Res1024x576,
        };
        RenderProfileSettings {
            buffer_mode: BufferMode::Double,
            index_mode: IndexMode::Immediate,
            default_resolution_level: default_res,
            dynamic_res_enabled: !is_emulator,
            vsync_enabled: false,
            render_opts_enabled: true,
            boost_enabled: false,
        }
    }
    pub fn less_lag_doubles() -> Self {
        RenderProfileSettings {
            buffer_mode: BufferMode::Triple,
            index_mode: IndexMode::OneBehind,
            default_resolution_level: ResolutionLevel::Res1920x1080,
            dynamic_res_enabled: true,
            vsync_enabled: false,
            render_opts_enabled: true,
            boost_enabled: false,
        }
    }
    pub fn from_render_profile(rp: RenderProfile) -> Self {
        let mut rps = match rp.preset {
            RenderProfilePreset::Vanilla => RenderProfileSettings::vanilla(),
            RenderProfilePreset::LessLag => RenderProfileSettings::less_lag(),
            RenderProfilePreset::LessLagUltra => RenderProfileSettings::less_lag_ultra(),
            RenderProfilePreset::LessLagDoubles => RenderProfileSettings::less_lag_doubles(),
            // "Custom" only describes settings received from other players; as
            // a choice (e.g. written in config.toml) it falls back to Vanilla
            // instead of closing the game
            RenderProfilePreset::Custom => RenderProfileSettings::vanilla(),
        };
        rps.boost_enabled = rp.boost_enabled();
        rps
    }
    pub fn from_env() -> Self {
        RenderProfileSettings {
            buffer_mode: sync_guest::buffer_mode()
                .flatten()
                .unwrap_or(BufferMode::Triple),
            index_mode: sync_guest::index_mode()
                .flatten()
                .unwrap_or(IndexMode::TwoBehind),
            default_resolution_level: sync_guest::default_game_resolution_level()
                .flatten()
                .unwrap_or(ResolutionLevel::Res1920x1080),
            dynamic_res_enabled: sync_guest::dynamic_resolution_enabled().unwrap_or(false),
            vsync_enabled: sync_guest::vsync_enabled().unwrap_or(true),
            render_opts_enabled: sync_guest::render_opts_enabled().unwrap_or(false),
            boost_enabled: sync_guest::fps_boost_enabled().unwrap_or(false),
        }
    }
    pub fn from_bits(bits: u16) -> Option<Self> {
        Some(Self {
            buffer_mode: BufferMode::from_u32((bits & 0b11) as u32)?,
            index_mode: IndexMode::from_u32(((bits >> 2) & 0b11) as u32)?,
            default_resolution_level: ResolutionLevel::from_u32(((bits >> 4) & 0x7f) as u32)?,
            dynamic_res_enabled: ((bits >> 11) & 1) != 0,
            vsync_enabled: ((bits >> 12) & 1) != 0,
            render_opts_enabled: ((bits >> 13) & 1) != 0,
            boost_enabled: ((bits >> 14) & 1) != 0,
        })
    }
    pub const fn to_bits(&self) -> u16 {
        (self.buffer_mode as u16)
            | ((self.index_mode as u16) << 2)
            | ((self.default_resolution_level as u16) << 4)
            | ((self.dynamic_res_enabled as u16) << 11)
            | ((self.vsync_enabled as u16) << 12)
            | ((self.render_opts_enabled as u16) << 13)
            | ((self.boost_enabled as u16) << 14)
    }

    #[allow(dead_code)]
    pub fn buffer_mode(&self) -> BufferMode {
        self.buffer_mode
    }
    #[allow(dead_code)]
    pub fn index_mode(&self) -> IndexMode {
        self.index_mode
    }
    #[allow(dead_code)]
    pub fn default_resolution_level(&self) -> ResolutionLevel {
        self.default_resolution_level
    }
    #[allow(dead_code)]
    pub fn dynamic_res_enabled(&self) -> bool {
        self.dynamic_res_enabled
    }
    #[allow(dead_code)]
    pub fn vsync_enabled(&self) -> bool {
        self.vsync_enabled
    }
    #[allow(dead_code)]
    pub fn render_opts_enabled(&self) -> bool {
        self.render_opts_enabled
    }
    #[allow(dead_code)]
    pub fn boost_enabled(&self) -> bool {
        self.boost_enabled
    }
}

pub struct RenderProfileManager {
    auto_mode: AtomicBool,
    selected_profile_settings: AtomicU16,
}

#[allow(dead_code)]
impl RenderProfileManager {
    const fn new() -> Self {
        RenderProfileManager {
            auto_mode: AtomicBool::new(true),
            selected_profile_settings: AtomicU16::new(RenderProfileSettings::vanilla().to_bits()),
        }
    }
    pub fn instance() -> &'static Self {
        static RENDER_PROFILE_MANAGER: RenderProfileManager = RenderProfileManager::new();
        &RENDER_PROFILE_MANAGER
    }
    pub fn selected_render_profile_settings(&self) -> RenderProfileSettings {
        RenderProfileSettings::from_bits(self.selected_profile_settings.load(Ordering::SeqCst))
            .unwrap_or_else(RenderProfileSettings::vanilla)
    }
    pub fn active_render_profile_settings() -> RenderProfileSettings {
        RenderProfileSettings::from_env()
    }
    pub fn selected_render_profile(&self) -> RenderProfile {
        RenderProfile::from_settings(&self.selected_render_profile_settings())
    }
    pub fn active_render_profile() -> RenderProfile {
        RenderProfile::from_settings(&Self::active_render_profile_settings())
    }
    pub fn selected_render_profile_set_boost_enabled(&self, boost_enabled: bool) {
        let mut rps = self.selected_render_profile_settings();
        rps.boost_enabled = boost_enabled && is_emulator();
        self.selected_profile_settings
            .store(rps.to_bits(), Ordering::SeqCst);
    }
    pub fn apply_selected_profile_settings(&self) {
        Self::apply_render_profile_settings_immediate(&self.selected_render_profile_settings());
    }
    pub fn select_next_render_profile(&self) -> RenderProfile {
        let selected_rp = self.selected_render_profile();
        if self.is_auto_mode() {
            return selected_rp;
        }
        let next_preset = match selected_rp.preset {
            RenderProfilePreset::Vanilla => RenderProfilePreset::LessLag,
            RenderProfilePreset::LessLag => RenderProfilePreset::LessLagUltra,
            RenderProfilePreset::LessLagUltra => RenderProfilePreset::LessLagDoubles,
            RenderProfilePreset::LessLagDoubles => RenderProfilePreset::Vanilla,
            RenderProfilePreset::Custom => RenderProfilePreset::Vanilla,
        };
        let next_rp = RenderProfile::new(next_preset, selected_rp.boost_enabled());
        let next_rps = RenderProfileSettings::from_render_profile(next_rp);
        self.selected_profile_settings
            .store(next_rps.to_bits(), Ordering::SeqCst);
        next_rp
    }
    pub fn select_prev_render_profile(&self) -> RenderProfile {
        let selected_rp = self.selected_render_profile();
        if self.is_auto_mode() {
            return selected_rp;
        }
        let prev_preset = match selected_rp.preset {
            RenderProfilePreset::Vanilla => RenderProfilePreset::LessLagDoubles,
            RenderProfilePreset::LessLag => RenderProfilePreset::Vanilla,
            RenderProfilePreset::LessLagUltra => RenderProfilePreset::LessLag,
            RenderProfilePreset::LessLagDoubles => RenderProfilePreset::LessLagUltra,
            RenderProfilePreset::Custom => RenderProfilePreset::Vanilla,
        };
        let prev_rp = RenderProfile::new(prev_preset, selected_rp.boost_enabled());
        let prev_rps = RenderProfileSettings::from_render_profile(prev_rp);
        self.selected_profile_settings
            .store(prev_rps.to_bits(), Ordering::SeqCst);
        prev_rp
    }
    pub fn is_auto_mode(&self) -> bool {
        self.auto_mode.load(Ordering::SeqCst)
    }
    pub fn set_auto_mode(&self, auto_mode: bool) {
        self.auto_mode.store(auto_mode, Ordering::SeqCst);
        let num_connected_stations = StationConnectionManager::num_connected_stations();
        self.auto_select_profile(num_connected_stations > 1);
    }
    pub fn poll(
        &self,
        input_snapshot: &InputSnapshot,
        prev: ninput::Buttons,
        next: ninput::Buttons,
    ) -> bool {
        let boost_buttons = input_snapshot.check_buttons_pressed_with_cooldown(&[
            ninput::Buttons::L | ninput::Buttons::R | ninput::Buttons::ZL | ninput::Buttons::X,
            ninput::Buttons::L | ninput::Buttons::R | ninput::Buttons::ZR | ninput::Buttons::X,
        ]);
        if !boost_buttons.is_empty() {
            let rps = self.selected_render_profile_settings();
            self.selected_render_profile_set_boost_enabled(!rps.boost_enabled);
            return true;
        }

        let cycle_buttons = input_snapshot.check_buttons_pressed_with_cooldown(&[prev, next]);
        if cycle_buttons == prev {
            if self.is_auto_mode() {
                self.set_auto_mode(false);
                let selected_rp = self.selected_render_profile();
                let rp =
                    RenderProfile::new(RenderProfilePreset::Vanilla, selected_rp.boost_enabled());
                self.select_render_profile_immediate(rp);
            } else {
                if self.selected_render_profile().preset == RenderProfilePreset::Vanilla {
                    self.set_auto_mode(true);
                } else {
                    self.select_prev_render_profile();
                }
            }
            return true;
        } else if cycle_buttons == next {
            if self.is_auto_mode() {
                self.set_auto_mode(false);
                let selected_rp = self.selected_render_profile();
                let rp =
                    RenderProfile::new(RenderProfilePreset::Vanilla, selected_rp.boost_enabled());
                self.select_render_profile_immediate(rp);
            } else {
                if self.selected_render_profile().preset == RenderProfilePreset::LessLagDoubles {
                    self.set_auto_mode(true);
                } else {
                    self.select_next_render_profile();
                }
            }
            return true;
        }
        false
    }
    /// Profile the config asks for in online matches. Offline never gets here:
    /// offline play is always Vanilla.
    pub fn recommended_render_profile(&self, is_doubles: bool) -> RenderProfile {
        let rc = RENDER_CONFIG.load();
        let online = &rc.render_profile_config.online_match;
        let mut rp = if is_doubles {
            online.doubles
        } else {
            online.singles
        };

        // if boost status is unspecified, inherit from prev render profile
        if rp.fps_boost_status == FPSBoostStatus::Unspecified {
            rp.fps_boost_status = match self.selected_render_profile().boost_enabled() {
                true => FPSBoostStatus::Enabled,
                false => FPSBoostStatus::Disabled,
            };
        }

        rp
    }
    pub fn auto_select_profile(&self, is_doubles: bool) {
        if !self.is_auto_mode() {
            return;
        }
        let rp = self.recommended_render_profile(is_doubles);
        self.select_render_profile_immediate(rp);
        crate::utils::log_event(&format!("auto select profile: {rp} (doubles={is_doubles})"));
    }
    fn select_render_profile_immediate(&self, rp: RenderProfile) {
        self.selected_profile_settings.store(
            RenderProfileSettings::from_render_profile(rp).to_bits(),
            Ordering::SeqCst,
        );
    }
    /// Flags the profile wants, applied on top of whatever else is set in the
    /// current flags (swap markers, pacer, ...).
    fn desired_env_flags(
        rps: &RenderProfileSettings,
        current: sync_guest::EnvironmentFlags,
    ) -> sync_guest::EnvironmentFlags {
        current
            .with(
                sync_guest::EnvironmentFlags::FPS_BOOST_ENABLED,
                rps.boost_enabled && is_emulator(),
            )
            .with(
                sync_guest::EnvironmentFlags::VSYNC_ENABLED,
                rps.vsync_enabled,
            )
            .with(
                sync_guest::EnvironmentFlags::RENDER_OPTS_ENABLED,
                rps.render_opts_enabled,
            )
            .with(
                sync_guest::EnvironmentFlags::TRIPLE_ENABLED,
                rps.buffer_mode == BufferMode::Triple,
            )
            .with_value(
                sync_guest::EnvironmentFlags::INDEX_MODE,
                rps.index_mode as u32,
            )
    }
    fn apply_env_flags(rps: &RenderProfileSettings) {
        if let Some(current) = sync_guest::env_flags() {
            let _ = sync_guest::replace_env_flags(Self::desired_env_flags(rps, current));
        }
    }
    fn apply_overclock(rps: &RenderProfileSettings) {
        if is_emulator() || !RENDER_CONFIG.load().overclocker {
            return;
        }
        let profile = match (RenderProfile::from_settings(rps).preset, is_in_game()) {
            (_, false) => DockedProfile::Rest,
            (
                RenderProfilePreset::Vanilla
                | RenderProfilePreset::LessLag
                | RenderProfilePreset::Custom,
                _,
            ) => DockedProfile::Singles,
            // four fighters on screen need the full clocks
            (RenderProfilePreset::LessLagUltra | RenderProfilePreset::LessLagDoubles, _) => {
                DockedProfile::Ffa
            }
        };
        let _ = sync_guest::profile::apply_docked_profile(profile);
    }
    fn apply_render_profile_settings_immediate(rps: &RenderProfileSettings) {
        let _ = sync_guest::set_default_game_resolution_level(rps.default_resolution_level);
        let _ = sync_guest::set_dynamic_resolution_enabled(rps.dynamic_res_enabled);
        Self::apply_env_flags(rps);
        Self::apply_overclock(rps);
    }
    fn apply_vanilla() {
        Self::apply_render_profile_settings_immediate(&RenderProfileSettings::vanilla());
    }
}

const DRIFT_CHECK_INTERVAL_FRAMES: u32 = 60;
const DRIFT_MAX_ATTEMPTS: u8 = 3;
const DRIFT_FLAGS_MASK: u32 = sync_guest::EnvironmentFlags::TRIPLE_ENABLED
    | sync_guest::EnvironmentFlags::INDEX_MODE
    | sync_guest::EnvironmentFlags::VSYNC_ENABLED
    | sync_guest::EnvironmentFlags::RENDER_OPTS_ENABLED
    | sync_guest::EnvironmentFlags::FPS_BOOST_ENABLED;
const SWAPPING_FLAGS_MASK: u32 =
    sync_guest::EnvironmentFlags::SWAPPING_BUFFER | sync_guest::EnvironmentFlags::SWAPPING_INDEX;

static DRIFT_COUNTDOWN: AtomicU32 = AtomicU32::new(DRIFT_CHECK_INTERVAL_FRAMES);
static DRIFT_ATTEMPTS: AtomicU8 = AtomicU8::new(0);

pub(crate) fn match_init() {
    crate::net::mark_arena_mode_for_ssbusync();
    DRIFT_COUNTDOWN.store(DRIFT_CHECK_INTERVAL_FRAMES, Ordering::Relaxed);
    DRIFT_ATTEMPTS.store(0, Ordering::Relaxed);

    let match_status = get_match_status();
    let is_online_match = match_status != MatchStatus::Training && is_connected();
    if is_online_match {
        let manager = RenderProfileManager::instance();
        if manager.is_auto_mode() {
            manager.auto_select_profile(match_status == MatchStatus::Doubles);
        }
        manager.apply_selected_profile_settings();
        crate::utils::log_event(&format!(
            "match init: online, profile {}",
            manager.selected_render_profile()
        ));
    } else {
        // offline matches and training always run the stock settings
        RenderProfileManager::apply_vanilla();
        crate::utils::log_event("match init: offline, vanilla");
    }
}

/// Checks (about once a second) that the render flags the game is running
/// with still match the selected profile during an online match, and puts them
/// back if something reverted them.
///
/// Only the flags are compared: resolution and overclock are left alone, and
/// nothing is done while ssbusync is in the middle of swapping buffers (the
/// real buffer mode lags behind the requested one during a swap, which used to
/// look like drift and caused a reapply loop). Gives up after a few attempts
/// per match in case ssbusync deliberately refuses the change.
pub(crate) fn maybe_reapply_match_profile() {
    if !crate::net::is_in_valid_online_game() {
        return;
    }
    let countdown = DRIFT_COUNTDOWN.load(Ordering::Relaxed);
    if countdown > 0 {
        DRIFT_COUNTDOWN.store(countdown - 1, Ordering::Relaxed);
        return;
    }
    DRIFT_COUNTDOWN.store(DRIFT_CHECK_INTERVAL_FRAMES, Ordering::Relaxed);

    let attempts = DRIFT_ATTEMPTS.load(Ordering::Relaxed);
    if attempts >= DRIFT_MAX_ATTEMPTS {
        return;
    }
    let Some(current) = sync_guest::env_flags() else {
        return;
    };
    if current.bits() & SWAPPING_FLAGS_MASK != 0 {
        return;
    }
    let selected = RenderProfileManager::instance().selected_render_profile_settings();
    let wanted = RenderProfileManager::desired_env_flags(&selected, current);
    if (wanted.bits() ^ current.bits()) & DRIFT_FLAGS_MASK == 0 {
        return;
    }
    DRIFT_ATTEMPTS.store(attempts + 1, Ordering::Relaxed);
    crate::utils::log_event(&format!(
        "render flags drifted (attempt {}): current={:#x} wanted={:#x}, reapplying",
        attempts + 1,
        current.bits(),
        wanted.bits()
    ));
    crate::net::mark_arena_mode_for_ssbusync();
    RenderProfileManager::apply_env_flags(&selected);
}

pub(crate) fn match_cleanup() {
    RenderProfileManager::apply_vanilla();
}

/// Frames the window crop may lag behind a resolution change before we step in.
/// ssbusync itself needs as many frames as there are buffers in flight (1-3),
/// and nothing is done while a buffer swap is still running, so this is plenty.
const CROP_GRACE_FRAMES: u32 = 10;
/// The first retries are quick; if they don't take, keep trying at a slower
/// pace (about every 2 seconds) instead of giving up.
const CROP_FAST_RETRIES: u8 = 3;
const CROP_SLOW_GRACE_FRAMES: u32 = 120;
/// Total retries per requested resolution, in case ssbusync can't crop at all.
const CROP_MAX_RETRIES: u8 = 8;

static CROP_MISMATCH_FRAMES: AtomicU32 = AtomicU32::new(0);
static CROP_RETRIES: AtomicU8 = AtomicU8::new(0);
static CROP_LAST_REQUESTED: AtomicU64 = AtomicU64::new(0);

fn pack_resolution(res: &sync_guest::Resolution) -> u64 {
    ((res.width as u64) << 32) | res.height as u64
}

/// Makes sure the picture is stretched to the whole screen after a resolution
/// change. Called every frame.
///
/// How ssbusync does it (same code in 1.3.0 and 1.3.2): after the render
/// resolution changes it counts frames, and when the count is *exactly* the
/// number of buffers in flight it crops the window to the new size (the TV
/// then scales that crop to full screen) and records it as the apparent
/// resolution. LLUltra changes the resolution and switches triple -> double
/// buffering at the same time; if the switch lands on the wrong frame the count
/// skips past the new buffer number, the crop never happens, and the game shows
/// up small in the top-left corner (with the old frame around it) until the
/// next resolution change.
///
/// Here: once no buffer swap is running, if the apparent resolution still
/// differs from the requested one after a few frames, the same resolution is
/// requested again so ssbusync restarts its count with the buffer number
/// already settled.
pub(crate) fn maybe_fix_display_crop() {
    let (Some(requested), Some(apparent), Some(flags)) = (
        sync_guest::current_game_resolution(),
        sync_guest::apparent_game_resolution(),
        sync_guest::env_flags(),
    ) else {
        return;
    };

    let requested_bits = pack_resolution(&requested);
    if CROP_LAST_REQUESTED.swap(requested_bits, Ordering::Relaxed) != requested_bits {
        CROP_RETRIES.store(0, Ordering::Relaxed);
        CROP_MISMATCH_FRAMES.store(0, Ordering::Relaxed);
    }
    if requested_bits == pack_resolution(&apparent) || flags.bits() & SWAPPING_FLAGS_MASK != 0 {
        CROP_MISMATCH_FRAMES.store(0, Ordering::Relaxed);
        return;
    }
    let retries = CROP_RETRIES.load(Ordering::Relaxed);
    if retries >= CROP_MAX_RETRIES {
        return;
    }
    let grace = if retries < CROP_FAST_RETRIES {
        CROP_GRACE_FRAMES
    } else {
        CROP_SLOW_GRACE_FRAMES
    };
    if CROP_MISMATCH_FRAMES.fetch_add(1, Ordering::Relaxed) + 1 < grace {
        return;
    }
    CROP_MISMATCH_FRAMES.store(0, Ordering::Relaxed);
    let Some(Some(level)) = sync_guest::default_game_resolution_level() else {
        return;
    };
    CROP_RETRIES.store(retries + 1, Ordering::Relaxed);

    // ssbusync only re-applies when the value changes, so step to a
    // neighbouring level and straight back. Both writes usually land before
    // ssbusync's next frame, so it simply re-applies the same resolution.
    let neighbour = if level == ResolutionLevel::Res1920x1080 {
        ResolutionLevel::Res1600x900
    } else {
        ResolutionLevel::Res1920x1080
    };
    let _ = sync_guest::set_default_game_resolution_level(neighbour);
    let _ = sync_guest::set_default_game_resolution_level(level);

    crate::utils::log_event(&format!(
        "display crop stuck at {}x{} for {}x{}, re-requesting the resolution (try {})",
        apparent.width,
        apparent.height,
        requested.width,
        requested.height,
        retries + 1
    ));
}

pub(super) fn on_nro_load() {
    RenderProfileManager::apply_vanilla();
}
