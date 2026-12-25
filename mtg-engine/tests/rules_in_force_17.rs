//! Ranges for the rules of what a resolving spell or ability does and of the
//! effects it leaves behind (CR 608.2k to 616.1f of the Comprehensive Rules in
//! force, effective November 6, 2026) that only proofs of one engine
//! function at a time ranged over, its neighbours replaced. Every combination
//! of what each test says it ranges over is played on the engine as it ships,
//! nothing of it replaced, through its own game loop, and what must come of it
//! is worked out here from the rule. `rules_in_force_17_2.rs` goes on with
//! 701.3b to 704.5m.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;
#[path = "common/meanwhile.rs"]
mod meanwhile;

use common::*;
use every::every;
use meanwhile::{a_full_table, Meanwhile::*};
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::types::*;
use mtg_engine::view::GameView;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashSet};
use table::*;

const BOTH: [PlayerId; 2] = [P0, P1];

// ---------------------------------------------------------------------------
// CR 608.2k: "If an ability's effect refers to a specific untargeted object
// that has been previously referred to by that ability's cost or trigger
// condition, it still affects that object even if the object has changed
// characteristics."
// ---------------------------------------------------------------------------

/// The abilities of the pool that say "that creature" of the one they met in
/// combat: Ashmouth Hound "deals 1 damage to that creature", Creepy Doll has a
/// coin flipped and "If you win the flip, destroy that creature", Wooden Stake
/// "destroy that creature. It can't be regenerated."
///
/// Whatever the creature has become, a Werewolf, a Vampire or the other
/// player's, it is the one. What is gone, or gone and back, is another object
/// (CR 400.7), and nothing is done to it; and the ability does it whether its
/// source is still there or not (113.7a). A regeneration shield takes the
/// place of the Doll's destruction and not of the Stake's (701.19a, 701.19c).
#[test]
fn every_creature_an_ability_speaks_of_is_the_one_its_event_named() {
    let coins = RefCell::new(BTreeSet::new());
    every("Ashmouth Hound, Creepy Doll or a Fortress Crab with a Wooden Stake, either player's, attacking and blocked by, or blocking, a Human Werewolf or \
           a Vampire of the other player's, the Human made a Vampire before for the Stake; with a regeneration shield or none; as the ability waits its \
           source goes or stays, and either player has the creature turned over, made a Vampire, given hexproof, exiled, returned to its owner's \
           hand, or exiled and returned to the battlefield, or the ability's controller takes it, or nothing is done; four seeds of the coin", |e| {
        let (who, attacks, shield) = (e.one(&BOTH), e.yes(), e.yes());
        let source = e.one(&["Ashmouth Hound", "Creepy Doll", "Wooden Stake"]);
        let name = e.one(&["Villagers of Estwald", "Stromkirk Patrol"]);
        let foe = other(who);
        let mut g = Table::new(Step::PrecombatMain, if attacks { who } else { foe });
        g.state.rng_state = if source == "Creepy Doll" { 1 + e.of(4) as u64 } else { 1 };
        let bearer = if source == "Wooden Stake" { "Fortress Crab" } else { source };
        let mine = g.put(bearer, who);
        let stake = (source == "Wooden Stake").then(|| g.put_on(source, who, mine));
        let its = g.put(name, foe);
        g.put_on("Skeletal Grimace", foe, its);
        let by_stander = g.put("Fortress Crab", foe);
        let tools = BOTH.map(|p| g.tools(p));
        for p in BOTH { g.library("Forest", p, 12); }
        g.start();
        // Its toughness as printed, +1 of the Grimace's, and the damage on it.
        let (mut toughness, mut damage, human) = (4, 0, name == "Villagers of Estwald");
        if stake.is_some() && human { g.befalls(who, MadeAVampire, its, tools[at(who)]); damage += 1; }
        let (attacker, blocker) = if attacks { (mine, its) } else { (its, mine) };
        while g.state.stack.is_empty() { g.onward(&[attacker], &[(blocker, attacker)]); }
        assert_eq!(g.triggers(), [(stake.unwrap_or(mine), who)], "{source} meets {name}\n{}", g.log());
        if source == "Creepy Doll" { damage += 1; } // its combat damage
        if shield {
            g.rich();
            g.give_priority(foe);
            g.act_on(foe, "regenerate", |a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == its));
            g.resolve_top();
        }
        if e.yes() {
            let (spell, at) = match source { "Wooden Stake" => ("Naturalize", stake.unwrap()), "Creepy Doll" => ("Swords to Plowshares", mine), _ => ("Lightning Bolt", mine) };
            g.play_through(foe, spell, &[obj(at)]);
            assert!(!g.there(at), "{}", g.log());
        }
        let mut may = vec![Nothing, MadeAVampire, Taken, Hexproof, Exiled, Returned, GoneAndBack];
        if human { may.push(TurnedOver); }
        let what = e.one(&may);
        // Only the player whose it is not can take it.
        let by = if [Nothing, Taken].contains(&what) { who } else { e.one(&BOTH) };
        g.befalls(by, what, its, tools[at(by)]);
        match what {
            MadeAVampire | Taken => damage += 1,
            TurnedOver => toughness += 3, // a 4/6
            Hexproof => toughness += 1,
            _ => {}
        }
        assert!(!what.same_object() || damage < toughness, "{name} lives to be spoken of");
        g.resolve_top();
        assert!(g.state.stack.is_empty() && g.state.awaiting_action.is_none(), "{}", g.log());

        let won = source != "Creepy Doll" || g.log().lines().rev().take(6).all(|l| !l.contains("lost the coin flip"));
        if source == "Creepy Doll" { coins.borrow_mut().insert(won); }
        let o = g.state.get_object(its).unwrap();
        let now = (o.zone, o.damage_marked, o.tapped);
        // An attacker is tapped (508.1f), and what comes back is not.
        let tapped = !attacks;
        let expected = match (what, source) {
            (Exiled, _) => (Zone::Exile, 0, false),
            (Returned, _) => (Zone::Hand, 0, false),
            (GoneAndBack, _) => (Zone::Battlefield, 0, false),
            (_, "Ashmouth Hound") => (Zone::Battlefield, damage + 1, tapped),
            _ if !won => (Zone::Battlefield, damage, tapped),
            (_, "Creepy Doll") if shield => (Zone::Battlefield, 0, true),
            _ => (Zone::Graveyard, 0, false),
        };
        let now = if now.0 == Zone::Battlefield { now } else { (now.0, 0, false) };
        assert_eq!(now, expected, "{source}, {what:?} by p{}\n{}", by.0, g.log());
        assert_eq!((g.zone(by_stander), g.state.get_object(by_stander).unwrap().damage_marked), (Some(Zone::Battlefield), 0));
    });
    assert_eq!(coins.borrow().len(), 2, "a coin won and one lost");
}

// ---------------------------------------------------------------------------
// CR 608.2n: "As the final part of an instant or sorcery spell's resolution,
// the spell is put into its owner's graveyard. As the final part of an
// ability's resolution, the ability is removed from the stack and ceases to
// exist."
// ---------------------------------------------------------------------------

/// The stack as each player is shown it, the top first: what each entry is
/// of, and whether it is the one resolving.
fn stack_shown(g: &Table) -> Vec<(ObjectId, bool)> {
    let [one, two] = BOTH.map(|p| GameView::for_player(&g.state, p, reg()).stack.iter()
        .map(|s| (s.source_id.unwrap_or(s.object_id), s.resolving)).collect::<Vec<_>>());
    assert_eq!(one, two, "the stack is public (CR 400.2)");
    one
}

/// Each instant and sorcery, cast at everything it can be cast at: while it
/// asks anything it is on the stack, and in its owner's graveyard, or in exile
/// if it was cast by flashback (702.34a), once it is done. It is put there
/// after everything it did itself, what it had milled, discarded, destroyed or
/// countered, and before the state-based actions that its damage calls for.
#[test]
fn every_spell_is_put_into_the_graveyard_after_all_that_it_does_and_before_what_dies_of_it() {
    let spells: Vec<Printed> = printed().into_iter().filter(|c| c.is("Instant") || c.is("Sorcery")).collect();
    let how_many = spells.len();
    let games = every(&format!("each of the {how_many} instant and sorcery cards of the pool, cast by either player from the hand, or from the graveyard for its flashback cost, \
           with each target and each additional cost it can be cast with, an instant above a spell of the other player's; nothing paid that \
           may be paid or not, and every other question answered with the first answer there is"), |e| {
        let spell = e.one(&spells);
        let who = e.one(&BOTH);
        let back = spell.flashback().is_some() && e.yes();
        let foe = other(who);
        let mut g = Table::new(Step::PrecombatMain, if spell.name == "Rebuke" { foe } else { who });
        a_full_table(&mut g);
        let card = if back { g.graveyard(&spell.name, who) } else { g.hand(&spell.name, who) };
        g.start();
        if spell.name == "Rebuke" {
            let patrol = g.state.objects_in_id_order().iter().find(|o| o.name == "Stromkirk Patrol" && o.controller == foe).unwrap().id;
            g.reach(Step::DeclareAttackers, &[patrol], &[]);
        }
        let under = spell.is("Instant").then(|| g.play(foe, "Think Twice", &[]));
        g.rich();
        g.give_priority(who);
        let offers: Vec<Action> = g.legal().actions.into_iter()
            .filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == card)).collect();
        assert!(!offers.is_empty(), "{} is not offered\n{}", spell.name, g.log());
        let offer = e.one(&offers);
        g.act(who, &offer);
        // What is chosen and paid as it is cast (601.2b-h).
        while g.state.awaiting_action.is_some() && g.zone(card) != Some(Zone::Stack) { g.answer_somehow(); }
        g.answer_all();
        let below: Vec<On> = under.into_iter().map(On::Spell).collect();
        assert_eq!(g.stack(), [below.clone(), vec![On::Spell(card)]].concat(), "{}\n{}", spell.name, g.log());

        let there = |g: &Table| g.state.objects_in_id_order().iter().filter(|o| o.zone == Zone::Battlefield).map(|o| o.id).collect::<BTreeSet<_>>();
        let before = there(&g);
        g.resolve_top();
        while g.state.awaiting_action.is_some() {
            assert_eq!(g.zone(card), Some(Zone::Stack), "{} asks {:?}\n{}", spell.name, g.prompt(), g.log());
            assert_eq!(stack_shown(&g).first(), Some(&(card, true)), "{}", spell.name);
            // "Unless its controller pays": they do not.
            if g.answers().contains(&ResolvedChoice::PayDecision(false)) { g.answer(ResolvedChoice::PayDecision(false)); } else { g.answer_somehow(); }
        }
        let z = g.zones();
        // What it countered is gone and what it did not is there, with nothing
        // of its own above that but what entering or dying has triggered.
        let countered = under.is_some() && spell.lines.iter().any(|l| l.starts_with("Counter target"));
        let below = if countered { vec![] } else { below };
        let now = g.stack();
        assert!(now.starts_with(&below) && now[below.len()..].iter().all(|s| matches!(s, On::Trigger(_))), "{}: {now:?}\n{}", spell.name, g.log());
        assert!(!z.stack.contains(&card) && stack_shown(&g).iter().all(|&(_, resolving)| !resolving), "{}", spell.name);
        if back { assert!(z.exile.contains(&card), "{}\n{}", spell.name, g.log()); return; }
        let yard = &z.graveyard[at(who)];
        let place = yard.iter().position(|&c| c == card).unwrap_or_else(|| panic!("{} is not in its owner's graveyard\n{}", spell.name, g.log()));
        let gone: BTreeSet<ObjectId> = before.difference(&there(&g)).copied().collect();
        let deals = spell.lines.iter().any(|l| l.contains(" damage "));
        for (i, c) in yard.iter().enumerate().filter(|&(i, _)| i != place) {
            // Creatures its damage was lethal to are destroyed after it.
            let dies_of_it = deals && gone.contains(c) && g.is_a(*c, CardType::Creature);
            assert!((i > place) == dies_of_it, "{}: {} is {} it\n{}", spell.name, g.name(*c), if i > place { "above" } else { "below" }, g.log());
        }
    });
    assert!(games > 500, "{games}");
}

