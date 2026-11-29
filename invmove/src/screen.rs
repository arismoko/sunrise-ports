//! InvMove's own config screen, opened by the Mods screen's Config button
//! (`SettingsRegistrar::register_config_screen`): tabs for the categories, a paged list of rows
//! per tab, and the lists the config file holds (extra keys, unrecognized screens).

use std::sync::{Arc, Mutex};

use mod_api::client::widgets::{
    Button, CycleButton, ScreenWidget, ScreenWidgets, StringWidget, TextField, WidgetTooltip,
};
use mod_api::{ClientHost, SettingKey, SettingValue, Text};

use crate::config::{Keys, MOD_ID, MOVEMENT_KEYS, write_config_file};
use crate::{Runtime, lock};

/// The tab names' translation keys, in order.
const TABS: [&str; 7] = [
    "config.invmove.tab.general",
    "config.invmove.tab.movement",
    "config.invmove.tab.keys",
    "config.invmove.tab.background",
    "config.invmove.tab.screens_movement",
    "config.invmove.tab.screens_background",
    "config.invmove.tab.unrecognized",
];

const TAB_KEYS: usize = 2;
const TAB_UNRECOGNIZED: usize = 6;

const TOP: f32 = 30.0;
const ROW_H: f32 = 20.0;
const GAP: f32 = 4.0;
/// Space under the rows for the extra-key field and the Done button.
const FOOT: f32 = 58.0;
const PAGER_H: f32 = 20.0;
const PAGER_BUTTON_W: f32 = 60.0;

const MUTED: u32 = 0xFFA0_A0A0;

/// Which tab and page the screen shows; reset each time Config opens it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ui {
    tab: usize,
    page: usize,
}

/// One row of a tab.
enum Row {
    /// A registered setting: a toggle, or a choice that cycles.
    Setting(SettingKey),
    /// A screen the config file lists as unrecognized, with its movement or background choice.
    Listed { movement: bool, name: String },
    /// An extra key from the config file; pressing the row removes it.
    Extra(String),
}

fn rows_of(tab: usize, rt: &Runtime, keys: &Keys) -> Vec<Row> {
    let settings = |list: &[SettingKey]| list.iter().copied().map(Row::Setting).collect();
    match tab {
        0 => settings(&[keys.enable]),
        1 => settings(&[
            keys.movement,
            keys.sneak,
            keys.sneak_disallowed,
            keys.sneak_flying,
            keys.dismount,
            keys.text_field,
            keys.recipe_book,
            keys.unrecognized_movement,
        ]),
        TAB_KEYS => {
            let mut rows: Vec<Row> = keys
                .allowed
                .iter()
                .map(|(_, key)| Row::Setting(*key))
                .collect();
            rows.extend(rt.file.extra_keys.iter().cloned().map(Row::Extra));
            rows
        }
        3 => settings(&[
            keys.background,
            keys.hide_on_pause,
            keys.unrecognized_background,
        ]),
        4 => keys
            .screen_movement
            .iter()
            .map(|(_, key)| Row::Setting(*key))
            .collect(),
        5 => keys
            .screen_background
            .iter()
            .map(|(_, key)| Row::Setting(*key))
            .collect(),
        TAB_UNRECOGNIZED => {
            let listed = |movement: bool, map: &std::collections::BTreeMap<String, bool>| {
                map.keys()
                    .map(|name| Row::Listed {
                        movement,
                        name: name.clone(),
                    })
                    .collect::<Vec<_>>()
            };
            let mut rows = listed(true, &rt.file.unrecognized_movement);
            rows.extend(listed(false, &rt.file.unrecognized_background));
            rows
        }
        _ => Vec::new(),
    }
}

fn page_count(rows: usize, per_page: usize) -> usize {
    rows.div_ceil(per_page).max(1)
}

fn translate(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_owned())
}

fn on_off(host: &dyn ClientHost, on: bool) -> String {
    if on {
        translate(host, "options.on")
    } else {
        translate(host, "options.off")
    }
}

