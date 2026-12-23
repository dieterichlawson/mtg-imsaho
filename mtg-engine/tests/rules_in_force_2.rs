//! More rules that a reading of the whole Comprehensive Rules in force
//! (effective November 6, 2026) found the engine not to follow, as in
//! `rules_in_force_1.rs`: each played through the engine's own game loop,
//! from a script of what the players do, and asserting what the rule wants.
//! The `control_` tests show that the setup itself plays correctly.

mod common;

use common::*;
use mtg_engine::actions::{Action, CombatPrompt, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::engine::{self, Decklist, GameConfig, LegalActions};
use mtg_engine::state::{AwaitingAction, ResolutionChoiceKind};
use mtg_engine::types::*;
use std::collections::VecDeque;

/// One thing a player does, in the order the test lists them.
enum Do {
    /// Cast a spell at these targets, sacrificing if its cost says so.
    Cast(ObjectId, Vec<Target>, Option<ObjectId>),
    /// Activate a permanent's ability (its index), at these targets, sacrificing.
    Activate(ObjectId, usize, Vec<Target>, Option<ObjectId>),
    /// Answer the question asked.
    Answer(ResolvedChoice),
    /// Attack: these at the player, these at a planeswalker.
    Attack(Vec<ObjectId>, Vec<(ObjectId, ObjectId)>),
    /// Block: (blocker, attacker).
    Block(Vec<(ObjectId, ObjectId)>),
    /// Pay everything offered into X.
    FundMax,
    /// Both players pass until this is so.
    Until(Box<dyn Fn(&GameState) -> bool>),
}
use Do::*;

fn obj(id: ObjectId) -> Target { Target::Object(id) }
fn pick(t: Target) -> Do { Answer(ResolvedChoice::ChosenTarget(Some(t))) }
fn until(f: impl Fn(&GameState) -> bool + 'static) -> Do { Until(Box::new(f)) }

/// Whether the stack is empty and nothing is being asked.
fn settled(s: &GameState) -> bool { s.stack.is_empty() && s.awaiting_action.is_none() }

/// Play `script` through the engine's own loop: each entry is played by its
/// player when the loop next asks them and the entry fits what is asked, and
/// until then they pass. Afterwards both pass until `stop`.
///
/// A question the script does not answer: triggers go on the stack front
/// first, a target that may be the opponent is the opponent, a "you may" is
/// declined, and anything else fails the test, naming the question.
fn play(state: &mut GameState, reg: &CardRegistry, script: Vec<(PlayerId, Do)>, stop: impl Fn(&GameState) -> bool) {
    state.forget_events();
    state.observe_every_submit = true;
    let mut script: VecDeque<(PlayerId, Do)> = script.into();
    let mut asked = 0;
    let mut done = false;
    engine::resume_game_loop(state, reg, |s: &GameState, p: PlayerId, legal: &LegalActions| {
        asked += 1;
        assert!(asked < 3000, "the game does not get there; {} entries left at {:?}", script.len(), s.step);
        while let Some((_, Until(f))) = script.front() {
            if f(s) { script.pop_front(); } else { break; }
        }
        if script.is_empty() && stop(s) {
            done = true;
            return Action::AbandonGame;
        }
        let mine = script.front().is_some_and(|(q, _)| *q == p);
        let rows = || legal.actions.iter().chain(&legal.mana_ability_copies);
        if let Some(prompt) = &legal.combat_prompt {
            let play = match (prompt, script.front()) {
                (CombatPrompt::ChooseAttackers { .. }, Some((_, Attack(a, w)))) if mine =>
                    Some(Action::DeclareAttackers {
                        attackers: a.iter().map(|&x| (x, s.opponent(p))).collect(),
                        planeswalker_attacks: w.clone(),
                    }),
                (CombatPrompt::ChooseBlockers { .. }, Some((_, Block(b)))) if mine =>
                    Some(Action::DeclareBlockers { assignments: b.clone() }),
                _ => None,
            };
            if let Some(a) = play {
                script.pop_front();
                return a;
            }
            return match prompt {
                CombatPrompt::ChooseAttackers { .. } =>
                    Action::DeclareAttackers { attackers: vec![], planeswalker_attacks: vec![] },
                CombatPrompt::ChooseBlockers { .. } => Action::DeclareBlockers { assignments: vec![] },
            };
        }
        if let Some(set) = &legal.set_prompt {
            return Action::DiscardCards { cards: set.options.iter().copied().take(set.min).collect() };
        }
        if s.awaiting_action.is_some() {
            if mine {
                match script.front() {
                    Some((_, Answer(choice))) => {
                        let choice = choice.clone();
                        script.pop_front();
                        return Action::ResolveChoice { choice };
                    }
                    Some((_, FundMax)) => {
                        let Some(ResolutionChoiceKind::ChooseXFunding { options, .. }) = &legal.resolution_prompt
                        else { panic!("no X asked: {:?}", s.awaiting_action) };
                        let mut response = mtg_engine::funding::FundingResponse::default();
                        for (mt, amt) in &options.pool { response.pool.insert(*mt, *amt); }
                        for g in &options.groups { response.taps.insert(g.name.clone(), g.max_contribution()); }
                        script.pop_front();
                        return Action::ResolveChoice { choice: ResolvedChoice::XFunding(response) };
                    }
                    _ => {}
                }
            }
            return Action::ResolveChoice { choice: match &legal.resolution_prompt {
                Some(ResolutionChoiceKind::ChooseTriggerOrder { options, .. }) =>
                    ResolvedChoice::ChosenIndex(0, options[0].clone()),
                Some(ResolutionChoiceKind::PayOrNot { .. }) => ResolvedChoice::PayDecision(false),
                Some(ResolutionChoiceKind::YesNo { .. }) => ResolvedChoice::YesNoDecision(false),
                Some(ResolutionChoiceKind::ChooseTarget { options, .. })
                    if options.contains(&Target::Player(s.opponent(p))) =>
                    ResolvedChoice::ChosenTarget(Some(Target::Player(s.opponent(p)))),
                other => panic!("p{} is asked what the script does not answer: {other:?}", p.0),
            } };
        }
        if mine {
            let row = match script.front() {
                Some((_, Cast(id, targets, sac))) => Some(rows().find(|a| matches!(a,
                    Action::CastSpell { object_id, targets: t, sacrifice, .. }
                    if object_id == id && t == targets && sacrifice == sac)).cloned()
                    .unwrap_or_else(|| panic!("p{} is not offered {} at {targets:?}: {:?}",
                        p.0, s.obj_name(*id), legal.actions))),
                Some((_, Activate(id, index, targets, sac))) => Some(rows().find(|a| matches!(a,
                    Action::ActivateAbility { object_id, ability_index, targets: t, sacrifice, .. }
                    if object_id == id && ability_index == index && t == targets && sacrifice == sac)).cloned()
                    .unwrap_or_else(|| panic!("p{} is not offered {}'s ability {index} at {targets:?}: {:?}",
                        p.0, s.obj_name(*id), legal.actions))),
                _ => None,
            };
            if let Some(a) = row {
                script.pop_front();
                return a;
            }
        }
        Action::PassPriority
    });
    assert!(done, "the game ended with {} entries left unplayed", script.len());
}

/// A game in `active`'s first main phase, each player with lands of every
/// colour to pay with and a library of Forests to draw from.
fn board(reg: &CardRegistry, active: PlayerId) -> GameState {
    let mut state = game_at_step(Step::PrecombatMain, active);
    for p in [P0, P1] {
        for land in ["Plains", "Island", "Swamp", "Mountain", "Forest"] {
            for _ in 0..5 { named_permanent(&mut state, reg, land, p); }
        }
        stock_library(&mut state, reg, p, 10);
    }
    state
}

fn zone(s: &GameState, id: ObjectId) -> Option<Zone> { s.get_object(id).map(|o| o.zone) }
fn life(s: &GameState, p: PlayerId) -> i32 { s.get_player(p).life }
fn log(s: &GameState) -> String {
    s.game_log.iter().map(|e| e.message.clone()).collect::<Vec<_>>().join("\n")
}

/// Grimoire of the Dead with three study counters under `p`, ready to use.
fn grimoire(state: &mut GameState, reg: &CardRegistry, p: PlayerId) -> ObjectId {
    let g = named_permanent(state, reg, "Grimoire of the Dead", p);
    state.add_counters(g, CounterType::Study, 3);
    g
}

// ---------------------------------------------------------------- 109.4b

/// CR 109.4b: P1's Monk enters under P0 and dies in the first state-based
/// check. Its enters ability is P0's, so P1 gets no Spirits.
#[test]
fn an_enters_ability_is_controlled_by_the_player_it_entered_under() {
    let reg = registry();
    let mut s = board(&reg, P0);
    attach_curse_to_player(&mut s, &reg, "Curse of Death's Hold", P1, P0);
    let book = grimoire(&mut s, &reg, P0);
    let monk = named_card_in_graveyard(&mut s, &reg, "Geist-Honored Monk", P1);
    play(&mut s, &reg, vec![(P0, Activate(book, 1, vec![], None))], settled);
    assert_eq!(zone(&s, monk), Some(Zone::Graveyard), "set up: the Monk died");
    assert!(log(&s).contains("p0 created 2"), "the Spirits are created under p0 (CR 109.4b):\n{}", log(&s));
    assert_eq!(count_tokens_named_by(&s, "Spirit Token", P1), 0, "p1 gets no Spirits");
}

/// CR 603.2, 603.6a: a creature that entered under P0 sets off P0's Mentor
/// of the Meek, though it is back in P1's graveyard by the time triggers are
/// put on the stack.
#[test]
fn a_creature_that_entered_under_you_and_died_at_once_still_entered_under_you() {
    let reg = registry();
    let mentor_asks = |card: &str| {
        let mut s = board(&reg, P0);
        named_permanent(&mut s, &reg, "Mentor of the Meek", P0);
        let book = grimoire(&mut s, &reg, P0);
        named_card_in_graveyard(&mut s, &reg, card, P1);
        play(&mut s, &reg, vec![(P0, Activate(book, 1, vec![], None)), (P0, until(|s| s.stack.is_empty() || log(s).contains("returned")))],
            |s| s.awaiting_action.is_some() || s.stack.is_empty());
        s.awaiting_action.is_some()
    };
    assert!(mentor_asks("Grizzly Bears"), "control: a Grizzly Bears that stays sets the Mentor off");
    assert!(mentor_asks("Boneyard Wurm"), "the Wurm, 0/0 and dead at once, entered under p0 all the same");
}

// ------------------------------------------------- 603.10a: copies, tokens

/// CR 603.10a: an Evil Twin that was a copy of Fiend Hunter leaves; the
/// copied "when this creature leaves the battlefield" ability triggers.
#[test]
fn a_copys_leaves_the_battlefield_ability_triggers() {
    let reg = registry();
    let mut s = board(&reg, P1);
    let hunter = named_permanent(&mut s, &reg, "Fiend Hunter", P0);
    let bears = named_permanent(&mut s, &reg, "Grizzly Bears", P0);
    let twin = spell_in_hand(&mut s, &reg, "Evil Twin", P1);
    let blade = spell_in_hand(&mut s, &reg, "Doom Blade", P0);
    play(&mut s, &reg, vec![
        (P1, Cast(twin, vec![], None)),
        (P1, pick(obj(hunter))),  // enters as a copy of Fiend Hunter
        (P1, pick(obj(bears))),   // its enters ability targets the Bears
        (P1, pick(obj(bears))),   // and does exile them
        (P0, until(move |s| zone(s, bears) == Some(Zone::Exile))),
        (P0, Cast(blade, vec![obj(twin)], None)),
    ], settled);
    assert_eq!(zone(&s, twin), Some(Zone::Graveyard), "set up: the Twin died");
    assert_eq!(zone(&s, bears), Some(Zone::Battlefield), "the Bears return (CR 603.10a):\n{}", log(&s));
}

/// The same of a real Fiend Hunter: the setup above plays right.
#[test]
fn control_a_fiend_hunter_gives_back_what_it_exiled() {
    let reg = registry();
    let mut s = board(&reg, P1);
    let bears = named_permanent(&mut s, &reg, "Grizzly Bears", P0);
    let hunter = spell_in_hand(&mut s, &reg, "Fiend Hunter", P1);
    let blade = spell_in_hand(&mut s, &reg, "Doom Blade", P0);
    play(&mut s, &reg, vec![
        (P1, Cast(hunter, vec![], None)),
        (P1, pick(obj(bears))),   // the only legal target is taken unasked
        (P0, until(move |s| zone(s, bears) == Some(Zone::Exile))),
        (P0, Cast(blade, vec![obj(hunter)], None)),
    ], settled);
    assert_eq!(zone(&s, bears), Some(Zone::Battlefield), "{}", log(&s));
}

/// CR 603.10a, 111.7 ("applicable triggered abilities will trigger before
/// the token ceases to exist"): a token copy of Fiend Hunter dies.
#[test]
fn a_tokens_leaves_the_battlefield_ability_triggers() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let hunter = named_permanent(&mut s, &reg, "Fiend Hunter", P0);
    let corpse = named_permanent(&mut s, &reg, "Walking Corpse", P1);
    let counterpart = spell_in_hand(&mut s, &reg, "Cackling Counterpart", P0);
    let volley = spell_in_hand(&mut s, &reg, "Brimstone Volley", P1);
    play(&mut s, &reg, vec![
        (P0, Cast(counterpart, vec![obj(hunter)], None)),
        (P0, pick(obj(corpse))),
        (P0, pick(obj(corpse))),
    ], |s| settled(s) && s.stack.is_empty());
    assert_eq!(zone(&s, corpse), Some(Zone::Exile), "set up: the Corpse is exiled");
    let token = s.objects.values().find(|o| o.is_token).expect("the token").id;
    play(&mut s, &reg, vec![(P1, Cast(volley, vec![obj(token)], None))], settled);
    assert!(s.get_object(token).is_none(), "set up: the token died and ceased to exist");
    assert_eq!(zone(&s, corpse), Some(Zone::Battlefield), "the Corpse returns:\n{}", log(&s));
}

/// P0 controls `noble` (a Falkenrath Noble, a token copy of one, or an Evil
/// Twin copy of one) and a Walking Corpse; Blasphemous Act kills both.
fn two_die_beside(noble: impl Fn(&mut GameState, &CardRegistry) -> ObjectId) -> GameState {
    let reg = registry();
    let mut s = board(&reg, P1);
    noble(&mut s, &reg);
    named_permanent(&mut s, &reg, "Walking Corpse", P0);
    let act = spell_in_hand(&mut s, &reg, "Blasphemous Act", P1);
    play(&mut s, &reg, vec![(P1, Cast(act, vec![], None))], settled);
    s
}

#[test]
fn control_a_noble_drains_for_each_creature_dying_with_it() {
    let s = two_die_beside(|s, reg| named_permanent(s, reg, "Falkenrath Noble", P0));
    assert_eq!((life(&s, P0), life(&s, P1)), (22, 18), "{}", log(&s));
}

/// CR 603.10a and Falkenrath Noble's ruling ("will trigger for each of
/// them"), of a token.
#[test]
fn a_token_noble_drains_for_each_creature_dying_with_it() {
    let s = two_die_beside(|s, reg| {
        let noble = named_permanent(s, reg, "Falkenrath Noble", P0);
        let token = s.create_token_copy(noble, P0, reg);
        s.move_object(noble, Zone::Hand, reg);
        token
    });
    assert_eq!((life(&s, P0), life(&s, P1)), (22, 18), "{}", log(&s));
}

/// The same of an Evil Twin that is a copy of a Noble.
#[test]
fn a_twin_noble_drains_for_each_creature_dying_with_it() {
    let s = two_die_beside(|s, reg| {
        let noble = named_permanent(s, reg, "Falkenrath Noble", P0);
        let twin = enters_as_copy_of(s, reg, "Evil Twin", P0, Some(noble));
        s.move_object(noble, Zone::Hand, reg);
        twin
    });
    assert_eq!((life(&s, P0), life(&s, P1)), (22, 18), "{}", log(&s));
}

/// CR 603.2: "whenever this creature deals combat damage to a player", of a
/// Twin copy of Balefire Dragon that dies in the same combat damage step.
#[test]
fn a_twins_combat_damage_ability_triggers_though_it_died_in_the_step() {
    let reg = registry();
    let burned = |twin: bool| {
        let mut s = board(&reg, P0);
        let dragon = named_permanent(&mut s, &reg, "Balefire Dragon", P0);
        let attacker = if twin {
            let t = enters_as_copy_of(&mut s, &reg, "Evil Twin", P0, Some(dragon));
            s.move_object(dragon, Zone::Hand, &reg);
            t
        } else { dragon };
        // Trample, and a deathtouch blocker: 1 to the Rats, the rest to p1.
        grant_keyword(&mut s, attacker, Keyword::Trample);
        let rats = named_permanent(&mut s, &reg, "Typhoid Rats", P1);
        grant_keyword(&mut s, rats, Keyword::Flying);
        let bystander = named_permanent(&mut s, &reg, "Walking Corpse", P1);
        play(&mut s, &reg, vec![
            (P0, Attack(vec![attacker], vec![])),
            (P1, Block(vec![(rats, attacker)])),
            (P0, Answer(ResolvedChoice::ChosenIndex(0, String::new()))),
        ], |s| settled(s) && s.step == Step::EndCombat);
        assert_eq!(zone(&s, attacker), Some(Zone::Graveyard), "set up: the attacker died");
        assert!(life(&s, P1) < 20, "set up: p1 was dealt combat damage");
        (zone(&s, bystander), log(&s))
    };
    let (there, text) = burned(false);
    assert_eq!(there, Some(Zone::Graveyard), "control: the Dragon itself burns p1's board:\n{text}");
    let (there, text) = burned(true);
    assert_eq!(there, Some(Zone::Graveyard), "and so does the Twin:\n{text}");
}

// ---------------------------------------------------------------- 608.2b

/// CR 608.2b: the Twin's last known name is the copied one, so the target
/// "with the same name as this creature" is still legal.
#[test]
fn a_twins_ability_uses_the_name_it_last_had() {
    let reg = registry();
    let destroyed = |respond: bool| {
        let mut s = board(&reg, P0);
        let bears = named_permanent(&mut s, &reg, "Grizzly Bears", P1);
        let twin = enters_as_copy_of(&mut s, &reg, "Evil Twin", P0, Some(bears));
        let bolt = spell_in_hand(&mut s, &reg, "Lightning Bolt", P1);
        let mut script = vec![(P0, Activate(twin, 0, vec![obj(bears)], None))];
        if respond { script.push((P1, Cast(bolt, vec![obj(twin)], None))); }
        play(&mut s, &reg, script, settled);
        if respond { assert_eq!(zone(&s, twin), Some(Zone::Graveyard), "set up: the Twin died"); }
        (zone(&s, bears), log(&s))
    };
    let (there, text) = destroyed(false);
    assert_eq!(there, Some(Zone::Graveyard), "control: with no response the Bears are destroyed:\n{text}");
    let (there, text) = destroyed(true);
    assert_eq!(there, Some(Zone::Graveyard), "the Twin dead, the Bears are destroyed all the same:\n{text}");
}

// ------------------------------------------------------- 702.15c: lifelink

/// CR 702.15c: Skirsdag Cultist, a Human with Butcher's Cleaver, sacrifices
/// itself to its own ability. It had lifelink as it last existed.
#[test]
fn a_source_that_left_keeps_the_lifelink_it_had() {
    let reg = registry();
    let gained = |itself: bool| {
        let mut s = board(&reg, P0);
        let cultist = named_permanent(&mut s, &reg, "Skirsdag Cultist", P0);
        let cleaver = named_permanent(&mut s, &reg, "Butcher's Cleaver", P0);
        let bears = named_permanent(&mut s, &reg, "Grizzly Bears", P0);
        play(&mut s, &reg, vec![
            (P0, Activate(cleaver, 0, vec![obj(cultist)], None)),
            (P0, until(move |s| s.get_object(cleaver).unwrap().attached_to == Some(cultist))),
            (P0, Activate(cultist, 0, vec![Target::Player(P1)], Some(if itself { cultist } else { bears }))),
        ], settled);
        assert_eq!(life(&s, P1), 18, "set up: 2 damage to p1");
        (life(&s, P0), log(&s))
    };
    let (l, text) = gained(false);
    assert_eq!(l, 22, "control: sacrificing another creature, p0 gains 2:\n{text}");
    let (l, text) = gained(true);
    assert_eq!(l, 22, "sacrificing itself, p0 gains 2 (CR 702.15c):\n{text}");
}

/// CR 702.15c: Pitchburn Devils given lifelink until end of turn dies; its
/// own ability has it deal 3 damage.
#[test]
fn a_dead_creatures_damage_has_the_lifelink_it_had() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let devils = named_permanent(&mut s, &reg, "Pitchburn Devils", P0);
    let moment = spell_in_hand(&mut s, &reg, "Moment of Heroism", P0);
    let blade = spell_in_hand(&mut s, &reg, "Doom Blade", P1);
    play(&mut s, &reg, vec![
        (P0, Cast(moment, vec![obj(devils)], None)),
        (P1, until(move |s| zone(s, moment) == Some(Zone::Graveyard))),
        (P1, Cast(blade, vec![obj(devils)], None)),
    ], settled);
    assert_eq!(life(&s, P1), 17, "set up: the Devils dealt 3 to p1:\n{}", log(&s));
    assert_eq!(life(&s, P0), 23, "p0 gains 3 (CR 702.15c):\n{}", log(&s));
}

