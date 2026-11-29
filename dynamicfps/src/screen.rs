//! Dynamic FPS's own config screen, opened by the Mods screen's Config button.
//!
//! Built from Sunrise's standard screen widgets: a `ScrollPanel` per page lists the row
//! labels, and each row's control sits to its right: a `Checkbox` for a toggle, a `CycleButton`
//! for a choice, a `Slider` for a range. `<` / `>` buttons turn the page by showing one page's
//! widgets and hiding the others. Every edit goes through `ClientHost::set_setting`, which
//! reaches `setting_changed`, updates the live config and saves `config/dynamicfps.toml`.

use crate::config::{MOD_ID, RowDef, RowKind, TABS, setting_key};
use mod_api::client::widgets::{
    Button, Checkbox, CycleButton, LINE_HEIGHT, ScreenWidget, ScreenWidgetId, ScrollPanel, Slider,
    StringWidget, WidgetTooltip,
};
use mod_api::{ClientHost, ScreenInitPostEvent, SettingKey, SettingValue, Text};
use std::sync::atomic::{AtomicUsize, Ordering};

const ROW_H: f32 = 22.0;
/// Rows the tallest page has, so every page shares one panel size.
const PAGE_ROWS: usize = 6;
const CONTROL_W: f32 = 130.0;
const CONTROL_H: f32 = 20.0;
const CHECKBOX_W: f32 = 20.0;
const PAGE_BUTTON_W: f32 = 20.0;
const PADDING: f32 = 4.0;
/// Width of a `ScrollPanel`'s scrollbar column.
const SCROLLBAR_W: f32 = 6.0;
const COLOR_TEXT: u32 = 0xFFFF_FFFF;

/// The page open now; kept across the screen's rebuilds on resize.
static SELECTED_PAGE: AtomicUsize = AtomicUsize::new(0);

/// The page after (`forward`) or before `current`, wrapping over `pages`.
fn wrapped_page(current: usize, forward: bool, pages: usize) -> usize {
    if forward {
        (current + 1) % pages
    } else {
        (current + pages - 1) % pages
    }
}

fn selected_page() -> usize {
    SELECTED_PAGE.load(Ordering::Relaxed) % TABS.len()
}

fn translated(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
}

/// `text` cut with `...` so it is no wider than `max` GUI pixels.
fn fit_text(host: &dyn ClientHost, text: &str, max: f32) -> String {
    let width = |text: &str| host.text_width(&Text::literal(text)) as f32;
    if width(text) <= max {
        return text.to_owned();
    }
    let mut cut = text.to_owned();
    while cut.pop().is_some() {
        let shown = format!("{}...", cut.trim_end());
        if width(&shown) <= max {
            return shown;
        }
    }
    String::new()
}

/// A range value snapped to its step and bounds.
fn snapped(value: f64, min: f64, max: f64, step: f64) -> f64 {
    let steps = ((value - min) / step).round();
    let snapped = (min + steps * step).clamp(min, max);
    (snapped * 1000.0).round() / 1000.0
}

fn range_text(value: f64, step: f64) -> String {
    if step < 1.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    }
}

/// The control for one row, at `rect`, showing the setting's current value.
fn control(
    host: &dyn ClientHost,
    def: &'static RowDef,
    key: SettingKey,
    rect: [f32; 4],
    visible: bool,
) -> Box<dyn ScreenWidget> {
    let tooltip = WidgetTooltip::new(Text::translate(format!("{}_tooltip", def.label), vec![]));
    match def.kind {
        RowKind::Toggle { default } => {
            let on = host.setting_bool(key).unwrap_or(default);
            let rect = [rect[0], rect[1], CHECKBOX_W, rect[3]];
            Box::new(
                Checkbox::new(rect, Text::literal(""), on)
                    .visible(visible)
                    .tooltip(tooltip)
                    .on_change(move |on, host| {
                        let _ = host.set_setting(key, SettingValue::Toggle(on));
                    }),
            )
        }
        RowKind::Choice { options, default } => {
            let values = options
                .iter()
                .map(|option| Text::translate(*option, vec![]))
                .collect();
            let current = host
                .setting_choice(key)
                .map(|index| index as usize)
                .unwrap_or(default);
            let mut cycle = CycleButton::new(rect, values);
            cycle.set_index(current);
            Box::new(
                cycle
                    .visible(visible)
                    .tooltip(tooltip)
                    .on_change(move |index, host| {
                        let _ = host.set_setting(key, SettingValue::Choice(index));
                    }),
            )
        }
        RowKind::Range {
            min,
            max,
            step,
            default,
        } => {
            let value = host.setting_f64(key).unwrap_or(default);
            Box::new(
                Slider::new(rect, min, max, step, value, Text::literal(""))
                    .label_format(move |value| Text::literal(range_text(value, step)))
                    .visible(visible)
                    .tooltip(tooltip)
                    .on_change(move |value, host| {
                        let value = snapped(value, min, max, step);
                        let _ = host.set_setting(key, SettingValue::Range(value));
                    }),
            )
        }
    }
}

