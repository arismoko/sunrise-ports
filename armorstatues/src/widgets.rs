//! Armor Statues tabbed screen widgets: the stock Sunrise screen widgets (`Button`,
//! `SpriteIconButton`, `Slider`, `Checkbox`, `TextField`, `StringWidget`, `SolidColorWidget`)
//! laid out per tab, plus the few bespoke controls (tab bar, 2D pose pads, pose preset cards).
use std::sync::Arc;

use mod_api::client::widgets::{
    Button, Checkbox, ScreenWidget, ScreenWidgetId, ScreenWidgets, Slider, SolidColorWidget,
    SpriteIconButton, StringWidget, TextField, WidgetNarration, WidgetTooltip,
};
use mod_api::{ClientHost, DrawContext, Identifier, Text};

use crate::client::{
    ClientState, SharedState, apply_alignment, apply_pose_now, confirm_active, draw_button_bg,
    draw_slider_track, flush_and_send_edit, flush_dirty, get_clamp_rotations, get_clipboard,
    get_first_pose_index, get_move_increment_index, lock, send_edit, send_vt_trigger,
    set_clamp_rotations, set_clipboard, set_confirm, set_first_pose_index,
    set_move_increment_index, switch_tab,
};
use crate::commands::{
    VT_CHECK_TARGET, VT_LOCK, VT_SWAP_MAINHAND_HEAD, VT_SWAP_MAINHAND_OFFHAND, VT_TOOL_RACK,
    VT_UNLOCK,
};
use crate::model::{
    Alignment, DEFAULT_POSE, DEFAULT_SCALE, DEGREES_SNAP_INTERVAL, EditMessage, MAX_NAME_LEN,
    MAX_SCALE, MIN_SCALE, MOVE_INCREMENTS, MUTATORS, POSES, PartMutator, SQUARE_SLIDER_KEY_STEP,
    StyleOption, SyncMode, Tab, format_four_decimals, format_two_decimals, from_log_scale,
    from_wrapped_degrees, mirror_pose, random_pose, round_sixteenth, snap_value, to_log_scale,
    to_wrapped_degrees,
};

pub const PANEL_W: f32 = 210.0;
pub const PANEL_H: f32 = 188.0;
pub const TAB_W: f32 = 36.0;
pub const TAB_H: f32 = 26.0;
pub const TAB_STRIDE: f32 = 27.0;

pub const CONFIRM_IMG_TICKS: u32 = 20;
pub const CONFIRM_TXT_TICKS: u32 = 30;

/// Confirmation IDs for buttons that show a tick / "Aligned!" state.
pub const CONFIRM_RANDOMIZE: u32 = 1;
pub const CONFIRM_RESET: u32 = 2;
pub const CONFIRM_MIRROR: u32 = 3;
pub const CONFIRM_COPY: u32 = 4;
pub const CONFIRM_PASTE: u32 = 5;
pub const CONFIRM_SCALE_RESET: u32 = 6;
pub const CONFIRM_CENTERED: u32 = 7;
pub const CONFIRM_CORNERED: u32 = 8;
pub const CONFIRM_ALIGN_BASE: u32 = 10;
pub const CONFIRM_VT_BASE: u32 = 20;

/// Where the Vanilla Tweaks credits `?` button sends the player.
pub const CREDITS_URL: &str = "https://vanillatweaks.net/";

const GREEN: u32 = 0xFF55FF55;
const CYAN: u32 = 0xFF55FFFF;

pub fn tabs_start_y(count: usize) -> f32 {
    let n = count as f32;
    let total = n * TAB_H + (n - 1.0);
    ((PANEL_H - total) / 2.0).floor()
}

pub fn tab_rect(origin: [f32; 2], count: usize, index: usize) -> [f32; 4] {
    [
        origin[0] - 32.0,
        origin[1] + tabs_start_y(count) + TAB_STRIDE * index as f32,
        32.0,
        TAB_H,
    ]
}

pub fn hovered_tab(origin: [f32; 2], tabs: &[Tab], mouse: [f32; 2]) -> Option<Tab> {
    for (i, &tab) in tabs.iter().enumerate() {
        let [x, y, w, h] = tab_rect(origin, tabs.len(), i);
        if mouse[0] > x && mouse[0] <= x + w && mouse[1] > y && mouse[1] <= y + h {
            return Some(tab);
        }
    }
    None
}

pub fn position_row_y(origin: [f32; 2], row: usize) -> f32 {
    let total = 6.0 * 22.0 + 5.0 * 7.0;
    let start_y = ((PANEL_H - total) / 2.0).floor();
    origin[1] + start_y + row as f32 * 29.0
}

pub fn alignment_row_y(origin: [f32; 2], row: usize) -> f32 {
    let total = 5.0 * 22.0 + 4.0 * 7.0;
    let start_y = ((PANEL_H - total) / 2.0).floor() + 7.0;
    origin[1] + start_y + row as f32 * 29.0
}

pub fn style_checkbox_y(origin: [f32; 2], creative: bool, index: usize) -> f32 {
    let count = if creative { 7.0 } else { 6.0 };
    let start_y = ((PANEL_H - count * 20.0 - (count - 1.0) * 2.0) / 2.0).floor();
    origin[1] + start_y + index as f32 * 22.0
}

pub fn position_row_visible(focus_row: Option<usize>, row: usize) -> bool {
    match focus_row {
        None => true,
        Some(active) if active == row => true,
        // `PositionControlsWidget.alwaysVisible`: visible unless a slider row (0 or 1) is focused.
        Some(active) if row == 2 => active >= 2,
        // `PositionComponentWidget.alwaysVisible`: X/Y/Z stay visible when Move By (2) is focused.
        Some(2) if row >= 3 => true,
        _ => false,
    }
}

/// Everything that decides which widgets are mounted. A change remounts the screen's widgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutKey {
    tab: Tab,
    focus_row: Option<usize>,
    first_pose: usize,
    /// Position readouts in 1/16 blocks (text fields hold their text when mounted).
    readout: [i64; 3],
    nonce: u32,
}