/// CR 702.2e: the same of deathtouch. Daybreak Ranger with a Cleaver is only
/// lifelink; the pool grants deathtouch to nothing else, so a granted one.
#[test]
fn a_source_that_left_keeps_the_deathtouch_it_had() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let cultist = named_permanent(&mut s, &reg, "Skirsdag Cultist", P0);
    grant_keyword(&mut s, cultist, Keyword::Deathtouch);
    let big = named_permanent(&mut s, &reg, "Grizzled Outcasts", P1);
    play(&mut s, &reg, vec![(P0, Activate(cultist, 0, vec![obj(big)], Some(cultist)))], settled);
    assert_eq!(zone(&s, big), Some(Zone::Graveyard), "2 deathtouch damage to a 4/4 (CR 702.2e):\n{}", log(&s));
}

// ----------------------------------------------------------------- 103.5

fn mulligan_game(reg: &CardRegistry) -> GameState {
    let deck = Decklist { entries: vec![("Forest".into(), 20), ("Grizzly Bears".into(), 20)] };
    engine::setup_game(&GameConfig {
        player_names: vec!["P0".into(), "P1".into()],
        decklists: vec![deck.clone(), deck],
        starting_life: 20,
        starting_player: Some(P0),
        rng_seed: Some(7),
    }, reg)
}

