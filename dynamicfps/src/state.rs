//! Pure state-machine logic for Dynamic FPS: power state resolution, frame rate limiting,
//! idle tracking, initial-click suppression, and smooth volume transitions.

use crate::battery::{BatterySnapshot, BatteryState};
use crate::config::{
    DynamicFpsConfig, GraphicsState, IdleCondition, IgnoreInitialClick, NO_FRAME_RATE_LIMIT,
    PowerState, VOLUME_TRANSITION_IMMEDIATE,
};
use mod_api::{CloudStatus, SoundSource};
use std::sync::atomic::{AtomicU32, Ordering};

/// Window after regaining focus during which accidental clicks are ignored (`ClickIgnoreHandler`).
pub const CLICK_IGNORE_WINDOW_MS: u64 = 10;

/// Inputs used to decide the active `PowerState`.
#[derive(Clone, Copy, Debug)]
pub struct PowerStateInput {
    pub mod_enabled: bool,
    pub disabled_by_user: bool,
    pub forcing_low_fps: bool,
    pub focused: bool,
    pub hovered: bool,
    pub minimized: bool,
    pub idle: bool,
    pub battery: BatterySnapshot,
    pub battery_enabled: bool,
    pub battery_switch_states: bool,
}

/// Resolve the active `PowerState` in Dynamic FPS's exact priority order.
pub fn resolve_power_state(input: PowerStateInput) -> PowerState {
    if input.disabled_by_user || !input.mod_enabled {
        PowerState::Focused
    } else if input.forcing_low_fps {
        PowerState::Unfocused
    } else if input.focused {
        if input.idle {
            PowerState::Abandoned
        } else if input.battery_enabled
            && input.battery_switch_states
            && input.battery.has_batteries
            && input.battery.state == BatteryState::Discharging
        {
            PowerState::Unplugged
        } else {
            PowerState::Focused
        }
    } else if input.hovered {
        PowerState::Hovered
    } else if !input.minimized {
        PowerState::Unfocused
    } else {
        PowerState::Invisible
    }
}

/// What the frame rate decision of one frame depends on besides the config.
#[derive(Clone, Copy, Debug)]
pub struct LimitInput {
    /// The limit the game is about to use.
    pub original: i32,
    pub state: PowerState,
    /// `false` right after entering a state, so one frame renders at once.
    pub has_rendered_first_frame: bool,
    pub in_world: bool,
    /// A resource reload's overlay is up (`ClientHost::reload_overlay_visible`).
    pub reload_overlay_visible: bool,
    /// The mod is active (enabled and not switched off by the player).
    pub active: bool,
}

/// The answer to `framerate_limit`, which takes the game's place.
///
/// - While a reload overlay is up the game's limit stands: the overlay's own frames drive the
///   reload, so throttling or skipping them would stall it.
/// - `Focused` keeps the game's limit, except that **Uncap Menu FPS** lifts it to unlimited
///   while no world is open.
/// - A target of `260` (unlimited) leaves the game's limit alone.
/// - Any other target replaces the game's limit, above its throttles too, and `0` returns `0`:
///   skip the frame's render.
/// - When `has_rendered_first_frame` is `false` after entering a throttled state, one frame
///   renders at the game's limit so HUD status changes appear without waiting.
pub fn limit_for(config: &DynamicFpsConfig, input: LimitInput) -> i32 {
    let LimitInput {
        original,
        state,
        has_rendered_first_frame,
        in_world,
        reload_overlay_visible,
        active,
    } = input;
    if reload_overlay_visible {
        return original;
    }
    if state == PowerState::Focused {
        return if active && config.uncap_menu_frame_rate && !in_world {
            NO_FRAME_RATE_LIMIT
        } else {
            original
        };
    }
    let target = config.state(state).frame_rate_target;
    if target >= NO_FRAME_RATE_LIMIT || (!has_rendered_first_frame && target < 15) {
        return original;
    }
    target.max(0)
}

/// Tracks user activity to determine when the window enters the `Abandoned` (Idle) state.
#[derive(Clone, Debug, Default)]
pub struct IdleTracker {
    last_activity_ms: Option<u64>,
    last_camera_pose: Option<([f64; 3], f32, f32)>,
    last_cursor: Option<[f32; 2]>,
}

