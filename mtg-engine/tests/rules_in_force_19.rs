//! Ranges of what may be a target, as it is chosen and as what was aimed at
//! it resolves, for every spell and ability of the pool that has one: what
//! the proofs of the engine's functions take for granted of
//! `stack::is_target_legal` and of the functions of `engine/targeting.rs`
//! (`scripts/kani/standins.tsv`). Each test plays every combination its
//! `every(...)` line states (`common/every.rs`).
//!
//! What a target may be is read from the words of the Oracle texts of the
//! cards there are (`data/oracle_cache.json`), and what a permanent, a card
//! or a spell is from its own text and from what the test has done to it, by
//! a reading of the rules written here. Nothing of either is asked of the
//! engine.

mod common;
#[path = "common/every.rs"]
mod every;

use common::*;
use every::{every, Every};
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::cards::{CardBehavior, CardData, CardRegistry, TargetRequirement};
use mtg_engine::engine::{self, LegalActions};
use mtg_engine::state::{AwaitingAction, PendingEffect, ResolutionChoiceKind, StackEntry, TemporaryEffect};
use mtg_engine::types::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

thread_local! {
    /// The cards, and the test's own, made once for all the games of a test.
    static CARDS: Rc<CardRegistry> = Rc::new({
        let mut reg = registry();
        reg.register(Box::new(Interruption));
        for c in [Color::White, Color::Blue, Color::Black, Color::Red, Color::Green] { reg.register(Box::new(Ward(c))); }
        reg
    });
}

/// "Ward of [color]", an enchantment of the test's own: "You have protection
/// from [color]." No card of the pool gives a player protection.
struct Ward(Color);

fn ward(c: Color) -> String { format!("Ward of {c:?}") }

impl CardBehavior for Ward {
    fn card_data(&self) -> CardData {
        CardData {
            name: ward(self.0),
            cost: Some(ManaCost::new(vec![ManaSymbol::Generic(2)])),
            card_types: vec![CardType::Enchantment],
            oracle_text: format!("You have protection from {:?}.", self.0).to_lowercase(),
            ..Default::default()
        }
    }
    fn grants_player_protection_from(&self) -> Vec<Color> { vec![self.0] }
}

/// A game played one decision at a time through the engine's loop.
#[derive(Clone)]
struct Game {
    state: GameState,
    reg: Rc<CardRegistry>,
    /// What a triggered ability that goes on the stack on the way is not
    /// aimed at, if it may be aimed at anything else: the targets looked at.
    spared: Vec<Target>,
}

impl Game {
    fn new(step: Step, active: PlayerId) -> Self {
        let mut state = game_at_step(step, active);
        state.observe_every_submit = true;
        Self { state, reg: CARDS.with(Rc::clone), spared: Vec::new() }
    }
    fn put(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_permanent(&mut self.state, &self.reg, name, who)
    }
    fn hand(&mut self, name: &str, who: PlayerId) -> ObjectId {
        spell_in_hand(&mut self.state, &self.reg, name, who)
    }
    fn graveyard(&mut self, name: &str, who: PlayerId) -> ObjectId {
        named_card_in_graveyard(&mut self.state, &self.reg, name, who)
    }
    /// So much mana of each kind floats for `who`.
    fn floats(&mut self, who: PlayerId, n: u32) {
        add_mana(&mut self.state, who, &MANA.map(|m| (m, n)));
    }

    /// Setup done: nothing that placing the board queued is an event of the
    /// game, and the loop runs to the first decision.
    fn start(&mut self) {
        self.state.forget_events();
        self.state.pending_triggers.clear();
        self.state.creature_died_this_turn = false;
        self.go_on();
    }
    /// The loop runs to the next decision.
    fn go_on(&mut self) { engine::resume_game_loop(&mut self.state, &self.reg, |_, _, _| Action::AbandonGame); }

    /// `who` takes `action`, which must be offered to them now; the loop then
    /// runs to the next decision.
    fn act(&mut self, who: PlayerId, action: &Action) {
        let mut played = false;
        engine::resume_game_loop(&mut self.state, &self.reg, |s, p, legal| {
            if played { return Action::AbandonGame; }
            assert_eq!(p, who, "p{} is asked, not p{}, for {action:?}; awaiting {:?}", p.0, who.0, s.awaiting_action);
            assert!(legal.permits(action), "not offered to p{}: {action:?}; offered {:?}", p.0, legal.actions);
            played = true;
            action.clone()
        });
        assert!(played, "nobody was asked");
    }

    /// The loop runs on, `next` saying what is done at each decision, which
    /// must be offered, until it says nothing.
    fn run(&mut self, mut next: impl FnMut(&GameState, PlayerId, &LegalActions) -> Option<Action>) {
        engine::resume_game_loop(&mut self.state, &self.reg, |s, p, legal| {
            let Some(action) = next(s, p, legal) else { return Action::AbandonGame };
            assert!(legal.permits(&action), "not offered to p{}: {action:?}; offered {:?}", p.0, legal.actions);
            action
        });
    }

    fn legal(&self) -> LegalActions { engine::legal_actions(&self.state, &self.reg) }
    fn holder(&self) -> PlayerId {
        assert!(self.state.awaiting_action.is_none(), "a prompt is open: {}", self.asked());
        self.state.priority_player.expect("someone has priority")
    }
    fn pass(&mut self) { let p = self.holder(); self.act(p, &Action::PassPriority); }
    fn give_priority(&mut self, who: PlayerId) {
        if self.holder() != who { self.pass(); }
        assert_eq!(self.holder(), who, "{}", self.asked());
    }

    /// Cast `spell` at `targets`, as the engine offers it.
    fn cast(&mut self, who: PlayerId, spell: ObjectId, targets: &[Target]) {
        self.give_priority(who);
        let legal = self.legal();
        let action = legal.actions.iter().find(|a| matches!(a,
            Action::CastSpell { object_id, targets: t, .. } if *object_id == spell && t.as_slice() == targets))
            .unwrap_or_else(|| panic!("{} at {targets:?} is not offered; offered {:?}\n{}",
                self.state.obj_name(spell), legal.actions, self.asked())).clone();
        self.act(who, &action);
    }

    fn prompt(&self) -> (PlayerId, ResolutionChoiceKind) {
        match &self.state.awaiting_action {
            Some(AwaitingAction::ResolutionChoice { player, choice, .. }) => (*player, choice.clone()),
            _ => panic!("expected a question: {}", self.asked()),
        }
    }
    fn answer(&mut self, choice: ResolvedChoice) {
        let (who, _) = self.prompt();
        self.act(who, &Action::ResolveChoice { choice });
    }

    /// Who is asked what now: what is open, the stack, who has priority and
    /// what has happened.
    fn asked(&self) -> String {
        format!("{:?}, turn {} {:?}, stack {:?}, priority {:?}\n{}", self.state.awaiting_action,
            self.state.turn_number, self.state.step, self.state.stack, self.state.priority_player, self.log())
    }
    fn log(&self) -> String {
        self.state.game_log.iter().rev().take(40).rev().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
    }
}

const MANA: [ManaType; 6] = [ManaType::White, ManaType::Blue, ManaType::Black, ManaType::Red, ManaType::Green, ManaType::Colorless];

fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn other(p: PlayerId) -> PlayerId { if p == P0 { P1 } else { P0 } }

// ------------------------------------------------------ what a card prints

/// One face of a card, as Scryfall prints it.
#[derive(Clone, Debug)]
struct Face {
    name: String,
    cost: String,
    types: Vec<String>,
    subtypes: Vec<String>,
    colors: Vec<char>,
    power: Option<i32>,
    toughness: Option<i32>,
    /// Its text by paragraphs, without the reminders in parentheses.
    lines: Vec<String>,
}

/// Every card, by its name, with its back face if it has one.
fn printed() -> &'static BTreeMap<String, (Face, Option<Face>)> {
    static ALL: std::sync::OnceLock<BTreeMap<String, (Face, Option<Face>)>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../data/oracle_cache.json");
        let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).expect("the Oracle texts")).expect("JSON");
        let face = |c: &serde_json::Value, name: &str| {
            let text = |key: &str| c[key].as_str().unwrap_or("").to_string();
            let line = text("type_line");
            let (front, back) = line.split_once(" — ").unwrap_or((&line, ""));
            let words = |s: &str| s.split_whitespace().map(str::to_string).collect::<Vec<_>>();
            // CR 105.2, 202.2, 204: by the symbols of its cost, or by its
            // color indicator.
            let shown = c["color_indicator"].as_array().map(|a| a.iter().filter_map(|l| l.as_str()).collect::<String>());
            let colors = shown.unwrap_or_else(|| text("mana_cost"));
            Face {
                name: name.to_string(),
                cost: text("mana_cost"),
                types: words(front),
                subtypes: words(back),
                colors: "WUBRG".chars().filter(|&k| colors.contains(k)).collect(),
                power: c["power"].as_str().and_then(|p| p.parse().ok()),
                toughness: c["toughness"].as_str().and_then(|t| t.parse().ok()),
                lines: text("oracle_text").lines().map(without_reminders).filter(|l| !l.is_empty()).collect(),
            }
        };
        json["cards"].as_object().expect("the cards").iter().map(|(name, c)| {
            let back = c.get("back_face").filter(|b| b.is_object()).map(|b| face(b, b["name"].as_str().expect("a name")));
            (name.clone(), (face(c, name), back))
        }).collect()
    })
}

/// The front of the card one face of which has this name, and whether it is
/// the back one.
fn front_of(name: &str) -> (&'static str, bool) {
    printed().iter().find_map(|(front, (_, back))| {
        let is_back = back.as_ref().is_some_and(|b| b.name == name);
        (front == name || is_back).then_some((front.as_str(), is_back))
    }).unwrap_or_else(|| panic!("no card has a face {name}"))
}

fn face_of(name: &str) -> &'static Face {
    let (front, is_back) = front_of(name);
    let (face, back) = &printed()[front];
    if is_back { back.as_ref().unwrap() } else { face }
}

fn without_reminders(line: &str) -> String {
    let (mut out, mut depth) = (String::new(), 0);
    for c in line.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.trim().to_string()
}

// ------------------------------------------------------ what there is

/// A quality something has protection from (CR 702.16a).
#[derive(Clone, Debug, PartialEq)]
enum Quality {
    /// "Protection from Vampires".
    Subtype(String),
    /// "Protection from instants".
    Type(String),
    /// "Protection from non-Human creatures".
    NonHumanCreatures,
}

/// An object as the test knows it: what its card prints, where it is, whose,
/// and what has been done to it.
#[derive(Clone, Debug)]
struct Thing {
    id: ObjectId,
    zone: Zone,
    owner: PlayerId,
    controller: PlayerId,
    name: String,
    types: Vec<String>,
    subtypes: Vec<String>,
    colors: Vec<char>,
    power: i32,
    toughness: i32,
    flying: bool,
    hexproof: bool,
    from: Vec<Quality>,
    attacking: bool,
    /// "Flashback" among its lines.
    flashback: bool,
    /// It has left the zone it was in, back there or not: another object
    /// than it was (CR 400.7).
    moved: bool,
    /// Its card has one face, whatever it is a copy of, and is not turned
    /// over (CR 701.27d).
    one_face: bool,
}

impl Thing {
    fn new(id: ObjectId, face: &Face, zone: Zone, owner: PlayerId) -> Self {
        let keyword = |k: &str| face.lines.iter().any(|l| l == k || l.split(", ").any(|w| w.eq_ignore_ascii_case(k)));
        let from = face.lines.iter().filter_map(|l| l.strip_prefix("Protection from "))
            .flat_map(|l| l.split(", ").map(|w| w.trim_start_matches("and ").trim_start_matches("from ").to_string()).collect::<Vec<_>>())
            .map(|w| Quality::Subtype(match w.as_str() {
                "Vampires" => "Vampire", "Werewolves" => "Werewolf", "Zombies" => "Zombie", other => panic!("protection from {other}"),
            }.to_string()))
            .collect();
        Self {
            id, zone, owner, controller: owner,
            name: face.name.clone(), types: face.types.clone(), subtypes: face.subtypes.clone(), colors: face.colors.clone(),
            power: face.power.unwrap_or(0), toughness: face.toughness.unwrap_or(0),
            flying: keyword("Flying"), hexproof: keyword("Hexproof"), from, attacking: false,
            flashback: face.lines.iter().any(|l| l.starts_with("Flashback")), moved: false, one_face: false,
        }
    }
    fn is(&self, t: &str) -> bool { self.types.iter().chain(&self.subtypes).any(|x| x == t) }
    fn protected_from(&self, source: &Self) -> bool {
        self.from.iter().any(|q| match q {
            Quality::Subtype(s) | Quality::Type(s) => source.is(s),
            Quality::NonHumanCreatures => source.is("Creature") && !source.is("Human"),
        })
    }
}

/// A permanent (CR 110.1): what a type, a subtype or the word "permanent"
/// without "card" or "spell" means, one on the battlefield (109.2).
fn there(t: &Thing) -> bool { t.zone == Zone::Battlefield }
fn creature(t: &Thing) -> bool { there(t) && t.is("Creature") }

/// What the words after "target" ask of an object: the object, "you", and
/// the source whose words they are.
type Asks = fn(&Thing, PlayerId, &Thing) -> bool;

/// Each description of a target that a card of the pool has, the longest
/// first of those that begin alike, and what it means. A type is one of a
/// permanent (CR 109.2), a "card" is one in the zone named (109.2a) and a
/// "spell" is on the stack (109.2b).
const WORDS: &[(&str, Asks)] = &[
    ("artifact or enchantment", |t, _, _| there(t) && (t.is("Artifact") || t.is("Enchantment"))),
    ("artifact", |t, _, _| there(t) && t.is("Artifact")),
    ("attacking creature", |t, _, _| creature(t) && t.attacking),
    ("card from a graveyard", |t, _, _| t.zone == Zone::Graveyard),
    // Whose graveyard is the other target's to say ([`Want::theirs`]).
    ("cards from their graveyard", |t, _, _| t.zone == Zone::Graveyard),
    ("creature card from your graveyard", |t, you, _| t.zone == Zone::Graveyard && t.owner == you && t.is("Creature")),
    // "Defending player" of a creature that attacks a player: here, of two,
    // the other one (CR 508.5).
    ("creature defending player controls", |t, you, _| creature(t) && t.controller != you),
    ("creature with flying", |t, _, _| creature(t) && t.flying),
    ("creature with power 4 or greater", |t, _, _| creature(t) && t.power >= 4),
    ("creature with the same name as this creature", |t, _, source| creature(t) && t.name == source.name),
    ("creature you control", |t, you, _| creature(t) && t.controller == you),
    ("creature you don't control", |t, you, _| creature(t) && t.controller != you),
    ("creatures", |t, _, _| creature(t)),
    ("creature", |t, _, _| creature(t)),
    ("enchantment", |t, _, _| there(t) && t.is("Enchantment")),
    ("exiled card with flashback you own", |t, you, _| t.zone == Zone::Exile && t.flashback && t.owner == you),
    ("instant or sorcery card in your graveyard", |t, you, _| t.zone == Zone::Graveyard && t.owner == you && (t.is("Instant") || t.is("Sorcery"))),
    ("land", |t, _, _| there(t) && t.is("Land")),
    ("non-Demon creature", |t, _, _| creature(t) && !t.is("Demon")),
    ("non-Human creature", |t, _, _| creature(t) && !t.is("Human")),
    ("non-Vampire, non-Werewolf, non-Zombie creature", |t, _, _| creature(t) && !["Vampire", "Werewolf", "Zombie"].iter().any(|s| t.is(s))),
    ("nonblack creature", |t, _, _| creature(t) && !t.colors.contains(&'B')),
    ("noncreature permanent", |t, _, _| there(t) && !t.is("Creature")),
    ("permanent", |t, _, _| there(t)),
    ("spell", |t, _, _| t.zone == Zone::Stack),
    ("Spirit card from your graveyard", |t, you, _| t.zone == Zone::Graveyard && t.owner == you && t.is("Spirit")),
    ("Spirit or enchantment", |t, _, _| there(t) && (t.is("Spirit") || t.is("Enchantment"))),
    ("Vampire, Werewolf, or Zombie", |t, _, _| there(t) && ["Vampire", "Werewolf", "Zombie"].iter().any(|s| t.is(s))),
    ("Vampire", |t, _, _| there(t) && t.is("Vampire")),
    ("Zombie cards from your graveyard", |t, you, _| t.zone == Zone::Graveyard && t.owner == you && t.is("Zombie")),
];

