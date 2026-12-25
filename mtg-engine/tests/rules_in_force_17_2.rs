//! Ranges for the rules of keyword actions, keyword abilities, turn-based and
//! state-based actions (CR 701.3b to 704.5m of the Comprehensive Rules in
//! force, effective November 6, 2026) that only proofs of one engine function
//! at a time ranged over, its neighbours replaced: what `rules_in_force_17.rs`
//! begins, on the engine as it ships and through its own game loop, each
//! expectation worked out here from the rule.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;
#[path = "common/meanwhile.rs"]
mod meanwhile;

use common::*;
use every::every;
use meanwhile::{a_full_table, Meanwhile, Meanwhile::*};
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind};
use mtg_engine::types::*;
use mtg_engine::view::GameView;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use table::*;

const BOTH: [PlayerId; 2] = [P0, P1];

// ---------------------------------------------------------------------------
// CR 614.3: "There are no special restrictions on casting a spell or
// activating an ability that generates a replacement effect. Such effects last
// until they're used up or their duration has expired."
// CR 614.8, 701.19a: "The next time [permanent] would be destroyed this turn,
// instead remove all damage marked on it and its controller taps it."
// CR 614.17c, 702.12b: what can't be destroyed isn't, and nothing takes the
// place of what can't happen.
// CR 701.8b: "The only ways a permanent can be destroyed are as a result of an
// effect that uses the word 'destroy' or as a result of the state-based
// actions that check for lethal damage (see rule 704.5g) or damage from a
// source with deathtouch (see rule 704.5h)."
// CR 704.5f-h: toughness 0 or less, lethal damage, deathtouch.
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Harm {
    /// Its controller pays for a regeneration shield.
    Shield,
    /// Victim of Night: "Destroy target non-Vampire, non-Werewolf,
    /// non-Zombie creature."
    Destroy,
    /// Lightning Bolt: 3 damage.
    Bolt,
    /// Blasphemous Act: 13 damage to each creature.
    Act,
    /// It fights a Typhoid Rats (Prey Upon): 1 damage from a source with
    /// deathtouch.
    Rats,
    /// Dead Weight: -2/-2.
    Weight,
    /// Tribute to Hunger or Altar's Reap has its controller sacrifice it.
    Sacrifice,
    /// The Gargoyle, "indestructible as long as it has defender", "loses
    /// defender" until end of turn.
    Defenseless,
}

/// The creature as the rules have it.
#[derive(Clone, Copy, Debug)]
struct Hurt { power: i32, toughness: i32, damage: i32, shields: u32, indestructible: bool, tapped: bool, there: bool }

impl Hurt {
    /// It would be destroyed, once.
    fn destroyed(&mut self) {
        if self.indestructible { return; }
        if self.shields == 0 { self.there = false; return; }
        self.shields -= 1;
        self.damage = 0;
        self.tapped = true;
    }
    fn befalls(&mut self, harm: Harm) {
        let mut deathtouched = false;
        match harm {
            Harm::Shield => self.shields += 1,
            Harm::Destroy => self.destroyed(),
            Harm::Bolt => self.damage += 3,
            Harm::Act => self.damage += 13,
            Harm::Rats => { self.damage += 1; deathtouched = true; }
            Harm::Weight => { self.power -= 2; self.toughness -= 2; }
            Harm::Sacrifice => self.there = false,
            Harm::Defenseless => self.indestructible = false,
        }
        // The state-based actions: what deathtouch did is asked about at the
        // first check after it and at no other.
        if self.there && self.toughness <= 0 { self.there = false; }
        if self.there && (self.damage >= self.toughness || deathtouched) { self.destroyed(); }
    }
}

/// Up to three of all the ways a creature of the pool can come to die, one
/// after another, with shields to begin with or paid for on the way: what is
/// destroyed is spared once for each shield and keeps the rest of them, what
/// can't be destroyed uses none up, and a creature of no toughness or one that
/// is sacrificed is gone whatever it has.
#[test]
fn every_way_to_die_is_a_destruction_that_a_shield_replaces_or_is_none() {
    let played: Way<(PlayerId, PlayerId, &str, u32, Vec<Harm>), (Table, Hurt, [ObjectId; 3])> = Way::new();
    every("a Manor Skeleton, a Fortress Crab or a Manor Gargoyle, which is indestructible, under a Skeletal Grimace, either player's in either player's turn, with none to two \
           regeneration shields; then up to three times over one of: another shield, Victim of Night, 3 damage, 13 damage to each creature, 1 damage \
           of a Typhoid Rats it fights, -2/-2, its sacrifice, or the Gargoyle loses defender", |e| {
        let (whose, active) = (e.one(&BOTH), e.one(&BOTH));
        let (name, power, toughness) = e.one(&[("Manor Skeleton", 2, 2), ("Fortress Crab", 2, 7), ("Manor Gargoyle", 5, 5)]);
        let shields = e.of(3) as u32;
        let mut done = vec![];
        let key = |done: &[Harm]| (whose, active, name, shields, done.to_vec());
        let (mut g, mut h, [it, rats, knot]) = played.at(0, key(&done), || {
            let mut g = Table::new(Step::PrecombatMain, active);
            let it = g.put(name, whose);
            g.put_on("Skeletal Grimace", whose, it);
            let rats = g.put("Typhoid Rats", other(whose));
            // It counts the deaths, and 39 damage does not kill it.
            let knot = g.put("Lumberknot", other(whose));
            g.state.add_counters(knot, CounterType::PlusOnePlusOne, 50);
            for p in BOTH { g.library("Forest", p, 12); }
            g.start();
            for _ in 0..shields { shield(&mut g, whose, it); }
            let h = Hurt { power, toughness, damage: 0, shields, indestructible: name == "Manor Gargoyle", tapped: false, there: true };
            (g, h, [it, rats, knot])
        });
        for n in 1..=3 {
            let mut may = vec![Harm::Shield, Harm::Destroy, Harm::Bolt, Harm::Act, Harm::Weight, Harm::Sacrifice];
            if g.there(rats) { may.push(Harm::Rats); }
            if h.indestructible { may.push(Harm::Defenseless); }
            let harm = e.one(&may);
            done.push(harm);
            (g, h, _) = played.at(n, key(&done), || {
                let (mut g, mut h) = (g.clone(), h);
                let foe = other(whose);
                let (rats_there, before) = (g.there(rats), g.counters(knot, CounterType::PlusOnePlusOne));
                let fights = h.power;
                match harm {
                    Harm::Shield => shield(&mut g, whose, it),
                    Harm::Destroy => { g.play_through(foe, "Victim of Night", &[obj(it)]); }
                    Harm::Bolt => { g.play_through(foe, "Lightning Bolt", &[obj(it)]); }
                    Harm::Act => { g.play_through(active, "Blasphemous Act", &[]); }
                    Harm::Rats => {
                        let (mine, theirs) = if active == whose { (it, rats) } else { (rats, it) };
                        g.prey_upon(active, mine, theirs);
                        g.resolve_top();
                    }
                    Harm::Weight => { g.play_through(active, "Dead Weight", &[obj(it)]); }
                    Harm::Sacrifice if active == whose => {
                        let reap = g.hand("Altar's Reap", whose);
                        g.rich();
                        g.give_priority(whose);
                        g.act_on(whose, "Altar's Reap", |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == reap));
                        while g.state.awaiting_action.is_some() { g.answer_somehow(); }
                    }
                    Harm::Sacrifice => {
                        g.play_through(foe, "Tribute to Hunger", &[Target::Player(whose)]);
                        while g.state.awaiting_action.is_some() { g.answer_somehow(); }
                    }
                    Harm::Defenseless => {
                        g.rich();
                        g.give_priority(whose);
                        g.act_on(whose, "loses defender", |a| matches!(a, Action::ActivateAbility { object_id, ability_index: 0, .. } if *object_id == it));
                        g.resolve_top();
                    }
                }
                h.befalls(harm);
                // Whoever has priority next has it with all of that done
                // (704.3), and what triggered on a death is on the stack.
                let how = format!("{name} of p{} in p{}'s turn, {shields} shields, {done:?}", whose.0, active.0);
                assert_eq!(g.there(it), h.there, "{how}\n{}", g.log());
                let rats_die = rats_there && (harm == Harm::Act || harm == Harm::Rats && fights > 0);
                assert_eq!(g.there(rats), rats_there && !rats_die, "{how}\n{}", g.log());
                if h.there {
                    let o = g.state.get_object(it).unwrap();
                    assert_eq!((g.pt(it), i32::try_from(o.damage_marked).unwrap(), o.tapped), ((h.power, h.toughness), h.damage, h.tapped), "{how}\n{}", g.log());
                } else {
                    let yard = &g.zones().graveyard[at(whose)];
                    assert!(yard.contains(&it), "{how}\n{}", g.log());
                }
                g.resolve_to(0);
                let deaths = g.counters(knot, CounterType::PlusOnePlusOne) - before;
                assert_eq!(deaths, u32::from(!h.there) + u32::from(rats_die), "{how}: the deaths it saw\n{}", g.log());
                (g, h, [it, rats, knot])
            });
            if !h.there { return; }
        }
    });
}