impl IdleTracker {
    pub fn on_activity(&mut self, now_ms: u64) {
        self.last_activity_ms = Some(now_ms);
    }

    pub fn ensure_initialized(&mut self, now_ms: u64) {
        if self.last_activity_ms.is_none() {
            self.last_activity_ms = Some(now_ms);
        }
    }

    /// Observe cursor and camera position/rotation; any change counts as user activity.
    pub fn observe_motion(
        &mut self,
        now_ms: u64,
        cursor: [f32; 2],
        camera_pose: Option<([f64; 3], f32, f32)>,
    ) {
        self.ensure_initialized(now_ms);

        if let Some(prev) = self.last_cursor
            && (prev[0] != cursor[0] || prev[1] != cursor[1])
        {
            self.on_activity(now_ms);
        }
        self.last_cursor = Some(cursor);

        if let Some(pose) = camera_pose {
            if let Some(prev) = self.last_camera_pose
                && prev != pose
            {
                self.on_activity(now_ms);
            }
            self.last_camera_pose = Some(pose);
        } else {
            self.last_camera_pose = None;
        }
    }

    pub fn is_idle(
        &self,
        now_ms: u64,
        config: &DynamicFpsConfig,
        battery: BatterySnapshot,
    ) -> bool {
        if config.idle.timeout_seconds == 0 {
            return false;
        }
        if config.idle.condition == IdleCondition::OnBattery
            && (!battery.has_batteries || battery.state != BatteryState::Discharging)
        {
            return false;
        }
        let Some(last) = self.last_activity_ms else {
            return false;
        };
        now_ms.saturating_sub(last) >= u64::from(config.idle.timeout_seconds) * 1000
    }
}

/// Tracks window focus transitions to cancel accidental clicks during the first 10 ms after focus.
#[derive(Clone, Debug)]
pub struct ClickIgnoreTracker {
    was_focused: bool,
    focused_at_ms: Option<u64>,
}

impl Default for ClickIgnoreTracker {
    fn default() -> Self {
        Self {
            was_focused: true,
            focused_at_ms: None,
        }
    }
}

impl ClickIgnoreTracker {
    /// Update focus state. Returns `true` when focus changed.
    pub fn observe_focus(&mut self, focused: bool, now_ms: u64) -> bool {
        if focused == self.was_focused {
            return false;
        }
        self.was_focused = focused;
        if focused {
            self.focused_at_ms = Some(now_ms);
        }
        true
    }

    pub fn should_ignore_click(
        &self,
        now_ms: u64,
        mode: IgnoreInitialClick,
        screen_open: bool,
    ) -> bool {
        match mode {
            IgnoreInitialClick::Disabled => false,
            IgnoreInitialClick::InWorld if screen_open => false,
            IgnoreInitialClick::InWorld | IgnoreInitialClick::Constant => self
                .focused_at_ms
                .is_some_and(|at| now_ms <= at.saturating_add(CLICK_IGNORE_WINDOW_MS)),
        }
    }
}

/// Smoothly interpolates per-`SoundSource` volume multipliers across client ticks (20 Hz).
#[derive(Clone, Debug)]
pub struct SmoothVolumeTracker {
    current: [f32; 11],
}

impl Default for SmoothVolumeTracker {
    fn default() -> Self {
        Self { current: [1.0; 11] }
    }
}

impl SmoothVolumeTracker {
    /// Advance all 11 source multipliers by one client tick (1/20 s) toward `state`'s targets.
    pub fn tick(&mut self, config: &DynamicFpsConfig, state: PowerState) {
        let state_cfg = config.state(state);
        let speed = config.volume_transition;

        for source in SoundSource::ALL {
            let idx = source.index();
            let desired = state_cfg.volume_multiplier(source);
            let cur = self.current[idx];
            if (cur - desired).abs() <= f32::EPSILON {
                self.current[idx] = desired;
                continue;
            }
            if cur < desired {
                if speed.up >= VOLUME_TRANSITION_IMMEDIATE {
                    self.current[idx] = desired;
                } else {
                    self.current[idx] = (cur + speed.up / 20.0).min(desired);
                }
            } else if speed.down >= VOLUME_TRANSITION_IMMEDIATE {
                self.current[idx] = desired;
            } else {
                self.current[idx] = (cur - speed.down / 20.0).max(desired);
            }
        }
    }