/// What one instance of the word "target" asks for.
#[derive(Clone, Copy)]
enum What {
    /// "Any target": a creature, a player or a planeswalker (CR 115.4).
    Any,
    /// "Target player or planeswalker".
    PlayerOrPlaneswalker,
    /// "Target player", "target opponent".
    Player { opponent: bool },
    Object(Asks),
}

/// One instance of the word "target": how many are chosen, and of what.
#[derive(Clone)]
struct Want {
    /// The words themselves.
    words: String,
    least: usize,
    most: usize,
    what: What,
    /// "Another target": not the source.
    another: bool,
    /// "From their graveyard": of the player the first target is.
    theirs: bool,
}

/// Each instance of the word "target" in `text`, in the order written (CR
/// 115.1).
fn wants(text: &str) -> Vec<Want> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = text[at..].to_lowercase().find("target").map(|i| at + i) {
        at = i + "target".len();
        let (before, after) = (text[..i].to_lowercase(), text[at..].trim_start());
        let before = before.trim_end();
        let (least, most) = match () {
            () if before.ends_with("up to two") => (0, 2),
            () if before.ends_with("up to three") => (0, 3),
            () if before.ends_with(" two") => (2, 2),
            () => (1, 1),
        };
        let of = |w: &str| after.strip_prefix(w).is_some_and(|rest| !rest.starts_with(char::is_alphanumeric));
        let (words, what) = if before.ends_with("any") {
            ("any target", What::Any)
        } else if of("player or planeswalker") {
            ("player or planeswalker", What::PlayerOrPlaneswalker)
        } else if of("player") {
            ("player", What::Player { opponent: false })
        } else if of("opponent") {
            ("opponent", What::Player { opponent: true })
        } else {
            let (words, asks) = WORDS.iter().filter(|(w, _)| of(w)).max_by_key(|(w, _)| w.len())
                .unwrap_or_else(|| panic!("words not read yet: \"target {after}\""));
            (*words, What::Object(*asks))
        };
        out.push(Want {
            words: words.to_string(), least, most, what,
            another: before.ends_with("another"), theirs: words == "cards from their graveyard",
        });
    }
    out
}

// ------------------------------------------------------ what has targets

/// What it is that has the targets.
#[derive(Clone, Copy, Debug, PartialEq)]
enum How {
    /// A spell, cast from a hand, or by its flashback.
    Spell,
    Flashback,
    /// The nth activated ability of the face with a target, in the order
    /// printed.
    Ability(usize),
    /// The ability a card gives: to the creature a Blazing Torch is on, to
    /// an Evil Twin that is a copy.
    Given,
    /// The nth loyalty ability of the face with a target.
    Loyalty(usize),
    /// A triggered ability, and what it triggers on.
    Trigger(When),
}

/// What the triggered abilities of the pool that have a target trigger on.
#[derive(Clone, Copy, Debug, PartialEq)]
enum When { Enters, Dies, AnotherDies, Upkeep, EndStep, Attacks, CastFromGraveyard }

impl When {
    fn of(line: &str) -> Self {
        let event = line.split_once(", ").expect("[Trigger condition], [effect]").0;
        match event.trim_start_matches("Morbid — ") {
            e if e.ends_with("this creature enters") => Self::Enters,
            "When this creature dies" => Self::Dies,
            e if e.ends_with("another creature dies") => Self::AnotherDies,
            "At the beginning of your upkeep" => Self::Upkeep,
            "At the beginning of each end step" => Self::EndStep,
            "Whenever Grimgrin attacks" => Self::Attacks,
            "Whenever you cast a spell from your graveyard" => Self::CastFromGraveyard,
            other => panic!("not read yet: {other}"),
        }
    }
}

/// A spell or an activated ability of the pool that has a target.
#[derive(Clone)]
struct Asker {
    card: String,
    back: bool,
    how: How,
    cost: String,
    /// The targets it asks for, by its modes: one, if it has none.
    modes: Vec<Vec<Want>>,
    /// Whether it may be cast or activated at any time its controller has
    /// priority, and not only as a sorcery is.
    any_time: bool,
    said: String,
    /// Who has the ability a Blazing Torch gives.
    on: &'static str,
    /// Whether "Sacrifice a creature" is the source itself.
    itself: bool,
}

impl std::fmt::Debug for Asker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{} ({:?}: {})", self.card, if self.back { ", back face" } else { "" }, self.how, self.said)
    }
}

/// The cost and the effect of an activated ability's line, `[Cost]: [Effect]`
/// (CR 602.1).
fn activated(line: &str) -> Option<(&str, &str)> {
    let (cost, effect) = line.split_once(": ")?;
    let begins = |w: &str| cost.starts_with(w);
    (begins("{") || begins("Sacrifice") || begins("Pay") || begins("Tap") || begins("Remove") || begins("Discard")).then_some((cost, effect))
}

/// What an equip ability says (CR 702.6a).
const EQUIP: &str = "Attach this permanent to target creature you control. Activate only as a sorcery.";

/// What is cast or activated, of [`askers`].
fn cast_or_activated() -> Vec<Asker> { askers().into_iter().filter(|a| !matches!(a.how, How::Trigger(_))).collect() }

/// Everything of the pool that has a target, by name.
fn askers() -> Vec<Asker> {
    let reg = CARDS.with(Rc::clone);
    let mut names: Vec<&str> = reg.all_names();
    names.retain(|n| *n != "Interruption" && !n.starts_with("Ward of "));
    names.sort_unstable();
    let mut out = Vec::new();
    for name in names {
        let (front, back) = &printed()[name];
        let mut add = |back: bool, how: How, cost: &str, modes: Vec<Vec<Want>>, any_time: bool, said: &str| {
            if modes.iter().any(|m| !m.is_empty()) {
                assert!(modes.iter().all(|m| !m.is_empty()), "{name}: a mode with a target and one without");
                out.push(Asker { card: name.to_string(), back, how, cost: cost.to_string(), modes, any_time, said: said.to_string(), on: "Walking Corpse", itself: false });
            }
        };
        let instant = front.types.iter().any(|t| t == "Instant");
        if instant || front.types.iter().any(|t| t == "Sorcery") {
            let (flash, text): (Vec<&String>, Vec<&String>) = front.lines.iter().partition(|l| l.starts_with("Flashback"));
            // CR 700.2: a bulleted list of modes.
            let bullets: Vec<Vec<Want>> = text.iter().filter(|l| l.starts_with('•')).map(|l| wants(l)).collect();
            let whole = text.iter().map(|l| l.as_str()).collect::<Vec<_>>().join(" ");
            let modes = if bullets.is_empty() { vec![wants(&whole)] } else { bullets };
            add(false, How::Spell, &front.cost, modes.clone(), instant, &whole);
            if let [line] = flash.as_slice() {
                add(false, How::Flashback, line.trim_start_matches("Flashback").trim_start_matches(['—', ' ']), modes, instant, &whole);
            }
        }
        if front.subtypes.iter().any(|s| s == "Aura") {
            // CR 303.4a, 702.5a: "Enchant creature" is its target.
            let line = front.lines.iter().find(|l| l.starts_with("Enchant ")).expect("an enchant ability");
            add(false, How::Spell, &front.cost, vec![wants(&line.replace("Enchant", "Target"))], false, line);
        }
        for (is_back, face) in [(false, Some(front)), (true, back.as_ref())] {
            let Some(face) = face else { continue };
            let (mut abilities, mut loyalties) = (0, 0);
            for line in &face.lines {
                if let Some(cost) = line.strip_prefix("Equip").filter(|rest| rest.starts_with([' ', '—'])) {
                    // CR 702.6a: "[Cost]: Attach this permanent to target
                    // creature you control. Activate only as a sorcery."
                    add(is_back, How::Ability(abilities), cost.trim_start_matches(['—', ' ']),
                        vec![wants(EQUIP)], false, EQUIP);
                    abilities += 1;
                } else if let Some((cost, effect)) = activated(line) {
                    let of = wants(effect);
                    if !of.is_empty() {
                        add(is_back, How::Ability(abilities), cost, vec![of], !effect.contains("Activate only as a sorcery"), effect);
                        abilities += 1;
                    }
                } else if face.types.iter().any(|t| t == "Planeswalker") {
                    let Some((cost, effect)) = line.split_once(": ") else { continue };
                    let of = wants(effect);
                    if !of.is_empty() {
                        add(is_back, How::Loyalty(loyalties), cost, vec![of], false, effect);
                        loyalties += 1;
                    }
                } else if ["When", "At the beginning", "Morbid — "].iter().any(|w| line.starts_with(w)) {
                    let of = wants(line);
                    if !of.is_empty() { add(is_back, How::Trigger(When::of(line)), "", vec![of], true, line); }
                } else if let Some((_, given)) = line.split_once("has \"") {
                    if let Some((cost, effect)) = activated(given) {
                        add(is_back, How::Given, cost, vec![wants(effect)], true, effect.trim_end_matches('"'));
                    }
                }
            }
        }
    }
    out
}

// ------------------------------------------------------ what is legal

/// What is wrong with a list of targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Wrong {
    TooFew,
    TooMany,
    /// The same one twice for one instance of the word (CR 115.3).
    Twice,
    /// A spell of itself (115.5), or the source where the words say "another".
    Itself,
    /// A player where the words are of an object, or the other way about.
    PlayerOrObject,
    /// An object of a type, a color, a power that is not what they ask.
    Kind,
    /// One that would be it in another zone (109.2, 109.2a, 109.2b).
    Zone,
    /// One that would be it if it were another player's.
    Whose,
    /// Hexproof, of a permanent (702.11b) and of a player (702.11c).
    Hexproof,
    PlayerHexproof,
    /// Protection from the source, of a permanent and of a player (702.16b).
    Protection,
    PlayerProtection,
}

/// All there is to name, and who has hexproof besides.
#[derive(Clone)]
struct World {
    things: Vec<Thing>,
    /// The players a Witchbane Orb gives hexproof.
    orbs: Vec<PlayerId>,
    /// Those with protection from a color.
    wards: Vec<(PlayerId, char)>,
}

impl World {
    fn thing(&self, id: ObjectId) -> &Thing {
        self.things.iter().find(|t| t.id == id).unwrap_or_else(|| panic!("{id:?} is nothing of the test's"))
    }
    fn thing_mut(&mut self, id: ObjectId) -> &mut Thing {
        self.things.iter_mut().find(|t| t.id == id).unwrap_or_else(|| panic!("{id:?} is nothing of the test's"))
    }
    /// Each thing there is and each player.
    fn all(&self) -> Vec<Target> {
        self.things.iter().map(|t| obj(t.id)).chain([P0, P1].map(Target::Player)).collect()
    }
    fn names(&self, list: &[Target]) -> String {
        list.iter().map(|t| match t {
            Target::Object(id) => { let t = self.thing(*id); format!("{} of p{} ({:?}, {:?})", t.name, t.controller.0, t.zone, id) }
            other => format!("{other:?}"),
        }).collect::<Vec<_>>().join(", ")
    }

    /// Whether `target` may be a target for `want` of `source`'s spell or
    /// ability that `you` control, and what is wrong with it if not.
    fn one(&self, want: &Want, target: &Target, named: &[Target], you: PlayerId, source: &Thing) -> Result<(), Wrong> {
        let id = match (target, want.what) {
            (Target::Player(p), What::Player { opponent: true }) if *p == you => return Err(Wrong::Whose),
            (Target::Player(p), What::Any | What::PlayerOrPlaneswalker | What::Player { .. }) => {
                return if self.orbs.contains(p) && *p != you { Err(Wrong::PlayerHexproof) }
                    else if self.wards.iter().any(|(q, c)| q == p && source.colors.contains(c)) { Err(Wrong::PlayerProtection) }
                    else { Ok(()) };
            }
            (Target::Object(id), What::Any | What::PlayerOrPlaneswalker | What::Object(_)) => *id,
            _ => return Err(Wrong::PlayerOrObject),
        };
        let asked = |t: &Thing| match want.what {
            What::Any => there(t) && (t.is("Creature") || t.is("Planeswalker")),
            What::PlayerOrPlaneswalker => there(t) && t.is("Planeswalker"),
            What::Object(asks) => asks(t, you, source),
            What::Player { .. } => false,
        };
        let t = self.thing(id);
        if !asked(t) {
            let with = |change: &dyn Fn(&mut Thing)| { let mut t = t.clone(); change(&mut t); asked(&t) };
            return Err(if [Zone::Battlefield, Zone::Stack, Zone::Graveyard, Zone::Exile].iter().any(|&z| with(&|t| t.zone = z)) { Wrong::Zone }
                else if with(&|t| { t.owner = other(t.owner); t.controller = other(t.controller); }) { Wrong::Whose }
                else { Wrong::Kind });
        }
        if want.theirs && !matches!(named.first(), Some(Target::Player(p)) if *p == t.owner) { return Err(Wrong::Whose); }
        if id == source.id && (want.another || source.zone == Zone::Stack) { return Err(Wrong::Itself); }
        // Hexproof and protection are abilities of a permanent, and count for
        // nothing anywhere else (CR 113.6).
        if there(t) {
            if t.hexproof && t.controller != you { return Err(Wrong::Hexproof); }
            if t.protected_from(source) { return Err(Wrong::Protection); }
        }
        Ok(())
    }

    /// Whether `list` is one of the sets of targets `mode` asks for (CR
    /// 601.2c), and else for which of its instances of the word it is not.
    fn all_of(&self, mode: &[Want], list: &[Target], you: PlayerId, source: &Thing) -> Result<(), (usize, Wrong)> {
        let least: usize = mode.iter().map(|w| w.least).sum();
        let most: usize = mode.iter().map(|w| w.most).sum();
        if list.len() < least { return Err((mode.len() - 1, Wrong::TooFew)); }
        if list.len() > most { return Err((mode.len() - 1, Wrong::TooMany)); }
        assert!(mode[..mode.len() - 1].iter().all(|w| w.least == w.most), "only the last may be of so many as one likes");
        let mut rest = list;
        for (i, want) in mode.iter().enumerate() {
            let (these, others) = rest.split_at(want.most.min(rest.len()));
            for (k, t) in these.iter().enumerate() {
                self.one(want, t, list, you, source).map_err(|w| (i, w))?;
                if these[..k].contains(t) { return Err((i, Wrong::Twice)); }
            }
            rest = others;
        }
        Ok(())
    }

    /// The mode `list` is of (CR 700.2a), or what is wrong with it for the
    /// first of the modes that has so many.
    fn mode(&self, modes: &[Vec<Want>], list: &[Target], you: PlayerId, source: &Thing) -> Result<usize, (usize, usize, Wrong)> {
        let each: Vec<_> = modes.iter().map(|m| self.all_of(m, list, you, source)).collect();
        if let Some(m) = each.iter().position(Result::is_ok) { return Ok(m); }
        let (m, (i, w)) = each.iter().enumerate().map(|(m, r)| (m, r.unwrap_err()))
            .min_by_key(|(_, (_, w))| matches!(w, Wrong::TooFew | Wrong::TooMany)).expect("a mode");
        Err((m, i, w))
    }
}

// ------------------------------------------------------ where it is chosen

/// A board with one of each kind of thing for each player, and something of
/// the pool that has a target about to be cast or activated there, or
/// triggered and waiting for its target.
struct Board {
    g: Game,
    world: World,
    source: Thing,
    /// The action as the engine offers it, some target or none of it named;
    /// none for a triggered ability.
    begin: Option<Action>,
    /// The mana it costs, X being 1 where something asks for X.
    mana: u32,
    before: String,
    /// What the engine says it asks for, by the instances of the word.
    asks: Vec<Vec<String>>,
}

