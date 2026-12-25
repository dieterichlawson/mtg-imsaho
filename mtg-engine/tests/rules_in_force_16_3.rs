//! Ranges of the rules of what triggers, lasts and resolves (500.5b, 603.3,
//! 603.6c, 603.8, 603.10, 608.2, 608.2b and 614.12a of the Comprehensive
//! Rules in force, effective November 6, 2026), as `rules_in_force_16.rs` has
//! those of combat and `rules_in_force_16_2.rs` those of the stack.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice, SetPromptKind, Target};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind};
use mtg_engine::types::*;
use mtg_engine::view::GameView;
use std::collections::BTreeMap;
use table::*;

// ---------------------------------------------------------------------------
// What lasts until end of turn: 500.5b
// ---------------------------------------------------------------------------

/// What brings an effect of a turn about.
#[derive(Clone, Copy, PartialEq, Debug)]
enum By { Cast, Activate, Enters, Attacks, AttacksWearingIt, CastsAnother }

/// Every face of the pool with an effect that lasts until end of turn, or
/// "this turn", and how that is had.
const FOR_A_TURN: &[(&str, bool, By)] = &[
    ("Charmbreaker Devils", false, By::CastsAnother),
    ("Crossway Vampire", false, By::Enters),
    ("Darkthicket Wolf", false, By::Activate),
    ("Elder of Laurels", false, By::Activate),
    ("Feral Ridgewolf", false, By::Activate),
    ("Garruk Relentless", true, By::Activate),
    ("Giant Growth", false, By::Cast),
    ("Hamlet Captain", false, By::Attacks),
    ("Hysterical Blindness", false, By::Cast),
    ("Kessig Wolf", false, By::Activate),
    ("Kessig Wolf Run", false, By::Activate),
    ("Manor Gargoyle", false, By::Activate),
    ("Mindshrieker", false, By::Activate),
    ("Moment of Heroism", false, By::Cast),
    ("Moonmist", false, By::Cast),
    ("Morkrut Banshee", false, By::Enters),
    ("Nightbird's Clutches", false, By::Cast),
    ("Past in Flames", false, By::Cast),
    ("Rally the Peasants", false, By::Cast),
    ("Ranger's Guile", false, By::Cast),
    ("Selfless Cathar", false, By::Activate),
    ("Snapcaster Mage", false, By::Enters),
    ("Spare from Evil", false, By::Cast),
    ("Spidery Grasp", false, By::Cast),
    ("Traitorous Blood", false, By::Cast),
    ("Trepanation Blade", false, By::AttacksWearingIt),
    ("Vampiric Fury", false, By::Cast),
];

fn lasts_a_turn(line: &str) -> bool {
    line.to_lowercase().contains("until end of turn") || line.contains("can't block this turn") || line.contains("would be dealt this turn")
}

/// What an effect of a turn changes, of these permanents and of the cards in
/// the graveyards, as the players are shown it: who controls it, its size,
/// its abilities and what it cannot do; the flashback a card has; and what
/// is so of all of them.
fn as_shown(t: &Table, of: &[ObjectId]) -> BTreeMap<ObjectId, String> {
    let view = GameView::for_player(&t.state, P0, reg());
    let mut out: BTreeMap<ObjectId, String> = view.battlefield.iter().filter(|p| of.contains(&p.object_id)).map(|p| (p.object_id,
        format!("{} of p{}: {:?}/{:?} {:?} {:?} {:?} {:?}", p.name, p.controller.0, p.effective_power, p.effective_toughness, p.keywords, p.protections, p.restrictions, p.granted_abilities))).collect();
    out.extend(view.graveyards.iter().flat_map(|(_, cards)| cards).filter(|c| of.contains(&c.object_id)).map(|c| (c.object_id, format!("{} {:?}", c.name, c.flashback_costs))));
    out.insert(ObjectId(0), format!("{:?}", view.turn_effects));
    out
}

