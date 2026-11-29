#![deny(unsafe_code)]
//! Trinkets 3.7.2 (Emi, C4; MIT): the player's extra equipment slots, written on Sunrise's typed mod API
//! (no `[[native.mixin]]`, no game module).
//!
//! - The worn stacks are a player attachment, `trinkets:worn`: a compound of slot id -> item NBT
//!   (`{id, count, components}`), saved with the player, kept through death, and synced to the player's client.
//!   Other packages (sophisticatedcore's back slot, elytraslot, things, radiantgear) read it with
//!   `attachment_key::<Compound>("trinkets:worn")` after declaring this package as a dependency.
//! - The player's inventory screen shows the groups too (head, chest, legs, feet, offhand, hand, charm): hovering an
//!   armour or offhand slot fans its group out of it in a framed row (kept on the screen, flipped or pushed back),
//!   hand and charm have a small anchor left of the panel; an empty slot shows its slot-type icon. The pinned API
//!   cannot add slots to the player inventory menu (`set_screen_slot` only moves slots of an open mod menu), so
//!   `screen_render_post` draws them and `screen_mouse_button_pressed_pre` takes the clicks, which go to the
//!   server as `trinkets:slot`, with the worn and carried stacks the player saw. The server checks them and trades
//!   the cursor (`MenuRef::cursor`) and the slot in one transaction with the `trinkets:worn` write: wear, take off
//!   or swap, all or nothing, with no inventory slot involved. `popup` holds the layout, apart from the click path:
//!   backed slots (sunrise#4980) replace the click path only. The release of a press the mod took is the mod's;
//!   any other release is the screen's.
//! - A right click with a trinket wears it in the first empty slot that takes it (TrinketItem.use).
//! - The tooltip names the slots an item fits.
//! - A worn Totem of Undying saves the player: `living_death_protection` hands the engine the worn totem as the
//!   protector, takes it out of its slot and syncs `trinkets:worn`.
//! - Death: unless keepInventory, the worn stacks drop where the player died (vanishing-cursed ones vanish).
pub mod data;
pub mod popup;
pub use data::SLOTS;
use popup::{CELL, FRAME_CAP, FRAME_H, GROUPS, anchor_cell, members, open_group, over, place};

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use mod_api::{
    AttachmentCodec, AttachmentDescriptor, AttachmentKey, ClientHost, ClientTickPostEvent,
    Compound, Flow, Hand, HitHost, Holder, Hooks, Host, HostSide, HostTransaction, IPayloadContext,
    IPayloadHandler, Identifier, InteractionResult, ItemResource, ItemStack, ItemTooltipEvent,
    LivingDeathEvent, LivingDeathProtectionEvent, MenuRef, PayloadBytes, PayloadHandleError,
    PayloadId, PlayerLoggedInEvent, PlayerRespawnedEvent, Registrar, RegistrationContext,
    RightClickItemEvent, ScreenMouseButtonPressedPreEvent, ScreenMouseButtonReleasedPreEvent,
    ScreenRenderPostEvent, ScreenView, ServerHost, ServerTickEvent, ServerTickPhase, Tag, Text,
    TooltipElement,
};

/// The id of the worn-stacks attachment other packages look up.
pub const WORN_ID: &str = "trinkets:worn";
/// A click on a trinket slot of the inventory screen: the trinket slot, then the worn and the carried stack the
/// player saw (id and count each).
const SLOT: &str = "trinkets:slot";

static WORN: RwLock<Option<AttachmentKey<Compound>>> = RwLock::new(None);

