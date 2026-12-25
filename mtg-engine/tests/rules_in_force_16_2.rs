//! Ranges of the rules of the stack and of what is put on it (405.4, 601.2a,
//! 601.2c, 601.2e, 602.2a and 605.2 of the Comprehensive Rules in force,
//! effective November 6, 2026), as `rules_in_force_16.rs` has those of
//! combat: every spell, every activated ability and every mana ability of the
//! pool, read from its Oracle text, played through the engine's own loop.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;

use common::*;
use every::every;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::engine;
use mtg_engine::state::ResolutionChoiceKind;
use mtg_engine::types::*;
use mtg_engine::view::GameView;
use std::collections::BTreeSet;
use table::*;

/// The top row of the stack is `spell`, with the characteristics `card`
/// prints and `who` its controller.
fn is_the_card(t: &Table, spell: ObjectId, card: &Printed, who: PlayerId) {
    let row = t.rows().remove(0);
    assert_eq!((row.object_id, row.source_id, &row.name, row.controller, row.resolving), (spell, Some(spell), &card.name, who, false));
    assert_eq!(row.cost.map(|c| Cost::read(&c.to_string())), card.cost, "the mana cost of {}", card.name);
    let types: BTreeSet<String> = row.supertypes.iter().map(|s| s.label().to_string()).chain(row.card_types.iter().map(|c| c.label().to_string())).collect();
    assert_eq!(types, card.types.iter().cloned().collect(), "the types of {}", card.name);
    assert_eq!(t.state.subtypes_of(spell, reg()).into_iter().collect::<BTreeSet<_>>(), card.subtypes.iter().cloned().collect(), "the subtypes of {}", card.name);
    let colors: BTreeSet<Color> = t.state.colors_of(spell, reg()).into_iter().collect();
    let printed = Color::ALL.into_iter().zip(ALL_MANA).filter(|(_, m)| card.cost.as_ref().unwrap().colored.contains_key(m)).map(|(c, _)| c).collect();
    assert_eq!(colors, printed, "the colours of {}", card.name);
    assert_eq!([row.power.is_some(), row.toughness.is_some()], [card.is("Creature"); 2], "{}", card.name);
    for (is, prints) in [(row.power, card.power), (row.toughness, card.toughness)] {
        if let Some(n) = prints { assert_eq!(is, Some(n), "{}", card.name); }
    }
    assert_eq!(lines_of(&row.oracle_text), card.lines, "the text of {}", card.name);
}

// ---------------------------------------------------------------------------
// Spells: 405.4, 601.2a, 601.2e
// ---------------------------------------------------------------------------

/// Whether the card's own text lets it be cast from the graveyard.
fn from_the_graveyard(card: &Printed) -> bool {
    card.flashback().is_some() || card.lines.iter().any(|l| l == "You may cast this card from your graveyard.")
}

/// CR 601.2a: "To propose the casting of a spell, a player first moves that
/// card (or that copy of a card) from where it is to the stack. It becomes the
/// topmost object on the stack. It has all the characteristics of the card
/// (or the copy of a card) associated with it, and that player becomes its
/// controller. [...] The spell remains on the stack until it resolves, it's
/// countered, or a rule or effect moves it elsewhere." 405.4 says the same of
/// every spell on the stack.
#[test]
fn every_spell_is_its_card_on_top_of_the_stack_and_its_casters_until_it_resolves() {
    let cards = printed();
    let castable: Vec<&Printed> = cards.iter().filter(|c| c.cost.is_some()).collect();
    let boards = [P0, P1].map(|active| { let mut t = board_for_any_card(Step::PrecombatMain, active); t.start(); t });
    every("each nonland card of the pool, cast by either player from their hand, and from their graveyard if its own text allows that; in \
           their main phase, and in the other player's too if it is an instant or has flash, then on top of a Think Twice; or in the declare \
           attackers step if it is cast at an attacking creature; a Think Twice of the other player's cast and resolved over it before it \
           resolves", |e| {
        let card = e.one(&castable);
        let who = e.one(&[P0, P1]);
        let from = if from_the_graveyard(card) { e.one(&[Zone::Hand, Zone::Graveyard]) } else { Zone::Hand };
        let quick = card.at_instant_speed();
        let active = if quick { e.one(&[who, other(who)]) } else { who };
        let mut t = boards[at(active)].clone();
        to_the_attack(&mut t, card);
        if quick { t.play(who, "Think Twice", &[]); }
        let spell = if from == Zone::Hand { t.hand(&card.name, who) } else { in_graveyard(&mut t, &card.name, who) };
        let below = t.stack();
        t.rich();
        t.give_priority(who);
        let was = t.zones();
        t.act_on(who, &card.name, |a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell));
        t.answer_all();

        assert_eq!(t.stack(), [&below[..], &[On::Spell(spell)]].concat(), "{} on top\n{}", card.name, t.log());
        is_the_card(&t, spell, card, who);
        // The card moved, and no other but what its costs took.
        let is = t.zones();
        assert_eq!(t.zone(spell), Some(Zone::Stack));
        assert_eq!((&is.library, &is.hand[at(other(who))]), (&was.library, &was.hand[at(other(who))]));
        assert!(was.hand[at(who)].iter().all(|c| *c == spell || is.hand[at(who)].contains(c)), "{}", t.log());
        assert_eq!(t.counterable(other(who)), spells(&t.stack()), "a spell can be countered as one");

        t.respond(other(who));
        is_the_card(&t, spell, card, who);
        t.pass();
        t.pass();
        t.answer_all();
        assert!(!t.stack().contains(&On::Spell(spell)) && t.zone(spell) != Some(Zone::Stack), "{} has resolved\n{}", card.name, t.log());
        if !card.lines.iter().any(|l| l.starts_with("Counter target spell")) {
            assert_eq!(t.stack()[..below.len()], below, "and nothing under it\n{}", t.log());
        }
    });
}