/// CR 103.5: "A player can take mulligans until their opening hand would be
/// zero cards, after which they may not take further mulligans."
#[test]
fn no_mulligan_is_offered_after_the_seventh() {
    let reg = registry();
    let mut s = mulligan_game(&reg);
    let mut offered_after_seven = false;
    engine::run_mulligan_phase(&mut s, &reg, |s, p, legal| {
        let taken = s.get_player(p).mulligan_count;
        if let Some(set) = &legal.set_prompt {
            return set.answer(set.options.iter().copied().take(set.min).collect());
        }
        if p == P0 && taken < 7 { return Action::MulliganMull; }
        if p == P0 && legal.permits(&Action::MulliganMull) { offered_after_seven = true; }
        Action::MulliganKeep
    });
    assert_eq!(s.get_player(P0).mulligan_count, 7, "set up: seven mulligans");
    assert!(!offered_after_seven, "an eighth mulligan is on offer (CR 103.5)");
}

/// CR 103.5: a mulligan is shuffle, draw seven, "then puts a number of those
/// cards ... on the bottom", and only then is the next declaration made. So
/// a player who has taken one mulligan declares again from six cards.
#[test]
fn the_cards_go_to_the_bottom_as_part_of_the_mulligan() {
    let reg = registry();
    let mut s = mulligan_game(&reg);
    let mut hand_at_second_declaration = None;
    engine::run_mulligan_phase(&mut s, &reg, |s, p, legal| {
        if let Some(set) = &legal.set_prompt {
            return set.answer(set.options.iter().copied().take(set.min).collect());
        }
        if p == P0 {
            if s.get_player(p).mulligan_count == 0 { return Action::MulliganMull; }
            hand_at_second_declaration.get_or_insert(s.objects_in_zone(Zone::Hand, p).len());
        }
        Action::MulliganKeep
    });
    assert_eq!(hand_at_second_declaration, Some(6), "the hand p0 declares from after one mulligan (CR 103.5)");
}

