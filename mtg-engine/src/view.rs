use crate::ids::{ObjectId, PlayerId, CardId};
use crate::state::GameState;
use crate::cards::CardRegistry;
use crate::types::{ManaPool, Step, ManaCost, CardType, Keyword, CounterType, Supertype, Zone};
use serde::Serialize;


/// A player's view of the game — hidden info filtered out.
#[derive(Debug, Clone, Serialize)]
pub struct GameView {
    pub you: PlayerId,
    pub your_hand: Vec<CardView>,
    pub your_life: i32,
    pub your_mana_pool: ManaPool,
    pub your_library_size: usize,
    /// Card names in your library (you know your decklist, just not the order).
    pub your_library_cards: Vec<CardView>,
    /// Number of mulligans this player has already taken this game (London
    /// mulligan). Used by the LLM mulligan prompt so it can reason about the
    /// resulting hand size on keep vs. mull.
    pub your_mulligan_count: u32,

    pub opponents: Vec<OpponentView>,

    pub battlefield: Vec<PermanentView>,
    pub graveyards: Vec<(PlayerId, Vec<CardView>)>,
    pub stack: Vec<StackItemView>,
    /// How many entries have been put on the stack this game
    /// ([`GameState::stack_puts`](crate::state::GameState::stack_puts)). Two
    /// activations of one ability are identical stack rows; a count that
    /// moved says the second is a new one (#750).
    pub stack_puts: u64,
    /// How many of those were the viewer's opponents' — spells, abilities
    /// and triggers they control. The engine passes for a seat with nothing
    /// to respond with, so this is the one way a seat can tell the opponent
    /// cast or activated while it was not asked (#861).
    pub opponent_stack_puts: u64,
    /// True while the current combat damage step is the FIRST-STRIKE one
    /// (CR 510.4): with first/double strikers there are two damage steps,
    /// and both rendered as "Combat Damage" (issue #140).
    pub first_strike_damage_step: bool,
    pub exile: Vec<CardView>,
    /// Whether a creature has died this turn — what morbid reads (Brimstone
    /// Volley, Morkrut Banshee, Hollowhenge Scavenger). No zone shows it, and
    /// a seat that is sent no history saw it only in the one prompt after the
    /// death (#832).
    pub creature_died_this_turn: bool,
    /// Spells each player has cast this turn: a werewolf transforms at the
    /// next upkeep on this count (no spells cast; two or more by one
    /// player). Every player is listed, with 0 for none (#832).
    pub spells_cast_this_turn: Vec<(PlayerId, u32)>,
    /// The until-end-of-turn effects in force that belong to no one
    /// permanent, each said as a sentence: Moonmist's "prevent all combat
    /// damage that would be dealt this turn by creatures other than
    /// Werewolves and Wolves" (CR 615). It decides attacks, blocks and
    /// tricks for the rest of the turn, and was said once, in the recent
    /// events of the prompt after it resolved (#953).
    pub turn_effects: Vec<String>,
    /// Both faces of every double-faced card in this view, keyed by card
    /// (CR 712.4): what a Delver of Secrets transforms into, and what an
    /// Insectile Aberration was. A view showed only the face up, so the
    /// page's inspector could not say what a transform decision does (#785).
    /// A copy of a face is keyed by its own card and has no entry.
    pub double_faces: std::collections::BTreeMap<CardId, [FaceText; 2]>,
    /// The card each name stands for, keyed by name, while this seat is
    /// asked to choose a card name (Nevermore, CR 201.4): its cost, type
    /// line, P/T and rules text; and each card of the other player's hand or
    /// library that this seat is shown by the question it is asked (Night
    /// Terrors). Empty otherwise, and for the other seat.
    ///
    /// The choice offers every nonland name in the registry — 253 of them —
    /// and most are cards in no zone of the view, so nothing else the view
    /// carries can say what "Bloodcrazed Neonate" does. The terminal reads
    /// its own registry and shows the highlighted card; the page has no
    /// registry, and its 253 bare names showed nothing on hover (#846).
    pub nameable_cards: std::collections::BTreeMap<String, CardText>,

    pub step: Step,
    pub active_player: PlayerId,
    pub priority_player: Option<PlayerId>,
    pub turn_number: u32,

    /// Display-worthy log entries (Event level and above).
    pub display_log: Vec<String>,
    /// Full detailed log (all levels).
    pub full_log: Vec<String>,

    /// Names of objects referenced in pending choices (revealed cards, opponent's
    /// hand from Night Terrors, etc.) that aren't otherwise visible in the view.
    pub revealed_names: std::collections::HashMap<ObjectId, String>,
}

/// One face of a double-faced card: its name and rules text.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct FaceText {
    pub name: String,
    pub oracle_text: String,
}

/// A card as printed, with no object behind it: what a name offered by a
/// pending choice stands for (`GameView::nameable_cards`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct CardText {
    pub name: String,
    pub cost: Option<ManaCost>,
    pub supertypes: Vec<Supertype>,
    pub card_types: Vec<CardType>,
    pub subtypes: Vec<String>,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    /// The printed P/T is `*`/`*`, filled in by a characteristic-defining
    /// ability (CR 208.2); `power`/`toughness` are then not numbers to show.
    pub star_pt: bool,
    pub oracle_text: String,
}