/// The activated abilities of a card that use the stack, by its text, each with
/// whether it is for the time of a sorcery only: "Equip" (702.6a), a loyalty
/// ability (606.3), and one that says so.
fn activated(card: &Printed) -> Vec<bool> {
    card.lines.iter().filter_map(|l| {
        if l.starts_with("Equip ") || l.starts_with("Equip—") { return Some(true); }
        let (cost, effect) = l.split_once(": ")?;
        // A trigger that names an ability, one given to something else, and
        // mana abilities, which do not use the stack (605.3b).
        if cost.contains('"') || cost.starts_with("When") || effect.starts_with("Add ") { return None; }
        Some(cost.trim_start_matches(['+', '−']).parse::<u32>().is_ok() || effect.contains("Activate only as a sorcery"))
    }).collect()
}

/// `it`, the ability on top of the stack, resolves, whatever it asks
/// answered with the first answer there is: it is shown on top until it is
/// done, and then is nowhere, `below` is as it was, and no object of the game
/// is left over from it.
fn resolves_and_is_nowhere(g: &mut Table, it: On, below: &[On], how: &str) {
    let (On::Ability(source) | On::Trigger(source) | On::Spell(source)) = it;
    let objects = |g: &Table| g.state.objects_in_id_order().iter().filter(|o| !o.is_token).map(|o| o.id).collect::<Vec<_>>();
    assert_eq!(stack_shown(g)[0], (source, false), "{how}");
    let before = objects(g);
    g.resolve_top();
    while g.state.awaiting_action.is_some() {
        let shown = stack_shown(g);
        // Once it is done, what it has triggered may ask for a target.
        if !shown.iter().any(|&(_, resolving)| resolving) { assert_ne!(g.asker(), source, "{how} asks {:?}\n{}", g.prompt(), g.log()); }
        else { assert_eq!(shown[0], (source, true), "{how} asks {:?}\n{}", g.prompt(), g.log()); }
        g.answer_somehow();
    }
    // What its own doing triggered is above what was there; the ability is not.
    let stack = g.stack();
    assert!(stack.starts_with(below) && !stack.contains(&it), "{how}: {stack:?}\n{}", g.log());
    assert!(stack_shown(g).iter().all(|&(_, resolving)| !resolving) && g.state.resolving_ability.is_none(), "{how}");
    assert_eq!(objects(g), before, "{how}\n{}", g.log());
}

/// The second sentence, of each ability that is activated.
#[test]
fn every_ability_is_on_the_stack_until_it_is_done_and_then_is_nowhere() {
    let cards: Vec<Printed> = printed().into_iter().filter(|c| !activated(c).is_empty()).collect();
    let games = every(&format!("each of the {} cards of the pool with an activated ability that uses the stack, either player's in their main phase after a creature has died, each such ability with each target \
           and each cost it is offered with, with nothing beneath it or, where it is no ability of the time of a sorcery, above a spell of the other player's; every question \
           answered with the first answer there is", cards.len()), |e| {
        let card = e.one(&cards);
        let who = e.one(&BOTH);
        let mut g = Table::new(Step::PrecombatMain, who);
        a_full_table(&mut g);
        let source = g.put(&card.name, who);
        if card.is("Artifact") { g.state.add_counters(source, CounterType::Study, 3); }
        let lamb = g.put("Grizzly Bears", other(who));
        g.start();
        // "Activate only if a creature died this turn."
        g.play_through(who, "Lightning Bolt", &[obj(lamb)]);
        g.answer_all();
        while !g.state.stack.is_empty() { g.resolve_top(); g.answer_all(); }
        g.rich();
        let under = (activated(&card).contains(&false) && e.yes()).then(|| g.play(other(who), "Think Twice", &[]));
        g.rich();
        g.give_priority(who);
        let offers: Vec<Action> = g.legal().actions.into_iter().filter(|a| match a {
            Action::ActivateAbility { object_id, .. } | Action::ActivateLoyaltyAbility { object_id, .. } => *object_id == source, _ => false }).collect();
        assert!(!offers.is_empty(), "{} of p{} is offered none, above a spell {}\n{}", card.name, who.0, under.is_some(), g.log());
        let offer = e.one(&offers);
        g.act(who, &offer);
        g.answer_all();
        let below: Vec<On> = under.into_iter().map(On::Spell).collect();
        assert_eq!(g.stack(), [below.clone(), vec![On::Ability(source)]].concat(), "{}\n{}", card.name, g.log());
        resolves_and_is_nowhere(&mut g, On::Ability(source), &below, &card.name);
    });
    assert!(games > 300, "{games}");
}

/// And of each that triggers as its permanent enters, a creature having died
/// for those that ask for one.
#[test]
fn every_enters_trigger_is_on_the_stack_until_it_is_done_and_then_is_nowhere() {
    let cards: Vec<Printed> = printed().into_iter().filter(|c| c.lines.iter().any(|l| l.contains("When this ") && l.contains(" enters, "))).collect();
    let games = every(&format!("each of the {} cards of the pool with an ability that triggers as it enters, cast by either player, an Aura at each creature it can be cast at, after a creature \
           has died; the ability with each target, alone or beneath a spell of the other player's that resolves first; every other question answered with the first answer there \
           is", cards.len()), |e| {
        let card = e.one(&cards);
        let who = e.one(&BOTH);
        let mut g = Table::new(Step::PrecombatMain, who);
        a_full_table(&mut g);
        let lamb = g.put("Grizzly Bears", other(who));
        let source = g.hand(&card.name, who);
        g.start();
        g.play_through(who, "Lightning Bolt", &[obj(lamb)]);
        g.answer_all();
        while !g.state.stack.is_empty() { g.resolve_top(); g.answer_all(); }
        g.rich();
        let casts: Vec<Action> = g.legal().actions.into_iter().filter(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == source)).collect();
        g.act(who, &e.one(&casts));
        while g.state.awaiting_action.is_some() { if card.cost.as_ref().is_some_and(|c| c.x) { g.pay_x(2, 0); } else { g.answer_somehow(); } }
        g.resolve_top();
        if g.state.awaiting_action.is_some() {
            let answers = g.answers();
            g.answer(e.one(&answers));
        }
        assert_eq!(g.stack(), [On::Trigger(source)], "{}\n{}", card.name, g.log());
        if e.yes() {
            g.play(other(who), "Think Twice", &[]);
            assert_eq!(stack_shown(&g)[1], (source, false));
            g.resolve_top();
        }
        resolves_and_is_nowhere(&mut g, On::Trigger(source), &[], &card.name);
    });
    assert!(games > 100, "{games}");
}

// ---------------------------------------------------------------------------
// CR 608.3: "If the object that's resolving is a permanent spell, its
// resolution may involve several steps."
// CR 608.3b: "If the object that's resolving has a target, it checks whether
// the target is still legal, as described in 608.2b. [...] Otherwise, the
// spell doesn't resolve. It is removed from the stack and put into its
// owner's graveyard."
// CR 704.5m: "If an Aura is attached to an illegal object or player, or is not
// attached to an object or player, that Aura is put into its owner's
// graveyard."
// ---------------------------------------------------------------------------

