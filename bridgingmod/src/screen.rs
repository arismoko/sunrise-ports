//! Bridging Mod's own tabbed config screen, opened by the Mods screen's Config button
//! (`Registrar::register_config_screen`). One tab per original YACL category; every row edits a
//! registered setting through its owner-bound key, so the screen, Options > Mods and
//! `config/bridgingmod.toml` stay in step.
//!
//! The screen is made of standard widgets: a `Button` per tab and for Done, a `Checkbox` per
//! toggle, a `CycleButton` per choice, a `Slider` per range (three for a colour, beside a swatch)
//! and a `StringWidget` for the title and the colour label. Each tab is one page that fits the
//! window with no scrolling, so a tab press clears the mounted widgets and mounts the next page.
//! A scrolling list of interactive rows waits for `ScrollPanel`/`SelectionList` row widgets
//! (sunrise#7273).

use crate::config::{MOD_ID, RegisteredSetting, SettingKeys, TAB_LABELS};
use mod_api::client::widgets::{
    Button, Checkbox, CycleButton, ScreenWidgetId, ScreenWidgets, Slider, StringWidget,
    WidgetTooltip,
};
use mod_api::{ClientHost, SettingKey, SettingKind, SettingValue, Text};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const COLUMN_WIDTH: f32 = 300.0;
const ROW_HEIGHT: f32 = 20.0;
const COLOR_ROW_HEIGHT: f32 = 38.0;
const ROW_GAP: f32 = 4.0;
const TITLE_Y: f32 = 10.0;
const TAB_BAR_Y: f32 = 24.0;
const CONTENT_TOP: f32 = 54.0;
const SWATCH_WIDTH: f32 = 20.0;
const DONE_WIDTH: f32 = 200.0;
const DONE_BOTTOM_MARGIN: f32 = 28.0;
/// The glyphs of the colour swatch, tinted with the setting's colour.
const SWATCH_GLYPHS: &str = "\u{2588}\u{2588}";

/// One mounted config screen: the window it was built for, the tab showing and the settings.
struct Page {
    size: [f32; 2],
    tab: Arc<AtomicUsize>,
    settings: SettingKeys,
}

impl Page {
    /// The left edge of the content column.
    fn column_x(&self) -> f32 {
        (self.size[0] / 2.0 - COLUMN_WIDTH / 2.0).floor()
    }
}

fn row_height(kind: &SettingKind) -> f32 {
    match kind {
        SettingKind::Color { .. } => COLOR_ROW_HEIGHT,
        _ => ROW_HEIGHT,
    }
}

/// The top of each row of a page with the given row `heights`, stacked from the content top.
fn stack_rows(heights: &[f32]) -> Vec<f32> {
    let mut y = CONTENT_TOP;
    heights
        .iter()
        .map(|height| {
            let top = y;
            y += height + ROW_GAP;
            top
        })
        .collect()
}

/// A tab segment of the strip `[x, TAB_BAR_Y, COLUMN_WIDTH, ROW_HEIGHT]`.
fn tab_rect(x: f32, index: usize) -> [f32; 4] {
    let width = COLUMN_WIDTH / TAB_LABELS.len() as f32;
    [x + width * index as f32, TAB_BAR_Y, width, ROW_HEIGHT]
}

/// The `[x, y, w, h]` of colour channel `index` (0 red, 1 green, 2 blue) in a colour row.
fn channel_rect(row: [f32; 4], index: usize) -> [f32; 4] {
    let [x, y, w, h] = row;
    let track = w - SWATCH_WIDTH - ROW_GAP;
    let width = (track - 2.0 * ROW_GAP) / 3.0;
    [
        x + (width + ROW_GAP) * index as f32,
        y + h - ROW_HEIGHT,
        width,
        ROW_HEIGHT,
    ]
}

fn channel_shift(index: usize) -> u32 {
    16 - 8 * index as u32
}

/// `rgb` with channel `index` set to `level` (0 to 255), without alpha.
fn with_channel(rgb: u32, index: usize, level: f64) -> u32 {
    let shift = channel_shift(index);
    let level = level.round().clamp(0.0, 255.0) as u32;
    ((rgb & !(0xFF << shift)) | (level << shift)) & 0x00FF_FFFF
}