/// What is there for each player.
struct Crowd {
    creatures: &'static [&'static str],
    others: &'static [&'static str],
    buried: &'static [&'static str],
    exiled: &'static [&'static str],
    /// Creatures no other has the name of, and what has been done to them:
    /// they are not what their cards say.
    changed: &'static [(&'static str, &'static [Change])],
    /// A creature given protection from the source by the test: from its card
    /// type, no permanent of the pool having protection from a color. And a
    /// card in each hand and each library to be named.
    more: bool,
}

/// A Human, a Vampire, a Werewolf, a Zombie and a Spirit, of powers 1 to 5,
/// black ones and one that flies, one that is an artifact too, and those with
/// hexproof and with protection.
const ALL: Crowd = Crowd {
    creatures: &["Doomed Traveler", "Markov Patrician", "Grizzled Outcasts", "Walking Corpse", "Moon Heron", "Galvanic Juggernaut",
        "Invisible Stalker", "Elite Inquisitor", SHIELDED],
    others: &["Forest", "Ghoulcaller's Bell", "Silver-Inlaid Dagger", "Heretic's Punishment", "Pacifism", "Garruk Relentless", "Liliana of the Veil"],
    buried: &["Walking Corpse", "Ghoulraiser", "Grizzly Bears", "Lightning Bolt", "Forest", "Invisible Stalker", "Elite Inquisitor"],
    exiled: &["Think Twice", "Silent Departure", "Grizzly Bears"],
    changed: &[],
    more: true,
};
/// One of each kind only, for what resolves.
const FEW: Crowd = Crowd {
    creatures: &["Doomed Traveler", "Markov Patrician", "Grizzled Outcasts", "Moon Heron", "Walking Corpse"],
    others: &["Forest", "Ghoulcaller's Bell", "Pacifism", "Garruk Relentless", "Liliana of the Veil"],
    buried: &["Walking Corpse", "Ghoulraiser", "Moon Heron", "Chapel Geist", "Lightning Bolt", "Giant Growth"],
    exiled: &["Think Twice", "Silent Departure", "Grizzly Bears"],
    changed: &[],
    more: false,
};
const FEW_CREATURES: Crowd = Crowd { others: &[], ..FEW };
/// A smaller one, for lists of three.
const SMALL: Crowd = Crowd {
    creatures: &["Walking Corpse", "Grizzled Outcasts"],
    others: &["Forest"],
    buried: &["Walking Corpse", "Ghoulraiser"],
    exiled: &["Think Twice"],
    changed: &[],
    more: false,
};
/// Bears of power 6 that fly, a Kindercatch of power 3, a Chapel Geist that
/// does not fly, a Crab that is a black Vampire, Riot Devils the other player
/// has taken and that have hexproof; and Sturmgeist, whose power is the number
/// of cards in its controller's hand.
const CHANGED: Crowd = Crowd {
    changed: &[("Grizzly Bears", &[Change::Grows, Change::TakesWing]), ("Kindercatch", &[Change::Shrinks]), ("Chapel Geist", &[Change::Lands]),
        ("Fortress Crab", &[Change::Becomes("Vampire"), Change::TurnsBlack]), ("Riot Devils", &[Change::TakenWithHexproof]), ("Sturmgeist", &[])],
    ..FEW
};
const SHIELDED: &str = "Kalonian Tusker";

/// `crowd`, or its creatures alone where the words ask for creatures alone:
/// what else is there is nothing to them, and has every decision offer more.
fn among_whom(asker: &Asker, crowd: &'static Crowd, alone: &'static Crowd) -> &'static Crowd {
    let creatures = |w: &Want| w.words.contains("creature") && !w.words.contains("card") && !w.words.contains("noncreature");
    if !matches!(asker.how, How::Loyalty(_)) && asker.modes.iter().flatten().all(creatures) { alone } else { crowd }
}

/// Whether a player is out of reach, and of what.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Guard {
    No,
    /// With a Witchbane Orb: "You have hexproof."
    Orb(PlayerId),
    /// With protection from a color of the source.
    Ward(PlayerId),
}

fn color_of(letter: char) -> Color {
    match letter {
        'W' => Color::White, 'U' => Color::Blue, 'B' => Color::Black, 'R' => Color::Red, 'G' => Color::Green, _ => panic!("no color: {letter}"),
    }
}

/// A creature token as a card would make it.
fn token(g: &mut Game, face: &Face, who: PlayerId) -> ObjectId {
    let id = g.state.create_object(CardId(0), who, Zone::Battlefield, face.power, face.power);
    let o = g.state.get_object_mut(id).unwrap();
    (o.is_token, o.summoning_sick, o.name) = (true, false, face.name.clone());
    o.colors = vec![Color::White];
    o.card_types = vec![CardType::Creature];
    o.subtypes = face.subtypes.clone();
    o.keywords = vec![Keyword::Flying];
    id
}

fn spirit_token() -> Face {
    Face { name: "Spirit Token".into(), cost: String::new(), types: vec!["Creature".into()], subtypes: vec!["Spirit".into()],
        colors: vec!['W'], power: Some(1), toughness: Some(1), lines: vec!["Flying".into()] }
}

/// The first of its card types (CR 205.2a), as the engine names it.
fn card_type(t: &Thing) -> (String, CardType) {
    t.types.iter().find_map(|w| Some((w.clone(), match w.as_str() {
        "Artifact" => CardType::Artifact, "Creature" => CardType::Creature, "Enchantment" => CardType::Enchantment,
        "Instant" => CardType::Instant, "Land" => CardType::Land, "Planeswalker" => CardType::Planeswalker,
        "Sorcery" => CardType::Sorcery, _ => return None,
    }))).expect("a card type")
}

/// The targets an action names.
fn targets_of(action: &mut Action) -> &mut Vec<Target> {
    match action {
        Action::CastSpell { targets, .. } | Action::ActivateAbility { targets, .. } | Action::ActivateLoyaltyAbility { targets, .. } => targets,
        other => panic!("{other:?} has no targets"),
    }
}

/// The board on which `who` casts or activates `asker`, or it triggers: in
/// their own main phase with nothing on the stack for what is done as a
/// sorcery is; in the other player's, with a creature spell and an instant of
/// theirs on the stack, for the rest; for what asks for an attacker once
/// `attack`'s two creatures have attacked and nothing blocks; and for a
/// triggered ability where it triggers.
fn board(asker: &Asker, who: PlayerId, guard: Guard, attack: PlayerId, crowd: &Crowd) -> Board {
    let combat = asker.modes.iter().flatten().any(|w| w.words.contains("attacking"));
    let when = match asker.how { How::Trigger(w) => Some(w), _ => None };
    let (step, active) = match when {
        Some(When::Upkeep) => (Step::EndStep, other(who)),
        Some(When::EndStep) => (Step::PostcombatMain, who),
        Some(_) => (Step::PrecombatMain, who),
        None if combat => (Step::PrecombatMain, attack),
        None => (Step::PrecombatMain, if asker.any_time { other(who) } else { who }),
    };
    let mut g = Game::new(step, active);
    let face = face_of;
    let mut world = World { things: Vec::new(), orbs: Vec::new(), wards: Vec::new() };
    let mut shielded = Vec::new();
    for p in [P0, P1] {
        for name in crowd.creatures.iter().chain(crowd.others) {
            let (front, is_back) = front_of(name);
            let id = g.put(front, p);
            if is_back {
                let o = g.state.get_object_mut(id).unwrap();
                (o.is_transformed, o.name) = (true, name.to_string());
            }
            world.things.push(Thing::new(id, face(name), Zone::Battlefield, p));
            match *name {
                "Forest" => g.state.get_object_mut(id).unwrap().tapped = true,
                "Pacifism" => {
                    let on = world.things.iter().find(|t| t.controller == p && t.name == "Doomed Traveler").unwrap().id;
                    g.state.get_object_mut(id).unwrap().attached_to = Some(on);
                }
                "Garruk Relentless" | "Liliana of the Veil" => set_loyalty(&mut g.state, id, 7),
                SHIELDED => shielded.push(id),
                _ => {}
            }
        }
        let id = token(&mut g, &spirit_token(), p);
        world.things.push(Thing::new(id, &spirit_token(), Zone::Battlefield, p));
        for name in crowd.buried {
            let id = g.graveyard(name, p);
            world.things.push(Thing::new(id, face(name), Zone::Graveyard, p));
        }
        for name in crowd.exiled {
            let id = g.graveyard(name, p);
            let reg = Rc::clone(&g.reg);
            g.state.move_object(id, Zone::Exile, &reg);
            world.things.push(Thing::new(id, face(name), Zone::Exile, p));
        }
        let held = g.hand("Grizzly Bears", p);
        let deck = stock_library_with(&mut g.state, &g.reg, p, "Grizzly Bears", 3)[0];
        stock_library_with(&mut g.state, &g.reg, p, "Curse of the Pierced Heart", 1);
        if crowd.more {
            for (id, zone) in [(held, Zone::Hand), (deck, Zone::Library)] { world.things.push(Thing::new(id, face("Grizzly Bears"), zone, p)); }
        }
    }

    // What is cast or activated, or whose ability is.
    let (front, back) = &printed()[&asker.card];
    let of = if asker.back { back.as_ref().unwrap() } else { front };
    let corpse = world.things.iter().find(|t| t.controller == who && there(t) && t.name == asker.on).unwrap().clone();
    let source = match asker.how {
        How::Spell => Thing::new(g.hand(&asker.card, who), of, Zone::Stack, who),
        How::Flashback => Thing::new(g.graveyard(&asker.card, who), of, Zone::Stack, who),
        // The creature it equips has the ability, and is its source.
        How::Given if of.subtypes.iter().any(|s| s == "Equipment") => {
            let id = g.put(&asker.card, who);
            g.state.get_object_mut(id).unwrap().attached_to = Some(corpse.id);
            world.things.push(Thing::new(id, of, Zone::Battlefield, who));
            corpse
        }
        How::Given => {
            let id = enters_as_copy_of(&mut g.state, &g.reg, &asker.card, who, Some(corpse.id));
            Thing { id, one_face: true, ..corpse }
        }
        How::Loyalty(_) => world.things.iter().find(|t| t.controller == who && there(t) && t.name == asker.card).unwrap().clone(),
        How::Trigger(When::Enters) => Thing::new(g.hand(&asker.card, who), of, Zone::Battlefield, who),
        How::Ability(_) | How::Trigger(_) => {
            let id = g.put(&asker.card, who);
            if asker.back {
                let o = g.state.get_object_mut(id).unwrap();
                (o.is_transformed, o.name) = (true, of.name.clone());
            }
            Thing::new(id, of, Zone::Battlefield, who)
        }
    };
    if !world.things.iter().any(|t| t.id == source.id) { world.things.push(source.clone()); }
    let (word, from) = card_type(&source);
    for id in shielded { do_it(&mut g.state, &CARDS.with(Rc::clone), &obj(id), Change::Protected, from, 'R'); world.changed(&obj(id), Change::Protected, &word, 'R'); }
    let color = source.colors.first().copied().unwrap_or('R');
    for (name, changes) in crowd.changed {
        for p in [P0, P1] {
            let id = g.put(name, p);
            world.things.push(Thing::new(id, face(name), Zone::Battlefield, p));
            for &c in *changes {
                do_it(&mut g.state, &CARDS.with(Rc::clone), &obj(id), c, from, color);
                world.changed(&obj(id), c, &word, color);
            }
            // Four cards in hand and the one that is cast: three once it is
            // on the stack, where its targets are chosen (CR 601.2a, 601.2c).
            if *name == "Sturmgeist" {
                for _ in 0..2 { g.hand("Grizzly Bears", p); }
                world.thing_mut(id).power = 3;
            }
        }
    }
    match guard {
        Guard::No => {}
        Guard::Orb(p) => {
            let id = g.put("Witchbane Orb", p);
            world.things.push(Thing::new(id, face("Witchbane Orb"), Zone::Battlefield, p));
            world.orbs.push(p);
        }
        Guard::Ward(p) => {
            g.put(&ward(color_of(color)), p);
            world.wards.push((p, color));
        }
    }

    let theirs = asker.any_time && !combat && when.is_none();
    let spells = theirs.then(|| ["Coral Merfolk", "Lightning Bolt"].map(|name| g.hand(name, other(who))));
    let twice = (when == Some(When::CastFromGraveyard)).then(|| g.graveyard("Think Twice", who));
    for p in [P0, P1] { g.floats(p, 12); }
    g.start();
    // No Werewolf turns in the upkeep: a spell was cast the turn before.
    if when == Some(When::Upkeep) { g.state.num_spells_cast_this_turn.insert(other(who), 1); }
    // "If a creature died this turn", where the words ask for it.
    g.state.creature_died_this_turn = when.is_some() && asker.said.contains("if a creature died this turn");
    if let Some([merfolk, bolt]) = spells {
        g.cast(other(who), merfolk, &[]);
        let aim = match guard { Guard::No => other(who), Guard::Orb(p) | Guard::Ward(p) => other(p) };
        g.cast(other(who), bolt, &[Target::Player(aim)]);
        g.pass();
        for (id, name) in [(merfolk, "Coral Merfolk"), (bolt, "Lightning Bolt")] {
            world.things.push(Thing::new(id, face(name), Zone::Stack, other(who)));
        }
    }
    if combat || when == Some(When::Attacks) {
        let two: Vec<ObjectId> = if combat {
            world.things.iter().filter(|t| t.controller == attack && there(t) && ["Markov Patrician", "Grizzled Outcasts"].contains(&t.name.as_str()))
                .map(|t| t.id).collect()
        } else { vec![source.id] };
        while !matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { g.pass(); }
        // A Galvanic Juggernaut attacks if it can.
        let must: Vec<ObjectId> = world.things.iter().filter(|t| t.controller == active && there(t) && t.name == "Galvanic Juggernaut").map(|t| t.id).collect();
        let all: Vec<ObjectId> = two.into_iter().chain(must).collect();
        g.act(active, &Action::DeclareAttackers { attackers: all.iter().map(|&a| (a, other(active))).collect(), planeswalker_attacks: vec![] });
        for t in &mut world.things { t.attacking = all.contains(&t.id); }
        if combat {
            while !matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareBlockers { .. })) { g.pass(); }
            g.act(other(attack), &Action::DeclareBlockers { assignments: vec![] });
            // What floated in the main phase is gone (CR 500.5).
            for p in [P0, P1] { g.floats(p, 12); }
            g.give_priority(who);
        }
    }
    let bystander = world.things.iter().find(|t| t.controller == who && t.name == "Grizzled Outcasts").map(|t| t.id);
    let mut dies = |g: &mut Game, id: ObjectId| {
        g.interrupt(move |s, r| { mtg_engine::destruction::sacrifice(s, id, r); });
        done_to(world.things.iter_mut().find(|t| t.id == id).unwrap(), Change::Into(Zone::Graveyard), "");
    };
    match when {
        None | Some(When::Attacks) => {}
        Some(When::Enters) => { g.cast(who, source.id, &[]); g.pass(); g.pass(); }
        Some(When::Dies) => dies(&mut g, source.id),
        Some(When::AnotherDies) => dies(&mut g, bystander.unwrap()),
        Some(When::Upkeep | When::EndStep) => {
            while g.state.awaiting_action.is_none() { g.pass(); }
            // What triggers with it is under it.
            if let ResolutionChoiceKind::ChooseTriggerOrder { indices, details, .. } = g.prompt().1 {
                let mut order: Vec<usize> = (0..indices.len()).collect();
                order.sort_by_key(|&i| details[i].source == source.id);
                g.answer(ResolvedChoice::ChosenOrder(order));
            }
        }
        Some(When::CastFromGraveyard) => {
            g.cast(who, twice.unwrap(), &[]);
            world.things.push(Thing::new(twice.unwrap(), face("Think Twice"), Zone::Stack, who));
        }
    }
    let card = |id: CardId| g.reg.get(id).unwrap();
    let (begin, req) = if when.is_some() {
        // What it may be aimed at is what the words say.
        let ResolutionChoiceKind::ChooseTarget { options, effect: PendingEffect::AttachTargetToPendingTrigger, .. } = g.prompt().1 else {
            panic!("{asker:?} waits for its target: {}", g.asked())
        };
        assert_eq!(g.prompt().0, who);
        let one = &asker.modes[0];
        let mut legal: Vec<Target> = world.all().into_iter().filter(|t| world.all_of(one, std::slice::from_ref(t), who, &source).is_ok()).collect();
        let mut offered = options.clone();
        for list in [&mut legal, &mut offered] { list.sort_by_key(|t| format!("{t:?}")); }
        assert_eq!(world.names(&offered), world.names(&legal), "{asker:?}: what is offered, and what may be aimed at");
        (None, None)
    } else {
        assert_eq!(g.holder(), who, "{asker:?}: {}", g.asked());
        assert_eq!(g.state.stack.len(), if theirs { 2 } else { 0 });
        // The engine's offers of it: of the abilities with a target, the nth.
        let legal = g.legal();
        let nth = match asker.how { How::Ability(n) | How::Loyalty(n) => n, _ => 0 };
        let index = |a: &Action| match a {
            Action::CastSpell { object_id, .. } if *object_id == source.id => Some(0),
            Action::ActivateAbility { object_id, ability_index, targets, .. }
            | Action::ActivateLoyaltyAbility { object_id, ability_index, targets } if *object_id == source.id && !targets.is_empty() => Some(*ability_index),
            _ => None,
        };
        let abilities: BTreeSet<usize> = legal.actions.iter().filter_map(index).collect();
        let own_life = |a: &&Action| !asker.itself || matches!(a, Action::ActivateAbility { sacrifice: Some(id), .. } if *id == source.id);
        let begin = abilities.iter().nth(nth).map(|&this| legal.actions.iter().find(|a| index(a) == Some(this) && own_life(a)).unwrap().clone());
        let begin = begin.unwrap_or_else(|| {
            // Offered only where there is a target for it. Else it is begun as
            // it would be if nobody were out of reach.
            assert_ne!(guard, Guard::No, "{asker:?} is not offered: {:?}", legal.actions);
            assert!(asker.modes.iter().all(|m| world.all().iter().all(|t| world.one(&m[0], t, &[], who, &source).is_err())),
                "{asker:?} is not offered, and has a target: {:?}", legal.actions);
            board(asker, who, Guard::No, attack, crowd).begin.expect("it is cast or activated")
        });
        let this = index(&begin).unwrap_or(0);
        let own = g.state.get_object(source.id).unwrap().card_id;
        let req = match &begin {
            Action::CastSpell { .. } => card(own).target_requirement(),
            Action::ActivateAbility { source_card_id, .. } => {
                let by = [source_card_id.unwrap_or(own), g.reg.get_id_by_name(&asker.card).unwrap()];
                by.iter().flat_map(|&c| card(c).activated_abilities(&g.state, source.id, &g.reg))
                    .find(|a| a.ability_index == this).unwrap().target_requirement.unwrap()
            }
            _ => card(own).loyalty_abilities(&g.state, source.id).into_iter().find(|a| a.ability_index == this).unwrap().target_requirement.unwrap(),
        };
        (Some(begin), Some(req))
    };
    let asks: Vec<Vec<String>> = match &req {
        None => vec![],
        Some(TargetRequirement::ModalChoice(modes)) => modes.iter().map(instances).collect(),
        Some(one) => vec![instances(one)],
    };
    if req.is_some() {
        assert_eq!(asks.iter().map(Vec::len).collect::<Vec<_>>(), asker.modes.iter().map(Vec::len).collect::<Vec<_>>(),
            "{asker:?}: {req:?} is of as many instances of the word \"target\"");
    }
    let before = whole(&g.state);
    Board { g, world, source, begin, mana: symbols(&asker.cost), before, asks }
}