/// Each permanent card of the pool but the Auras: it is on the stack until it
/// resolves, whatever it asks as it enters, and then the same card is the
/// permanent, its caster's. It has never been in the graveyard: one that has no
/// toughness beside two Heartless Summonings and a Glorious Anthem goes there
/// from the battlefield, and a Lumberknot sees it die.
#[test]
fn every_permanent_spell_becomes_its_permanent() {
    let cards: Vec<Printed> = printed().into_iter().filter(|c| c.cost.is_some() && !c.is("Instant") && !c.is("Sorcery") && !c.subtypes.iter().any(|t| t == "Aura")).collect();
    let died = RefCell::new(0);
    every(&format!("each of the {} permanent cards of the pool with a mana cost that are no Auras, cast by either player in their main phase, one with flash in the other \
           player's too, over a spell of the other player's; with two Heartless Summonings of the caster's or none", cards.len()), |e| {
        let card = e.one(&cards);
        let who = e.one(&BOTH);
        let foe = other(who);
        let flash = card.at_instant_speed() && e.yes();
        let shrunk = e.yes();
        let mut g = Table::new(Step::PrecombatMain, if flash { foe } else { who });
        a_full_table(&mut g);
        let knot = g.put("Lumberknot", foe);
        if shrunk { for _ in 0..2 { g.put("Heartless Summoning", who); } }
        g.hand(&card.name, who);
        g.start();
        let under = flash.then(|| g.play(foe, "Think Twice", &[]));
        g.rich();
        g.give_priority(who);
        // Of two cards of one name in the hand one is offered.
        let offer = g.legal().actions.into_iter().find(|a| matches!(a, Action::CastSpell { object_id, .. } if g.zone(*object_id) == Some(Zone::Hand) && g.name(*object_id) == card.name));
        let Some(Action::CastSpell { object_id: id, .. }) = offer else { panic!("{} is not offered\n{}", card.name, g.log()) };
        g.act(who, &offer.unwrap());
        // An X, which "creature spells you cast cost {2} less" pays, and what
        // is exiled for it.
        while g.state.awaiting_action.is_some() { if card.cost.as_ref().is_some_and(|c| c.x) { g.pay_x(2, if shrunk { 2 } else { 0 }); } else { g.answer_somehow(); } }
        let below: Vec<On> = under.into_iter().map(On::Spell).collect();
        assert_eq!(g.stack(), [below.clone(), vec![On::Spell(id)]].concat(), "{}\n{}", card.name, g.log());
        assert_eq!(stack_shown(&g)[0], (id, false));
        let yards = g.zones().graveyard;
        let before = g.state.objects_in_id_order().len();
        g.resolve_top();
        // "As this enchantment enters": it is not there yet.
        while g.state.awaiting_action.is_some() && g.zone(id) == Some(Zone::Stack) {
            assert_eq!(stack_shown(&g)[0], (id, true), "{} asks {:?}\n{}", card.name, g.prompt(), g.log());
            g.answer_somehow();
        }
        let how = format!("{} of p{}, shrunk {shrunk}", card.name, who.0);
        let o = g.state.get_object(id).unwrap();
        if card.is("Creature") && shrunk && o.zone != Zone::Battlefield {
            // It was there, and died of having no toughness (704.5f).
            assert_eq!(o.zone, Zone::Graveyard, "{how}\n{}", g.log());
            *died.borrow_mut() += 1;
            while !g.state.stack.is_empty() { g.answer_all(); if !g.state.stack.is_empty() { g.resolve_top(); } }
            assert!(g.counters(knot, CounterType::PlusOnePlusOne) > 0, "{how}: it died\n{}", g.log());
            return;
        }
        assert_eq!((o.zone, o.controller, o.owner), (Zone::Battlefield, who, who), "{how}\n{}", g.log());
        assert_eq!(g.zones().graveyard, yards, "{how}: nothing is put into a graveyard\n{}", g.log());
        assert!(g.state.objects_in_id_order().len() >= before && !g.stack().contains(&On::Spell(id)), "{how}");
        assert!(g.stack().starts_with(&below), "{how}");
        assert_eq!(g.is_a(id, CardType::Creature), card.is("Creature") || card.name == "Evil Twin", "{how}");
        assert_eq!(g.name(id), if card.name == "Evil Twin" { g.name(id) } else { card.name.clone() }, "{how}");
    });
    assert!(*died.borrow() > 20, "{died:?}");
}

/// Each Aura of the pool, with something done to the creature it is cast at
/// before it resolves or once it is on it.
///
/// Before: it enters, on that creature and its caster's, if the creature is
/// still a legal target of it, and otherwise is put into its owner's graveyard
/// without having entered. After: it stays on that creature for as long as that
/// is there, whoever controls it, hexproof or not, and once it is not is put
/// into the graveyard of the player who cast it, whosever the creature was.
#[test]
fn every_aura_is_on_what_it_was_cast_at_or_in_its_owners_graveyard() {
    let auras: Vec<Printed> = printed().into_iter().filter(|c| c.subtypes.iter().any(|t| t == "Aura")).collect();
    assert_eq!(auras.len(), 19, "{:?}", auras.iter().map(|a| &a.name).collect::<Vec<_>>());
    every("each of the 19 Auras of the pool, cast by either player at a Villagers of Estwald of either player's or, a Curse, at either player; before it resolves or \
           after, the creature is turned over, made a Vampire, taken by either player, given hexproof, dealt damage, exiled, returned to its owner's \
           hand, or exiled and returned to the battlefield, or nothing is done", |e| {
        let aura = e.one(&auras);
        let (who, whose) = (e.one(&BOTH), e.one(&BOTH));
        let mut g = Table::new(Step::PrecombatMain, who);
        for p in BOTH { g.library("Forest", p, 8); }
        let card = g.hand(&aura.name, who);
        if aura.subtypes.iter().any(|t| t == "Curse") {
            g.start();
            g.rich();
            g.cast(who, card, &[Target::Player(whose)]);
            g.resolve_top();
            let o = g.state.get_object(card).unwrap();
            assert_eq!((o.zone, o.controller, o.attached_to_player, o.attached_to), (Zone::Battlefield, who, Some(whose), None), "{}\n{}", aura.name, g.log());
            assert!(g.zones().graveyard.concat().is_empty());
            return;
        }
        let before = e.yes();
        let weighs = aura.name == "Dead Weight";
        let mut may = vec![Nothing, TurnedOver, MadeAVampire, Hexproof, Burned, Exiled, Returned, GoneAndBack];
        // A 0/1 that is dealt damage is there to be taken no longer.
        if before || !weighs { may.push(Taken); }
        let what = e.one(&may);
        let by = if matches!(what, Taken | Burned) { e.one(&BOTH) } else { other(who) };
        let it = g.put("Villagers of Estwald", whose);
        let tools = g.tools(by);
        g.start();
        g.rich();
        g.cast(who, card, &[obj(it)]);
        if !before {
            g.resolve_top();
            assert_eq!(g.state.get_object(card).unwrap().attached_to, Some(it), "{}\n{}", aura.name, g.log());
            while !g.state.stack.is_empty() { g.resolve_top(); } // Claustrophobia's
        }
        g.befalls(by, what, it, tools);
        // A 2/3 that is a 4/6 turned over, and what the Aura on it gives it.
        let given = if before { 0 } else {
            match aura.name.as_str() {
                "Dead Weight" => -2,
                "Holy Strength" | "Spectral Flight" | "Furor of the Bitten" => 2,
                "Bonds of Faith" if what != TurnedOver => 2,
                "Skeletal Grimace" => 1,
                _ => 0,
            }
        };
        let toughness = 3 + given + match what { TurnedOver => 3, Hexproof => 1, _ => 0 };
        let damage = match what { Burned => 3, MadeAVampire | Taken => 1, _ => 0 };
        let same = (what.same_object() || what == Burned) && damage < toughness;
        // An opponent's creature with hexproof is no legal target (702.11b).
        let resolves = same && !(what == Hexproof && who != whose);
        // Of a point of damage the 2/3 with -2/-2 dies, and then so does the
        // Aura.
        let same = same && !(before && weighs && resolves && toughness - 2 <= damage);
        let withered = resolves && !same;
        let tapped = g.state.get_object(it).unwrap().tapped;
        if before { g.resolve_top(); }
        let stays = if before { resolves && !withered } else { same };
        let o = g.state.get_object(card).unwrap();
        let how = format!("{}, {what:?} by p{}, before {before}", aura.name, by.0);
        if stays {
            assert_eq!((o.zone, o.controller, o.attached_to), (Zone::Battlefield, who, Some(it)), "{how}\n{}", g.log());
            // "When this Aura enters", which it has.
            assert_eq!(g.triggers().len(), usize::from(before && aura.name == "Claustrophobia"), "{how}");
        } else {
            assert_eq!(o.zone, Zone::Graveyard, "{how}\n{}", g.log());
            assert_eq!(g.zones().graveyard[at(who)].last(), Some(&card), "{how}: its owner's\n{}", g.log());
            assert!(g.state.stack.is_empty(), "{how}: it has not entered\n{}", g.log());
            assert_eq!(withered, before && weighs && matches!(what, MadeAVampire | Taken), "{how}");
            if before && g.there(it) { assert_eq!(g.state.get_object(it).unwrap().tapped, tapped); }
        }
        assert_eq!(g.there(it), same || what == GoneAndBack, "{how}\n{}", g.log());
        if g.there(it) {
            let keeps = if what == Taken { by } else { whose };
            assert_eq!(g.state.get_object(it).unwrap().controller, keeps, "{how}");
        }
    });
}

// ---------------------------------------------------------------------------
// CR 609.7: "Some effects apply to damage from a source".
// CR 614.5: "A replacement effect doesn't invoke itself repeatedly; it gets
// only one opportunity to affect an event or any modified events that may
// replace that event."
// CR 616.1: "If two or more replacement and/or prevention effects are
// attempting to modify the way an event affects an object or player, the
// affected object's controller [...] or the affected player chooses one to
// apply [...]. If two or more players have to make these choices at the same
// time, choices are made in APNAP order".
// CR 616.1f: "Once the chosen effect has been applied, this process is
// repeated [...] until there are no more left to apply."
// ---------------------------------------------------------------------------

/// An effect of the pool on combat damage that would be dealt.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Effect {
    /// Inquisitor's Flail, on what deals it or on what it would be dealt to:
    /// "it deals double that damage instead".
    Double,
    /// Undead Alchemist: "instead that player mills that many cards".
    Mill,
    /// Ghostly Possession, Moonmist, protection.
    Prevent,
    /// Unbreathing Horde: "prevent that damage and remove a +1/+1 counter
    /// from it".
    PreventAndShrink,
}

/// What has become of that damage.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Came { Dealt(u32), Milled(u32), Prevented, Shrunk }

/// Everything that can come of `n` damage with these effects to apply, one
/// after another in any order, each once.
fn comes(n: u32, effects: &[Effect]) -> BTreeSet<Came> {
    if n == 0 { return [Came::Prevented].into(); }
    if effects.is_empty() { return [Came::Dealt(n)].into(); }
    (0..effects.len()).flat_map(|i| {
        let rest: Vec<Effect> = effects.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, &x)| x).collect();
        match effects[i] {
            Effect::Double => comes(2 * n, &rest),
            Effect::Mill => [Came::Milled(n)].into(),
            Effect::Prevent => [Came::Prevented].into(),
            Effect::PreventAndShrink => [Came::Shrunk].into(),
        }
    }).collect()
}