/// Adds a vanilla key mapping the player typed to the extra keys.
fn add_extra_key(shared: &Mutex<Runtime>, host: &mut dyn ClientHost, text: &str) -> bool {
    let name = text.trim();
    if name.is_empty()
        || host.vanilla_key_mapping(name).is_err()
        || MOVEMENT_KEYS.iter().any(|(mapping, _)| *mapping == name)
    {
        return false;
    }
    let write = {
        let mut rt = lock(shared);
        if rt.file.extra_keys.iter().any(|key| key == name) {
            return false;
        }
        rt.file.extra_keys.push(name.to_owned());
        rt.file_dirty = true;
        rt.take_file_write()
    };
    if let Some(text) = write {
        write_config_file(host, &text);
    }
    true
}

/// Where everything sits for a window size, in GUI pixels.
#[derive(Clone, Copy, Debug)]
struct Layout {
    size: [f32; 2],
    left: f32,
    side_w: f32,
    content_x: f32,
    content_w: f32,
    per_page: usize,
}

impl Layout {
    fn of(size: [f32; 2]) -> Self {
        let total = (size[0] - 16.0).clamp(200.0, 460.0);
        let left = ((size[0] - total) / 2.0).max(0.0).floor();
        let side_w = (total * 0.3).floor().min(120.0);
        let rows_h = size[1] - FOOT - TOP - PAGER_H - GAP;
        let per_page = ((rows_h + GAP) / (ROW_H + GAP)).floor().max(1.0) as usize;
        Self {
            size,
            left,
            side_w,
            content_x: left + side_w + 6.0,
            content_w: total - side_w - 6.0,
            per_page,
        }
    }

    fn tab_rect(&self, index: usize) -> [f32; 4] {
        [
            self.left,
            TOP + index as f32 * (ROW_H + GAP),
            self.side_w,
            ROW_H,
        ]
    }

    fn row_rect(&self, index: usize) -> [f32; 4] {
        [
            self.content_x,
            TOP + index as f32 * (ROW_H + GAP),
            self.content_w,
            ROW_H,
        ]
    }

    fn pager_y(&self) -> f32 {
        self.size[1] - FOOT - PAGER_H
    }

    fn prev_rect(&self) -> [f32; 4] {
        [self.content_x, self.pager_y(), PAGER_BUTTON_W, PAGER_H]
    }

    fn next_rect(&self) -> [f32; 4] {
        [
            self.content_x + self.content_w - PAGER_BUTTON_W,
            self.pager_y(),
            PAGER_BUTTON_W,
            PAGER_H,
        ]
    }
}

/// What the screen's widgets need to rebuild themselves from a press.
#[derive(Clone)]
struct Ctx {
    shared: Arc<Mutex<Runtime>>,
    keys: Arc<Keys>,
    size: [f32; 2],
}

/// One mounted widget, built while the host is only read so it can then be mounted through the
/// host's live widgets.
enum Built {
    Button(Box<Button>),
    Widget(Box<dyn ScreenWidget>),
    Field(Box<TextField>),
}

fn add_all(widgets: &mut dyn ScreenWidgets, built: Vec<Built>) {
    for item in built {
        match item {
            Built::Button(button) => widgets.add_button(*button),
            Built::Widget(widget) => widgets.add_widget(widget),
            Built::Field(field) => widgets.add_text_field(*field),
        };
    }
}

/// Rebuilds every widget from the current tab and page, from a press callback.
fn rebuild(host: &mut dyn ClientHost, ctx: &Ctx) {
    let built = build(&*host, ctx);
    if let Some(widgets) = host.screen_widgets() {
        widgets.clear();
        add_all(widgets, built);
    }
}

/// Writes the config file when a change marked it dirty.
fn flush(host: &mut dyn ClientHost, shared: &Mutex<Runtime>) {
    let write = lock(shared).take_file_write();
    if let Some(text) = write {
        write_config_file(host, &text);
    }
}

/// A two-value button (On first) over `label`.
fn on_off_cycle(host: &dyn ClientHost, rect: [f32; 4], label: &str, on: bool) -> CycleButton {
    let values = [true, false]
        .into_iter()
        .map(|value| Text::literal(format!("{label}: {}", on_off(host, value))))
        .collect();
    let mut cycle = CycleButton::new(rect, values);
    cycle.set_index(if on { 0 } else { 1 });
    cycle
}