/// What a requirement asks, one for each instance of the word "target": two
/// that are one ("two target Zombie cards") once.
fn instances(req: &TargetRequirement) -> Vec<String> {
    match req {
        TargetRequirement::TwoTargets(a, b) => {
            let mut out = [instances(a), instances(b)].concat();
            out.dedup();
            out
        }
        TargetRequirement::UpToTargets(_, inner) => instances(inner),
        one => vec![format!("{one:?}")],
    }
}

/// The mana a cost asks for, X being 1.
fn symbols(cost: &str) -> u32 {
    cost.split('{').skip(1).map(|s| s.split('}').next().unwrap()).filter(|s| *s != "T")
        .map(|s| s.parse().unwrap_or(1)).sum()
}

/// The whole game, as it is saved, but the records kept of its submissions:
/// the log, how many there were, the events since the last of them and how
/// far those are read. What an action that was no action leaves as it was.
fn whole(state: &GameState) -> String {
    let mut s = state.clone();
    s.game_log.clear();
    s.submit_seq = 0;
    s.forget_events();
    serde_json::to_string(&s).expect("a game is saved")
}

/// Two games of [`whole`] are one: where they first part is said, if not.
#[track_caller]
fn unchanged(is: &str, was: &str, what: &dyn std::fmt::Display) {
    if is == was { return; }
    let at = is.bytes().zip(was.bytes()).position(|(a, b)| a != b).unwrap_or(is.len().min(was.len()));
    let around = |s: &str| String::from_utf8_lossy(&s.as_bytes()[at.saturating_sub(120)..(at + 80).min(s.len())]).into_owned();
    panic!("{what}\n  is: ..{}..\n was: ..{}..", around(is), around(was));
}

/// What a player sees of a game: where every object is and whose, tapped,
/// turned over, its counters and its damage; each player's life, pool and
/// piles; the stack; whose turn and step it is, who has priority and how many
/// have passed; and that nothing is asked, begun or waiting. Quicker than
/// [`whole`], for every one of many thousand games.
fn the_same(a: &GameState, b: &GameState) -> bool {
    a.objects.len() == b.objects.len()
        && a.objects.values().zip(b.objects.values()).all(|(x, y)| x.id == y.id && x.zone == y.zone && x.controller == y.controller
            && x.tapped == y.tapped && x.is_transformed == y.is_transformed && x.damage_marked == y.damage_marked
            && x.zone_change_count == y.zone_change_count && x.counters == y.counters && x.targets == y.targets
            && x.abilities_activated_this_turn == y.abilities_activated_this_turn)
        && a.players.iter().zip(&b.players).all(|(x, y)| x.life == y.life && x.mana_pool == y.mana_pool
            && x.library_order == y.library_order && x.graveyard_order == y.graveyard_order)
        && a.stack.len() == b.stack.len() && a.stack_puts == b.stack_puts
        && (a.active_player, a.step, a.turn_number, a.priority_player, a.consecutive_passes, a.rng_state, a.next_object_id)
            == (b.active_player, b.step, b.turn_number, b.priority_player, b.consecutive_passes, b.rng_state, b.next_object_id)
        && a.until_end_of_turn.len() == b.until_end_of_turn.len()
        && a.awaiting_action.is_none() && a.pending_spell_cast.is_none() && a.pending_ability_effect.is_none()
        && a.pending_triggers.len() == b.pending_triggers.len()
}

fn floating(state: &GameState, who: PlayerId) -> u32 {
    MANA.iter().map(|&m| state.get_player(who).mana_pool.get(m)).sum()
}

/// What the lists named have come to: for each thing a requirement of the
/// engine's asks of a target, whether some list had one that is it and some
/// one that is not; and what was wrong with those refused.
#[derive(Default)]
struct Tally {
    met: BTreeMap<String, [usize; 2]>,
    words: BTreeMap<String, [usize; 2]>,
    wrong: BTreeMap<Wrong, usize>,
    /// How often something was taken that has hexproof or protection, which
    /// did not matter there: as its controller's own, as a card in a
    /// graveyard, and against another source.
    past: BTreeMap<&'static str, usize>,
    taken: usize,
    asked: usize,
    /// The refusals the whole game has been compared for: one for each
    /// thing wrong with each spell or ability.
    whole: BTreeSet<(String, Wrong)>,
}

/// The rest a cast or an activation asks once it is begun, answered: how many
/// targets, none more; an X, 1; the cards to exile, as few as may be.
fn answered(state: &GameState, reg: &CardRegistry) -> GameState {
    let mut state = state.clone();
    while let Some(AwaitingAction::ResolutionChoice { choice, .. }) = &state.awaiting_action {
        let answer = match choice {
            ResolutionChoiceKind::ChooseTargetSet { .. } => ResolvedChoice::ChosenTargetSet(vec![]),
            ResolutionChoiceKind::ChooseXFunding { options, .. } =>
                ResolvedChoice::XFunding(mtg_engine::funding::allocate_for_x(options, 1).0),
            ResolutionChoiceKind::ChooseExileFromGraveyard { options, min, .. } =>
                ResolvedChoice::ChosenExileSet(options[..(*min).max(1)].to_vec()),
            other => panic!("asked {other:?}"),
        };
        state = engine::submit_action(&state, &Action::ResolveChoice { choice: answer }, reg);
    }
    state
}

/// `who` names `list` as the targets, by hand and past the loop, which would
/// not hear of what it did not offer. What the words allow is done, over what
/// is on the stack, at those targets in that order, and paid for (CR 601.2c,
/// 602.2b); what they do not leaves the game as it was (734.1, 734.2).
fn named_by_hand(b: &Board, asker: &Asker, who: PlayerId, list: &[Target], tally: &mut Tally) {
    let legal = b.world.mode(&asker.modes, list, who, &b.source);
    let mut action = b.begin.clone().expect("it is cast or activated");
    *targets_of(&mut action) = list.to_vec();
    let reg = &b.g.reg;
    let mut after = engine::submit_action(&b.g.state, &action, reg);
    let what = |after: &GameState| format!("{asker:?}, p{}'s, at {}: {legal:?}\n{:?}", who.0, b.world.names(list),
        after.game_log.iter().rev().take(4).map(|e| e.message.clone()).collect::<Vec<_>>());

    // Too short a list may be asked about, if it is right as far as it goes:
    // then it is given up. One that is long enough and could be longer is
    // asked how many more, and none is the answer.
    if let Some(AwaitingAction::ResolutionChoice { player, choice: ResolutionChoiceKind::ChooseTargetSet { fixed, .. }, .. }) = &after.awaiting_action {
        assert_eq!((*player, fixed.as_slice()), (who, list), "{}", what(&after));
        let could_go_on = asker.modes.iter().any(|m| list.len() < m.iter().map(|w| w.most).sum::<usize>()
            && list.iter().zip(m).all(|(t, w)| b.world.one(w, t, list, who, &b.source).is_ok()));
        assert!(could_go_on, "it is asked for the rest of a list that is wrong already: {}", what(&after));
        tally.asked += 1;
        if legal.is_err() { after = engine::submit_action(&after, &Action::ResolveChoice { choice: ResolvedChoice::CancelCast }, reg); }
    }

    match legal {
        Ok(mode) => {
            let after = answered(&after, reg);
            assert_eq!(after.stack.len(), b.g.state.stack.len() + 1, "it is on the stack: {}", what(&after));
            let (it, targets) = match after.stack.last().unwrap() {
                StackEntry::Spell(id) => (*id, after.get_object(*id).unwrap().targets.clone()),
                StackEntry::Ability { source_id, targets, .. } => (*source_id, targets.clone()),
                other => panic!("{}: {other:?}", what(&after)),
            };
            assert_eq!((it, targets.as_slice()), (b.source.id, list), "{}", what(&after));
            assert_eq!(floating(&b.g.state, who) - floating(&after, who), b.mana, "{} is paid: {}", asker.cost, what(&after));
            let source = after.get_object(b.source.id).unwrap();
            if asker.cost.contains("{T}") { assert!(source.tapped || source.zone != Zone::Battlefield, "{}", what(&after)); }
            for id in given_up(&action, asker, &b.source) {
                let of = |s: &GameState| s.get_object(id).filter(|o| o.zone == Zone::Battlefield).map(|o| o.controller);
                assert_eq!((of(&b.g.state), of(&after)), (Some(who), None), "it is sacrificed: {}", what(&after));
            }
            tally.taken += 1;
            for t in list {
                let Target::Object(id) = t else { continue };
                let t = b.world.thing(*id);
                let past = if there(t) && t.hexproof { "one's own hexproof" }
                    else if there(t) && !t.from.is_empty() { "protection from another source" }
                    else if t.hexproof && t.owner != who { "a card's hexproof" }
                    else { continue };
                *tally.past.entry(past).or_default() += 1;
            }
            for i in 0..reached(&asker.modes[mode], list.len()) {
                tally.met.entry(b.asks[mode][i].clone()).or_default()[1] += 1;
                tally.words.entry(asker.modes[mode][i].words.clone()).or_default()[1] += 1;
            }
        }
        Err((mode, i, wrong)) => {
            assert!(the_same(&after, &b.g.state), "nothing has changed: {}", what(&after));
            if tally.whole.insert((format!("{asker:?}"), wrong)) { unchanged(&whole(&after), &b.before, &what(&after)); }
            *tally.wrong.entry(wrong).or_default() += 1;
            if !matches!(wrong, Wrong::TooFew | Wrong::TooMany | Wrong::Twice) {
                tally.met.entry(b.asks[mode][i].clone()).or_default()[0] += 1;
                tally.words.entry(asker.modes[mode][i].words.clone()).or_default()[0] += 1;
            }
        }
    }
}

/// How many of the instances of the word a list of so many targets has one
/// for.
fn reached(mode: &[Want], targets: usize) -> usize {
    (0..mode.len()).filter(|&i| mode[..i].iter().map(|w| w.most).sum::<usize>() < targets).count()
}

/// The permanents sacrificed for `action`, read off its cost: the one it
/// names for "Sacrifice a creature", else the source itself.
fn given_up(action: &Action, asker: &Asker, source: &Thing) -> Vec<ObjectId> {
    let Some(at) = asker.cost.find("Sacrifice ") else { return vec![] };
    let what = &asker.cost[at + "Sacrifice ".len()..];
    if what.starts_with("a creature") {
        let Action::ActivateAbility { sacrifice: Some(id), .. } = action else { panic!("no creature named: {action:?}") };
        vec![*id]
    } else if asker.how == How::Given {
        // The Torch, not who has the ability.
        vec![]
    } else {
        assert!(what.starts_with("this ") || what.starts_with(&asker.card), "{}", asker.cost);
        vec![source.id]
    }
}

/// Play the lists `pick` makes of a board, for each spell and ability
/// `among`, each player and each guard `guards` names; the last board is
/// kept, the lists being the last thing left open.
fn play_lists(range: &str, among: &[Asker], guards: &[Guard], crowd: &Crowd, pick: impl Fn(&mut Every, &Board, &Asker, PlayerId) -> Vec<Target>) -> Tally {
    let tally = RefCell::new(Tally::default());
    let boards = Boards::default();
    every(range, |e| {
        let i = e.of(among.len());
        let asker = &among[i];
        let who = e.of(2);
        let guard = e.of(guards.len());
        let b = boards.of((i, who, guard, attacks(e, asker)), asker, guards[guard], crowd);
        let who = [P0, P1][who];
        let list = pick(e, &b, asker, who);
        named_by_hand(&b, asker, who, &list, &mut tally.borrow_mut());
    });
    let tally = tally.into_inner();
    println!("taken {}, asked for the rest {}, refused for {:?}, past {:?}", tally.taken, tally.asked, tally.wrong, tally.past);
    tally
}

impl Tally {
    /// Each description of a target of a mode with so many targets, and each
    /// thing the engine asks for it, has been taken of one and refused of
    /// another; and each of `wrong` has been a reason.
    fn both_ways(&self, among: &[Asker], targets: usize, wrong: &[Wrong]) {
        let of = |m: &Vec<Want>| (m.iter().map(|w| w.least).sum::<usize>()..=m.iter().map(|w| w.most).sum()).contains(&targets);
        for w in among.iter().flat_map(|a| &a.modes).filter(|m| of(m)).flat_map(|m| &m[..reached(m, targets)]) {
            let [no, yes] = self.words.get(&w.words).copied().unwrap_or_default();
            assert!(no > 0 && yes > 0, "\"target {}\": {yes} taken, {no} refused", w.words);
        }
        for (asks, [no, yes]) in &self.met { assert!(*no > 0 && *yes > 0, "{asks}: {yes} taken, {no} refused"); }
        for w in wrong { assert!(self.wrong.contains_key(w), "nothing was refused for {w:?}: {:?}", self.wrong); }
    }
}