// ---------------------------------------------------------------- 205.3g

/// Scryfall's Oracle type line today: Legendary Artifact — Book.
#[test]
fn grimoire_of_the_dead_is_a_book() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let book = named_permanent(&mut s, &reg, "Grimoire of the Dead", P0);
    assert!(s.has_subtype(book, "Book", &reg), "its subtypes: {:?}", s.subtypes_of(book, &reg));
}

// ------------------------------------------------- 510.1c, 702.19b: trample

/// CR 510.1a, 510.1c, 506.4c: the attacked planeswalker is gone, so the
/// trampler is attacking nothing and its one blocker is assigned everything.
#[test]
fn a_trampler_with_nothing_to_attack_assigns_everything_to_its_blocker() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let goliath = named_permanent(&mut s, &reg, "Skaab Goliath", P0);
    let spirit = named_permanent(&mut s, &reg, "Voiceless Spirit", P0);
    let moment = spell_in_hand(&mut s, &reg, "Moment of Heroism", P0);
    let liliana = named_permanent(&mut s, &reg, "Liliana of the Veil", P1);
    set_loyalty(&mut s, liliana, 1);
    let corpse = named_permanent(&mut s, &reg, "Walking Corpse", P1);
    let script = vec![
        (P0, Attack(vec![], vec![(goliath, liliana), (spirit, liliana)])),
        (P1, Block(vec![(corpse, goliath)])),
        (P0, until(move |s| s.step == Step::CombatDamage && zone(s, liliana) == Some(Zone::Graveyard))),
        (P0, Cast(moment, vec![obj(goliath)], None)),
        (P0, until(move |s| zone(s, moment) == Some(Zone::Graveyard))),
    ];
    play(&mut s, &reg, script, |s| s.awaiting_action.is_some() || s.step == Step::EndCombat);
    if let Some(asked) = s.awaiting_action.clone() {
        // Answered with the least, the engine loses the rest.
        play(&mut s, &reg, vec![(P0, Answer(ResolvedChoice::ChosenIndex(0, String::new())))],
            |s| s.step == Step::EndCombat);
        panic!("nothing is left to choose, and p0 is asked {asked:?}; answered with the least, p0 has {} life:\n{}",
            life(&s, P0), log(&s));
    }
    assert_eq!(life(&s, P0), 28, "8 lifelink damage to the Corpse:\n{}", log(&s));
}