/// `who` pays {B} for "Regenerate this creature" and it resolves.
fn shield(g: &mut Table, who: PlayerId, it: ObjectId) {
    g.rich();
    g.give_priority(who);
    // Of its abilities, one that an Aura gave it, or the Skeleton's own.
    let skeleton = g.name(it) == "Manor Skeleton";
    g.act_on(who, "regenerate", |a| matches!(a, Action::ActivateAbility { object_id, source_card_id, .. } if *object_id == it && (skeleton || source_card_id.is_some())));
    g.resolve_top();
}

// ---------------------------------------------------------------------------
// CR 701.3b: "If an effect tries to attach an Aura, Equipment, or
// Fortification to an object or player it can't be attached to, the Aura,
// Equipment, or Fortification doesn't move. If an effect tries to attach an
// Aura, Equipment, or Fortification to the object or player it's already
// attached to, the effect does nothing."
// ---------------------------------------------------------------------------

/// Each Equipment, on nothing, on the creature it is to be moved to, or on
/// another, and something done to that creature, or the Equipment destroyed,
/// before the equip ability resolves.
#[test]
fn every_equipment_moves_to_the_creature_or_stays_where_it_is() {
    let gear: Vec<Printed> = printed().into_iter().filter(|c| c.subtypes.iter().any(|t| t == "Equipment")).collect();
    let names: Vec<&str> = gear.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names.len(), 11, "{names:?}");
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Before { OnNothing, OnIt, OnAnother }
    let games = every("each of the 11 Equipment of the pool, on nothing, on the creature it is equipped to or on another one of its controller's, either player's; before the ability \
           resolves the creature is turned over, made a Vampire, taken by the other player, given hexproof, dealt damage, exiled, returned to hand, or exiled \
           and returned to the battlefield, as far as it can be aimed at, or the Equipment is destroyed, or nothing is done", |e| {
        let name = e.one(&names);
        let who = e.one(&BOTH);
        let foe = other(who);
        let before = e.one(&[Before::OnNothing, Before::OnIt, Before::OnAnother]);
        let broken = e.yes();
        // The Mask of Avacyn gives hexproof: nothing else of the other
        // player's is aimed at who has it.
        let what = if broken { Nothing } else if name == "Mask of Avacyn" && before == Before::OnIt { e.one(&[Nothing, TurnedOver, Hexproof]) }
            else { e.one(&[Nothing, TurnedOver, Hexproof, MadeAVampire, Taken, Burned, Exiled, Returned, GoneAndBack]) };
        let mut g = Table::new(Step::PrecombatMain, who);
        let it = g.put("Villagers of Estwald", who);
        let another = g.put("Fortress Crab", who);
        let bears = g.put("Grizzly Bears", who); // to pay for the Hauberk
        let host = match before { Before::OnNothing => None, Before::OnIt => Some(it), Before::OnAnother => Some(another) };
        let sword = match host { Some(host) => g.put_on(name, who, host), None => g.put(name, who) };
        let tools = g.tools(foe);
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        g.rich();
        g.act_on(who, "equip", |a| matches!(a, Action::ActivateAbility { object_id, targets, sacrifice, .. }
            if *object_id == sword && targets.as_slice() == [obj(it)] && sacrifice.is_none_or(|s| s == bears)));
        assert_eq!(g.stack(), [On::Ability(sword)], "{name}\n{}", g.log());
        assert!(g.there(it) && g.there(another), "{name}\n{}", g.log());
        g.befalls(foe, what, it, tools);
        if broken { g.play_through(foe, "Naturalize", &[obj(sword)]); }
        g.resolve_top();
        // "Attach to target creature you control": no longer that, no longer
        // a target (608.2b).
        let how = format!("{name} {before:?}, {what:?}, broken {broken}, p{}", who.0);
        let o = g.state.get_object(sword).unwrap();
        if broken {
            assert_eq!((o.zone, o.attached_to), (Zone::Graveyard, None), "{how}\n{}", g.log());
            return;
        }
        // A 2/3 with 3 damage is there if the Mask or the Hauberk gave it 2,
        // or the Dagger's kind gives none; it is not if the ability is to.
        let given = if before == Before::OnIt { match name { "Mask of Avacyn" | "Demonmail Hauberk" => 2, "Sharpened Pitchfork" => 1, _ => 0 } } else { 0 };
        let lives = match what { Burned => given > 0 && !(name == "Demonmail Hauberk"), Exiled | Returned => false, _ => true };
        assert_eq!(g.there(it), lives || what == GoneAndBack, "{how}\n{}", g.log());
        let same = lives && what != GoneAndBack;
        let to = if same && what != Taken { Some(it) } else if before == Before::OnIt && !same { None } else { host };
        assert_eq!((o.zone, o.controller, o.attached_to), (Zone::Battlefield, who, to), "{how}\n{}", g.log());
        assert!(g.state.stack.is_empty() && g.there(another), "{how}");
    });
    assert_eq!(games, 10 * 2 * 3 * 10 + 2 * (2 * 10 + 4));
}

// ---------------------------------------------------------------------------
// CR 701.14b: "If one or both creatures instructed to fight are no longer on
// the battlefield or are no longer creatures, neither of them fights or deals
// damage. If one or both creatures are illegal targets for a resolving spell
// or ability that instructs them to fight, neither of them fights or deals
// damage."
// ---------------------------------------------------------------------------