fn row_widget(host: &dyn ClientHost, ctx: &Ctx, rect: [f32; 4], row: &Row) -> Built {
    match row {
        Row::Setting(key) => {
            let key = *key;
            let Some(meta) = ctx.keys.meta.get(&key) else {
                return Built::Widget(Box::new(StringWidget::new(rect, Text::literal(""))));
            };
            let label = translate(host, &meta.label);
            let mut cycle = match &meta.options {
                Some(options) if !options.is_empty() => {
                    let values = options
                        .iter()
                        .map(|option| {
                            Text::literal(format!("{label}: {}", translate(host, option)))
                        })
                        .collect();
                    let mut cycle = CycleButton::new(rect, values);
                    cycle.set_index(host.setting_choice(key).map_or(0, |index| index as usize));
                    cycle.on_change(move |index, host| {
                        let _ = host.set_setting(key, SettingValue::Choice(index));
                    })
                }
                _ => on_off_cycle(host, rect, &label, host.setting_bool(key).unwrap_or(true))
                    .on_change(move |index, host| {
                        let _ = host.set_setting(key, SettingValue::Toggle(index == 0));
                    }),
            };
            if let Some(tooltip) = &meta.tooltip {
                cycle = cycle.tooltip(WidgetTooltip::new(Text::translate(tooltip.clone(), vec![])));
            }
            Built::Widget(Box::new(cycle))
        }
        Row::Listed { movement, name } => {
            let movement = *movement;
            let (label, on) = {
                let rt = lock(&ctx.shared);
                let (label, map) = if movement {
                    (
                        "config.invmove.list.movement",
                        &rt.file.unrecognized_movement,
                    )
                } else {
                    (
                        "config.invmove.list.background",
                        &rt.file.unrecognized_background,
                    )
                };
                (label, map.get(name).copied().unwrap_or(true))
            };
            let text = format!("{} {name}", translate(host, label));
            let shared = Arc::clone(&ctx.shared);
            let name = name.clone();
            Built::Widget(Box::new(on_off_cycle(host, rect, &text, on).on_change(
                move |index, host| {
                    {
                        let mut rt = lock(&shared);
                        let map = if movement {
                            &mut rt.file.unrecognized_movement
                        } else {
                            &mut rt.file.unrecognized_background
                        };
                        if let Some(value) = map.get_mut(&name) {
                            *value = index == 0;
                            rt.file_dirty = true;
                        }
                    }
                    flush(host, &shared);
                },
            )))
        }
        Row::Extra(name) => {
            let text = format!("{} {name}", translate(host, "config.invmove.list.remove"));
            let ctx = ctx.clone();
            let name = name.clone();
            Built::Button(Box::new(Button::new(
                rect,
                Text::literal(text),
                move |_state, host| {
                    {
                        let mut rt = lock(&ctx.shared);
                        rt.file.extra_keys.retain(|key| key != &name);
                        rt.file_dirty = true;
                    }
                    flush(host, &ctx.shared);
                    rebuild(host, &ctx);
                },
            )))
        }
    }
}

