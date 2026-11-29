use crate::client::send_channel_update;
use crate::config::{
    ClientConfig, MAX_CHANNEL_LENGTH, MAX_CORRECTION_PERIOD, MAX_PING_DISTANCE, MAX_PING_DURATION,
    MOD_ID, PlayerInfoMode, TeamColorMode, client_config, persist_client_config,
    update_client_config,
};
use mod_api::text::TextStyle;
use mod_api::{
    Button, Checkbox, ClientHost, CycleButton, DrawContext, ScreenView, ScreenWidgets, Slider,
    StringWidget, Text, TextField,
};
use std::sync::atomic::{AtomicBool, Ordering};

const GRAY: u32 = 0xFFA0_A0A0;

const COL_W: f32 = 150.0;
const ROW_H: f32 = 20.0;
const GAP_X: f32 = 10.0;
const GAP_Y: f32 = 24.0;
const TOP_OFFSET: f32 = 36.0;
/// Rows of settings above the channel box (slider, slider, toggle, cycle, size slider).
const SETTING_ROWS: f32 = 5.0;
const CHANNEL_GAP: f32 = 16.0;

static CHANNEL_DIRTY: AtomicBool = AtomicBool::new(false);

/// Top edge of the channel text field on a screen whose top edge is `screen_top`.
fn channel_y(screen_top: f32) -> f32 {
    screen_top + TOP_OFFSET + GAP_Y * SETTING_ROWS + CHANNEL_GAP
}

pub fn is_our_screen(screen: &ScreenView<'_>) -> bool {
    screen.mod_screen == Some(MOD_ID)
}