/// CR 500.5b: "Effects that last 'until end of turn' are subject to special
/// rules; see rule 514.2." They are over neither as the end step ends nor
/// with the discard of the cleanup step: 514.1 "First, if the active player's
/// hand contains more cards than their maximum hand size [...] they discard
/// enough cards to reduce their hand size to that number." 514.2 "Second, the
/// following actions happen simultaneously: all damage marked on permanents
/// (including phased-out permanents) is removed and all 'until end of turn'
/// and 'this turn' effects end."
#[test]
fn every_effect_of_a_turn_lasts_through_the_discard_of_its_cleanup_step_and_no_longer() {
    let mut found: Vec<(String, bool)> = printed().into_iter().map(|c| (c.name.clone(), false, c))
        .chain(printed_backs().into_iter().map(|(front, b)| (front, true, b)))
        .filter(|(_, _, c)| c.lines.iter().any(|l| lasts_a_turn(l))).map(|(name, back, _)| (name, back)).collect();
    found.sort();
    assert_eq!(found, FOR_A_TURN.iter().map(|&(name, back, _)| (name.to_string(), back)).collect::<Vec<_>>(), "every such effect");
    let cards = printed();

    every("each effect of the pool that lasts until end of turn or this turn, of a spell, an ability or a trigger, by either player's card, \
           in either player's turn if that can be, begun in the main phase, or in the end step if that can be, on a creature of either \
           player's if it is on one the text lets be either's: what every permanent and every card in a graveyard is, at every time \
           somebody has priority, as the active player is to discard to hand size, and after that", |e| {
        let (name, back, by) = e.one(FOR_A_TURN);
        let who = e.one(&[P0, P1]);
        let card = cards.iter().find(|c| c.name == name).unwrap();
        let line = |words: &str| card.lines.iter().any(|l| l.contains(words));
        let quick = by == By::Cast && card.at_instant_speed() || by == By::Activate && !back;
        let active = if quick { e.one(&[who, other(who)]) } else { who };
        let late = quick && e.yes();
        let whose = if !line("target creature") && !line("target creatures") || line("target creature you control") { who } else { e.one(&[who, other(who)]) };
        let mut t = board_for_any_card(Step::PrecombatMain, active);
        for _ in 0..8 { t.hand("Forest", active); }
        let on = |t: &Table, name: &str, p: PlayerId, zone: Zone| t.state.objects_in_id_order().iter()
            .find(|o| o.name == name && o.zone == zone && o.controller == p).unwrap().id;
        let (it, cast) = match by {
            By::Cast | By::Enters => (None, Some(t.hand(name, who))),
            By::Activate | By::Attacks | By::CastsAnother => (Some(t.put(name, who)), None),
            By::AttacksWearingIt => { let bears = on(&t, "Grizzly Bears", who, Zone::Battlefield); t.put_on(name, who, bears); (Some(bears), None) }
        };
        if back { mtg_engine::cards::helpers::apply_transform(&mut t.state, it.unwrap(), reg()); set_loyalty(&mut t.state, it.unwrap(), 9); }
        t.start();
        t.state.creature_died_this_turn = true; // Morkrut Banshee's morbid
        // A 6/6 is there after whatever befalls it.
        let target = obj(on(&t, "Kindercatch", whose, Zone::Battlefield));
        let buried = obj(on(&t, "Divination", who, Zone::Graveyard));
        if late { t.reach(Step::EndStep, &[], &[]); }
        let of: Vec<ObjectId> = t.state.objects_in_id_order().iter().filter(|o| matches!(o.zone, Zone::Battlefield | Zone::Graveyard) && (o.id != it.unwrap_or(ObjectId(0)) || name != "Selfless Cathar"))
            .map(|o| o.id).collect();
        let before = as_shown(&t, &of);

        let at_it = |targets: &[Target]| targets.iter().all(|a| *a == target || matches!(a, Target::Player(_)));
        let last = |t: &Table| t.state.objects_in_id_order().iter().find(|o| o.zone == Zone::Battlefield && Some(o.id) == it).map(|o| o.id);
        t.rich();
        match by {
            By::Cast | By::Enters => { t.give_priority(who); t.act_on(who, name, |a| matches!(a, Action::CastSpell { object_id, targets, .. } if Some(*object_id) == cast && at_it(targets))); }
            By::Activate => {
                let source = last(&t).unwrap();
                t.give_priority(who);
                t.act_on(who, name, |a| match a {
                    Action::ActivateAbility { object_id, targets, .. } => *object_id == source && at_it(targets),
                    // The Veil-Cursed's third.
                    Action::ActivateLoyaltyAbility { object_id, ability_index, .. } => *object_id == source && *ability_index == 12,
                    _ => false,
                });
            }
            By::Attacks | By::AttacksWearingIt => t.reach(Step::DeclareAttackers, &[it.unwrap()], &[]),
            By::CastsAnother => { t.play(who, "Think Twice", &[]); }
        }
        loop {
            match &t.state.awaiting_action {
                Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseTarget { options, .. } | ResolutionChoiceKind::ChooseTargetSet { options, .. }, .. }) => {
                    let at = [&target, &buried].into_iter().find(|a| options.contains(a)).unwrap_or(&options[0]).clone();
                    t.choose(&at);
                }
                Some(_) => t.answer_somehow(),
                None if !t.stack().is_empty() => t.resolve_top(),
                None => break,
            }
        }
        // What came to the graveyard by it is not of what there was.
        let during = as_shown(&t, &of);
        assert_ne!(during, before, "{name} does something\n{}", t.log());

        while !t.legal().set_prompt.is_some_and(|p| p.kind == SetPromptKind::DiscardToHandSize) {
            assert_eq!(as_shown(&t, &of), during, "{name}, in {:?}\n{}", t.state.step, t.log());
            assert_eq!(t.state.active_player, active);
            t.onward(&[], &[]);
        }
        assert_eq!((t.state.step, t.state.active_player), (Step::Cleanup, active));
        assert_eq!(as_shown(&t, &of), during, "{name}, before the discard\n{}", t.log());
        t.answer_somehow();
        assert_eq!((t.state.step, t.state.active_player), (Step::Upkeep, other(active)), "{}", t.log());
        assert_eq!(as_shown(&t, &of), before, "{name}, over\n{}", t.log());
    });
}

// ---------------------------------------------------------------------------
// What triggers as something leaves the battlefield: 603.6c, 603.3, 405.4
// ---------------------------------------------------------------------------

/// A way for a card to go from one zone to another.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Goes {
    /// Of thirteen damage, Blasphemous Act's; to pay for Altar's Reap.
    Dies, IsSacrificed,
    /// By Swords to Plowshares, Silent Departure and Grasp of Phantoms.
    ToExile, ToHand, OntoLibrary,
    /// For Grimoire of the Dead's cost; by Ghoulcaller's Bell.
    IsDiscarded, IsMilled,
}

impl Goes {
    fn whither(self) -> Zone {
        match self {
            Goes::Dies | Goes::IsSacrificed | Goes::IsDiscarded | Goes::IsMilled => Zone::Graveyard,
            Goes::ToExile => Zone::Exile,
            Goes::ToHand => Zone::Hand,
            Goes::OntoLibrary => Zone::Library,
        }
    }
}

/// What the permanent that leaves is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Form { Card, Token, Twin }

impl Table {
    /// `it`, `owner`'s and under `who`, goes this way, by the active player
    /// where any may see to it, and what is on the stack then that did it: a
    /// Grimoire of the Dead and a Ghoulcaller's Bell of `owner`'s are there.
    fn moves(&mut self, it: ObjectId, goes: Goes, owner: PlayerId, who: PlayerId, book: ObjectId, bell: ObjectId) -> Vec<On> {
        let active = self.state.active_player;
        match goes {
            Goes::Dies => { self.play_through(active, "Blasphemous Act", &[]); }
            Goes::IsSacrificed => {
                let reap = self.hand("Altar's Reap", who);
                self.rich();
                self.give_priority(who);
                self.act_on(who, "Altar's Reap", |a| matches!(a, Action::CastSpell { object_id, sacrifice: Some(s), .. } if *object_id == reap && *s == it));
                return vec![On::Spell(reap)];
            }
            Goes::ToExile => { self.play_through(active, "Swords to Plowshares", &[obj(it)]); }
            Goes::ToHand => { self.play_through(active, "Silent Departure", &[obj(it)]); }
            Goes::OntoLibrary => { self.play_through(active, "Grasp of Phantoms", &[obj(it)]); }
            Goes::IsDiscarded => {
                self.rich();
                // The one card in hand, so that nothing is asked.
                self.activate(owner, book, 0, &[]);
                return vec![On::Ability(book)];
            }
            Goes::IsMilled => { self.activate(owner, bell, 0, &[]); self.resolve_top(); }
        }
        vec![]
    }
}