/// Prey Upon, "Target creature you control fights target creature you don't
/// control", and Nightfall Predator, "This creature fights target creature":
/// something done to either of the two, or to both, before it resolves.
#[test]
fn every_fight_is_of_both_creatures_or_of_neither() {
    let fought = RefCell::new([0; 2]);
    every("Prey Upon or a Nightfall Predator's ability, either player's, between the Predator or a Night Revelers and a Stromkirk Patrol of the other player's; before it \
           resolves the first is taken by the other player or by its own made a Vampire, given hexproof, exiled, returned to hand, exiled and returned to \
           the battlefield, or nothing is done to it; and then the same with the second", |e| {
        const MAY: [Meanwhile; 7] = [Nothing, MadeAVampire, Taken, Hexproof, Exiled, Returned, GoneAndBack];
        let who = e.one(&BOTH);
        let foe = other(who);
        let prey = e.yes();
        let mut g = Table::new(Step::PrecombatMain, who);
        let one = g.put(if prey { "Night Revelers" } else { "Daybreak Ranger" }, who);
        let two = g.put("Stromkirk Patrol", foe);
        let tools = BOTH.map(|p| g.tools(p));
        let by_stander = g.put("Fortress Crab", foe);
        for p in BOTH { g.library("Forest", p, 5); }
        if !prey { g.with(one, |o| o.is_transformed = true); }
        g.start();
        if prey { g.prey_upon(who, one, two); } else {
            g.rich();
            g.activate(who, one, 1, &[obj(two)]);
        }
        let (on_one, on_two) = (e.one(&MAY), e.one(&MAY));
        // What is another's is taken; one's own is made a Vampire.
        g.befalls(foe, on_one, one, tools[at(foe)]);
        g.befalls(who, on_two, two, tools[at(who)]);
        g.resolve_top();
        let how = format!("prey upon {prey}, p{}, {on_one:?} and {on_two:?}", who.0);
        let legal = on_one.same_object() && on_two.same_object()
            // "You control" and "you don't", for Prey Upon.
            && !(prey && (on_one == Taken || on_two == Taken))
            // The other player's with hexproof is no legal target.
            && on_two != Hexproof;
        fought.borrow_mut()[usize::from(legal)] += 1;
        let grown = |m: Meanwhile| i32::from(m == Hexproof);
        let pinged = |m: Meanwhile| i32::from(matches!(m, MadeAVampire | Taken));
        // A 4/4 and a 4/3.
        for (id, m, foes, toughness) in [(one, on_one, on_two, 4), (two, on_two, on_one, 3)] {
            let o = g.state.get_object(id).unwrap();
            let damage = pinged(m) + if legal { 4 + grown(foes) } else { 0 };
            let zone = match m {
                Exiled => Zone::Exile,
                Returned => Zone::Hand,
                GoneAndBack => Zone::Battlefield,
                _ if damage >= toughness + grown(m) => Zone::Graveyard,
                _ => Zone::Battlefield,
            };
            assert_eq!(o.zone, zone, "{how}: {}\n{}", o.name, g.log());
            if zone == Zone::Battlefield {
                assert_eq!(i32::try_from(o.damage_marked).unwrap(), if m == GoneAndBack { 0 } else { damage }, "{how}: {}\n{}", o.name, g.log());
            }
        }
        assert_eq!(g.state.get_object(by_stander).unwrap().damage_marked, 0, "{how}");
        // Swords to Plowshares: "its controller gains life equal to its power".
        let mut lives = [20, 20];
        if on_one == Exiled { lives[at(who)] += 4; }
        if on_two == Exiled { lives[at(foe)] += 4; }
        assert_eq!(g.lives(), lives, "{how}");
    });
    assert!(fought.borrow().iter().all(|&n| n > 0), "{fought:?}");
}

// ---------------------------------------------------------------------------
// CR 701.18a: "To play a land means to put it onto the battlefield from the
// zone it's in (usually the hand). A player may play a land if they have
// priority, it's the main phase of their turn, the stack is empty, and they
// haven't played a land this turn. Playing a land is a special action (see
// rule 116), so it doesn't use the stack; it simply happens. Putting a land
// onto the battlefield as the result of a spell or ability isn't the same as
// playing a land."
// ---------------------------------------------------------------------------

/// Whoever has priority in every step of a turn, with a land played before or
/// one put onto the battlefield by a spell or an ability.
#[test]
fn every_land_is_played_once_in_its_players_main_phase_and_a_land_put_there_is_no_play() {
    const PUT: [&str; 5] = ["none", "a land played", "a Forest of Caravan Vigil's", "a Forest of a Ghost Quarter's", "one played and one of Caravan Vigil's"];
    every("a player with priority in each step in which players get it, in either player's turn, the stack empty or with an instant or an activated ability of either player's \
           on it, and a player with priority in the main phases after they have played a land that turn, had one put onto the battlefield by a Caravan Vigil or a \
           Ghost Quarter, or both; a Forest, a Clifftop Retreat and a Ghost Quarter in each hand", |e| {
        let active = e.one(&BOTH);
        let had = e.one(&PUT);
        let mut g = Table::new(Step::Upkeep, active);
        let hands = BOTH.map(|p| ["Forest", "Clifftop Retreat", "Ghost Quarter"].map(|n| g.hand(n, p)));
        let amulets = BOTH.map(|p| g.put("Traveler's Amulet", p));
        let quarters = BOTH.map(|p| g.put("Ghost Quarter", p));
        for p in BOTH { g.library("Forest", p, 9); }
        // Without an attacker there are no blocks and no damage.
        let attacker = g.put("Fortress Crab", active);
        g.start();
        let step = if had == "none" { e.one(&STEPS) } else { e.one(&[Step::PrecombatMain, Step::PostcombatMain]) };
        let mut played = false;
        if had != "none" {
            g.reach(Step::PrecombatMain, &[], &[]);
            if had.contains("played") {
                let land = g.hand("Plains", active);
                g.act(active, &Action::PlayLand { object_id: land });
                played = true;
            }
            let lands = |g: &Table| g.zones().battlefield.iter().filter(|(&id, &p)| p == active && g.is_a(id, CardType::Land)).count();
            if had.contains("Vigil") {
                let bears = g.put("Grizzly Bears", active);
                g.play_through(active, "Swords to Plowshares", &[obj(bears)]);
                let bears = g.put("Grizzly Bears", active);
                g.play_through(active, "Lightning Bolt", &[obj(bears)]);
                let before = lands(&g);
                g.play_through(active, "Caravan Vigil", &[]);
                while g.state.awaiting_action.is_some() { g.answer_somehow(); }
                assert_eq!(lands(&g), before + 1, "{}", g.log());
            }
            if had.contains("Quarter") {
                // It destroys the other player's own one in the main phase of
                // the player whose land it is to be: theirs is destroyed.
                let foe = other(active);
                g.rich();
                g.give_priority(foe);
                g.act_on(foe, "Ghost Quarter", |a| matches!(a, Action::ActivateAbility { object_id, targets, .. }
                    if *object_id == quarters[at(foe)] && targets.as_slice() == [obj(quarters[at(active)])]));
                g.resolve_top();
                while g.state.awaiting_action.is_some() { g.answer_somehow(); }
                assert!(!g.there(quarters[at(active)]) && lands(&g) == 1, "{}", g.log());
            }
        }
        g.reach(step, &[attacker], &[]);
        let who = e.one(&BOTH);
        let mut empty = true;
        match e.of(3) {
            0 => {}
            1 => { g.play(e.one(&BOTH), "Think Twice", &[]); empty = false; }
            _ => {
                let by = e.one(&BOTH);
                g.rich();
                g.give_priority(by);
                g.act_on(by, "Traveler's Amulet", |a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == amulets[at(by)]));
                empty = false;
            }
        }
        // A pass gives it to the other player, with nothing on the stack too.
        g.give_priority(who);
        assert_eq!(g.state.step, step, "{}", g.log());
        let may = who == active && matches!(step, Step::PrecombatMain | Step::PostcombatMain) && empty && !played;
        let how = format!("p{} in p{}'s {step:?}, stack empty {empty}, {had}", who.0, active.0);
        for land in hands[at(who)] {
            let play = Action::PlayLand { object_id: land };
            assert_eq!(g.legal().permits(&play), may, "{how}\n{}", g.log());
            if !may {
                let after = g.refused(who, &play);
                assert_eq!((after.zone(land), after.state.stack.len()), (Some(Zone::Hand), g.state.stack.len()), "{how}");
            }
        }
        if !may { return; }
        let land = e.one(&hands[at(who)]);
        g.act(who, &Action::PlayLand { object_id: land });
        assert_eq!((g.zone(land), g.state.get_object(land).unwrap().controller), (Some(Zone::Battlefield), who), "{how}");
        // Nothing of it was on the stack, and they have priority still.
        assert_eq!((g.state.stack.len(), g.holder(), g.state.step), (0, who, step), "{how}");
        for l in hands[at(who)] { assert!(!g.legal().permits(&Action::PlayLand { object_id: l }), "{how}: a second"); }
    });
}