pub fn layout_key(s: &ClientState) -> LayoutKey {
    let position = s.tab == Tab::Position;
    LayoutKey {
        tab: s.tab,
        focus_row: s.focus_row,
        first_pose: if s.tab == Tab::Poses {
            get_first_pose_index()
        } else {
            0
        },
        readout: if position {
            [0, 1, 2].map(|i| (round_sixteenth(s.stand.pos[i]) * 16.0).round() as i64)
        } else {
            [0; 3]
        },
        nonce: s.rebuild_nonce,
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RotAction {
    Lock,
    Tip,
    Randomize,
    Reset,
    Mirror,
    Copy,
    Paste,
}

impl RotAction {
    fn confirm_id(self) -> Option<u32> {
        match self {
            Self::Randomize => Some(CONFIRM_RANDOMIZE),
            Self::Reset => Some(CONFIRM_RESET),
            Self::Mirror => Some(CONFIRM_MIRROR),
            Self::Copy => Some(CONFIRM_COPY),
            Self::Paste => Some(CONFIRM_PASTE),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AlignAction {
    Centered,
    Cornered,
    Surface(Alignment),
}

impl AlignAction {
    fn confirm_id(self) -> u32 {
        match self {
            Self::Centered => CONFIRM_CENTERED,
            Self::Cornered => CONFIRM_CORNERED,
            Self::Surface(a) => {
                CONFIRM_ALIGN_BASE + Alignment::ALL.iter().position(|&x| x == a).unwrap_or(0) as u32
            }
        }
    }

    fn label_key(self) -> &'static str {
        match self {
            Self::Centered => "screen.statuemenus.position.centered",
            Self::Cornered => "screen.statuemenus.position.cornered",
            Self::Surface(a) => a.translation_key(),
        }
    }

    fn description_key(self) -> &'static str {
        match self {
            Self::Centered => "screen.statuemenus.position.centered.description",
            Self::Cornered => "screen.statuemenus.position.cornered.description",
            Self::Surface(a) => a.description_key(),
        }
    }
}

/// Vanilla Tweaks tab buttons (`ArmorStandVanillaTweaksScreen`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VanillaTweaksAction {
    CheckTarget,
    Lock,
    Unlock,
    ToolRack,
    SwapHands,
    SwapHead,
}

impl VanillaTweaksAction {
    pub const ALL: [Self; 6] = [
        Self::CheckTarget,
        Self::Lock,
        Self::Unlock,
        Self::ToolRack,
        Self::SwapHands,
        Self::SwapHead,
    ];

    pub fn trigger_id(self) -> i32 {
        match self {
            Self::CheckTarget => VT_CHECK_TARGET,
            Self::Lock => VT_LOCK,
            Self::Unlock => VT_UNLOCK,
            Self::ToolRack => VT_TOOL_RACK,
            Self::SwapHands => VT_SWAP_MAINHAND_OFFHAND,
            Self::SwapHead => VT_SWAP_MAINHAND_HEAD,
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            Self::CheckTarget => "screen.armorstatues.vanilla_tweaks.check_target",
            Self::Lock => "screen.armorstatues.vanilla_tweaks.lock",
            Self::Unlock => "screen.armorstatues.vanilla_tweaks.unlock",
            Self::ToolRack => "screen.armorstatues.vanilla_tweaks.tool_rack",
            Self::SwapHands => "screen.armorstatues.vanilla_tweaks.swap_hands",
            Self::SwapHead => "screen.armorstatues.vanilla_tweaks.swap_head",
        }
    }

    pub fn description_key(self) -> &'static str {
        match self {
            Self::CheckTarget => "screen.armorstatues.vanilla_tweaks.check_target.description",
            Self::Lock => "screen.armorstatues.vanilla_tweaks.lock.description",
            Self::Unlock => "screen.armorstatues.vanilla_tweaks.unlock.description",
            Self::ToolRack => "screen.armorstatues.vanilla_tweaks.tool_rack.description",
            Self::SwapHands => "screen.armorstatues.vanilla_tweaks.swap_hands.description",
            Self::SwapHead => "screen.armorstatues.vanilla_tweaks.swap_head.description",
        }
    }

    pub fn rect(self, o: [f32; 2]) -> [f32; 4] {
        match self {
            Self::CheckTarget => [o[0] + 8.0, alignment_row_y(o, 0) + 1.0, 194.0, 20.0],
            Self::Lock => [o[0] + 8.0, alignment_row_y(o, 1) + 1.0, 94.0, 20.0],
            Self::Unlock => [o[0] + 8.0 + 100.0, alignment_row_y(o, 1) + 1.0, 94.0, 20.0],
            Self::ToolRack => [o[0] + 8.0, alignment_row_y(o, 2) + 1.0, 194.0, 20.0],
            Self::SwapHands => [o[0] + 8.0, alignment_row_y(o, 3) + 1.0, 194.0, 20.0],
            Self::SwapHead => [o[0] + 8.0, alignment_row_y(o, 4) + 1.0, 194.0, 20.0],
        }
    }

    fn confirm_id(self) -> u32 {
        CONFIRM_VT_BASE + Self::ALL.iter().position(|&a| a == self).unwrap_or(0) as u32
    }
}

/// Buttons whose label, enabled state, tooltip or colour follow the state while mounted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DynKind {
    Rot(RotAction),
    /// Position row 0: the Focus button, or Scale Reset while Alt is held.
    ScaleOrFocus,
    Increment(usize),
    Align(AlignAction),
    Vt(VanillaTweaksAction),
}

/// What a [`DynKind`] button shows for the current state.
#[derive(Clone, Debug, PartialEq)]
pub struct DynView {
    pub message: Text,
    pub active: bool,
    pub tooltip: Option<Text>,
    pub color: Option<u32>,
}

fn tr_text(key: &str) -> Text {
    Text::translate(key, vec![])
}

pub fn dyn_view(kind: DynKind, s: &ClientState) -> DynView {
    let confirmed = |id: u32| confirm_active(s, id);
    match kind {
        DynKind::Rot(action) => {
            let done = action.confirm_id().is_some_and(confirmed);
            let glyph = match action {
                RotAction::Lock => {
                    if get_clamp_rotations() {
                        "L"
                    } else {
                        "U"
                    }
                }
                RotAction::Tip => "?",
                RotAction::Randomize => "R",
                RotAction::Reset => "↺",
                RotAction::Mirror => "<->",
                RotAction::Copy => "C",
                RotAction::Paste => "P",
            };
            let tooltip = match action {
                RotAction::Lock => if get_clamp_rotations() {
                    "screen.statuemenus.rotations.limited"
                } else {
                    "screen.statuemenus.rotations.unlimited"
                }
                .to_owned(),
                RotAction::Tip => format!("screen.statuemenus.rotations.tip{}", s.tip_index),
                RotAction::Randomize => "screen.statuemenus.rotations.randomize".to_owned(),
                RotAction::Reset => "screen.statuemenus.rotations.reset".to_owned(),
                RotAction::Mirror => "screen.statuemenus.rotations.mirror".to_owned(),
                RotAction::Copy => "screen.statuemenus.rotations.copy".to_owned(),
                RotAction::Paste => "screen.statuemenus.rotations.paste".to_owned(),
            };
            DynView {
                message: Text::literal(if done { "✓" } else { glyph }),
                active: action != RotAction::Paste || get_clipboard().is_some(),
                tooltip: Some(tr_text(&tooltip)),
                color: done.then_some(GREEN),
            }
        }
        DynKind::ScaleOrFocus => {
            let alt = s.alt_held;
            let done = confirmed(CONFIRM_SCALE_RESET);
            let glyph = if alt { "↺" } else { "O" };
            DynView {
                message: Text::literal(if done { "✓" } else { glyph }),
                active: true,
                tooltip: Some(tr_text(if alt {
                    "screen.statuemenus.rotations.reset"
                } else {
                    "screen.statuemenus.position.focus"
                })),
                color: if done {
                    Some(GREEN)
                } else if !alt && s.focus_row == Some(0) {
                    Some(CYAN)
                } else {
                    None
                },
            }
        }
        DynKind::Increment(i) => {
            let inc = MOVE_INCREMENTS[i];
            let px = (inc * 16.0).round() as i32;
            let tooltip = Text::translate(
                "screen.statuemenus.position.pixels",
                vec![Text::literal(px.to_string())],
            )
            .append(Text::literal("\n"))
            .append(Text::translate(
                "screen.statuemenus.position.blocks",
                vec![Text::literal(format_four_decimals(inc))],
            ));
            DynView {
                message: Text::literal(px.to_string()),
                active: get_move_increment_index() != i,
                tooltip: Some(tooltip),
                color: None,
            }
        }
        DynKind::Align(action) => {
            let done = confirmed(action.confirm_id());
            DynView {
                message: tr_text(if done {
                    "screen.statuemenus.position.aligned"
                } else {
                    action.label_key()
                }),
                active: true,
                tooltip: Some(tr_text(action.description_key())),
                color: done.then_some(GREEN),
            }
        }
        DynKind::Vt(action) => {
            let done = confirmed(action.confirm_id());
            DynView {
                message: tr_text(if done {
                    "screen.armorstatues.vanilla_tweaks.trigger_sent"
                } else {
                    action.label_key()
                }),
                active: true,
                tooltip: Some(tr_text(action.description_key())),
                color: done.then_some(GREEN),
            }
        }
    }
}