/// CR 603.6c: "Leaves-the-battlefield abilities trigger when a permanent moves
/// from the battlefield to another zone [...] An ability that attempts to do
/// something to the card that left the battlefield checks for it only in the
/// first zone that it went to." 603.3: "Once an ability has triggered, its
/// controller puts it on the stack as an object that's not a card the next
/// time a player would receive priority. [...] It has the text of the ability
/// that created it, and no other characteristics. It remains on the stack
/// until it's countered, it resolves" and so on.
#[test]
fn every_ability_of_leaving_the_battlefield_triggers_on_the_moves_it_names_alone() {
    let cards = printed();
    let names: Vec<&str> = cards.iter().filter(|c| c.lines.iter().any(|l| ["When this creature dies", "Whenever this creature or another creature dies",
        "When this creature leaves the battlefield"].iter().any(|w| l.starts_with(w)))).map(|c| &c.name[..]).collect();
    assert_eq!(names, ["Bitterheart Witch", "Doomed Traveler", "Elder Cathar", "Falkenrath Noble", "Fiend Hunter", "Mausoleum Guard", "Moldgraf Monstrosity",
        "Pitchburn Devils", "Selhoff Occultist"], "each creature of the pool with an ability of its own leaving");
    every("each creature of the pool with an ability that triggers as it dies or leaves the battlefield, the card, a token copy of it or an \
           Evil Twin that is one, under either player, its owner or one who took it with Traitorous Blood, in either player's turn if it was \
           not taken: destroyed by damage, sacrificed for a cost, exiled, returned to its owner's hand or put on top of a library, or its card discarded or milled; \
           and where it died, the card shuffled into its owner's library before the ability resolves or not", |e| {
        let name = e.one(&names);
        let owner = e.one(&[P0, P1]);
        let goes = e.one(&[Goes::Dies, Goes::IsSacrificed, Goes::ToExile, Goes::ToHand, Goes::OntoLibrary, Goes::IsDiscarded, Goes::IsMilled]);
        let there = !matches!(goes, Goes::IsDiscarded | Goes::IsMilled);
        let (form, taken) = if there { (e.one(&[Form::Card, Form::Token, Form::Twin]), e.yes()) } else { (Form::Card, false) };
        let token = form == Form::Token;
        let who = if taken { other(owner) } else { owner };
        let active = if taken || !there { who } else { e.one(&[P0, P1]) };
        let dies = matches!(goes, Goes::Dies | Goes::IsSacrificed);
        let journey = dies && !token && e.yes();

        // An Evil Twin is cast in its owner's turn.
        let mut t = Table::new(Step::PrecombatMain, if form == Form::Twin { owner } else { active });
        for p in [P0, P1] {
            t.library("Forest", p, 5);
            t.put("Manor Gargoyle", p); // indestructible, and something to target
        }
        let (book, bell) = (t.put("Grimoire of the Dead", owner), t.put("Ghoulcaller's Bell", owner));
        let mut it = match goes {
            Goes::IsDiscarded => t.hand(name, owner),
            Goes::IsMilled => { t.state.get_player_mut(owner).library_order.clear(); t.library(name, owner, 1)[0] }
            _ => t.put(name, owner),
        };
        // A copy of the Fiend Hunter exiles it as he enters.
        let exiled = (form != Form::Card && name == "Fiend Hunter").then(|| t.put("Grizzly Bears", other(owner)));
        t.start();
        if form != Form::Card {
            let copy = if token {
                t.play_through(owner, "Cackling Counterpart", &[obj(it)]);
                *t.tokens().last().unwrap()
            } else {
                let twin = t.play_through(owner, "Evil Twin", &[]);
                t.choose(&obj(it));
                twin
            };
            if let Some(bears) = exiled {
                t.choose(&obj(bears));
                t.resolve_top();
                t.answer_all();
                assert_eq!(t.zone(bears), Some(Zone::Exile), "{}", t.log());
            }
            // The board is with the copy and without the card.
            t.state.move_object(it, Zone::Exile, reg());
            it = copy;
            t.start();
            assert_eq!(t.name(it), name, "{}", t.log());
            if t.state.active_player != active { for step in [Step::Upkeep, Step::PrecombatMain] { t.reach(step, &[], &[]); } }
        }
        if taken { t.play_through(who, "Traitorous Blood", &[obj(it)]); }
        assert!(t.stack().is_empty() && t.state.awaiting_action.is_none(), "{}", t.log());

        let under = t.moves(it, goes, owner, who, book, bell);
        // Where the card is now; a token is nowhere but on the battlefield
        // for long (704.5d).
        let mut now = goes.whither();
        let is_there = |t: &Table, now: Zone| assert_eq!(t.zone(it).filter(|_| !token || t.there(it)), (!token).then_some(now), "{name} {goes:?}\n{}", t.log());
        // The targets of the ability, as it is put on the stack.
        while t.state.awaiting_action.is_some() { t.answer_somehow(); }
        is_there(&t, now);
        let triggers = if name == "Fiend Hunter" { there } else { dies };
        if !triggers {
            assert_eq!(t.stack(), under, "{name} {goes:?} triggers nothing\n{}", t.log());
            return;
        }
        let stack = [&under[..], &[On::Trigger(it)]].concat();
        let waits = |t: &Table| {
            assert_eq!(t.stack(), stack, "{name} {goes:?}\n{}", t.log());
            let row = t.rows().remove(0);
            assert_eq!((row.source_id, row.controller, row.resolving), (Some(it), who, false), "{name} {goes:?}");
            let line = cards.iter().find(|c| c.name == name).unwrap().lines.iter().find(|l| l.contains(if triggers && name == "Fiend Hunter" { "leaves" } else { "dies" })).unwrap();
            assert!(lines_of(&row.oracle_text).contains(line), "{}", row.oracle_text);
            assert!(row.cost.is_none() && row.supertypes.is_empty() && row.card_types.is_empty() && row.power.is_none() && row.toughness.is_none(), "{row:?}");
            assert_eq!(t.counterable(other(who)), spells(&under), "no spell to counter");
        };
        waits(&t);
        t.respond(other(who));
        waits(&t);
        // Who draws in response is its owner, if it was taken.
        if goes == Goes::OntoLibrary && taken && !token { now = Zone::Hand; }
        if journey {
            let card = t.hand("Memory's Journey", other(who));
            t.rich();
            t.cast(other(who), card, &[Target::Player(owner)]);
            t.answer(ResolvedChoice::ChosenTargetSet(vec![obj(it)]));
            t.resolve_top();
            now = Zone::Library;
            waits(&t);
        }
        is_there(&t, now);
        t.resolve_top();
        t.answer_all();
        assert_eq!(t.stack(), under, "{name} {goes:?}: it is over\n{}", t.log());
        // "When this creature dies, exile it": out of the graveyard alone.
        if name == "Moldgraf Monstrosity" && now == Zone::Graveyard { now = Zone::Exile; }
        is_there(&t, now);
        if let Some(bears) = exiled { assert_eq!(t.zone(bears), Some(Zone::Battlefield), "returned\n{}", t.log()); }
    });
}