impl CardText {
    /// The face of the registry's card that carries `name`.
    fn of(registry: &CardRegistry, name: &str) -> Option<Self> {
        let data = registry.face_data_by_name(name)?;
        let star_pt = registry.get_id_by_name(name)
            .and_then(|id| registry.get(id))
            .is_some_and(crate::cards::CardBehavior::prints_star_pt);
        Some(CardText {
            name: data.name,
            cost: data.cost,
            supertypes: data.supertypes,
            card_types: data.card_types,
            subtypes: data.subtypes,
            power: data.power,
            toughness: data.toughness,
            star_pt,
            oracle_text: data.oracle_text,
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CardView {
    pub object_id: ObjectId,
    pub card_id: CardId,
    pub name: String,
    pub cost: Option<ManaCost>,
    /// The printed supertypes (CR 205.4): `Legendary`, `Basic`. A card's
    /// type line starts with these, and no view carried them (issue #333).
    pub supertypes: Vec<Supertype>,
    pub card_types: Vec<CardType>,

    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub oracle_text: String,
    pub owner: PlayerId,
    /// Every flashback cost this card carries right now, granted ones first
    /// and the printed one last — the order the action generator offers them
    /// in (`engine/legal/casting.rs`). Empty for a card with no flashback.
    ///
    /// CR 113.2c: a card can have several instances of flashback at once — a
    /// granted one (Past in Flames, Snapcaster Mage) alongside its printed one
    /// — and the player may pay ANY of them. A single `Option` could only ever
    /// be the printed cost, so the LLM prompt's "Flashback available:" section
    /// named a cost the row it offered did not charge (issue #611).
    pub flashback_costs: Vec<ManaCost>,
}

/// What an attacking creature is attacking (CR 508.1a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum AttackTarget {
    Player(PlayerId),
    Planeswalker(ObjectId),
    /// The planeswalker it was sent at is no longer in combat: "It continues
    /// to be an attacking creature, although it is not attacking any player,
    /// planeswalker, or battle. It may be blocked. If it is unblocked, it
    /// will deal no combat damage." (CR 506.4c)
    Nothing,
}

#[derive(Debug, Clone, Serialize)]
pub struct PermanentView {
    pub object_id: ObjectId,
    pub card_id: CardId,
    pub name: String,
    /// The permanent's live supertypes (CR 205.4): the active face's, plus
    /// `Legendary` for a copy of a legend (CR 707.2 copies the supertypes).
    /// `Legendary` is what arms the legend rule (CR 704.5j), and the view
    /// never carried it, so no pane could warn a player before the prompt
    /// that takes one of two same-named legends away (issue #333).
    pub supertypes: Vec<Supertype>,
    pub card_types: Vec<CardType>,

    pub controller: PlayerId,
    pub owner: PlayerId,
    pub tapped: bool,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub effective_power: Option<i32>,
    pub effective_toughness: Option<i32>,
    pub damage_marked: u32,
    /// What has dealt this permanent damage this turn, each once, in the
    /// order it was dealt (the object's `damaged_by`). Abattoir Ghoul's
    /// trigger reads it when the creature dies, so it decides a removal
    /// spell for the rest of the turn; no surface could say it after the
    /// damage line left the recent events (issue #932).
    pub damaged_by: Vec<ObjectId>,
    /// It was declared as an attacker this turn (CR 508.1;
    /// `GameState::attacked_this_turn`). Homicidal Brute's end-step "if this
    /// creature didn't attack this turn" reads it, and an untapped Brute
    /// read the same in every prompt whether it had attacked or not (#954).
    pub attacked_this_turn: bool,
    /// An "activate only once each turn" ability of it, or a loyalty
    /// ability (CR 606.3), has been activated this turn: Darkthicket Wolf's
    /// pump is spent. The menu stops offering it, and nothing said why
    /// (#954).
    pub once_per_turn_used: bool,
    /// Regeneration shields waiting to be spent (CR 701.19a). Public
    /// information that decides whether removal is worth casting and whether
    /// an attack trades, and no surface could read it — the field existed on
    /// the object and stopped there (issue #468).
    pub regeneration_shields: u32,
    /// Whether summoning sickness is stopping this permanent doing anything
    /// (CR 302.6) — `GameState::has_summoning_sickness`, not the raw
    /// "entered this turn" flag.
    ///
    /// The raw flag is set on every permanent that entered this turn, and
    /// three surfaces in a row read it as "can't attack": the CLI said `[S]`
    /// on a planeswalker that had just resolved (#221) and on a hasty
    /// creature that was attacking (#139), the page painted the sickness
    /// badge on an attacking Manor Skeleton and listed `Haste` and
    /// `Summoning sick` as two facts about it (#604), and the LLM seat was
    /// handed `haste [S]` in a row whose own legend defines `[S]` as "can't
    /// attack" (#605). The CLI's fix was a helper inside `cli.rs`, which is
    /// why the other two never got it.
    ///
    /// So the view answers the question rather than handing out the fact:
    /// there is one definition, in the engine, next to the gate that
    /// enforces it.
    pub affected_by_summoning_sickness: bool,
    pub attached_to: Option<ObjectId>,
    /// The player this Aura enchants (Curses, CR 702.5d). A Curse's entire
    /// identity is whom it curses, and the display had nowhere to read it —
    /// two curses on opposite players rendered identically (issue #81).
    pub attached_to_player: Option<PlayerId>,
    pub keywords: Vec<Keyword>,
    /// The permanent's colors (CR 105.2), read through `colors_of` so a face
    /// with no mana cost is the color of its indicator (CR 204.2) and not
    /// colorless. Nothing carried it, and intimidate (CR 702.13b) is decided
    /// entirely by it (issue #357).
    pub colors: Vec<crate::types::Color>,
    /// The permanent's live subtypes (CR 205.3): the active face's, plus
    /// anything an effect granted — Olivia Voldaren's "becomes a Vampire",
    /// Grimoire of the Dead's "Zombie". Every "as long as ... is a Human"
    /// card in the set turns on this, and no pane could read it (issue #297).
    pub subtypes: Vec<String>,
    /// The active face's PRINTED power and toughness (CR 208.1) — what the
    /// card says, before any effect. `power`/`toughness` are the object's own
    /// fields, which for a transformed DFC are still the front face's and for
    /// a `*/*` creature are a sentinel (issues #240, #267).
    pub printed_power: Option<i32>,
    pub printed_toughness: Option<i32>,
    /// True when the printed P/T is `*`/`*` and a characteristic-defining
    /// ability fills it in (CR 208.2, 604.3).
    pub star_pt: bool,
    /// CR 111.1: a token is not a card. Anything counting cards has to know
    /// — the deck browser counted tokens into its header and then could not
    /// list them, so the total disagreed with the rows (issue #241).
    pub is_token: bool,
    /// CR 707.2: this permanent is a copy of another object's copiable
    /// values rather than its own printed self — an Evil Twin clone, a
    /// Cackling Counterpart token.
    ///
    /// A token copy was marked `[tok]` and a NON-token copy was marked
    /// nowhere at all, so a clone and the creature it copied rendered as one
    /// byte-identical row, which the battlefield pane then counted together
    /// as `2x` — a positive claim that two different permanents are the same
    /// one (issue #557). The two differ in what they can do: an Evil Twin
    /// clone has an ability the original does not and can never transform
    /// (CR 701.27d), whatever face it is showing.
    ///
    /// `granted_abilities` is not this question. A copy effect with no
    /// "except it has ..." clause grants nothing, and since #554 a token
    /// copy of a clone carries the clone's granted ability too.
    pub is_copy: bool,
    /// What this creature is attacking, if it is (CR 506.3a). "Attacking" is
    /// public state that decides how the defender blocks, and the only thing
    /// the panes showed for it was `[T]` — the same mark a creature gets for
    /// being tapped for mana (issue #245).
    pub attacking: Option<AttackTarget>,
    /// The attackers this creature is blocking (CR 509.1a).
    pub blocking: Vec<ObjectId>,
    /// Whether this is a blocking creature (CR 509.1g). It stays true when
    /// every attacker it blocked has left combat: it is then blocking
    /// nothing and deals no combat damage (CR 510.1d), a fact `blocking`,
    /// which lists only the attackers still there, cannot say — every
    /// surface dropped its blocker mark the moment the attacker died
    /// (#983, the blocker side of #725's `blocked`).
    pub is_blocking: bool,
    /// The creatures blocking this attacker.
    pub blocked_by: Vec<ObjectId>,
    /// Whether this attacker is blocked (CR 509.1h). It stays blocked when
    /// every creature blocking it has left combat, and then deals no combat
    /// damage unless it has trample (CR 510.1c, 702.19d) — a fact
    /// `blocked_by`, which lists only the blockers still there, cannot say:
    /// every surface showed such an attacker as plainly attacking, and the
    /// damage never came (#725).
    pub blocked: bool,
    /// Protections in force, described (CR 702.16). Not a keyword, so it
    /// cannot ride in `keywords`, and a timed one (Spare from Evil) is
    /// invisible without it (issue #243).
    pub protections: Vec<String>,
    /// What this permanent may not do, or must: "can't attack", "can't be
    /// blocked except by two or more creatures", "attacks each combat if
    /// able", described.
    ///
    /// The sibling of `protections`, missing for the same reason and with
    /// the same consequence. A Bonds of Faith on a non-Human removes the
    /// creature from the legal attacker and blocker sets, which is correct
    /// (CR 508.1a, 509.1b) and is why nothing reports it: with no eligible
    /// attackers the declare-attackers prompt is skipped entirely, so a 2/2
    /// with no marks on it silently stops being able to attack and the
    /// inspector agrees it is fine (issue #504).
    pub restrictions: Vec<String>,
    /// Oracle text of the card (from the registry). Used by display code to
    /// surface short effect summaries for attached auras/equipment.
    pub oracle_text: String,
    /// Abilities the permanent has that `oracle_text` does not print,
    /// because a copy effect added them — CR 707.9a's "except it has ...".
    ///
    /// A permanent that entered as a copy shows the copied card's text, and
    /// that text is the copied card's alone. An Evil Twin clone had its
    /// granted destroy ability offered in the action menu and absent from
    /// its own card text, so two permanents with the same name, the same
    /// P/T and different ability sets read identically (issue #501). The
    /// engine decides what the permanent has; this is that answer, not the
    /// face's.
    pub granted_abilities: Vec<String>,
    /// Counters on the permanent (+1/+1, -1/-1, loyalty, etc). Exposed so
    /// the LLM prompt can render counter state alongside effective P/T.
    pub counters: std::collections::HashMap<CounterType, u32>,
    /// Loyalty abilities as (ability_index, "+1: Each player discards a
    /// card."). Exposed so ability menus can NAME the ability a player is
    /// choosing — an index alone made two abilities on one walker render
    /// identically (#61). Empty for non-planeswalkers.
    pub loyalty_abilities: Vec<(usize, String)>,
    /// Mana abilities as (ability_index, "Add {W}"). Exposed so the menu can
    /// NAME the mana an entry produces — a dual land rendered as two
    /// byte-identical "Tap ... for mana" rows, a filter land as six (#118).
    pub mana_abilities: Vec<(usize, String)>,
    /// The card name this permanent chose as it entered (Nevermore's ban,
    /// CR 201.4). Public information that had no way onto the screen: the
    /// battlefield row was just "Nevermore", and the only symptom of the
    /// ban was a spell silently missing from the cast menu (issue #130).
    pub named_card: Option<String>,
}

impl GameView {
    /// What the `ability_index`th mana ability of `object_id` produces, as
    /// the view already computed it: `"Add {R}"`.
    ///
    /// The engine offers one action per `(object, ability_index)`, so a
    /// permanent with more than one mana ability produces several actions
    /// that differ only in this string. A surface that drops it renders
    /// them as byte-identical rows that are not the same action: a dual
    /// land as two, a filter land as six, with no way to choose a colour.
    /// The CLI was fixed for that (#118) and the LLM prompt was not, so a
    /// seat told by its own rules text to "override the auto-tap to
    /// preserve a specific land" was choosing between rows it could not
    /// tell apart — 10 of 19 actions in one measured prompt were five
    /// identical pairs (issue #460). One lookup, so a third surface cannot
    /// miss it either.
    #[must_use]
    pub fn mana_ability_description(&self, object_id: ObjectId, ability_index: usize) -> Option<&str> {
        self.battlefield.iter()
            .find(|p| p.object_id == object_id)?
            .mana_abilities.iter()
            .find(|(i, _)| *i == ability_index)
            .map(|(_, d)| d.as_str())
    }

    /// The text of one loyalty ability, by the index the action carries.
    ///
    /// Both seats' action tables name the ability through this rather than
    /// printing the index: `+1: Each player discards a card` and `-6:
    /// Separate all permanents target player controls into two piles` are
    /// otherwise two rows differing only in a number nothing on the screen
    /// explains, and a loyalty ability cannot be taken back or retried that
    /// turn (CR 606.3). The CLI has named them since #61; the LLM seat had
    /// its own table with no arm for the variant at all (#494).
    pub fn loyalty_ability_description(&self, object_id: ObjectId, ability_index: usize) -> Option<&str> {
        self.battlefield.iter()
            .find(|p| p.object_id == object_id)?
            .loyalty_abilities.iter()
            .find(|(i, _)| *i == ability_index)
            .map(|(_, d)| d.as_str())
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct StackItemView {
    pub object_id: ObjectId,
    pub card_id: CardId,
    pub name: String,
    /// The permanent or card this entry is on the stack FOR: the spell
    /// itself, or the source of the ability. `None` only where the engine
    /// cannot say.
    ///
    /// `object_id` is the stack object's own id and is `ObjectId(0)` for a
    /// trigger, which is not an object — so the stack was the one public
    /// zone (CR 400.2, and CR 405.1 makes it public in full) that could not
    /// name what it was showing. Five simultaneous triggers from five
    /// same-named permanents were five byte-identical rows, on a board where
    /// exactly one of them would do anything, while the ordering prompt one
    /// keystroke earlier told all five apart by id (#116) and the log after
    /// the fact did too (#326). Issue #555.
    pub source_id: Option<ObjectId>,
    pub controller: PlayerId,
    pub targets: Vec<crate::actions::Target>,
    /// The announced value of X (CR 601.2b), for a spell or ability that has
    /// one. The stack is a public zone (CR 400.2) and X is announced as the
    /// spell is cast, so both seats are entitled to it — and without it here
    /// no view could show it, so a Devil's Play for 12 and one for 0 were
    /// character-for-character identical on screen (issue #259).
    pub x_value: Option<u32>,
    /// A spell's characteristics, which are public on the stack (CR 400.2,
    /// CR 405.1) as they are in hand: mana cost, type line, P/T. `None` and
    /// empty for an ability, which has none (CR 405.4).
    pub cost: Option<ManaCost>,
    pub supertypes: Vec<Supertype>,
    pub card_types: Vec<CardType>,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    /// The rules text this entry does what it does by: the spell's own, or
    /// for an ability the text of the card it is printed on (for a granted
    /// ability, the Aura or Equipment that grants it). The stack entry was
    /// the one public object the page could not read: hovering the
    /// opponent's Doom Blade showed its name and "In stack", and nothing
    /// that said what it would do — at exactly the moment the player decides
    /// whether to respond (issue #646).
    pub oracle_text: String,
    /// This is the spell or ability resolving now: it has left `state.stack`
    /// but is still on the stack until it finishes (CR 608.2n), and it is
    /// asking a question of its resolution, or it ended the game part-way
    /// (CR 104.1). It used to be in no zone of the view at all — the STACK
    /// pane read "(empty)" over Night Terrors' own question, and the card a
    /// game was won with was missing from the final board (#766); a
    /// triggered or activated ability asking (Mentor of the Meek's "pay
    /// {1}?") stayed that way after the spell's fix (#833). Always the first
    /// entry when present.
    pub resolving: bool,
}

/// The rules text of the card an ability on the stack is printed on.
fn ability_text(registry: &CardRegistry, behavior: CardId) -> String {
    registry.card_data(behavior).map(|d| d.oracle_text).unwrap_or_default()
}

/// The oracle text of the face an ability on the stack belongs to: the
/// back face's when it came from the back (CR 712.6), whichever face is up
/// now. The front's text for every item read Nightfall Predator's fight
/// as Daybreak Ranger's flying ping, and Homicidal Brute's end-step
/// trigger as Civilized Scholar's loot (#989).
fn face_ability_text(registry: &CardRegistry, behavior: CardId, back: bool) -> String {
    if back {
        if let Some(d) = registry.get(behavior).and_then(crate::cards::CardBehavior::back_face_data) {
            return d.oracle_text;
        }
    }
    ability_text(registry, behavior)
}

/// Whether an activated ability came from its card's back face: the name
/// its source went on the stack under (CR 113.7a, #980) is the back face's.
/// An ability an Aura or Equipment grants is named after the creature, so
/// it reads as its grantor's front.
fn ability_from_back_face(state: &GameState, entry: &crate::state::StackEntry, behavior: CardId,
                          registry: &CardRegistry) -> bool {
    let back = registry.get(behavior).and_then(crate::cards::CardBehavior::back_face_data);
    back.is_some_and(|b| state.ability_source_name(entry, registry).is_some_and(|n| n == b.name))
}

#[derive(Debug, Clone, Serialize)]
pub struct OpponentView {
    pub id: PlayerId,
    pub life: i32,
    pub hand_size: usize,
    pub library_size: usize,
    pub mana_pool: ManaPool,
    /// Number of London mulligans this opponent has taken so far. Used by
    /// the pre-game mulligan prompt so the deciding player knows the
    /// opponent's mull count.
    pub mulligan_count: u32,
}

impl GameView {
    /// Build a view of the game state for a specific player.
    #[must_use]
    pub fn for_player(state: &GameState, player: PlayerId, registry: &CardRegistry) -> Self {
        let player_state = state.get_player(player);

        // Your hand: you can see all cards.
        let your_hand: Vec<CardView> = state.objects_in_zone(Zone::Hand, player)
            .iter()
            .map(|obj| card_view(state, obj, registry))
            .collect();

        // Your library cards (you know what's in your deck, not the order):
        // listed by name, not as they lie, which would say what is drawn
        // next (CR 401.2).
        let mut your_library_cards: Vec<CardView> = player_state.library_order.iter()
            .filter_map(|&obj_id| state.get_object(obj_id))
            .map(|obj| card_view(state, obj, registry))
            .collect();
        your_library_cards.sort_by(|a, b| a.name.cmp(&b.name).then(a.object_id.cmp(&b.object_id)));

        // Opponents.
        let opponents = state.players.iter()
            .filter(|p| p.id != player)
            .map(|p| OpponentView {
                id: p.id,
                life: p.life,
                hand_size: state.cards_in_hand(p.id).len(),
                library_size: p.library_order.len(),
                mana_pool: p.mana_pool.clone(),
                mulligan_count: p.mulligan_count,
            })
            .collect();

        // Battlefield: all permanents are visible.
        let all_keywords = [
            Keyword::Flying, Keyword::FirstStrike, Keyword::DoubleStrike,
            Keyword::Trample, Keyword::Deathtouch, Keyword::Lifelink,
            Keyword::Vigilance, Keyword::Flash, Keyword::Reach,
            Keyword::Haste, Keyword::Defender, Keyword::Hexproof,
            Keyword::Intimidate, Keyword::Menace, Keyword::Indestructible,
        ];
        let battlefield: Vec<PermanentView> = state.all_objects_in_zone(Zone::Battlefield)
            .iter()
            .map(|obj| {
                // One scan for the fifteen, not fifteen scans. Each one
                // walked every object in the game looking for a grant, so a
                // view of a 1,000-permanent board made sixteen million such
                // passes and took three seconds (#565).
                let keywords: Vec<Keyword> = state.keywords_among(obj.id, &all_keywords, registry);
                // For transformed DFCs, show the back-face name and card types
                // so the display matches the active face. Without this, a
                // transformed Villagers of Estwald shows as "Villagers of
                // Estwald 4/6" (front name, back P/T), misleading the LLM.
                let face_data = if obj.is_transformed {
                    registry.get(obj.card_id).and_then(super::cards::CardBehavior::back_face_data)
                } else {
                    registry.card_data(obj.card_id)
                };
                let mut supertypes: Vec<Supertype> = face_data.as_ref()
                    .map(|d| d.supertypes.clone())
                    .unwrap_or_default();
                if state.is_legendary(obj.id, registry) && !supertypes.contains(&Supertype::Legendary) {
                    supertypes.push(Supertype::Legendary);
                }
                PermanentView {
                    object_id: obj.id,
                    card_id: obj.card_id,
                    name: face_data.as_ref()
                        .map_or_else(|| obj.name.clone(), |d| d.name.clone()),
                    supertypes,
                    card_types: face_data.as_ref()
                        .map_or_else(|| obj.card_types.clone(), |d| d.card_types.clone()),

                    colors: state.colors_of(obj.id, registry),
                    controller: obj.controller,
                    owner: obj.owner,
                    tapped: obj.tapped,
                    power: obj.power,
                    toughness: obj.toughness,
                    effective_power: state.effective_power(obj.id, registry),
                    effective_toughness: state.effective_toughness(obj.id, registry),
                    damage_marked: obj.damage_marked,
                    damaged_by: obj.damaged_by.clone(),
                    attacked_this_turn: state.attacked_this_turn(obj.id),
                    once_per_turn_used: !obj.abilities_activated_this_turn.is_empty(),
                    regeneration_shields: obj.regeneration_shields,
                    affected_by_summoning_sickness:
                        state.has_summoning_sickness(obj.id, registry),
                    attached_to: obj.attached_to,
                    attached_to_player: obj.attached_to_player,
                    keywords,
                    subtypes: state.subtypes_of(obj.id, registry),
                    printed_power: face_data.as_ref().and_then(|d| d.power),
                    printed_toughness: face_data.as_ref().and_then(|d| d.toughness),
                    // #267 routed this through `prints_star_pt` for CARDS
                    // whose P/T is a characteristic-defining ability. A token
                    // has no registry behaviour, so the one permanent in the
                    // set whose P/T-defining ability was granted by the
                    // effect that created it — Gutter Grime's Ooze — was
                    // missed by that fix and showed no printed P/T at all
                    // (issue #505).
                    star_pt: registry.get(obj.card_id)
                        .is_some_and(super::cards::CardBehavior::prints_star_pt)
                        || state.token_pt_source(obj.id).is_some(),
                    is_token: obj.is_token,
                    attacking: state.combat.as_ref().and_then(|c| {
                        c.attackers.get(&obj.id).map(|defender| {
                            match crate::combat::attacked_by(state, c, obj.id, *defender) {
                                Some(crate::events::DamageTarget::Player(p)) => AttackTarget::Player(p),
                                Some(crate::events::DamageTarget::Object(w)) => AttackTarget::Planeswalker(w),
                                None => AttackTarget::Nothing,
                            }
                        })
                    }),
                    blocking: state.combat.as_ref().map_or_else(Vec::new, |c| {
                        c.blocker_assignments.iter()
                            .filter(|(_, blockers)| blockers.contains(&obj.id))
                            .map(|(attacker, _)| *attacker)
                            .collect()
                    }),
                    is_blocking: state.combat.as_ref().is_some_and(|c| c.is_blocking(obj.id)),
                    blocked_by: state.combat.as_ref()
                        .and_then(|c| c.blocker_assignments.get(&obj.id).cloned())
                        .unwrap_or_default(),
                    blocked: state.combat.as_ref()
                        .is_some_and(|c| c.blocked_attackers.contains(&obj.id)),
                    protections: state.protections_of(obj.id, registry),
                    restrictions: state.restrictions_of(obj.id, registry),
                    // A token has no card face, so this is empty for one —
                    // except where the effect that created it gave it an
                    // ability of its own (CR 604.3), which is the token's own
                    // card text and the only account of where its size comes
                    // from (issue #505).
                    oracle_text: face_data.as_ref()
                        .map(|d| d.oracle_text.clone())
                        .or_else(|| state.token_pt_source(obj.id)
                            .and_then(|src| state.get_object(src))
                            .and_then(|src| registry.get(src.card_id))
                            .and_then(super::cards::CardBehavior::token_pt_text))
                        .unwrap_or_default(),
                    // A card that is a copy remembers what it is printed as,
                    // or has the ability the copy effect gave it (an Evil
                    // Twin that copies a printed Evil Twin); a token copy is
                    // built from a card and an ordinary token is built from
                    // nothing (`CardId(0)`).
                    is_copy: if obj.is_token {
                        obj.card_id != crate::ids::CardId(0) || obj.copied_ability.is_some()
                    } else {
                        obj.printed_as.is_some() || obj.copied_ability.is_some()
                    },
                    granted_abilities: obj.copied_ability
                        .and_then(|g| registry.get(g))
                        .map(|b| b.activated_abilities(state, obj.id, registry).into_iter()
                            .map(|ab| ab.description)
                            .collect())
                        .unwrap_or_default(),
                    // The view keeps a HashMap; the state's is ordered now
                    // (issue #199), and this is the one boundary between them.
                    counters: obj.counters.iter().map(|(k, v)| (*k, *v)).collect(),
                    named_card: obj.instance_continuous_effects.as_ref().and_then(|effs| {
                        effs.iter().find_map(|e| match e {
                            crate::types::ContinuousEffect::PreventCastingNamed { name } =>
                                Some(name.clone()),
                            _ => None,
                        })
                    }),
                    mana_abilities: registry.get(obj.card_id)
                        .map(|b| b.mana_abilities(state, obj.id).iter()
                            .map(|ab| (ab.ability_index, ab.description.clone()))
                            .collect())
                        .unwrap_or_default(),
                    loyalty_abilities: registry.get(obj.card_id)
                        .map(|b| b.loyalty_abilities(state, obj.id).iter().map(|ab| {
                            let sign = if ab.loyalty_change > 0 {
                                format!("+{}", ab.loyalty_change)
                            } else {
                                ab.loyalty_change.to_string()
                            };
                            // Most descriptions already lead with their cost
                            // ("+1: Each player discards a card."); only add
                            // the sign when the card's text doesn't carry it.
                            let d = ab.description.trim();
                            let label = if d.starts_with(&sign) {
                                d.to_string()
                            } else {
                                format!("{sign}: {d}")
                            };
                            (ab.ability_index, label)
                        }).collect())
                        .unwrap_or_default(),
                }
            })
            .collect();

        // Graveyards: public zones, all visible.
        let graveyards: Vec<(PlayerId, Vec<CardView>)> = state.players.iter()
            .map(|p| {
                let cards = state.objects_in_zone(Zone::Graveyard, p.id)
                    .iter()
                    .map(|obj| card_view(state, obj, registry))
                    .collect();
                (p.id, cards)
            })
            .collect();

        // Stack.
        let spell_item = |obj_id: ObjectId, resolving: bool| {
            let obj = state.get_object(obj_id)?;
            let card = card_view(state, obj, registry);
            Some(StackItemView {
                object_id: obj.id,
                card_id: obj.card_id,
                name: card.name,
                source_id: Some(obj.id),
                controller: obj.controller,
                targets: obj.targets.clone(),
                x_value: obj.x_value,
                cost: card.cost,
                supertypes: card.supertypes,
                card_types: card.card_types,
                power: card.power,
                toughness: card.toughness,
                oracle_text: card.oracle_text,
                resolving,
            })
        };
        // Any other entry: a triggered or an activated ability.
        let entry_item = |entry: &crate::state::StackEntry, resolving: bool| {
            match entry {
                crate::state::StackEntry::Spell(obj_id) => spell_item(*obj_id, resolving),
                crate::state::StackEntry::Trigger(trigger) => {
                    Some(StackItemView {
                        object_id: ObjectId(0), // a trigger is not an object
                        card_id: CardId(0),
                        name: trigger.display_name_with_state(registry, Some(state)),
                        // ... but it has one, and every other screen
                        // names it by id (#555).
                        source_id: Some(trigger.source_object()),
                        controller: trigger.controller(),
                        // CR 603.3d: a trigger's targets are chosen as it
                        // goes on the stack and are public — the panel
                        // never showed them (issue #134).
                        targets: trigger.chosen_targets().to_vec(),
                        // A triggered ability announces no X.
                        x_value: None,
                        cost: None,
                        supertypes: Vec::new(),
                        card_types: Vec::new(),
                        power: None,
                        toughness: None,
                        oracle_text: face_ability_text(registry, trigger.behavior_card_id(),
                            trigger.source.from_back_face),
                        resolving,
                    })
                }
                entry @ crate::state::StackEntry::Ability { source_id, behavior_card_id, activator, targets, x_value, .. } => {
                    Some(StackItemView {
                        object_id: *source_id,
                        card_id: *behavior_card_id,
                        // CR 113.7a: the ability's source is the object
                        // that has it, and that is what the id beside the
                        // name says and what the log calls it. Naming a
                        // granted ability after its Aura or Equipment put
                        // the grantor's name beside the creature's id —
                        // "Skeletal Grimace ability (#47)" with #47 the
                        // Priest (issue #632). The grantor's name is only
                        // the fallback for a source that no longer exists.
                        // Named as it went on the stack: the card a source
                        // killed by its own cost has become shows its front
                        // face (CR 113.7a, #980).
                        name: {
                            let source = state.ability_source_name(entry, registry)
                                .unwrap_or_default();
                            if source.is_empty() {
                                registry.card_data(*behavior_card_id)
                                    .map_or_else(|| "Ability".into(), |d| format!("{} ability", d.name))
                            } else {
                                format!("{source} ability")
                            }
                        },
                        source_id: Some(*source_id),
                        controller: *activator,
                        targets: targets.clone(),
                        x_value: *x_value,
                        cost: None,
                        supertypes: Vec::new(),
                        card_types: Vec::new(),
                        power: None,
                        toughness: None,
                        oracle_text: face_ability_text(registry, *behavior_card_id,
                            ability_from_back_face(state, entry, *behavior_card_id, registry)),
                        resolving,
                    })
                }
            }
        };
        // What is resolving now is still on the stack (CR 608.2n), above
        // everything waiting under it, while it asks its question: a spell
        // (#766), or a triggered or activated ability (#833).
        let resolving_spell = state.resolving_spell
            .filter(|id| state.get_object(*id).is_some_and(|o| o.zone == Zone::Stack))
            .and_then(|id| spell_item(id, true));
        let resolving_ability = state.resolving_ability.as_ref()
            .and_then(|entry| entry_item(entry, true));
        let stack: Vec<StackItemView> = resolving_spell.into_iter()
            .chain(resolving_ability)
            .chain(state.stack.iter()
                .rev() // top of stack first
                .filter_map(|entry| entry_item(entry, false)))
            .collect();

        // Exile.
        let exile: Vec<CardView> = state.all_objects_in_zone(Zone::Exile)
            .iter()
            .map(|obj| card_view(state, obj, registry))
            .collect();

        // Collect names of objects referenced in pending resolution choices
        // that might not be in any visible zone (e.g. opponent's hand, library),
        // for the player asked alone: the hand a discard is chosen from, the
        // top card looked at, the library searched are theirs to see, and
        // the other seat is sent this view too (CR 402.3, 701.20e, 701.23).
        let mut revealed_names = std::collections::HashMap::new();
        let mut shown: Vec<CardId> = Vec::new();
        if let Some(ref awaiting) = state.awaiting_action {
            let ids_to_resolve: Vec<ObjectId> = match awaiting {
                crate::state::AwaitingAction::ResolutionChoice { player: asked, choice, .. } if *asked == player => {
                    use crate::state::ResolutionChoiceKind;
                    match choice {
                        ResolutionChoiceKind::ChooseTarget { options, .. } => {
                            options.iter().filter_map(|t| match t {
                                crate::actions::Target::Object(id) => Some(*id),
                                crate::actions::Target::Player(_) => None,
                                // CR 608.2b: a target that stopped being legal is skipped.
                                crate::actions::Target::Illegal => None,
                            }).collect()
                        }
                        ResolutionChoiceKind::ChooseCardFromHand { cards, .. } => cards.clone(),
                        ResolutionChoiceKind::ChooseFromLookedAt { looked_at, .. } => looked_at.clone(),
                        ResolutionChoiceKind::ChooseFromLibrary { options, .. } => options.clone(),
                        _ => vec![],
                    }
                }
                _ => vec![],
            };
            for id in ids_to_resolve {
                if let Some(obj) = state.get_object(id) {
                    let name = registry.card_data(obj.card_id)
                        .map_or_else(|| obj.name.clone(), |d| d.name.clone());
                    revealed_names.insert(id, name);
                    if matches!(obj.zone, Zone::Hand | Zone::Library) && obj.owner != player {
                        shown.push(obj.card_id);
                    }
                }
            }
        }

        // Both faces of every double-faced card the seat can see (#785), those
        // it is shown by the question it is asked among them: a player who may
        // look at a double-faced card may look at both its sides (CR 712.4),
        // in the hand Night Terrors has revealed as much as anywhere.
        let mut double_faces = std::collections::BTreeMap::new();
        {
            let visible = your_hand.iter().map(|c: &CardView| c.card_id)
                .chain(your_library_cards.iter().map(|c: &CardView| c.card_id))
                .chain(battlefield.iter().map(|p: &PermanentView| p.card_id))
                .chain(graveyards.iter().flat_map(|(_, cs): &(PlayerId, Vec<CardView>)| cs.iter().map(|c| c.card_id)))
                .chain(exile.iter().map(|c: &CardView| c.card_id))
                // A spell on the stack is a card; a trigger is not and has
                // no card of its own (`CardId(0)`).
                .chain(stack.iter().map(|s: &StackItemView| s.card_id).filter(|id| *id != CardId(0)))
                .chain(shown.iter().copied());
            for card_id in visible {
                if double_faces.contains_key(&card_id) { continue; }
                let back = registry.get(card_id).and_then(crate::cards::CardBehavior::back_face_data);
                if let (Some(front), Some(back)) = (registry.card_data(card_id), back) {
                    double_faces.insert(card_id, [
                        FaceText { name: front.name, oracle_text: front.oracle_text },
                        FaceText { name: back.name, oracle_text: back.oracle_text },
                    ]);
                }
            }
        }

        // What each name a card-name choice offers stands for, for the seat
        // choosing (#846), and what each card it is shown is that is in no
        // zone it sees: to reveal a card is to show the card (CR 701.20a).
        let mut nameable_cards: std::collections::BTreeMap<String, CardText> = shown.iter()
            .filter_map(|&id| registry.card_data(id))
            .filter_map(|data| CardText::of(registry, &data.name).map(|text| (data.name, text)))
            .collect();
        if let Some(crate::state::AwaitingAction::ResolutionChoice {
            player: asked,
            choice: crate::state::ResolutionChoiceKind::ChooseCardName { options, .. },
            ..
        }) = &state.awaiting_action {
            if *asked == player {
                nameable_cards.extend(options.iter()
                    .filter_map(|name| CardText::of(registry, name).map(|text| (name.clone(), text))));
            }
        }

        GameView {
            you: player,
            your_hand,
            your_life: player_state.life,
            your_mana_pool: player_state.mana_pool.clone(),
            your_library_size: player_state.library_order.len(),
            your_library_cards,
            your_mulligan_count: player_state.mulligan_count,
            opponents,
            battlefield,
            graveyards,
            stack,
            exile,
            stack_puts: state.stack_puts,
            opponent_stack_puts: state.stack_puts_by.iter().enumerate()
                .filter(|(p, _)| *p != usize::from(player.0))
                .map(|(_, n)| n).sum(),
            double_faces,
            nameable_cards,
            creature_died_this_turn: state.creature_died_this_turn,
            spells_cast_this_turn: state.players.iter()
                .map(|p| (p.id, state.num_spells_cast_this_turn.get(&p.id).copied().unwrap_or(0)))
                .collect(),
            turn_effects: turn_effects(state),
            step: state.step,
            first_strike_damage_step: state.step == crate::types::Step::CombatDamage
                && state.combat_damage_step_pending,
            active_player: state.active_player,
            priority_player: state.priority_player,
            turn_number: state.turn_number,
            display_log: state.game_log.iter()
                .filter(|e| e.level >= crate::state::LogLevel::Info)
                .map(|e| e.message.clone())
                .collect(),
            // Private entries are one player's hidden information and the
            // view is handed to both seats — they stay out of even the
            // full log (issue #119).
            full_log: state.game_log.iter()
                .filter(|e| e.level > crate::state::LogLevel::Private)
                .map(|e| e.message.clone())
                .collect(),
            revealed_names,
        }
    }
}

/// [`GameView::turn_effects`]. Exhaustive, as `until_eot_object_target` is:
/// a new kind of until-end-of-turn effect is placed here, on a permanent's
/// own row, or on the card it is about.
fn turn_effects(state: &GameState) -> Vec<String> {
    use crate::state::TemporaryEffect;
    let mut out: Vec<String> = state.until_end_of_turn.iter().filter_map(|e| match e {
        TemporaryEffect::PreventCombatDamageExcept { filter, source_name } => {
            let source = if source_name.is_empty() { "an effect" } else { source_name.as_str() };
            Some(format!("{source}: combat damage that would be dealt this turn by creatures other than {} \
is prevented", filter.describe()))
        }
        // A permanent's own: on its row (P/T, keywords, restrictions,
        // protection, controller).
        TemporaryEffect::ModifyPT { .. } | TemporaryEffect::GrantKeyword { .. }
        | TemporaryEffect::RemoveKeyword { .. } | TemporaryEffect::CantBlock { .. }
        | TemporaryEffect::GrantProtection { .. } | TemporaryEffect::ChangeControl { .. }
        | TemporaryEffect::ModifyPTWhileSourceInPlay { .. }
        // A graveyard card's: its flashback costs.
        | TemporaryEffect::GrantFlashback { .. } => None,
    }).collect();
    out.dedup();
    out
}

fn card_view(state: &GameState, obj: &crate::state::GameObject, registry: &CardRegistry) -> CardView {
    let data = registry.card_data(obj.card_id);
    // CR 208.2: characteristic-defining abilities work in all zones, so use
    // effective_power/toughness which consults dynamic_pt and continuous effects.
    let power = state.effective_power(obj.id, registry).or(obj.power);
    let toughness = state.effective_toughness(obj.id, registry).or(obj.toughness);
    // CR 113.2c: every instance the card has, not just the printed one.
    // Granted first, then printed, deduplicated the way the action generator
    // deduplicates them — two identical costs are one option, not two.
    let mut flashback_costs: Vec<ManaCost> = state.until_end_of_turn.iter()
        .filter_map(|e| match e {
            crate::state::TemporaryEffect::GrantFlashback { target, cost }
                if *target == obj.id => Some(cost.clone()),
            _ => None,
        })
        .collect();
    if let Some(printed) = data.as_ref().and_then(|d| d.flashback_cost.clone()) {
        if !flashback_costs.contains(&printed) { flashback_costs.push(printed); }
    }
    CardView {
        object_id: obj.id,
        card_id: obj.card_id,
        name: data.as_ref().map_or_else(|| "Unknown".into(), |d| d.name.clone()),
        cost: data.as_ref().and_then(|d| d.cost.clone()),
        supertypes: data.as_ref().map(|d| d.supertypes.clone()).unwrap_or_default(),
        card_types: data.as_ref().map(|d| d.card_types.clone()).unwrap_or_default(),

        power,
        toughness,
        oracle_text: data.as_ref().map(|d| d.oracle_text.clone()).unwrap_or_default(),
        owner: obj.owner,
        flashback_costs,
    }
}