/// A button whose view follows the state, remembered so it is only updated when it changes.
pub struct DynButton {
    pub id: ScreenWidgetId,
    pub kind: DynKind,
    pub last: DynView,
}

/// One widget to mount for the current layout.
pub enum Mount {
    Button(Box<Button>, Option<Box<(DynKind, DynView)>>),
    Widget(Box<dyn ScreenWidget>),
    Field(Box<TextField>),
}

/// Mounts `items`, returning the ids to remove on the next layout and the dynamic buttons.
pub fn apply_layout(
    ws: &mut dyn ScreenWidgets,
    items: Vec<Mount>,
) -> (Vec<ScreenWidgetId>, Vec<DynButton>) {
    let mut ids = Vec::with_capacity(items.len());
    let mut dyns = Vec::new();
    for item in items {
        match item {
            Mount::Button(button, view) => {
                let id = ws.add_button(*button);
                ids.push(id);
                if let Some(boxed) = view {
                    let (kind, last) = *boxed;
                    dyns.push(DynButton { id, kind, last });
                }
            }
            Mount::Widget(widget) => ids.push(ws.add_widget(widget)),
            Mount::Field(field) => ids.push(ws.add_text_field(*field)),
        }
    }
    (ids, dyns)
}

fn tip(key: &str) -> WidgetTooltip {
    WidgetTooltip::new(tr_text(key))
}

fn static_button(
    rect: [f32; 4],
    message: &str,
    tooltip: Option<&str>,
    press: impl FnMut(&mut mod_api::client::widgets::ButtonState, &mut dyn ClientHost) + Send + 'static,
) -> Mount {
    let mut button = Button::new(rect, Text::literal(message), press);
    if let Some(key) = tooltip {
        button = button.tooltip(tip(key));
    }
    Mount::Button(Box::new(button), None)
}

fn dyn_button(
    shared: &SharedState,
    kind: DynKind,
    rect: [f32; 4],
    press: impl FnMut(&mut mod_api::client::widgets::ButtonState, &mut dyn ClientHost) + Send + 'static,
) -> Mount {
    let view = dyn_view(kind, &lock(shared));
    let mut button = Button::new(rect, view.message.clone(), press).active(view.active);
    if let Some(tooltip) = &view.tooltip {
        button = button.tooltip(WidgetTooltip::new(tooltip.clone()));
    }
    if let Some(color) = view.color {
        button = button.label_text_color(color);
    }
    Mount::Button(Box::new(button), Some(Box::new((kind, view))))
}

fn open_credits_link(shared: &SharedState, host: &mut dyn ClientHost) {
    // The prompt replaces this screen and returns to it: `link_pending` keeps the close of the
    // replaced screen from ending the session.
    lock(shared).link_pending = true;
    if host.confirm_link(CREDITS_URL, false).is_err() {
        lock(shared).link_pending = false;
    }
}

fn rot_press(shared: &SharedState, action: RotAction, host: &mut dyn ClientHost) {
    let mut s = lock(shared);
    match action {
        RotAction::Lock => set_clamp_rotations(!get_clamp_rotations()),
        RotAction::Randomize => {
            let pose = random_pose(get_clamp_rotations());
            apply_pose_now(host, &mut s, pose, false);
            set_confirm(&mut s, CONFIRM_RANDOMIZE, CONFIRM_IMG_TICKS);
        }
        RotAction::Reset => {
            apply_pose_now(host, &mut s, DEFAULT_POSE, false);
            set_confirm(&mut s, CONFIRM_RESET, CONFIRM_IMG_TICKS);
        }
        RotAction::Mirror => {
            let pose = mirror_pose(&s.stand.pose);
            apply_pose_now(host, &mut s, pose, true);
            set_confirm(&mut s, CONFIRM_MIRROR, CONFIRM_IMG_TICKS);
        }
        RotAction::Copy => {
            set_clipboard(s.stand.pose);
            set_confirm(&mut s, CONFIRM_COPY, CONFIRM_IMG_TICKS);
        }
        RotAction::Paste => {
            if let Some(pose) = get_clipboard() {
                apply_pose_now(host, &mut s, pose, false);
                set_confirm(&mut s, CONFIRM_PASTE, CONFIRM_IMG_TICKS);
            }
        }
        RotAction::Tip => {}
    }
}

fn align_press(shared: &SharedState, action: AlignAction, host: &mut dyn ClientHost) {
    let mut s = lock(shared);
    match action {
        AlignAction::Centered => {
            let pos = [
                s.stand.pos[0].floor() + 0.5,
                s.stand.pos[1].floor(),
                s.stand.pos[2].floor() + 0.5,
            ];
            s.stand.pos = pos;
            send_edit(host, &mut s, &EditMessage::Position(pos));
        }
        AlignAction::Cornered => {
            let pos = [
                s.stand.pos[0].floor(),
                s.stand.pos[1].floor(),
                s.stand.pos[2].floor(),
            ];
            s.stand.pos = pos;
            send_edit(host, &mut s, &EditMessage::Position(pos));
        }
        AlignAction::Surface(a) => apply_alignment(host, &mut s, a),
    }
    set_confirm(&mut s, action.confirm_id(), CONFIRM_TXT_TICKS);
}