fn worn_key() -> Option<AttachmentKey<Compound>> {
    WORN.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether slot `i` takes `item` (its trinkets tag).
pub fn accepts(i: usize, item: &str) -> bool {
    SLOTS.get(i).is_some_and(|s| s.2.contains(&item))
}

/// Whether some slot takes `item`.
pub fn is_trinket(item: &str) -> bool {
    SLOTS.iter().any(|s| s.2.contains(&item))
}

/// Items tagged into a trinket slot that aren't TrinketItems in Java: their own use comes first (a backpack
/// opens, a wireless terminal opens its terminal), so a right click doesn't wear them.
fn own_use(id: &str) -> bool {
    id.starts_with("sophisticatedbackpacks:") || id == "toms_storage:ts.adv_wireless_terminal"
}

/// The custom_data key of a stand-in for a worn item the game can't make (a mod that isn't installed): the saved
/// entry, written back unchanged.
const UNKNOWN: &str = "trinkets:unknown";

fn custom_data(stack: &ItemStack) -> Compound {
    match stack
        .components()
        .and_then(|c| c.as_nbt().get(&"minecraft:custom_data".into()))
    {
        Some(Tag::Compound(c)) => c.clone(),
        _ => Compound::new(),
    }
}

/// The saved entry a stand-in carries.
fn unknown_entry(stack: &ItemStack) -> Option<Compound> {
    match custom_data(stack).get(&UNKNOWN.into())? {
        Tag::Compound(c) => Some(c.clone()),
        _ => None,
    }
}

fn is_unknown(stack: &ItemStack) -> bool {
    unknown_entry(stack).is_some()
}

fn text_line(t: &str, color: Option<&str>) -> Tag {
    let mut line = vec![("text", Tag::String(t.into())), ("italic", Tag::Byte(0))];
    if let Some(color) = color {
        line.push(("color", Tag::String(color.into())));
    }
    Tag::compound(line)
}

/// A barrier standing in for the saved entry `raw` ("Not ported: vc_gliders:paraglider_wood"); it stays in its
/// slot and is saved back as it was.
fn stand_in(host: &dyn Host, raw: &Compound) -> Option<ItemStack> {
    let id = match raw.get(&"id".into())? {
        Tag::String(s) => s.to_string_lossy(),
        _ => return None,
    };
    if id.is_empty() || id == "minecraft:air" {
        return None;
    }
    let key = host.item_key(&Identifier::parse("minecraft:barrier").ok()?)?;
    let mut st = ItemStack::new(key, 1)?;
    let mut patch = Compound::new();
    patch.insert(
        "minecraft:custom_name".into(),
        text_line(&format!("Not ported: {id}"), Some("red")),
    );
    patch.insert(
        "minecraft:lore".into(),
        Tag::List(vec![text_line(
            "Kept in this slot until its mod is installed",
            Some("gray"),
        )]),
    );
    patch.insert(
        "minecraft:custom_data".into(),
        Tag::compound([(UNKNOWN, Tag::Compound(raw.clone()))]),
    );
    st.apply_components(&patch).ok()?;
    Some(st)
}

/// The player's worn stacks, one per slot of `SLOTS`. A worn item the game can't make comes back as a stand-in
/// (`stand_in`), so the slot stays taken and `set_worn` writes the entry back.
fn worn(host: &mut dyn Host, uuid: u128) -> Vec<Option<ItemStack>> {
    let c = worn_key()
        .and_then(|key| {
            key.get_existing(host, Holder::Player(uuid), |c| c.cloned())
                .ok()
                .flatten()
        })
        .unwrap_or_default();
    let reader: &dyn Host = &*host;
    SLOTS
        .iter()
        .map(|s| match c.get(&s.0.into()) {
            Some(Tag::Compound(t)) => {
                ItemStack::from_nbt(reader, t).or_else(|| stand_in(reader, t))
            }
            _ => None,
        })
        .collect()
}

/// Writes the worn stacks. Entries under ids that aren't slots of this table are kept as they are.
fn set_worn(host: &mut dyn ServerHost, uuid: u128, stacks: &[Option<ItemStack>]) -> bool {
    let Some(key) = worn_key() else {
        return false;
    };
    let mut c = key
        .get_existing(host, Holder::Player(uuid), |c| c.cloned())
        .ok()
        .flatten()
        .unwrap_or_default();
    for s in SLOTS {
        c.remove(&s.0.into());
    }
    for (s, stack) in SLOTS.iter().zip(stacks) {
        let Some(stack) = stack.as_ref().filter(|s| s.count() > 0) else {
            continue;
        };
        if let Some(t) = unknown_entry(stack).or_else(|| stack.to_nbt(&*host)) {
            c.insert(s.0.into(), Tag::Compound(t));
        }
    }
    let ok = key.set(host, Holder::Player(uuid), c).is_ok();
    let _ = key.sync_data(host, Holder::Player(uuid));
    ok
}

/// The GUI sprite of slot `i`'s slot-type icon (`trinkets:gui/slots/<slot>` of the original).
fn icon(i: usize) -> String {
    let name = SLOTS[i].0.rsplit('/').next().unwrap_or("empty");
    format!("trinkets:slots/{name}")
}

fn item_id(host: &dyn Host, stack: &ItemStack) -> String {
    stack.item().id(host).unwrap_or_default().to_owned()
}

/// Whether the components' `minecraft:enchantments` (id -> level) hold the curse of vanishing.
fn vanishes(components: &Compound) -> bool {
    matches!(
        components.get(&"minecraft:enchantments".into()),
        Some(Tag::Compound(e)) if e.contains_key(&"minecraft:vanishing_curse".into())
    )
}

fn has_vanishing_curse(stack: &ItemStack) -> bool {
    stack.components().is_some_and(|c| vanishes(c.as_nbt()))
}

/// `stack` with `count` (a count of 0 is nothing).
fn with_count(stack: &ItemStack, count: u32) -> Option<ItemStack> {
    if count == 0 {
        return None;
    }
    let mut s = stack.clone();
    s.set_count(count).ok()?;
    Some(s)
}

#[derive(Default)]
struct Shared {
    /// The worn Totem of Undying of each player, by entity id: what `living_death_protection` answers with. The hook's
    /// host reads no item registry, so the stack is kept here whenever the worn stacks change or the player appears.
    totems: Mutex<HashMap<i32, WornTotem>>,
    /// Slot clicks of the inventory screen to do on the next server tick.
    slots: Mutex<Vec<(u128, SlotClick)>>,
    /// Client: the local player's worn stacks, read each tick while the inventory screen is open (the screen's
    /// hooks cannot read attachments).
    view: Mutex<Vec<Option<ItemStack>>>,
    /// Client: the group whose popup is open on the inventory screen.
    open: Mutex<Option<usize>>,
    /// Client: trinket slots clicked on the inventory screen, handled on the next client tick.
    clicks: Mutex<Vec<Click>>,
    /// Client: which presses on the inventory screen the mod took, so only their releases are the mod's.
    presses: Mutex<Presses>,
}

/// A stack as the player saw it: item id and count.
type Seen = Option<(String, u32)>;

/// A click on a trinket slot of the inventory screen, as it goes to the server. `worn` is the stack the player saw
/// in the slot and `carried` the one on the cursor. The server drops the click when either is another stack by then.
#[derive(Debug, PartialEq)]
struct SlotClick {
    slot: usize,
    worn: Seen,
    carried: Seen,
}

fn put_seen(body: &mut Vec<u8>, seen: &Seen) {
    match seen {
        Some((id, count)) if id.len() < 256 => {
            body.push(id.len() as u8);
            body.extend_from_slice(id.as_bytes());
            body.extend_from_slice(&count.to_be_bytes());
        }
        _ => body.push(0),
    }
}

/// One stack off the front of `body`.
fn take_seen(body: &[u8]) -> Option<(Seen, &[u8])> {
    let (&len, rest) = body.split_first()?;
    if len == 0 {
        return Some((None, rest));
    }
    let (id, rest) = rest.split_at_checked(len as usize)?;
    let (count, rest) = rest.split_at_checked(4)?;
    let count = u32::from_be_bytes(count.try_into().ok()?);
    Some((Some((String::from_utf8(id.to_vec()).ok()?, count)), rest))
}

impl SlotClick {
    fn encode(&self) -> Vec<u8> {
        let mut body = vec![self.slot as u8];
        put_seen(&mut body, &self.worn);
        put_seen(&mut body, &self.carried);
        body
    }

    fn decode(body: &[u8]) -> Option<SlotClick> {
        let [slot, rest @ ..] = body else {
            return None;
        };
        if (*slot as usize) >= SLOTS.len() {
            return None;
        }
        let (worn, rest) = take_seen(rest)?;
        let (carried, rest) = take_seen(rest)?;
        rest.is_empty().then_some(SlotClick {
            slot: *slot as usize,
            worn,
            carried,
        })
    }
}

/// A press on a trinket slot, noted when it happens: the cursor stack and the worn stack then. The click is done on
/// the next tick and only if the screen is still the inventory and both are the same.
struct Click {
    slot: usize,
    carried: Seen,
    worn: Seen,
}

/// The mouse buttons (GLFW index, as a bit) whose press the mod took. Its release is the mod's too, wherever the
/// pointer is by then; the release of a press the screen took is the screen's.
#[derive(Default)]
struct Presses(u32);

impl Presses {
    fn bit(button: i32) -> u32 {
        u32::try_from(button)
            .ok()
            .and_then(|b| 1u32.checked_shl(b))
            .unwrap_or(0)
    }

    /// A press of `button`; `taken` when the mod took it. A new press ends the one before it.
    fn press(&mut self, button: i32, taken: bool) {
        self.0 &= !Self::bit(button);
        if taken {
            self.0 |= Self::bit(button);
        }
    }

    /// A release of `button`: whether it ends a press the mod took.
    fn release(&mut self, button: i32) -> bool {
        let taken = self.0 & Self::bit(button) != 0;
        self.0 &= !Self::bit(button);
        taken
    }
}

/// A worn totem: whose it is, the slot it sits in and the stack.
struct WornTotem {
    uuid: u128,
    slot: usize,
    stack: ItemStack,
}

/// The id of the item that protects from death.
const TOTEM: &str = "minecraft:totem_of_undying";

/// The first slot whose item is a totem.
fn first_totem(ids: &[Option<&str>]) -> Option<usize> {
    ids.iter().position(|id| *id == Some(TOTEM))
}

impl Shared {
    /// Re-reads the player's worn stacks and keeps the first worn totem for `living_death_protection`.
    fn refresh_totem(&self, host: &mut dyn ServerHost, uuid: u128) {
        let Some(entity) = host.player(uuid).map(|p| p.entity().id() as i32) else {
            return;
        };
        let stacks = worn(host, uuid);
        let ids: Vec<Option<String>> = stacks
            .iter()
            .map(|s| {
                s.as_ref()
                    .filter(|s| !is_unknown(s))
                    .map(|s| item_id(&*host, s))
            })
            .collect();
        let refs: Vec<Option<&str>> = ids.iter().map(|i| i.as_deref()).collect();
        let mut totems = lock(&self.totems);
        totems.retain(|_, t| t.uuid != uuid);
        if let Some(slot) = first_totem(&refs)
            && let Some(stack) = stacks[slot].clone()
        {
            totems.insert(entity, WornTotem { uuid, slot, stack });
        }
    }
}

/// The player's open menu, when it is the window `window`.
fn live(host: &dyn ServerHost, uuid: u128, window: i32) -> Option<MenuRef> {
    let menu = host.player(uuid)?.container_menu(host)?;
    (menu.container_id(host) == Some(window)).then_some(menu)
}

/// A stack as a click names it.
fn seen(host: &dyn Host, stack: &Option<ItemStack>) -> Seen {
    stack.as_ref().map(|s| (item_id(host, s), s.count()))
}

impl Shared {
    /// A click on the inventory screen's trinket slot, on the server tick. The cursor and the slot trade places in
    /// one transaction with the `trinkets:worn` write: all of it or nothing. The click is for the player's own
    /// inventory window and for the stacks the player saw (`c.worn`, `c.carried`); anything else is refused, and a
    /// refusal changes neither the cursor, the inventory nor the attachment.
    fn slot(&self, host: &mut dyn ServerHost, uuid: u128, c: SlotClick) {
        let Err(message) = self.apply(host, uuid, &c) else {
            return;
        };
        if !message.is_empty()
            && let Some(player) = host.player(uuid)
        {
            let _ = player.action_bar(host, Text::literal(message));
        }
    }

    /// With nothing on the cursor the worn stack comes off onto it; with a stack that fits, one of it is worn, and a
    /// worn stack there goes onto the cursor in its place (a stack of one: vanilla's slot swap). `Err("")` is a
    /// refusal without a word.
    fn apply(
        &self,
        host: &mut dyn ServerHost,
        uuid: u128,
        c: &SlotClick,
    ) -> Result<(), &'static str> {
        let menu = live(&*host, uuid, 0).ok_or("")?;
        let before = worn(host, uuid);
        let cursor = menu.carried(&*host).flatten().filter(|s| s.count() > 0);
        if seen(&*host, &before[c.slot]) != c.worn || seen(&*host, &cursor) != c.carried {
            return Err("");
        }
        if before[c.slot].as_ref().is_some_and(is_unknown) {
            return Err("This item's mod isn't installed: it stays in its slot");
        }
        let old = before[c.slot].clone();
        let new = match &cursor {
            None => None,
            Some(stack) => {
                if !accepts(c.slot, &item_id(&*host, stack)) || (old.is_some() && stack.count() > 1)
                {
                    return Err("");
                }
                Some(with_count(stack, 1).ok_or("")?)
            }
        };
        if old.is_none() && new.is_none() {
            return Err("");
        }
        let mut after = before.clone();
        after[c.slot] = new;
        let written = std::cell::Cell::new(false);
        let moved = host.transaction(|host, tx| {
            let place = menu.cursor();
            // The cursor gives up what is worn (a stack of one) and takes what was worn.
            match (&cursor, &old) {
                (Some(stack), Some(old)) => {
                    let out = ItemResource::of(old);
                    place
                        .exchange(host, tx, &out, 1)
                        .ok()
                        .filter(|&n| n == 1 && stack.count() == 1)
                        .ok_or(())?;
                }
                (Some(stack), None) => {
                    let n = place
                        .extract(host, tx, &ItemResource::of(stack), 1)
                        .map_err(|_| ())?;
                    if n != 1 {
                        return Err(());
                    }
                }
                (None, Some(old)) => {
                    let n = place
                        .insert(host, tx, &ItemResource::of(old), old.count())
                        .map_err(|_| ())?;
                    if n != old.count() {
                        return Err(());
                    }
                }
                (None, None) => return Err(()),
            }
            written.set(true);
            if set_worn(host, uuid, &after) {
                Ok(())
            } else {
                Err(())
            }
        });
        if moved.is_err() {
            // The cursor is rolled back with the transaction; the attachment is put back by hand.
            if written.get() {
                set_worn(host, uuid, &before);
            }
            return Err("That didn't work: nothing moved");
        }
        self.refresh_totem(host, uuid);
        Ok(())
    }
}