    /// Snap immediately if transitions are disabled in `config`.
    pub fn on_state_change(&mut self, config: &DynamicFpsConfig, state: PowerState) {
        if !config.volume_transition.is_active() {
            let state_cfg = config.state(state);
            for source in SoundSource::ALL {
                self.current[source.index()] = state_cfg.volume_multiplier(source);
            }
        }
    }

    pub fn snapshot(&self) -> [f32; 11] {
        self.current
    }
}

/// Lock-free atomic snapshot of the 11 smoothed volume multipliers for the `play_sound` hot path.
pub struct AtomicVolumeTable([AtomicU32; 11]);

impl AtomicVolumeTable {
    pub const fn new() -> Self {
        let one = 1.0_f32.to_bits();
        Self([
            AtomicU32::new(one),
            AtomicU32::new(one),
            AtomicU32::new(one),
            AtomicU32::new(one),
            AtomicU32::new(one),
            AtomicU32::new(one),
            AtomicU32::new(one),
            AtomicU32::new(one),
            AtomicU32::new(one),
            AtomicU32::new(one),
            AtomicU32::new(one),
        ])
    }

    pub fn store(&self, values: [f32; 11]) {
        for (slot, val) in self.0.iter().zip(values) {
            slot.store(val.to_bits(), Ordering::Relaxed);
        }
    }

    /// Effective combined volume multiplier for a sound on `source` (includes `Master`).
    pub fn effective_factor(&self, source: SoundSource) -> f32 {
        let master = f32::from_bits(self.0[SoundSource::Master.index()].load(Ordering::Relaxed));
        if master <= 0.0 {
            return 0.0;
        }
        if source == SoundSource::Master {
            master
        } else {
            let cat = f32::from_bits(self.0[source.index()].load(Ordering::Relaxed));
            (cat * master).clamp(0.0, 1.0)
        }
    }
}

/// What Dynamic FPS asks the host to hold for the current power state: session video options,
/// toast hold, sound scales and pause, and the F3 FPS line text.
#[derive(Clone, Debug, PartialEq)]
pub struct HostEffects {
    pub vsync: Option<bool>,
    pub clouds: Option<CloudStatus>,
    pub view_bobbing: Option<bool>,
    pub toasts_held: bool,
    pub sounds_paused: bool,
    pub sound_scales: [f32; 11],
    pub debug_text: Option<String>,
}

impl HostEffects {
    /// Nothing overridden: what the host holds before the mod acts.
    pub fn neutral() -> Self {
        Self {
            vsync: None,
            clouds: None,
            view_bobbing: None,
            toasts_held: false,
            sounds_paused: false,
            sound_scales: [1.0; 11],
            debug_text: None,
        }
    }
}

/// Resolve the host effects for `state`; `volumes` are the smoothed per-source multipliers.
pub fn desired_effects(
    state: PowerState,
    config: &DynamicFpsConfig,
    volumes: [f32; 11],
) -> HostEffects {
    let mut effects = HostEffects::neutral();
    effects.sound_scales = volumes.map(|v| v.clamp(0.0, 1.0));
    if state == PowerState::Focused {
        return effects;
    }
    let state_cfg = config.state(state);
    effects.vsync = Some(state_cfg.enable_vsync);
    match state_cfg.graphics_state {
        GraphicsState::Default => {}
        GraphicsState::Reduced => effects.clouds = Some(CloudStatus::Fast),
        GraphicsState::Minimal => {
            effects.clouds = Some(CloudStatus::Off);
            effects.view_bobbing = Some(false);
        }
    }
    effects.toasts_held = !state_cfg.show_toasts;
    effects.sounds_paused = volumes[SoundSource::Master.index()] <= 0.0;
    effects.debug_text = format_debug_line(state, config);
    effects
}