/// CR 702.19b: Manor Gargoyle has lethal damage marked already, so a
/// deathtouch trampler it blocks need assign it nothing.
#[test]
fn a_blocker_with_lethal_damage_marked_needs_no_more() {
    let reg = registry();
    let least = |deathtouch: bool| {
        let mut s = board(&reg, P0);
        let attacker = named_permanent(&mut s, &reg,
            if deathtouch { "Typhoid Rats" } else { "Savannah Lions" }, P0);
        let run = named_permanent(&mut s, &reg, "Kessig Wolf Run", P0);
        let gargoyle = named_permanent(&mut s, &reg, "Manor Gargoyle", P1);
        let volley = spell_in_hand(&mut s, &reg, "Brimstone Volley", P0);
        let flame = spell_in_hand(&mut s, &reg, "Geistflame", P0);
        play(&mut s, &reg, vec![
            (P0, Cast(volley, vec![obj(gargoyle)], None)),
            (P0, Cast(flame, vec![obj(gargoyle)], None)),
            (P0, until(settled)),
            (P0, Attack(vec![attacker], vec![])),
            (P1, Block(vec![(gargoyle, attacker)])),
            (P0, until(|s| s.step == Step::DeclareBlockers && s.awaiting_action.is_none())),
            (P0, Activate(run, 1, vec![obj(attacker)], None)),
            (P0, FundMax),
        ], |s| matches!(s.awaiting_action, Some(AwaitingAction::ResolutionChoice {
                choice: ResolutionChoiceKind::AssignCombatDamage { .. }, .. })) || s.step == Step::EndCombat);
        assert_eq!(s.get_object(gargoyle).unwrap().damage_marked, 4, "set up: 4 damage on the 4/4");
        match s.awaiting_action {
            Some(AwaitingAction::ResolutionChoice {
                choice: ResolutionChoiceKind::AssignCombatDamage { min, .. }, .. }) => min,
            _ => panic!("no question:\n{}", log(&s)),
        }
    };
    assert_eq!(least(false), 0, "control: without deathtouch the Gargoyle needs nothing more");
    assert_eq!(least(true), 0, "with deathtouch it needs no more than without");
}

// ----------------------------------------------------------------- 603.4

/// CR 603.4: "When the trigger event occurs, the ability checks whether the
/// stated condition is true." No creature had died this turn as Hollowhenge
/// Scavenger entered; the Wurm its leaving the graveyard kills dies later.
#[test]
fn morbid_is_checked_as_the_creature_enters() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let wurm = named_permanent(&mut s, &reg, "Boneyard Wurm", P0);
    let scavenger = named_card_in_graveyard(&mut s, &reg, "Hollowhenge Scavenger", P0);
    let rites = spell_in_hand(&mut s, &reg, "Unburial Rites", P0);
    assert!(!s.creature_died_this_turn, "set up: no creature has died this turn");
    play(&mut s, &reg, vec![(P0, Cast(rites, vec![obj(scavenger)], None))], settled);
    assert_eq!(zone(&s, wurm), Some(Zone::Graveyard), "set up: the Wurm died");
    assert_eq!(life(&s, P0), 20, "the ability does not trigger (CR 603.4):\n{}", log(&s));
}

// ---------------------------------------------------------------- 611.2b

/// CR 611.2b, 400.7: "for as long as you control Olivia Voldaren" ended when
/// she died; the Olivia that came back is another object.
#[test]
fn a_returned_olivia_does_not_hold_what_the_first_one_reached_for() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let olivia = named_permanent(&mut s, &reg, "Olivia Voldaren", P0);
    let book = grimoire(&mut s, &reg, P0);
    let vampire = named_permanent(&mut s, &reg, "Vampire Interloper", P1);
    let volley = spell_in_hand(&mut s, &reg, "Brimstone Volley", P1);
    play(&mut s, &reg, vec![
        (P0, Activate(olivia, 1, vec![obj(vampire)], None)),
        (P1, Cast(volley, vec![obj(olivia)], None)),
        (P0, until(move |s| zone(s, olivia) == Some(Zone::Graveyard))),
        (P0, Activate(book, 1, vec![], None)),
    ], settled);
    assert_eq!(zone(&s, olivia), Some(Zone::Battlefield), "set up: Olivia is back");
    assert_eq!(s.get_object(vampire).unwrap().controller, P1, "p1 keeps the Vampire (CR 611.2b):\n{}", log(&s));
}

// ----------------------------------------------------------------- 400.7

/// CR 400.7: the Abattoir Ghoul that came back dealt the Outcasts nothing.
#[test]
fn a_returned_ghoul_did_not_deal_its_earlier_selfs_damage() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let ghoul = named_permanent(&mut s, &reg, "Abattoir Ghoul", P0);
    let outcasts = named_permanent(&mut s, &reg, "Grizzled Outcasts", P1);
    let rites = spell_in_hand(&mut s, &reg, "Unburial Rites", P0);
    let flame = spell_in_hand(&mut s, &reg, "Geistflame", P0);
    play(&mut s, &reg, vec![
        (P0, Attack(vec![ghoul], vec![])),
        (P1, Block(vec![(outcasts, ghoul)])),
        (P0, until(|s| s.step == Step::PostcombatMain)),
        (P0, Cast(rites, vec![obj(ghoul)], None)),
        (P0, until(move |s| zone(s, ghoul) == Some(Zone::Battlefield) && settled(s))),
        (P0, Cast(flame, vec![obj(outcasts)], None)),
    ], settled);
    assert_eq!(zone(&s, outcasts), Some(Zone::Graveyard), "set up: the Outcasts died:\n{}", log(&s));
    assert_eq!(life(&s, P0), 20, "the returned Ghoul dealt them no damage (CR 400.7):\n{}", log(&s));
}

/// CR 400.7, 400.7e: Undead Alchemist's ability finds the milled card in the
/// graveyard it went to, not a card that left that graveyard and came back.
#[test]
fn the_alchemist_does_not_find_a_card_that_left_and_came_back() {
    let reg = registry();
    let mut s = board(&reg, P0);
    named_permanent(&mut s, &reg, "Undead Alchemist", P0);
    let bell = named_permanent(&mut s, &reg, "Ghoulcaller's Bell", P0);
    let book = grimoire(&mut s, &reg, P1);
    let reap = spell_in_hand(&mut s, &reg, "Altar's Reap", P1);
    let corpse = s.create_card(reg.get_id_by_name("Walking Corpse").unwrap(), P1, Zone::Library, &reg);
    s.get_player_mut(P1).library_order.insert(0, corpse);
    play(&mut s, &reg, vec![
        (P0, Activate(bell, 0, vec![], None)),
        (P1, until(move |s| zone(s, corpse) == Some(Zone::Graveyard))),
        (P1, Activate(book, 1, vec![], None)),
        (P1, until(move |s| zone(s, corpse) == Some(Zone::Battlefield))),
        (P1, Cast(reap, vec![], Some(corpse))),
    ], settled);
    assert_eq!(count_tokens_named_by(&s, "Zombie Token", P0), 1, "set up: the ability resolved:\n{}", log(&s));
    assert_eq!(zone(&s, corpse), Some(Zone::Graveyard), "the Corpse is a new object (CR 400.7):\n{}", log(&s));
}