/// Whose attack it is, for what asks for an attacker.
fn attacks(e: &mut Every, asker: &Asker) -> usize {
    if asker.modes.iter().flatten().any(|w| w.words.contains("attacking")) { e.of(2) } else { 0 }
}

/// The last board made, for the games one after another that begin there.
#[derive(Default)]
struct Boards(RefCell<Option<([usize; 4], Rc<Board>)>>);

impl Boards {
    fn of(&self, (i, who, guard, attack): (usize, usize, usize, usize), asker: &Asker, g: Guard, crowd: &Crowd) -> Rc<Board> {
        let key = [i, who, guard, attack];
        let mut kept = self.0.borrow_mut();
        match &*kept {
            Some((k, b)) if *k == key => Rc::clone(b),
            _ => {
                let b = Rc::new(board(asker, [P0, P1][who], g, [P0, P1][attack], crowd));
                *kept = Some((key, Rc::clone(&b)));
                b
            }
        }
    }
}

const GUARDS: [Guard; 5] = [Guard::No, Guard::Orb(P0), Guard::Orb(P1), Guard::Ward(P0), Guard::Ward(P1)];

/// The most targets `asker` has.
fn most(asker: &Asker) -> usize {
    asker.modes.iter().map(|m| m.iter().map(|w| w.most).sum()).max().unwrap()
}

/// CR 601.2c: "The player announces their choice of an appropriate object or
/// player for each target the spell requires"; 602.2b, the same for an
/// ability; 115.4, 109.2, 115.2, 109.2a, 109.2b what the words mean, 702.11b,
/// 702.11c and 702.16b what is out of reach of them, 113.6 that a card in a
/// graveyard is not, 115.5 that a spell is no target of its own.
#[test]
fn every_one_thing_named_as_a_target_is_taken_exactly_if_the_words_allow_it() {
    let among = cast_or_activated();
    let tally = play_lists(&format!("each of the {} spells, casts by flashback, activated and loyalty abilities of the pool \
        that have a target, either player's, with a Witchbane Orb, or protection from the source, of either player's or \
        neither, at no target and at each one thing of a board with each kind of thing for each player, their graveyards, \
        exile, a hand, a library and the stack, and at each player", among.len()),
        &among, &GUARDS, &ALL, |e, b, _, _| {
            let all = b.world.all();
            match e.of(all.len() + 1) { 0 => vec![], i => vec![all[i - 1].clone()] }
        });
    use Wrong::*;
    tally.both_ways(&among, 1, &[TooFew, Itself, PlayerOrObject, Kind, Zone, Whose, Hexproof, PlayerHexproof, Protection, PlayerProtection]);
    assert_eq!(tally.past.len(), 3, "{:?}", tally.past);
}

/// What the words ask is asked of a creature as it is, and not as its card
/// has it (CR 109.3, 613); and "you control" and hexproof of who controls it,
/// and not of whose card it is (CR 109.4, 702.11b).
#[test]
fn every_creature_that_is_not_what_its_card_says_is_taken_as_a_target_exactly_if_the_words_allow_what_it_is() {
    let among = cast_or_activated();
    let tally = play_lists(&format!("each of the {} spells, casts by flashback, activated and loyalty abilities of the pool that have a \
        target, either player's, at each of six creatures of each player's cards: one with more power and flying until end of turn, one \
        with less power, one that has lost flying, one that is a black Vampire, one with hexproof that the other player controls, and a \
        Sturmgeist with three cards in its controller's hand beside the one cast", among.len()),
        &among, &[Guard::No], &CHANGED, |e, b, _, _| {
            let names = CHANGED.changed.iter().map(|(name, _)| *name);
            let there: Vec<Target> = names.flat_map(|n| b.world.things.iter().filter(move |t| there(t) && t.name == n).map(|t| obj(t.id))).collect();
            assert_eq!(there.len(), 2 * CHANGED.changed.len());
            vec![e.one(&there)]
        });
    for w in ["creature with power 4 or greater", "creature with flying", "Vampire", "nonblack creature", "creature you control"] {
        let [no, yes] = tally.words[w];
        assert!(no > 0 && yes > 0, "\"target {w}\": {yes} taken, {no} refused");
    }
    assert!(tally.wrong.contains_key(&Wrong::Hexproof) && tally.past.contains_key("one's own hexproof"), "{:?}, {:?}", tally.wrong, tally.past);
}

/// Those of the pool that may have two targets or more.
fn with_two() -> Vec<Asker> { cast_or_activated().into_iter().filter(|a| most(a) >= 2).collect() }

/// CR 601.2c, 700.2a: how many. CR 115.3: "The same target can't be chosen
/// multiple times for any one instance of the word 'target' on a spell or
/// ability."
#[test]
fn every_two_things_named_as_targets_are_taken_exactly_if_the_words_allow_them() {
    let among = with_two();
    let tally = play_lists(&format!("each of the {} spells of the pool that may have two targets or more, casts by flashback too, either player's, at \
        each thing of a board and each player, and each again, the same one too", among.len()),
        &among, &[Guard::No], &ALL, |e, b, _, _| {
            let all = b.world.all();
            vec![all[e.of(all.len())].clone(), all[e.of(all.len())].clone()]
        });
    use Wrong::*;
    tally.both_ways(&among, 2, &[Twice, Itself, PlayerOrObject, Kind, Zone, Whose, Hexproof, Protection]);
}

/// The same: as many as the words ask and no more.
#[test]
fn every_three_things_named_as_targets_are_taken_exactly_if_the_words_allow_them() {
    let among = with_two();
    let tally = play_lists(&format!("each of the {} spells of the pool that may have two targets or more, casts by flashback too, either player's, at \
        each three things in order, one again too, of a board with two creatures, a token, two cards in a graveyard and one in exile for each \
        player, and of the players", among.len()),
        &among, &[Guard::No], &SMALL, |e, b, _, _| {
            let all = b.world.all();
            (0..3).map(|_| all[e.of(all.len())].clone()).collect()
        });
    use Wrong::*;
    tally.both_ways(&among, 3, &[TooMany, Twice, PlayerOrObject, Zone, Whose]);
}

/// "Target player shuffles up to three target cards from their graveyard into
/// their library": none, one, two or three cards of that player's graveyard.
#[test]
fn every_player_and_up_to_four_cards_named_are_taken_exactly_if_memorys_journey_allows_them() {
    let among: Vec<Asker> = cast_or_activated().into_iter().filter(|a| a.card == "Memory's Journey").collect();
    assert_eq!(among.len(), 2, "from hand and by flashback");
    let tally = play_lists("Memory's Journey, cast from hand or by flashback, either player's, at each player and none to four of eight cards \
        in graveyards, four of each player's, in every order and one again too", &among, &[Guard::No],
        &Crowd { buried: &["Walking Corpse", "Grizzly Bears", "Lightning Bolt", "Forest"], ..SMALL }, |e, b, _, _| {
            let cards: Vec<Target> = b.world.things.iter().filter(|t| t.zone == Zone::Graveyard).map(|t| obj(t.id)).collect();
            assert_eq!(cards.len(), 8);
            let mut list = vec![Target::Player([P0, P1][e.of(2)])];
            for _ in 0..e.of(5) { list.push(cards[e.of(8)].clone()); }
            list
        });
    assert_eq!(tally.wrong.keys().copied().collect::<Vec<_>>(), [Wrong::TooMany, Wrong::Twice, Wrong::Whose]);
    assert_eq!(tally.taken, 2 * 2 * 2 * (1 + 4 + 4 * 3 + 4 * 3 * 2), "none, one, two and three of the four, in every order");
}

/// "Target" is one: a second is not taken, legal or not, the first one again
/// neither.
#[test]
fn every_second_thing_named_where_the_words_ask_for_one_target_is_refused() {
    let among: Vec<Asker> = cast_or_activated().into_iter().filter(|a| most(a) == 1).collect();
    let tally = play_lists(&format!("each of the {} spells, casts by flashback, activated and loyalty abilities of the pool that have one target, \
        either player's, at one of each kind of what the words allow, and then at each thing of a board with an artifact, an enchantment, a \
        planeswalker, a land, two creatures, a token, cards in graveyards and exile and spells, and at each player", among.len()),
        &among, &[Guard::No], &Crowd { others: &["Forest", "Ghoulcaller's Bell", "Heretic's Punishment", "Garruk Relentless", "Liliana of the Veil"], ..SMALL },
        |e, b, asker, who| {
            let mode = e.of(asker.modes.len());
            let one = e.one(&one_of_each(&b.world, &asker.modes[mode][0], &[], who, &b.source));
            vec![one, e.one(&b.world.all())]
        });
    assert_eq!((tally.taken, tally.wrong.keys().copied().collect::<Vec<_>>()), (0, vec![Wrong::TooMany]));
}

// ------------------------------------------------------ as it resolves

/// "Interruption", {0}, an instant of the test's own: what it does is what
/// the test says as it is cast. So whatever a card could do while a spell or
/// an ability waits is done where a card would do it, as something resolves
/// above it.
struct Interruption;

type Doing = Box<dyn Fn(&mut GameState, &CardRegistry)>;

thread_local! {
    static DOES: RefCell<Option<Doing>> = const { RefCell::new(None) };
}

impl CardBehavior for Interruption {
    fn card_data(&self) -> CardData {
        CardData {
            name: "Interruption".into(),
            cost: Some(ManaCost::new(vec![])),
            card_types: vec![CardType::Instant],
            oracle_text: "The test says what this does.".into(),
            ..Default::default()
        }
    }
    fn on_resolve(&self, state: &mut GameState, _: ObjectId, _: &[Target], registry: &CardRegistry) {
        let does = DOES.with(|d| d.borrow_mut().take()).expect("the test has said what it does");
        does(state, registry);
    }
}

impl Game {
    /// Who has priority casts an Interruption that does `this`, and it
    /// resolves.
    fn interrupt(&mut self, this: impl Fn(&mut GameState, &CardRegistry) + 'static) {
        let who = self.holder();
        let card = self.hand("Interruption", who);
        DOES.with(|d| *d.borrow_mut() = Some(Box::new(this)));
        let mut done = 0;
        self.run(|s, p, legal| {
            done += 1;
            assert!(done > 3 || s.awaiting_action.is_none(), "{:?}", s.awaiting_action);
            match done {
                1 => legal.actions.iter().find(|a| p == who && matches!(a, Action::CastSpell { object_id, .. } if *object_id == card)).cloned(),
                2 | 3 => Some(Action::PassPriority),
                _ => None,
            }
        });
        assert!(DOES.with(|d| d.borrow().is_none()), "it resolved: {}", self.asked());
    }

    /// The same, and whatever that triggers resolves too, above what waited
    /// before and has not left the stack by it.
    fn meanwhile(&mut self, this: impl Fn(&mut GameState, &CardRegistry) + 'static) {
        let waited = self.state.stack.clone();
        self.interrupt(this);
        let gone = waited.iter().filter_map(StackEntry::as_spell).filter(|&id| !self.state.stack.iter().any(|e| e.as_spell() == Some(id))).count();
        self.resolve_down_to(waited.len() - gone);
    }

    /// On until so many wait on the stack and a player has priority, each
    /// question on the way answered as [`settled`] says.
    fn resolve_down_to(&mut self, n: usize) {
        if self.state.awaiting_action.is_none() && self.state.stack.len() <= n { return; }
        let spared = std::mem::take(&mut self.spared);
        let mut steps = 0;
        self.run(|s, _, legal| {
            steps += 1;
            assert!(steps < 100, "never down to {n}: {:?} with {:?}", s.stack, s.awaiting_action);
            match s.awaiting_action {
                None if s.stack.len() <= n => None,
                None => Some(Action::PassPriority),
                Some(_) => Some(settled(s, legal, &spared)),
            }
        });
        self.spared = spared;
    }
}

/// The question asked is answered: yes to a "may", no to a payment that would
/// stop what is done, the first of what may be chosen, and none of `spared` if
/// there is another, and as many as may be.
fn settled(s: &GameState, legal: &LegalActions, spared: &[Target]) -> Action {
    let Some(AwaitingAction::ResolutionChoice { choice, .. }) = &s.awaiting_action else { panic!("asked {:?}", s.awaiting_action) };
    let choice = match choice {
        ResolutionChoiceKind::YesNo { .. } => ResolvedChoice::YesNoDecision(true),
        ResolutionChoiceKind::PayOrNot { .. } => ResolvedChoice::PayDecision(false),
        ResolutionChoiceKind::ChooseTarget { options, .. } =>
            ResolvedChoice::ChosenTarget(Some(options.iter().find(|t| !spared.contains(t)).unwrap_or(&options[0]).clone())),
        ResolutionChoiceKind::ChooseCardFromHand { cards, .. } => ResolvedChoice::ChosenCard(cards[0]),
        ResolutionChoiceKind::ChooseFromLibrary { options, .. } => ResolvedChoice::ChosenCard(options[0]),
        ResolutionChoiceKind::ChooseObjectSet { options, max, .. } => ResolvedChoice::ChosenObjectSet(options[..(*max).min(options.len())].to_vec()),
        ResolutionChoiceKind::DividePermanentsIntoPiles { permanents, .. } => ResolvedChoice::ChosenSubset(permanents.clone()),
        ResolutionChoiceKind::ChoosePile { .. } =>
            return legal.actions.iter().find(|a| matches!(a, Action::ResolveChoice { .. })).expect("an answer offered").clone(),
        ResolutionChoiceKind::ChooseTriggerOrder { indices, .. } => ResolvedChoice::ChosenOrder((0..indices.len()).collect()),
        other => panic!("not answered yet: {other:?}"),
    };
    Action::ResolveChoice { choice }
}

/// What is done to a target, or to the source of an ability, while the spell
/// or ability waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Nothing,
    /// What takes it out of the zone it was in.
    Into(Zone),
    /// It leaves and comes back: another object (CR 400.7).
    GoneAndBack,
    /// What its words may ask of a permanent.
    Taken,
    Becomes(&'static str),
    TurnsBlack,
    Grows,
    Shrinks,
    TakesWing,
    Lands,
    LeavesCombat,
    /// What keeps it from being a target at all.
    Hexproof,
    /// Hexproof is against the opponents of its controller, whoever owns it
    /// (CR 702.11b).
    TakenWithHexproof,
    Protected,
    /// Protection, but not from this source.
    ProtectedFromOthers,
    /// The same of a player: a Witchbane Orb is there, and a Ward.
    Orb,
    Warded,
    WardedFromOthers,
}

/// What may be done to a player, and to `t`.
const TO_A_PLAYER: [Change; 4] = [Change::Nothing, Change::Orb, Change::Warded, Change::WardedFromOthers];
fn changes(t: &Thing) -> Vec<Change> {
    use Change::*;
    let mut all = if t.zone == Zone::Stack { vec![Nothing] } else { vec![Nothing, GoneAndBack] };
    all.extend([Zone::Battlefield, Zone::Graveyard, Zone::Exile, Zone::Hand, Zone::Library].into_iter()
        .filter(|&z| z != t.zone && z != Zone::Battlefield).map(Into));
    if there(t) { all.extend([Taken, Hexproof, TakenWithHexproof, Protected, ProtectedFromOthers]); }
    if creature(t) { all.extend([Becomes("Vampire"), Becomes("Human"), Becomes("Demon"), TurnsBlack, Grows, Shrinks, TakesWing, Lands]); }
    if t.attacking { all.push(LeavesCombat); }
    all
}