struct SlotHandler(Arc<Shared>);

impl IPayloadHandler for SlotHandler {
    fn handle(
        &self,
        payload: PayloadBytes,
        context: &mut dyn IPayloadContext,
    ) -> Result<(), PayloadHandleError> {
        if let (Ok(p), Some(click)) = (context.player(), SlotClick::decode(&payload.0)) {
            lock(&self.0.slots).push((p.uuid(), click));
        }
        Ok(())
    }
}

// ---- the inventory screen ----

/// Whether `screen` is the player's own inventory (not a container, a mount's inventory or creative).
fn player_inventory(screen: &ScreenView<'_>) -> bool {
    screen.id == "inventory"
        && screen.menu.is_none()
        && screen.title.is_none()
        && screen.mod_screen.is_none()
}

/// The GUI size of the window in pixels: the screen the popup has to stay in (no limit when unknown).
fn gui_size(host: &dyn ClientHost) -> [f32; 2] {
    match (host.window_size(), host.gui_scale()) {
        (Some([w, h]), Some(scale)) => {
            let scale = scale.max(1);
            [w.div_ceil(scale) as f32, h.div_ceil(scale) as f32]
        }
        _ => [f32::MAX; 2],
    }
}

/// The player's inventory panel on `screen`: where its left and top really are (`popup::panel`).
fn panel(host: &dyn ClientHost, screen: &ScreenView<'_>) -> [f32; 4] {
    let boxes = host
        .local_player()
        .and_then(|p| p.container_menu(host))
        .and_then(|m| m.slot_boxes(host));
    let helmet = boxes.and_then(|b| b.get(GROUPS[0].vanilla?.0).copied().flatten());
    popup::panel(screen.rect, helmet)
}

