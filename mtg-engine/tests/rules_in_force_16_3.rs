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
    every("a Garruk Relentless of either player's in either player's turn with one to six loyalty counters, with nothing on the stack or a \
           Think Twice that waits there throughout, and four times over, one of: a Geistflame deals him one damage, a Lightning Bolt three, a Grizzly Bears \
           two as his own first ability has it, if he may use that, or that ability resolves", |e| {
        let (who, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let mut loyalty = e.number(1..=6);
        let mut t = Table::new(Step::PrecombatMain, active);
        for p in [P0, P1] { t.library("Forest", p, 5); }
        let garruk = t.put("Garruk Relentless", who);
        set_loyalty(&mut t.state, garruk, 9);
        let bears: Vec<ObjectId> = (0..2).map(|_| t.put("Grizzly Bears", other(who))).collect();
        t.start();
        if e.yes() { t.play(active, "Think Twice", &[]); }
        let below = t.stack();
        set_loyalty(&mut t.state, garruk, u32::try_from(loyalty).unwrap());
        t.settle();
        let (mut waits, mut turned, mut there, mut used) = (loyalty <= 2, false, true, false);
        let check = |t: &Table, waits: bool, turned: bool, there: bool, loyalty: i32| {
            assert_eq!(t.stack(), [&below[..], &vec![On::Trigger(garruk); usize::from(waits)]].concat(), "{}", t.log());
            assert_eq!(t.zone(garruk), Some(if there { Zone::Battlefield } else { Zone::Graveyard }), "{}", t.log());
            if there {
                assert_eq!((t.counters(garruk, CounterType::Loyalty), t.state.get_object(garruk).unwrap().is_transformed), (u32::try_from(loyalty).unwrap(), turned), "{}", t.log());
            }
        };
        check(&t, waits, turned, there, loyalty);
        for _ in 0..4 {
            let may_fight = who == active && below.is_empty() && !waits && !turned && there && !used;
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

const BEFALLS: [Befalls; 7] = [Befalls::Nothing, Befalls::Leaves, Befalls::Hexproof, Befalls::Protection, Befalls::MadeAVampire, Befalls::Taken, Befalls::Shrunk];

impl Table {
    /// Something in every zone for the spells and abilities that count or ask
    /// for it, and an Olivia Voldaren of each player's.
    fn a_board_for_targets(&mut self) -> [ObjectId; 2] {
        for p in [P0, P1] {
            self.library("Forest", p, 5);
            self.put("Grizzly Bears", p);
            self.put("Ghost Quarter", p);
            for name in ["Grizzly Bears", "Walking Corpse", "Chapel Geist"] { self.graveyard(name, p); }
        }
        [P0, P1].map(|p| self.put("Olivia Voldaren", p))
    }

    /// This befalls `it`, `holder`'s, in answer to what is on the stack.
    fn befall(&mut self, it: ObjectId, holder: PlayerId, befalls: Befalls, olivia: [ObjectId; 2]) {
        let foe = other(holder);
        match befalls {
            Befalls::Nothing => {}
            Befalls::Leaves => { self.play_through(foe, "Swords to Plowshares", &[obj(it)]); }
            Befalls::Hexproof => { self.play_through(holder, "Ranger's Guile", &[obj(it)]); }
            Befalls::Protection => { self.play_through(holder, "Spare from Evil", &[]); }
            Befalls::MadeAVampire | Befalls::Taken => {
                self.rich();
                self.activate(foe, olivia[at(foe)], 0, &[obj(it)]);
                self.resolve_top();
                if befalls == Befalls::Taken { self.activate(foe, olivia[at(foe)], 1, &[obj(it)]); self.resolve_top(); }
            }
            Befalls::Shrunk => { self.play_through(foe, "Hysterical Blindness", &[]); }
        }
    }
}

/// How an ability of a card comes to be on the stack.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Has {
    /// The activated ability the engine has in this place among those of the
    /// card, of its back face, or of a Grizzly Bears that wears it; its equip
    /// ability.
    Activated(usize), OfTheBack(usize), OfItsBearer(usize), Equip,
    /// An Evil Twin's, that is a copy of the target.
    OfACopy,
    /// Triggered as it enters, dies or attacks, as another creature dies, as
    /// its controller's upkeep or the end step begins, as a Think Twice is
    /// cast from the graveyard.
    Enters, Dies, Attacks, AsAnotherDies, AtUpkeep, AtTheEnd, OnAFlashback,
}

/// The abilities of the pool with one target that may be a creature: whose
/// and which, what it is aimed at here, that player's own creature or not if
/// it has to be, and whether it does anything once its source is gone: a
/// fight takes both (CR 701.14b), and to attach the Equipment there has to be
/// one. Equip abilities are each Equipment's (702.6a).
const AT_A_CREATURE: &[(&str, Has, &str, Option<bool>, bool)] = &[
    ("Avacynian Priest", Has::Activated(0), "Kindercatch", None, true),
    ("Blazing Torch", Has::OfItsBearer(1), "Kindercatch", None, true),
    ("Burning Vengeance", Has::OnAFlashback, "Kindercatch", None, true),
    ("Crossway Vampire", Has::Enters, "Kindercatch", None, true),
    ("Daybreak Ranger", Has::Activated(0), "Chapel Geist", None, true),
    ("Daybreak Ranger", Has::OfTheBack(1), "Kindercatch", None, false),
    ("Elder Cathar", Has::Dies, "Kindercatch", Some(true), true),
    ("Elder of Laurels", Has::Activated(0), "Kindercatch", None, true),
    ("Evil Twin", Has::OfACopy, "Kindercatch", None, true),
    ("Fiend Hunter", Has::Enters, "Kindercatch", None, true),
    ("Garruk Relentless", Has::Activated(0), "Kindercatch", None, true),
    ("Geistcatcher's Rig", Has::Enters, "Chapel Geist", None, true),
    ("Grimgrin, Corpse-Born", Has::Attacks, "Kindercatch", Some(false), true),
    ("Heretic's Punishment", Has::Activated(0), "Kindercatch", None, true),
    ("Kessig Wolf Run", Has::Activated(1), "Kindercatch", None, true),
    ("Morkrut Banshee", Has::Enters, "Kindercatch", None, true),
    ("Olivia Voldaren", Has::Activated(0), "Kindercatch", None, true),
    ("Olivia Voldaren", Has::Activated(1), "Stromkirk Patrol", Some(false), false),
    ("Pitchburn Devils", Has::Dies, "Kindercatch", None, true),
    ("Reaper from the Abyss", Has::AtTheEnd, "Kindercatch", None, true),
    ("Skirsdag Cultist", Has::Activated(0), "Kindercatch", None, true),
    ("Slayer of the Wicked", Has::Enters, "Walking Corpse", None, true),
];

/// The abilities of the pool with one target that is or may be no creature
/// and no player, and that target: whose it has to be.
const AT_SOMETHING_ELSE: &[(&str, Has, Else, Option<bool>)] = &[
    ("Angel of Flight Alabaster", Has::AtUpkeep, Else::Buried("Moon Heron"), Some(true)),
    ("Blazing Torch", Has::OfItsBearer(1), Else::Permanent("Liliana of the Veil"), None),
    ("Burning Vengeance", Has::OnAFlashback, Else::Permanent("Liliana of the Veil"), None),
    ("Ghost Quarter", Has::Activated(1), Else::Permanent("Forest"), None),
    ("Heretic's Punishment", Has::Activated(0), Else::Permanent("Liliana of the Veil"), None),
    ("Pitchburn Devils", Has::Dies, Else::Permanent("Liliana of the Veil"), None),
    ("Rage Thrower", Has::AsAnotherDies, Else::Permanent("Liliana of the Veil"), None),
    ("Silverchase Fox", Has::Activated(0), Else::Permanent("Intangible Virtue"), None),
    ("Skirsdag Cultist", Has::Activated(0), Else::Permanent("Liliana of the Veil"), None),
    ("Snapcaster Mage", Has::Enters, Else::Buried("Divination"), Some(true)),
    ("Stensia Bloodhall", Has::Activated(1), Else::Permanent("Liliana of the Veil"), None),
];

/// Whether a line of a card that is no spell is an ability with one target
/// that may be something else than a creature or a player.
fn at_something_else(line: &str) -> bool {
    let line = line.to_lowercase();
    ["any target", "target player or planeswalker", "target land", "target enchantment", "target spirit card", "target instant or sorcery card"].iter().any(|w| line.contains(w))
}

/// What is no creature and a spell or ability may be aimed at.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Else { Permanent(&'static str), Buried(&'static str), ASpell }

/// Whether a line of a card that is no spell is an ability with one target
/// that may be a creature.
fn at_a_creature(line: &str) -> bool {
    let line = line.to_lowercase();
    ["any target", "target creature", "target non-human creature", "target non-demon creature", "target vampire"].iter().any(|w| line.contains(w))
}

impl Table {
    /// `foe` has this permanent leave the battlefield, over what is on the
    /// stack.
    fn leaves(&mut self, it: ObjectId, foe: PlayerId) {
        let height = self.stack().len();
        if self.is_a(it, CardType::Creature) { self.play_through(foe, "Swords to Plowshares", &[obj(it)]); }
        else if self.is_a(it, CardType::Planeswalker) { self.play_through(foe, "Lightning Bolt", &[obj(it)]); }
        else if self.is_a(it, CardType::Land) {
            let quarter = self.state.objects_in_zone(Zone::Battlefield, foe).iter().find(|o| o.name == "Ghost Quarter" && o.id != it).unwrap().id;
            self.activate(foe, quarter, 1, &[obj(it)]);
            self.resolve_top();
            self.answer_all();
        }
        else { self.play_through(foe, "Naturalize", &[obj(it)]); }
        // Such as the Fiend Hunter's other ability, that returns nothing.
        while self.stack().len() > height { self.resolve_top(); }
        assert!(!self.there(it), "{}", self.log());
    }

    /// `source`'s ability, aimed at `it`, alone on the stack but for what is
    /// said to be under it: whose ability it is there, and what is under it.
    fn aimed(&mut self, name: &str, way: Has, who: PlayerId, it: ObjectId) -> (ObjectId, On, Vec<On>) {
        let mut under = vec![];
        let source = match way {
            Has::Enters => self.hand(name, who),
            // She is there already.
            Has::Activated(_) if name == "Olivia Voldaren" => self.state.objects_in_zone(Zone::Battlefield, who).iter().find(|o| o.name == name).unwrap().id,
            Has::OfItsBearer(_) => { let bears = self.put("Grizzly Bears", who); self.put_on(name, who, bears); bears }
            Has::OfACopy => enters_as_copy_of(&mut self.state, reg(), name, who, Some(it)),
            _ => self.put(name, who),
        };
        if matches!(way, Has::OfTheBack(_)) { mtg_engine::cards::helpers::apply_transform(&mut self.state, source, reg()); }
        self.start();
        let activate = |t: &mut Self, index: usize| {
            t.rich();
            // Of the creatures to sacrifice for it, not the target.
            t.act_on(who, name, |a| match a {
                Action::ActivateAbility { object_id, ability_index, targets, sacrifice, .. } =>
                    *object_id == source && *ability_index == index && *targets == [obj(it)] && sacrifice.is_none_or(|s| s != it),
                Action::ActivateLoyaltyAbility { object_id, ability_index, targets } => *object_id == source && *ability_index == index && *targets == [obj(it)],
                _ => false,
            });
        };
        match way {
            Has::Activated(n) | Has::OfTheBack(n) | Has::OfItsBearer(n) => activate(self, n),
            Has::Equip | Has::OfACopy => activate(self, 0),
            Has::Enters => {
                self.state.creature_died_this_turn = true; // Morkrut Banshee's morbid
                self.rich();
                self.cast(who, source, &[]);
                self.resolve_top();
            }
            Has::Dies => { self.play_through(who, if name == "Elder Cathar" { "Doom Blade" } else { "Lightning Bolt" }, &[obj(source)]); }
            Has::AsAnotherDies => {
                let bears = self.state.objects_in_zone(Zone::Battlefield, who).iter().find(|o| o.name == "Grizzly Bears").unwrap().id;
                self.play_through(who, "Lightning Bolt", &[obj(bears)]);
            }
            Has::AtUpkeep => while (self.state.step, self.state.active_player) != (Step::Upkeep, who) { self.onward(&[], &[]); },
            Has::Attacks => {
                while self.state.awaiting_action.is_none() { self.pass(); }
                self.attack(&[source]);
            }
            Has::AtTheEnd => {
                self.state.creature_died_this_turn = true;
                while self.state.step != Step::EndStep { self.onward(&[], &[]); }
            }
            Has::OnAFlashback => {
                let twice = self.graveyard("Think Twice", who);
                self.rich();
                self.cast(who, twice, &[]);
                under.push(On::Spell(twice));
            }
        }
        while let Some(AwaitingAction::ResolutionChoice { choice, .. }) = &self.state.awaiting_action {
            match choice {
                ResolutionChoiceKind::ChooseTarget { options, .. } if options.contains(&obj(it)) => self.choose(&obj(it)),
                _ => self.answer_somehow(),
            }
        }
        let on = if matches!(way, Has::Activated(_) | Has::OfTheBack(_) | Has::OfItsBearer(_) | Has::Equip | Has::OfACopy) { On::Ability(source) } else { On::Trigger(source) };
        assert_eq!(self.stack(), [&under[..], &[on]].concat(), "{name}\n{}", self.log());
        (source, on, under)
    }
}

/// CR 608.2b: "A target that's no longer in the zone it was in when it was
/// targeted is illegal. Other changes to the game state may cause a target to
/// no longer be legal; for example, its characteristics may have changed [...]
/// If the source of an ability has left the zone it was in, its last known
/// information is used during this process. If all its targets, for every
/// instance of the word 'target,' are now illegal, the spell or ability
/// doesn't resolve. It's removed from the stack and, if it's a spell, put into
/// its owner's graveyard. Otherwise, the spell or ability will resolve
/// normally." 608.2: this is seen to before anything it says is done, so
/// nothing of it is.
#[test]
fn every_spell_whose_one_target_is_illegal_as_it_resolves_does_nothing() {
    let cards = printed();
    let kindercatch = cards.iter().find(|c| c.name == "Kindercatch").unwrap();
    // A 6/6 green Spirit is what each of these may be cast at.
    let spells: Vec<(&Printed, &Aim)> = cards.iter().filter(|c| c.is("Instant") || c.is("Sorcery"))
        .filter_map(|c| Some((c, aim_of(c)?))).filter(|(_, aim)| (aim.1)(kindercatch)).collect();
    every(&format!("each of the {} instants and sorceries of the pool with one target that a Kindercatch may be, cast by either player from the \
           hand and for its flashback cost if it prints one, at a Kindercatch of either player's, or their own if it must be; and in answer \
           nothing, or the target is exiled, given hexproof or protection from non-Human creatures by its controller, made a Vampire or \
           taken by an Olivia Voldaren, or has four less power", spells.len()), |e| {
        let who = e.one(&[P0, P1]);
        let (card, aim) = e.one(&spells);
        let back = card.flashback().is_some() && e.yes();
        let holder = if aim.2 == Some(true) { who } else { e.one(&[who, other(who)]) };
        let befalls = e.one(&BEFALLS);

        let mut t = Table::new(Step::PrecombatMain, who);
        let olivia = t.a_board_for_targets();
        let it = t.put("Kindercatch", holder);
        let spell = if back { t.graveyard(&card.name, who) } else { t.hand(&card.name, who) };
        t.start();
        t.rich();
        // Of the ways to pay for it the last: what Harvest Pyre exiles.
        let offered = t.legal().actions.into_iter().rev().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == spell && *targets == [obj(it)]))
            .unwrap_or_else(|| panic!("{} is not offered\n{}", card.name, t.log()));
        t.act(who, &offered);
        while let Some(AwaitingAction::ResolutionChoice { choice, .. }) = &t.state.awaiting_action {
            match choice.clone() {
                ResolutionChoiceKind::ChooseExileFromGraveyard { options, max, .. } => t.answer(ResolvedChoice::ChosenExileSet(options[..max.min(2)].to_vec())),
                _ => t.answer_somehow(),
            }
        }
        assert_eq!(t.stack(), [On::Spell(spell)], "{}\n{}", card.name, t.log());
        t.befall(it, holder, befalls, olivia);
        assert_eq!(t.stack(), [On::Spell(spell)], "{}", t.log());
        let controller = if befalls == Befalls::Taken { other(holder) } else { holder };
        let still_named = match aim.0 {
            "target non-Vampire, non-Werewolf, non-Zombie creature" => !matches!(befalls, Befalls::MadeAVampire | Befalls::Taken),
            "target creature with power 4 or greater" => befalls != Befalls::Shrunk,
            "target creature you control" => controller == who,
            _ => true, // a creature, a nonblack one, a Spirit, one that is no Human
        };
        let legal = befalls != Befalls::Leaves && still_named && !(befalls == Befalls::Hexproof && controller != who);

        let mut nothing = all_but_the_stack(&t);
        t.resolve_top();
        t.answer_all();
        if back { nothing.0.exile.insert(spell); } else { nothing.0.graveyard[at(who)].push(spell); }
        let is = all_but_the_stack(&t);
        assert!(!t.stack().contains(&On::Spell(spell)), "{}", t.log());
        if legal { assert_ne!(is, nothing, "{} does what it says, {befalls:?}\n{}", card.name, t.log()); }
        else { assert_eq!((is, t.stack()), (nothing, vec![]), "{} does nothing, {befalls:?}\n{}", card.name, t.log()); }
    });
}

/// CR 608.2b of the abilities, whose source may be gone by then: "If the
/// source of an ability has left the zone it was in, its last known
/// information is used during this process." So a creature with protection
/// from non-Human creatures (702.16b) is no legal target of the ability that
/// a Pitchburn Devils had as it died, and one of an Evil Twin's name is one
/// still of the Twin's that is gone. 113.7a: "Destruction or removal of the
/// source after that time won't affect the ability."
#[test]
fn every_ability_whose_one_target_is_illegal_as_it_resolves_does_nothing_its_source_there_or_gone() {
    let cards = printed();
    let faces: Vec<(String, Printed)> = cards.iter().map(|c| (c.name.clone(), c.clone())).chain(printed_backs()).filter(|(_, c)| !c.is("Instant") && !c.is("Sorcery")).collect();
    let found: BTreeMap<String, usize> = faces.iter().map(|(name, c)| (name, c.lines.iter().filter(|l| at_a_creature(l)).count())).filter(|(_, n)| *n > 0)
        .fold(BTreeMap::new(), |mut all, (name, n)| { *all.entry(name.clone()).or_default() += n; all });
    let table = AT_A_CREATURE.iter().fold(BTreeMap::new(), |mut all: BTreeMap<String, usize>, a| { *all.entry(a.0.to_string()).or_default() += 1; all });
    assert_eq!(table, found, "every such ability of the pool");
    let equips: Vec<&str> = cards.iter().filter(|c| c.lines.iter().any(|l| l.starts_with("Equip"))).map(|c| &c.name[..]).collect();
    let all: Vec<(&str, Has, &str, Option<bool>, bool)> = AT_A_CREATURE.iter().copied().chain(equips.iter().map(|&n| (n, Has::Equip, "Kindercatch", Some(true), false))).collect();
    every(&format!("each of the {} abilities of the pool, equip abilities among them, with one target that may be a creature, of either player's, aimed \
           at a creature it may be aimed at, of either player's if its text lets it be; its source, if it is a permanent there but for \
           Garruk Relentless, there still or gone in answer; and in answer besides nothing, or the target is exiled, given hexproof or \
           protection from non-Human creatures by its controller, made a Vampire or taken by an Olivia Voldaren, or has four less power", all.len()), |e| {
        let (name, way, at_what, whose, alone) = e.one(&all);
        let who = e.one(&[P0, P1]);
        let holder = match whose { Some(mine) => if mine { who } else { other(who) }, None => e.one(&[who, other(who)]) };
        let befalls = e.one(&BEFALLS);

        let mut t = Table::new(Step::PrecombatMain, who);
        let olivia = t.a_board_for_targets();
        let it = t.put(at_what, holder);
        let (source, on, under) = t.aimed(name, way, who, it);
        let stack = [&under[..], &[on]].concat();
        t.befall(it, holder, befalls, olivia);
        assert_eq!(t.stack(), stack, "{}", t.log());
        // Its source goes after that, so that an Olivia Voldaren has done
        // what she does.
        let is_there = t.there(source);
        let gone = is_there && name != "Garruk Relentless" && e.yes();
        if gone { t.leaves(source, other(who)); }
        assert_eq!(t.stack(), stack, "{}", t.log());

        let foe = other(holder);
        // For as long as that player controls the Olivia that took it.
        let taken = befalls == Befalls::Taken && !(gone && source == olivia[at(foe)]);
        let controller = if taken { foe } else { holder };
        assert_eq!(t.zones().battlefield.get(&it), (befalls != Befalls::Leaves).then_some(&controller), "{}", t.log());
        // What the text says of its target, but for what cannot change here:
        // a creature, another, no Human, no Demon, one with flying, a Zombie.
        let still_named = whose.is_none_or(|mine| mine == (controller == who)) || name == "Olivia Voldaren";
        let face = match way {
            Has::OfTheBack(_) => faces.iter().rfind(|(front, _)| front == name),
            Has::OfItsBearer(_) => faces.iter().find(|(front, _)| front == "Grizzly Bears"),
            Has::OfACopy => faces.iter().find(|(front, _)| front == at_what),
            _ => faces.iter().find(|(front, _)| front == name),
        }.map(|(_, c)| c).unwrap();
        let of_a_creature_that_is_no_human = face.is("Creature") && !face.subtypes.iter().any(|s| s == "Human");
        let legal = befalls != Befalls::Leaves && still_named
            && !(befalls == Befalls::Hexproof && controller != who)
            && !(befalls == Befalls::Protection && of_a_creature_that_is_no_human);
        let does = legal && (is_there && !gone || alone) && !(name == "Olivia Voldaren" && way == Has::Activated(1) && controller == who);

        let nothing = all_but_the_stack(&t);
        t.resolve_top();
        t.answer_all();
        assert_eq!(t.stack()[..under.len()], under, "{}", t.log());
        let is = all_but_the_stack(&t);
        assert!(!t.stack().contains(&on), "{}", t.log());
        if does { assert_ne!(is, nothing, "{name} {way:?} does what it says, {befalls:?}\n{}", t.log()); }
        else { assert_eq!((is, t.stack()), (nothing, under), "{name} {way:?} does nothing, {befalls:?}, {gone}\n{}", t.log()); }
    });
}

/// CR 608.2b of what is no creature: a spell whose one target is a permanent
/// of another kind, a card in a graveyard or a spell, and which is gone from
/// there as the spell would resolve: "A target that's no longer in the zone it
/// was in when it was targeted is illegal."
///
/// Nothing the pool can do in answer to a Runic Repetition brings a card out
/// of exile but a Fiend Hunter's leaving, and that is a creature card, which
/// has no flashback.
#[test]
fn every_spell_whose_one_target_is_no_creature_and_is_gone_as_it_resolves_does_nothing() {
    let cards = printed();
    let mut all: Vec<(&Printed, Else)> = Vec::new();
    for card in cards.iter().filter(|c| c.is("Instant") || c.is("Sorcery")) {
        if let Some(aim) = aim_of(card) {
            for name in ["Cobbled Wings", "Intangible Virtue", "Forest", "Liliana of the Veil"] {
                if (aim.1)(cards.iter().find(|c| c.name == name).unwrap()) { all.push((card, Else::Permanent(name))); }
            }
        }
        let says = |words: &str| card.lines.iter().any(|l| l.contains(words));
        if card.lines.iter().any(|l| l.starts_with("Counter target spell") && !l.contains("target permanent")) { all.push((card, Else::ASpell)); }
        if says("Return target creature card from your graveyard to the battlefield") { all.push((card, Else::Buried("Kindercatch"))); }
        if says("target card from a graveyard") { all.push((card, Else::Buried("Divination"))); }
    }
    for name in ["Counterspell", "Dissipate", "Frightful Delusion", "Unburial Rites", "Purify the Grave", "Naturalize", "Lightning Bolt"] {
        assert!(all.iter().any(|(c, _)| c.name == name), "{name}");
    }
    every(&format!("each of the {} ways to cast an instant or a sorcery of the pool with one target at one that is no creature: a Cobbled Wings, an \
           Intangible Virtue, a Forest, a Liliana of the Veil, a card in a graveyard or a spell; by either player from the hand, and for its flashback cost \
           if it prints one, the target either player's if it may be; and in answer nothing, or the target is destroyed, exiled from the \
           graveyard or countered", all.len()), |e| {
        let (card, it) = e.one(&all);
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let back = card.flashback().is_some() && e.yes();
        let holder = if it == Else::Buried("Kindercatch") { who } else { e.one(&[who, foe]) };
        let mut t = Table::new(Step::PrecombatMain, who);
        for p in [P0, P1] {
            t.library("Forest", p, 5);
            for name in ["Grizzly Bears", "Walking Corpse", "Chapel Geist"] { t.graveyard(name, p); }
            t.put("Ghost Quarter", p);
            t.put("Grizzly Bears", p);
            t.hand("Divination", p); // to discard for a Frightful Delusion
        }
        let target = match it {
            Else::Permanent(name) => t.put(name, holder),
            Else::Buried(name) => t.graveyard(name, holder),
            Else::ASpell => t.hand("Think Twice", holder),
        };
        let spell = if back { t.graveyard(&card.name, who) } else { t.hand(&card.name, who) };
        t.start();
        if it == Else::ASpell { t.rich(); t.cast(holder, target, &[]); }
        t.rich();
        t.give_priority(who);
        let under = t.stack();
        let offered = t.legal().actions.into_iter().rev().find(|a| matches!(a, Action::CastSpell { object_id, targets, .. } if *object_id == spell && *targets == [obj(target)]))
            .unwrap_or_else(|| panic!("{} is not offered\n{}", card.name, t.log()));
        t.act(who, &offered);
        while let Some(AwaitingAction::ResolutionChoice { choice, .. }) = &t.state.awaiting_action {
            match choice.clone() {
                ResolutionChoiceKind::ChooseExileFromGraveyard { options, max, .. } => t.answer(ResolvedChoice::ChosenExileSet(options[..max.min(2)].to_vec())),
                _ => t.answer_somehow(),
            }
        }
        assert_eq!(t.stack(), [&under[..], &[On::Spell(spell)]].concat(), "{}\n{}", card.name, t.log());
        let was = t.zone(target);
        let gone = e.yes();
        if gone {
            match it {
                Else::Permanent(_) => t.leaves(target, foe),
                Else::Buried(_) => { t.play_through(foe, "Purify the Grave", &[obj(target)]); }
                Else::ASpell => { t.play_through(foe, "Dissipate", &[obj(target)]); }
            }
            assert_ne!(t.zone(target), was, "{}", t.log());
        }
        let mut nothing = all_but_the_stack(&t);
        t.resolve_top();
        t.answer_all();
        if back { nothing.0.exile.insert(spell); } else { nothing.0.graveyard[at(who)].push(spell); }
        let is = all_but_the_stack(&t);
        assert_ne!(t.zone(spell), Some(Zone::Stack), "{}", t.log());
        if gone { assert_eq!((is, t.stack()), (nothing, vec![]), "{} at {it:?} does nothing\n{}", card.name, t.log()); }
        else { assert_ne!(is, nothing, "{} at {it:?} does what it says\n{}", card.name, t.log()); }
    });
}

/// CR 608.2b, and 113.7a, of the abilities aimed at what is no creature.
#[test]
fn every_ability_whose_one_target_is_no_creature_and_is_gone_as_it_resolves_does_nothing() {
    let mut found: Vec<String> = printed().into_iter().filter(|c| !c.is("Instant") && !c.is("Sorcery") && c.lines.iter().any(|l| at_something_else(l))).map(|c| c.name).collect();
    found.extend(printed_backs().into_iter().filter(|(_, c)| c.lines.iter().any(|l| at_something_else(l))).map(|(name, _)| name));
    found.sort();
    assert_eq!(found, AT_SOMETHING_ELSE.iter().map(|a| a.0).collect::<Vec<_>>(), "every such ability of the pool");
    // The flashback that a card in a graveyard has too.
    let all = |t: &Table| {
        let view = GameView::for_player(&t.state, P0, reg());
        (all_but_the_stack(t), view.graveyards.iter().flat_map(|(_, cards)| cards).map(|c| format!("{:?} {:?}", c.object_id, c.flashback_costs)).collect::<Vec<_>>())
    };
    every(&format!("each of the {} abilities of the pool with one target that may be something else than a creature or a player, of either player's, \
           aimed at that: a Forest, an Intangible Virtue, a Liliana of the Veil or a card in a graveyard, either player's if its text lets it \
           be; its source, if it is a permanent there, there still or gone in answer; and the target still there, or destroyed or exiled \
           from the graveyard in answer", AT_SOMETHING_ELSE.len()), |e| {
        let (name, way, at_what, whose) = e.one(AT_SOMETHING_ELSE);
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let holder = match whose { Some(mine) => if mine { who } else { foe }, None => e.one(&[who, foe]) };
        let mut t = Table::new(Step::PrecombatMain, who);
        t.a_board_for_targets();
        let it = match at_what { Else::Permanent(n) => t.put(n, holder), Else::Buried(n) => t.graveyard(n, holder), Else::ASpell => unreachable!() };
        let (source, on, under) = t.aimed(name, way, who, it);
        let stack = [&under[..], &[on]].concat();
        if t.there(source) && e.yes() { t.leaves(source, foe); }
        let gone = e.yes();
        if gone {
            if t.zone(it) == Some(Zone::Graveyard) { t.play_through(foe, "Purify the Grave", &[obj(it)]); } else { t.leaves(it, foe); }
        }
        assert_eq!(t.stack(), stack, "{}", t.log());
        let nothing = all(&t);
        t.resolve_top();
        t.answer_all();
        let is = all(&t);
        assert_eq!(t.stack(), under, "{}", t.log());
        if gone { assert_eq!(is, nothing, "{name} {way:?} does nothing\n{}", t.log()); }
        else { assert_ne!(is, nothing, "{name} {way:?} does what it says\n{}", t.log()); }
    });
}

/// What an attacking creature has gone through as a Rebuke at it resolves.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Since {
    Nothing,
    /// Swords to Plowshares exiles it.
    Leaves,
    /// Its controller's Ranger's Guile.
    Hexproof,
    /// It is a Vampire, and the other player's Olivia Voldaren takes it.
    Taken,
    /// Its controller regenerates it by the Skeletal Grimace it wears.
    Regenerates,
    /// The planeswalker it attacks is destroyed.
    WalkerLeaves,
}

