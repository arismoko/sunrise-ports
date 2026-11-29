//! The sectioned settings screen the Mods screen's Config button opens (the original's Style,
//! Position and Warning tabs), built from standard screen widgets: a `Button` per tab and for
//! Done, a `Checkbox` per toggle, a `CycleButton` per choice, a `Slider` per range and a
//! `StringWidget` label beside the choices and sliders. Every change is written through the
//! same settings Options > Mods uses.
//!
//! Each tab is a page that fits the window with no scrolling, so a tab press clears the mounted
//! widgets and mounts the next page. The tallest tab (Style, nine rows) sets the panel height.
//! A scrolling list of interactive rows waits for `ScrollPanel`/`SelectionList` row widgets
//! (sunrise#7273).

use crate::config::{self, Kind, MOD_ID, Row, Tab};
use mod_api::client::widgets::{
    Button, Checkbox, CycleButton, ScreenWidgets, Slider, SolidColorWidget, StringWidget,
    WidgetTooltip,
};
use mod_api::{ClientHost, SettingValue, Text};
use std::sync::{Mutex, MutexGuard, PoisonError};

const PANEL_W: f32 = 320.0;
const TAB_H: f32 = 20.0;
const TAB_GAP: f32 = 6.0;
const ROW_STRIDE: f32 = 20.0;
const ROW_H: f32 = 18.0;
const CONTROL_W: f32 = 140.0;
const LABEL_GAP: f32 = 4.0;
const MARGIN: f32 = 10.0;
const FOOTER_H: f32 = 28.0;
const DONE_W: f32 = 100.0;
const DONE_H: f32 = 20.0;

const PANEL_FILL: u32 = 0xE010_1010;
const PANEL_EDGE: u32 = 0xFF00_0000;

/// Where the panel's parts sit for a window `size`, in GUI pixels. `rows` is the most rows any
/// tab has, so the panel does not change height between tabs.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    origin: [f32; 2],
    height: f32,
}

impl Layout {
    fn new(size: [f32; 2], rows: usize) -> Self {
        let height = TAB_H + TAB_GAP + rows as f32 * ROW_STRIDE + FOOTER_H;
        Self {
            origin: [
                ((size[0] - PANEL_W) / 2.0).floor().max(0.0),
                ((size[1] - height) / 2.0).floor().max(0.0),
            ],
            height,
        }
    }

    /// The layout for a window `size`, sized for the tallest tab.
    fn of_window(size: [f32; 2]) -> Self {
        let rows = config::rows();
        let tallest = Tab::ALL
            .iter()
            .map(|tab| rows.iter().filter(|row| row.tab == *tab).count())
            .max()
            .unwrap_or(0);
        Self::new(size, tallest)
    }

    fn panel(&self) -> [f32; 4] {
        [self.origin[0], self.origin[1], PANEL_W, self.height]
    }

    fn tab(&self, index: usize, count: usize) -> [f32; 4] {
        let width = PANEL_W / count.max(1) as f32;
        [
            self.origin[0] + index as f32 * width,
            self.origin[1],
            width,
            TAB_H,
        ]
    }

    fn row(&self, index: usize) -> [f32; 4] {
        [
            self.origin[0] + MARGIN,
            self.origin[1] + TAB_H + TAB_GAP + index as f32 * ROW_STRIDE,
            PANEL_W - 2.0 * MARGIN,
            ROW_H,
        ]
    }

    fn control(&self, index: usize) -> [f32; 4] {
        let row = self.row(index);
        [row[0] + row[2] - CONTROL_W, row[1], CONTROL_W, ROW_H]
    }

    /// The label to the left of a row's control.
    fn label(&self, index: usize) -> [f32; 4] {
        let row = self.row(index);
        [row[0], row[1], row[2] - CONTROL_W - LABEL_GAP, ROW_H]
    }

    fn done(&self) -> [f32; 4] {
        [
            self.origin[0] + (PANEL_W - DONE_W) / 2.0,
            self.origin[1] + self.height - DONE_H - 4.0,
            DONE_W,
            DONE_H,
        ]
    }
}