/// The stack on the local player's cursor.
fn carried_seen(host: &dyn ClientHost) -> Seen {
    let menu = host.local_player().and_then(|p| p.container_menu(host));
    let stack = menu.and_then(|m| m.carried(host).flatten().filter(|c| c.count() > 0));
    seen(host, &stack)
}

impl Shared {
    /// A press on trinket slot `c.slot` of the inventory screen, on the client tick: the click goes to the server,
    /// which does the whole transfer between the cursor and the slot. A press whose cursor or worn stack changed
    /// meanwhile, and one that cannot do anything, is dropped here.
    fn click_slot(&self, host: &mut dyn ClientHost, c: Click) {
        let worn = lock(&self.view).get(c.slot).cloned().flatten();
        self.send(host, c, worn);
    }

    fn send(&self, host: &mut dyn ClientHost, c: Click, worn: Option<ItemStack>) {
        if carried_seen(&*host) != c.carried || seen(&*host, &worn) != c.worn {
            return;
        }
        if worn.as_ref().is_some_and(is_unknown) {
            return;
        }
        match &c.carried {
            Some((id, count)) if !accepts(c.slot, id) || (worn.is_some() && *count > 1) => return,
            None if worn.is_none() => return,
            _ => {}
        }
        let click = SlotClick {
            slot: c.slot,
            worn: c.worn,
            carried: c.carried,
        };
        if let Err(e) =
            host.send_payload_to_server(&PayloadId(SLOT.into()), PayloadBytes(click.encode()))
        {
            eprintln!("[trinkets] slot: {e:?}");
        }
    }
}

/// TrinketItem.use: the slot a right click with `stack` wears it in, if any.
fn wear_slot(
    host: &mut dyn Host,
    uuid: u128,
    stack: &ItemStack,
) -> Option<(usize, Vec<Option<ItemStack>>)> {
    let id = item_id(&*host, stack);
    // An elytra (anything equippable) still goes to its armour slot, as in Java: ElytraItem isn't a
    // TrinketItem.
    if !is_trinket(&id) || own_use(&id) || ItemResource::of(stack).equippable_slot(&*host).is_some()
    {
        return None;
    }
    let worn = worn(host, uuid);
    let i = (0..SLOTS.len()).find(|&i| worn[i].is_none() && accepts(i, &id))?;
    Some((i, worn))
}

/// The tooltip line for the slots `names` (the slots an item fits).
fn tooltip_line(names: &[&str]) -> Option<String> {
    let mut names: Vec<&str> = names.to_vec();
    names.dedup();
    match names.as_slice() {
        [] => None,
        [one] => Some(format!("§7Equippable in the §9{one}§7 trinket slot")),
        many => Some(format!(
            "§7Equippable in the trinket slots: §9{}§7",
            many.join(", ")
        )),
    }
}