// --------------------------------------------------------------- 701.24c

/// CR 701.24c: the library is shuffled though the Phantasm is not there to
/// be shuffled into it.
#[test]
fn the_library_is_shuffled_though_the_phantasm_is_gone() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let phantasm = named_permanent(&mut s, &reg, "Mirror-Mad Phantasm", P0);
    let flame = spell_in_hand(&mut s, &reg, "Geistflame", P1);
    let before = s.get_player(P0).library_order.clone();
    play(&mut s, &reg, vec![
        (P0, Activate(phantasm, 0, vec![], None)),
        (P1, Cast(flame, vec![obj(phantasm)], None)),
    ], settled);
    assert_eq!(zone(&s, phantasm), Some(Zone::Graveyard), "set up: the Phantasm died in response");
    let after = s.get_player(P0).library_order.clone();
    assert_eq!(after.len(), before.len(), "set up: the same cards");
    assert!(after != before, "p0's library is in the order it was, unshuffled (CR 701.24c):\n{}", log(&s));
}

// ---------------------------------------------------------------- 704.5h

/// CR 704.5h: deathtouch damage counts at the one check after it is dealt.
/// Angelic Overseer is indestructible at that check, and at the next no
/// such damage has been dealt since the last.
#[test]
fn deathtouch_damage_counts_at_one_check_only() {
    let reg = registry();
    let mut s = board(&reg, P1);
    let rats = named_permanent(&mut s, &reg, "Typhoid Rats", P1);
    let bears = named_permanent(&mut s, &reg, "Grizzly Bears", P1);
    let overseer = named_permanent(&mut s, &reg, "Angelic Overseer", P0);
    let traveler = named_permanent(&mut s, &reg, "Doomed Traveler", P0);
    play(&mut s, &reg, vec![
        (P1, Attack(vec![rats, bears], vec![])),
        (P0, Block(vec![(overseer, rats), (traveler, bears)])),
        (P0, until(|s| s.step == Step::EndCombat)),
    ], settled);
    assert_eq!(zone(&s, traveler), Some(Zone::Graveyard), "set up: p0's only Human died");
    assert_eq!(zone(&s, overseer), Some(Zone::Battlefield), "1 damage on a 5/3 (CR 704.5h):\n{}", log(&s));
}

/// The same with priority between the damage and the loss of indestructible.
#[test]
fn a_gargoyle_that_outlived_deathtouch_is_not_killed_by_it_later() {
    let reg = registry();
    let mut s = board(&reg, P1);
    let rats = named_permanent(&mut s, &reg, "Typhoid Rats", P1);
    let gargoyle = named_permanent(&mut s, &reg, "Manor Gargoyle", P0);
    play(&mut s, &reg, vec![
        (P1, Attack(vec![rats], vec![])),
        (P0, Block(vec![(gargoyle, rats)])),
        (P0, until(|s| s.step == Step::PostcombatMain)),
        (P0, Activate(gargoyle, 0, vec![], None)),
    ], settled);
    assert_eq!(zone(&s, gargoyle), Some(Zone::Battlefield), "1 damage on a 4/4 (CR 704.5h):\n{}", log(&s));
}

// ------------------------------------------------------- 707: copying

/// CR 707.2: a token that enters as a copy of Essence of the Wild has the
/// Essence's 6/6 in place of its own ability.
#[test]
fn an_ooze_that_enters_as_the_essence_is_six_six() {
    let reg = registry();
    let mut s = board(&reg, P0);
    named_permanent(&mut s, &reg, "Essence of the Wild", P0);
    let grime = named_permanent(&mut s, &reg, "Gutter Grime", P0);
    let bears = named_permanent(&mut s, &reg, "Grizzly Bears", P0);
    let bolt = spell_in_hand(&mut s, &reg, "Lightning Bolt", P1);
    play(&mut s, &reg, vec![(P1, Cast(bolt, vec![obj(bears)], None))], settled);
    assert_eq!(counters_of(&s, grime, CounterType::Slime), 1, "set up: the ability resolved:\n{}", log(&s));
    let token = s.objects.values().find(|o| o.is_token).expect("the token").id;
    assert_eq!(s.name_of(token, &reg), "Essence of the Wild", "set up: it entered as a copy");
    assert_eq!((s.effective_power(token, &reg), s.effective_toughness(token, &reg)), (Some(6), Some(6)),
        "(CR 707.2):\n{}", log(&s));
}

/// CR 707.9a: the ability Evil Twin's copy effect gave it is one of its
/// copiable values, so a creature entering as a copy of the Twin has it.
#[test]
fn a_copy_of_the_twin_has_the_twins_ability() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let essence = named_permanent(&mut s, &reg, "Essence of the Wild", P1);
    let twin = enters_as_copy_of(&mut s, &reg, "Evil Twin", P0, Some(essence));
    let bears = spell_in_hand(&mut s, &reg, "Grizzly Bears", P0);
    play(&mut s, &reg, vec![(P0, Cast(bears, vec![], None))], settled);
    assert_eq!(s.name_of(bears, &reg), "Essence of the Wild", "set up: it entered as a copy");
    // Not summoning sick, as on p0's next turn.
    s.get_object_mut(bears).unwrap().summoning_sick = false;
    let offers = |id| engine::legal_actions(&s, &reg).actions.iter().any(|a| matches!(a,
        Action::ActivateAbility { object_id, targets, .. } if *object_id == id && targets.contains(&obj(essence))));
    assert!(offers(twin), "control: the Twin's own is on offer");
    assert!(offers(bears), "and so is the copy's (CR 707.9a)");
}