/// `who` proposes each of these one after the other, none of them legal: the
/// game is each time where it was, and they are asked again.
fn refused(t: &mut Table, who: PlayerId, wrong: &[Action]) {
    let (before, stack, pool) = (whole(&t.state), t.stack(), [t.pool(P0), t.pool(P1)]);
    let mut tried = 0usize;
    engine::resume_game_loop(&mut t.state, reg(), |s, p, _| {
        let last = tried.checked_sub(1).map(|i| &wrong[i]);
        assert_eq!((p, s.stack.len()), (who, stack.len()), "after {last:?}");
        assert!(s.awaiting_action.is_none(), "after {last:?}: {:?}", s.awaiting_action);
        tried += 1;
        wrong.get(tried - 1).cloned().unwrap_or(Action::AbandonGame)
    });
    assert_eq!(tried, wrong.len() + 1);
    assert_eq!([t.pool(P0), t.pool(P1)], pool, "nothing is paid");
    unchanged(&whole(&t.state), &before, &format_args!("{wrong:?}"));
}

/// Why a spell may not be cast.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Wrong {
    /// At what its text does not name (601.2c, 115.1).
    Target,
    /// At none where it names one, at one where it names none, at two.
    HowMany,
    /// A card in a zone it cannot be cast from, or another player's (601.3).
    Card,
    /// When only an instant can be: with a spell on the stack, in the other
    /// player's turn, in another step or phase than a main phase (117.1a).
    OverASpell, TheirTurn, In(Step),
}

/// One of these games: a card of the pool in either player's hand, proposed
/// in one of the ways that `wrongs` says are wrong for it, and then as it may
/// be cast.
fn proposed_and_cast(range: &str, wrongs: fn(&Printed) -> Vec<Wrong>) {
    let cards = printed();
    let find = |name: &str| cards.iter().find(|c| c.name == name).unwrap();
    let castable: Vec<&Printed> = cards.iter().filter(|c| c.cost.is_some() && !wrongs(c).is_empty()).collect();
    let boards = [P0, P1].map(|active| { let mut t = board_for_any_card(Step::PrecombatMain, active); t.start(); t });
    // The same board in each other step a spell is proposed in.
    let other_steps = [Step::Upkeep, Step::BeginCombat, Step::EndStep].map(|step| (step, [P0, P1].map(|active| {
        let mut t = boards[at(active)].clone();
        if step == Step::Upkeep {
            t = board_for_any_card(Step::Untap, active);
            t.state.priority_player = None;
            t.start();
        }
        t.reach(step, &[], &[]);
        t
    })));
    every(range, |e| {
        let card = e.one(&castable);
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let aim = aim_of(card);
        let wrong = e.one(&wrongs(card));

        // Dealt before the way parts, so that it is the one card in all of
        // the games.
        let set = |t: &mut Table| {
            let spell = t.hand(&card.name, who);
            to_the_attack(t, card);
            if card.lines.iter().any(|l| l.starts_with("Counter target spell")) { t.play(foe, "Think Twice", &[]); }
            t.rich();
            t.give_priority(who);
            spell
        };
        let mut t = boards[at(who)].clone();
        let spell = set(&mut t);
        let right = t.legal().actions.into_iter().find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))
            .unwrap_or_else(|| panic!("{} may be cast\n{}", card.name, t.log()));
        let Action::CastSpell { targets: at_right, .. } = &right else { unreachable!() };
        let but = |f: &dyn Fn(&mut ObjectId, &mut Vec<Target>)| {
            let mut a = right.clone();
            if let Action::CastSpell { object_id, targets, .. } = &mut a { f(object_id, targets); }
            a
        };
        let proposed: Vec<Action> = match wrong {
            Wrong::Target => {
                let &(_, fits, whose, players) = aim.unwrap();
                // One of each name in each zone, of each player.
                let mut seen = BTreeSet::new();
                let mut at_wrong: Vec<Target> = t.state.objects_in_id_order().iter().filter(|o| {
                    let named = o.zone == Zone::Battlefield && fits(find(&o.name)) && whose.is_none_or(|mine| mine == (o.controller == who));
                    // The creature that attacks is in `at_right`.
                    !named && !at_right.contains(&obj(o.id)) && seen.insert((o.name.clone(), format!("{:?}", o.zone), o.controller.0))
                }).map(|o| obj(o.id)).collect();
                if !players { at_wrong.extend([P0, P1].map(Target::Player)); }
                assert!(at_wrong.len() > 20, "{at_wrong:?}");
                at_wrong.into_iter().map(|w| but(&|_, t| *t = vec![w.clone()])).collect()
            }
            Wrong::HowMany => {
                let one = t.state.objects_in_id_order().iter().find(|o| o.name == "Grizzly Bears" && o.zone == Zone::Battlefield).unwrap().id;
                if aim.is_some() {
                    vec![but(&|_, t| t.clear()), but(&|_, t| t.push(t[0].clone())), but(&|_, t| t.push(obj(one))), but(&|_, t| t.push(Target::Player(foe)))]
                } else {
                    vec![but(&|_, t| t.push(obj(one))), but(&|_, t| t.push(Target::Player(foe))), but(&|_, t| t.extend([obj(one), Target::Player(who)]))]
                }
            }
            Wrong::Card => {
                let mut elsewhere = vec![t.library(&card.name, who, 1)[0], t.library(&card.name, foe, 1)[0], t.hand(&card.name, foe), t.graveyard(&card.name, foe)];
                for p in [who, foe] {
                    let gone = t.hand(&card.name, p);
                    t.state.move_object(gone, Zone::Exile, reg());
                    elsewhere.push(gone);
                }
                if !from_the_graveyard(card) { elsewhere.push(t.graveyard(&card.name, who)); }
                t.state.forget_events();
                t.settle();
                elsewhere.into_iter().map(|id| but(&|o, _| *o = id)).collect()
            }
            Wrong::OverASpell => {
                let mut over = t.clone();
                over.play(who, "Think Twice", &[]);
                refused(&mut over, who, &[right.clone()]);
                vec![]
            }
            Wrong::TheirTurn => {
                let mut theirs = boards[at(foe)].clone();
                assert_eq!(set(&mut theirs), spell);
                refused(&mut theirs, who, &[right.clone()]);
                vec![]
            }
            Wrong::In(step) => {
                let mut then = other_steps.iter().find(|of| of.0 == step).unwrap().1[at(who)].clone();
                assert_eq!(set(&mut then), spell);
                refused(&mut then, who, &[right.clone()]);
                vec![]
            }
        };
        if !proposed.is_empty() { refused(&mut t, who, &proposed); }
        let height = t.state.stack.len();
        t.act(who, &right);
        t.answer_all();
        assert_eq!((t.state.stack.len(), t.stack().last()), (height + 1, Some(&On::Spell(spell))), "{}\n{}", card.name, t.log());
    });
}