#[mod_api::sunrise_mod]
impl Hooks for Mod {
    fn register(&self, r: &mut dyn Registrar, _cx: &RegistrationContext) {
        let codec = AttachmentCodec {
            encode: |c: &Compound| Ok(c.clone()),
            decode: |c: &Compound| Ok(c.clone()),
        };
        let descriptor = AttachmentDescriptor::new(WORN_ID, Compound::new)
            .serialize(codec)
            .sync(codec)
            .copy_on_death();
        match r.register_attachment_type(descriptor) {
            Ok(key) => *WORN.write().unwrap_or_else(|e| e.into_inner()) = Some(key),
            Err(e) => eprintln!("[trinkets] {WORN_ID} not registered: {e}"),
        }
        r.payload_handlers()
            .registrar("1")
            .optional()
            .play_to_server(
                PayloadId(SLOT.into()),
                Arc::new(SlotHandler(self.shared.clone())),
            );
    }

    /// A player who joins may wear a totem saved with them.
    fn player_logged_in(&self, host: &mut dyn ServerHost, event: &mut PlayerLoggedInEvent<'_>) {
        self.shared.refresh_totem(host, event.player);
    }

    /// A respawned player is a new entity; the worn stacks came over with them.
    fn player_respawned(&self, host: &mut dyn ServerHost, event: &mut PlayerRespawnedEvent<'_>) {
        self.shared.refresh_totem(host, event.player);
    }

    /// `LivingEntity.checkTotemDeathProtection` for a totem worn in a trinket slot: once neither hand protects, the
    /// worn totem is the protector. One totem is used up (taken out of its slot, the attachment written and synced);
    /// the engine applies its death protection effects as a hand's totem would.
    fn living_death_protection(
        &self,
        host: &mut dyn HitHost,
        event: &mut LivingDeathProtectionEvent<'_>,
    ) {
        if event.protector.is_some() {
            return;
        }
        let Some(totem) = lock(&self.shared.totems).remove(&event.entity) else {
            return;
        };
        let Some(key) = worn_key() else {
            return;
        };
        let holder = Holder::Player(totem.uuid);
        let Some(mut c) = key
            .get_existing_in(host, holder, |c| c.cloned())
            .ok()
            .flatten()
        else {
            return;
        };
        let slot = SLOTS[totem.slot].0;
        let left = totem.stack.count().saturating_sub(1);
        match with_count(&totem.stack, left) {
            Some(rest) => {
                if let Some(Tag::Compound(entry)) = c.get_mut(&slot.into()) {
                    entry.insert("count".into(), Tag::Int(left as i32));
                }
                lock(&self.shared.totems).insert(
                    event.entity,
                    WornTotem {
                        uuid: totem.uuid,
                        slot: totem.slot,
                        stack: rest,
                    },
                );
            }
            None => {
                c.remove(&slot.into());
            }
        }
        if key.set_in(host, holder, c).is_err() {
            return;
        }
        *event.protector = with_count(&totem.stack, 1);
    }

    fn server_tick(&self, host: &mut dyn ServerHost, event: &mut ServerTickEvent<'_>) {
        if !matches!(event.phase, ServerTickPhase::ServerTickEnd { .. }) {
            return;
        }
        let slots = std::mem::take(&mut *lock(&self.shared.slots));
        for (uuid, click) in slots {
            self.shared.slot(host, uuid, click);
        }
    }

    /// While the player's inventory screen is open: reads the worn stacks for it to draw and does the clicks it took.
    fn client_tick_post(&self, host: &mut dyn ClientHost, _event: &mut ClientTickPostEvent) {
        let shown = host
            .observed_screen_id()
            .is_some_and(|s| s.id == "inventory")
            && host.screen_title().is_none();
        let clicks = std::mem::take(&mut *lock(&self.shared.clicks));
        let Some(player) = host.local_player().filter(|_| shown) else {
            // The screen is gone: its pending clicks and the presses it took go with it.
            *lock(&self.shared.presses) = Presses::default();
            return;
        };
        *lock(&self.shared.view) = worn(host, player.uuid());
        for i in clicks {
            self.shared.click_slot(host, i);
        }
    }