/// Do `change` to `target`, `from` being a card type of the source and
/// `color` a color of it.
fn do_it(state: &mut GameState, reg: &CardRegistry, target: &Target, change: Change, from: CardType, color: char) {
    let id = match target {
        Target::Object(id) => *id,
        Target::Player(p) => {
            let name = match change {
                Change::Nothing => return,
                Change::Orb => "Witchbane Orb".into(),
                Change::Warded => ward(color_of(color)),
                Change::WardedFromOthers => ward(if color == 'W' { Color::Black } else { Color::White }),
                other => panic!("{other:?} of a player"),
            };
            named_permanent(state, reg, &name, *p);
            return;
        }
        Target::Illegal => panic!("no target"),
    };
    let last = |state: &mut GameState, effect| state.until_end_of_turn.push(effect);
    let grows = |power_mod| TemporaryEffect::ModifyPT { target: id, power_mod, toughness_mod: 0 };
    match change {
        Change::Nothing => {}
        Change::Into(zone) => {
            // A spell is countered, or returned: off the stack.
            state.stack.retain(|e| e.as_spell() != Some(id));
            if zone == Zone::Graveyard && state.get_object(id).unwrap().zone == Zone::Battlefield {
                mtg_engine::destruction::sacrifice(state, id, reg);
            } else {
                state.move_object(id, zone, reg);
            }
        }
        Change::GoneAndBack => {
            let was = state.get_object(id).unwrap().zone;
            state.move_object(id, if was == Zone::Exile { Zone::Hand } else { Zone::Exile }, reg);
            state.move_object(id, was, reg);
        }
        Change::Taken => {
            let to = other(state.get_object(id).unwrap().controller);
            // Who has a planeswalker of that name already loses it, or the
            // two would be one too many (CR 704.5j).
            if let Some(theirs) = one_of_that_name(state, reg, id, to) { state.move_object(theirs, Zone::Exile, reg); }
            state.change_control(id, to);
        }
        Change::Becomes(kind) => state.get_object_mut(id).unwrap().subtypes.push(kind.into()),
        Change::TurnsBlack => state.get_object_mut(id).unwrap().colors.push(Color::Black),
        Change::Grows => last(state, grows(4)),
        Change::Shrinks => last(state, grows(-3)),
        Change::TakesWing => last(state, TemporaryEffect::GrantKeyword { target: id, keyword: Keyword::Flying }),
        Change::Lands => last(state, TemporaryEffect::RemoveKeyword { target: id, keyword: Keyword::Flying }),
        Change::LeavesCombat => mtg_engine::destruction::remove_from_combat(state, id),
        Change::Hexproof => last(state, TemporaryEffect::GrantKeyword { target: id, keyword: Keyword::Hexproof }),
        Change::TakenWithHexproof => for c in [Change::Taken, Change::Hexproof] { do_it(state, reg, target, c, from, color); },
        Change::Protected => last(state, TemporaryEffect::GrantProtection { target: id, filter: CreatureFilter::HasCardType(from) }),
        Change::ProtectedFromOthers => {
            let not = if from == CardType::Land { CardType::Artifact } else { CardType::Land };
            last(state, TemporaryEffect::GrantProtection { target: id, filter: CreatureFilter::HasCardType(not) });
        }
        Change::Orb | Change::Warded | Change::WardedFromOthers => panic!("{change:?} of an object"),
    }
}

/// The legend `who` has that has the name `id` has.
fn one_of_that_name(state: &GameState, reg: &CardRegistry, id: ObjectId, who: PlayerId) -> Option<ObjectId> {
    let name = &state.get_object(id)?.name;
    state.each_object().find(|o| o.zone == Zone::Battlefield && o.controller == who && o.name == *name && state.is_legendary(o.id, reg)).map(|o| o.id)
}

/// What `t` is once `change` is done to it.
fn done_to(t: &mut Thing, change: Change, from: &str) {
    match change {
        Change::Nothing => {}
        Change::Into(zone) => (t.zone, t.moved, t.controller, t.attacking) = (zone, true, t.owner, false),
        Change::GoneAndBack => (t.moved, t.controller, t.attacking) = (true, t.owner, false),
        // CR 506.4: what changes control is removed from combat.
        Change::Taken => (t.controller, t.attacking) = (other(t.controller), false),
        Change::Becomes(kind) => t.subtypes.push(kind.into()),
        Change::TurnsBlack => t.colors.push('B'),
        Change::Grows => t.power += 4,
        Change::Shrinks => t.power -= 3,
        Change::TakesWing => t.flying = true,
        Change::Lands => t.flying = false,
        Change::LeavesCombat => t.attacking = false,
        Change::Hexproof => t.hexproof = true,
        Change::TakenWithHexproof => for c in [Change::Taken, Change::Hexproof] { done_to(t, c, from); },
        Change::Protected => t.from.push(Quality::Type(from.into())),
        Change::ProtectedFromOthers => t.from.push(Quality::Type(if from == "Land" { "Artifact" } else { "Land" }.into())),
        Change::Orb | Change::Warded | Change::WardedFromOthers => panic!("{change:?} of an object"),
    }
}

impl World {
    /// `change` is done to `target`.
    fn changed(&mut self, target: &Target, change: Change, from: &str, color: char) {
        match target {
            Target::Object(id) => {
                let taken = self.thing(*id).clone();
                if matches!(change, Change::Taken | Change::TakenWithHexproof) && taken.is("Legendary") {
                    for t in self.things.iter_mut().filter(|t| there(t) && t.name == taken.name && t.controller != taken.controller) {
                        done_to(t, Change::Into(Zone::Exile), "");
                    }
                }
                done_to(self.thing_mut(*id), change, from);
            }
            Target::Player(p) => match change {
                Change::Nothing => {}
                Change::Orb => self.orbs.push(*p),
                Change::Warded => self.wards.push((*p, color)),
                Change::WardedFromOthers => self.wards.push((*p, if color == 'W' { 'B' } else { 'W' })),
                other => panic!("{other:?} of a player"),
            },
            Target::Illegal => panic!("no target"),
        }
    }
}

/// A game as a spell or an ability began to resolve and as it had, and one of
/// its targets.
struct Outcome<'a> {
    was: &'a GameState,
    is: &'a GameState,
    reg: &'a CardRegistry,
    target: &'a Target,
    /// Everything it was aimed at.
    all: &'a [Target],
    you: PlayerId,
    source: ObjectId,
    /// What there was, as the test knows it.
    world: &'a World,
}

impl Outcome<'_> {
    fn object(&self) -> ObjectId {
        match self.target { Target::Object(id) => *id, other => panic!("{other:?} is no object") }
    }
    fn player(&self) -> PlayerId {
        match self.target { Target::Player(p) => *p, other => panic!("{other:?} is no player") }
    }
    /// The target has gone to `zone`: a token, there or not, is no more (CR
    /// 111.7), and a legend or a card is where it went.
    fn went(&self, zone: Zone) -> bool {
        let id = self.object();
        let was = self.was.get_object(id).unwrap();
        match self.is.get_object(id) { None => was.is_token, Some(o) => o.zone == zone && !was.is_token }
    }
    /// So much damage is dealt it: life lost, loyalty gone, or damage marked
    /// or a creature dead of it (CR 120.3, 704.5g).
    fn dealt(&self, n: i32) -> bool {
        let id = match self.target {
            Target::Player(p) => return self.life(*p, -n),
            Target::Object(id) => *id,
            Target::Illegal => return false,
        };
        let was = self.was.get_object(id).unwrap();
        if let Some(&loyalty) = was.counters.get(&CounterType::Loyalty) {
            return if loyalty as i32 <= n { self.went(Zone::Graveyard) }
                else { self.is.get_object(id).unwrap().counters.get(&CounterType::Loyalty) == Some(&(loyalty - n as u32)) };
        }
        let toughness = self.was.effective_toughness(id, self.reg).unwrap();
        let marked = was.damage_marked as i32 + n;
        if marked >= toughness { return self.went(Zone::Graveyard); }
        self.is.get_object(id).is_some_and(|o| o.damage_marked as i32 == marked)
    }
    fn life(&self, p: PlayerId, by: i32) -> bool { self.is.get_player(p).life == self.was.get_player(p).life + by }
    fn size(&self, zone: Zone, p: PlayerId) -> [usize; 2] { [self.was, self.is].map(|s| s.objects_in_zone(zone, p).len()) }
    fn mills(&self, n: usize) -> bool {
        let [had, has] = self.size(Zone::Library, self.player());
        had >= n && has == had - n
    }
    fn grew(&self, power: i32, toughness: i32) -> bool {
        let id = self.object();
        let size = |s: &GameState| (s.effective_power(id, self.reg).unwrap(), s.effective_toughness(id, self.reg).unwrap());
        let (p, t) = size(self.was);
        if t + toughness <= 0 { self.went(Zone::Graveyard) } else { size(self.is) == (p + power, t + toughness) }
    }
    fn counters(&self, n: u32) -> bool {
        let of = |s: &GameState| s.get_object(self.object()).unwrap().counters.get(&CounterType::PlusOnePlusOne).copied().unwrap_or(0);
        of(self.is) == of(self.was) + n
    }
    fn has(&self, what: impl Fn(&TemporaryEffect) -> bool) -> bool {
        let of = |s: &GameState| s.until_end_of_turn.iter().filter(|e| what(e)).count();
        of(self.is) == of(self.was) + 1
    }
    /// Each has dealt the other its power (CR 701.14a), but what has
    /// protection from the other is dealt none (702.16e).
    fn fought(&self, a: ObjectId, b: ObjectId) -> bool {
        let of = |id: ObjectId, by: ObjectId| {
            let power = if self.world.thing(id).protected_from(self.world.thing(by)) { 0 } else { self.was.effective_power(by, self.reg).unwrap().max(0) };
            Outcome { target: &Target::Object(id), ..*self }.dealt(power)
        };
        of(a, b) && of(b, a)
    }
    /// The Aura is on the target, or both are gone if the creature is too
    /// small for "Enchanted creature gets -2/-2" (CR 704.5f, 704.5m).
    fn enchanted(&self) -> bool {
        let gets = face_of(&self.world.thing(self.source).name).lines.iter()
            .find_map(|l| l.strip_prefix("Enchanted creature gets ")?.split_once('/'))
            // "+X", a number of cards, takes nothing off.
            .map_or(0, |(_, t)| if t.starts_with("+X") { 0 } else { t.split([' ', '.']).next().unwrap().parse::<i32>().expect("a number") });
        let source = self.is.get_object(self.source).unwrap();
        if self.was.effective_toughness(self.object(), self.reg).unwrap() + gets <= 0 {
            self.went(Zone::Graveyard) && source.zone == Zone::Graveyard
        } else {
            source.attached_to == Some(self.object())
        }
    }
    /// The card that is in exile and was elsewhere.
    fn exiled(&self) -> Option<ObjectId> {
        self.is.each_object().find(|o| o.zone == Zone::Exile && self.was.get_object(o.id).is_none_or(|w| w.zone != Zone::Exile)).map(|o| o.id)
    }
}

/// What the words of the effect do to a target, by how they begin: the first
/// of these after the beginning of the sentence the target is in. Read from
/// the cards' texts like [`WORDS`]; a number is read where it stands (`N`).
type Did = fn(&Outcome<'_>, i32) -> bool;
const DOES_TO: &[(&str, Did)] = &[
    ("attach this permanent to target", |o, _| o.is.get_object(o.source).unwrap().attached_to == Some(o.object())),
    ("enchant creature", |o, _| o.enchanted()),
    ("enchant player", |o, _| o.is.get_object(o.source).unwrap().attached_to_player == Some(o.player())),
    ("counter target spell. if that spell is countered this way, exile it", |o, _| o.went(Zone::Exile)),
    ("counter target spell", |o, _| o.went(Zone::Graveyard)),
    ("destroy target", |o, _| o.went(Zone::Graveyard)),
    ("exile target", |o, _| o.went(Zone::Exile)),
    ("exile another target", |o, _| o.went(Zone::Exile)),
    ("return target creature card from your graveyard to the battlefield", |o, _| o.went(Zone::Battlefield)
        && o.is.get_object(o.object()).unwrap().controller == o.you),
    ("return target", |o, _| o.went(Zone::Hand)),
    ("return two target", |o, _| o.went(Zone::Hand)),
    ("put target creature on top of its owner's library", |o, _| match o.is.get_object(o.object()) {
        None => o.was.get_object(o.object()).unwrap().is_token,
        Some(c) => c.zone == Zone::Library && o.is.get_player(c.owner).library_order.first() == Some(&c.id),
    }),
    ("deals N damage to", |o, n| o.dealt(n)),
    ("have it deal N damage to", |o, n| o.dealt(n)),
    ("deals x damage to", |o, _| o.dealt(1)),
    ("deals damage equal to the exiled card's power to", |o, _| o.dealt(2)),
    // A Grizzly Bears is what is milled: its mana value.
    ("choose any target, then mill three cards", |o, _| o.dealt(2)),
    ("tap target", |o, _| o.is.get_object(o.object()).unwrap().tapped),
    ("tap up to two target", |o, _| o.is.get_object(o.object()).unwrap().tapped),
    ("untap target creature. it gets +2/+4", |o, _| !o.is.get_object(o.object()).unwrap().tapped && o.grew(2, 4)),
    ("target creature gets +3/+3", |o, _| o.grew(3, 3)),
    ("target creature gets +2/+2", |o, _| o.grew(2, 2)),
    ("target creature you control gets +1/+1", |o, _| o.grew(1, 1)),
    ("target creature gets +x/+0", |o, _| o.grew(1, 0)),
    ("target creature gets -4/-4", |o, _| o.grew(-4, -4)),
    ("target creature gets +x/+x until end of turn, where x is the number of creatures you control", |o, _| {
        let n = o.is.each_object().filter(|c| c.zone == Zone::Battlefield && c.controller == o.you && o.is.is_creature(c.id, o.reg)).count() as i32;
        o.grew(n, n)
    }),
    ("put a +1/+1 counter on each of up to two target", |o, _| o.counters(1)),
    ("put a +1/+1 counter on target creature you control. if that creature is a human, put two", |o, _|
        o.counters(if o.was.has_subtype(o.object(), "Human", o.reg) { 2 } else { 1 })),
    ("target creature can't block this turn", |o, _| o.has(|e| matches!(e, TemporaryEffect::CantBlock { target } if *target == o.object()))),
    ("up to two target creatures can't block this turn", |o, _|
        o.has(|e| matches!(e, TemporaryEffect::CantBlock { target } if *target == o.object()))),
    ("gain control of target", |o, _| o.is.get_object(o.object()).unwrap().controller == o.you),
    ("token that's a copy of target", |o, _| {
        let name = &o.is.get_object(o.object()).unwrap().name;
        o.is.each_object().any(|t| t.is_token && t.controller == o.you && t.zone == Zone::Battlefield && o.was.get_object(t.id).is_none()
            && t.name == *name)
    }),
    ("this creature fights target", |o, _| o.fought(o.source, o.object())),
    ("target creature you control fights target creature you don't control", |o, _| {
        let [Target::Object(a), Target::Object(b)] = o.all else { panic!("two creatures") };
        o.fought(*a, *b)
    }),
    ("target creature you don't control", |o, _| {
        let [Target::Object(a), Target::Object(b)] = o.all else { panic!("two creatures") };
        o.fought(*a, *b)
    }),
    ("target player discards two cards", |o, _| {
        let [had, has] = o.size(Zone::Hand, o.player());
        has == had.saturating_sub(2)
    }),
    ("target player draws a card and loses 1 life", |o, _| {
        let [had, has] = o.size(Zone::Hand, o.player());
        has == had + 1 && o.life(o.player(), -1)
    }),
    ("target opponent loses 3 life", |o, _| o.life(o.player(), -3)),
    ("target player loses 1 life and you gain 1 life", |o, _|
        if o.player() == o.you { o.life(o.you, 0) } else { o.life(o.player(), -1) && o.life(o.you, 1) }),
    ("target player puts the bottom card of their library", |o, _| {
        let (mut had, has) = (o.was.get_player(o.player()).library_order.clone(), &o.is.get_player(o.player()).library_order);
        let bottom = had.pop().expect("a library");
        had == *has && o.is.get_object(bottom).unwrap().zone == Zone::Graveyard
    }),
    ("target player mills three cards", |o, _| o.mills(3)),
    ("target player mills a card", |o, _| o.mills(1)),
    ("target player exiles a card from their graveyard", |o, _| {
        let c = o.exiled().and_then(|c| o.is.get_object(c)).expect("a card is exiled");
        c.owner == o.player() && o.was.get_object(c.id).unwrap().zone == Zone::Graveyard
    }),
    ("target player reveals their hand", |o, _| {
        let c = o.exiled().and_then(|c| o.is.get_object(c)).expect("a card is exiled");
        c.owner == o.player() && o.was.get_object(c.id).unwrap().zone == Zone::Hand
    }),
    ("target player sacrifices a creature", |o, _| o.lost_a_creature()),
    ("target opponent sacrifices a creature", |o, _| o.lost_a_creature()),
    ("separate all permanents target player controls", |o, _| {
        let [had, has] = o.size(Zone::Battlefield, o.player());
        has < had
    }),
    ("target player shuffles up to three target cards", |_, _| true),
    ("target cards from their graveyard into their library", |o, _| o.went(Zone::Library)),
    ("a curse card, put it onto the battlefield attached to target player", |o, _|
        o.is.each_object().any(|c| c.zone == Zone::Battlefield && c.attached_to_player == Some(o.player()))),
    ("target instant or sorcery card in your graveyard gains flashback", |o, _|
        o.has(|e| matches!(e, TemporaryEffect::GrantFlashback { target, .. } if *target == o.object()))),
];

impl Outcome<'_> {
    fn lost_a_creature(&self) -> bool {
        let of = |s: &GameState| s.each_object().filter(|c| c.zone == Zone::Battlefield && c.controller == self.player() && s.is_creature(c.id, self.reg)).count();
        of(self.is) + 1 == of(self.was)
    }
}