/// CR 601.2e: "The game checks to see if the proposed spell can legally be
/// cast. If the proposed spell is illegal, the game returns to the moment
/// before the casting of that spell was proposed". So whatever makes it
/// illegal: 601.2c, "The player announces their choice of an appropriate
/// object or player for each target the spell requires."; 601.3, "A player can
/// begin to cast a spell only if a rule or effect allows that player to cast
/// it". The right cast, proposed after all the wrong ones, is made.
#[test]
fn every_cast_that_is_illegal_leaves_the_game_as_it_was() {
    proposed_and_cast("each nonland card of the pool, in the hand of either player with all the mana there is, proposed at an object of each \
           name in each zone of each player, and at each player, that its text does not name, if it has one target that is a permanent or a \
           player; at no target, at two, or at one if it has none; and as a card of that name in their library, in exile or in the other \
           player's hand, graveyard or library, or in their own graveyard if nothing lets it be cast from there; each time then as the \
           rules allow it", |card| {
        let aims = aim_of(card).is_some();
        let targets = card.subtypes.iter().any(|s| s == "Aura") || card.lines.iter().any(|l| l.contains("target"));
        let mut wrongs = vec![Wrong::Card];
        if aims { wrongs.push(Wrong::Target); }
        if aims || !targets { wrongs.push(Wrong::HowMany); }
        wrongs
    });
}

/// CR 601.2a: "To propose the casting of a spell, a player first moves that
/// card [...] from where it is to the stack." The costs are paid after that
/// (601.2h), so a spell cast from a graveyard is no card there to be exiled
/// for its own cost.
#[test]
fn every_spell_cast_from_the_graveyard_is_no_card_there_to_pay_its_own_cost_with() {
    const COST: &str = "As an additional cost to cast this spell, exile ";
    let cards = printed();
    let exiling: Vec<(&Printed, &str)> = cards.iter().filter(|c| c.is("Instant") || c.is("Sorcery") || from_the_graveyard(c))
        .filter_map(|c| c.lines.iter().find_map(|l| Some((c, l.strip_prefix(COST)?.strip_suffix(" from your graveyard.")?)))).collect();
    assert_eq!(exiling.len(), 3);
    every("each card of the pool with an additional cost of exiling cards from its owner's graveyard that something lets them cast from \
           there: its own text, or for an instant or a sorcery the flashback Snapcaster Mage gives it; cast by either player with none to \
           four creature cards beside it and a Divination or not; and where it may be cast, itself named among the cards to exile, and then \
           as many of the others as it says", |e| {
        let (card, price) = e.one(&exiling);
        let who = e.one(&[P0, P1]);
        let (creatures, another) = (e.of(5), e.yes());
        let mut t = Table::new(Step::PrecombatMain, who);
        t.put("Grizzly Bears", other(who));
        t.graveyard("Walking Corpse", other(who));
        let spell = t.graveyard(&card.name, who);
        let mut payers: Vec<ObjectId> = (0..creatures).map(|_| t.graveyard("Walking Corpse", who)).collect();
        let divination = another.then(|| t.graveyard("Divination", who));
        t.start();
        if !from_the_graveyard(card) {
            t.play_through(who, "Snapcaster Mage", &[]);
            if t.state.awaiting_action.is_some() { t.choose(&obj(spell)); }
            t.resolve_top();
        }
        t.rich();
        t.give_priority(who);
        let need = match price {
            "a creature card" => Some(1),
            "three creature cards" => Some(3),
            "X cards" => { payers.extend(divination); None }
            other => panic!("{other}"),
        };
        let enough = need.is_none_or(|n| payers.len() >= n);
        let offered = t.legal().actions.into_iter().find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell));
        assert_eq!(offered.is_some(), enough, "{} beside {}\n{}", card.name, payers.len(), t.log());
        let Some(offered) = offered else { return };

        let n = need.unwrap_or_else(|| e.of(payers.len() + 1));
        let with = payers[payers.len() - n..].to_vec();
        let with_itself: Vec<ObjectId> = payers.iter().copied().take(n.saturating_sub(1)).chain([spell]).collect();
        let mut then = t.zones();
        // Cast, and those named as it asks which: whether it did.
        let cast = |t: &mut Table, these: &[ObjectId]| {
            let mut asked = false;
            t.act(who, &offered);
            while t.state.awaiting_action.is_some() {
                if let ResolutionChoiceKind::ChooseExileFromGraveyard { options, .. } = t.prompt().1 {
                    assert_eq!(options, payers, "{}", card.name);
                    asked = true;
                    t.answer(ResolvedChoice::ChosenExileSet(these.to_vec()));
                } else { t.answer_somehow(); }
            }
            asked
        };
        if !payers.is_empty() {
            let before = whole(&t.state);
            assert!(cast(&mut t, &with_itself));
            unchanged(&whole(&t.state), &before, &format_args!("{} exiling {with_itself:?}", card.name));
        }
        assert_eq!(cast(&mut t, &with), !payers.is_empty());
        then.graveyard[at(who)].retain(|c| *c != spell && !with.contains(c));
        then.exile.extend(with);
        then.stack.push(spell);
        assert_eq!(t.zones(), then, "{}\n{}", card.name, t.log());
    });
}