pub fn on_screen_init_post(
    host: &dyn ClientHost,
    screen: &ScreenView<'_>,
    widgets: &mut dyn ScreenWidgets,
) {
    if !is_our_screen(screen) {
        return;
    }

    let cfg = client_config();
    let [sx, sy, sw, sh] = screen.rect;
    let cx = sx + sw * 0.5;
    let left_x = cx - COL_W - GAP_X * 0.5;
    let right_x = cx + GAP_X * 0.5;
    let top_y = sy + TOP_OFFSET;

    widgets.add_widget(Box::new(
        StringWidget::new(
            [sx, sy + 14.0, sw, 9.0],
            Text::translate_with_fallback(
                "settings.pingwheel.title",
                "Ping Wheel Settings",
                vec![],
            ),
        )
        .centered(true),
    ));

    // Row 0: Ping Volume | Ping Duration
    widgets.add_widget(Box::new(int_slider(
        [left_x, top_y, COL_W, ROW_H],
        (0, 100, 1),
        cfg.ping_volume,
        volume_label,
        |c, value| c.ping_volume = value,
    )));
    widgets.add_widget(Box::new(int_slider(
        [right_x, top_y, COL_W, ROW_H],
        (1, MAX_PING_DURATION, 1),
        cfg.ping_duration,
        duration_label,
        |c, value| c.ping_duration = value,
    )));

    // Row 1: Ping Distance | Correction Period
    widgets.add_widget(Box::new(int_slider(
        [left_x, top_y + GAP_Y, COL_W, ROW_H],
        (0, MAX_PING_DISTANCE, 16),
        cfg.ping_distance,
        distance_label,
        |c, value| c.ping_distance = value,
    )));
    widgets.add_widget(Box::new(int_slider(
        [right_x, top_y + GAP_Y, COL_W, ROW_H],
        (1, (MAX_CORRECTION_PERIOD * 10.0) as i32, 1),
        (cfg.correction_period * 10.0).round() as i32,
        correction_label,
        |c, tenths| c.correction_period = tenths as f32 / 10.0,
    )));

    // Row 2: Item Icons | Direction Indicator
    widgets.add_widget(Box::new(
        Checkbox::new(
            [left_x, top_y + GAP_Y * 2.0, COL_W, ROW_H],
            Text::translate_with_fallback(
                "settings.pingwheel.item_icon_visible",
                "Item Icons",
                vec![],
            ),
            cfg.item_icon_visible,
        )
        .on_change(|checked, host| apply_setting(host, |c| c.item_icon_visible = checked)),
    ));
    widgets.add_widget(Box::new(
        Checkbox::new(
            [right_x, top_y + GAP_Y * 2.0, COL_W, ROW_H],
            Text::translate_with_fallback(
                "settings.pingwheel.direction_indicator_visible",
                "Direction Indicator",
                vec![],
            ),
            cfg.direction_indicator_visible,
        )
        .on_change(|checked, host| {
            apply_setting(host, |c| c.direction_indicator_visible = checked)
        }),
    ));

    // Row 3: Player Info | Team Color
    widgets.add_widget(Box::new(mode_cycle(
        [left_x, top_y + GAP_Y * 3.0, COL_W, ROW_H],
        "settings.pingwheel.player_info_mode",
        (0..PLAYER_INFO_MODE_COUNT)
            .map(|i| PlayerInfoMode::from_index(i).as_str())
            .collect(),
        cfg.player_info_mode.to_index(),
        |c, index| c.player_info_mode = PlayerInfoMode::from_index(index),
    )));
    widgets.add_widget(Box::new(mode_cycle(
        [right_x, top_y + GAP_Y * 3.0, COL_W, ROW_H],
        "settings.pingwheel.team_color_mode",
        (0..TEAM_COLOR_MODE_COUNT)
            .map(|i| TeamColorMode::from_index(i).as_str())
            .collect(),
        cfg.team_color_mode.to_index(),
        |c, index| c.team_color_mode = TeamColorMode::from_index(index),
    )));

    // Row 4: Ping Size
    widgets.add_widget(Box::new(int_slider(
        [left_x, top_y + GAP_Y * 4.0, COL_W, ROW_H],
        (40, 300, 10),
        cfg.ping_size,
        size_label,
        |c, value| c.ping_size = value,
    )));

    // Channel text field and its label
    let channel_y = channel_y(sy);
    widgets.add_widget(Box::new(
        StringWidget::new(
            [cx - 100.0, channel_y - 12.0, 200.0, 9.0],
            Text::translate_with_fallback("settings.pingwheel.channel", "Ping Channel", vec![]),
        )
        .color(GRAY),
    ));
    let server_addr = host
        .client_session()
        .client_server()
        .and_then(|s| s.address)
        .map(str::to_owned);
    let current_channel = cfg.active_channel(server_addr.as_deref());
    let mut hint_style = TextStyle::default();
    hint_style.color = Some("dark_gray".to_owned());
    hint_style.italic = Some(true);
    let hint = Text::translate("value.pingwheel.global", Vec::new()).with_style(hint_style);

    widgets.add_text_field(
        TextField::new([cx - 100.0, channel_y, 200.0, 20.0], MAX_CHANNEL_LENGTH)
            .value(current_channel)
            .hint(hint)
            .on_change(|text, host| {
                let addr = host
                    .client_session()
                    .client_server()
                    .and_then(|s| s.address)
                    .map(str::to_owned);
                let updated = update_client_config(|c| {
                    c.set_active_channel(addr.as_deref(), text);
                });
                persist_client_config(host.config_dir(), &updated);
                CHANNEL_DIRTY.store(true, Ordering::Relaxed);
            })
            .on_submit(|_, host| {
                send_channel_update(host);
                CHANNEL_DIRTY.store(false, Ordering::Relaxed);
            }),
    );

    // Done button at bottom
    let done_y = (sy + sh - 32.0).max(channel_y + 30.0);
    widgets.add_button(Button::new(
        [cx - 100.0, done_y, 200.0, 20.0],
        Text::translate("gui.done", Vec::new()),
        |_, host| {
            if CHANNEL_DIRTY.swap(false, Ordering::Relaxed) {
                send_channel_update(host);
            }
            host.mod_screen_close(MOD_ID);
        },
    ));
}

/// Only the channel tooltip is drawn by hand; the title, label and controls are mounted widgets.
pub fn on_screen_render_post(
    host: &dyn ClientHost,
    draw: &mut dyn DrawContext,
    screen: &ScreenView<'_>,
) {
    if !is_our_screen(screen) {
        return;
    }

    let [sx, sy, sw, _] = screen.rect;
    let cx = sx + sw * 0.5;
    let channel_y = channel_y(sy);

    // Show channel tooltip when hovering over the channel box.
    let [mx, my] = screen.mouse;
    if mx >= cx - 100.0 && mx <= cx + 100.0 && my >= channel_y && my <= channel_y + 20.0 {
        let tip = Text::translate("settings.pingwheel.channel.tooltip", Vec::new());
        let lines = host.text_split(&tip, 200);
        let _ = draw.gui_tooltip(&lines, [mx, my]);
    }
}