    /// The groups on the player's inventory screen: the first slot of each group that has no vanilla slot, and the
    /// popup of the hovered group (one framed row, its vanilla slot highlighted).
    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        if !player_inventory(event.screen) {
            return;
        }
        let (panel, mouse, gui) = (
            panel(host, event.screen),
            event.screen.mouse,
            gui_size(host),
        );
        let worn = lock(&self.shared.view).clone();
        let open = {
            let mut open = lock(&self.shared.open);
            *open = open_group(panel, gui, mouse, *open);
            *open
        };
        let menu = host.local_player().and_then(|p| p.container_menu(host));
        let draw = &mut *event.draw;
        let slot = |draw: &mut dyn mod_api::DrawContext, i: usize, at: [f32; 2]| match worn
            .get(i)
            .cloned()
            .flatten()
        {
            Some(stack) => {
                draw.item_stack(&stack, at, 16.0);
            }
            None => {
                draw.sprite(
                    &icon(i),
                    [0.0, 0.0, 16.0, 16.0],
                    [at[0], at[1], 16.0, 16.0],
                    None,
                );
            }
        };
        for (g, group) in GROUPS.iter().enumerate() {
            if group.vanilla.is_none()
                && open != Some(g)
                && let Some(&i) = members(g).first()
            {
                let c = anchor_cell(panel, g);
                draw.sprite("container/slot", [0.0, 0.0, 18.0, 18.0], c, None);
                slot(draw, i, [panel[0] + group.at[0], panel[1] + group.at[1]]);
            }
            if open != Some(g) {
                continue;
            }
            let placed = place(panel, gui, g);
            // The frame: a cap, the stretch behind each slot, a cap.
            let frame = placed.frame();
            let n = ((frame[2] - 2.0 * FRAME_CAP) / CELL) as usize;
            let (x, y) = (frame[0], frame[1]);
            draw.sprite(
                "trinkets:popup_left",
                [0.0, 0.0, FRAME_CAP, FRAME_H],
                [x, y, FRAME_CAP, FRAME_H],
                None,
            );
            for k in 0..n {
                let dst = [x + FRAME_CAP + k as f32 * CELL, y, CELL, FRAME_H];
                draw.sprite("trinkets:popup_mid", [0.0, 0.0, CELL, FRAME_H], dst, None);
            }
            let right = [x + frame[2] - FRAME_CAP, y, FRAME_CAP, FRAME_H];
            draw.sprite(
                "trinkets:popup_right",
                [0.0, 0.0, FRAME_CAP, FRAME_H],
                right,
                None,
            );
            let first = placed.first(g);
            if let Some((index, empty)) = group.vanilla {
                match menu.and_then(|m| m.slot(host, index)).flatten() {
                    Some(stack) => {
                        draw.item_stack(&stack, first, 16.0);
                    }
                    None => {
                        draw.sprite(
                            empty,
                            [0.0, 0.0, 16.0, 16.0],
                            [first[0], first[1], 16.0, 16.0],
                            None,
                        );
                    }
                }
                draw.fill([first[0], first[1], 16.0, 16.0], 0x80FFFFFF);
            }
            for (i, at) in placed.cells() {
                slot(draw, i, at);
                if group.vanilla.is_none() && at == first {
                    draw.fill([at[0], at[1], 16.0, 16.0], 0x80FFFFFF);
                }
            }
        }
        // The tooltip: a worn item's own, or the slot's name.
        if let Some(i) = over(panel, gui, mouse, open) {
            let lines: Vec<Text> = match worn.get(i).cloned().flatten() {
                Some(stack) => ItemResource::of(&stack)
                    .tooltip(host, false, false)
                    .unwrap_or_default()
                    .into_iter()
                    .filter_map(|e| match e {
                        TooltipElement::Text(t, _) => Some(t),
                        _ => None,
                    })
                    .collect(),
                None => vec![Text::translate(
                    format!("trinkets.slot.{}", SLOTS[i].0.replace('/', ".")),
                    vec![],
                )],
            };
            let _ = draw.gui_tooltip(&lines, mouse);
        }
    }

    /// A press on one of the open group's slots belongs to the mod: the vanilla screen under it would take it for a
    /// click outside the panel and drop the cursor stack.
    fn screen_mouse_button_pressed_pre(
        &self,
        host: &dyn ClientHost,
        event: &mut ScreenMouseButtonPressedPreEvent<'_>,
    ) -> Flow {
        let over = self.slot_under(host, event.screen);
        lock(&self.shared.presses).press(event.button, over.is_some());
        let Some(slot) = over else {
            return Flow::Continue;
        };
        if matches!(event.button, 0 | 1) {
            let worn = lock(&self.shared.view).get(slot).cloned().flatten();
            lock(&self.shared.clicks).push(Click {
                slot,
                carried: carried_seen(host),
                worn: seen(host, &worn),
            });
        }
        Flow::Cancel
    }

    /// The release of a press the mod took is the mod's as well; any other release is the screen's, wherever the
    /// pointer is.
    fn screen_mouse_button_released_pre(
        &self,
        _host: &dyn ClientHost,
        event: &mut ScreenMouseButtonReleasedPreEvent<'_>,
    ) -> Flow {
        if lock(&self.shared.presses).release(event.button) {
            Flow::Cancel
        } else {
            Flow::Continue
        }
    }

    /// TrinketItem.use: a right click with a trinket wears it in the first empty slot that takes it. The server
    /// does the wearing; the client does not predict it.
    fn right_click_item(&self, host: HostSide<'_>, event: &mut RightClickItemEvent<'_>) -> Flow {
        let HostSide::Server(host) = host else {
            return Flow::Continue;
        };
        let click = event.click;
        let Some((i, mut worn)) = wear_slot(host, click.player, click.stack) else {
            return Flow::Continue;
        };
        let Some(player) = host.player(click.player) else {
            return Flow::Continue;
        };
        let hand_slot = match click.hand {
            Hand::Main => player.selected_slot(&*host).map(|s| s as u32),
            _ => Some(40),
        };
        let Some(hand_slot) = hand_slot else {
            return Flow::Continue;
        };
        let remainder = with_count(click.stack, click.stack.count().saturating_sub(1));
        if player
            .set_inventory_slot(host, hand_slot, remainder)
            .is_err()
        {
            return Flow::Continue;
        }
        worn[i] = with_count(click.stack, 1);
        set_worn(host, click.player, &worn);
        self.shared.refresh_totem(host, click.player);
        if let Some(entity) = host.player(click.player).map(|p| p.entity()) {
            entity.play_sound(host, "minecraft:item.armor.equip_generic", 1.0, 1.0);
        }
        *event.cancellation_result = InteractionResult::Success;
        event.cancelled = true;
        Flow::Cancel
    }

    /// TrinketsApi's death drop (`dropInventory`): unless keepInventory, the worn stacks drop where the player
    /// died, vanishing-cursed ones destroyed. With keepInventory they stay worn.
    fn living_death(&self, host: &mut dyn ServerHost, event: &mut LivingDeathEvent<'_>) -> Flow {
        if event.kind != "minecraft:player" {
            return Flow::Continue;
        }
        let Some(entity) = host.entity(event.entity) else {
            return Flow::Continue;
        };
        let Some(uuid) = entity.uuid(host) else {
            return Flow::Continue;
        };
        let reader: &dyn ServerHost = &*host;
        let Some(level) = entity.level(reader) else {
            return Flow::Continue;
        };
        let keep = matches!(
            level.game_rule(reader, "minecraft:keep_inventory"),
            Ok(Some(mod_api::GameRuleValue::Bool(true)))
        );
        if keep {
            return Flow::Continue;
        }
        let Some(at) = entity.position(reader) else {
            return Flow::Continue;
        };
        let dim = host
            .player(uuid)
            .and_then(|p| p.dimension(&*host))
            .map(|d| d.to_string());
        let (Some(dim), stacks) = (dim, worn(host, uuid)) else {
            return Flow::Continue;
        };
        if stacks.iter().all(Option::is_none) {
            return Flow::Continue;
        }
        // Unknown stand-ins and every other saved entry stay as they are.
        let kept: Vec<Option<ItemStack>> = stacks
            .iter()
            .map(|s| s.clone().filter(is_unknown))
            .collect();
        set_worn(host, uuid, &kept);
        let Some(level) = host.level(&dim) else {
            return Flow::Continue;
        };
        let pos = [
            at[0].floor() as i32,
            at[1].floor() as i32,
            at[2].floor() as i32,
        ];
        for stack in stacks.into_iter().flatten().filter(|s| !is_unknown(s)) {
            if !has_vanishing_curse(&stack) {
                let _ = level.pop_resource(host, pos, stack);
            }
        }
        Flow::Continue
    }

    /// TrinketsClient's tooltip: which trinket slots take the item.
    fn item_tooltip(&self, host: &dyn ClientHost, event: &mut ItemTooltipEvent<'_>) {
        let Some(id) = event.stack.item().id(host) else {
            return;
        };
        let names: Vec<&str> = SLOTS
            .iter()
            .filter(|s| s.2.contains(&id))
            .map(|s| s.1)
            .collect();
        if let Some(line) = tooltip_line(&names) {
            let _ = event.lines.push(Text::literal(line), 0xFFAAAAAA);
        }
    }
}