/// What a spell may name as a target, by the words of its text.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Names {
    ASpell, APlayer,
    /// On the battlefield.
    APermanent, ALand, ACreature, ACreatureYouControl, ACreatureYouDont,
    /// In your graveyard.
    YourCreatureCard, YourZombieCard,
    /// In any, or in that of the player it names first.
    ACardInAGraveyard, ACardInTheirs,
    YourExiledCardWithFlashback,
}

/// The spells of the pool whose targets are not one permanent, or one
/// permanent or player (those are [`aim_of`]'s), and each number of targets
/// they may be cast with: "up to" is each number up to that, and "Choose one"
/// each of the modes.
const OTHER_AIMS: &[(&str, &[&[Names]])] = {
    use Names::*;
    const UP_TO_TWO: &[&[Names]] = &[&[], &[ACreature], &[ACreature, ACreature]];
    const CURSE: &[&[Names]] = &[&[APlayer]];
    &[
        ("Counterspell", &[&[ASpell]]),
        ("Curse of Death's Hold", CURSE), ("Curse of Oblivion", CURSE), ("Curse of Stalked Prey", CURSE), ("Curse of the Bloody Tome", CURSE),
        ("Curse of the Nightly Hunt", CURSE), ("Curse of the Pierced Heart", CURSE),
        ("Dissipate", &[&[ASpell]]),
        ("Feeling of Dread", UP_TO_TWO),
        ("Frightful Delusion", &[&[ASpell]]),
        ("Ghoulcaller's Chant", &[&[YourCreatureCard], &[YourZombieCard, YourZombieCard]]),
        ("Into the Maw of Hell", &[&[ALand, ACreature]]),
        ("Lost in the Mist", &[&[ASpell, APermanent]]),
        ("Memory's Journey", &[&[APlayer], &[APlayer, ACardInTheirs], &[APlayer, ACardInTheirs, ACardInTheirs], &[APlayer, ACardInTheirs, ACardInTheirs, ACardInTheirs]]),
        ("Nightbird's Clutches", UP_TO_TWO),
        ("Prey Upon", &[&[ACreatureYouControl, ACreatureYouDont]]),
        ("Purify the Grave", &[&[ACardInAGraveyard]]),
        ("Runic Repetition", &[&[YourExiledCardWithFlashback]]),
        ("Travel Preparations", UP_TO_TWO),
        ("Unburial Rites", &[&[YourCreatureCard]]),
    ]
};

impl Names {
    /// Whether `you` may name this there, `first` being the first target. The
    /// spell being cast is on the stack by then (CR 601.2a), and is no target
    /// of itself (115.5).
    fn is(self, t: &Table, cards: &[Printed], you: PlayerId, spell: ObjectId, first: &Target, it: &Target) -> bool {
        let id = match it {
            Target::Player(_) => return self == Names::APlayer,
            Target::Object(id) => *id,
            Target::Illegal => return false,
        };
        if id == spell { return false; }
        let o = t.state.get_object(id).unwrap();
        let card = cards.iter().find(|c| c.name == o.name).unwrap();
        let on = o.zone == Zone::Battlefield;
        // Invisible Stalker has hexproof (702.11b).
        let creature = on && card.is("Creature") && !(o.name == "Invisible Stalker" && o.controller != you);
        let yours = o.zone == Zone::Graveyard && o.owner == you;
        match self {
            Names::APlayer => false,
            Names::ASpell => o.zone == Zone::Stack,
            Names::APermanent => on && !(o.name == "Invisible Stalker" && o.controller != you),
            Names::ALand => on && card.is("Land"),
            Names::ACreature => creature,
            Names::ACreatureYouControl => creature && o.controller == you,
            Names::ACreatureYouDont => creature && o.controller != you,
            Names::YourCreatureCard => yours && card.is("Creature"),
            Names::YourZombieCard => yours && card.subtypes.iter().any(|s| s == "Zombie"),
            Names::ACardInAGraveyard => o.zone == Zone::Graveyard,
            Names::ACardInTheirs => o.zone == Zone::Graveyard && *first == Target::Player(o.owner),
            Names::YourExiledCardWithFlashback => o.zone == Zone::Exile && o.owner == you && card.flashback().is_some(),
        }
    }
}