/// Format the F3 debug line matching Dynamic FPS's `DebugEntryFpsMixin` phrasing.
pub fn format_debug_line(state: PowerState, config: &DynamicFpsConfig) -> Option<String> {
    if state == PowerState::Focused {
        return None;
    }
    let target = config.state(state).frame_rate_target;
    if target < 15 {
        Some(format!(
            "§cDynamic FPS (rT: {} P: {})§r",
            target,
            state.key()
        ))
    } else {
        Some(format!("§cDynamic FPS (P: {})§r", state.key()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_input() -> PowerStateInput {
        PowerStateInput {
            mod_enabled: true,
            disabled_by_user: false,
            forcing_low_fps: false,
            focused: true,
            hovered: false,
            minimized: false,
            idle: false,
            battery: BatterySnapshot::default(),
            battery_enabled: false,
            battery_switch_states: false,
        }
    }

    #[test]
    fn power_state_priority_matches_original() {
        // Default focused
        assert_eq!(resolve_power_state(base_input()), PowerState::Focused);

        // Disabled overrides forced low FPS and unfocused
        let mut inp = base_input();
        inp.disabled_by_user = true;
        inp.forcing_low_fps = true;
        inp.focused = false;
        assert_eq!(resolve_power_state(inp), PowerState::Focused);

        // Forced low FPS overrides focused & idle
        let mut inp = base_input();
        inp.forcing_low_fps = true;
        inp.idle = true;
        assert_eq!(resolve_power_state(inp), PowerState::Unfocused);

        // Focused + idle -> Abandoned (wins over Unplugged)
        let mut inp = base_input();
        inp.idle = true;
        inp.battery_enabled = true;
        inp.battery_switch_states = true;
        inp.battery = BatterySnapshot {
            has_batteries: true,
            charge: 40,
            state: BatteryState::Discharging,
        };
        assert_eq!(resolve_power_state(inp), PowerState::Abandoned);

        // Focused + battery discharging -> Unplugged
        inp.idle = false;
        assert_eq!(resolve_power_state(inp), PowerState::Unplugged);

        // Unfocused + hovered -> Hovered
        let mut inp = base_input();
        inp.focused = false;
        inp.hovered = true;
        inp.minimized = true;
        assert_eq!(resolve_power_state(inp), PowerState::Hovered);

        // Unfocused + not minimized -> Unfocused
        inp.hovered = false;
        inp.minimized = false;
        assert_eq!(resolve_power_state(inp), PowerState::Unfocused);

        // Unfocused + minimized -> Invisible
        inp.minimized = true;
        assert_eq!(resolve_power_state(inp), PowerState::Invisible);
    }

    fn limit_input(original: i32, state: PowerState) -> LimitInput {
        LimitInput {
            original,
            state,
            has_rendered_first_frame: true,
            in_world: true,
            reload_overlay_visible: false,
            active: true,
        }
    }

    #[test]
    fn limit_for_replaces_the_game_limit_and_renders_first_frame_immediately() {
        let cfg = DynamicFpsConfig::default();

        // Focused keeps original
        assert_eq!(limit_for(&cfg, limit_input(120, PowerState::Focused)), 120);

        // Unfocused default is 1 FPS, but the first frame before the flag stays unthrottled
        let mut first = limit_input(120, PowerState::Unfocused);
        first.has_rendered_first_frame = false;
        assert_eq!(limit_for(&cfg, first), 120);
        assert_eq!(limit_for(&cfg, limit_input(120, PowerState::Unfocused)), 1);

        // Invisible default is 0 -> skip the frame
        assert_eq!(limit_for(&cfg, limit_input(10, PowerState::Invisible)), 0);

        // A target above the game's own limit raises it
        let mut cfg_high = DynamicFpsConfig::default();
        cfg_high.unfocused.frame_rate_target = 60;
        assert_eq!(
            limit_for(&cfg_high, limit_input(10, PowerState::Unfocused)),
            60
        );

        // Unlimited target (260) leaves original untouched
        assert_eq!(
            limit_for(&cfg, limit_input(144, PowerState::Unplugged)),
            144
        );
    }

    #[test]
    fn the_reload_overlay_is_never_throttled_or_skipped() {
        let cfg = DynamicFpsConfig::default();
        let mut input = limit_input(60, PowerState::Invisible);
        input.reload_overlay_visible = true;
        assert_eq!(limit_for(&cfg, input), 60);
    }

    #[test]
    fn uncap_menu_lifts_the_limit_only_outside_a_world_while_active() {
        let mut cfg = DynamicFpsConfig {
            uncap_menu_frame_rate: true,
            ..Default::default()
        };
        let mut menu = limit_input(60, PowerState::Focused);
        menu.in_world = false;
        assert_eq!(limit_for(&cfg, menu), NO_FRAME_RATE_LIMIT);
        menu.in_world = true;
        assert_eq!(limit_for(&cfg, menu), 60);
        menu.in_world = false;
        menu.active = false;
        assert_eq!(limit_for(&cfg, menu), 60);
        cfg.uncap_menu_frame_rate = false;
        menu.active = true;
        assert_eq!(limit_for(&cfg, menu), 60);
    }

    #[test]
    fn idle_tracker_respects_timeout_condition_and_activity() {
        let mut cfg = DynamicFpsConfig::default();
        cfg.idle.timeout_seconds = 60;
        cfg.idle.condition = IdleCondition::None;

        let mut tracker = IdleTracker::default();
        tracker.on_activity(10_000);
        assert!(!tracker.is_idle(69_999, &cfg, BatterySnapshot::default()));
        assert!(tracker.is_idle(70_000, &cfg, BatterySnapshot::default()));

        // Cursor motion resets idle timer
        tracker.observe_motion(70_500, [10.0, 20.0], None);
        tracker.observe_motion(71_000, [11.0, 20.0], None);
        assert!(!tracker.is_idle(100_000, &cfg, BatterySnapshot::default()));

        // Vanilla condition still activates Dynamic FPS idle after timeout
        cfg.idle.condition = IdleCondition::Vanilla;
        assert!(!tracker.is_idle(130_999, &cfg, BatterySnapshot::default()));
        assert!(tracker.is_idle(131_000, &cfg, BatterySnapshot::default()));

        // Zero timeout disables idle regardless of condition
        cfg.idle.timeout_seconds = 0;
        assert!(!tracker.is_idle(999_999, &cfg, BatterySnapshot::default()));
        cfg.idle.timeout_seconds = 60;

        // OnBattery requires discharging battery
        cfg.idle.condition = IdleCondition::OnBattery;
        let charging = BatterySnapshot {
            has_batteries: true,
            charge: 50,
            state: BatteryState::Charging,
        };
        let discharging = BatterySnapshot {
            has_batteries: true,
            charge: 50,
            state: BatteryState::Discharging,
        };
        assert!(!tracker.is_idle(999_999, &cfg, charging));
        assert!(tracker.is_idle(999_999, &cfg, discharging));
    }

    #[test]
    fn click_ignore_tracker_enforces_10ms_window_and_mode() {
        let mut tracker = ClickIgnoreTracker::default();
        assert!(tracker.observe_focus(false, 1000));
        assert!(tracker.observe_focus(true, 2000));

        assert!(!tracker.should_ignore_click(2005, IgnoreInitialClick::Disabled, false));
        assert!(tracker.should_ignore_click(2005, IgnoreInitialClick::InWorld, false));
        assert!(!tracker.should_ignore_click(2005, IgnoreInitialClick::InWorld, true));
        assert!(tracker.should_ignore_click(2010, IgnoreInitialClick::Constant, true));
        assert!(!tracker.should_ignore_click(2011, IgnoreInitialClick::Constant, true));
    }

    #[test]
    fn smooth_volume_transitions_fade_at_configured_rates() {
        let cfg = DynamicFpsConfig::default();
        let mut smooth = SmoothVolumeTracker::default();

        // Unfocused default: master = 0.25, down = 0.5/s = 0.025/tick.
        // After 10 ticks: 1.0 - 0.25 = 0.75. After 30 ticks: reaches 0.25.
        for _ in 0..10 {
            smooth.tick(&cfg, PowerState::Unfocused);
        }
        assert!((smooth.snapshot()[SoundSource::Master.index()] - 0.75).abs() < 1e-4);

        for _ in 0..20 {
            smooth.tick(&cfg, PowerState::Unfocused);
        }
        assert!((smooth.snapshot()[SoundSource::Master.index()] - 0.25).abs() < 1e-4);

        // Focused: up = 1.0/s = 0.05/tick -> 15 ticks from 0.25 back to 1.0.
        for _ in 0..15 {
            smooth.tick(&cfg, PowerState::Focused);
        }
        assert!((smooth.snapshot()[SoundSource::Master.index()] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn atomic_volume_table_combines_master_and_source() {
        let table = AtomicVolumeTable::new();
        let mut values = [1.0; 11];
        values[SoundSource::Master.index()] = 0.5;
        values[SoundSource::Music.index()] = 0.4;
        table.store(values);

        assert!((table.effective_factor(SoundSource::Master) - 0.5).abs() < 1e-6);
        assert!((table.effective_factor(SoundSource::Music) - 0.2).abs() < 1e-6);
        assert!((table.effective_factor(SoundSource::Blocks) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn focused_state_overrides_nothing() {
        let cfg = DynamicFpsConfig::default();
        assert_eq!(
            desired_effects(PowerState::Focused, &cfg, [1.0; 11]),
            HostEffects::neutral()
        );
    }

    #[test]
    fn unfocused_state_holds_toasts_and_sets_vsync_and_text() {
        let mut cfg = DynamicFpsConfig::default();
        cfg.unfocused.show_toasts = false;
        cfg.unfocused.enable_vsync = true;
        cfg.unfocused.graphics_state = GraphicsState::Default;
        let fx = desired_effects(PowerState::Unfocused, &cfg, [1.0; 11]);
        assert!(fx.toasts_held);
        assert_eq!(fx.vsync, Some(true));
        assert_eq!(fx.clouds, None);
        assert_eq!(fx.view_bobbing, None);
        assert!(!fx.sounds_paused);
        assert!(fx.debug_text.is_some());
    }

    #[test]
    fn graphics_presets_map_to_clouds_and_bobbing() {
        let mut cfg = DynamicFpsConfig::default();
        cfg.invisible.graphics_state = GraphicsState::Reduced;
        let fx = desired_effects(PowerState::Invisible, &cfg, [1.0; 11]);
        assert_eq!(fx.clouds, Some(CloudStatus::Fast));
        assert_eq!(fx.view_bobbing, None);
        cfg.invisible.graphics_state = GraphicsState::Minimal;
        let fx = desired_effects(PowerState::Invisible, &cfg, [1.0; 11]);
        assert_eq!(fx.clouds, Some(CloudStatus::Off));
        assert_eq!(fx.view_bobbing, Some(false));
    }

    #[test]
    fn sounds_pause_once_master_is_silent() {
        let cfg = DynamicFpsConfig::default();
        let mut volumes = [1.0; 11];
        volumes[SoundSource::Master.index()] = 0.2;
        let fx = desired_effects(PowerState::Unfocused, &cfg, volumes);
        assert!(!fx.sounds_paused);
        assert!((fx.sound_scales[SoundSource::Master.index()] - 0.2).abs() < 1e-6);
        volumes[SoundSource::Master.index()] = 0.0;
        assert!(desired_effects(PowerState::Unfocused, &cfg, volumes).sounds_paused);
    }

    #[test]
    fn debug_line_formats_only_when_not_focused() {
        let cfg = DynamicFpsConfig::default();
        assert_eq!(format_debug_line(PowerState::Focused, &cfg), None);
        assert_eq!(
            format_debug_line(PowerState::Unfocused, &cfg).as_deref(),
            Some("§cDynamic FPS (rT: 1 P: unfocused)§r")
        );
        assert_eq!(
            format_debug_line(PowerState::Hovered, &cfg).as_deref(),
            Some("§cDynamic FPS (P: hovered)§r")
        );
    }
}