pub fn on_screen_closing(host: &dyn ClientHost, screen: &ScreenView<'_>) {
    if !is_our_screen(screen) {
        return;
    }
    let cfg: ClientConfig = client_config();
    persist_client_config(host.config_dir(), &cfg);
}

pub fn take_channel_dirty() -> bool {
    CHANNEL_DIRTY.swap(false, Ordering::Relaxed)
}

/// Applies one settings change to the live config, the Options > Mods page and the config file.
fn apply_setting(host: &mut dyn ClientHost, change: impl FnOnce(&mut ClientConfig)) {
    let updated = update_client_config(change);
    updated.write_to_host_settings(host);
    persist_client_config(host.config_dir(), &updated);
}

/// An integer slider `(min, max, step)` whose label is `label(value)` and whose changes go to
/// `apply`.
fn int_slider(
    rect: [f32; 4],
    (min, max, step): (i32, i32, i32),
    value: i32,
    label: fn(i32) -> Text,
    apply: fn(&mut ClientConfig, i32),
) -> Slider {
    Slider::new(
        rect,
        f64::from(min),
        f64::from(max),
        f64::from(step),
        f64::from(value),
        label(value),
    )
    .label_format(move |v| label(v.round() as i32))
    .on_change(move |v, host| apply_setting(host, |c| apply(c, v.round() as i32)))
}

const PLAYER_INFO_MODE_COUNT: usize = 4;
const TEAM_COLOR_MODE_COUNT: usize = 4;

/// A button cycling through `variants`, each shown as "`key`: variant", starting at `current`;
/// every change goes to `apply` with the new index.
fn mode_cycle(
    rect: [f32; 4],
    key: &'static str,
    variants: Vec<&'static str>,
    current: usize,
    apply: fn(&mut ClientConfig, usize),
) -> CycleButton {
    let values = variants
        .into_iter()
        .map(|variant| format_enum_option(key, variant))
        .collect();
    let mut button = CycleButton::new(rect, values)
        .on_change(move |index, host| apply_setting(host, |c| apply(c, index)));
    button.set_index(current);
    button
}

fn volume_label(value: i32) -> Text {
    let shown = if value == 0 {
        Text::translate_with_fallback("options.off", "OFF", vec![])
    } else {
        Text::literal(format!("{value}%"))
    };
    setting_label("settings.pingwheel.ping_volume", "Ping Volume", shown)
}

fn duration_label(value: i32) -> Text {
    let shown = if value >= MAX_PING_DURATION {
        infinite()
    } else {
        Text::literal(format!("{value}s"))
    };
    setting_label("settings.pingwheel.ping_duration", "Ping Duration", shown)
}

fn distance_label(value: i32) -> Text {
    let shown = if value == 0 {
        Text::translate_with_fallback("value.pingwheel.hidden", "Hidden", vec![])
    } else if value >= MAX_PING_DISTANCE {
        infinite()
    } else {
        Text::literal(format!("{value}m"))
    };
    setting_label("settings.pingwheel.ping_distance", "Ping Distance", shown)
}

fn correction_label(tenths: i32) -> Text {
    let secs = tenths as f32 / 10.0;
    let shown = if secs >= MAX_CORRECTION_PERIOD {
        infinite()
    } else {
        Text::literal(format!("{secs:.1}s"))
    };
    setting_label(
        "settings.pingwheel.correction_period",
        "Correction Period",
        shown,
    )
}

fn size_label(value: i32) -> Text {
    setting_label(
        "settings.pingwheel.ping_size",
        "Ping Size",
        Text::literal(format!("{value}%")),
    )
}

fn infinite() -> Text {
    Text::translate_with_fallback("value.pingwheel.infinite", "∞", vec![])
}

/// The slider label: the language's "Name: %s" template filled with `shown`, or "Name: shown"
/// where a language lacks the key.
fn setting_label(key: &str, fallback_name: &str, shown: Text) -> Text {
    Text::translate_with_fallback(key, format!("{fallback_name}: %s"), vec![shown])
}