/// `who` casts `spell` at these targets in this order: named as it is cast,
/// or some of them so and the rest as the engine asks for them, one for the
/// first "target" of its text if there are `two` of the word. It is on the
/// stack then with those targets, or the game is as it was, and `false`.
fn cast_at(t: &Table, offered: &[Action], who: PlayerId, spell: ObjectId, targets: &[Target], two: bool, before: &str) -> bool {
    let mut cast = false;
    for (action, named) in offered.iter().filter_map(|a| match a {
        Action::CastSpell { object_id, targets: named, .. } if *object_id == spell && targets.starts_with(named) => Some((a, named)),
        _ => None,
    }) {
        let mut now = t.clone();
        now.act(who, action);
        // Those it is offered at and no more: another cast than this one.
        if now.state.awaiting_action.is_none() && named.len() < targets.len() { continue; }
        let mut left = &targets[named.len()..];
        let mut asked = false;
        while now.state.awaiting_action.is_some() {
            asked = true;
            let (of, kind) = now.prompt();
            assert_eq!(of, who);
            now.answer(match kind {
                ResolutionChoiceKind::ChooseTargetSet { .. } => {
                    let (these, after) = left.split_at(if two && left.len() == targets.len() { left.len().min(1) } else { left.len() });
                    left = after;
                    ResolvedChoice::ChosenTargetSet(these.to_vec())
                }
                other => panic!("{other:?} is asked of {targets:?}"),
            });
        }
        if now.zone(spell) == Some(Zone::Stack) {
            assert_eq!((now.stack().last(), &now.state.get_object(spell).unwrap().targets[..], left), (Some(&On::Spell(spell)), targets, &[][..]), "{}", now.log());
            cast = true;
        } else {
            // What is offered with all its targets named is a cast.
            assert!(asked, "offered at {targets:?}, and is not cast\n{}", now.log());
            assert_eq!(now.holder(), who);
            unchanged(&whole(&now.state), before, &format_args!("proposed at {targets:?}"));
        }
    }
    cast
}

/// CR 601.2c: "The player announces their choice of an appropriate object or
/// player for each target the spell requires." "Once the number of targets
/// the spell has is determined, that number doesn't change". 115.3: "The same
/// target can't be chosen multiple times for any one instance of the word
/// 'target'". 115.5: "A spell or ability on the stack is an illegal target
/// for itself." 601.2e: proposed otherwise, "the game returns to the moment
/// before the casting of that spell was proposed".
#[test]
fn every_spell_of_other_targets_is_cast_at_what_its_text_names_and_at_nothing_else() {
    let cards = printed();
    let others: Vec<&str> = cards.iter().filter(|c| c.subtypes.iter().any(|s| s == "Aura") || (c.is("Instant") || c.is("Sorcery")) && c.lines.iter().any(|l| l.contains("target")))
        .filter(|c| aim_of(c).is_none()).map(|c| &c.name[..]).collect();
    assert_eq!(others, OTHER_AIMS.iter().map(|a| a.0).collect::<Vec<_>>(), "each such spell of the pool");
    every("each spell of the pool with a target that is a spell or a card in a graveyard or in exile, with a player alone for its target, with two \
           targets or with up to two or three, cast by either player from the hand, and for its flashback cost if it has one; at a list of \
           what its text names, for each number of targets and each player it may name, and at each list with one of those left out or named \
           twice, or with, in the place of one or after them all, any one of: an object of each name in each zone of each player, the \
           spell itself, a player", |e| {
        let (name, modes) = e.one(OTHER_AIMS);
        let card = cards.iter().find(|c| c.name == name).unwrap();
        let who = e.one(&[P0, P1]);
        let foe = other(who);
        let back = card.flashback().is_some() && e.yes();
        let mut t = board_for_any_card(Step::PrecombatMain, who);
        for p in [P0, P1] {
            t.put("Invisible Stalker", p);
            for gone in ["Grizzly Bears", "Geistflame"] {
                let gone = t.graveyard(gone, p);
                t.state.move_object(gone, Zone::Exile, reg());
            }
        }
        let spell = if back { t.graveyard(name, who) } else { t.hand(name, who) };
        t.start();
        if modes[0].contains(&Names::ASpell) { t.play(foe, "Think Twice", &[]); }
        t.rich();
        t.give_priority(who);

        let mut seen = BTreeSet::new();
        let mut there: Vec<Target> = t.state.objects_in_id_order().iter()
            .filter(|o| o.id == spell || seen.insert((o.name.clone(), format!("{:?}", o.zone), o.controller.0))).map(|o| obj(o.id)).collect();
        // A second of a name, where there is one.
        let second: Vec<Target> = t.state.objects_in_id_order().iter().map(|o| obj(o.id)).filter(|x| !there.contains(x)).collect();
        there.extend([P0, P1].map(Target::Player));
        let is = |names: Names, first: &Target, it: &Target| names.is(&t, &cards, who, spell, first, it);
        let may = |list: &[Target]| modes.iter().any(|m| m.len() == list.len() && m.iter().zip(list).all(|(&n, it)| is(n, &list[0], it)))
            && (0..list.len()).all(|i| !list[..i].contains(&list[i]));

        // The lists that are right, and all that differ from one in one place.
        let mut lists: Vec<Vec<Target>> = vec![vec![]];
        for mode in modes {
            for first in [who, foe].map(Target::Player) {
                let mut right: Vec<Target> = Vec::new();
                for &names in *mode {
                    let first = right.first().unwrap_or(&first).clone();
                    let next = there.iter().chain(&second).find(|x| !right.contains(x) && if names == Names::APlayer { **x == first } else { is(names, &first, x) }).unwrap();
                    right.push(next.clone());
                }
                assert!(may(&right));
                for i in 0..right.len() {
                    let but = |x: Option<&Target>| [&right[..i], x.map_or(&[][..], std::slice::from_ref), &right[i + 1..]].concat();
                    lists.push(but(None));
                    lists.extend(there.iter().map(|x| but(Some(x))));
                    lists.push([&right[..], &right[i..=i]].concat());
                }
                lists.extend(there.iter().map(|x| [&right[..], std::slice::from_ref(x)].concat()));
                if !matches!(mode.first(), Some(Names::APlayer)) { break; }
            }
        }
        let mut each = BTreeSet::new();
        lists.retain(|l| each.insert(format!("{l:?}")));
        let before = whole(&t.state);
        let two = matches!(modes, [[one, other]] if one != other);
        let legal = t.legal();
        let mut cast = 0;
        for list in &lists {
            let ought = may(list);
            assert_eq!(cast_at(&t, &legal.actions, who, spell, list, two, &before), ought, "{name} at {list:?}\n{}", t.log());
            cast += usize::from(ought);
        }
        assert!(cast > 0 && lists.len() > 40 + cast, "{name}: {cast} of {}", lists.len());
        // Named outright, one after the other.
        let wrong: Vec<Action> = lists.iter().filter(|l| !may(l)).filter_map(|l| {
            let mut a = legal.actions.iter().cloned().find(|a| matches!(a, Action::CastSpell { object_id, .. } if *object_id == spell))?;
            let Action::CastSpell { targets, .. } = &mut a else { unreachable!() };
            // One that is offered so is asked for the rest: above.
            targets.clone_from(l);
            (!legal.permits(&a)).then_some(a)
        }).collect();
        refused(&mut t, who, &wrong);
    });
}