/// CR 608.2b of Rebuke, "Destroy target attacking creature": the target is
/// one as long as it is attacking. 506.4: "A permanent is removed from combat
/// if it leaves the battlefield, if its controller [...] changes [...] or if
/// it's an attacking or blocking creature that regenerates [...]. A creature
/// that's removed from combat stops being an attacking [...] creature." But
/// 506.4c: "If a creature is attacking a planeswalker [...], removing that
/// planeswalker [...] from combat doesn't remove that creature from combat.
/// It continues to be an attacking creature".
#[test]
fn every_rebuke_destroys_a_creature_that_is_attacking_as_it_resolves_and_no_other() {
    every("a Rebuke of either player's at a Crossway Vampire wearing a Skeletal Grimace, in either player's attack, at the player or at a Liliana of \
           the Veil, blocked or not, in the declare attackers step, the declare blockers step, the combat damage step or the end of combat step; and in answer \
           nothing, or the Vampire is exiled, given hexproof by its controller, taken by an Olivia Voldaren or regenerated, or the Liliana \
           is dealt lethal damage, if she is there", |e| {
        let (a, who) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let d = other(a);
        let at_walker = e.yes();
        let step = e.one(&[Step::DeclareAttackers, Step::DeclareBlockers, Step::CombatDamage, Step::EndCombat]);
        let blocked = step != Step::DeclareAttackers && e.yes();
        let mut t = Table::new(Step::PrecombatMain, a);
        for p in [P0, P1] { t.library("Forest", p, 3); }
        let vampire = t.put("Crossway Vampire", a);
        t.put_on("Skeletal Grimace", a, vampire);
        let olivia = t.put("Olivia Voldaren", d);
        let crab = t.put("Fortress Crab", d);
        let liliana = t.put("Liliana of the Veil", d);
        set_loyalty(&mut t.state, liliana, 9);
        t.start();
        while t.state.awaiting_action.is_none() { t.pass(); }
        t.act(a, &Action::DeclareAttackers {
            attackers: if at_walker { vec![] } else { vec![(vampire, d)] },
            planeswalker_attacks: if at_walker { vec![(vampire, liliana)] } else { vec![] },
        });
        let blocks: &[(ObjectId, ObjectId)] = if blocked { &[(crab, vampire)] } else { &[] };
        t.reach(step, &[], blocks);
        let rebuke = t.play(who, "Rebuke", &[obj(vampire)]);
        let left = t.counters(liliana, CounterType::Loyalty);
        let since = e.one(&[&[Since::Nothing, Since::Leaves, Since::Hexproof, Since::Taken, Since::Regenerates][..], if at_walker { &[Since::WalkerLeaves] } else { &[] }].concat());
        match since {
            Since::Nothing => {}
            Since::Leaves => { t.play_through(who, "Swords to Plowshares", &[obj(vampire)]); }
            Since::Hexproof => { t.play_through(a, "Ranger's Guile", &[obj(vampire)]); }
            Since::Taken => { t.rich(); t.activate(d, olivia, 1, &[obj(vampire)]); t.resolve_top(); }
            Since::Regenerates => {
                t.rich();
                t.activate(a, vampire, 0, &[]);
                t.resolve_top();
                t.play_through(d, "Smite the Monstrous", &[obj(vampire)]);
            }
            Since::WalkerLeaves => {
                for _ in 0..left.div_ceil(3) { t.play_through(a, "Lightning Bolt", &[obj(liliana)]); }
                assert_eq!(t.zone(liliana), Some(Zone::Graveyard), "{}", t.log());
            }
        }
        assert_eq!(t.stack(), [On::Spell(rebuke)], "{}", t.log());
        let legal = matches!(since, Since::Nothing | Since::WalkerLeaves) || since == Since::Hexproof && who == a;
        let mut nothing = all_but_the_stack(&t);
        t.resolve_top();
        nothing.0.graveyard[at(who)].push(rebuke);
        if legal { assert_eq!((t.zone(vampire), t.stack()), (Some(Zone::Graveyard), vec![]), "{since:?}\n{}", t.log()); }
        else { assert_eq!((all_but_the_stack(&t), t.stack()), (nothing, vec![]), "{since:?}\n{}", t.log()); }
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