/// What `said` does to the target its `i`th "target" is of.
fn does_to(said: &str, i: usize) -> (&'static str, Did, i32) {
    let said = said.to_lowercase();
    let from = if said.starts_with("enchant ") { 0 } else {
        let ats: Vec<usize> = said.match_indices("target").map(|(p, _)| p).collect();
        let after = if i > 0 { ats[i - 1] + 1 } else { 0 };
        said[..ats[i]].rfind(". ").map_or(0, |p| p + 2).max(after)
    };
    let text = &said[from..];
    let digits = |s: &str| s.chars().take_while(char::is_ascii_digit).collect::<String>();
    DOES_TO.iter().filter_map(|&(words, did)| {
        let (found, n) = match words.split_once('N') {
            None => (text.find(words)?, 0),
            Some((before, after)) => text.match_indices(before).find_map(|(p, _)| {
                let rest = &text[p + before.len()..];
                let n = digits(rest);
                (!n.is_empty() && rest[n.len()..].starts_with(after)).then(|| (p, n.parse().unwrap()))
            })?,
        };
        Some((found, std::cmp::Reverse(words.len()), (words, did, n)))
    }).min_by_key(|&(p, len, _)| (p, len)).unwrap_or_else(|| panic!("what is done is not read yet: {text}")).2
}

/// What is to be seen of a target: what stays as it was where it is illegal.
/// `source` is not among what a player has: a spell goes to a graveyard once
/// it has resolved.
fn seen(s: &GameState, reg: &CardRegistry, t: &Target, source: ObjectId) -> String {
    match t {
        Target::Object(id) => match s.get_object(*id) {
            None => "gone".into(),
            Some(o) => format!("{:?} {:?} {} {} {:?} {:?} {:?} {:?} {:?} {}", o.zone, o.controller, o.tapped, o.damage_marked, o.counters,
                o.subtypes, s.effective_power(*id, reg), s.effective_toughness(*id, reg), o.zone_change_count,
                s.until_end_of_turn.iter().filter(|e| format!("{e:?}").contains(&format!("{id:?}"))).count()),
        },
        Target::Player(p) => {
            let of = |z: Zone| s.objects_in_zone(z, *p).iter().filter(|o| o.id != source).count();
            format!("{} {:?} {:?}", s.get_player(*p).life, s.get_player(*p).library_order,
                [Zone::Hand, Zone::Graveyard, Zone::Exile, Zone::Battlefield].map(of))
        }
        Target::Illegal => String::new(),
    }
}

/// What becomes of the waiting spell or ability: something done to one of its
/// targets, to all of them, or to its source; or what a card of the pool does.
#[derive(Clone, Copy, Debug)]
enum To { Target(usize), All, Source }
#[derive(Clone, Copy, Debug)]
enum Meanwhile { Done(Change, To), Answered(Answer) }

#[derive(Default)]
struct Kept {
    /// For each description of a target: how often one was legal as the
    /// spell or ability resolved, and how often it was not and why; none for
    /// one that is another object by then.
    words: BTreeMap<String, (usize, BTreeMap<Option<Wrong>, usize>)>,
    done: usize,
    countered: usize,
    in_part: usize,
    sourceless: usize,
}

impl Kept {
    /// How often each description of a target was still met and how often not
    /// is said, and each that `among` has was met.
    fn said(&self, among: &[Asker]) {
        println!("done to every target {}, to one of two {}, countered {}, without its source {}", self.done, self.in_part, self.countered, self.sourceless);
        for (words, (yes, no)) in &self.words { println!("{words}: {yes} still legal, {no:?}"); }
        for w in among.iter().flat_map(|a| a.modes.iter().flatten()) {
            assert!(self.words.get(&w.words).is_some_and(|(yes, _)| *yes > 0), "\"target {}\" was never legal still", w.words);
        }
    }
    /// The descriptions a target was no longer legal for, for `why`.
    fn for_reason(&self, why: Wrong) -> Vec<&str> {
        self.words.iter().filter(|(_, (_, no))| no.contains_key(&Some(why))).map(|(w, _)| w.as_str()).collect()
    }
}

/// `who`'s spell or ability is aimed at `list`, `change` is done, and it
/// resolves. CR 608.2b: "it checks whether the targets are still legal. A
/// target that's no longer in the zone it was in when it was targeted is
/// illegal. Other changes to the game state may cause a target to no longer
/// be legal". If none is, "it doesn't resolve"; if one of two is not,
/// "Illegal targets, if any, won't be affected". And 608.2b, 113.7a: a source
/// that is gone by then still is what it last was.
fn resolves(b: &Board, asker: &Asker, who: PlayerId, list: &[Target], meanwhile: Meanwhile, tally: &mut Kept) {
    let reg = Rc::clone(&b.g.reg);
    let mut g = b.g.clone();
    let mut world = b.world.clone();
    let mode = world.mode(&asker.modes, list, who, &b.source).expect("aimed as it may be");
    let below = g.state.stack.len();
    if let Some(begin) = &b.begin {
        let mut action = begin.clone();
        *targets_of(&mut action) = list.to_vec();
        g.state = answered(&engine::submit_action(&g.state, &action, &reg), &reg);
        for id in given_up(&action, asker, &b.source) { done_to(world.thing_mut(id), Change::Into(Zone::Graveyard), ""); }
    } else {
        g.act(who, &Action::ResolveChoice { choice: ResolvedChoice::ChosenTarget(Some(list[0].clone())) });
    }
    assert_eq!(g.state.stack.len(), below + 1, "{asker:?} at {list:?}: {}", g.asked());
    // What is left of the mana is of no use to anybody here.
    for p in &mut g.state.players { p.mana_pool = ManaPool::new(); }
    // What the creature sacrificed for it triggers is done first.
    g.spared = list.to_vec();
    g.go_on();
    g.resolve_down_to(below + 1);

    match meanwhile {
        Meanwhile::Done(change, to) => {
            let hit: Vec<Target> = match to { To::Target(i) => vec![list[i].clone()], To::All => list.to_vec(), To::Source => vec![obj(b.source.id)] };
            let (word, from) = card_type(&b.source);
            let color = b.source.colors.first().copied().unwrap_or('R');
            for t in &hit { world.changed(t, change, &word, color); }
            if change != Change::Nothing {
                g.meanwhile(move |s, r| for t in &hit { do_it(s, r, t, change, from, color); });
            }
        }
        Meanwhile::Answered(answer) => {
            answer.given(&mut g, list);
            answer.does(&mut world, list);
        }
    }

    let source = world.things.iter().find(|t| t.id == b.source.id).cloned().unwrap_or_else(|| b.source.clone());
    let wants: Vec<(usize, &Want)> = asker.modes[mode].iter().enumerate().flat_map(|(i, w)| std::iter::repeat_n((i, w), w.most)).take(list.len()).collect();
    let first = asker.modes[..mode].iter().map(Vec::len).sum::<usize>();
    let judged: Vec<Result<(), Option<Wrong>>> = list.iter().zip(&wants).map(|(t, (_, w))| {
        if matches!(t, Target::Object(id) if world.thing(*id).moved) { return Err(None); }
        // What the source was as it last was there.
        world.one(w, t, list, who, &Thing { zone: b.source.zone, ..source.clone() }).map_err(Some)
    }).collect();
    let was = g.state.clone();
    let on_it = was.stack.len() - 1;
    let mut passed = 0;
    g.run(|s, _, legal| match &s.awaiting_action {
        None if passed < 2 => { passed += 1; Some(Action::PassPriority) }
        None => None,
        // What it triggers is not this test's.
        Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTriggerOrder { .. }
            | ResolutionChoiceKind::ChooseTarget { effect: PendingEffect::AttachTargetToPendingTrigger, .. }, .. }) => None,
        Some(_) => Some(settled(s, legal, list)),
    });
    assert_eq!(passed, 2, "both have passed: {}", g.asked());
    let is = &g.state;
    let what = || format!("{asker:?}, p{}'s, at {}; {meanwhile:?}; {judged:?}\n{}", who.0, b.world.names(list), g.log());

    for ((_, w), j) in wants.iter().zip(&judged) {
        let kept = tally.words.entry(w.words.clone()).or_default();
        match j { Ok(()) => kept.0 += 1, Err(why) => *kept.1.entry(*why).or_default() += 1 }
    }
    if judged.iter().all(Result::is_err) {
        // It is countered by the rules and does nothing at all; a spell goes
        // to its owner's graveyard, or to exile for its flashback (702.34a).
        let mut nothing = was.clone();
        if let Some(StackEntry::Spell(id)) = nothing.stack.pop() {
            nothing.move_object(id, if asker.how == How::Flashback { Zone::Exile } else { Zone::Graveyard }, &reg);
        }
        nothing.priority_player = Some(nothing.active_player);
        nothing.consecutive_passes = 0;
        // Nor is what it remembers of its own cost, and of what is gone, of
        // any use to it now.
        let of_no_use = |s: &GameState| {
            let mut s = s.clone();
            s.departed.clear();
            s.ceased_tokens.clear();
            (s.last_activated_sacrifice, s.last_activated_sacrifice_toughness, s.last_activated_x_value) = (None, None, None);
            whole(&s)
        };
        unchanged(&of_no_use(is), &of_no_use(&nothing), &what());
        tally.countered += 1;
        return;
    }
    assert!(!is.stack.iter().skip(on_it).any(|e| matches!(e, StackEntry::Spell(_))), "it has resolved: {}", what());
    let all_legal = judged.iter().all(Result::is_ok);
    let gone = source.moved || source.zone != b.source.zone;
    let mut none_done = true;
    for (k, t) in list.iter().enumerate() {
        let (i, w) = &wants[k];
        let (words, did, n) = does_to(&asker.said, first + i);
        // CR 701.3b, 701.14b, 611.2b: what is not there is attached to
        // nothing and fights nothing, and nobody controls it.
        let sourceless = (gone && ["attach this permanent to target", "this creature fights target"].contains(&words))
            || (asker.said.contains("for as long as you control") && (gone || source.controller != who));
        let due = judged[k].is_ok() && !sourceless
            // 701.14b: both fight or neither does. And who is no target does
            // nothing with their cards.
            && (!words.contains("fights target") && !words.starts_with("target creature you don't control") || all_legal)
            && (!w.theirs || judged[0].is_ok());
        if due {
            let o = Outcome { was: &was, is, reg: &reg, target: t, all: list, you: who, source: b.source.id, world: &world };
            assert!(did(&o, n), "\"{words}\" is done to {t:?} ({n}): {} then {}; {}", seen(&was, &reg, t, b.source.id), seen(is, &reg, t, b.source.id), what());
            none_done = false;
        } else {
            assert_eq!(seen(is, &reg, t, b.source.id), seen(&was, &reg, t, b.source.id), "nothing happens to {t:?}: {}", what());
        }
        tally.sourceless += usize::from(sourceless);
    }
    if none_done { return; }
    if all_legal { tally.done += 1 } else { tally.in_part += 1 }
}

/// One of each kind of what `want` may be aimed at: a creature, a token, a
/// planeswalker, a land, an artifact, an enchantment, a card or a spell, of
/// each player, and each player; none of those `named` already.
fn one_of_each(world: &World, want: &Want, named: &[Target], you: PlayerId, source: &Thing) -> Vec<Target> {
    let mut had = BTreeSet::new();
    world.all().into_iter().filter(|t| !named.contains(t) && world.one(want, t, named, you, source).is_ok()).filter(|t| had.insert(match t {
        Target::Object(id) => {
            let t = world.thing(*id);
            format!("{:?} {:?} {}", t.controller, t.types.iter().find(|w| *w != "Legendary"), t.name.contains("Token"))
        }
        other => format!("{other:?}"),
    })).collect()
}

/// What the pool's own cards do in response to what is aimed at a creature or
/// a card.
#[derive(Clone, Copy, Debug)]
enum Answer {
    /// "Creatures you control gain protection from non-Human creatures until
    /// end of turn."
    SpareFromEvil(PlayerId),
    /// "Transform all Humans. ..."
    Moonmist(PlayerId),
    /// "Target creature you control gets +1/+1 and gains hexproof until end of
    /// turn", at the nth target.
    RangersGuile(PlayerId, usize),
    /// "Olivia Voldaren deals 1 damage to another target creature. That
    /// creature becomes a Vampire in addition to its other types. ..."
    Olivia(PlayerId, usize),
    /// "Exile target card from a graveyard."
    PurifyTheGrave(PlayerId, usize),
}

impl Answer {
    /// The answers there are to something `who` has aimed at `list`. Whose a
    /// Spare from Evil is matters; what the rest say is the same whoever says
    /// it, and is the other player's.
    fn to(world: &World, list: &[Target], who: PlayerId) -> Vec<Self> {
        let mut out = vec![Self::SpareFromEvil(P0), Self::SpareFromEvil(P1), Self::Moonmist(other(who))];
        for (i, t) in list.iter().enumerate() {
            let Target::Object(id) = t else { continue };
            let t = world.thing(*id);
            if creature(t) {
                out.push(Self::RangersGuile(t.controller, i));
                // One already there is a legend herself, and no other target.
                let there = |p: PlayerId| world.things.iter().any(|o| o.name == "Olivia Voldaren" && (o.controller == p || o.id == *id));
                out.extend([other(who), who].into_iter().find(|&p| !there(p)).map(|p| Self::Olivia(p, i)));
            } else if t.zone == Zone::Graveyard {
                out.push(Self::PurifyTheGrave(other(who), i));
            }
        }
        out
    }

    /// It is cast, or activated, and resolves.
    fn given(self, g: &mut Game, list: &[Target]) {
        let (by, card, at) = match self {
            Self::SpareFromEvil(p) => (p, "Spare from Evil", None),
            Self::Moonmist(p) => (p, "Moonmist", None),
            Self::RangersGuile(p, i) => (p, "Ranger's Guile", Some(i)),
            Self::Olivia(p, i) => (p, "Olivia Voldaren", Some(i)),
            Self::PurifyTheGrave(p, i) => (p, "Purify the Grave", Some(i)),
        };
        let waiting = g.state.stack.len();
        let at: Vec<Target> = at.map(|i| list[i].clone()).into_iter().collect();
        let card = if matches!(self, Self::Olivia(..)) { g.put(card, by) } else { g.hand(card, by) };
        g.floats(by, 2);
        g.give_priority(by);
        if matches!(self, Self::Olivia(..)) {
            let make_vampire = g.legal().actions.into_iter()
                .find(|a| matches!(a, Action::ActivateAbility { object_id, ability_index: 0, targets, .. } if *object_id == card && *targets == at))
                .unwrap_or_else(|| panic!("she may do it to {at:?}: {}", g.asked()));
            g.act(by, &make_vampire);
        } else {
            g.cast(by, card, &at);
        }
        for p in &mut g.state.players { p.mana_pool = ManaPool::new(); }
        g.resolve_down_to(waiting);
    }