/// CR 601.2e again, of when it is proposed: 117.1a, "A player may cast an
/// instant spell any time they have priority. A player may cast a noninstant
/// spell during their main phase any time they have priority and the stack is
/// empty."
#[test]
fn every_cast_proposed_at_a_wrong_time_leaves_the_game_as_it_was() {
    proposed_and_cast("each nonland card of the pool that is neither an instant nor has flash, in the hand of either player with all the mana \
           there is, proposed in their main phase with a spell of theirs on the stack, in the other player's main phase, and in their own \
           upkeep step, beginning of combat and end step; each time then as the rules allow it", |card| {
        if card.at_instant_speed() { return vec![]; }
        vec![Wrong::OverASpell, Wrong::TheirTurn, Wrong::In(Step::Upkeep), Wrong::In(Step::BeginCombat), Wrong::In(Step::EndStep)]
    });
}

// ---------------------------------------------------------------------------
// Activated abilities: 405.4, 602.2a; mana abilities: 605.2
// ---------------------------------------------------------------------------

/// A line of a card's text that is an activated ability, "[Cost]: [Effect.]"
/// (CR 602.1), quoted where the card gives it to another object or to itself,
/// and "Equip [cost]" (702.6a).
struct Activated { line: String, quoted: bool, cost: String, effect: String }

fn activated(line: &str) -> Option<Activated> {
    let quoted = line.split('"').nth(1);
    let said = quoted.unwrap_or(line);
    let (cost, effect) = match said.strip_prefix("Equip ") {
        Some(cost) => (cost, "Attach to target creature you control."),
        None => said.strip_prefix("Morbid — ").unwrap_or(said).split_once(": ")?,
    };
    Some(Activated { line: line.to_string(), quoted: quoted.is_some(), cost: cost.to_string(), effect: effect.to_string() })
}

/// CR 605.1a: a mana ability "could add mana to a player's mana pool when it
/// resolves", "and its cost and effect don't move any card to or from a
/// library." None of the pool has a target or is a loyalty ability.
fn makes_mana(a: &Activated) -> bool {
    a.effect.starts_with("Add ") && !a.cost.contains("Mill")
}