impl Mod {
    /// The trinket slot the pointer is on, on the player's inventory screen.
    fn slot_under(&self, host: &dyn ClientHost, screen: &ScreenView<'_>) -> Option<usize> {
        if !player_inventory(screen) {
            return None;
        }
        let gui = gui_size(host);
        let panel = panel(host, screen);
        let open = open_group(panel, gui, screen.mouse, *lock(&self.shared.open));
        over(panel, gui, screen.mouse, open)
    }
}

#[derive(Default)]
struct Mod {
    shared: Arc<Shared>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_worn_totem_protects() {
        assert_eq!(
            first_totem(&[None, Some("minecraft:apple"), Some(TOTEM), Some(TOTEM)]),
            Some(2)
        );
        assert_eq!(first_totem(&[None, Some("minecraft:apple")]), None);
        assert_eq!(first_totem(&[]), None);
    }

    #[test]
    fn vanishing_curse_is_read_from_the_enchantments() {
        let mut enchantments = Compound::new();
        enchantments.insert("minecraft:vanishing_curse".into(), Tag::Int(1));
        let mut components = Compound::new();
        assert!(!vanishes(&components));
        components.insert("minecraft:enchantments".into(), Tag::Compound(enchantments));
        assert!(vanishes(&components));
        let mut other = Compound::new();
        other.insert(
            "minecraft:enchantments".into(),
            Tag::Compound(Compound::new()),
        );
        assert!(!vanishes(&other));
    }

    #[test]
    fn there_are_fifteen_slots() {
        assert_eq!(SLOTS.len(), 15);
    }

    #[test]
    fn every_slot_is_in_one_group() {
        let mut seen: Vec<usize> = (0..GROUPS.len())
            .flat_map(|g| members(g).iter().copied())
            .collect();
        seen.sort();
        assert_eq!(seen, (0..SLOTS.len()).collect::<Vec<_>>());
    }

    #[test]
    fn positions_alternate_right_then_left() {
        let order: Vec<i32> = (0..10).map(popup::offset).collect();
        assert_eq!(order, [0, 1, -1, 2, -2, 3, -3, 4, -4, 5]);
    }

    const WIDE: [f32; 2] = [1000.0, 600.0];

    #[test]
    fn a_group_is_one_row_over_its_vanilla_slot() {
        let panel = [100.0, 50.0, 176.0, 166.0];
        let chest = GROUPS.iter().position(|g| g.id == "chest").unwrap();
        let placed = place(panel, WIDE, chest);
        let cells: Vec<_> = placed.cells().collect();
        // Necklace right of the chest slot, cape left of it, then back and charm further out.
        let x = |n: usize| cells[n].1[0];
        assert_eq!(
            cells[0].0,
            SLOTS.iter().position(|s| s.0 == "chest/necklace").unwrap()
        );
        assert_eq!(x(0), panel[0] + 8.0 + CELL);
        assert_eq!(x(1), panel[0] + 8.0 - CELL);
        // Five positions in the frame, the vanilla slot among them.
        assert_eq!(placed.frame()[2], 5.0 * CELL + 2.0 * FRAME_CAP);
        // The pointer on the vanilla slot opens the group; it stays open over the row, not elsewhere.
        let on_slot = [panel[0] + 10.0, panel[1] + 28.0];
        assert_eq!(open_group(panel, WIDE, on_slot, None), Some(chest));
        let on_necklace = [x(0) + 3.0, panel[1] + 28.0];
        assert_eq!(open_group(panel, WIDE, on_necklace, None), None);
        assert_eq!(
            open_group(panel, WIDE, on_necklace, Some(chest)),
            Some(chest)
        );
        assert_eq!(
            over(panel, WIDE, on_necklace, Some(chest)),
            Some(cells[0].0)
        );
    }

    #[test]
    fn groups_without_a_vanilla_slot_start_on_their_first_slot() {
        let panel = [0.0, 0.0, 176.0, 166.0];
        let hand = GROUPS.iter().position(|g| g.id == "hand").unwrap();
        let cells: Vec<_> = place(panel, WIDE, hand).cells().collect();
        assert_eq!(cells[0].1, [77.0, 44.0]);
        assert_eq!(cells[1].1, [77.0 + CELL, 44.0]);
    }