/// What the open screen remembers between rebuilds: the tab shown and the window size it was
/// last mounted for.
struct ScreenState {
    tab: Tab,
    size: [f32; 2],
}

static STATE: Mutex<ScreenState> = Mutex::new(ScreenState {
    tab: Tab::Style,
    size: [0.0, 0.0],
});

fn state() -> MutexGuard<'static, ScreenState> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The setting's live value, the registered default while the host does not answer.
fn current(host: &dyn ClientHost, row: &Row) -> SettingValue {
    let stored = config::key(row.name).and_then(|key| host.setting(key).ok());
    match (row.kind, stored) {
        (Kind::Toggle { .. }, Some(SettingValue::Toggle(on))) => SettingValue::Toggle(on),
        (Kind::Choice { .. }, Some(SettingValue::Choice(index))) => SettingValue::Choice(index),
        (Kind::Range { .. }, Some(SettingValue::Range(value))) => SettingValue::Range(value),
        (Kind::Toggle { default }, _) => SettingValue::Toggle(default),
        (Kind::Choice { default, .. }, _) => SettingValue::Choice(default as usize),
        (Kind::Range { default, .. }, _) => SettingValue::Range(default),
    }
}

/// The rows of `tab` with their live values.
fn snapshot(host: &dyn ClientHost, tab: Tab) -> Vec<(Row, SettingValue)> {
    config::rows()
        .into_iter()
        .filter(|row| row.tab == tab)
        .map(|row| {
            let value = current(host, &row);
            (row, value)
        })
        .collect()
}

/// A slider's value as the label shows it: whole for a whole step, two decimals otherwise.
fn number_text(value: f64, step: f64) -> String {
    if step >= 1.0 {
        format!("{value:.0}")
    } else {
        format!("{value:.2}")
    }
}

/// A slider value with the float noise of snapping removed.
fn clean(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}

/// Mount the settings screen for a window `size` when it opens or rebuilds.
pub fn mount(host: &dyn ClientHost, widgets: &mut dyn ScreenWidgets, size: [f32; 2]) {
    let tab = {
        let mut state = state();
        state.size = size;
        state.tab
    };
    build(widgets, size, tab, &snapshot(host, tab));
}

/// Show `tab`: clear the page and mount the next one.
fn show_tab(host: &mut dyn ClientHost, tab: Tab) {
    let size = {
        let mut state = state();
        state.tab = tab;
        state.size
    };
    let rows = snapshot(host, tab);
    if let Some(widgets) = host.screen_widgets() {
        widgets.clear();
        build(widgets, size, tab, &rows);
    }
}

fn build(widgets: &mut dyn ScreenWidgets, size: [f32; 2], tab: Tab, rows: &[(Row, SettingValue)]) {
    let layout = Layout::of_window(size);
    let panel = layout.panel();
    widgets.add_widget(Box::new(SolidColorWidget::new(
        [
            panel[0] - 1.0,
            panel[1] - 1.0,
            panel[2] + 2.0,
            panel[3] + 2.0,
        ],
        PANEL_EDGE,
    )));
    widgets.add_widget(Box::new(SolidColorWidget::new(panel, PANEL_FILL)));

    for (i, shown) in Tab::ALL.iter().enumerate() {
        let target = *shown;
        let mut button = Button::new(
            layout.tab(i, Tab::ALL.len()),
            Text::translate(target.label(), vec![]),
            move |_state, host| show_tab(host, target),
        );
        if target == tab {
            button = button.override_render_highlighted_sprite(true);
        }
        widgets.add_button(button);
    }

    for (i, (row, value)) in rows.iter().enumerate() {
        mount_row(widgets, &layout, i, row, value);
    }

    widgets.add_button(Button::new(
        layout.done(),
        Text::translate("gui.done", vec![]),
        |_state, host| host.mod_screen_close(MOD_ID),
    ));
}