    /// What it does to what there is, by its words.
    fn does(self, world: &mut World, list: &[Target]) {
        let id = |i: usize| match &list[i] { Target::Object(id) => *id, other => panic!("{other:?} is no object") };
        match self {
            Self::SpareFromEvil(p) =>
                for t in world.things.iter_mut().filter(|t| creature(t) && t.controller == p) { t.from.push(Quality::NonHumanCreatures); },
            // CR 701.27a: turned over to show the other face; a permanent with
            // one face does nothing. All of them at once.
            Self::Moonmist(_) => for t in world.things.iter_mut().filter(|t| there(t) && t.is("Human")) {
                if t.name.contains("Token") || t.one_face { continue; }
                let (front, is_back) = front_of(&t.name);
                let (face, back) = &printed()[front];
                let Some(back) = back else { continue };
                *t = Thing { controller: t.controller, attacking: t.attacking, ..Thing::new(t.id, if is_back { face } else { back }, t.zone, t.owner) };
            },
            Self::RangersGuile(_, i) => {
                let t = world.thing_mut(id(i));
                (t.power, t.toughness, t.hexproof) = (t.power + 1, t.toughness + 1, true);
            }
            Self::Olivia(_, i) => {
                let t = world.thing_mut(id(i));
                t.subtypes.push("Vampire".into());
                if t.toughness <= 1 { done_to(t, Change::Into(Zone::Graveyard), ""); }
            }
            Self::PurifyTheGrave(_, i) => done_to(world.thing_mut(id(i)), Change::Into(Zone::Exile), ""),
        }
    }
}

/// Of each kind the pool can turn over: a Human that is another Human behind,
/// and stronger or weaker; that flies and no more; that is a Horror and black
/// behind; and that is a Werewolf. And a Human with one face, and a Zombie.
const TURNING: Crowd = Crowd {
    creatures: &["Doomed Traveler", "Homicidal Brute", "Insectile Aberration", "Cloistered Youth", "Grizzled Outcasts", "Walking Corpse"],
    ..FEW
};
const TURNING_CREATURES: Crowd = Crowd { others: &[], ..TURNING };

/// CR 608.2b and 113.7a, by what the pool itself does in response. "If the
/// source of an ability has left the zone it was in, its last known
/// information is used during this process": a Skirsdag Cultist that was
/// sacrificed for its own ability was a Human, and Spare from Evil is nothing
/// to it. Ruling on Blazing Torch (2009-10-01): "the equipped creature's
/// ability is what targets the permanent or player", so of a Walking Corpse's
/// Torch and a Doomed Traveler's only the first is kept off by it. And an Evil
/// Twin of a Grizzled Outcasts keeps its name in a Moonmist, its card having
/// one face (701.27d), where the Outcasts it is aimed at do not.
fn what_the_pool_changes(among: &[Asker], words: &str) -> Kept {
    let tally = RefCell::new(Kept::default());
    let boards = Boards::default();
    every(&format!("each of the {} {words}, either player's, at each creature the words allow and one of each kind of the rest; \
        answered with nothing, a Spare from Evil of either player's, a Moonmist, a Ranger's Guile, an Olivia Voldaren's ability, \
        or a Purify the Grave", among.len()), |e| {
        let i = e.of(among.len());
        let asker = &among[i];
        let whose = e.of(2);
        let b = boards.of((i, whose, 0, attacks(e, asker)), asker, Guard::No, among_whom(asker, &TURNING, &TURNING_CREATURES));
        let who = [P0, P1][whose];
        let mode = &asker.modes[e.of(asker.modes.len())];
        let mut list: Vec<Target> = Vec::new();
        for want in mode {
            for _ in 0..want.most.min(2) {
                let is_creature = |t: &Target| matches!(t, Target::Object(id) if creature(b.world.thing(*id)));
                let may = |t: &Target| b.world.one(want, t, &list, who, &b.source).is_ok() && !list.contains(t);
                let mut kinds: Vec<Target> = one_of_each(&b.world, want, &list, who, &b.source).into_iter().filter(|t| !is_creature(t)).collect();
                kinds.extend(b.world.all().into_iter().filter(|t| is_creature(t) && may(t)));
                // Of two, each of the first and one of the second.
                list.push(if list.is_empty() { e.one(&kinds) } else { kinds.last().unwrap().clone() });
            }
        }
        // What was sacrificed for it is nothing to answer about.
        let mut world = b.world.clone();
        if let Some(begin) = &b.begin {
            for id in given_up(begin, asker, &b.source) { done_to(world.thing_mut(id), Change::Into(Zone::Graveyard), ""); }
        }
        let answers = Answer::to(&world, &list, who);
        let meanwhile = match e.of(answers.len() + 1) { 0 => Meanwhile::Done(Change::Nothing, To::All), k => Meanwhile::Answered(answers[k - 1]) };
        resolves(&b, asker, who, &list, meanwhile, &mut tally.borrow_mut());
    });
    let t = tally.into_inner();
    t.said(among);
    // What they ask that an answer changed: the rest is hexproof, protection
    // and being there. No answer here is aimed at a player, or at what is no
    // creature and no card in a graveyard: `whatever_changes` does it to those.
    assert_eq!(t.for_reason(Wrong::Kind), asked_by(among, &["creature with flying", "creature with power 4 or greater",
        "creature with the same name as this creature", "non-Vampire, non-Werewolf, non-Zombie creature", "nonblack creature"]));
    assert!(t.done > 0 && t.countered > 0);
    t
}

/// Which of these descriptions of a target `among` has.
fn asked_by<'a>(among: &[Asker], words: &[&'a str]) -> Vec<&'a str> {
    words.iter().copied().filter(|w| among.iter().flat_map(|a| a.modes.iter().flatten()).any(|of| of.words == *w)).collect()
}

/// What is cast, from hand or by flashback; and the abilities.
fn spells() -> Vec<Asker> { askers().into_iter().filter(|a| matches!(a.how, How::Spell | How::Flashback)).collect() }
fn abilities() -> Vec<Asker> { askers().into_iter().filter(|a| !matches!(a.how, How::Spell | How::Flashback)).collect() }

#[test]
fn every_target_of_a_spell_a_card_of_the_pool_changes_in_response_is_looked_at_again() {
    let t = what_the_pool_changes(&spells(), "spells and casts by flashback of the pool that have a target");
    assert!(t.in_part > 0);
}

#[test]
fn every_target_of_an_ability_a_card_of_the_pool_changes_in_response_is_looked_at_again() {
    let mut among = abilities();
    for i in (0..among.len()).rev() {
        let mut also = among[i].clone();
        if also.how == How::Given {
            also.on = if also.card == "Blazing Torch" { "Doomed Traveler" } else { "Grizzled Outcasts" };
        } else if also.cost.contains("Sacrifice a creature") && printed()[&also.card].0.types.iter().any(|t| t == "Creature") {
            also.itself = true;
        } else { continue }
        among.insert(i + 1, also);
    }
    what_the_pool_changes(&among, "activated, loyalty and triggered abilities of the pool that have a target, a Blazing Torch's of a \
        creature that is a Human or not, an Evil Twin's of one that turns or not and a Skirsdag Cultist's for a creature or for itself");
}

/// CR 608.2b, by whatever could be done to a target or to a source: what
/// its words ask of it, whether it is there, whether it may be aimed at, and
/// what is nothing to them.
fn whatever_changes(among: &[Asker], words: &str, to_what: &str) -> Kept {
    let tally = RefCell::new(Kept::default());
    let boards = Boards::default();
    every(&format!("each of the {} {words}, either player's, at one of each kind of what the words allow; then nothing, or one thing \
        done to {to_what}", among.len()), |e| {
        let i = e.of(among.len());
        let asker = &among[i];
        let whose = e.of(2);
        let b = boards.of((i, whose, 0, attacks(e, asker)), asker, Guard::No, among_whom(asker, &FEW, &FEW_CREATURES));
        let who = [P0, P1][whose];
        let mode = &asker.modes[e.of(asker.modes.len())];
        // For two, the first of the kinds the words allow and the last.
        let mut list: Vec<Target> = Vec::new();
        for want in mode {
            for k in 0..want.most.min(2) {
                let kinds = one_of_each(&b.world, want, &list, who, &b.source);
                list.push(if most(asker) == 1 { e.one(&kinds) } else if k == 0 { kinds[0].clone() } else { kinds.last().unwrap().clone() });
            }
        }
        let mut to: Vec<To> = (0..list.len()).map(To::Target).collect();
        if list.len() > 1 { to.push(To::All); }
        if there(&b.source) && !asker.cost.contains("Sacrifice this") { to.push(To::Source); }
        let to = e.one(&to);
        let may: Vec<Change> = match to {
            To::Source => vec![Change::Into(Zone::Graveyard), Change::GoneAndBack, Change::Taken],
            To::Target(i) => match &list[i] { Target::Object(id) => changes(b.world.thing(*id)), _ => TO_A_PLAYER.to_vec() },
            To::All => match &list[..] {
                [Target::Player(_), ..] => vec![Change::Nothing],
                _ => {
                    let each: Vec<Vec<Change>> = list.iter().map(|t| match t { Target::Object(id) => changes(b.world.thing(*id)), _ => vec![] }).collect();
                    each[0].iter().copied().filter(|c| each.iter().all(|e| e.contains(c))).collect()
                }
            },
        };
        let change = e.one(&may);
        resolves(&b, asker, who, &list, Meanwhile::Done(change, to), &mut tally.borrow_mut());
    });
    let t = tally.into_inner();
    t.said(among);
    for (words, (_, no)) in &t.words {
        let (hexproof, protection) = if no.contains_key(&None) { (Wrong::Hexproof, Wrong::Protection) } else { (Wrong::PlayerHexproof, Wrong::PlayerProtection) };
        // A card and a spell have neither, and what is one's own is no less
        // one's target for hexproof.
        if words.contains("card") || words == "spell" { continue; }
        assert!(no.contains_key(&Some(protection)), "\"{words}\" was never out of reach by protection");
        assert!(no.contains_key(&Some(hexproof)) || words == "creature you control", "\"{words}\" was never out of reach by hexproof");
    }
    assert_eq!(t.for_reason(Wrong::Kind), asked_by(among, &["attacking creature", "creature with flying", "creature with power 4 or greater",
        "non-Demon creature", "non-Human creature", "non-Vampire, non-Werewolf, non-Zombie creature", "nonblack creature"]));
    assert_eq!(t.for_reason(Wrong::Whose), asked_by(among, &["creature defending player controls", "creature you control", "creature you don't control"]));
    assert!(t.done > 0 && t.countered > 0);
    t
}

#[test]
fn every_target_of_a_spell_is_looked_at_again_as_it_resolves() {
    let t = whatever_changes(&spells(), "spells and casts by flashback of the pool that have a target", "the target, or to one or both of two");
    assert!(t.in_part > 0);
}

#[test]
fn every_target_of_an_ability_is_looked_at_again_as_it_resolves() {
    let t = whatever_changes(&abilities(), "activated, loyalty and triggered abilities of the pool that have a target",
        "the target, or to the source if that is still there");
    assert!(t.sourceless > 0);
}

// ------------------------------------------------------ what is chosen, and is no target

/// Evil Twin: "You may have this creature enter as a copy of any creature on
/// the battlefield." It is a choice made before it enters (CR 614.12a) and no
/// target (115.1), so neither hexproof nor protection keeps a creature from
/// it. A creature is what its type line says is one, the face that is up of a
/// double-faced one (712.6d), and a token is one.
#[test]
fn every_permanent_there_is_may_be_what_an_evil_twin_enters_as_exactly_if_it_is_a_creature() {
    let reg = CARDS.with(Rc::clone);
    let mut faces: Vec<(&str, Option<&Face>)> = vec![("", None)];
    for (name, (front, back)) in printed() {
        if reg.get_id_by_name(name).is_none() || ["Instant", "Sorcery"].iter().any(|t| front.types.iter().any(|x| x == t)) { continue; }
        for face in [Some(front), back.as_ref()].into_iter().flatten() { faces.push((name.as_str(), Some(face))); }
    }
    let spirit = spirit_token();
    let both = RefCell::new([0usize; 2]);
    every("an Evil Twin cast by either player beside each permanent card of the pool, each double-faced one with either face up, and a \
           Spirit token, either player's (but an Essence of the Wild of the caster's, as which it enters without a choice); each \
           creature as it is, with hexproof, or with protection from creatures; a Grizzly Bears and a Glorious Anthem of each player", |e| {
        let (who, whose) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let of_the_other_cards = |&(card, _): &(&str, Option<&Face>)| card != "Essence of the Wild" || whose != who;
        let may: Vec<(&str, Option<&Face>)> = faces.iter().copied().filter(of_the_other_cards).collect();
        let (card, face) = e.one(&may);
        let mut g = Game::new(Step::PrecombatMain, who);
        let bears = [P0, P1].map(|p| g.put("Grizzly Bears", p));
        for p in [P0, P1] { g.put("Glorious Anthem", p); }
        let id = match face { None => token(&mut g, &spirit, whose), Some(_) => g.put(card, whose) };
        let face = face.unwrap_or(&spirit);
        {
            let turned = printed().get(card).is_some_and(|(front, _)| front.name != face.name);
            let o = g.state.get_object_mut(id).unwrap();
            if turned { (o.is_transformed, o.name) = (true, face.name.clone()); }
            if let Some(line) = face.lines.iter().find(|l| l.starts_with("Enchant ")) {
                if line == "Enchant player" { o.attached_to_player = Some(other(whose)); } else { o.attached_to = Some(bears[usize::from(whose == P1)]); }
            }
        }
        if face.types.iter().any(|t| t == "Planeswalker") { set_loyalty(&mut g.state, id, 7); }
        let is_one = face.types.iter().any(|t| t == "Creature");
        if is_one {
            let change = e.one(&[Change::Nothing, Change::Hexproof, Change::Protected]);
            do_it(&mut g.state, &reg, &obj(id), change, CardType::Creature, 'U');
        }
        let twin = g.hand("Evil Twin", who);
        g.floats(who, 12);
        g.start();
        assert_eq!(g.state.get_object(id).unwrap().zone, Zone::Battlefield, "{} is there: {}", face.name, g.asked());
        g.cast(who, twin, &[]);
        g.pass();
        g.pass();
        let (asked, kind) = g.prompt();
        let ResolutionChoiceKind::ChooseTarget { options, optional, .. } = kind else { panic!("{kind:?}: {}", g.asked()) };
        assert_eq!((asked, optional), (who, true));
        let mut want: Vec<Target> = bears.iter().map(|&b| obj(b)).collect();
        if is_one { want.push(obj(id)); }
        assert_eq!((options.len(), options.iter().all(|t| want.contains(t))), (want.len(), want.iter().all(|t| options.contains(t))),
            "{} among {options:?}, and {want:?} are the creatures", face.name);
        // Named all the same, what is no creature is no answer, and the
        // question stands; the Twin does not enter until it has one.
        let (at, open) = (|g: &Game| g.state.get_object(twin).unwrap().zone, format!("{:?}", g.state.awaiting_action));
        assert_eq!(at(&g), Zone::Stack);
        g.answer(ResolvedChoice::ChosenTarget(Some(obj(id))));
        if !is_one {
            assert_eq!((at(&g), format!("{:?}", g.state.awaiting_action)), (Zone::Stack, open), "{}", face.name);
        } else if card == "Evil Twin" {
            // One that chose nothing, and what it says is copied too: it is
            // asked again (CR 707.5).
            assert_eq!((at(&g), g.state.awaiting_action.is_some()), (Zone::Stack, true), "{}", g.asked());
        } else {
            assert_eq!((at(&g), g.state.name_of(twin, &reg).to_string()), (Zone::Battlefield, face.name.clone()), "{}", g.asked());
        }
        both.borrow_mut()[usize::from(is_one)] += 1;
    });
    let [no, yes] = both.into_inner();
    println!("{no} no creature, {yes} creatures");
    assert!(no > 0 && yes > 0);
}