/// CR 602.2a: "That ability is created on the stack as an object that's not a
/// card. It becomes the topmost object on the stack. It has the text of the
/// ability that created it, and no other characteristics. Its controller is
/// the player who activated the ability. The ability remains on the stack
/// until it's countered, it resolves, or an effect moves it elsewhere." 405.4
/// says the same of every one of them on the stack.
#[test]
fn every_activated_ability_is_no_card_on_top_of_the_stack_and_its_activators_until_it_resolves() {
    // Each face with such an ability, those it has itself apart from the one
    // in quotes, and how many there are.
    let mut having: Vec<(String, bool, Printed, bool, Vec<Activated>)> = Vec::new();
    let faces = printed().into_iter().map(|c| (c.name.clone(), false, c)).chain(printed_backs().into_iter().map(|(front, b)| (front, true, b)));
    for (front, back, face) in faces {
        for quoted in [false, true] {
            let lines: Vec<Activated> = face.lines.iter().filter_map(|l| activated(l)).filter(|a| a.quoted == quoted && !makes_mana(a)).collect();
            if !lines.is_empty() { having.push((front.clone(), back, face.clone(), quoted, lines)); }
        }
    }
    let boards = [P0, P1].map(|active| { let mut t = board_for_any_card(Step::PrecombatMain, active); t.start(); t });
    let all: usize = having.iter().map(|h| h.4.len()).sum();
    every(&format!("each of the {all} activated abilities the cards of the pool print that is no mana ability, on either face, those an Aura, an \
           Equipment or a copy effect gives and loyalty abilities among them, activated by either player, of a permanent of their own or one of the other \
           player's that they have taken, in their main phase, and, if it is not for a sorcery's time only, in the other player's too, then \
           on top of a Think Twice; a Think Twice of the other player's cast and \
           resolved over it before it resolves"), |e| {
        let (front, back, face, quoted, lines) = &having[e.of(having.len())];
        let nth = e.of(lines.len());
        let line = &lines[nth];
        let who = e.one(&[P0, P1]);
        let slow = face.is("Planeswalker") || line.line.starts_with("Equip ") || line.line.contains("only as a sorcery");
        let active = if slow { who } else { e.one(&[who, other(who)]) };
        let mut t = boards[at(active)].clone();
        // What the costs and the conditions of some ask for: a card in hand,
        // five Vampires, counters.
        t.hand("Forest", who);
        for _ in 0..4 { t.put("Vampire Interloper", who); }
        let source = if *quoted {
            let bears = t.put("Grizzly Bears", who);
            if face.is("Creature") { enters_as_copy_of(&mut t.state, reg(), front, who, Some(bears)) } else { t.put_on(front, who, bears); bears }
        } else { t.put(front, who) };
        if *back { mtg_engine::cards::helpers::apply_transform(&mut t.state, source, reg()); }
        // One the other player owns, and `who` has long since taken.
        if e.yes() { t.with(source, |o| { o.owner = other(who); }); }
        if face.is("Planeswalker") { set_loyalty(&mut t.state, source, 9); }
        if front.starts_with("Mikaeus") { t.state.add_counters(source, CounterType::PlusOnePlusOne, 2); }
        if front.starts_with("Grimoire") { t.state.add_counters(source, CounterType::Study, 3); }
        t.start();
        t.state.creature_died_this_turn = true;
        if !slow { t.play(who, "Think Twice", &[]); }
        let below = t.stack();
        t.rich();
        t.give_priority(who);
        // The abilities of the source, in the order they are printed: one is
        // offered for each line.
        let which = |a: &Action| match a {
            Action::ActivateAbility { object_id, ability_index, .. } | Action::ActivateLoyaltyAbility { object_id, ability_index, .. } if *object_id == source => Some(*ability_index),
            _ => None,
        };
        let mut there: BTreeSet<usize> = t.legal().actions.iter().filter_map(which).collect();
        // One ability, offered once for each creature card it can exile.
        if front == "Back from the Brink" { assert_eq!(there.len(), 3); there = there.into_iter().take(1).collect(); }
        assert_eq!(there.len(), lines.len(), "{} has {:?}, offered {there:?}\n{}", face.name, lines.iter().map(|l| &l.line).collect::<Vec<_>>(), t.log());
        let index = *there.iter().nth(nth).unwrap();
        t.act_on(who, &line.line, |a| which(a) == Some(index));
        t.answer_all();

        let is_there = |t: &Table| {
            assert_eq!(t.stack(), [&below[..], &[On::Ability(source)]].concat(), "{} on top\n{}", line.line, t.log());
            let row = t.rows().remove(0);
            assert_eq!((row.source_id, row.controller, row.resolving), (Some(source), who, false), "{}", line.line);
            // The text of the ability, and no other characteristics.
            assert!(lines_of(&row.oracle_text).contains(&line.line), "{}: {}", line.line, row.oracle_text);
            assert!(row.cost.is_none() && row.supertypes.is_empty() && row.card_types.is_empty() && row.power.is_none() && row.toughness.is_none(), "{row:?}");
            assert_eq!(t.counterable(other(who)), spells(&below), "no spell to counter");
        };
        is_there(&t);
        t.respond(other(who));
        is_there(&t);
        t.pass();
        t.pass();
        t.answer_all();
        assert_eq!((t.stack().len(), &t.stack()[..below.len().min(t.stack().len())]), (t.stack().len().max(below.len()), &below[..]), "and nothing under it\n{}", t.log());
        assert!(!t.stack()[below.len()..].contains(&On::Ability(source)), "{} has resolved\n{}", line.line, t.log());
    });
}