/// What has an ability of others dying, and of which: whether of its own
/// controller's alone (`Some(true)`), of Humans alone, of no tokens, and of
/// those it has dealt damage alone.
struct Watcher { name: &'static str, mine: bool, humans: bool, cards: bool, damaged: bool }

const WATCHERS: [Watcher; 11] = {
    const fn any(name: &'static str) -> Watcher { Watcher { name, mine: false, humans: false, cards: false, damaged: false } }
    [
        Watcher { damaged: true, ..any("Abattoir Ghoul") },
        any("Falkenrath Noble"), any("Galvanic Juggernaut"),
        Watcher { mine: true, cards: true, ..any("Gutter Grime") },
        any("Lumberknot"), any("Murder of Crows"), any("Rage Thrower"), any("Selhoff Occultist"),
        Watcher { mine: true, ..any("Thraben Sentry") },
        Watcher { mine: true, ..any("Unruly Mob") },
        Watcher { humans: true, ..any("Village Cannibals") },
    ]
};

/// CR 603.6c of the abilities that watch others: "Whenever [something] is put
/// into a graveyard from the battlefield", which is what "dies" means (700.4),
/// triggers as a permanent moves from the battlefield to a graveyard, not as
/// it goes from there to another zone, nor as a card comes to the graveyard
/// from a hand or a library. Undead Alchemist's, "Whenever a creature card is
/// put into an opponent's graveyard from their library", is of that last move
/// and no other.
#[test]
fn every_ability_of_others_dying_triggers_on_a_death_and_on_no_other_move() {
    let cards = printed();
    let found: Vec<&str> = cards.iter().filter(|c| c.lines.iter().any(|l| l.starts_with("Whenever") && l.contains(" dies, "))).map(|c| &c.name[..]).collect();
    assert_eq!(found, WATCHERS.map(|w| w.name), "each card of the pool with such an ability");
    every("each card of the pool with an ability of other creatures dying, and Undead Alchemist, of either player's, in either player's turn if \
           what is done can be then; and a Selfless Cathar, a Human, or a Grizzly Bears of either player's, the card or a token copy of it, dealt damage \
           this turn by the Abattoir Ghoul or not: destroyed, sacrificed for a cost, exiled, returned to its owner's hand \
           or put on top of a library, or its card discarded or milled", |e| {
        let n = e.of(WATCHERS.len() + 1);
        let watcher = WATCHERS.get(n);
        let (who, owner) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let goes = e.one(&[Goes::Dies, Goes::IsSacrificed, Goes::ToExile, Goes::ToHand, Goes::OntoLibrary, Goes::IsDiscarded, Goes::IsMilled]);
        let there = !matches!(goes, Goes::IsDiscarded | Goes::IsMilled);
        let human = e.yes();
        let name = if human { "Selfless Cathar" } else { "Grizzly Bears" };
        let token = there && e.yes();
        let active = if there { e.one(&[P0, P1]) } else { owner };
        // It fights the Ghoul, whose controller casts that in their turn.
        let fought = watcher.is_some_and(|w| w.damaged) && there && owner != who && active == who && e.yes();

        let mut t = Table::new(Step::PrecombatMain, active);
        for p in [P0, P1] {
            t.library("Forest", p, 5);
            t.put("Manor Gargoyle", p); // indestructible, and something to target
        }
        let on = t.put(watcher.map_or("Undead Alchemist", |w| w.name), who);
        let (book, bell) = (t.put("Grimoire of the Dead", owner), t.put("Ghoulcaller's Bell", owner));
        let mut it = match goes {
            Goes::IsDiscarded => t.hand(name, owner),
            Goes::IsMilled => { t.state.get_player_mut(owner).library_order.clear(); t.library(name, owner, 1)[0] }
            _ => t.put(name, owner),
        };
        t.start();
        if token {
            t.play_through(owner, "Cackling Counterpart", &[obj(it)]);
            let copy = *t.tokens().last().unwrap();
            // The board is with the token and without the card.
            t.state.move_object(it, Zone::Exile, reg());
            it = copy;
            t.start();
        }
        if fought {
            // The Ghoul a 6/5 of two power then, and neither dies of it.
            t.state.add_counters(on, CounterType::PlusOnePlusOne, 3);
            t.state.add_counters(it, CounterType::PlusOnePlusOne, 2);
            t.play_through(owner, "Hysterical Blindness", &[]);
            t.play(who, "Prey Upon", &[]);
            for one in [on, it] { t.answer(ResolvedChoice::ChosenTargetSet(vec![obj(one)])); }
            t.resolve_top();
            assert!(t.there(on) && t.there(it) && t.state.get_object(it).unwrap().damage_marked > 0, "{}", t.log());
        }
        assert!(t.stack().is_empty() && t.state.awaiting_action.is_none(), "{}", t.log());
        let under = if goes == Goes::Dies { t.play_through(active, "Doom Blade", &[obj(it)]); vec![] } else { t.moves(it, goes, owner, owner, book, bell) };
        while t.state.awaiting_action.is_some() { t.answer_somehow(); }
        let ought = match watcher {
            Some(w) => matches!(goes, Goes::Dies | Goes::IsSacrificed) && (!w.mine || owner == who) && (!w.humans || human) && (!w.cards || !token) && (!w.damaged || fought),
            None => goes == Goes::IsMilled && owner != who,
        };
        assert!(!t.there(it) && t.there(on), "{}", t.log());
        assert_eq!(t.stack(), [&under[..], &[On::Trigger(on)][..usize::from(ought)]].concat(), "{goes:?} of {name}, {token}\n{}", t.log());
        if ought { assert_eq!(t.triggers(), [(on, who)]); }
    });
}

// ---------------------------------------------------------------------------
// What triggers on a state, and what the board is as something triggers:
// 603.8, 603.10
// ---------------------------------------------------------------------------

/// CR 603.8: "These abilities trigger as soon as the game state matches the
/// condition. They'll go onto the stack at the next available opportunity.
/// [...] A state-triggered ability doesn't trigger again until the ability has
/// resolved, has been countered, or has otherwise left the stack. Then, if the
/// object with the ability is still in the same zone and the game state still
/// matches its trigger condition, the ability will trigger again."
///
/// "When Garruk has two or fewer loyalty counters on him, transform him": he
/// has none too, as the last of them is removed and before he is put into his
/// owner's graveyard for that (704.5i), so it triggers then as well and finds
/// him gone. Transformed, he has no such ability.
#[test]
fn garruks_state_trigger_is_put_on_the_stack_once_for_as_long_as_it_waits() {
    every("a Garruk Relentless of either player's in either player's turn with one to six loyalty counters, and four times over, one of: a \
           Geistflame deals him one damage, a Lightning Bolt three, a Grizzly Bears two as his own first ability has it, if he may use that, or \
           what is on top of the stack resolves", |e| {
        let (who, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let mut loyalty = e.number(1..=6);
        let mut t = Table::new(Step::PrecombatMain, active);
        for p in [P0, P1] { t.library("Forest", p, 5); }
        let garruk = t.put("Garruk Relentless", who);
        set_loyalty(&mut t.state, garruk, u32::try_from(loyalty).unwrap());
        let bears: Vec<ObjectId> = (0..2).map(|_| t.put("Grizzly Bears", other(who))).collect();
        t.start();
        let (mut waits, mut turned, mut there, mut used) = (loyalty <= 2, false, true, false);
        let check = |t: &Table, waits: bool, turned: bool, there: bool, loyalty: i32| {
            assert_eq!(t.stack(), vec![On::Trigger(garruk); usize::from(waits)], "{}", t.log());
            assert_eq!(t.zone(garruk), Some(if there { Zone::Battlefield } else { Zone::Graveyard }), "{}", t.log());
            if there {
                assert_eq!((t.counters(garruk, CounterType::Loyalty), t.state.get_object(garruk).unwrap().is_transformed), (u32::try_from(loyalty).unwrap(), turned), "{}", t.log());
            }
        };
        check(&t, waits, turned, there, loyalty);
        for _ in 0..4 {
            let may_fight = who == active && !waits && !turned && there && !used;
            let mut may = vec![];
            if there { may.extend(["Geistflame", "Lightning Bolt"]); }
            if may_fight { may.push("he fights"); }
            if waits { may.push("resolve"); }
            if may.is_empty() { break; }
            let dealt = match e.one(&may) {
                "resolve" => {
                    t.resolve_top();
                    waits = false;
                    turned |= there;
                    0
                }
                "he fights" => {
                    t.activate(who, garruk, 0, &[obj(bears[0])]);
                    t.resolve_top();
                    used = true;
                    2
                }
                spell => {
                    t.play_through(active, spell, &[obj(garruk)]);
                    if spell == "Geistflame" { 1 } else { 3 }
                }
            };
            loyalty -= dealt;
            // As soon as there are two or fewer, and there is the ability.
            waits |= there && !turned && loyalty <= 2;
            there &= loyalty > 0;
            check(&t, waits, turned, there, loyalty);
        }
    });
}

/// CR 603.10: "Normally, objects that exist immediately after an event are
/// checked to see if the event matched any trigger conditions, and continuous
/// effects that exist at that time are used to determine what the trigger
/// conditions are and what the objects involved in the event look like."
///
/// Champion of the Parish: "Whenever another Human you control enters";
/// Mentor of the Meek: "Whenever another creature you control with power 2 or
/// less enters". Grimoire of the Dead puts "all creature cards from all
/// graveyards onto the battlefield under your control" in one event: one that
/// enters by it sees the others enter, and each is as large as it is once all
/// are there. What has no toughness then has seen it too, and dies only after.
#[test]
fn every_creature_there_as_others_enter_sees_them_as_they_are_then_and_no_other_does() {
    // Each with its printed power and whether it is a Human.
    const ENTER: [(&str, i32, bool); 5] = [("Champion of the Parish", 1, true), ("Mentor of the Meek", 2, true), ("Mayor of Avabruck", 1, true),
        ("Grizzly Bears", 2, false), ("Kalonian Tusker", 3, false)];
    every("Champion of the Parish and Mentor of the Meek, each on the battlefield or not, under either player, with a Glorious Anthem of \
           that player's, a Heartless Summoning or neither, and all of any of these cards that are in a graveyard, that player's or the \
           other's, put onto the battlefield at once by Grimoire of the Dead, or a card of one of them cast while the others are in the \
           graveyard: Champion of the Parish, Mentor of the Meek, Mayor of Avabruck, Grizzly Bears, Kalonian Tusker", |e| {
        let who = e.one(&[P0, P1]);
        let there = [e.yes(), e.yes()];
        let effect = e.one(&[None, Some("Glorious Anthem"), Some("Heartless Summoning")]);
        let cast = e.yes();
        let owner = if cast { who } else { e.one(&[who, other(who)]) };
        let cards: Vec<(&str, i32, bool)> = if cast { vec![e.one(&ENTER)] } else { e.some(&ENTER) };
        let mut t = Table::new(Step::PrecombatMain, who);
        let mut on: Vec<(ObjectId, &str, i32, bool)> = Vec::new();
        for (i, &is) in there.iter().enumerate() {
            let (name, power, human) = ENTER[i];
            // Two counters, so that a Heartless Summoning leaves it there.
            if is { let id = t.put(name, who); t.state.add_counters(id, CounterType::PlusOnePlusOne, 2); on.push((id, name, power, human)); }
        }
        if let Some(name) = effect { t.put(name, who); }
        let mut entering = Vec::new();
        for &(name, power, human) in &cards {
            let id = if cast { t.hand(name, who) } else { t.graveyard(name, owner) };
            entering.push((id, name, power, human));
        }
        if cast { for (name, ..) in ENTER { t.graveyard(name, who); } }
        let book = t.put("Grimoire of the Dead", who);
        t.state.add_counters(book, CounterType::Study, 3);
        t.start();
        t.rich();
        if cast { t.cast(who, entering[0].0, &[]); } else { t.activate(who, book, 1, &[]); }
        t.resolve_top();
        t.answer_all();

        on.extend(entering.iter().copied());
        let mayors = |but: ObjectId| i32::try_from(on.iter().filter(|c| c.1 == "Mayor of Avabruck" && c.0 != but).count()).unwrap();
        let mut ought: Vec<(ObjectId, PlayerId)> = Vec::new();
        for &(id, _, power, human) in &entering {
            let power = power + match effect { Some("Glorious Anthem") => 1, Some(_) => -1, None => 0 } + if human { mayors(id) } else { 0 };
            for &(watcher, name, ..) in on.iter().filter(|w| w.0 != id) {
                if name == "Champion of the Parish" && human || name == "Mentor of the Meek" && power <= 2 { ought.push((watcher, who)); }
            }
        }
        let mut triggered = t.triggers();
        triggered.sort();
        ought.sort();
        assert_eq!(triggered, ought, "{on:?}\n{}", t.log());
        assert_eq!(t.stack().len(), ought.len(), "{}", t.log());
    });
}

// ---------------------------------------------------------------------------
// What is no longer a legal target: 608.2, 608.2b
// ---------------------------------------------------------------------------

/// What becomes of a target between the time it was chosen and the time the
/// spell or ability at it resolves.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Befalls {
    Nothing,
    /// Swords to Plowshares exiles it.
    Leaves,
    /// Its controller's Ranger's Guile gives it hexproof, their Spare from
    /// Evil protection from creatures that are no Humans.
    Hexproof, Protection,
    /// The other player's Olivia Voldaren makes it a Vampire, and then takes
    /// it too.
    MadeAVampire, Taken,
    /// The other player's Hysterical Blindness has its power four less.
    Shrunk,
}

/// What of the game the resolution of something may change, but the stack:
/// where every card is, the life totals, every permanent and what lasts for
/// the turn.
fn all_but_the_stack(t: &Table) -> (Zones, [i32; 2], String) {
    let view = GameView::for_player(&t.state, P0, reg());
    let mut zones = t.zones();
    zones.stack.clear();
    (zones, t.lives(), format!("{}{:?}", serde_json::to_value(&view.battlefield).unwrap(), view.turn_effects))
}

/// CR 608.2b: "A target that's no longer in the zone it was in when it was
/// targeted is illegal. Other changes to the game state may cause a target to
/// no longer be legal; for example, its characteristics may have changed [...]
/// If all its targets, for every instance of the word 'target,' are now
/// illegal, the spell or ability doesn't resolve. It's removed from the stack
/// and, if it's a spell, put into its owner's graveyard. Otherwise, the spell
/// or ability will resolve normally." 608.2: this is seen to before anything
/// it says is done, so nothing of it is.
#[test]
fn every_spell_and_ability_whose_one_target_is_illegal_as_it_resolves_does_nothing() {
    let cards = printed();
    let kindercatch = cards.iter().find(|c| c.name == "Kindercatch").unwrap();
    // A 6/6 green Spirit is what each of these may be cast at, or used.
    let spells: Vec<(&Printed, &Aim)> = cards.iter().filter(|c| c.is("Instant") || c.is("Sorcery"))
        .filter_map(|c| Some((c, aim_of(c)?))).filter(|(_, aim)| (aim.1)(kindercatch)).collect();
    // The ability's place among its source's, or `None` for the one that
    // triggers as it enters.
    let abilities = [("Skirsdag Cultist", false, Some(0)), ("Avacynian Priest", false, Some(0)), ("Olivia Voldaren", false, Some(0)), ("Daybreak Ranger", true, Some(1)),
        ("Elder of Laurels", false, Some(0)), ("Kessig Wolf Run", false, Some(1)), ("Garruk Relentless", false, Some(0)),
        ("Crossway Vampire", false, None), ("Morkrut Banshee", false, None), ("Fiend Hunter", false, None)];
    every(&format!("each of the {} instants and sorceries of the pool with one target that a Kindercatch may be, cast by either player from the \
           hand and for its flashback cost if it prints one, and the abilities of Skirsdag Cultist, Avacynian Priest, Olivia Voldaren, \
           Nightfall Predator, Elder of Laurels, Kessig Wolf Run, Garruk Relentless, Crossway Vampire, Morkrut Banshee and Fiend Hunter; at \
           a Kindercatch of either player's, or their own if it must be; and in answer nothing, or the target is exiled, given hexproof or \
           protection from non-Human creatures by its controller, made a Vampire or taken by an Olivia Voldaren, or has four less power",
           spells.len()), |e| {
        let who = e.one(&[P0, P1]);
        let n = e.of(spells.len() + abilities.len());
        let (card, aim) = spells.get(n).map_or_else(|| (cards.iter().find(|c| c.name == abilities[n - spells.len()].0).unwrap(), None), |&(c, a)| (c, Some(a)));
        let ability = aim.is_none().then(|| abilities[n - spells.len()]);
        let back = card.flashback().is_some() && e.yes();
        let holder = if aim.is_some_and(|a| a.2 == Some(true)) { who } else { e.one(&[who, other(who)]) };
        let befalls = e.one(&[Befalls::Nothing, Befalls::Leaves, Befalls::Hexproof, Befalls::Protection, Befalls::MadeAVampire, Befalls::Taken, Befalls::Shrunk]);

        let mut t = Table::new(Step::PrecombatMain, who);
        for p in [P0, P1] {
            t.library("Forest", p, 5);
            t.put("Grizzly Bears", p);
            for name in ["Grizzly Bears", "Walking Corpse", "Chapel Geist"] { t.graveyard(name, p); }
        }
        let olivia = [P0, P1].map(|p| t.put("Olivia Voldaren", p));
        let it = t.put("Kindercatch", holder);
        let source = match ability {
            Some((name, _, None)) => t.hand(name, who),
            Some((name, turned, _)) => {
                let source = if name == "Olivia Voldaren" { olivia[at(who)] } else { t.put(name, who) };
                if turned { mtg_engine::cards::helpers::apply_transform(&mut t.state, source, reg()); }
                source
            }
            None if back => t.graveyard(&card.name, who),
            None => t.hand(&card.name, who),
        };
        t.start();
        t.state.creature_died_this_turn = ability.is_some(); // Morkrut Banshee's morbid
        t.rich();
        // Of the ways to pay for it the last: what Harvest Pyre exiles.
        let at_it = |targets: &[Target]| targets == [obj(it)];
        let offered = t.legal().actions.into_iter().rev().find(|a| match a {
            Action::CastSpell { object_id, targets, .. } => *object_id == source && (at_it(targets) || ability.is_some()),
            Action::ActivateAbility { object_id, ability_index, targets, .. } | Action::ActivateLoyaltyAbility { object_id, ability_index, targets } =>
                *object_id == source && ability.is_some_and(|a| a.2 == Some(*ability_index)) && at_it(targets),
            _ => false,
        }).unwrap_or_else(|| panic!("{} is not offered\n{}", card.name, t.log()));
        t.act(who, &offered);
        if matches!(ability, Some((_, _, None))) { t.answer_all(); t.resolve_top(); }
        while let Some(AwaitingAction::ResolutionChoice { choice, .. }) = &t.state.awaiting_action {
            match choice.clone() {
                ResolutionChoiceKind::ChooseTarget { options, .. } if options.contains(&obj(it)) => t.choose(&obj(it)),
                ResolutionChoiceKind::ChooseExileFromGraveyard { options, max, .. } => t.answer(ResolvedChoice::ChosenExileSet(options[..max.min(2)].to_vec())),
                _ => t.answer_somehow(),
            }
        }
        let on = if aim.is_some() { On::Spell(source) } else if ability.unwrap().2.is_some() { On::Ability(source) } else { On::Trigger(source) };
        assert_eq!(t.stack(), [on], "{}\n{}", card.name, t.log());

        let foe = other(holder);
        match befalls {
            Befalls::Nothing => {}
            Befalls::Leaves => { t.play_through(foe, "Swords to Plowshares", &[obj(it)]); }
            Befalls::Hexproof => { t.play_through(holder, "Ranger's Guile", &[obj(it)]); }
            Befalls::Protection => { t.play_through(holder, "Spare from Evil", &[]); }
            Befalls::MadeAVampire | Befalls::Taken => {
                t.rich();
                t.activate(foe, olivia[at(foe)], 0, &[obj(it)]);
                t.resolve_top();
                if befalls == Befalls::Taken { t.activate(foe, olivia[at(foe)], 1, &[obj(it)]); t.resolve_top(); }
            }
            Befalls::Shrunk => { t.play_through(foe, "Hysterical Blindness", &[]); }
        }
        assert_eq!(t.stack(), [on], "{}", t.log());
        let controller = if befalls == Befalls::Taken { foe } else { holder };
        let vampire = matches!(befalls, Befalls::MadeAVampire | Befalls::Taken);
        let still_named = match aim.map_or("", |a| a.0) {
            "target non-Vampire, non-Werewolf, non-Zombie creature" => !vampire,
            "target creature with power 4 or greater" => befalls != Befalls::Shrunk,
            "target creature you control" => controller == who,
            _ => true, // a creature, a nonblack one, a Spirit, one that is no Human
        };
        let from_a_creature_that_is_no_human = ability.is_some() && card.is("Creature")
            && (ability.unwrap().1 || !card.subtypes.iter().any(|s| s == "Human"));
        let legal = befalls != Befalls::Leaves && still_named
            && !(befalls == Befalls::Hexproof && controller != who)
            && !(befalls == Befalls::Protection && from_a_creature_that_is_no_human);

        let mut nothing = all_but_the_stack(&t);
        t.resolve_top();
        t.answer_all();
        if aim.is_some() {
            if back { nothing.0.exile.insert(source); } else { nothing.0.graveyard[at(who)].push(source); }
        }
        let is = all_but_the_stack(&t);
        assert!(!t.stack().contains(&on), "{}", t.log());
        if legal { assert_ne!(is, nothing, "{} does what it says, {befalls:?}\n{}", card.name, t.log()); }
        else { assert_eq!(is, nothing, "{} does nothing, {befalls:?}\n{}", card.name, t.log()); }
        if !legal { assert!(t.stack().is_empty()); }
    });
}

/// CR 608.2b, of a spell with several targets: "Illegal targets, if any, won't
/// be affected by parts of a resolving spell's effect for which they're
/// illegal. Other parts of the effect for which those targets are not illegal
/// may still affect them. [...] If part of the effect requires information
/// about an illegal target, it fails to determine any such information. Any
/// part of the effect that requires that information won't happen." A fight
/// takes two (701.14b).
#[test]
fn every_spell_with_two_targets_does_what_it_says_to_the_one_that_is_still_legal() {
    const TWO: [&str; 8] = ["Prey Upon", "Travel Preparations", "Feeling of Dread", "Nightbird's Clutches", "Into the Maw of Hell", "Lost in the Mist",
        "Memory's Journey", "Ghoulcaller's Chant"];
    every("Prey Upon, Travel Preparations, Feeling of Dread, Nightbird's Clutches, Into the Maw of Hell, Lost in the Mist, Memory's Journey and \
           Ghoulcaller's Chant, cast by either player at two targets; and in answer each of the two is left as it is, or gone from where it \
           was, or, a creature of the other player's, given hexproof", |e| {
        let name = e.one(&TWO);
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let mut t = Table::new(Step::PrecombatMain, who);
        for p in [P0, P1] { t.library("Forest", p, 5); }
        let creature = |t: &mut Table, p| t.put("Kindercatch", p);
        // The two, and whether each is a creature that hexproof keeps off.
        let (one, two) = match name {
            "Prey Upon" => (creature(&mut t, who), t.put("Kalonian Tusker", foe)),
            "Into the Maw of Hell" => (t.put("Swamp", foe), creature(&mut t, foe)),
            "Lost in the Mist" => (t.hand("Divination", who), creature(&mut t, foe)),
            "Memory's Journey" | "Ghoulcaller's Chant" => (t.graveyard("Walking Corpse", who), t.graveyard("Diregraf Ghoul", who)),
            _ => (creature(&mut t, foe), creature(&mut t, foe)),
        };
        let quarter = t.put("Ghost Quarter", foe);
        t.start();
        if name == "Lost in the Mist" { t.rich(); t.cast(who, one, &[]); }
        let spell = t.hand(name, who);
        t.rich();
        let both = [obj(one), obj(two)];
        t.act_on(who, name, |a| match a {
            Action::CastSpell { object_id, targets, .. } => *object_id == spell && (targets.as_slice() == both || targets.is_empty() || targets.as_slice() == [Target::Player(who)]),
            _ => false,
        });
        // Asked for both at once, or for the one and then the other.
        while let Some(AwaitingAction::ResolutionChoice { choice, .. }) = &t.state.awaiting_action {
            match choice.clone() {
                ResolutionChoiceKind::ChooseTargetSet { options, max, .. } => {
                    let at: Vec<Target> = both.iter().filter(|b| options.contains(b)).cloned().collect();
                    assert!((1..=max).contains(&at.len()), "{name} at {options:?}");
                    t.answer(ResolvedChoice::ChosenTargetSet(at));
                }
                ResolutionChoiceKind::ChooseTarget { options, .. } => { let at = both.iter().find(|b| options.contains(b)).unwrap(); t.choose(at); }
                other => panic!("{name} asks {other:?}"),
            }
        }
        assert_eq!(t.stack().last(), Some(&On::Spell(spell)), "{}", t.log());

        let mut legal = [true; 2];
        for (i, target) in [one, two].into_iter().enumerate() {
            let zone = t.zone(target).unwrap();
            let theirs = t.state.get_object(target).unwrap().controller == foe && t.state.is_creature(target, reg()) && zone == Zone::Battlefield;
            match e.of(if theirs { 3 } else { 2 }) {
                0 => {}
                1 => {
                    legal[i] = false;
                    match zone {
                        Zone::Graveyard => { t.play_through(foe, "Purify the Grave", &[obj(target)]); }
                        Zone::Stack => { t.play_through(foe, "Dissipate", &[obj(target)]); }
                        _ if t.is_a(target, CardType::Land) => { t.activate(foe, quarter, 1, &[obj(target)]); t.resolve_top(); t.answer_all(); }
                        _ => { t.play_through(foe, "Swords to Plowshares", &[obj(target)]); }
                    }
                    assert_ne!(t.zone(target), Some(zone), "{}", t.log());
                }
                _ => { legal[i] = false; t.play_through(foe, "Ranger's Guile", &[obj(target)]); }
            }
        }
        let was = [one, two].map(|c| t.zone(c));
        let sized = [one, two].map(|c| t.state.get_object(c).unwrap().damage_marked);
        t.resolve_top();
        t.answer_all();
        // What the spell says of each, done or not.
        let tapped = |c: ObjectId| t.state.get_object(c).unwrap().tapped;
        let held = |c: ObjectId| GameView::for_player(&t.state, P0, reg()).battlefield.iter().any(|p| p.object_id == c && p.restrictions.iter().any(|r| r.contains("block")));
        let done = [one, two].map(|c| match name {
            "Travel Preparations" => t.counters(c, CounterType::PlusOnePlusOne) == 1,
            "Feeling of Dread" => tapped(c),
            "Nightbird's Clutches" => held(c),
            "Prey Upon" => t.zone(c) == Some(Zone::Graveyard) || t.state.get_object(c).unwrap().damage_marked > 0,
            "Into the Maw of Hell" => t.zone(c) == Some(Zone::Graveyard),
            "Lost in the Mist" => t.zone(c) == Some(if c == one { Zone::Graveyard } else { Zone::Hand }),
            "Memory's Journey" => t.zone(c) == Some(Zone::Library),
            _ => t.zone(c) == Some(Zone::Hand),
        });
        let ought = match name {
            "Prey Upon" => [legal[0] && legal[1]; 2],
            // The land that Ghost Quarter destroyed is in the graveyard too.
            "Into the Maw of Hell" => [true, legal[1]],
            _ => legal,
        };
        assert_eq!(done, ought, "{name}, of which {legal:?} are legal\n{}", t.log());
        for (i, c) in [one, two].into_iter().enumerate() {
            if !ought[i] { assert_eq!((t.zone(c), t.state.get_object(c).unwrap().damage_marked), (was[i], sized[i]), "{name} leaves it alone\n{}", t.log()); }
        }
        assert_eq!((t.zone(spell), t.stack().contains(&On::Spell(spell))), (Some(Zone::Graveyard), false), "{}", t.log());
    });
}

// ---------------------------------------------------------------------------
// Entering as a copy: 614.12a, 707.5
// ---------------------------------------------------------------------------

/// How an Evil Twin comes onto the battlefield.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Comes {
    /// Cast.
    AsASpell,
    /// Returned by Unburial Rites, or with every creature card in a graveyard,
    /// its controller's or the other player's, by Grimoire of the Dead.
    ByRites, ByGrimoire(bool),
    /// As a token of Back from the Brink.
    AsAToken,
}

/// CR 614.12a: "If a replacement effect that modifies how a permanent enters
/// the battlefield requires a choice, that choice is made before the permanent
/// enters the battlefield." Evil Twin: "You may have this creature enter as a
/// copy of any creature on the battlefield". So its controller is asked, and
/// of every creature there: it is no target, so that one with hexproof or
/// protection is among them; and nobody is asked with no creature there.
#[test]
fn every_evil_twin_asks_its_controller_among_all_the_creatures_there_before_it_enters() {
    const KINDS: [(&str, bool); 3] = [("Grizzly Bears", true), ("Invisible Stalker", true), ("Cobbled Wings", false)];
    every("an Evil Twin cast by either player, returned to the battlefield by their Unburial Rites, put there from either graveyard by their \
           Grimoire of the Dead, or as a token of their Back from the Brink; with none to three permanents there, each a Grizzly Bears, an \
           Invisible Stalker, which has hexproof, or a Cobbled Wings of either player's; every creature given protection from creatures that \
           are no Humans by Spare from Evil or not; and each answer to what it asks", |e| {
        let who = e.one(&[P0, P1]);
        let comes = e.one(&[Comes::AsASpell, Comes::ByRites, Comes::ByGrimoire(false), Comes::ByGrimoire(true), Comes::AsAToken]);
        let spared = e.yes();
        let mut t = Table::new(Step::PrecombatMain, who);
        for p in [P0, P1] { t.library("Forest", p, 3); }
        let (mut least, mut creatures) = (0, Vec::new());
        for _ in 0..3 {
            // Each set of them once, whatever the order.
            let n = least + e.of(7 - least);
            if n == 6 { break; }
            least = n;
            let (name, creature) = KINDS[n / 2];
            let id = t.put(name, [P0, P1][n % 2]);
            if creature { creatures.push(id); }
        }
        let card = match comes {
            Comes::AsASpell => t.hand("Evil Twin", who),
            Comes::ByGrimoire(true) => t.graveyard("Evil Twin", other(who)),
            _ => t.graveyard("Evil Twin", who),
        };
        let by = match comes {
            Comes::ByGrimoire(_) => { let book = t.put("Grimoire of the Dead", who); t.state.add_counters(book, CounterType::Study, 3); book }
            Comes::AsAToken => t.put("Back from the Brink", who),
            _ => card,
        };
        t.start();
        if spared { for p in [P0, P1] { t.play_through(p, "Spare from Evil", &[]); } }
        t.rich();
        match comes {
            Comes::AsASpell => t.cast(who, card, &[]),
            Comes::ByRites => { t.play(who, "Unburial Rites", &[obj(card)]); }
            Comes::ByGrimoire(_) => t.activate(who, by, 1, &[]),
            Comes::AsAToken => t.act_on(who, "Back from the Brink", |a| matches!(a, Action::ActivateAbility { object_id, .. } if *object_id == by)),
        }
        let there = t.zones().battlefield;
        t.resolve_top();
        let twin = |t: &Table| if comes == Comes::AsAToken { t.tokens().first().copied() } else { Some(card).filter(|&c| t.there(c)) };
        assert!(twin(&t).is_none() || creatures.is_empty(), "asked before it enters\n{}", t.log());
        let copied = if creatures.is_empty() { None } else {
            let (asked, choice) = t.prompt();
            let ResolutionChoiceKind::ChooseTarget { options, .. } = &choice else { panic!("{choice:?}") };
            let mut options: Vec<Target> = options.clone();
            options.sort_by_key(|o| format!("{o:?}"));
            let mut ought: Vec<Target> = creatures.iter().map(|&c| obj(c)).collect();
            ought.sort_by_key(|o| format!("{o:?}"));
            assert_eq!((asked, options), (who, ought), "{}", t.log());
            // Each of them, or none: "you may".
            let n = e.of(creatures.len() + 1);
            let of = creatures.get(n).copied();
            t.answer(ResolvedChoice::ChosenTarget(of.map(obj)));
            of
        };
        assert!(t.state.awaiting_action.is_none() && t.stack().is_empty(), "{:?}\n{}", t.state.awaiting_action, t.log());
        match copied {
            Some(of) => {
                let twin = twin(&t).unwrap_or_else(|| panic!("it is there\n{}", t.log()));
                assert_eq!((t.name(twin), t.pt(twin), t.state.get_object(twin).unwrap().controller), (t.name(of), t.pt(of), who), "{}", t.log());
            }
            // A 0/0 as it is printed, which is put into its owner's graveyard
            // (704.5f), a token of it to be nowhere.
            None => {
                assert_eq!(twin(&t), None, "{}", t.log());
                assert_eq!(t.zone(card), Some(if comes == Comes::AsAToken { Zone::Exile } else { Zone::Graveyard }));
            }
        }
        let mut now = t.zones().battlefield;
        now.retain(|id, _| there.contains_key(id));
        let there: BTreeMap<ObjectId, PlayerId> = there.into_iter().filter(|(id, _)| !(matches!(comes, Comes::ByGrimoire(_)) && *id == by)).collect();
        assert_eq!(now, there, "nothing else there is changed\n{}", t.log());
    });
}