fn format_enum_option(key: &str, variant: &str) -> Text {
    Text::translate(key, Vec::new())
        .append(Text::literal(": "))
        .append(Text::translate(
            format!("value.pingwheel.{variant}"),
            Vec::new(),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arg(label: &Text) -> Option<&Text> {
        match &label.content {
            mod_api::text::TextContent::Translatable { arguments, .. } => arguments.first(),
            _ => None,
        }
    }

    #[test]
    fn labels_keep_the_original_value_formatting() {
        assert_eq!(arg(&volume_label(55)), Some(&Text::literal("55%")));
        assert_eq!(
            arg(&volume_label(0)),
            Some(&Text::translate_with_fallback("options.off", "OFF", vec![]))
        );
        assert_eq!(arg(&duration_label(12)), Some(&Text::literal("12s")));
        assert_eq!(arg(&duration_label(MAX_PING_DURATION)), Some(&infinite()));
        assert_eq!(arg(&distance_label(256)), Some(&Text::literal("256m")));
        assert_eq!(arg(&distance_label(MAX_PING_DISTANCE)), Some(&infinite()));
        assert_eq!(arg(&correction_label(15)), Some(&Text::literal("1.5s")));
        assert_eq!(arg(&correction_label(50)), Some(&infinite()));
        assert_eq!(arg(&size_label(100)), Some(&Text::literal("100%")));
    }

    #[test]
    fn distance_zero_reads_hidden() {
        assert_eq!(
            arg(&distance_label(0)),
            Some(&Text::translate_with_fallback(
                "value.pingwheel.hidden",
                "Hidden",
                vec![]
            ))
        );
    }

    #[test]
    fn setting_label_falls_back_to_name_and_value() {
        assert_eq!(
            setting_label("k", "Name", Text::literal("v")),
            Text::translate_with_fallback("k", "Name: %s", vec![Text::literal("v")])
        );
    }

    #[test]
    fn int_slider_snaps_and_labels_its_start_value() {
        let slider = int_slider(
            [0.0, 0.0, COL_W, ROW_H],
            (0, MAX_PING_DISTANCE, 16),
            100,
            distance_label,
            |c, value| c.ping_distance = value,
        );
        assert_eq!(slider.value(), 96.0);
        assert_eq!(slider.message(), &distance_label(96));
        assert_eq!((slider.min(), slider.max()), (0.0, 2048.0));
    }

    #[test]
    fn correction_slider_runs_in_tenths() {
        let slider = int_slider(
            [0.0, 0.0, COL_W, ROW_H],
            (1, (MAX_CORRECTION_PERIOD * 10.0) as i32, 1),
            (1.0_f32 * 10.0).round() as i32,
            correction_label,
            |c, tenths| c.correction_period = tenths as f32 / 10.0,
        );
        assert_eq!(slider.value(), 10.0);
        assert_eq!(slider.message(), &correction_label(10));
        assert_eq!(slider.max(), 50.0);
    }

    #[test]
    fn mode_cycles_follow_config_index_order() {
        for mode in [
            PlayerInfoMode::Hold,
            PlayerInfoMode::Disabled,
            PlayerInfoMode::Always,
            PlayerInfoMode::Compact,
        ] {
            let button = mode_cycle(
                [0.0, 0.0, COL_W, ROW_H],
                "settings.pingwheel.player_info_mode",
                (0..PLAYER_INFO_MODE_COUNT)
                    .map(|i| PlayerInfoMode::from_index(i).as_str())
                    .collect(),
                mode.to_index(),
                |c, index| c.player_info_mode = PlayerInfoMode::from_index(index),
            );
            assert_eq!(button.values().len(), PLAYER_INFO_MODE_COUNT);
            assert_eq!(
                button.value(),
                Some(&format_enum_option(
                    "settings.pingwheel.player_info_mode",
                    mode.as_str()
                ))
            );
        }
        let team = mode_cycle(
            [0.0, 0.0, COL_W, ROW_H],
            "settings.pingwheel.team_color_mode",
            (0..TEAM_COLOR_MODE_COUNT)
                .map(|i| TeamColorMode::from_index(i).as_str())
                .collect(),
            TeamColorMode::PingOnly.to_index(),
            |c, index| c.team_color_mode = TeamColorMode::from_index(index),
        );
        assert_eq!(team.index(), 2);
        assert_eq!(
            team.value(),
            Some(&format_enum_option(
                "settings.pingwheel.team_color_mode",
                "ping_only"
            ))
        );
    }

    #[test]
    fn channel_box_sits_below_the_five_setting_rows() {
        assert_eq!(channel_y(0.0), 36.0 + 24.0 * 5.0 + 16.0);
    }
}