/// What "Add ..." adds: one of these, a kind of mana and how much.
fn outputs(effect: &str) -> Vec<(ManaType, u32)> {
    let said = effect.strip_prefix("Add ").unwrap();
    if said.starts_with("one mana of any color") { return ALL_MANA[..5].iter().map(|&m| (m, 1)).collect(); }
    let said = said.split('.').next().unwrap();
    said.split(" or ").flat_map(|s| s.split(", ")).filter(|s| !s.is_empty()).map(|s| {
        let symbols: Vec<&str> = s.split(['{', '}']).filter(|x| !x.is_empty()).collect();
        assert!(symbols.iter().all(|x| x == &symbols[0]), "{effect}");
        (ALL_MANA[["W", "U", "B", "R", "G", "C"].iter().position(|x| x == &symbols[0]).unwrap_or_else(|| panic!("{effect}"))], u32::try_from(symbols.len()).unwrap())
    }).collect()
}

/// CR 605.2: "A mana ability remains a mana ability even if the game state
/// doesn't allow it to produce mana." So, whatever the state, it is listed as
/// one, is never offered or taken as an ability that would use the stack
/// (605.3b), and only cannot be activated while its cost cannot be paid. 605.3b
/// where it can: the mana is there at once, and the player has priority still.
#[test]
fn every_mana_ability_is_one_whether_or_not_it_can_be_activated() {
    // Each permanent of the pool with such an ability, and those. A basic
    // land has the one of its subtype (305.6).
    let basic = [("Plains", ManaType::White), ("Island", ManaType::Blue), ("Swamp", ManaType::Black), ("Mountain", ManaType::Red), ("Forest", ManaType::Green)];
    let mut having: Vec<(Printed, Vec<(String, ManaType, u32)>)> = Vec::new();
    for card in printed() {
        let mut abilities: Vec<(String, ManaType, u32)> = card.lines.iter().filter_map(|l| activated(l)).filter(makes_mana)
            .flat_map(|a| outputs(&a.effect).into_iter().map(move |(m, n)| (a.cost.clone(), m, n))).collect();
        abilities.extend(basic.iter().filter(|(name, _)| card.name == *name).map(|&(_, m)| ("{T}".to_string(), m, 1)));
        if !abilities.is_empty() { having.push((card, abilities)); }
    }
    every(&format!("each of the {} permanents of the pool with a mana ability, of either player's in either player's turn, tapped or not, new this \
           turn or not, with a mana floating or none; with nothing on the stack or a spell of either \
           player's; each of its mana abilities proposed", having.len()), |e| {
        let (card, abilities) = &having[e.of(having.len())];
        let (who, active) = (e.one(&[P0, P1]), e.one(&[P0, P1]));
        let (tapped, new, floating) = (e.yes(), e.yes(), e.yes());
        let over = e.one(&[None, Some(P0), Some(P1)]);
        let mut t = Table::new(Step::PrecombatMain, active);
        let source = t.put(&card.name, who);
        t.with(source, |o| { o.tapped = tapped; o.summoning_sick = new; });
        for p in [P0, P1] { t.library("Kindercatch", p, 1); }
        // Something to do with priority but tap for mana: who has nothing
        // else is offered the pass alone, which changes no game.
        t.put("Ghost Quarter", who);
        t.start();
        if let Some(p) = over { t.play(p, "Lightning Bolt", &[Target::Player(other(p))]); }
        for p in [P0, P1] { t.mana(p, &[(ManaType::Colorless, u32::from(floating && p == who))]); }
        t.give_priority(who);

        let row = GameView::for_player(&t.state, who, reg()).battlefield.into_iter().find(|p| p.object_id == source).unwrap();
        let symbol = |m: ManaType, n: u32| format!("{{{}}}", ["W", "U", "B", "R", "G", "C"][ALL_MANA.iter().position(|x| *x == m).unwrap()]).repeat(n as usize);
        // A cost besides {T} is said before the mana.
        let said: Vec<String> = row.mana_abilities.iter().map(|(_, d)| d.rsplit(": ").next().unwrap().to_string()).collect();
        let printed: Vec<String> = abilities.iter().map(|(_, m, n)| format!("Add {}", symbol(*m, *n))).collect();
        assert_eq!(said, printed, "{}: listed whatever its state", card.name);
        let nth = e.of(abilities.len());
        let (cost, kind, amount) = &abilities[nth];
        let action = Action::ActivateManaAbility { object_id: source, ability_index: row.mana_abilities[nth].0 };
        // Each cost of the pool's mana abilities (302.6 for the {T} of a
        // creature that is new).
        let can = cost.split(", ").all(|part| match part {
            "{T}" => !tapped && !(new && card.is("Creature")),
            "{1}" => floating,
            _ => panic!("{cost}"),
        });
        let legal = t.legal();
        assert_eq!(legal.permits(&action), can, "{}: {cost}", card.name);
        assert_eq!(legal.actions.iter().any(|a| matches!(a, Action::ActivateAbility { object_id, .. } | Action::ActivateLoyaltyAbility { object_id, .. } if *object_id == source)),
            card.lines.iter().filter_map(|l| activated(l)).any(|a| !a.effect.starts_with("Add ") && a.cost == "{T}, Sacrifice this land") && !tapped,
            "{}: as no other ability", card.name);
        let stack = t.stack();
        if !can { return refused(&mut t, who, &[action]); }
        let mut pool = t.pool(who);
        let zones = t.zones();
        t.act(who, &action);
        if cost.contains("{1}") { pool.clear(); }
        *pool.entry(*kind).or_default() += amount;
        assert_eq!((t.pool(who), t.stack(), t.holder()), (pool, stack, who), "{}: {cost}\n{}", card.name, t.log());
        assert!(t.state.get_object(source).unwrap().tapped);
        assert_eq!(t.zones(), zones);
    });
}
