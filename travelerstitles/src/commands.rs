//! `/biometitle <biome>`, `/dimensiontitle <dimension>` and `/tt_reload`, run on the client for
//! players with permission level 2 (the original's `requires(hasPermission(2))`).

use crate::config::{self, Kind, MOD_ID};
use crate::{State, biome_title, dimension_title, with_state};
use mod_api::text::TextStyle;
use mod_api::{
    ClientCommandRegistration, ClientHost, Command, CommandArgumentValue, CommandInvocation,
    Identifier, Text,
};
use std::sync::{Arc, Mutex};

/// The permission level the original's `requires(hasPermission(2))` asks for.
const PERMISSION_LEVEL: u8 = 2;

pub fn register(commands: &mut Vec<ClientCommandRegistration>, state: &Arc<Mutex<State>>) {
    let titles = Arc::clone(state);
    commands.push(
        Command::op(
            "biometitle <biome:resource_or_tag:minecraft:worldgen/biome>",
            PERMISSION_LEVEL,
        )
        .executes_client(move |host, invocation| {
            if !host.on(MOD_ID) {
                return None;
            }
            let arg = resource_or_tag_argument(invocation, "biome")?;
            biome_command(&titles, host, &arg)
        }),
    );
    let titles = Arc::clone(state);
    commands.push(
        Command::op(
            "dimensiontitle <dimension:resource_or_tag:minecraft:dimension>",
            PERMISSION_LEVEL,
        )
        .executes_client(move |host, invocation| {
            if !host.on(MOD_ID) {
                return None;
            }
            let arg = resource_or_tag_argument(invocation, "dimension")?;
            dimension_command(&titles, host, &arg)
        }),
    );
    let titles = Arc::clone(state);
    commands.push(
        Command::op("tt_reload", PERMISSION_LEVEL).executes_client(move |host, _| {
            if !host.on(MOD_ID) {
                return None;
            }
            with_state(&titles, |s| {
                s.biome.clear_timer();
                s.biome.clear_recent();
                s.dimension.clear_timer();
                s.dimension.clear_recent();
            });
            say(
                host,
                Text::literal("Loading changes from Traveler's Titles config..."),
            );
            Some(1)
        }),
    );
}

/// A `resource_or_tag` argument: a resource key, or a `#tag` that names no single biome or
/// dimension to preview.
enum Target {
    Resource(Identifier),
    Tag(Identifier),
}

impl Target {
    /// The argument as the player typed it.
    fn printable(&self) -> String {
        match self {
            Target::Resource(id) => id.to_string(),
            Target::Tag(id) => format!("#{id}"),
        }
    }
}

/// The `resource_or_tag` argument `name`.
fn resource_or_tag_argument(invocation: &CommandInvocation, name: &str) -> Option<Target> {
    match invocation.argument(name)? {
        CommandArgumentValue::ResourceOrTag { tag: true, id } => Some(Target::Tag(id.clone())),
        CommandArgumentValue::ResourceOrTag { tag: false, id } => {
            Some(Target::Resource(id.clone()))
        }
        _ => None,
    }
}

fn red(text: Text) -> Text {
    let mut style = TextStyle::default();
    style.color = Some("red".to_owned());
    text.with_style(style)
}

fn say(host: &mut dyn ClientHost, line: Text) {
    let _ = host.chat_line(line);
}

fn biome_command(state: &Mutex<State>, host: &mut dyn ClientHost, target: &Target) -> Option<i32> {
    let arg = target.printable();
    let Target::Resource(identifier) = target else {
        say(
            host,
            red(Text::translate(
                "travelerstitles.commands.biometitle.invalid",
                vec![Text::literal(&arg)],
            )),
        );
        return None;
    };
    let id = identifier.to_string();
    let style = config::read_style(host, Kind::Biome);
    if with_state(state, |s| s.lists.biomes.contains(&id)) {
        say(
            host,
            Text::literal("That biome is blacklisted, so its title won't normally show!"),
        );
    }
    let Some((text, color)) = biome_title(host, &id, style.color) else {
        say(
            host,
            red(Text::translate(
                "travelerstitles.commands.biometitle.notfound",
                vec![Text::literal(&arg)],
            )),
        );
        return None;
    };
    let cooldown = config::biome_cooldown(host);
    with_state(state, |s| {
        s.biome.display(text, color, &style);
        s.biome.cooldown = cooldown;
    });
    Some(1)
}

fn dimension_command(
    state: &Mutex<State>,
    host: &mut dyn ClientHost,
    target: &Target,
) -> Option<i32> {
    let Target::Resource(identifier) = target else {
        say(
            host,
            red(Text::literal(format!(
                "\"{}\" does not seem to be a valid dimension",
                target.printable()
            ))),
        );
        return None;
    };
    let id = identifier.to_string();
    let style = config::read_style(host, Kind::Dimension);
    if with_state(state, |s| s.lists.dimensions.contains(&id)) {
        say(
            host,
            Text::literal("That dimension is blacklisted, so its title won't normally show!"),
        );
    }
    let (text, color) = dimension_title(host, &id, style.color);
    with_state(state, |s| s.dimension.display(text, color, &style));
    Some(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_marks_tags() {
        let id = Identifier::parse("minecraft:is_ocean").expect("valid id");
        assert_eq!(
            Target::Resource(id.clone()).printable(),
            "minecraft:is_ocean"
        );
        assert_eq!(Target::Tag(id).printable(), "#minecraft:is_ocean");
    }

    #[test]
    fn commands_need_permission_level_two() {
        let usage = Command::op("tt_reload", PERMISSION_LEVEL);
        assert_eq!(usage.level, 2);
    }
}