fn format_range(value: f64, step: f64) -> String {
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

fn label_of(setting: &RegisteredSetting) -> Text {
    Text::translate(setting.spec.label.clone(), Vec::new())
}

/// "Label: value", as vanilla's options screen shows a control.
fn labelled(setting: &RegisteredSetting, value: Text) -> Text {
    label_of(setting).append(Text::literal(": ")).append(value)
}

fn tooltip_of(setting: &RegisteredSetting) -> Option<WidgetTooltip> {
    setting
        .spec
        .tooltip
        .as_ref()
        .map(|key| WidgetTooltip::new(Text::translate(key.clone(), Vec::new())))
}

/// The settings of `tab` with their live values.
fn snapshot(
    host: &dyn ClientHost,
    page: &Page,
    tab: usize,
) -> Vec<(RegisteredSetting, SettingValue)> {
    page.settings
        .iter()
        .filter(|setting| setting.tab == tab)
        .filter_map(|setting| {
            let value = host.setting(setting.key).ok()?;
            Some((setting.clone(), value))
        })
        .collect()
}

/// Mount the title, tab strip, the open tab's rows and the Done button on the open config screen.
pub fn mount(
    host: &dyn ClientHost,
    widgets: &mut dyn ScreenWidgets,
    screen_rect: [f32; 4],
    tab: &Arc<AtomicUsize>,
    settings: &SettingKeys,
) {
    let page = Arc::new(Page {
        size: [screen_rect[2], screen_rect[3]],
        tab: Arc::clone(tab),
        settings: settings.clone(),
    });
    let shown = page.tab.load(Ordering::Relaxed).min(TAB_LABELS.len() - 1);
    let rows = snapshot(host, &page, shown);
    build(widgets, &page, shown, &rows);
}

/// Show tab `index`: clear the page and mount the next one.
fn show_tab(host: &mut dyn ClientHost, page: &Arc<Page>, index: usize) {
    page.tab.store(index, Ordering::Relaxed);
    let rows = snapshot(host, page, index);
    if let Some(widgets) = host.screen_widgets() {
        widgets.clear();
        build(widgets, page, index, &rows);
    }
}

fn build(
    widgets: &mut dyn ScreenWidgets,
    page: &Arc<Page>,
    tab: usize,
    rows: &[(RegisteredSetting, SettingValue)],
) {
    let [width, height] = page.size;
    let x = page.column_x();

    widgets.add_widget(Box::new(
        StringWidget::new(
            [0.0, TITLE_Y, width, ROW_HEIGHT / 2.0 + 2.0],
            Text::translate("config.bridgingmod.title", Vec::new()),
        )
        .centered(true),
    ));

    for (index, label) in TAB_LABELS.iter().enumerate() {
        let target = Arc::clone(page);
        let mut button = Button::new(
            tab_rect(x, index),
            Text::translate(*label, Vec::new()),
            move |_state, host| show_tab(host, &target, index),
        );
        if index == tab {
            button = button.override_render_highlighted_sprite(true);
        }
        widgets.add_button(button);
    }

    let heights: Vec<f32> = rows
        .iter()
        .map(|(setting, _)| row_height(&setting.spec.kind))
        .collect();
    for (((setting, value), top), height) in rows.iter().zip(stack_rows(&heights)).zip(heights) {
        mount_row(widgets, setting, value, [x, top, COLUMN_WIDTH, height]);
    }

    widgets.add_button(Button::new(
        [
            (width / 2.0 - DONE_WIDTH / 2.0).floor(),
            height - DONE_BOTTOM_MARGIN,
            DONE_WIDTH,
            ROW_HEIGHT,
        ],
        Text::translate("gui.done", Vec::new()),
        |_state, host| {
            host.mod_screen_close(MOD_ID);
        },
    ));
}

fn mount_row(
    widgets: &mut dyn ScreenWidgets,
    setting: &RegisteredSetting,
    value: &SettingValue,
    rect: [f32; 4],
) {
    let key = setting.key;
    let tooltip = tooltip_of(setting);
    match (&setting.spec.kind, value) {
        (SettingKind::Toggle { .. }, SettingValue::Toggle(on)) => {
            let mut checkbox =
                Checkbox::new(rect, label_of(setting), *on).on_change(move |on, host| {
                    let _ = host.set_setting(key, SettingValue::Toggle(on));
                });
            if let Some(tooltip) = tooltip {
                checkbox = checkbox.tooltip(tooltip);
            }
            widgets.add_widget(Box::new(checkbox));
        }
        (SettingKind::Choice { options, .. }, SettingValue::Choice(chosen)) => {
            let values = options
                .iter()
                .map(|option| labelled(setting, Text::translate(option.clone(), Vec::new())))
                .collect();
            let mut cycle = CycleButton::new(rect, values);
            cycle.set_index(*chosen);
            let mut cycle = cycle.on_change(move |next, host| {
                let _ = host.set_setting(key, SettingValue::Choice(next));
            });
            if let Some(tooltip) = tooltip {
                cycle = cycle.tooltip(tooltip);
            }
            widgets.add_widget(Box::new(cycle));
        }
        (SettingKind::Range { min, max, step, .. }, SettingValue::Range(number)) => {
            let step = *step;
            let label = label_of(setting);
            let mut slider = Slider::new(rect, *min, *max, step, *number, label.clone())
                .label_format(move |value| {
                    label
                        .clone()
                        .append(Text::literal(": "))
                        .append(Text::literal(format_range(value, step)))
                })
                .on_change(move |value, host| {
                    let _ = host.set_setting(key, SettingValue::Range(clean(value)));
                });
            if let Some(tooltip) = tooltip {
                slider = slider.tooltip(tooltip);
            }
            widgets.add_widget(Box::new(slider));
        }
        (SettingKind::Color { .. }, SettingValue::Color(rgb)) => {
            mount_color(widgets, setting, *rgb, rect);
        }
        _ => {}
    }
}

/// A colour row: the label, a red, a green and a blue slider and a swatch of the result.
fn mount_color(
    widgets: &mut dyn ScreenWidgets,
    setting: &RegisteredSetting,
    rgb: u32,
    rect: [f32; 4],
) {
    let key = setting.key;
    let [x, y, w, h] = rect;
    widgets.add_widget(Box::new(StringWidget::new(
        [x + 2.0, y, w - 4.0, h - ROW_HEIGHT - 2.0],
        label_of(setting),
    )));
    let swatch = widgets.add_button(
        Button::inactive(
            [
                x + w - SWATCH_WIDTH,
                y + h - ROW_HEIGHT,
                SWATCH_WIDTH,
                ROW_HEIGHT,
            ],
            Text::literal(SWATCH_GLYPHS),
        )
        .label_text_color(0xFF00_0000 | rgb),
    );
    for (channel, name) in ["R", "G", "B"].into_iter().enumerate() {
        let level = f64::from((rgb >> channel_shift(channel)) & 0xFF);
        let mut slider = Slider::new(
            channel_rect(rect, channel),
            0.0,
            255.0,
            1.0,
            level,
            Text::literal(name),
        )
        .on_change(move |level, host| set_channel(host, key, swatch, channel, level));
        if let Some(tooltip) = tooltip_of(setting) {
            slider = slider.tooltip(tooltip);
        }
        widgets.add_widget(Box::new(slider));
    }
}

/// Write channel `channel` of the colour setting `key` and tint its `swatch` to match.
fn set_channel(
    host: &mut dyn ClientHost,
    key: SettingKey,
    swatch: ScreenWidgetId,
    channel: usize,
    level: f64,
) {
    let Ok(rgb) = host.setting_color(key) else {
        return;
    };
    let next = with_channel(rgb, channel, level);
    let _ = host.set_setting(key, SettingValue::Color(next));
    if let Some(widgets) = host.screen_widgets() {
        widgets.set_label_text_color(swatch, Some(0xFF00_0000 | next));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_stack_from_the_content_top_with_a_gap() {
        assert!(stack_rows(&[]).is_empty());
        assert_eq!(
            stack_rows(&[ROW_HEIGHT, COLOR_ROW_HEIGHT, ROW_HEIGHT]),
            [
                CONTENT_TOP,
                CONTENT_TOP + ROW_HEIGHT + ROW_GAP,
                CONTENT_TOP + ROW_HEIGHT + COLOR_ROW_HEIGHT + 2.0 * ROW_GAP
            ]
        );
    }

    #[test]
    fn colour_rows_are_taller_than_the_rest() {
        let colour = SettingKind::Color { default: 0 };
        let toggle = SettingKind::Toggle { default: false };
        assert_eq!(row_height(&colour), COLOR_ROW_HEIGHT);
        assert_eq!(row_height(&toggle), ROW_HEIGHT);
    }

    #[test]
    fn tabs_split_the_column_edge_to_edge() {
        let first = tab_rect(10.0, 0);
        let last = tab_rect(10.0, TAB_LABELS.len() - 1);
        assert_eq!(first[0], 10.0);
        assert!((last[0] + last[2] - (10.0 + COLUMN_WIDTH)).abs() < 1e-3);
        assert_eq!(tab_rect(10.0, 1)[0], first[0] + first[2]);
    }

    #[test]
    fn colour_channels_sit_left_of_the_swatch() {
        let row = [0.0, 100.0, COLUMN_WIDTH, COLOR_ROW_HEIGHT];
        let blue = channel_rect(row, 2);
        assert!(blue[0] + blue[2] <= COLUMN_WIDTH - SWATCH_WIDTH);
        assert_eq!(blue[1] + blue[3], row[1] + row[3]);
        assert!(channel_rect(row, 0)[0] + channel_rect(row, 0)[2] < channel_rect(row, 1)[0]);
    }

    #[test]
    fn colour_channels_pack_red_green_blue() {
        assert_eq!(channel_shift(0), 16);
        assert_eq!(channel_shift(1), 8);
        assert_eq!(channel_shift(2), 0);
        assert_eq!(with_channel(0x00_0000, 0, 255.0), 0xFF_0000);
        assert_eq!(with_channel(0x12_3456, 1, 0.0), 0x12_0056);
        assert_eq!(with_channel(0x12_3456, 2, 999.0), 0x12_34FF);
        assert_eq!(with_channel(0xFF12_3456, 2, -4.0), 0x12_3400);
    }

    #[test]
    fn ranges_show_whole_numbers_only_for_whole_steps() {
        assert_eq!(format_range(4.0, 1.0), "4");
        assert_eq!(format_range(0.4, 0.05), "0.40");
    }

    #[test]
    fn snapping_noise_is_removed() {
        assert_eq!(clean(0.05 * 3.0), 0.15);
        assert_eq!(clean(20.0), 20.0);
    }
}