/// CR 707.6, 614.12a: under Parallel Lives two tokens that are copies of
/// Evil Twin are created, and each has its own "you may have this creature
/// enter as a copy".
#[test]
fn each_of_two_twin_tokens_has_its_own_choice() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let brink = named_permanent(&mut s, &reg, "Back from the Brink", P0);
    named_permanent(&mut s, &reg, "Parallel Lives", P0);
    let twin = named_card_in_graveyard(&mut s, &reg, "Evil Twin", P0);
    let heron = named_permanent(&mut s, &reg, "Moon Heron", P1);
    let bears = named_permanent(&mut s, &reg, "Grizzly Bears", P1);
    play(&mut s, &reg, vec![
        (P0, Activate(brink, twin.0 as usize, vec![], None)),
        (P0, pick(obj(heron))),
    ], |s| s.awaiting_action.is_some() || s.stack.is_empty());
    let asked_again = s.awaiting_action.is_some();
    if asked_again {
        play(&mut s, &reg, vec![(P0, pick(obj(bears)))], settled);
    }
    let mut names: Vec<String> = s.objects.values().filter(|o| o.is_token).map(|o| s.name_of(o.id, &reg)).collect();
    names.sort();
    assert!(asked_again, "p0 was asked once for both tokens, {names:?} (CR 707.6):\n{}", log(&s));
    assert_eq!(names, ["Grizzly Bears", "Moon Heron"]);
}

// ---------------------------------------------------------------- 712.16

/// CR 712.16, 201.4d: the name of a back face may be chosen.
#[test]
fn nevermore_offers_the_names_of_back_faces() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let nevermore = spell_in_hand(&mut s, &reg, "Nevermore", P0);
    play(&mut s, &reg, vec![(P0, Cast(nevermore, vec![], None))], |s| s.awaiting_action.is_some());
    let Some(AwaitingAction::ResolutionChoice { choice: ResolutionChoiceKind::ChooseCardName { options, .. }, .. })
        = &s.awaiting_action else { panic!("no name asked") };
    assert!(options.iter().any(|n| n == "Mayor of Avabruck"), "control: the front face's name is offered");
    let missing: Vec<&str> = reg.all_face_names().into_iter()
        .filter(|n| reg.get_id_by_name(n).is_none()).filter(|n| !options.iter().any(|o| o == n)).collect();
    assert!(options.iter().any(|n| n == "Howlpack Alpha"),
        "{} names of back faces are not offered: {missing:?}", missing.len());
}

// ================================================= found on the way

/// CR 603.6a: "all permanents on the battlefield (including the newcomers)
/// are checked": the Mentor was there as the Bears entered, and died after.
#[test]
fn a_watcher_that_dies_right_after_a_creature_enters_saw_it_enter() {
    let reg = registry();
    let asks = |damage: u32| {
        let mut s = board(&reg, P0);
        let mentor = named_permanent(&mut s, &reg, "Mentor of the Meek", P0);
        let wreath = named_permanent(&mut s, &reg, "Wreath of Geists", P0);
        s.get_object_mut(wreath).unwrap().attached_to = Some(mentor);
        s.get_object_mut(mentor).unwrap().damage_marked = damage;
        let bears = named_card_in_graveyard(&mut s, &reg, "Grizzly Bears", P0);
        assert_eq!(s.effective_toughness(mentor, &reg), Some(3), "set up: the Wreath counts the Bears");
        let rites = spell_in_hand(&mut s, &reg, "Unburial Rites", P0);
        play(&mut s, &reg, vec![(P0, Cast(rites, vec![obj(bears)], None))], settled);
        (zone(&s, mentor), log(&s).contains("Mentor of the Meek (#71)'s"), log(&s))
    };
    let (there, triggered, text) = asks(0);
    assert_eq!((there, triggered), (Some(Zone::Battlefield), true), "control: a sound Mentor triggers:\n{text}");
    let (there, triggered, text) = asks(2);
    assert_eq!(there, Some(Zone::Graveyard), "set up: the Mentor died");
    assert!(triggered, "it triggered all the same (CR 603.6a):\n{text}");
}

/// CR 603.2 and Mentor of the Meek's ruling: its ability "checks the power
/// of the other creature only as it enters". The Monk enters as a 3/3; the
/// Wurm its leaving the graveyard kills makes it a 2/2 afterwards.
#[test]
fn the_mentor_reads_the_power_the_creature_had_as_it_entered() {
    let reg = registry();
    let mut s = board(&reg, P0);
    named_permanent(&mut s, &reg, "Mentor of the Meek", P0);
    let wurm = named_permanent(&mut s, &reg, "Boneyard Wurm", P0);
    let monk = named_card_in_graveyard(&mut s, &reg, "Geist-Honored Monk", P0);
    let rites = spell_in_hand(&mut s, &reg, "Unburial Rites", P0);
    play(&mut s, &reg, vec![(P0, Cast(rites, vec![obj(monk)], None))], settled);
    assert_eq!(zone(&s, wurm), Some(Zone::Graveyard), "set up: the Wurm died");
    assert_eq!(count_tokens_named_by(&s, "Spirit Token", P0), 2, "set up: the Monk made its Spirits");
    let times = s.game_log.iter().filter(|e| e.message.contains("Mentor of the Meek (#71)'s")
        && e.message.contains("goes on the stack")).count();
    assert_eq!(times, 2, "once for each Spirit, not for the 3/3 Monk:\n{}", log(&s));
}

/// CR 603.6a, 707.5: an Evil Twin that enters as a copy of Geist-Honored
/// Monk and dies at once has the Monk's enters ability triggered.
#[test]
fn a_copy_that_dies_at_once_still_triggers_its_enters_ability() {
    let reg = registry();
    let mut s = board(&reg, P0);
    attach_curse_to_player(&mut s, &reg, "Curse of Death's Hold", P1, P0);
    let monk = named_permanent(&mut s, &reg, "Geist-Honored Monk", P1);
    let twin = spell_in_hand(&mut s, &reg, "Evil Twin", P0);
    play(&mut s, &reg, vec![(P0, Cast(twin, vec![], None)), (P0, pick(obj(monk)))], settled);
    assert_eq!(zone(&s, twin), Some(Zone::Graveyard), "set up: the Twin entered 0/0 and died");
    assert!(log(&s).contains("p0 created 2"), "the two Spirits are created (CR 603.6a):\n{}", log(&s));
}

/// CR 704.3: "performs all applicable state-based actions simultaneously as
/// a single event". The Noble's lethal damage and the legend rule are found
/// by one check, so the Noble sees Olivia die with it.
#[test]
fn the_legend_rule_is_part_of_the_same_event_as_the_other_deaths() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let noble = named_permanent(&mut s, &reg, "Falkenrath Noble", P0);
    let wreath = named_permanent(&mut s, &reg, "Wreath of Geists", P0);
    s.get_object_mut(wreath).unwrap().attached_to = Some(noble);
    s.get_object_mut(noble).unwrap().damage_marked = 2;
    let first = named_permanent(&mut s, &reg, "Olivia Voldaren", P0);
    let second = named_card_in_graveyard(&mut s, &reg, "Olivia Voldaren", P0);
    let rites = spell_in_hand(&mut s, &reg, "Unburial Rites", P0);
    play(&mut s, &reg, vec![
        (P0, Cast(rites, vec![obj(second)], None)),
        (P0, until(|s| s.awaiting_action.is_some())),
        (P0, pick(obj(second))),
    ], settled);
    assert_eq!((zone(&s, noble), zone(&s, first)), (Some(Zone::Graveyard), Some(Zone::Graveyard)), "set up: both died");
    assert_eq!(life(&s, P1), 18, "one drain for the Noble, one for Olivia (CR 704.3):\n{}", log(&s));
}