// ---------------------------------------------------------------------------
// CR 701.24a: "To shuffle a library or a face-down pile of cards, randomize
// the cards within it so that no player knows their order."
// ---------------------------------------------------------------------------

/// Every card of the pool that has a library shuffled, over many seeds: every
/// order of what is left in it comes up, each card of it is in it once, and
/// neither player is shown where. The other player's library is as it was.
#[test]
fn every_shuffle_leaves_the_library_in_any_order_and_nobody_shown_it() {
    const LEFT: [&str; 3] = ["Grizzly Bears", "Lightning Bolt", "Glorious Anthem"];
    let orders: RefCell<BTreeMap<(&str, PlayerId), BTreeSet<Vec<ObjectId>>>> = RefCell::default();
    every("Memory's Journey at its caster or at the other player, Caravan Vigil, Traveler's Amulet, Ghost Quarter, Bitterheart Witch, Garruk, the Veil-Cursed and Mirror-Mad Phantasm, \
           each having either player's library of three different cards and the one it looks for shuffled; 60 seeds", |e| {
        let who = e.one(&BOTH);
        let how = e.one(&["Memory's Journey", "Memory's Journey at another", "Caravan Vigil", "Traveler's Amulet", "Ghost Quarter", "Bitterheart Witch", "Garruk Relentless", "Mirror-Mad Phantasm"]);
        let seed = e.of(60) as u64;
        let mut g = Table::new(Step::PrecombatMain, who);
        g.state.rng_state = 0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(seed + 1);
        let left = LEFT.map(|n| g.library(n, who, 1)[0]);
        let others = g.library("Forest", other(who), 3);
        // A card to be found by those that search.
        match how {
            "Caravan Vigil" | "Traveler's Amulet" | "Ghost Quarter" => { g.library("Plains", who, 1); }
            "Bitterheart Witch" => { g.library("Curse of the Bloody Tome", who, 1); }
            _ => {}
        }
        let source = match how {
            "Memory's Journey" | "Memory's Journey at another" | "Caravan Vigil" => None,
            _ => Some(g.put(how, who)),
        };
        let quarter = g.put("Ghost Quarter", other(who));
        let fodder = g.put("Fortress Crab", who);
        if how == "Garruk Relentless" { g.with(source.unwrap(), |o| o.is_transformed = true); g.state.add_counters(source.unwrap(), CounterType::Loyalty, 4); }
        g.start();
        g.rich();
        match how {
            "Memory's Journey" | "Memory's Journey at another" => {
                let by = if how == "Memory's Journey" { who } else { other(who) };
                let j = g.hand("Memory's Journey", by);
                g.give_priority(by);
                g.act_on(by, how, |a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == j && targets.first() == Some(&Target::Player(who))));
                g.answer_all();
                g.resolve_top();
            }
            "Caravan Vigil" => { g.play_through(who, how, &[]); }
            "Bitterheart Witch" => { g.play_through(who, "Lightning Bolt", &[obj(source.unwrap())]); g.answer_all(); g.resolve_top(); }
            "Ghost Quarter" => {
                g.give_priority(other(who));
                g.act_on(other(who), how, |a| matches!(a, Action::ActivateAbility { object_id, targets, .. } if *object_id == quarter && targets.as_slice() == [obj(source.unwrap())]));
                g.resolve_top();
            }
            "Garruk Relentless" => { g.activate(who, source.unwrap(), 11, &[]); g.resolve_top(); }
            _ => { g.activate(who, source.unwrap(), 0, &[]); g.resolve_top(); }
        }
        // What is asked, the search and the sacrifice, is answered with
        // something and not with nothing.
        while g.state.awaiting_action.is_some() {
            let some = match g.prompt().1 {
                ResolutionChoiceKind::ChooseFromLibrary { options, .. } if !options.is_empty() => {
                    // Not one of the three that are to stay.
                    let c = options.iter().copied().find(|c| !left.contains(c)).unwrap_or(options[0]);
                    ResolvedChoice::ChosenCard(c)
                }
                ResolutionChoiceKind::YesNo { .. } => ResolvedChoice::YesNoDecision(true),
                _ => { g.answer_somehow(); continue; }
            };
            g.answer(some);
        }
        let z = g.zones();
        assert_eq!(z.library[at(other(who))], others, "{how}: the other player's\n{}", g.log());
        let now = &z.library[at(who)];
        // The Phantasm is found where it lies, and what was above it is in the
        // graveyard: together they are the order the library was in.
        let order: Vec<ObjectId> = match how {
            "Mirror-Mad Phantasm" => z.graveyard[at(who)].iter().chain(now).copied().filter(|c| left.contains(c)).collect(),
            _ => now.clone(),
        };
        let kept: BTreeSet<ObjectId> = order.iter().copied().collect();
        let fetched = how == "Garruk Relentless";
        assert_eq!(kept.len(), order.len(), "{how}: each once");
        assert_eq!(kept.len(), if fetched { 2 } else { 3 }, "{how}: {order:?}\n{}", g.log());
        assert!(kept.iter().all(|c| left.contains(c)), "{how}\n{}", g.log());
        if fetched { assert_eq!(g.zone(left[0]), Some(Zone::Hand), "{how}: the Bears\n{}", g.log()); assert!(!g.there(fodder)); }
        if !now.is_empty() {
            for p in BOTH {
                // The library is not in what a player is shown, in any order.
                let shown = serde_json::to_string(&GameView::for_player(&g.state, p, reg())).unwrap();
                let mut turned = g.clone();
                turned.state.get_player_mut(who).library_order.reverse();
                assert_eq!(serde_json::to_string(&GameView::for_player(&turned.state, p, reg())).unwrap(), shown, "{how}: p{} is shown the order", p.0);
            }
        }
        orders.borrow_mut().entry((how, who)).or_default().insert(order);
    });
    for ((how, who), seen) in orders.borrow().iter() {
        assert_eq!(seen.len(), if *how == "Garruk Relentless" { 2 } else { 6 }, "{how} of p{}: {seen:?}", who.0);
    }
}