fn mount_row(
    widgets: &mut dyn ScreenWidgets,
    layout: &Layout,
    index: usize,
    row: &Row,
    value: &SettingValue,
) {
    let name = row.name;
    let label = Text::translate(row.label, vec![]);
    let tooltip = row
        .tooltip
        .map(|key| WidgetTooltip::new(Text::translate(key, vec![])));
    match (row.kind, value) {
        (Kind::Toggle { .. }, SettingValue::Toggle(on)) => {
            let mut checkbox =
                Checkbox::new(layout.row(index), label, *on).on_change(move |on, host| {
                    config::write(host, name, SettingValue::Toggle(on));
                });
            if let Some(tooltip) = tooltip {
                checkbox = checkbox.tooltip(tooltip);
            }
            widgets.add_widget(Box::new(checkbox));
        }
        (Kind::Choice { options, .. }, SettingValue::Choice(chosen)) => {
            widgets.add_widget(Box::new(StringWidget::new(layout.label(index), label)));
            let values = options
                .iter()
                .map(|key| Text::translate(*key, vec![]))
                .collect();
            let mut cycle = CycleButton::new(layout.control(index), values);
            cycle.set_index(*chosen);
            let mut cycle = cycle.on_change(move |next, host| {
                config::write(host, name, SettingValue::Choice(next));
            });
            if let Some(tooltip) = tooltip {
                cycle = cycle.tooltip(tooltip);
            }
            widgets.add_widget(Box::new(cycle));
        }
        (Kind::Range { min, max, step, .. }, SettingValue::Range(number)) => {
            widgets.add_widget(Box::new(StringWidget::new(
                layout.label(index),
                label.clone(),
            )));
            let mut slider = Slider::new(layout.control(index), min, max, step, *number, label)
                .label_format(move |value| Text::literal(number_text(value, step)))
                .on_change(move |value, host| {
                    config::write(host, name, SettingValue::Range(clean(value)));
                });
            if let Some(tooltip) = tooltip {
                slider = slider.tooltip(tooltip);
            }
            widgets.add_widget(Box::new(slider));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_is_centred_and_never_off_screen() {
        let layout = Layout::new([400.0, 300.0], 9);
        assert_eq!(layout.origin[0], 40.0);
        let tiny = Layout::new([100.0, 100.0], 9);
        assert_eq!(tiny.origin, [0.0, 0.0]);
    }

    #[test]
    fn tabs_split_the_width_and_rows_stack() {
        let layout = Layout::new([400.0, 300.0], 9);
        let (a, b) = (layout.tab(0, 3), layout.tab(1, 3));
        assert_eq!(a[0] + a[2], b[0]);
        assert_eq!(layout.row(1)[1] - layout.row(0)[1], ROW_STRIDE);
        let control = layout.control(0);
        assert_eq!(control[0] + control[2], layout.row(0)[0] + layout.row(0)[2]);
        assert!(layout.row(8)[1] + ROW_H < layout.done()[1]);
    }

    #[test]
    fn labels_end_before_their_controls() {
        let layout = Layout::new([400.0, 300.0], 9);
        let (label, control) = (layout.label(2), layout.control(2));
        assert!(label[0] + label[2] < control[0]);
        assert_eq!(label[1], control[1]);
    }

    #[test]
    fn the_tallest_tab_fits_above_the_done_button() {
        let layout = Layout::of_window([400.0, 300.0]);
        let rows = config::rows();
        for tab in Tab::ALL {
            let count = rows.iter().filter(|row| row.tab == tab).count();
            assert!(count > 0);
            assert!(layout.row(count - 1)[1] + ROW_H < layout.done()[1]);
        }
    }

    #[test]
    fn slider_labels_follow_the_step() {
        assert_eq!(number_text(20.0, 1.0), "20");
        assert_eq!(number_text(0.3, 0.01), "0.30");
    }

    #[test]
    fn snapping_noise_is_removed() {
        assert_eq!(clean(0.1 + 0.2), 0.3);
        assert_eq!(clean(-5.0), -5.0);
    }

    #[test]
    fn the_shared_state_survives_a_poisoned_lock() {
        let _ = std::thread::spawn(|| {
            let _guard = state();
            panic!("poison");
        })
        .join();
        assert_eq!(state().size, [0.0, 0.0]);
    }
}