/// An attack with everything of the pool that changes combat damage about it:
/// over all the answers the players can give, exactly what the rule's process
/// can come to does come of it, to what is attacked or blocks and to the
/// attacker, each question put to the player who is dealt the damage or
/// controls what is, and the active player asked before the other.
#[test]
fn every_order_of_the_effects_on_combat_damage_is_its_players_to_choose_and_each_applies_once() {
    type Pair = (Came, Came);
    let all: RefCell<std::collections::BTreeMap<String, (BTreeSet<Pair>, BTreeSet<Pair>)>> = RefCell::default();
    let games = every("a Makeshift Mauler, a Night Revelers or an Unbreathing Horde of four counters, either player's, with none to two Inquisitor's Flails and a Ghostly \
           Possession or none; attacking a player, its controller having none to two Undead Alchemists; or a planeswalker; or into a Fortress Crab with a Flail \
           or none or an Unbreathing Horde of one counter with a Ghostly Possession or none, the one or the other under a Spare from Evil or none, and each \
           player having an Alchemist; a Moonmist cast or none; every answer to every question", |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let name = e.one(&["Makeshift Mauler", "Night Revelers", "Unbreathing Horde"]);
        let (flails, possessed, moonmist) = (e.of(3), e.yes(), e.yes());
        let at_what = e.one(&["player", "planeswalker", "Fortress Crab", "Unbreathing Horde"]);
        let alchemists = if at_what == "player" { e.of(3) } else { 1 };
        let blocked = !matches!(at_what, "player" | "planeswalker");
        let geared = blocked && e.yes();
        let spared = blocked && e.yes();
        let how = format!("p{} {name} flails {flails} possessed {possessed} moonmist {moonmist} at {at_what} alchemists {alchemists} geared {geared} spared {spared}", who.0);
        let mut g = Table::new(Step::PrecombatMain, who);
        let it = g.put(name, who);
        if name == "Unbreathing Horde" { g.state.add_counters(it, CounterType::PlusOnePlusOne, 4); }
        for _ in 0..flails { g.put_on("Inquisitor's Flail", who, it); }
        if possessed { g.put_on("Ghostly Possession", foe, it); }
        for _ in 0..alchemists { g.put("Undead Alchemist", who); }
        g.put("Undead Alchemist", foe);
        let walker = g.put("Garruk Relentless", foe);
        g.state.add_counters(walker, CounterType::Loyalty, 30);
        let blocker = blocked.then(|| {
            let b = g.put(at_what, foe);
            if at_what == "Unbreathing Horde" { g.state.add_counters(b, CounterType::PlusOnePlusOne, 1); }
            if geared { g.put_on(if at_what == "Fortress Crab" { "Inquisitor's Flail" } else { "Ghostly Possession" }, foe, b); }
            g.put_on("Cobbled Wings", foe, b); // Ghostly Possession gives flying
            b
        });
        for p in BOTH { g.library("Forest", p, 40); }
        g.start();
        if moonmist { g.play_through(foe, "Moonmist", &[]); }
        if spared { g.play_through(foe, "Spare from Evil", &[]); }
        while !matches!(g.state.step, Step::DeclareAttackers) || g.state.awaiting_action.is_none() { g.pass(); }
        g.act(who, &if at_what == "planeswalker" {
            Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![(it, walker)] }
        } else {
            Action::DeclareAttackers { attackers: vec![(it, foe)], planeswalker_attacks: vec![] }
        });
        let blocks: Vec<_> = blocker.map(|b| (b, it)).into_iter().collect();
        while g.state.step != Step::CombatDamage { g.onward(&[], &blocks); }

        let mut asked = vec![];
        while g.state.awaiting_action.is_some() {
            let (player, choice) = g.prompt();
            let mtg_engine::state::ResolutionChoiceKind::ChooseDamageEffect { target, .. } = choice else { panic!("{how}: {choice:?}") };
            let mine = match target {
                mtg_engine::events::DamageTarget::Player(p) => p,
                mtg_engine::events::DamageTarget::Object(o) => g.state.get_object(o).unwrap().controller,
            };
            assert_eq!(player, mine, "{how}: who is asked");
            asked.push(player);
            let answers = g.answers();
            g.answer(e.one(&answers));
        }
        assert!(asked.iter().skip_while(|&&p| p == who).all(|&p| p == foe), "{how}: the active player chooses first: {asked:?}");

        // What applies to the damage it would deal, and to that it would be
        // dealt by what blocks it.
        let zombie = name != "Night Revelers";
        let mut out: Vec<Effect> = vec![Effect::Double; flails];
        if possessed { out.push(Effect::Prevent); }
        if moonmist { out.push(Effect::Prevent); }
        let mut back = out.clone();
        if at_what == "player" && zombie { out.extend(vec![Effect::Mill; alchemists]); }
        if geared {
            let gear = if at_what == "Fortress Crab" { Effect::Double } else { Effect::Prevent };
            out.push(gear);
            back.push(gear);
        }
        if spared { out.push(Effect::Prevent); }
        if at_what == "Unbreathing Horde" { out.push(Effect::PreventAndShrink); }
        if name == "Unbreathing Horde" { back.push(Effect::PreventAndShrink); }
        let to_it = if blocked { comes(1, &back) } else { [Came::Prevented].into() };
        // As much as a creature's toughness or more is seen in its dying.
        const LETHAL: Came = Came::Dealt(u32::MAX);
        let on = |c: Came, toughness: u32| match c { Came::Dealt(n) if n >= toughness => LETHAL, c => c };
        let expected: BTreeSet<Pair> = comes(4, &out).into_iter().map(|a| if at_what == "Fortress Crab" { on(a, 6) } else { a })
            .flat_map(|a| to_it.iter().map(move |&b| (a, on(b, if name == "Makeshift Mauler" { 5 } else { 4 })))).collect();

        let milled = 40 - g.zones().library[at(foe)].len() as u32;
        let marked = |id: ObjectId| g.state.get_object(id).unwrap().damage_marked;
        let came = |dealt: u32, shrunk: bool| if shrunk { Came::Shrunk } else if dealt > 0 { Came::Dealt(dealt) } else { Came::Prevented };
        let there = match at_what {
            "player" if milled > 0 => { assert_eq!(g.life(foe), 20); Came::Milled(milled) }
            "player" => came(u32::try_from(20 - g.life(foe)).unwrap(), false),
            "planeswalker" => came(33 - g.counters(walker, CounterType::Loyalty), false),
            // With its one counter gone it is a 0/0.
            "Unbreathing Horde" => came(0, !g.there(blocker.unwrap())),
            _ if g.there(blocker.unwrap()) => came(marked(blocker.unwrap()), false),
            _ => LETHAL,
        };
        let here = if g.there(it) { came(marked(it), name == "Unbreathing Horde" && g.counters(it, CounterType::PlusOnePlusOne) == 3) } else { LETHAL };
        assert!(milled == 0 || at_what == "player", "{how}");
        assert_eq!((g.life(who), g.zones().library[at(who)].len()), (20, 40), "{how}\n{}", g.log());
        let mut all = all.borrow_mut();
        let entry = all.entry(how.clone()).or_insert_with(|| (expected.clone(), BTreeSet::new()));
        assert!(expected.contains(&(there, here)), "{how}: {:?} is not among {expected:?}\n{}", (there, here), g.log());
        entry.1.insert((there, here));
    });
    for (how, (expected, seen)) in all.borrow().iter() { assert_eq!(expected, seen, "{how}"); }
    assert!(games > all.borrow().len(), "somewhere there was a choice");
}

// ---------------------------------------------------------------------------
// CR 615.3: "There are no special restrictions on casting a spell or
// activating an ability that generates a prevention effect. Such effects last
// until they're used up or their duration has expired."
// ---------------------------------------------------------------------------