    #[test]
    fn a_popup_leaving_the_screen_flips_or_is_pushed_back() {
        let chest = GROUPS.iter().position(|g| g.id == "chest").unwrap();
        let inside = |p: &popup::Placed, w: f32| {
            let f = p.frame();
            f[0] >= 0.0 && f[0] + f[2] <= w
        };
        // Panel hard against the left edge, five positions either way: pushed back in.
        let placed = place([0.0, 50.0, 176.0, 166.0], [400.0, 300.0], chest);
        assert!(inside(&placed, 400.0));
        // A screen narrower than the popup: pushed to the left edge.
        let placed = place([10.0, 50.0, 176.0, 166.0], [60.0, 300.0], chest);
        assert_eq!(placed.frame()[0], 0.0);
        // The offhand's two positions: the ring goes right of the vanilla slot, left when the right is off the screen.
        let offhand = GROUPS.iter().position(|g| g.id == "offhand").unwrap();
        let ring = |panel_x: f32| place([panel_x, 50.0, 176.0, 166.0], [400.0, 300.0], offhand);
        let (near, far) = (ring(100.0), ring(300.0));
        assert_eq!(near.cells().next().unwrap().1[0], 100.0 + 77.0 + CELL);
        assert_eq!(far.cells().next().unwrap().1[0], 300.0 + 77.0 - CELL);
        assert!(inside(&near, 400.0) && inside(&far, 400.0));
    }

    #[test]
    fn display_order_is_not_equip_order() {
        // Every slot shown once.
        let mut shown: Vec<&str> = data::DISPLAY.to_vec();
        shown.sort();
        let mut all: Vec<&str> = SLOTS.iter().map(|s| s.0).collect();
        all.sort();
        assert_eq!(shown, all);
        // The popup puts the cape next to the chest slot, ahead of the back slot ...
        let chest = GROUPS.iter().position(|g| g.id == "chest").unwrap();
        let ids: Vec<&str> = members(chest).iter().map(|&i| SLOTS[i].0).collect();
        assert_eq!(
            ids,
            ["chest/necklace", "chest/cape", "chest/back", "chest/charm"]
        );
        // ... but an item both take goes to the back slot first, as it did before the popup.
        let first = (0..SLOTS.len()).find(|&i| accepts(i, "vc_gliders:paraglider_wood"));
        assert_eq!(SLOTS[first.unwrap()].0, "chest/back");
        let equip: Vec<&str> = SLOTS
            .iter()
            .map(|s| s.0)
            .filter(|s| s.starts_with("chest/"))
            .collect();
        assert_eq!(
            equip,
            ["chest/necklace", "chest/back", "chest/cape", "chest/charm"]
        );
    }

    #[test]
    fn only_the_release_of_a_taken_press_is_taken() {
        let mut p = Presses::default();
        // A press the mod took: its release is the mod's, wherever the pointer is.
        p.press(0, true);
        assert!(p.release(0));
        // The end of a vanilla gesture is not, even over a trinket slot.
        p.press(0, false);
        assert!(!p.release(0));
        // Taken once, released once.
        p.press(1, true);
        assert!(!p.release(0));
        assert!(p.release(1));
        assert!(!p.release(1));
        // A new press of the button ends the taken one before it.
        p.press(0, true);
        p.press(0, false);
        assert!(!p.release(0));
        // Odd button numbers take nothing.
        p.press(-1, true);
        p.press(40, true);
        assert!(!p.release(-1) && !p.release(40));
    }

    #[test]
    fn slot_clicks_survive_the_wire() {
        let some = |id: &str, n| Some((id.to_owned(), n));
        let c = SlotClick {
            slot: 3,
            worn: some("minecraft:stick", 1),
            carried: some("minecraft:totem_of_undying", 64),
        };
        assert_eq!(SlotClick::decode(&c.encode()), Some(c));
        let none = SlotClick {
            slot: 0,
            worn: None,
            carried: None,
        };
        assert_eq!(SlotClick::decode(&none.encode()), Some(none));
        assert_eq!(SlotClick::decode(&[99, 0, 0]), None);
        // Cut short, or with trailing bytes.
        assert_eq!(SlotClick::decode(&[0, 0]), None);
        assert_eq!(SlotClick::decode(&[0, 3, b'a']), None);
        assert_eq!(SlotClick::decode(&[0, 0, 0, 9]), None);
    }

    #[test]
    fn backpacks_open_rather_than_wear() {
        assert!(own_use("sophisticatedbackpacks:iron_backpack"));
        assert!(!own_use("things:socks"));
    }

    #[test]
    fn the_cape_takes_an_elytra() {
        let cape = SLOTS.iter().position(|s| s.0 == "chest/cape").unwrap();
        assert!(accepts(cape, "minecraft:elytra"));
        assert!(!accepts(cape, "minecraft:stick"));
        assert!(!accepts(999, "minecraft:elytra"));
        assert!(is_trinket("minecraft:totem_of_undying"));
        assert!(!is_trinket("minecraft:stick"));
    }

    #[test]
    fn the_back_slot_takes_backpacks() {
        let back = SLOTS.iter().position(|s| s.0 == "chest/back").unwrap();
        assert!(accepts(back, "sophisticatedbackpacks:iron_backpack"));
    }

    #[test]
    fn slot_ids_are_unique() {
        for (n, s) in SLOTS.iter().enumerate() {
            assert!(SLOTS[n + 1..].iter().all(|t| t.0 != s.0), "{}", s.0);
        }
    }

    #[test]
    fn tooltips_name_the_slots() {
        assert_eq!(
            tooltip_line(&["Cape"]).as_deref(),
            Some("§7Equippable in the §9Cape§7 trinket slot")
        );
        assert_eq!(
            tooltip_line(&["Ring", "Ring", "Belt"]).as_deref(),
            Some("§7Equippable in the trinket slots: §9Ring, Belt§7")
        );
        assert_eq!(tooltip_line(&[]), None);
    }
}