// ---------------------------------------------------------------------------
// CR 701.27g: "If an activated or triggered ability of a permanent that isn't
// a delayed triggered ability of that permanent tries to transform it, the
// permanent does so only if it hasn't transformed or converted since the
// ability was put onto the stack."
// ---------------------------------------------------------------------------

/// Each creature of the pool with an ability that transforms it, whichever
/// face is up: whether each face is a Human, and what brings the ability up.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Comes {
    /// "At the beginning of each upkeep, if no spells were cast last turn"
    /// on the front, "if a player cast two or more" on the back.
    Upkeep { spells: usize },
    /// "At the beginning of your upkeep".
    OwnUpkeep,
    /// Bloodline Keeper's {B}, Civilized Scholar's {T}, Ludevic's Test
    /// Subject's {1}{U}: this one of its abilities.
    Activated(usize),
    /// Homicidal Brute's, "At the beginning of your end step".
    EndStep,
    /// Thraben Sentry's, "Whenever another creature you control dies".
    Deaths,
}

#[test]
fn every_ability_that_transforms_its_source_does_so_unless_it_has_transformed_since() {
    const WOLVES: [&str; 12] = ["Daybreak Ranger", "Gatstaf Shepherd", "Grizzled Outcasts", "Hanweir Watchkeep", "Instigator Gang", "Kruin Outlaw",
        "Mayor of Avabruck", "Reckless Waif", "Tormented Pariah", "Ulvenwald Mystics", "Village Ironsmith", "Villagers of Estwald"];
    let mut cases: Vec<(&str, bool, [bool; 2], Comes)> = vec![
        ("Bloodline Keeper", false, [false, false], Comes::Activated(1)),
        ("Civilized Scholar", false, [true, true], Comes::Activated(0)),
        ("Civilized Scholar", true, [true, true], Comes::EndStep),
        ("Cloistered Youth", false, [true, false], Comes::OwnUpkeep),
        ("Delver of Secrets", false, [true, true], Comes::OwnUpkeep),
        ("Ludevic's Test Subject", false, [false, false], Comes::Activated(0)),
        ("Screeching Bat", false, [false, false], Comes::OwnUpkeep),
        ("Screeching Bat", true, [false, false], Comes::OwnUpkeep),
        ("Thraben Sentry", false, [true, true], Comes::Deaths),
    ];
    for w in WOLVES {
        cases.push((w, false, [true, false], Comes::Upkeep { spells: 0 }));
        cases.push((w, true, [true, false], Comes::Upkeep { spells: 2 }));
    }
    let faces = RefCell::new([0; 2]);
    every("each of the 12 Werewolves of the pool with either face up, Bloodline Keeper, Civilized Scholar and Homicidal Brute, Cloistered Youth, Delver of Secrets, Ludevic's Test \
           Subject, Screeching Bat and Stalking Vampire, and Thraben Sentry, either player's; its ability that transforms it on the stack, once, or twice \
           for the Keeper and the Sentry; in response none to two Moonmists, or it is exiled and returned to the battlefield", |e| {
        let (name, turned, human, comes) = e.one(&cases);
        let who = e.one(&BOTH);
        let foe = other(who);
        let twice = matches!(name, "Bloodline Keeper" | "Thraben Sentry") && e.yes();
        // Whose upkeep it is, where either player's will do.
        let active = if matches!(comes, Comes::Upkeep { .. }) { e.one(&BOTH) } else { who };
        let mut g = match comes {
            Comes::Upkeep { .. } | Comes::OwnUpkeep => Table::new(Step::EndStep, other(active)),
            Comes::EndStep => Table::new(Step::PostcombatMain, who),
            _ => Table::new(Step::PrecombatMain, who),
        };
        let it = g.put(name, who);
        g.with(it, |o| o.is_transformed = turned);
        let tools = g.tools(foe);
        let fodder = [g.put("Deranged Assistant", who), g.put("Avacyn's Pilgrim", who)];
        for _ in 0..4 { g.put("Stromkirk Patrol", who); }
        // For Delver of Secrets to reveal an instant card, and for a Scholar
        // to discard a creature card.
        if name == "Delver of Secrets" { g.library("Lightning Bolt", who, 1); }
        for p in BOTH { g.library("Grizzly Bears", p, 8); }
        if name == "Ludevic's Test Subject" { g.state.add_counters(it, CounterType::Hatchling, 4); }
        g.start();
        let times = if twice { 2 } else { 1 };
        match comes {
            Comes::Upkeep { spells } => {
                for _ in 0..spells { g.play_through(who, "Think Twice", &[]); }
                while g.state.step != Step::Upkeep { discard_or_pass(&mut g); }
            }
            Comes::OwnUpkeep => while g.state.step != Step::Upkeep { discard_or_pass(&mut g); },
            Comes::EndStep => while g.state.step != Step::EndStep { g.pass(); },
            Comes::Activated(i) => for _ in 0..times { g.rich(); g.activate(who, it, i, &[]); },
            // -1/-1 for each of its controller's creatures, and both 1/1s go.
            Comes::Deaths if twice => { g.play_through(who, "Curse of Death's Hold", &[Target::Player(who)]); }
            Comes::Deaths => { g.play_through(foe, "Lightning Bolt", &[obj(fodder[0])]); }
        }
        // With several Werewolves' or a token's triggers there is one of its own.
        let mine = g.stack().iter().filter(|s| matches!(s, On::Ability(i) | On::Trigger(i) if *i == it)).count();
        assert_eq!(mine, times, "{name}\n{}", g.log());
        let height = g.state.stack.len();
        let (mut face, mut changed, mut new) = (usize::from(turned), false, false);
        match e.of(4) {
            3 => { g.befalls(foe, GoneAndBack, it, tools); (face, new) = (0, true); }
            n => for _ in 0..n {
                g.befalls(who, TurnedOver, it, tools);
                if human[face] { face ^= 1; changed = true; }
            },
        }
        // What it does besides goes on.
        while g.state.stack.len() + times > height || g.stack().iter().any(|s| matches!(s, On::Ability(i) | On::Trigger(i) if *i == it)) {
            let own = matches!(g.stack().last(), Some(On::Ability(i) | On::Trigger(i)) if *i == it);
            g.rich();
            g.resolve_top();
            while g.state.awaiting_action.is_some() {
                let answers = g.answers();
                let yes = answers.iter().find(|a| matches!(a, ResolvedChoice::YesNoDecision(true) | ResolvedChoice::PayDecision(true) | ResolvedChoice::ChosenCard(_)));
                match yes { Some(a) => { let a = a.clone(); g.answer(a); } None => g.answer_somehow() }
            }
            if own && !new && !changed { face ^= 1; changed = true; }
            if g.state.stack.is_empty() { break; }
        }
        let o = g.state.get_object(it).unwrap();
        assert_eq!((o.zone, usize::from(o.is_transformed)), (Zone::Battlefield, face), "{name}, turned {turned}, twice {twice}\n{}", g.log());
        faces.borrow_mut()[usize::from(face == usize::from(turned))] += 1;
        if name == "Civilized Scholar" && !new {
            // "Untap this creature, then transform it"; "tap this creature,
            // then transform it": the first is done whatever comes of the other.
            assert_eq!(o.tapped, turned, "{name}\n{}", g.log());
        }
    });
    assert!(faces.borrow().iter().all(|&n| n > 0), "{faces:?}");
}