/// Builds every widget the layout `key` shows, reading the current state.
pub fn build_layout(host: &dyn ClientHost, shared: &SharedState, key: LayoutKey) -> Vec<Mount> {
    let (o, mode, stand, name) = {
        let s = lock(shared);
        (s.origin, s.mode, s.stand.clone(), s.name.clone())
    };
    let mut out: Vec<Mount> = Vec::new();
    let focus = key.focus_row;

    if focus.is_none() {
        let tabs = Tab::tabs_for(mode);
        for (index, &tab) in tabs.iter().enumerate() {
            out.push(Mount::Widget(Box::new(TabButtonWidget {
                state: Arc::clone(shared),
                tab,
                index,
                count: tabs.len(),
            })));
        }
        if key.tab.has_close_button() {
            let sh = Arc::clone(shared);
            out.push(Mount::Widget(Box::new(
                SpriteIconButton::icon_only(
                    [o[0] + PANEL_W - 23.0, o[1] + 8.0, 15.0, 15.0],
                    "widget/cross_button",
                    move |host| {
                        flush_dirty(host, &mut lock(&sh));
                        host.close_screen();
                    },
                )
                .tooltip(tip("gui.done")),
            )));
        }
        if matches!(key.tab, Tab::Poses | Tab::Alignments | Tab::VanillaTweaks) {
            let sh = Arc::clone(shared);
            out.push(static_button(
                [o[0] + 6.0, o[1] + 6.0, 20.0, 20.0],
                "?",
                Some("screen.statuemenus.poses.credits"),
                move |_, host| open_credits_link(&sh, host),
            ));
        }
    }

    match key.tab {
        Tab::Rotations => {
            let rects = [
                (RotAction::Lock, [83.0, 10.0, 20.0, 20.0]),
                (RotAction::Tip, [107.0, 10.0, 20.0, 20.0]),
                (RotAction::Randomize, [83.0, 34.0, 20.0, 20.0]),
                (RotAction::Reset, [107.0, 34.0, 20.0, 20.0]),
                (RotAction::Mirror, [83.0, 134.0, 44.0, 20.0]),
                (RotAction::Copy, [83.0, 158.0, 20.0, 20.0]),
                (RotAction::Paste, [107.0, 158.0, 20.0, 20.0]),
            ];
            for (action, r) in rects {
                let sh = Arc::clone(shared);
                out.push(dyn_button(
                    shared,
                    DynKind::Rot(action),
                    [o[0] + r[0], o[1] + r[1], r[2], r[3]],
                    move |_, host| rot_press(&sh, action, host),
                ));
            }
            for i in 0..MUTATORS.len() {
                out.push(Mount::Widget(Box::new(SquareSliderWidget::new(
                    Arc::clone(shared),
                    i,
                ))));
                out.push(Mount::Widget(Box::new(ZSliderWidget::new(
                    Arc::clone(shared),
                    i,
                ))));
            }
        }
        Tab::Poses => {
            let first = key.first_pose;
            for prev in [true, false] {
                let active = if prev {
                    first >= 4
                } else {
                    first + 4 < POSES.len()
                };
                out.push(Mount::Widget(Box::new(
                    SpriteIconButton::icon_only(
                        [
                            o[0] + if prev { 17.0 } else { 49.0 },
                            o[1] + 153.0,
                            20.0,
                            20.0,
                        ],
                        if prev {
                            "widget/page_backward"
                        } else {
                            "widget/page_forward"
                        },
                        move |_| {
                            let idx = get_first_pose_index();
                            let next = if prev { idx.saturating_sub(4) } else { idx + 4 };
                            if next < POSES.len() {
                                set_first_pose_index(next);
                            }
                        },
                    )
                    .active(active),
                )));
            }
            for card_idx in 0..4 {
                if first + card_idx < POSES.len() {
                    out.push(Mount::Widget(Box::new(PoseCardButton {
                        state: Arc::clone(shared),
                        card_idx,
                        first,
                    })));
                }
            }
        }
        Tab::Style => {
            let (sh_change, sh_submit) = (Arc::clone(shared), Arc::clone(shared));
            out.push(Mount::Field(Box::new(
                TextField::new([o[0] + 14.0, o[1] + 30.0, 76.0, 12.0], MAX_NAME_LEN)
                    .value(name)
                    .hint(tr_text("screen.statuemenus.style.hint"))
                    .tooltip(tip("screen.statuemenus.style.tooltip"))
                    .on_change(move |value, _| {
                        let mut s = lock(&sh_change);
                        s.name = value.to_owned();
                        s.name_dirty_ticks = 20;
                    })
                    .on_submit(move |_, host| {
                        let mut s = lock(&sh_submit);
                        s.name_dirty_ticks = 0;
                        flush_dirty(host, &mut s);
                    }),
            )));
            for (i, &option) in StyleOption::STYLE_TAB.iter().enumerate() {
                if option.creative_only() && !stand.creative {
                    continue;
                }
                let sh = Arc::clone(shared);
                out.push(Mount::Widget(Box::new(
                    Checkbox::new(
                        [
                            o[0] + 96.0,
                            style_checkbox_y(o, stand.creative, i),
                            102.0,
                            20.0,
                        ],
                        tr_text(option.translation_key()),
                        option.get(&stand),
                    )
                    .tooltip(tip(option.description_key()))
                    .on_change(move |checked, host| {
                        let mut s = lock(&sh);
                        let prev = s.stand.clone();
                        option.set(&mut s.stand, checked);
                        let sent = flush_and_send_edit(
                            host,
                            &mut s,
                            EditMessage::Style {
                                option,
                                value: checked,
                            },
                        );
                        if !sent {
                            s.stand = prev;
                            s.rebuild_nonce = s.rebuild_nonce.wrapping_add(1);
                        }
                    }),
                )));
            }
        }
        Tab::Position => build_position(host, shared, key, o, &stand, &mut out),
        Tab::Alignments => {
            let actions = std::iter::once(AlignAction::Centered)
                .chain(std::iter::once(AlignAction::Cornered))
                .chain(Alignment::ALL.into_iter().map(AlignAction::Surface));
            for action in actions {
                let rect = match action {
                    AlignAction::Centered => [o[0] + 8.0, alignment_row_y(o, 0) + 1.0, 94.0, 20.0],
                    AlignAction::Cornered => {
                        [o[0] + 108.0, alignment_row_y(o, 0) + 1.0, 94.0, 20.0]
                    }
                    AlignAction::Surface(a) => {
                        let idx = Alignment::ALL.iter().position(|&x| x == a).unwrap_or(0);
                        [o[0] + 8.0, alignment_row_y(o, 1 + idx) + 1.0, 194.0, 20.0]
                    }
                };
                let sh = Arc::clone(shared);
                out.push(dyn_button(
                    shared,
                    DynKind::Align(action),
                    rect,
                    move |_, host| align_press(&sh, action, host),
                ));
            }
        }
        Tab::VanillaTweaks => {
            if mode == SyncMode::VanillaTweaks {
                for action in VanillaTweaksAction::ALL {
                    let sh = Arc::clone(shared);
                    out.push(dyn_button(
                        shared,
                        DynKind::Vt(action),
                        action.rect(o),
                        move |_, host| {
                            let close_after = action == VanillaTweaksAction::CheckTarget;
                            {
                                let mut s = lock(&sh);
                                send_vt_trigger(host, &s, action.trigger_id());
                                set_confirm(&mut s, action.confirm_id(), CONFIRM_TXT_TICKS);
                            }
                            if close_after {
                                host.close_screen();
                            }
                        },
                    ));
                }
            }
        }
        Tab::Equipment => {}
    }
    out
}