/// CR 400.7: a card Snapcaster Mage gave flashback, shuffled away and milled
/// again the same turn, is a new object without it.
#[test]
fn a_card_that_left_the_graveyard_and_came_back_has_no_flashback() {
    let reg = registry();
    let offered = |away: bool| {
        let mut s = board(&reg, P0);
        let library = std::mem::take(&mut s.get_player_mut(P0).library_order);
        for id in library { s.cease_to_exist(id); }
        let bolt = named_card_in_graveyard(&mut s, &reg, "Lightning Bolt", P0);
        let mage = spell_in_hand(&mut s, &reg, "Snapcaster Mage", P0);
        let journey = spell_in_hand(&mut s, &reg, "Memory's Journey", P0);
        let bell = named_permanent(&mut s, &reg, "Ghoulcaller's Bell", P0);
        play(&mut s, &reg, vec![(P0, Cast(mage, vec![], None))], settled);
        if away {
            play(&mut s, &reg, vec![
                (P0, Cast(journey, vec![Target::Player(P0)], None)),
                (P0, Answer(ResolvedChoice::ChosenTargetSet(vec![obj(bolt)]))),
                (P0, until(move |s| zone(s, bolt) == Some(Zone::Library))),
                (P0, Activate(bell, 0, vec![], None)),
            ], settled);
        }
        assert_eq!(zone(&s, bolt), Some(Zone::Graveyard), "set up:\n{}", log(&s));
        can_cast(&s, &reg, bolt)
    };
    assert!(offered(false), "control: the Bolt has flashback");
    assert!(!offered(true), "the Bolt that came back is a new object (CR 400.7)");
}

/// CR 608.2b, 113.7a: a Twin copy of Skirsdag Cultist (a Human) sacrifices
/// itself to its ability; Spare from Evil's protection from non-Human
/// creatures does not stop a source last known as a Human.
#[test]
fn a_twin_that_was_a_human_is_not_a_non_human_source() {
    let reg = registry();
    let burnt = |twin: bool| {
        let mut s = board(&reg, P0);
        let cultist = named_permanent(&mut s, &reg, "Skirsdag Cultist", P0);
        let source = if twin {
            let t = enters_as_copy_of(&mut s, &reg, "Evil Twin", P0, Some(cultist));
            s.move_object(cultist, Zone::Hand, &reg);
            t
        } else { cultist };
        let bears = named_permanent(&mut s, &reg, "Grizzly Bears", P1);
        let spare = spell_in_hand(&mut s, &reg, "Spare from Evil", P1);
        play(&mut s, &reg, vec![
            (P1, Cast(spare, vec![], None)),
            (P0, until(move |s| zone(s, spare) == Some(Zone::Graveyard))),
            (P0, Activate(source, 0, vec![obj(bears)], Some(source))),
        ], settled);
        (zone(&s, bears), log(&s))
    };
    let (there, text) = burnt(false);
    assert_eq!(there, Some(Zone::Graveyard), "control: the Cultist itself:\n{text}");
    let (there, text) = burnt(true);
    assert_eq!(there, Some(Zone::Graveyard), "and its copy (CR 608.2b):\n{text}");
}

/// CR 707.2, 201.5a: a copy of Gutter Grime's Ooze has the Ooze's ability,
/// about the same Gutter Grime.
fn copy_of_an_ooze(with: &str) -> GameState {
    let reg = registry();
    let mut s = board(&reg, P0);
    let grime = named_permanent(&mut s, &reg, "Gutter Grime", P0);
    s.add_counters(grime, CounterType::Slime, 1);
    let bears = named_permanent(&mut s, &reg, "Grizzly Bears", P0);
    let bolt = spell_in_hand(&mut s, &reg, "Lightning Bolt", P1);
    let copier = spell_in_hand(&mut s, &reg, with, P0);
    play(&mut s, &reg, vec![(P1, Cast(bolt, vec![obj(bears)], None))], settled);
    let ooze = s.objects.values().find(|o| o.is_token).expect("the Ooze").id;
    assert_eq!(s.effective_toughness(ooze, &reg), Some(2), "set up: a 2/2 Ooze");
    let script = if with == "Evil Twin" {
        vec![(P0, Cast(copier, vec![], None)), (P0, pick(obj(ooze)))]
    } else {
        vec![(P0, Cast(copier, vec![obj(ooze)], None))]
    };
    play(&mut s, &reg, script, settled);
    s
}

#[test]
fn a_token_copy_of_an_ooze_has_its_size() {
    let s = copy_of_an_ooze("Cackling Counterpart");
    let reg = registry();
    let sizes: Vec<_> = s.objects.values().filter(|o| o.is_token && o.zone == Zone::Battlefield)
        .map(|o| s.effective_power(o.id, &reg)).collect();
    assert_eq!(sizes, [Some(2), Some(2)], "{}", log(&s));
}

#[test]
fn a_twin_of_an_ooze_has_its_size() {
    let s = copy_of_an_ooze("Evil Twin");
    let twins = s.objects.values().filter(|o| !o.is_token && o.zone == Zone::Battlefield
        && o.name.contains("Ooze")).count();
    assert_eq!(twins, 1, "the Twin is a 2/2 Ooze:\n{}", log(&s));
}

/// CR 400.7: Olivia's first ability puts its counter on the Olivia it came
/// from, not on one that died and came back while it waited.
#[test]
fn a_returned_olivia_gets_no_counter_from_the_first_ones_ability() {
    let reg = registry();
    let mut s = board(&reg, P0);
    let olivia = named_permanent(&mut s, &reg, "Olivia Voldaren", P0);
    let book = grimoire(&mut s, &reg, P0);
    let outcasts = named_permanent(&mut s, &reg, "Grizzled Outcasts", P1);
    let volley = spell_in_hand(&mut s, &reg, "Brimstone Volley", P1);
    play(&mut s, &reg, vec![
        (P0, Activate(olivia, 0, vec![obj(outcasts)], None)),
        (P1, Cast(volley, vec![obj(olivia)], None)),
        (P0, until(move |s| zone(s, olivia) == Some(Zone::Graveyard))),
        (P0, Activate(book, 1, vec![], None)),
    ], settled);
    assert_eq!(s.get_object(outcasts).unwrap().damage_marked, 1, "set up: the ability resolved");
    assert_eq!(counters_of(&s, olivia, CounterType::PlusOnePlusOne), 0, "{}", log(&s));
}