/// Every widget for the current tab and page.
fn build(host: &dyn ClientHost, ctx: &Ctx) -> Vec<Built> {
    let layout = Layout::of(ctx.size);
    let size = ctx.size;
    let (ui, rows) = {
        let rt = lock(&ctx.shared);
        (rt.ui, rows_of(rt.ui.tab, &rt, &ctx.keys))
    };
    let pages = page_count(rows.len(), layout.per_page);
    let page = ui.page.min(pages - 1);
    let mut built = Vec::new();

    built.push(Built::Widget(Box::new(
        StringWidget::new(
            [0.0, 10.0, size[0], 10.0],
            Text::translate("config.invmove.screen.title", vec![]),
        )
        .centered(true),
    )));

    for (index, key) in TABS.iter().enumerate() {
        let ctx = ctx.clone();
        built.push(Built::Button(Box::new(
            Button::new(
                layout.tab_rect(index),
                Text::translate(*key, vec![]),
                move |_state, host| {
                    lock(&ctx.shared).ui = Ui {
                        tab: index,
                        page: 0,
                    };
                    rebuild(host, &ctx);
                },
            )
            .active(index != ui.tab),
        )));
    }

    for (slot, row) in rows
        .iter()
        .skip(page * layout.per_page)
        .take(layout.per_page)
        .enumerate()
    {
        built.push(row_widget(host, ctx, layout.row_rect(slot), row));
    }
    if rows.is_empty() {
        built.push(Built::Widget(Box::new(
            StringWidget::new(
                [layout.content_x, TOP + 6.0, layout.content_w, 10.0],
                Text::translate("config.invmove.list.empty", vec![]),
            )
            .color(MUTED),
        )));
    }
    if pages > 1 {
        for (rect, key, next) in [
            (layout.prev_rect(), "config.invmove.page.previous", false),
            (layout.next_rect(), "config.invmove.page.next", true),
        ] {
            let ctx = ctx.clone();
            built.push(Built::Button(Box::new(Button::new(
                rect,
                Text::translate(key, vec![]),
                move |_state, host| {
                    {
                        let mut rt = lock(&ctx.shared);
                        rt.ui.page = if next {
                            (page + 1).min(pages - 1)
                        } else {
                            page.saturating_sub(1)
                        };
                    }
                    rebuild(host, &ctx);
                },
            ))));
        }
        built.push(Built::Widget(Box::new(
            StringWidget::new(
                [
                    layout.content_x + PAGER_BUTTON_W,
                    layout.pager_y() + 6.0,
                    layout.content_w - 2.0 * PAGER_BUTTON_W,
                    10.0,
                ],
                Text::literal(format!("{}/{}", page + 1, pages)),
            )
            .color(MUTED)
            .centered(true),
        )));
    }

    let middle = (size[0] / 2.0 - 100.0).floor();
    let field_ctx = ctx.clone();
    built.push(Built::Field(Box::new(
        TextField::new([middle, size[1] - 52.0, 200.0, 20.0], 64)
            .hint(Text::translate("config.invmove.extra_key.hint", vec![]))
            .on_submit(move |text, host| {
                if add_extra_key(&field_ctx.shared, host, text)
                    && lock(&field_ctx.shared).ui.tab == TAB_KEYS
                {
                    rebuild(host, &field_ctx);
                }
            }),
    )));
    built.push(Built::Button(Box::new(Button::new(
        [middle, size[1] - 28.0, 200.0, 20.0],
        Text::translate("gui.done", vec![]),
        |_state, host| host.mod_screen_close(MOD_ID),
    ))));
    built
}

/// Mounts the screen's widgets during `screen_init_post`; `rect` is the screen's own, the window.
pub fn mount(
    host: &dyn ClientHost,
    widgets: &mut dyn ScreenWidgets,
    rect: [f32; 4],
    shared: &Arc<Mutex<Runtime>>,
    keys: &Arc<Keys>,
) {
    let ctx = Ctx {
        shared: Arc::clone(shared),
        keys: Arc::clone(keys),
        size: [rect[2], rect[3]],
    };
    add_all(widgets, build(host, &ctx));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_cover_every_row() {
        assert_eq!(page_count(0, 5), 1);
        assert_eq!(page_count(5, 5), 1);
        assert_eq!(page_count(6, 5), 2);
        assert_eq!(page_count(23, 8), 3);
    }

    #[test]
    fn the_layout_keeps_one_row_per_page_on_a_tiny_window() {
        let layout = Layout::of([100.0, 50.0]);
        assert_eq!(layout.per_page, 1);
        assert!(layout.content_w > 0.0);
    }

    #[test]
    fn the_rows_fit_above_the_pager() {
        for height in [180.0, 270.0, 540.0] {
            let layout = Layout::of([480.0, height]);
            let last = layout.row_rect(layout.per_page - 1);
            assert!(last[1] + last[3] <= layout.pager_y(), "{height}");
        }
    }

    #[test]
    fn the_pager_buttons_stay_inside_the_content_column() {
        let layout = Layout::of([480.0, 270.0]);
        let (prev, next) = (layout.prev_rect(), layout.next_rect());
        assert!(prev[0] >= layout.content_x);
        assert!(next[0] + next[2] <= layout.content_x + layout.content_w + 0.001);
        assert!(prev[0] + prev[2] <= next[0]);
    }

    #[test]
    fn the_tabs_sit_left_of_the_rows() {
        let layout = Layout::of([480.0, 270.0]);
        for index in 0..TABS.len() {
            let tab = layout.tab_rect(index);
            assert!(tab[0] + tab[2] <= layout.content_x);
        }
    }
}