/// On through a cleanup step's discard, if there is one.
fn discard_or_pass(g: &mut Table) {
    if g.state.awaiting_action.is_some() { g.answer_somehow(); } else { g.pass(); }
}

// ---------------------------------------------------------------------------
// CR 702.2c: "Any nonzero amount of combat damage assigned to a creature by a
// source with deathtouch is considered to be lethal damage for the purposes
// of determining if excess damage is being dealt."
// CR 702.19b, d: the creature assigns lethal damage to all that block it
// before any goes on to the player or planeswalker it attacks; "If an
// attacking creature with trample [...] is blocked, but there are no creatures
// blocking it when damage is assigned, its damage is assigned to the defending
// player and/or planeswalker as though all blocking creatures have been
// assigned lethal damage."
// ---------------------------------------------------------------------------

/// Every division the attacking player may make is one the rule allows, and
/// every one the rule allows may be made.
#[test]
fn every_trampling_attackers_damage_goes_on_only_past_lethal_to_every_blocker() {
    type Division = (Vec<u32>, u32);
    let seen: RefCell<BTreeMap<String, (BTreeSet<Division>, BTreeSet<Division>)>> = RefCell::default();
    every("a Typhoid Rats or a Fortress Crab of either player's, given X more power, none to four, and trample by a Kessig Wolf Run or as much power by none, attacking a \
           player or a planeswalker; blocked by none, a Grizzly Bears, a Fortress Crab or both, the Bears with none or 1 damage, the Crab with none or 4; each \
           set of the blockers exiled before damage; every division of the damage", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let name = e.one(&["Typhoid Rats", "Fortress Crab"]);
        let x = e.of(5) as u32;
        let trample = e.yes();
        let walker = e.yes();
        let blockers = e.some(&[0usize, 1]);
        let marked = [if blockers.contains(&0) && e.yes() { 1 } else { 0 }, if blockers.contains(&1) && e.yes() { 4 } else { 0 }];
        let gone = e.some(&blockers);
        let mut g = Table::new(Step::PrecombatMain, who);
        let it = g.put(name, who);
        let run = g.put("Kessig Wolf Run", who);
        let garruk = g.put("Garruk Relentless", foe);
        g.state.add_counters(garruk, CounterType::Loyalty, 30);
        let two = [g.put("Grizzly Bears", foe), g.put("Fortress Crab", foe)];
        for p in BOTH { g.library("Forest", p, 5); }
        g.start();
        if marked[0] > 0 { g.play_through(who, "Geistflame", &[obj(two[0])]); }
        if marked[1] > 0 { for spell in ["Lightning Bolt", "Geistflame"] { g.play_through(who, spell, &[obj(two[1])]); } }
        while g.state.awaiting_action.is_none() { g.pass(); }
        g.act(who, &if walker { Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![(it, garruk)] } }
            else { Action::DeclareAttackers { attackers: vec![(it, foe)], planeswalker_attacks: vec![] } });
        let blocks: Vec<_> = blockers.iter().map(|&b| (two[b], it)).collect();
        g.reach(Step::DeclareBlockers, &[], &blocks);
        if trample {
            g.rich();
            g.give_priority(who);
            g.act_on(who, "Kessig Wolf Run", |a| matches!(a, Action::ActivateAbility { object_id, targets, x_value, .. }
                if *object_id == run && targets.as_slice() == [obj(it)] && x_value.is_none_or(|v| v == x)));
            g.pay_x(x, 0);
            g.resolve_top();
        } else {
            for _ in 0..x { g.play_through(who, "Rally the Peasants", &[]); }
        }
        let power = u32::try_from(g.pt(it).0).unwrap();
        assert_eq!(power, 1 + if trample { x } else { 2 * x }, "{}", g.log());
        for &b in &gone { g.play_through(who, "Swords to Plowshares", &[obj(two[b])]); }
        let (life, loyalty) = (g.life(foe), g.counters(garruk, CounterType::Loyalty));
        let from = g.state.game_log.len();
        g.pass();
        g.pass();
        while g.state.awaiting_action.is_some() {
            let (player, _) = g.prompt();
            assert_eq!(player, who, "the attacking player divides (510.1c)");
            let answers = g.answers();
            g.answer(e.one(&answers));
        }
        assert_eq!(g.state.step, Step::CombatDamage);

        let left: Vec<usize> = blockers.iter().copied().filter(|b| !gone.contains(b)).collect();
        let deadly = name == "Typhoid Rats";
        let toughness = [2, 6];
        let lethal: Vec<u32> = left.iter().map(|&b| if deadly { 1 } else { toughness[b] - marked[b] }).collect();
        let mut expected: BTreeSet<Division> = BTreeSet::new();
        if blockers.is_empty() || left.is_empty() && trample { expected.insert((vec![], power)); }
        else if left.is_empty() { expected.insert((vec![], 0)); }
        else {
            let each = |n: usize| if n < left.len() { 0..=power } else { 0..=0 };
            for a in each(0) { for b in each(1) {
                let to: Vec<u32> = [a, b][..left.len()].to_vec();
                let sum: u32 = to.iter().sum();
                if sum == power || sum < power && trample && to.iter().zip(&lethal).all(|(n, l)| n >= l) { expected.insert((to, power - sum)); }
            } }
        }
        let now: Vec<u32> = left.iter().map(|&b| {
            let id = two[b];
            if g.there(id) { return g.state.get_object(id).unwrap().damage_marked - marked[b]; }
            let of = format!("{} (#{})", ["Grizzly Bears", "Fortress Crab"][b], id.0);
            g.state.game_log[from..].iter().find_map(|l| l.message.split_once(" combat damage to ").filter(|(_, to)| to.starts_with(&of))
                .and_then(|(n, _)| n.rsplit(' ').next().unwrap().parse().ok())).unwrap_or_else(|| panic!("{of} died of what?\n{}", g.log()))
        }).collect();
        let past = if walker { loyalty - g.counters(garruk, CounterType::Loyalty) } else { u32::try_from(life - g.life(foe)).unwrap() };
        let how = format!("p{} {name} +{x} trample {trample} walker {walker} {blockers:?} marked {marked:?} gone {gone:?}", who.0);
        if walker { assert_eq!(g.life(foe), life, "{how}"); } else { assert_eq!(g.counters(garruk, CounterType::Loyalty), loyalty, "{how}"); }
        // Any of it from deathtouch is lethal, and so is as much as is left.
        for (i, &b) in left.iter().enumerate() {
            let dies = now[i] > 0 && deadly || now[i] + marked[b] >= toughness[b];
            assert_eq!(g.there(two[b]), !dies, "{how}: {now:?}\n{}", g.log());
        }
        let came = (now, past);
        assert!(expected.contains(&came), "{how}: {came:?} is not among {expected:?}\n{}", g.log());
        seen.borrow_mut().entry(how).or_insert_with(|| (expected, BTreeSet::new())).1.insert(came);
    });
    for (how, (expected, came)) in seen.borrow().iter() { assert_eq!(expected, came, "{how}"); }
}