/// Mount the paged settings and the Done button on Dynamic FPS's own screen.
pub fn mount(host: &dyn ClientHost, event: &mut ScreenInitPostEvent<'_>) {
    let [_, _, screen_w, screen_h] = event.screen.rect;
    let width = (screen_w - 40.0).clamp(240.0, 380.0);
    let rows_h = PAGE_ROWS as f32 * ROW_H;
    let height = CONTROL_H + PADDING + rows_h;
    let x = ((screen_w - width) * 0.5).floor();
    let y = ((screen_h - height - 30.0) * 0.5).max(28.0).floor();
    let rows_y = y + CONTROL_H + PADDING;
    let label_w = width - CONTROL_W - PADDING;
    let text_y = ((CONTROL_H - LINE_HEIGHT) * 0.5).floor();
    let selected = selected_page();

    event.widgets.add_widget(Box::new(
        StringWidget::new(
            [x, y - 18.0, width, LINE_HEIGHT],
            Text::literal(translated(host, "gui.dynamicfps.config.title")),
        )
        .centered(true)
        .color(COLOR_TEXT),
    ));

    let mut page_widgets: Vec<Vec<ScreenWidgetId>> = Vec::with_capacity(TABS.len());
    for (page, tab) in TABS.iter().enumerate() {
        let visible = page == selected;
        let rows: Vec<(&'static RowDef, SettingKey)> = tab
            .rows
            .iter()
            .filter_map(|def| setting_key(def.key).map(|key| (def, key)))
            .collect();
        let mut ids = Vec::with_capacity(rows.len() + 2);

        let title = format!(
            "{} ({}/{})",
            translated(host, tab.title),
            page + 1,
            TABS.len()
        );
        ids.push(
            event.widgets.add_widget(Box::new(
                StringWidget::new(
                    [
                        x + PAGE_BUTTON_W + PADDING,
                        y + text_y,
                        width - 2.0 * (PAGE_BUTTON_W + PADDING),
                        LINE_HEIGHT,
                    ],
                    Text::literal(title),
                )
                .centered(true)
                .color(COLOR_TEXT)
                .visible(visible),
            )),
        );

        let label_max = label_w - SCROLLBAR_W - 2.0 * PADDING;
        let labels: Vec<String> = rows
            .iter()
            .map(|(def, _)| fit_text(host, &translated(host, def.label), label_max))
            .collect();
        ids.push(
            event.widgets.add_widget(Box::new(
                ScrollPanel::new([x, rows_y, label_w, rows_h], rows_h)
                    .content(move |draw, area| {
                        for (index, label) in labels.iter().enumerate() {
                            let row_y = area[1] + index as f32 * ROW_H + text_y + 1.0;
                            draw.text(label, [area[0] + PADDING, row_y], COLOR_TEXT, true);
                        }
                    })
                    .visible(visible),
            )),
        );

        for (index, (def, key)) in rows.into_iter().enumerate() {
            let rect = [
                x + width - CONTROL_W,
                rows_y + index as f32 * ROW_H + 1.0,
                CONTROL_W,
                CONTROL_H,
            ];
            ids.push(
                event
                    .widgets
                    .add_widget(control(host, def, key, rect, visible)),
            );
        }
        page_widgets.push(ids);
    }

    for forward in [false, true] {
        let ids = page_widgets.clone();
        let button_x = if forward {
            x + width - PAGE_BUTTON_W
        } else {
            x
        };
        event.widgets.add_button(Button::new(
            [button_x, y, PAGE_BUTTON_W, CONTROL_H],
            Text::literal(if forward { ">" } else { "<" }),
            move |_state, host| {
                let page = wrapped_page(selected_page(), forward, TABS.len());
                SELECTED_PAGE.store(page, Ordering::Relaxed);
                if let Some(widgets) = host.screen_widgets() {
                    for (index, page_ids) in ids.iter().enumerate() {
                        for id in page_ids {
                            widgets.set_visible(*id, index == page);
                        }
                    }
                }
            },
        ));
    }

    event.widgets.add_button(Button::new(
        [
            (screen_w * 0.5 - 60.0).floor(),
            y + height + 8.0,
            Button::SMALL_WIDTH,
            Button::DEFAULT_HEIGHT,
        ],
        Text::translate("gui.done", vec![]),
        |_state, host| {
            host.mod_screen_close(MOD_ID);
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapped_values_stay_on_the_step_grid_and_in_bounds() {
        assert_eq!(snapped(0.34, 0.1, 10.0, 0.1), 0.3);
        assert_eq!(snapped(99.0, 0.0, 10.0, 1.0), 10.0);
        assert_eq!(snapped(-5.0, 0.0, 100.0, 5.0), 0.0);
        assert_eq!(snapped(27.0, 0.0, 100.0, 5.0), 25.0);
    }

    #[test]
    fn range_text_shows_a_decimal_only_for_fractional_steps() {
        assert_eq!(range_text(0.5, 0.1), "0.5");
        assert_eq!(range_text(60.0, 1.0), "60");
    }

    #[test]
    fn pages_wrap_in_both_directions() {
        assert_eq!(wrapped_page(0, true, 7), 1);
        assert_eq!(wrapped_page(6, true, 7), 0);
        assert_eq!(wrapped_page(0, false, 7), 6);
        assert_eq!(wrapped_page(3, false, 7), 2);
    }

    #[test]
    fn the_panel_fits_the_tallest_page() {
        assert!(TABS.iter().all(|tab| tab.rows.len() <= PAGE_ROWS));
    }
}