/// Moonmist, "Prevent all combat damage that would be dealt this turn by
/// creatures other than Werewolves and Wolves", cast at any time of two turns:
/// it may be with no combat to come, holds for as much damage as there is,
/// and for that turn's alone.
#[test]
fn every_moonmist_is_cast_whenever_an_instant_is_and_holds_for_its_own_turn() {
    const FIRST: [Step; 8] = [Step::PrecombatMain, Step::BeginCombat, Step::DeclareAttackers, Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat,
        Step::PostcombatMain, Step::EndStep];
    const SECOND: [Step; 10] = STEPS;
    every("Moonmist cast by either player in each step in which players have priority of a turn from its main phase on and of the next, or both players one in the first \
           of the two and none after; in each turn the active player's Grizzly Bears, Night Revelers and Darkthicket Wolf attack, a Fortress Crab blocking the \
           Bears and a Darkthicket Wolf the Revelers or nothing blocking", |e| {
        let first = e.one(&BOTH);
        let blocks = e.yes();
        let (second_turn, step) = if e.yes() { (true, e.one(&SECOND)) } else { (false, e.one(&FIRST)) };
        let caster = e.one(&BOTH);
        let twice = !second_turn && e.yes();
        let mut g = Table::new(Step::PrecombatMain, first);
        // For each player: what attacks, and what stays to block.
        let team = BOTH.map(|p| ["Grizzly Bears", "Night Revelers", "Darkthicket Wolf"].map(|n| g.put(n, p)));
        let home = BOTH.map(|p| ["Fortress Crab", "Darkthicket Wolf"].map(|n| g.put(n, p)));
        for p in BOTH { g.library("Forest", p, 12); }
        g.start();
        let mut life = [20, 20];
        for turn in 0..2 {
            let active = if turn == 0 { first } else { other(first) };
            let foe = other(active);
            let [bears, revelers, wolf] = team[at(active)];
            let [crab, watch] = home[at(foe)];
            let blocking = if blocks { vec![(crab, bears), (watch, revelers)] } else { vec![] };
            let mut prevented = false;
            for s in if turn == 0 { &FIRST[..] } else { &SECOND[..] } {
                g.reach(*s, &[bears, revelers, wolf], &blocking);
                assert_eq!(g.state.active_player, active);
                if *s == Step::CombatDamage {
                    // The Wolf's two is dealt whatever was cast.
                    let unblocked = 2 + if prevented || blocks { 0 } else { 2 + 4 };
                    life[at(foe)] -= unblocked;
                    assert_eq!(g.lives(), life, "turn {turn}, {step:?} of {second_turn}\n{}", g.log());
                    let marked = |g: &Table, id: ObjectId| if g.there(id) { Some(g.state.get_object(id).unwrap().damage_marked) } else { None };
                    let expected = match (blocks, prevented) {
                        (false, _) => [Some(0); 4],
                        // The Crab deals none, and the Wolf its two to the Revelers.
                        (true, true) => [Some(0), Some(2), Some(0), Some(0)],
                        (true, false) => [Some(1), Some(2), Some(2), None],
                    };
                    assert_eq!([marked(&g, bears), marked(&g, revelers), marked(&g, crab), marked(&g, watch)], expected, "turn {turn}, {step:?} of {second_turn}\n{}", g.log());
                }
                if second_turn == (turn == 1) && *s == step {
                    g.play_through(caster, "Moonmist", &[]);
                    if twice { g.play_through(other(caster), "Moonmist", &[]); }
                    prevented = true;
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// CR 611.3: "A continuous effect may be generated by the static ability of an
// object." CR 611.3a: "A continuous effect generated by a static ability isn't
// 'locked in'; it applies at any given moment to whatever its text
// indicates." CR 611.3b: "The effect applies at all times that the permanent
// generating it is on the battlefield".
// CR 613.1f-g, 613.4c: abilities are added in layer 6, and power and toughness
// modified in layer 7, 7c, by counters too, after all the rest: what a
// creature is, and whose, is settled by then.
// ---------------------------------------------------------------------------

/// A creature as the rules have it.
#[derive(Clone, Debug)]
struct Body {
    id: ObjectId,
    name: &'static str,
    owner: PlayerId,
    whose: PlayerId,
    turned: bool,
    vampire: bool,
    token: bool,
    /// Taken by Traitorous Blood: trample and haste.
    fired_up: bool,
    counters: i32,
    damage: i32,
}

/// A permanent that gives something: whose, and what it is on.
#[derive(Clone, Debug)]
struct Gives { id: ObjectId, name: &'static str, whose: PlayerId, on: Option<ObjectId>, on_player: Option<PlayerId> }

impl Body {
    /// The face that is up: power, toughness, types and keywords, from the
    /// cards.
    fn face(&self) -> (i32, i32, Vec<&'static str>, Vec<Keyword>) {
        use Keyword::*;
        let (p, t, mut types, keywords) = match (self.name, self.turned) {
            ("Villagers of Estwald", false) => (2, 3, vec!["Human", "Werewolf"], vec![]),
            ("Villagers of Estwald", true) => (4, 6, vec!["Werewolf"], vec![]),
            ("Mayor of Avabruck", false) => (1, 1, vec!["Human", "Werewolf"], vec![]),
            ("Mayor of Avabruck", true) => (3, 3, vec!["Werewolf"], vec![]),
            ("Kruin Outlaw", false) => (2, 2, vec!["Human", "Werewolf"], vec![FirstStrike]),
            ("Kruin Outlaw", true) => (3, 3, vec!["Werewolf"], vec![DoubleStrike]),
            ("Chapel Geist", _) => (2, 3, vec!["Spirit"], vec![Flying]),
            ("Zombie Token", _) => (2, 2, vec!["Zombie"], vec![]),
            ("Olivia Voldaren", _) => (3, 3, vec!["Vampire"], vec![Flying]),
            ("Battleground Geist" | "Gallows Warden", _) => (3, 3, vec!["Spirit"], vec![Flying]),
            ("One-Eyed Scarecrow", _) => (2, 3, vec![], vec![Defender]),
            ("Angelic Overseer", _) => (5, 3, vec![], vec![Flying]),
            ("Night Revelers", _) => (4, 4, vec!["Vampire"], vec![]),
            ("Scourge of Geier Reach", _) => (3, 3, vec![], vec![]),
            ("Bloodline Keeper", true) => (5, 5, vec!["Vampire"], vec![Flying]),
            other => panic!("{other:?}"),
        };
        if self.vampire && !types.contains(&"Vampire") { types.push("Vampire"); }
        (p, t, types, keywords)
    }
    fn is(&self, subtype: &str) -> bool { self.face().2.contains(&subtype) }
}

/// The creatures and what gives them something, and how many creature cards
/// and how many instant and sorcery cards each graveyard has.
#[derive(Clone, Debug, Default)]
struct World { bodies: Vec<Body>, gives: Vec<Gives>, yard: [usize; 2], spells: [usize; 2] }

/// The Auras and the Equipment among what changes creatures.
const AURAS: [&str; 10] = ["Bonds of Faith", "Spectral Flight", "Wreath of Geists", "Holy Strength", "Dead Weight", "Furor of the Bitten", "Ghostly Possession",
    "Gruesome Deformity", "Sensory Deprivation", "Skeletal Grimace"];
const EQUIPMENT: [&str; 8] = ["Butcher's Cleaver", "Silver-Inlaid Dagger", "Sharpened Pitchfork", "Mask of Avacyn", "Cobbled Wings", "Demonmail Hauberk",
    "Runechanter's Pike", "Wooden Stake"];

impl World {
    /// Power, toughness and keywords of a creature, as its types and its
    /// controller are now, with what is on the battlefield now.
    fn now(&self, b: &Body) -> (i32, i32, HashSet<Keyword>) {
        use Keyword::*;
        let (mut p, mut t, _, keywords) = b.face();
        let mut has: HashSet<Keyword> = keywords.into_iter().collect();
        p += b.counters;
        t += b.counters;
        if b.fired_up { has.extend([Trample, Haste]); }
        let human_of = |who: PlayerId| self.bodies.iter().any(|x| x.whose == who && x.is("Human"));
        // Flying is given before power is read off it (613.1f-g).
        if self.gives.iter().any(|s| ["Spectral Flight", "Cobbled Wings", "Ghostly Possession"].contains(&s.name) && s.on == Some(b.id)) { has.insert(Flying); }
        for s in &self.gives {
            let (yours, on, another) = (b.whose == s.whose, s.on == Some(b.id), b.id != s.id);
            let turned = self.bodies.iter().any(|x| x.id == s.id && x.turned);
            let (mut dp, mut dt) = (0, 0);
            match s.name {
                "Glorious Anthem" if yours => (dp, dt) = (1, 1),
                "Heartless Summoning" if yours => (dp, dt) = (-1, -1),
                "Curse of Death's Hold" if s.on_player == Some(b.whose) => (dp, dt) = (-1, -1),
                "One-Eyed Scarecrow" if !yours && has.contains(&Flying) => dp = -1,
                "Battleground Geist" if yours && another && b.is("Spirit") => dp = 1,
                "Gallows Warden" if yours && another && b.is("Spirit") => dt = 1,
                "Intangible Virtue" if yours && b.token => { (dp, dt) = (1, 1); has.insert(Vigilance); }
                "Full Moon's Rise" if yours && b.is("Werewolf") => { dp = 1; has.insert(Trample); }
                "Mayor of Avabruck" if yours && another && b.is(if turned { "Werewolf" } else { "Human" }) => (dp, dt) = (1, 1),
                "Kruin Outlaw" if yours && turned && b.is("Werewolf") => { has.insert(Menace); }
                "Bonds of Faith" if on && b.is("Human") => (dp, dt) = (2, 2),
                "Butcher's Cleaver" if on => { dp = 3; if b.is("Human") { has.insert(Lifelink); } }
                "Silver-Inlaid Dagger" if on => dp = if b.is("Human") { 3 } else { 2 },
                "Sharpened Pitchfork" if on => { has.insert(FirstStrike); if b.is("Human") { (dp, dt) = (1, 1); } }
                "Spectral Flight" if on => (dp, dt) = (2, 2),
                "Mask of Avacyn" if on => { (dp, dt) = (1, 2); has.insert(Hexproof); }
                "Wreath of Geists" if on => { let x = i32::try_from(self.yard[at(s.whose)]).unwrap(); (dp, dt) = (x, x); }
                "Angelic Overseer" if !another && human_of(b.whose) => has.extend([Hexproof, Indestructible]),
                "Bloodline Keeper" if yours && another && b.is("Vampire") => (dp, dt) = (2, 2), // the Lord of Lineage it is
                "Holy Strength" if on => (dp, dt) = (1, 2),
                "Dead Weight" if on => (dp, dt) = (-2, -2),
                "Demonmail Hauberk" if on => (dp, dt) = (4, 2),
                "Furor of the Bitten" if on => (dp, dt) = (2, 2),
                "Skeletal Grimace" if on => (dp, dt) = (1, 1),
                "Sensory Deprivation" if on => dp = -3,
                "Wooden Stake" if on => dp = 1,
                "Cobbled Wings" | "Ghostly Possession" if on => { has.insert(Flying); }
                "Gruesome Deformity" if on => { has.insert(Intimidate); }
                "Runechanter's Pike" if on => { has.insert(FirstStrike); dp = i32::try_from(self.spells[at(s.whose)]).unwrap(); }
                "Night Revelers" if !another && human_of(other(b.whose)) => { has.insert(Haste); }
                "Scourge of Geier Reach" if !another => {
                    let x = i32::try_from(self.bodies.iter().filter(|x| x.whose != b.whose).count()).unwrap();
                    (dp, dt) = (x, x);
                }
                _ => {}
            }
            p += dp;
            t += dt;
        }
        (p, t, has)
    }
    /// The state-based actions, a check at a time (704.3): what has no
    /// toughness left or as much damage goes, and with it what it gave, and
    /// Auras and Equipment are on nothing.
    fn settle(&mut self) {
        loop {
            let gone: Vec<Body> = self.bodies.iter().filter(|b| {
                let (_, t, has) = self.now(b);
                t <= 0 || b.damage >= t && !has.contains(&Keyword::Indestructible)
            }).cloned().collect();
            if gone.is_empty() { return; }
            for b in gone {
                self.yard[at(b.owner)] += usize::from(!b.token);
                self.leaves(b.id);
            }
        }
    }
    /// The instant and sorcery cards in each graveyard, for the X of
    /// Runechanter's Pike: those cast here, by their names.
    fn count_spells(&mut self, g: &Table) {
        const CAST: [&str; 6] = ["Moan of the Unhallowed", "Moonmist", "Traitorous Blood", "Swords to Plowshares", "Naturalize", "Lightning Bolt"];
        for p in BOTH { self.spells[at(p)] = g.zones().graveyard[at(p)].iter().filter(|&&c| CAST.contains(&g.name(c).as_str())).count(); }
    }
    fn leaves(&mut self, id: ObjectId) {
        self.bodies.retain(|b| b.id != id);
        self.gives.retain(|s| s.id != id && !(s.on == Some(id) && AURAS.contains(&s.name)));
        for s in &mut self.gives { if s.on == Some(id) { s.on = None; } }
    }
}

/// Every creature there is as the world has it, and no other is there.
fn is_as(g: &Table, w: &World, how: &str) {
    const KEYWORDS: [Keyword; 13] = [Keyword::Flying, Keyword::FirstStrike, Keyword::DoubleStrike, Keyword::Trample, Keyword::Lifelink, Keyword::Vigilance,
        Keyword::Haste, Keyword::Defender, Keyword::Hexproof, Keyword::Menace, Keyword::Indestructible, Keyword::Deathtouch, Keyword::Intimidate];
    assert_eq!(g.creatures() as usize, w.bodies.len(), "{how}: the creatures there\n{}", g.log());
    for b in &w.bodies {
        let (p, t, has) = w.now(b);
        assert!(g.there(b.id), "{how}: {} is there\n{}", b.name, g.log());
        assert_eq!(g.pt(b.id), (p, t), "{how}: {} of p{}\n{}", b.name, b.whose.0, g.log());
        let now: HashSet<Keyword> = KEYWORDS.into_iter().filter(|&k| g.state.has_keyword(b.id, k, reg())).collect();
        assert_eq!(now, has, "{how}: {} of p{}\n{}", b.name, b.whose.0, g.log());
        assert_eq!(g.state.get_object(b.id).unwrap().controller, b.whose);
    }
}

/// What gives something to creatures comes among them, what they are and whose
/// they are changes before it and after, and it goes: at each moment every
/// creature is what the texts say of it at that moment, no more and no less.
#[test]
fn every_static_ability_gives_what_it_says_to_what_it_speaks_of_then_and_while_it_is_there() {
    given_by("20 permanents of the pool whose static ability changes creatures' power, toughness or keywords, what it gives depending for most on what the creature is, whose it is \
        or what else there is",
        &["Glorious Anthem", "Heartless Summoning", "Curse of Death's Hold", "One-Eyed Scarecrow", "Battleground Geist", "Gallows Warden",
        "Intangible Virtue", "Full Moon's Rise", "Mayor of Avabruck", "Kruin Outlaw", "Bonds of Faith", "Butcher's Cleaver", "Silver-Inlaid Dagger",
        "Sharpened Pitchfork", "Spectral Flight", "Mask of Avacyn", "Wreath of Geists", "Angelic Overseer", "Night Revelers", "Scourge of Geier Reach"]);
}

/// The rest of the permanents of the pool that change creatures' power,
/// toughness or keywords at all times: Instigator Gang, which gives to those
/// that attack, has a range of its own.
#[test]
fn every_other_static_ability_gives_what_it_says_and_while_it_is_there() {
    given_by("Lord of Lineage, seven Auras (Holy Strength, Dead Weight, Furor of the Bitten, Ghostly Possession, Gruesome Deformity, Sensory Deprivation, Skeletal Grimace) and four \
        Equipment (Cobbled Wings, Demonmail Hauberk, Runechanter's Pike, Wooden Stake)",
        &["Bloodline Keeper", "Holy Strength", "Dead Weight", "Furor of the Bitten", "Ghostly Possession", "Gruesome Deformity", "Sensory Deprivation", "Skeletal Grimace",
        "Cobbled Wings", "Demonmail Hauberk", "Runechanter's Pike", "Wooden Stake"]);
}

fn given_by(which: &str, givers: &[&'static str]) {
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Happens { Nothing, Moonmist, Olivia, Blood }
    use Happens as H;
    let worlds: Way<(u8, bool, usize), (Table, World)> = Way::new();
    every(&format!("each of {which}, an Aura or an Equipment on each creature it can be on and a \
           Curse on either player, cast by either player; each player with a Human Werewolf, a Spirit and two Zombie tokens, and one of them an Olivia Voldaren and, or not, \
           a Glorious Anthem there from the start, and two creature cards in that one's graveyard and one in the other's; before it comes and after it has come one of: all Humans are transformed, the Olivia, if she is there, makes the other player's Werewolf a \
           Vampire, the active player takes that player's Spirit or Werewolf, each if it is there and can be aimed at, or nothing; then it is destroyed or exiled, if it is there"), |e| {
        let who = e.one(&BOTH);
        let foe = other(who);
        let anthem = e.yes();
        let (mut g, mut w) = worlds.at(0, (who.0, anthem, 0), || {
            let mut g = Table::new(Step::PrecombatMain, who);
            let mut w = World::default();
            for p in BOTH {
                g.library("Forest", p, 9);
                for name in ["Villagers of Estwald", "Chapel Geist"] {
                    let id = g.put(name, p);
                    w.bodies.push(Body { id, name, owner: p, whose: p, turned: false, vampire: false, token: false, fired_up: false, counters: 0, damage: 0 });
                }
            }
            let olivia = g.put("Olivia Voldaren", who);
            w.bodies.push(Body { id: olivia, name: "Olivia Voldaren", owner: who, whose: who, turned: false, vampire: false, token: false, fired_up: false, counters: 0, damage: 0 });
            g.start();
            for p in [who, foe] {
                let before: BTreeSet<ObjectId> = g.tokens().into_iter().collect();
                // "Create two 2/2 black Zombie creature tokens", the other
                // player's by the same card in their own hand and turn.
                if p == who { g.play_through(p, "Moan of the Unhallowed", &[]); } else {
                    g.reach(Step::EndStep, &[], &[]);
                    g.reach(Step::PrecombatMain, &[], &[]);
                    g.play_through(p, "Moan of the Unhallowed", &[]);
                    g.reach(Step::EndStep, &[], &[]);
                    g.reach(Step::PrecombatMain, &[], &[]);
                    // One spell a turn keeps every Werewolf as it is.
                    assert_eq!(g.state.active_player, who);
                }
                for id in g.tokens().into_iter().filter(|t| !before.contains(t)) {
                    w.bodies.push(Body { id, name: "Zombie Token", owner: p, whose: p, turned: false, vampire: false, token: true, fired_up: false, counters: 0, damage: 0 });
                }
            }
            // Two creature cards in one graveyard and one in the other, for the
            // X of Wreath of Geists.
            for p in BOTH {
                let n = if p == who { 2 } else { 1 };
                for _ in 0..n { g.graveyard("Walking Corpse", p); }
                w.yard[at(p)] = n;
            }
            if anthem {
                let id = g.play_through(who, "Glorious Anthem", &[]);
                w.gives.push(Gives { id, name: "Glorious Anthem", whose: who, on: None, on_player: None });
            }
            w.count_spells(&g);
            is_as(&g, &w, "to begin with");
            (g, w)
        });
        let find = |w: &World, name: &str, p: PlayerId| w.bodies.iter().find(|b| b.name == name && b.owner == p).map(|b| b.id);
        let happens = |e: &mut every::Every, g: &mut Table, w: &mut World| {
            let aimed_at = |name: &str| find(w, name, foe).filter(|&it| {
                let b = w.bodies.iter().find(|b| b.id == it).unwrap();
                b.whose == who || !w.now(b).2.contains(&Keyword::Hexproof)
            });
            let taken: Vec<ObjectId> = ["Chapel Geist", "Villagers of Estwald"].into_iter().filter_map(aimed_at).collect();
            let mut may = vec![H::Nothing, H::Moonmist];
            if aimed_at("Villagers of Estwald").is_some() && find(w, "Olivia Voldaren", who).is_some() { may.push(H::Olivia); }
            if !taken.is_empty() { may.push(H::Blood); }
            let what = e.one(&may);
            match what {
                H::Nothing => return,
                H::Moonmist => {
                    g.play_through(who, "Moonmist", &[]);
                    let humans: Vec<bool> = w.bodies.iter().map(|b| b.is("Human")).collect();
                    for (b, human) in w.bodies.iter_mut().zip(humans) { b.turned ^= human; }
                }
                H::Olivia => {
                    let (it, olivia) = (find(w, "Villagers of Estwald", foe).unwrap(), find(w, "Olivia Voldaren", who).unwrap());
                    g.rich();
                    g.activate(who, olivia, 0, &[obj(it)]);
                    g.resolve_top();
                    for b in &mut w.bodies {
                        if b.id == it { b.vampire = true; b.damage += 1; }
                        if b.id == olivia { b.counters += 1; }
                    }
                }
                H::Blood => {
                    let it = e.one(&taken);
                    g.play_through(who, "Traitorous Blood", &[obj(it)]);
                    for b in &mut w.bodies { if b.id == it { b.whose = who; b.fired_up = true; } }
                }
            }
            w.settle();
        };
        happens(e, &mut g, &mut w);
        w.count_spells(&g);
        is_as(&g, &w, "before it comes");

        let name = e.one(givers);
        let aura = AURAS.contains(&name);
        let attached = aura || EQUIPMENT.contains(&name);
        let mut s = Gives { id: ObjectId(0), name, whose: who, on: None, on_player: None };
        if attached {
            // An Equipment on a creature its controller controls (702.6a).
            let hosts: Vec<ObjectId> = w.bodies.iter().filter(|b| !b.token && b.name != "Olivia Voldaren" && (aura || b.whose == who)).map(|b| b.id).collect();
            s.on = Some(e.one(&hosts));
        }
        if name == "Curse of Death's Hold" { s.on_player = Some(e.one(&BOTH)); }
        s.id = if let Some(p) = s.on_player { g.play_through(who, name, &[Target::Player(p)]) } else if aura { g.play_through(who, name, &[obj(s.on.unwrap())]) } else {
            let id = g.play_through(who, name, &[]);
            if let Some(host) = s.on {
                g.rich();
                // Demonmail Hauberk's "Equip—Sacrifice a creature": a token.
                let fed = (name == "Demonmail Hauberk").then(|| w.bodies.iter().find(|b| b.token && b.whose == who).unwrap().id);
                g.act_on(who, "equip", |a| matches!(a, Action::ActivateAbility { object_id, targets, sacrifice, .. }
                    if *object_id == id && targets.as_slice() == [obj(host)] && *sacrifice == fed));
                if let Some(fed) = fed { w.leaves(fed); }
                g.resolve_top();
            }
            id
        };
        if reg().card_data(reg().get_id_by_name(name).unwrap()).unwrap().power.is_some() {
            // "{B}: Transform this creature. Activate only if you control five
            // or more Vampires": that it does is not of this range.
            let lord = name == "Bloodline Keeper";
            if lord { g.with(s.id, |o| o.is_transformed = true); }
            w.bodies.push(Body { id: s.id, name, owner: who, whose: who, turned: lord, vampire: false, token: false, fired_up: false, counters: 0, damage: 0 });
        }
        w.gives.push(s.clone());
        w.count_spells(&g);
        w.settle();
        is_as(&g, &w, name);
        happens(e, &mut g, &mut w);
        w.count_spells(&g);
        is_as(&g, &w, &format!("something after {name}"));

        // And it goes, if it is there still and can be aimed at.
        if !w.gives.iter().any(|x| x.id == s.id) { return; }
        let creature = w.bodies.iter().any(|b| b.id == s.id);
        g.play_through(who, if creature { "Swords to Plowshares" } else { "Naturalize" }, &[obj(s.id)]);
        w.leaves(s.id);
        w.count_spells(&g);
        w.settle();
        is_as(&g, &w, &format!("{name} gone"));
    });
}

// ---------------------------------------------------------------------------
// CR 611.3b: "The effect applies at all times that the permanent generating it
// is on the battlefield or the object generating it is in the appropriate
// zone."
// ---------------------------------------------------------------------------

/// What each player may do and what comes of it, while this many of `name`
/// are on the battlefield, `who`'s, whose main phase it is.
fn rules_are(g: &Table, name: &str, who: PlayerId, there: u32, mauler: ObjectId, how: &str) {
    let of = |n: &str, p: PlayerId| if n == name && p == who { there } else { 0 };
    for p in BOTH {
        let (foe, mut g) = (other(p), g.clone());
        g.give_priority(p);
        let its = |zone: Zone, n: &str| g.state.objects_in_zone(zone, p).iter().find(|o| o.name == n).unwrap().id;
        let casts = |n: &str, mana: &[(ManaType, u32)], at: &[Target]| {
            let (card, mut g) = (its(Zone::Hand, n), g.clone());
            g.mana(p, mana);
            g.legal().actions.iter().any(|a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == card && targets.as_slice() == at))
        };
        let said = format!("{there} {name} of p{}, {how}: p{}", who.0, p.0);
        // "Creature spells you cast cost {2} less to cast": a {1}{G}, with flash.
        assert_eq!(casts("Ambush Viper", &[(ManaType::Green, 1)], &[]), of("Heartless Summoning", p) > 0, "{said}\n{}", g.log());
        // "You may pay {0} rather than pay the mana cost for Zombie creature
        // spells you cast."
        assert_eq!(casts("Walking Corpse", &[], &[]), of("Rooftop Storm", p) > 0 && g.state.stack.is_empty(), "{said}\n{}", g.log());
        // "Spells with the chosen name can't be cast", whoever would; "You have
        // hexproof", which their own spells do not mind.
        let banned = name == "Nevermore" && there > 0;
        assert_eq!(casts("Geistflame", &[(ManaType::Red, 1)], &[Target::Player(p)]), !banned, "{said}\n{}", g.log());
        assert_eq!(casts("Geistflame", &[(ManaType::Red, 1)], &[Target::Player(foe)]), !banned && of("Witchbane Orb", foe) == 0, "{said}\n{}", g.log());
        // "Activated abilities of artifacts can't be activated."
        let (amulet, mut paying) = (its(Zone::Battlefield, "Traveler's Amulet"), g.clone());
        paying.mana(p, &[(ManaType::Colorless, 1)]);
        assert_eq!(paying.legal().actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == amulet)),
            !(name == "Stony Silence" && there > 0), "{said}\n{}", g.log());
        // "it creates twice that many of those tokens instead", for each. A
        // 1/1 of a player whose creatures "get -1/-1" is there no longer.
        let mut t = g.clone();
        t.play_through(p, "Midnight Haunting", &[]);
        t.answer_all();
        assert_eq!(t.tokens().len(), if of("Heartless Summoning", p) > 0 { 0 } else { 2 << of("Parallel Lives", p) }, "{said}\n{}", t.log());
        // "If you would draw a card while your library has no cards in it, you
        // win the game instead", and otherwise they lose (704.5b).
        let mut t = g.clone();
        t.play_through(p, "Dream Twist", &[Target::Player(p)]);
        t.play_through(p, "Think Twice", &[]);
        t.answer_all();
        assert_eq!(t.winner(), Some(if of("Laboratory Maniac", p) > 0 { p } else { foe }), "{said}\n{}", t.log());
        // "If a Zombie you control would deal combat damage to a player,
        // instead that player mills that many cards."
        if p == who && g.state.stack.is_empty() {
            let (life, yard) = (g.life(foe), g.zones().graveyard[at(foe)].len());
            let mut t = g.clone();
            t.reach(Step::PostcombatMain, &[mauler], &[]);
            let alchemist = of("Undead Alchemist", p) > 0;
            let power = 4 - i32::try_from(of("Heartless Summoning", p)).unwrap(); // "Creatures you control get -1/-1."
            assert_eq!((life - t.life(foe), t.zones().graveyard[at(foe)].len() - yard), if alchemist { (0, 3) } else { (power, 0) }, "{said}\n{}", t.log());
        }
    }
}

/// The permanents of the pool whose static abilities change what a player may
/// do or what comes of it, and not what a creature is: nothing is changed
/// before one is there, on the stack included, everything as long as one is,
/// and nothing once the last is in the graveyard.
#[test]
fn every_rule_a_permanent_changes_is_changed_exactly_while_it_is_there() {
    const CHANGERS: [&str; 8] = ["Heartless Summoning", "Rooftop Storm", "Stony Silence", "Witchbane Orb", "Nevermore", "Parallel Lives", "Laboratory Maniac", "Undead Alchemist"];
    every("one or two of Heartless Summoning, Rooftop Storm, Stony Silence, Witchbane Orb, Nevermore naming Geistflame, Parallel Lives, Laboratory Maniac or Undead Alchemist, \
           cast by either player and then destroyed one after the other by either; before the first, with each on the stack, there, with what destroys it on the stack and gone: \
           what each player may cast for less, for nothing, at a player and at all, whether they may activate an artifact's ability, how many tokens they create, whether they win \
           or lose by a draw from no library, and what a Zombie's attack does", |e| {
        let (who, name, copies, by) = (e.one(&BOTH), e.one(&CHANGERS), e.one(&[1, 2]), e.one(&BOTH));
        let mut g = Table::new(Step::PrecombatMain, who);
        for p in BOTH {
            g.library("Forest", p, 3);
            for card in ["Ambush Viper", "Walking Corpse", "Geistflame"] { g.hand(card, p); }
            g.put("Traveler's Amulet", p);
        }
        let mauler = g.put("Makeshift Mauler", who);
        g.start();
        rules_are(&g, name, who, 0, mauler, "before it is cast");
        let mut those = Vec::new();
        for n in 1..=copies {
            let it = g.play(who, name, &[]);
            rules_are(&g, name, who, n - 1, mauler, "one more on the stack");
            g.resolve_top();
            if name == "Nevermore" {
                let mtg_engine::state::ResolutionChoiceKind::ChooseCardName { options, .. } = g.prompt().1 else { panic!("{:?}", g.prompt()) };
                let i = options.iter().position(|o| o == "Geistflame").unwrap();
                g.answer(ResolvedChoice::ChosenIndex(i, "Geistflame".into()));
            }
            assert!(g.there(it), "{}", g.log());
            // The Orb's "When this artifact enters" waits on the stack.
            assert_eq!(g.state.stack.len(), usize::from(name == "Witchbane Orb"));
            rules_are(&g, name, who, n, mauler, "as it is there");
            g.resolve_to(0);
            those.push(it);
        }
        for (n, it) in (0..copies).rev().zip(those) {
            let creature = g.is_a(it, CardType::Creature);
            g.play(by, if creature { "Doom Blade" } else { "Naturalize" }, &[obj(it)]);
            rules_are(&g, name, who, n + 1, mauler, "about to be destroyed");
            g.resolve_top();
            assert_eq!(g.zone(it), Some(Zone::Graveyard), "{}", g.log());
            rules_are(&g, name, who, n, mauler, "one destroyed");
        }
    });
}

// ---------------------------------------------------------------------------
// CR 614.1d: "Continuous effects that read '[This permanent] enters . . .' or
// '[Objects] enter [the battlefield] . . .' are replacement effects."
// CR 614.4: "Replacement effects must exist before the appropriate event
// occurs", and cannot "change something that's already happened".
// ---------------------------------------------------------------------------

/// The five lands of the pool that enter "tapped unless you control" a land of
/// one of two types: as the play is made each is there, tapped or not as its
/// text says of the lands its player controls then, and nobody has had
/// anything to do in between. A land it speaks of that comes later in the turn
/// changes nothing of it.
#[test]
fn every_land_that_enters_tapped_unless_is_tapped_as_it_is_first_seen() {
    const LANDS: [(&str, [&str; 2]); 5] = [("Clifftop Retreat", ["Mountain", "Plains"]), ("Hinterland Harbor", ["Forest", "Island"]),
        ("Isolated Chapel", ["Plains", "Swamp"]), ("Sulfur Falls", ["Island", "Mountain"]), ("Woodland Cemetery", ["Swamp", "Forest"])];
    const BASICS: [&str; 5] = ["Plains", "Island", "Swamp", "Mountain", "Forest"];
    let games = every("each of the five lands of the pool that enter tapped unless their player controls a land of one of two types, played by either player with each set of \
           the five basic lands on their side, tapped or not, and none or each of the five on the other's; and then a land of one of the two types put onto the battlefield beside \
           it by Caravan Vigil", |e| {
        let (name, unless) = e.one(&LANDS);
        let who = e.one(&BOTH);
        let mine = e.some(&BASICS);
        let tapped = !mine.is_empty() && e.yes();
        let theirs = e.yes();
        let mut g = Table::new(Step::PrecombatMain, who);
        for n in &mine { let id = g.put(n, who); g.with(id, |o| o.tapped = tapped); }
        if theirs { for n in BASICS { g.put(n, other(who)); } }
        let land = g.hand(name, who);
        let lamb = g.put("Grizzly Bears", other(who));
        let later = g.library(unless[0], who, 1)[0];
        g.start();
        let turn = (g.state.step, g.state.turn_number);
        g.act(who, &Action::PlayLand { object_id: land });
        let enters_tapped = !unless.iter().any(|u| mine.contains(u));
        assert_eq!((g.zone(land), g.state.get_object(land).unwrap().tapped), (Some(Zone::Battlefield), enters_tapped), "{name} beside {mine:?}\n{}", g.log());
        assert_eq!((g.holder(), g.state.stack.len(), (g.state.step, g.state.turn_number)), (who, 0, turn));
        // It makes mana at once exactly if it is untapped.
        let makes = g.legal().actions.iter().any(|a| matches!(a, Action::ActivateManaAbility { object_id, .. } if *object_id == land));
        assert_eq!(makes, !enters_tapped, "{name} beside {mine:?}");
        // "If a creature died this turn", the Vigil's land may go there.
        g.play_through(who, "Lightning Bolt", &[obj(lamb)]);
        g.play_through(who, "Caravan Vigil", &[]);
        g.answer_all();
        assert!(g.there(later), "{}", g.log());
        assert_eq!(g.state.get_object(land).unwrap().tapped, enters_tapped, "{name} beside {mine:?}, and {} after it\n{}", unless[0], g.log());
    });
    assert_eq!(games, 5 * 2 * (1 + 31 * 2) * 2);
}

// ---------------------------------------------------------------------------
// CR 608.2k, 603.10a, 608.2b: what a death triggers speaks of the creature
// that died as it was, whatever has become of it, and does nothing if its
// one target is illegal by the time it resolves.
// ---------------------------------------------------------------------------

/// What a watcher of deaths does, from its text.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Watch {
    /// "Whenever this creature or another creature dies, target player loses
    /// 1 life and you gain 1 life."
    Noble,
    /// "Whenever another creature dies, this creature deals 2 damage to target
    /// player or planeswalker."
    Thrower,
    /// "Whenever this creature or another creature dies, target player mills
    /// a card."
    Occultist,
    /// "Whenever a creature dies, put a +1/+1 counter on this creature."
    Lumberknot,
    /// "Whenever another Human creature dies, ..."
    Cannibals,
    /// "Whenever another creature dies, untap this creature."
    Juggernaut,
    /// "Whenever another creature dies, you may draw a card. If you do,
    /// discard a card."
    Crows,
    /// "Whenever another creature you control dies, put a +1/+1 counter on
    /// this creature."
    Mob,
    /// "Whenever another creature you control dies, you may transform this
    /// creature."
    Sentry,
    /// "Whenever a nontoken creature you control dies, put a slime counter on
    /// this enchantment, then create a green Ooze creature token".
    Grime,
    /// "Whenever a creature dealt damage by this creature this turn dies, you
    /// gain life equal to that creature's toughness."
    Ghoul,
}

/// Every card of the pool that watches creatures die, but the few that watch
/// for themselves alone, and every way for a creature to die beside it.
#[test]
fn every_death_a_card_watches_for_triggers_it_and_does_what_it_says_of_the_dead() {
    const WATCHERS: [(&str, Watch); 11] = [("Falkenrath Noble", Watch::Noble), ("Rage Thrower", Watch::Thrower), ("Selhoff Occultist", Watch::Occultist),
        ("Lumberknot", Watch::Lumberknot), ("Village Cannibals", Watch::Cannibals), ("Galvanic Juggernaut", Watch::Juggernaut), ("Murder of Crows", Watch::Crows),
        ("Unruly Mob", Watch::Mob), ("Thraben Sentry", Watch::Sentry), ("Gutter Grime", Watch::Grime), ("Abattoir Ghoul", Watch::Ghoul)];
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum Dies { Mine, Theirs, TakenByMe, MyToken }
    #[derive(Clone, Copy, PartialEq, Debug)]
    enum By { Destroyed, Fighting, WithTheWatcher }
    every("each of the 11 cards of the pool that watch other creatures die, either player's; a Village Ironsmith or a Fortress Crab dies, that player's or the other's, or taken from \
           the other, or a token copy of that player's; destroyed, in a fight with the watcher where it is a creature, or with the watcher by 13 damage to each creature; \
           a target of each player and of the other player's Liliana of the Veil, who stays or is gone before the ability resolves; and before then what died is shuffled into its \
           owner's library, or the watcher is exiled or taken by the other player, or nothing is done", |e| {
        let (name, watch) = e.one(&WATCHERS);
        let who = e.one(&BOTH);
        let foe = other(who);
        let (dies, human) = (e.one(&[Dies::Mine, Dies::Theirs, Dies::TakenByMe, Dies::MyToken]), e.yes());
        let is_creature = watch != Watch::Grime;
        let mut ways = vec![By::Destroyed];
        // It fights what its controller does not control, and the Ironsmith
        // has first strike and that is no matter in a fight.
        if is_creature && dies == Dies::Theirs { ways.push(By::Fighting); }
        if is_creature { ways.push(By::WithTheWatcher); }
        let by = e.one(&ways);
        let mut g = Table::new(Step::PrecombatMain, who);
        let it = g.put(name, who);
        let victim = if human { "Village Ironsmith" } else { "Fortress Crab" };
        let owner = if matches!(dies, Dies::Mine | Dies::MyToken) { who } else { foe };
        let mut dead = g.put(victim, owner);
        let liliana = g.put("Liliana of the Veil", foe);
        // Not there to die with the rest.
        let tools = (by != By::WithTheWatcher).then(|| g.tools(foe));
        for p in BOTH { g.library("Forest", p, 9); }
        g.start();
        if dies == Dies::TakenByMe { g.play_through(who, "Traitorous Blood", &[obj(dead)]); }
        if dies == Dies::MyToken {
            let card = dead;
            g.play_through(who, "Cackling Counterpart", &[obj(card)]);
            dead = g.tokens()[0];
            g.play_through(who, "Swords to Plowshares", &[obj(card)]);
        }
        if watch == Watch::Juggernaut { g.with(it, |o| o.tapped = true); }
        let power = if is_creature { g.pt(it).0 } else { 0 };
        let toughness = if human { 1 } else { 6 };
        if by == By::Fighting && power < toughness { return; } // nobody dies of it
        let watcher_dies = by == By::WithTheWatcher || by == By::Fighting && g.pt(it).1 <= 1;
        match by {
            By::Destroyed => { g.play_through(foe, "Doom Blade", &[obj(dead)]); }
            By::Fighting => { g.prey_upon(who, it, dead); g.resolve_top(); }
            By::WithTheWatcher => { g.play_through(who, "Blasphemous Act", &[]); }
        }
        let how = format!("{name} of p{}, {victim} {dies:?}, {by:?}", who.0);
        assert!(!g.there(dead) && (g.there(it) != watcher_dies), "{how}\n{}", g.log());
        // How often it triggers: once for each death it speaks of.
        let mine = dies != Dies::Theirs;
        let times = match watch {
            Watch::Noble | Watch::Occultist | Watch::Lumberknot => 1 + usize::from(watcher_dies),
            Watch::Thrower | Watch::Juggernaut | Watch::Crows => 1,
            Watch::Cannibals => usize::from(human),
            Watch::Mob | Watch::Sentry => usize::from(mine),
            Watch::Grime => usize::from(mine && dies != Dies::MyToken),
            Watch::Ghoul => usize::from(by == By::Fighting),
        };
        // Its targets, as each goes on the stack.
        let mut may = vec![Target::Player(P0), Target::Player(P1)];
        if watch == Watch::Thrower { may.push(obj(liliana)); }
        let targeted = matches!(watch, Watch::Noble | Watch::Thrower | Watch::Occultist) && times > 0;
        let target = targeted.then(|| e.one(&may));
        while let (Some(t), true) = (&target, g.state.awaiting_action.is_some()) { let t = t.clone(); g.choose(&t); }
        assert_eq!(g.triggers(), vec![(it, who); times], "{how}\n{}", g.log());
        let mut loyalty = 3;
        let mut gone = false;
        // What becomes of the watcher as its ability waits: it is what the
        // ability speaks of, or no longer, and "you" is whose it was.
        let mut fate = Nothing;
        if target == Some(obj(liliana)) && e.yes() {
            g.play_through(foe, "Lightning Bolt", &[obj(liliana)]);
            assert!(!g.there(liliana), "{}", g.log());
            gone = true;
        } else if times > 0 && is_creature && !watcher_dies {
            let mut may = vec![Nothing, Exiled];
            // The other player's Olivia may not aim at one with hexproof, and
            // a 1/1 dies of her damage.
            if watch != Watch::Lumberknot && g.pt(it).1 - i32::try_from(g.state.get_object(it).unwrap().damage_marked).unwrap() > 1 { may.push(Taken); }
            fate = e.one(&may);
            let by = if fate == Taken { foe } else { who };
            g.befalls(by, fate, it, tools.unwrap());
        } else if times > 0 && dies != Dies::MyToken && e.yes() {
            // The dead creature is a card in a graveyard, and then in a
            // library: nothing of the ability is about that.
            let journey = g.hand("Memory's Journey", owner);
            g.rich();
            g.give_priority(owner);
            g.act_on(owner, "Memory's Journey", |a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == journey && targets.first() == Some(&Target::Player(owner))));
            g.answer(ResolvedChoice::ChosenTargetSet(vec![obj(dead)]));
            g.resolve_top();
            assert_eq!(g.zone(dead), Some(Zone::Library), "{how}\n{}", g.log());
        }
        let life = g.lives();
        let library = g.zones().library.map(|l| l.len());
        let hand = BOTH.map(|p| g.zones().hand[at(p)].len());
        let watcher_gone = watcher_dies || fate == Exiled;
        let height = g.state.stack.len();
        assert_eq!(height, times, "{how}\n{}", g.log());
        while !g.state.stack.is_empty() {
            g.resolve_top();
            while g.state.awaiting_action.is_some() {
                let yes = g.answers().into_iter().find(|a| matches!(a, ResolvedChoice::YesNoDecision(true)));
                match yes { Some(a) => g.answer(a), None => g.answer_somehow() }
            }
        }
        let n = i32::try_from(times).unwrap();
        let mut now = life;
        let mut milled = [0; 2];
        let mut counters = 0;
        match (watch, &target) {
            (Watch::Noble, Some(Target::Player(p))) => { now[at(*p)] -= n; now[at(who)] += n; }
            (Watch::Thrower, Some(Target::Player(p))) => now[at(*p)] -= 2,
            (Watch::Thrower, Some(_)) => loyalty = if gone { 0 } else { 1 },
            (Watch::Occultist, Some(Target::Player(p))) => milled[at(*p)] = times,
            (Watch::Lumberknot | Watch::Cannibals | Watch::Mob, _) => counters = if watcher_gone { 0 } else { times },
            (Watch::Crows, _) => milled[at(who)] = 1, // drawn, and a card discarded
            (Watch::Ghoul, _) => now[at(who)] += n * toughness,
            _ => {}
        }
        assert_eq!(g.lives(), now, "{how}, {target:?}\n{}", g.log());
        assert_eq!(g.zones().library.map(|l| l.len()), [library[0] - milled[0], library[1] - milled[1]], "{how}, {target:?}\n{}", g.log());
        assert_eq!(BOTH.map(|p| g.zones().hand[at(p)].len()), hand, "{how}\n{}", g.log());
        if loyalty == 0 { assert_eq!(g.zone(liliana), Some(Zone::Graveyard)); } else { assert_eq!(g.counters(liliana, CounterType::Loyalty), loyalty, "{how}, {target:?}\n{}", g.log()); }
        if !watcher_gone {
            assert_eq!(g.counters(it, CounterType::PlusOnePlusOne) as usize, counters, "{how}\n{}", g.log());
            let o = g.state.get_object(it).unwrap();
            if watch == Watch::Juggernaut { assert!(!o.tapped, "{how}"); }
            if watch == Watch::Sentry { assert_eq!(o.is_transformed, times == 1, "{how}\n{}", g.log()); }
            if watch == Watch::Grime {
                assert_eq!(g.counters(it, CounterType::Slime) as usize, times, "{how}");
                let oozes: Vec<(i32, i32)> = g.tokens().into_iter().map(|t| g.pt(t)).collect();
                assert_eq!(oozes, vec![(1, 1); times], "{how}\n{}", g.log());
            }
        }
    });
}