// ---------------------------------------------------------------------------
// CR 702.8a: "Flash is a static ability that functions in any zone from which
// you could play the card it's on. 'Flash' means 'You may play this card any
// time you could cast an instant.'"
// ---------------------------------------------------------------------------

/// Every card of the pool in both players' hands, whoever has
/// priority in whatever step.
#[test]
fn every_card_with_flash_and_no_other_may_be_cast_whenever_an_instant_may_be() {
    let cards: Vec<Printed> = printed().into_iter().filter(|c| c.cost.is_some()).collect();
    let flash: BTreeSet<&str> = cards.iter().filter(|c| c.lines.iter().any(|l| l.split(", ").any(|k| k == "Flash"))).map(|c| c.name.as_str()).collect();
    assert_eq!(flash, ["Ambush Viper", "Snapcaster Mage", "Village Bell-Ringer"].into());
    // Some fifty at a time, and with them the instant that is cast first.
    let think = cards.iter().find(|c| c.name == "Think Twice").unwrap();
    let parts: Vec<Vec<&Printed>> = cards.chunks(50).map(|c| c.iter().filter(|c| c.name != think.name).chain([think]).collect()).collect();
    let boards: Way<(usize, PlayerId, Step), (Table, Vec<ObjectId>, [Vec<ObjectId>; 2])> = Way::new();
    every(&format!("each of the {} cards of the pool that have a mana cost in each player's hand, fifty at a time, a player with priority in each step in which players get it, in either player's \
           turn, the stack empty or with a spell of either player's on it, and something for every spell to be cast at", cards.len()), |e| {
        let part = e.of(parts.len());
        let cards = &parts[part];
        let active = e.one(&BOTH);
        let step = e.one(&STEPS);
        let (mut g, attackers, hands) = boards.at(0, (part, active, step), || {
            let mut g = Table::new(Step::Upkeep, active);
            a_full_table(&mut g);
            let hands = BOTH.map(|p| cards.iter().map(|c| g.hand(&c.name, p)).collect::<Vec<_>>());
            let attacker = g.put("Grizzly Bears", active);
            g.start();
            g.reach(step, &[attacker], &[]);
            (g, vec![attacker], hands)
        });
        let who = e.one(&BOTH);
        let under = match e.of(3) { 0 => None, n => Some(BOTH[n - 1]) };
        if let Some(p) = under { g.rich(); g.cast(p, *hands[at(p)].last().unwrap(), &[]); }
        g.give_priority(who);
        assert_eq!(g.state.step, step, "{}", g.log());
        g.rich();
        let sorcery = who == active && matches!(step, Step::PrecombatMain | Step::PostcombatMain) && under.is_none();
        // By name: of two cards of one name in a hand one is offered.
        let offered: BTreeSet<String> = g.legal().actions.iter().filter_map(|a| match a {
            Action::CastSpell { object_id, .. } if g.zone(*object_id) == Some(Zone::Hand) => Some(g.name(*object_id)), _ => None }).collect();
        let attacks = matches!(step, Step::DeclareAttackers | Step::DeclareBlockers | Step::CombatDamage | Step::EndCombat);
        assert_eq!(attackers.iter().all(|&a| g.there(a)), true);
        for (c, id) in cards.iter().zip(&hands[at(who)]) {
            if g.zone(*id) != Some(Zone::Hand) { continue; } // on the stack
            let speed = c.is("Instant") || flash.contains(c.name.as_str()) || sorcery;
            // What there is nothing to cast it at (601.2c).
            let lacks = c.lines.iter().any(|l| l.contains("ounter target")) && under.is_none()
                || c.lines.iter().any(|l| l.contains("target attacking creature")) && !attacks;
            assert_eq!(offered.contains(&c.name), speed && !lacks, "{} in p{}'s hand, p{}'s {step:?}, under {under:?}\n{}", c.name, who.0, active.0, g.log());
        }
    });
}

// ---------------------------------------------------------------------------
// CR 702.16b: "A permanent or player with protection can't be targeted by
// spells with the stated quality and can't be targeted by abilities from a
// source with the stated quality."
// ---------------------------------------------------------------------------

/// What a creature is, for the texts that ask: whose, what it is called, its
/// types, whether it flies.
#[derive(Clone, Debug)]
struct Is { id: ObjectId, name: &'static str, whose: PlayerId, types: Vec<&'static str>, flies: bool }