fn build_position(
    host: &dyn ClientHost,
    shared: &SharedState,
    key: LayoutKey,
    o: [f32; 2],
    stand: &crate::model::StandSnapshot,
    out: &mut Vec<Mount>,
) {
    let focus = key.focus_row;
    const LABELS: [&str; 6] = [
        "screen.statuemenus.position.scale",
        "screen.statuemenus.position.rotation",
        "screen.statuemenus.position.move_by",
        "screen.statuemenus.position.x",
        "screen.statuemenus.position.y",
        "screen.statuemenus.position.z",
    ];
    for (row, label_key) in LABELS.iter().enumerate() {
        if !position_row_visible(focus, row) {
            continue;
        }
        let label = tr_text(label_key);
        let ry = position_row_y(o, row);
        if focus.is_some() {
            let w = host.text_width(&label) as f32;
            let cx = o[0] + 44.0;
            out.push(Mount::Widget(Box::new(SolidColorWidget::new(
                [cx - w * 0.5 - 2.0, ry + 4.0, w + 4.0, 13.0],
                0x4000_0000,
            ))));
        }
        out.push(Mount::Widget(Box::new(
            StringWidget::new([o[0] + 8.0, ry, 72.0, 22.0], label).centered(true),
        )));
    }

    let focus_button = |row: usize| {
        let sh = Arc::clone(shared);
        let rect = [o[0] + 182.0, position_row_y(o, row) + 1.0, 20.0, 20.0];
        let toggle = move |s: &mut ClientState| {
            s.focus_row = if s.focus_row == Some(row) {
                None
            } else {
                Some(row)
            };
        };
        (sh, rect, toggle)
    };

    if position_row_visible(focus, 0) {
        let ry = position_row_y(o, 0);
        let sh = Arc::clone(shared);
        out.push(Mount::Widget(Box::new(
            Slider::new(
                [o[0] + 84.0, ry + 1.0, 90.0, 20.0],
                0.0,
                1.0,
                0.0,
                from_log_scale(f64::from(stand.scale)).clamp(0.0, 1.0),
                Text::literal(""),
            )
            .label_format(|v| Text::literal(format_two_decimals(f64::from(to_log_scale(v)))))
            .on_change(move |v, _| {
                let mut s = lock(&sh);
                s.stand.scale = to_log_scale(v).clamp(MIN_SCALE, MAX_SCALE);
                s.dirty_scale = true;
            }),
        )));
        let (sh, rect, toggle) = focus_button(0);
        out.push(dyn_button(
            shared,
            DynKind::ScaleOrFocus,
            rect,
            move |_, host| {
                let mut s = lock(&sh);
                if host.modifiers().alt() {
                    s.stand.scale = DEFAULT_SCALE;
                    s.dirty_scale = false;
                    send_edit(host, &mut s, &EditMessage::Scale(DEFAULT_SCALE));
                    set_confirm(&mut s, CONFIRM_SCALE_RESET, CONFIRM_IMG_TICKS);
                } else {
                    toggle(&mut s);
                }
            },
        ));
    }

    if position_row_visible(focus, 1) {
        let ry = position_row_y(o, 1);
        let sh = Arc::clone(shared);
        out.push(Mount::Widget(Box::new(
            Slider::new(
                [o[0] + 84.0, ry + 1.0, 90.0, 20.0],
                0.0,
                1.0,
                DEGREES_SNAP_INTERVAL,
                from_wrapped_degrees(f64::from(stand.yaw)).clamp(0.0, 1.0),
                Text::literal(""),
            )
            .label_format(|v| {
                Text::translate(
                    "screen.statuemenus.position.degrees",
                    vec![Text::literal(format_two_decimals(f64::from(
                        to_wrapped_degrees(snap_value(v, DEGREES_SNAP_INTERVAL)),
                    )))],
                )
            })
            .on_change(move |v, _| {
                let mut s = lock(&sh);
                s.stand.yaw = to_wrapped_degrees(v);
                s.dirty_rotation = true;
            }),
        )));
    }

    if position_row_visible(focus, 2) {
        let ry = position_row_y(o, 2);
        for index in 0..MOVE_INCREMENTS.len() {
            let extra = if index > 1 { 1.0 } else { 0.0 };
            out.push(dyn_button(
                shared,
                DynKind::Increment(index),
                [
                    o[0] + 84.0 + index as f32 * 24.0 + extra,
                    ry + 1.0,
                    20.0,
                    20.0,
                ],
                move |_, _| set_move_increment_index(index),
            ));
        }
    }

    for axis in 0..3 {
        let row = 3 + axis;
        if !position_row_visible(focus, row) {
            continue;
        }
        let ry = position_row_y(o, row);
        out.push(Mount::Field(Box::new(
            TextField::new([o[0] + 85.0, ry, 66.0, 22.0], 16)
                .value(format_four_decimals(round_sixteenth(stand.pos[axis])))
                .editable(false),
        )));
        for up in [true, false] {
            let sh = Arc::clone(shared);
            let px = (MOVE_INCREMENTS[get_move_increment_index()] * 16.0).round() as i32;
            let key = if up {
                "screen.statuemenus.position.increment"
            } else {
                "screen.statuemenus.position.decrement"
            };
            let tooltip = Text::translate(
                key,
                vec![Text::translate(
                    "screen.statuemenus.position.pixels",
                    vec![Text::literal(px.to_string())],
                )],
            );
            let button = Button::new(
                [o[0] + 157.0, ry + if up { 1.0 } else { 11.0 }, 20.0, 10.0],
                Text::literal(if up { "▲" } else { "▼" }),
                move |_, host| {
                    let inc = MOVE_INCREMENTS[get_move_increment_index()];
                    let delta = if up { inc } else { -inc };
                    let mut s = lock(&sh);
                    let current = round_sixteenth(s.stand.pos[axis]);
                    let next = round_sixteenth(current + delta);
                    if (next - current).abs() > 1e-9 {
                        s.stand.pos[axis] = next;
                        let pos = s.stand.pos;
                        send_edit(host, &mut s, &EditMessage::Position(pos));
                    }
                },
            )
            .tooltip(WidgetTooltip::new(tooltip));
            out.push(Mount::Button(Box::new(button), None));
        }
    }

    for row in 1..6 {
        if !position_row_visible(focus, row) {
            continue;
        }
        let (sh, rect, toggle) = focus_button(row);
        let mut button = Button::new(rect, Text::literal("O"), move |_, _| {
            toggle(&mut lock(&sh));
        })
        .tooltip(tip("screen.statuemenus.position.focus"));
        if focus == Some(row) {
            button = button.label_text_color(CYAN);
        }
        out.push(Mount::Button(Box::new(button), None));
    }
}

/// One tab of the left tab bar (`recipe_book/tab` art with the tab's item icon).
pub struct TabButtonWidget {
    pub state: SharedState,
    pub tab: Tab,
    pub index: usize,
    pub count: usize,
}

impl TabButtonWidget {
    fn select(&self, host: &mut dyn ClientHost) -> bool {
        let mut s = lock(&self.state);
        if s.focus_row.is_some() || s.tab == self.tab {
            return false;
        }
        switch_tab(host, &mut s, self.tab, true);
        true
    }
}

impl ScreenWidget for TabButtonWidget {
    fn bounds(&self) -> [f32; 4] {
        tab_rect(lock(&self.state).origin, self.count, self.index)
    }

    fn render(
        &mut self,
        host: &dyn ClientHost,
        draw: &mut dyn DrawContext,
        _mouse: [f32; 2],
        _hovered: bool,
        _focused: bool,
        _partial_tick: f32,
    ) {
        let r = self.bounds();
        let selected = lock(&self.state).tab == self.tab;
        let sprite = if selected {
            "recipe_book/tab_selected"
        } else {
            "recipe_book/tab"
        };
        let draw_x = if selected { r[0] } else { r[0] + 3.0 };
        let draw_w = if selected { TAB_W } else { TAB_W - 3.0 };
        draw.gui_nine_slice(sprite, [draw_x, r[1], draw_w, TAB_H], 0xFFFFFFFF);
        if let Ok(id) = Identifier::parse(self.tab.icon_item())
            && let Some(key) = host.item_key(&id)
        {
            draw.item(key, [r[0] + 10.0, r[1] + 5.0], 16.0);
        }
    }