/// Every ability of the pool's creatures that targets a creature, and a
/// Blazing Torch's on creatures of three kinds: exactly the creatures it may
/// be aimed at are offered, and one it may not be is refused.
#[test]
fn every_ability_of_a_creature_is_aimed_at_what_has_no_protection_from_it() {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Way1 { Activated(usize), Enters, Dies, Attacks, EndStep, Torch }
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum At { Any, Another, NonHuman, Vampire, Flying, Prey, NonDemon, Theirs, Yours }
    // The name, whether it is turned over, its types, how the ability comes
    // about, and what it says it targets.
    const FROM: [(&str, bool, &[&str], Way1, At); 19] = [
        ("Avacynian Priest", false, &["Human"], Way1::Activated(0), At::NonHuman),
        ("Olivia Voldaren", false, &["Vampire"], Way1::Activated(0), At::Another),
        ("Olivia Voldaren", false, &["Vampire"], Way1::Activated(1), At::Vampire),
        ("Daybreak Ranger", false, &["Human", "Werewolf"], Way1::Activated(0), At::Flying),
        ("Daybreak Ranger", true, &["Werewolf"], Way1::Activated(1), At::Any),
        ("Skirsdag Cultist", false, &["Human"], Way1::Activated(0), At::Any),
        ("Elder of Laurels", false, &["Human"], Way1::Activated(0), At::Any),
        ("Fiend Hunter", false, &["Human"], Way1::Enters, At::Another),
        ("Slayer of the Wicked", false, &["Human"], Way1::Enters, At::Prey),
        ("Geistcatcher's Rig", false, &["Construct"], Way1::Enters, At::Flying),
        ("Crossway Vampire", false, &["Vampire"], Way1::Enters, At::Any),
        ("Morkrut Banshee", false, &["Spirit"], Way1::Enters, At::Any),
        ("Pitchburn Devils", false, &["Devil"], Way1::Dies, At::Any),
        ("Elder Cathar", false, &["Human"], Way1::Dies, At::Yours),
        ("Grimgrin, Corpse-Born", false, &["Zombie"], Way1::Attacks, At::Theirs),
        ("Reaper from the Abyss", false, &["Demon"], Way1::EndStep, At::NonDemon),
        ("Walking Corpse", false, &["Zombie"], Way1::Torch, At::Any),
        ("Stromkirk Patrol", false, &["Vampire"], Way1::Torch, At::Any),
        ("Grizzly Bears", false, &["Bear"], Way1::Torch, At::Any),
    ];
    every("each ability of a creature of the pool that targets a creature, activated or triggered by its entering, dying or attacking or by the end step, and a Blazing Torch's on a \
           Zombie, a Vampire and a Bear, either player's; its source made a Vampire before or not where it can be; each player with an Elite Inquisitor, a Grave Bramble and a \
           creature of each of five other kinds; a Spare from Evil cast by either player or none", |e| {
        let (name, turned, types, how, at_what) = e.one(&FROM);
        let who = e.one(&BOTH);
        let foe = other(who);
        let vampired = !matches!(how, Way1::Enters) && !types.contains(&"Vampire") && e.yes();
        let spared = e.one(&[None, Some(P0), Some(P1)]);
        let mut g = Table::new(Step::PrecombatMain, who);
        let mut all: Vec<Is> = vec![];
        for p in BOTH {
            for (name, types, flies) in [("Elite Inquisitor", vec!["Human"], false), ("Grave Bramble", vec!["Plant"], false), ("Chapel Geist", vec!["Spirit"], true),
                ("Markov Patrician", vec!["Vampire"], false), ("Villagers of Estwald", vec!["Human", "Werewolf"], false), ("Diregraf Ghoul", vec!["Zombie"], false),
                ("Thraben Purebloods", vec!["Dog"], false)] {
                all.push(Is { id: g.put(name, p), name, whose: p, types, flies });
            }
            g.library("Forest", p, 9);
        }
        let olivia = g.put("Olivia Voldaren", foe);
        all.push(Is { id: olivia, name: "Olivia Voldaren", whose: foe, types: vec!["Vampire"], flies: true });
        let dead = g.put("Festerhide Boar", foe);
        let source = if how == Way1::Enters { None } else {
            let id = g.put(name, who);
            g.with(id, |o| o.is_transformed = turned);
            let mut types = types.to_vec();
            if vampired { types.push("Vampire"); }
            all.push(Is { id, name, whose: who, types, flies: matches!(name, "Olivia Voldaren" | "Reaper from the Abyss") });
            Some(id)
        };
        if how == Way1::Torch { g.put_on("Blazing Torch", who, source.unwrap()); }
        g.start();
        // "Morbid": a creature has died.
        g.play_through(foe, "Lightning Bolt", &[obj(dead)]);
        g.resolve_to(0);
        if vampired {
            g.rich();
            g.activate(foe, olivia, 0, &[obj(source.unwrap())]);
            g.resolve_top();
        }
        if let Some(p) = spared { g.play_through(p, "Spare from Evil", &[]); }
        let mut types = types.to_vec();
        if vampired { types.push("Vampire"); }
        let mut source = source;
        g.rich();
        let offered: BTreeSet<ObjectId> = match how {
            Way1::Activated(_) | Way1::Torch => {
                g.give_priority(who);
                let mut to = BTreeSet::new();
                let mut one = None;
                for a in g.legal().actions {
                    let Action::ActivateAbility { object_id, ability_index, ref targets, .. } = a else { continue };
                    if Some(object_id) != source || matches!(how, Way1::Activated(i) if i != ability_index) { continue; }
                    // A pump of the bearer's own has no target.
                    if let [Target::Object(t)] = targets.as_slice() { if g.is_a(*t, CardType::Creature) { to.insert(*t); one = Some(a.clone()); } }
                }
                // Aimed at each creature it is not offered at, it is refused.
                if let Some(Action::ActivateAbility { .. }) = &one {
                    for x in &all {
                        if to.contains(&x.id) { continue; }
                        let mut aimed = one.clone().unwrap();
                        let Action::ActivateAbility { targets, .. } = &mut aimed else { unreachable!() };
                        *targets = vec![obj(x.id)];
                        let after = g.refused(who, &aimed);
                        assert!(after.state.stack.is_empty() && !after.state.get_object(source.unwrap()).unwrap().tapped, "{name} at {}", x.name);
                    }
                }
                to
            }
            _ => {
                match how {
                    Way1::Enters => {
                        let card = g.play_through(who, name, &[]);
                        all.push(Is { id: card, name, whose: who, types: types.clone(), flies: false });
                        source = Some(card);
                    }
                    Way1::Dies => { g.play_through(foe, "Swords to Plowshares", &[obj(olivia)]); all.retain(|x| x.id != olivia); g.play_through(foe, "Doom Blade", &[obj(source.unwrap())]); }
                    Way1::Attacks => {
                        while !matches!(g.state.awaiting_action, Some(AwaitingAction::DeclareAttackers)) { g.pass(); }
                        g.attack(&[source.unwrap()]);
                    }
                    _ => while g.state.step != Step::EndStep { g.onward(&[], &[]); },
                }
                match &g.state.awaiting_action {
                    Some(_) => match g.prompt().1 {
                        ResolutionChoiceKind::ChooseTarget { options, .. } | ResolutionChoiceKind::ChooseTargetSet { options, .. } => {
                            assert_eq!(g.prompt().0, who, "{name}: its controller targets");
                            options.iter().filter_map(|t| match t { Target::Object(id) if g.is_a(*id, CardType::Creature) => Some(*id), _ => None }).collect()
                        }
                        other => panic!("{name}: {other:?}"),
                    },
                    // The only one there is is not asked about.
                    None => g.state.stack.iter().flat_map(|s| s.as_trigger().map(|t| t.chosen_targets().to_vec()).unwrap_or_default())
                        .filter_map(|t| match t { Target::Object(id) => Some(id), _ => None }).collect(),
                }
            }
        };
        let evil = !types.contains(&"Human");
        let expected: BTreeSet<ObjectId> = all.iter().filter(|x| g.there(x.id)).filter(|x| {
            let of = |t: &str| x.types.contains(&t);
            let meant = match at_what {
                At::Any => true,
                At::Another => Some(x.id) != source,
                At::NonHuman => !of("Human"),
                At::Vampire => of("Vampire"),
                At::Flying => x.flies,
                At::Prey => of("Vampire") || of("Werewolf") || of("Zombie"),
                At::NonDemon => !of("Demon"),
                At::Theirs => x.whose == foe,
                At::Yours => x.whose == who,
            };
            let protected = match x.name {
                "Elite Inquisitor" => types.iter().any(|t| ["Vampire", "Werewolf", "Zombie"].contains(t)),
                "Grave Bramble" => types.contains(&"Zombie"),
                _ => false,
            } || spared == Some(x.whose) && evil && !(how == Way1::Enters && Some(x.id) == source); // it came after (611.2c)
            meant && !protected
        }).map(|x| x.id).collect();
        let names = |s: &BTreeSet<ObjectId>| s.iter().map(|&i| (g.name(i), g.state.get_object(i).unwrap().controller.0)).collect::<Vec<_>>();
        assert_eq!(names(&offered), names(&expected), "{name} of p{}, vampire {vampired}, spared {spared:?}, {how:?}\n{}", who.0, g.log());
    });
}