    fn mouse_clicked(
        &mut self,
        host: &mut dyn ClientHost,
        _mouse: [f32; 2],
        button: i32,
        _modifiers: u32,
        _double_click: bool,
    ) -> bool {
        button == 0 && self.select(host)
    }

    fn key_pressed(
        &mut self,
        host: &mut dyn ClientHost,
        key: &str,
        _repeat: bool,
        _modifiers: u32,
    ) -> bool {
        matches!(
            key,
            "key.keyboard.enter" | "key.keyboard.keypad.enter" | "key.keyboard.space"
        ) && self.select(host)
    }

    fn tooltip(&self) -> Option<WidgetTooltip> {
        // Not while an item is carried on the Equipment tab (the tab tooltip would cover slots).
        (!lock(&self.state).carrying).then(|| tip(self.tab.translation_key()))
    }

    fn narration(&self, _mouse: [f32; 2]) -> Option<WidgetNarration> {
        Some(WidgetNarration::Button {
            message: tr_text(self.tab.translation_key()),
            active: true,
        })
    }
}

/// 2D square slider (horizontal = Y inverted, vertical = X) on the Rotations tab.
pub struct SquareSliderWidget {
    pub state: SharedState,
    pub mutator_idx: usize,
    dragging: bool,
    key_edit: bool,
}

impl SquareSliderWidget {
    pub fn new(state: SharedState, mutator_idx: usize) -> Self {
        Self {
            state,
            mutator_idx,
            dragging: false,
            key_edit: false,
        }
    }

    fn update_from_mouse(&mut self, host: &dyn ClientHost, mouse: [f32; 2]) {
        let r = self.bounds();
        let mods = host.modifiers();
        let lock_h = mods.alt();
        let lock_v = mods.shift();
        let m = MUTATORS[self.mutator_idx];
        let clamp = get_clamp_rotations();
        let mut s = lock(&self.state);
        let mut changed = false;
        if !lock_h {
            let nh = ((f64::from(mouse[0]) - f64::from(r[0] + 8.0)) / f64::from(r[2] - 15.0))
                .clamp(0.0, 1.0);
            m.set_normalized_axis(&mut s.stand.pose, 1, nh, clamp);
            changed = true;
        }
        if !lock_v {
            let nv = ((f64::from(mouse[1]) - f64::from(r[1] + 8.0)) / f64::from(r[3] - 15.0))
                .clamp(0.0, 1.0);
            m.set_normalized_axis(&mut s.stand.pose, 0, nv, clamp);
            changed = true;
        }
        if changed {
            s.dirty_pose = true;
        }
    }
}

impl ScreenWidget for SquareSliderWidget {
    fn bounds(&self) -> [f32; 4] {
        let o = lock(&self.state).origin;
        let col = (self.mutator_idx % 2) as f32;
        let row = (self.mutator_idx / 2) as f32;
        [
            o[0] + 23.0 + col * 110.0,
            o[1] + 7.0 + row * 60.0,
            54.0,
            54.0,
        ]
    }

    fn visible(&self) -> bool {
        lock(&self.state).tab == Tab::Rotations
    }

    fn active(&self) -> bool {
        let m = MUTATORS[self.mutator_idx];
        let s = lock(&self.state);
        !m.is_arm || s.stand.show_arms || s.mode != SyncMode::Network
    }

    fn render(
        &mut self,
        host: &dyn ClientHost,
        draw: &mut dyn DrawContext,
        _mouse: [f32; 2],
        hovered: bool,
        focused: bool,
        _partial_tick: f32,
    ) {
        let r = self.bounds();
        let active = self.active();
        let m = MUTATORS[self.mutator_idx];
        let clamp = get_clamp_rotations();
        let (nh, nv) = {
            let s = lock(&self.state);
            (
                m.normalized_axis(&s.stand.pose, 1, clamp),
                m.normalized_axis(&s.stand.pose, 0, clamp),
            )
        };
        let handle = 13.0_f32;
        let sx = (nh as f32) * (r[2] - handle - 2.0);
        let sy = (nv as f32) * (r[3] - handle - 2.0);

        let mods = host.modifiers();
        let lock_h = mods.alt();
        let lock_v = mods.shift();
        if !active || !(hovered || focused) || (!lock_h && !lock_v) {
            draw_slider_track(draw, r);
        } else if lock_h && lock_v {
            draw_slider_track(draw, [r[0] + sx, r[1] + sy, handle + 2.0, handle + 2.0]);
        } else if lock_h {
            draw_slider_track(draw, [r[0] + sx, r[1], handle + 2.0, r[3]]);
        } else {
            draw_slider_track(draw, [r[0], r[1] + sy, r[2], handle + 2.0]);
        }
        draw_button_bg(
            draw,
            [r[0] + 1.0 + sx, r[1] + 1.0 + sy, handle, handle],
            active,
            active && (hovered || self.key_edit),
        );
    }

    fn mouse_clicked(
        &mut self,
        host: &mut dyn ClientHost,
        mouse: [f32; 2],
        button: i32,
        _modifiers: u32,
        _double_click: bool,
    ) -> bool {
        if button != 0 || !self.active() {
            return false;
        }
        self.dragging = true;
        self.update_from_mouse(host, mouse);
        true
    }

    fn mouse_dragged(
        &mut self,
        host: &mut dyn ClientHost,
        mouse: [f32; 2],
        button: i32,
        _delta: [f32; 2],
        _modifiers: u32,
    ) -> bool {
        if button != 0 || !self.dragging || !self.active() {
            return false;
        }
        self.update_from_mouse(host, mouse);
        true
    }

    fn mouse_released(
        &mut self,
        host: &mut dyn ClientHost,
        _mouse: [f32; 2],
        button: i32,
        _modifiers: u32,
    ) -> bool {
        if button != 0 || !self.dragging {
            return false;
        }
        self.dragging = false;
        let mut s = lock(&self.state);
        flush_dirty(host, &mut s);
        true
    }

    fn key_pressed(
        &mut self,
        host: &mut dyn ClientHost,
        key: &str,
        _repeat: bool,
        _modifiers: u32,
    ) -> bool {
        if !self.active() {
            return false;
        }
        if matches!(
            key,
            "key.keyboard.enter" | "key.keyboard.keypad.enter" | "key.keyboard.space"
        ) {
            self.key_edit = !self.key_edit;
            return true;
        }
        if !self.key_edit {
            return false;
        }
        let m = MUTATORS[self.mutator_idx];
        let clamp = get_clamp_rotations();
        let mut s = lock(&self.state);
        let handled = match key {
            "key.keyboard.left" => {
                let v = (m.normalized_axis(&s.stand.pose, 1, clamp) - SQUARE_SLIDER_KEY_STEP)
                    .clamp(0.0, 1.0);
                m.set_normalized_axis(&mut s.stand.pose, 1, v, clamp);
                true
            }
            "key.keyboard.right" => {
                let v = (m.normalized_axis(&s.stand.pose, 1, clamp) + SQUARE_SLIDER_KEY_STEP)
                    .clamp(0.0, 1.0);
                m.set_normalized_axis(&mut s.stand.pose, 1, v, clamp);
                true
            }
            "key.keyboard.up" => {
                let v = (m.normalized_axis(&s.stand.pose, 0, clamp) - SQUARE_SLIDER_KEY_STEP)
                    .clamp(0.0, 1.0);
                m.set_normalized_axis(&mut s.stand.pose, 0, v, clamp);
                true
            }
            "key.keyboard.down" => {
                let v = (m.normalized_axis(&s.stand.pose, 0, clamp) + SQUARE_SLIDER_KEY_STEP)
                    .clamp(0.0, 1.0);
                m.set_normalized_axis(&mut s.stand.pose, 0, v, clamp);
                true
            }
            _ => false,
        };
        if handled {
            let pose = s.stand.pose;
            apply_pose_now(host, &mut s, pose, false);
        }
        handled
    }

    fn tooltip(&self) -> Option<WidgetTooltip> {
        let m = MUTATORS[self.mutator_idx];
        let s = lock(&self.state);
        let line = |axis: usize| {
            Text::translate(
                PartMutator::axis_translation_key(axis),
                vec![Text::literal(format_two_decimals(snap_value(
                    m.display_axis(&s.stand.pose, axis),
                    DEGREES_SNAP_INTERVAL,
                )))],
            )
        };
        let text = tr_text(m.translation_key)
            .append(Text::literal("\n"))
            .append(line(0))
            .append(Text::literal("\n"))
            .append(line(1));
        Some(WidgetTooltip::new(text))
    }

    fn set_focused(&mut self, focused: bool) {
        if !focused {
            self.key_edit = false;
        }
    }
}

/// Vertical 1D Z-axis slider beside each square slider on the Rotations tab.
pub struct ZSliderWidget {
    pub state: SharedState,
    pub mutator_idx: usize,
    dragging: bool,
    key_edit: bool,
}

impl ZSliderWidget {
    pub fn new(state: SharedState, mutator_idx: usize) -> Self {
        Self {
            state,
            mutator_idx,
            dragging: false,
            key_edit: false,
        }
    }

    fn update_from_mouse(&mut self, mouse: [f32; 2]) {
        let r = self.bounds();
        let nv = ((f64::from(mouse[1]) - f64::from(r[1] + 8.0)) / f64::from(r[3] - 15.0))
            .clamp(0.0, 1.0);
        let m = MUTATORS[self.mutator_idx];
        let clamp = get_clamp_rotations();
        let mut s = lock(&self.state);
        m.set_normalized_axis(&mut s.stand.pose, 2, nv, clamp);
        s.dirty_pose = true;
    }
}

impl ScreenWidget for ZSliderWidget {
    fn bounds(&self) -> [f32; 4] {
        let o = lock(&self.state).origin;
        let col = (self.mutator_idx % 2) as f32;
        let row = (self.mutator_idx / 2) as f32;
        [
            o[0] + 6.0 + col * 183.0,
            o[1] + 7.0 + row * 60.0,
            15.0,
            54.0,
        ]
    }

    fn visible(&self) -> bool {
        lock(&self.state).tab == Tab::Rotations
    }

    fn active(&self) -> bool {
        let m = MUTATORS[self.mutator_idx];
        let s = lock(&self.state);
        !m.is_arm || s.stand.show_arms || s.mode != SyncMode::Network
    }

    fn render(
        &mut self,
        _host: &dyn ClientHost,
        draw: &mut dyn DrawContext,
        _mouse: [f32; 2],
        hovered: bool,
        _focused: bool,
        _partial_tick: f32,
    ) {
        let r = self.bounds();
        let active = self.active();
        let m = MUTATORS[self.mutator_idx];
        let nv = m.normalized_axis(&lock(&self.state).stand.pose, 2, get_clamp_rotations());
        let handle = 13.0_f32;
        let sy = (nv as f32) * (r[3] - handle - 2.0);
        draw_slider_track(draw, r);
        draw_button_bg(
            draw,
            [r[0] + 1.0, r[1] + 1.0 + sy, handle, handle],
            active,
            active && (hovered || self.key_edit),
        );
    }

    fn mouse_clicked(
        &mut self,
        _host: &mut dyn ClientHost,
        mouse: [f32; 2],
        button: i32,
        _modifiers: u32,
        _double_click: bool,
    ) -> bool {
        if button != 0 || !self.active() {
            return false;
        }
        self.dragging = true;
        self.update_from_mouse(mouse);
        true
    }

    fn mouse_dragged(
        &mut self,
        _host: &mut dyn ClientHost,
        mouse: [f32; 2],
        button: i32,
        _delta: [f32; 2],
        _modifiers: u32,
    ) -> bool {
        if button != 0 || !self.dragging || !self.active() {
            return false;
        }
        self.update_from_mouse(mouse);
        true
    }

    fn mouse_released(
        &mut self,
        host: &mut dyn ClientHost,
        _mouse: [f32; 2],
        button: i32,
        _modifiers: u32,
    ) -> bool {
        if button != 0 || !self.dragging {
            return false;
        }
        self.dragging = false;
        let mut s = lock(&self.state);
        flush_dirty(host, &mut s);
        true
    }

    fn key_pressed(
        &mut self,
        host: &mut dyn ClientHost,
        key: &str,
        _repeat: bool,
        _modifiers: u32,
    ) -> bool {
        if !self.active() {
            return false;
        }
        if matches!(
            key,
            "key.keyboard.enter" | "key.keyboard.keypad.enter" | "key.keyboard.space"
        ) {
            self.key_edit = !self.key_edit;
            return true;
        }
        if !self.key_edit {
            return false;
        }
        let m = MUTATORS[self.mutator_idx];
        let clamp = get_clamp_rotations();
        let mut s = lock(&self.state);
        let delta = match key {
            "key.keyboard.up" => -SQUARE_SLIDER_KEY_STEP,
            "key.keyboard.down" => SQUARE_SLIDER_KEY_STEP,
            _ => return false,
        };
        let v = (m.normalized_axis(&s.stand.pose, 2, clamp) + delta).clamp(0.0, 1.0);
        m.set_normalized_axis(&mut s.stand.pose, 2, v, clamp);
        let pose = s.stand.pose;
        apply_pose_now(host, &mut s, pose, false);
        true
    }

    fn tooltip(&self) -> Option<WidgetTooltip> {
        let m = MUTATORS[self.mutator_idx];
        let s = lock(&self.state);
        let line = |axis: usize| {
            Text::translate(
                PartMutator::axis_translation_key(axis),
                vec![Text::literal(format_two_decimals(snap_value(
                    m.display_axis(&s.stand.pose, axis),
                    DEGREES_SNAP_INTERVAL,
                )))],
            )
        };
        let text = tr_text(m.translation_key)
            .append(Text::literal("\n"))
            .append(line(2));
        Some(WidgetTooltip::new(text))
    }

    fn set_focused(&mut self, focused: bool) {
        if !focused {
            self.key_edit = false;
        }
    }
}

/// One of the 4 pose preset cards (`60x82`) on the Poses tab; the card art and the entity
/// preview are drawn with the screen background.
pub struct PoseCardButton {
    pub state: SharedState,
    pub card_idx: usize,
    /// First preset of the page this card was mounted for.
    pub first: usize,
}

impl ScreenWidget for PoseCardButton {
    fn bounds(&self) -> [f32; 4] {
        let o = lock(&self.state).origin;
        let col = (self.card_idx % 2) as f32;
        let row = (self.card_idx / 2) as f32;
        [
            o[0] + 83.0 + col * 62.0,
            o[1] + 9.0 + row * 88.0,
            60.0,
            82.0,
        ]
    }

    fn render(
        &mut self,
        _host: &dyn ClientHost,
        draw: &mut dyn DrawContext,
        _mouse: [f32; 2],
        hovered: bool,
        focused: bool,
        _partial_tick: f32,
    ) {
        let r = self.bounds();
        if hovered || focused {
            draw.fill([r[0], r[1], r[2], 1.0], 0xFFFFFFFF);
            draw.fill([r[0], r[1] + r[3] - 1.0, r[2], 1.0], 0xFFFFFFFF);
            draw.fill([r[0], r[1], 1.0, r[3]], 0xFFFFFFFF);
            draw.fill([r[0] + r[2] - 1.0, r[1], 1.0, r[3]], 0xFFFFFFFF);
        }
    }

    fn mouse_clicked(
        &mut self,
        host: &mut dyn ClientHost,
        _mouse: [f32; 2],
        button: i32,
        _modifiers: u32,
        _double_click: bool,
    ) -> bool {
        if button != 0 {
            return false;
        }
        let Some(preset) = POSES.get(self.first + self.card_idx) else {
            return false;
        };
        apply_pose_now(host, &mut lock(&self.state), preset.pose, false);
        true
    }

    fn key_pressed(
        &mut self,
        host: &mut dyn ClientHost,
        key: &str,
        _repeat: bool,
        _modifiers: u32,
    ) -> bool {
        if !matches!(
            key,
            "key.keyboard.enter" | "key.keyboard.keypad.enter" | "key.keyboard.space"
        ) {
            return false;
        }
        let Some(preset) = POSES.get(self.first + self.card_idx) else {
            return false;
        };
        apply_pose_now(host, &mut lock(&self.state), preset.pose, false);
        true
    }

    fn tooltip(&self) -> Option<WidgetTooltip> {
        let preset = POSES.get(self.first + self.card_idx)?;
        let mut blue = mod_api::text::TextStyle::default();
        blue.color = Some("blue".to_owned());
        let text = tr_text(preset.translation_key)
            .append(Text::literal("\n"))
            .append(
                Text::translate(
                    "screen.statuemenus.poses.by",
                    vec![Text::literal(preset.source_name)],
                )
                .with_style(blue),
            );
        Some(WidgetTooltip::new(text))
    }

    fn narration(&self, _mouse: [f32; 2]) -> Option<WidgetNarration> {
        let preset = POSES.get(self.first + self.card_idx)?;
        Some(WidgetNarration::Button {
            message: tr_text(preset.translation_key),
            active: true,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{ClientState, slot_position};
    use crate::model::StandSnapshot;

    fn state(tab: Tab) -> ClientState {
        let stand = StandSnapshot {
            entity_id: 1,
            creative: false,
            custom_name: String::new(),
            custom_name_visible: false,
            show_arms: false,
            small: false,
            invisible: false,
            no_base_plate: false,
            no_gravity: false,
            invulnerable: false,
            disabled_slots: 0,
            scale: DEFAULT_SCALE,
            yaw: 0.0,
            pitch: 0.0,
            pos: [1.0, 2.0, 3.0],
            pose: DEFAULT_POSE,
            equipment: None,
        };
        ClientState::new(SyncMode::Network, stand, tab, false, 1)
    }

    #[test]
    fn confirmation_swaps_a_button_to_its_tick_until_it_expires() {
        let mut s = state(Tab::Rotations);
        let idle = dyn_view(DynKind::Rot(RotAction::Randomize), &s);
        assert_eq!(idle.message, Text::literal("R"));
        assert_eq!(idle.color, None);
        set_confirm(&mut s, CONFIRM_RANDOMIZE, CONFIRM_IMG_TICKS);
        let done = dyn_view(DynKind::Rot(RotAction::Randomize), &s);
        assert_eq!(done.message, Text::literal("✓"));
        assert_eq!(done.color, Some(GREEN));
    }

    #[test]
    fn scale_button_is_reset_only_while_alt_is_held() {
        let mut s = state(Tab::Position);
        assert_eq!(
            dyn_view(DynKind::ScaleOrFocus, &s).message,
            Text::literal("O")
        );
        s.alt_held = true;
        assert_eq!(
            dyn_view(DynKind::ScaleOrFocus, &s).message,
            Text::literal("↺")
        );
    }

    #[test]
    fn layout_key_changes_with_tab_focus_and_readout_but_not_with_confirmations() {
        let mut s = state(Tab::Position);
        let base = layout_key(&s);
        set_confirm(&mut s, CONFIRM_SCALE_RESET, 5);
        assert_eq!(layout_key(&s), base);
        s.focus_row = Some(2);
        assert_ne!(layout_key(&s), base);
        s.focus_row = None;
        s.stand.pos[0] += 0.0625;
        assert_ne!(layout_key(&s), base);
        s.stand.pos[0] -= 0.0625;
        s.tab = Tab::Style;
        assert_ne!(layout_key(&s), base);
        s.rebuild_nonce += 1;
        let style = layout_key(&s);
        s.rebuild_nonce += 1;
        assert_ne!(layout_key(&s), style);
    }

    #[test]
    fn tab_rects_and_hover_agree() {
        let o = [100.0, 50.0];
        let tabs = Tab::tabs_for(SyncMode::Network);
        for (i, &tab) in tabs.iter().enumerate() {
            let [x, y, w, h] = tab_rect(o, tabs.len(), i);
            assert_eq!(hovered_tab(o, tabs, [x + w * 0.5, y + h * 0.5]), Some(tab));
        }
        assert_eq!(hovered_tab(o, tabs, [o[0] + 10.0, o[1] + 10.0]), None);
    }

    #[test]
    fn focus_row_visibility_matches_statuemenus_rules() {
        // No focus: all 6 rows visible.
        for row in 0..6 {
            assert!(position_row_visible(None, row));
        }
        // Focusing Scale (0) or Rotation (1) shows only that slider row.
        for active in [0, 1] {
            for row in 0..6 {
                assert_eq!(position_row_visible(Some(active), row), row == active);
            }
        }
        // Focusing Move By (2) keeps X/Y/Z (3..6) visible too.
        assert!(!position_row_visible(Some(2), 0));
        assert!(!position_row_visible(Some(2), 1));
        for row in 2..6 {
            assert!(position_row_visible(Some(2), row));
        }
        // Focusing X/Y/Z (3, 4, or 5) keeps Move By (2) and that axis row visible.
        for active in 3..6 {
            assert!(!position_row_visible(Some(active), 0));
            assert!(!position_row_visible(Some(active), 1));
            assert!(position_row_visible(Some(active), 2));
            for row in 3..6 {
                assert_eq!(position_row_visible(Some(active), row), row == active);
            }
        }
    }

    #[test]
    fn all_42_slots_sit_within_panel_bounds() {
        for slot in 0..42 {
            let [x, y] = slot_position(slot);
            assert!(x >= 1.0 && x + 16.0 < PANEL_W, "slot {slot} x={x}");
            assert!(y >= 1.0 && y + 16.0 < PANEL_H, "slot {slot} y={y}");
        }
        assert_eq!(slot_position(0), [58.0, 20.0]);
        assert_eq!(slot_position(4), [136.0, 56.0]);
        assert_eq!(slot_position(5), [136.0, 74.0]);
        assert_eq!(slot_position(6), [25.0, 96.0]);
        assert_eq!(slot_position(33), [25.0, 154.0]);
    }
}
