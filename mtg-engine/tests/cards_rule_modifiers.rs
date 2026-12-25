//! Cards that change the rules of the game rather than affecting objects:
//! alternative and reduced costs, a replacement for losing the game, granted
//! flashback, doubled token creation, a banned card name.
//!
//! Cards covered (8), so this is greppable by name as well as by rule:
//!
//! - Devil's Play
//! - Heartless Summoning
//! - Kessig Wolf Run
//! - Laboratory Maniac
//! - Nevermore
//! - Parallel Lives
//! - Rooftop Storm
//! - Snapcaster Mage
//!
//! Past in Flames' flashback grant is tested in `flashback.rs`, next to the
//! mechanic it grants; Olivia Voldaren has her own file.

mod common;

use common::*;
use mtg_engine::engine;
use mtg_engine::actions::{Action, Target};
use mtg_engine::sba::check_state_based_actions;
use mtg_engine::types::*;
// ── Laboratory Maniac ──────────────────────────────────────────

/// "If you would draw a card while your library has no cards in it, you win the
/// game instead." A replacement effect (CR 614), so it applies at the draw
/// rather than at the state-based check the draw would otherwise fail: with a
/// Maniac out, the game is already over when `draw_cards` returns.
#[test]
fn laboratory_maniac_replaces_the_empty_draw_loss_for_its_controller() {
    // (who controls a Lab Maniac and where it is, who draws from empty, does
    //  the drawer lose, does the drawer's opponent lose)
    const CASES: &[(Option<(PlayerId, Zone)>, PlayerId, bool, bool, &str)] = &[
        (None, P0, true, false, "no Lab Maniac: the drawer loses"),
        (Some((P0, Zone::Battlefield)), P0, false, true,
            "its controller wins instead, so the opponent loses"),
        (Some((P0, Zone::Battlefield)), P1, true, false,
            "it does nothing for the opponent"),
        // The ability is the permanent's, so it does nothing from anywhere
        // else. `replacement_zones` is what says so, and this card is where
        // getting it wrong is loudest: a Maniac in the graveyard would win the
        // game from there. The positive direction — Dearly Departed, which
        // declares the graveyard — is `replacement_effects.rs`.
        (Some((P0, Zone::Graveyard)), P0, true, false,
            "a Maniac in the graveyard is not on the battlefield"),
        (Some((P0, Zone::Hand)), P0, true, false,
            "nor is one in hand"),
    ];

    for &(maniac, drawer, drawer_loses, opponent_loses, why) in CASES {
        let reg = registry();
        let mut state = game_at_step(Step::PrecombatMain, P0);
        if let Some((p, zone)) = maniac {
            let m = named_permanent(&mut state, &reg, "Laboratory Maniac", p);
            if zone != Zone::Battlefield {
                state.move_object(m, zone, &reg);
            }
        }
        let opponent = state.opponent(drawer);

        state.get_player_mut(drawer).library_order.clear();
        let _ = engine::draw_cards(&mut state, drawer, 1, &reg);
        check_state_based_actions(&mut state, &reg);

        assert_eq!(state.get_player(drawer).lost, drawer_loses, "{why}");
        assert_eq!(state.get_player(opponent).lost, opponent_loses,
            "{why} (checking the other player too, so a row cannot pass by \
             everyone losing)");
        assert!(state.result.is_some(), "{why}: the game is over either way");
        assert!(state.events.iter().any(|e| matches!(e, mtg_engine::events::GameEvent::GameEnded { .. })),
            "{why}: the end of the game is announced whichever way it ended (CR 104.2)");
    }
}

/// CR 104.1: "a game ends immediately when a player wins". A spell whose
/// draw is replaced by the Maniac's win stops there — Desperate Ravings' "then
/// discard a card at random" used to run after "wins the game", logging a
/// discard and moving a card in a game that was already over (issue #622).
/// The check is the engine's, at resolution, not the card's: nothing in
/// Desperate Ravings knows the game can end under it.
#[test]
fn a_spell_stops_resolving_when_laboratory_maniac_wins_mid_resolution() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    named_permanent(&mut state, &reg, "Laboratory Maniac", P0);
    stock_library(&mut state, &reg, P0, 1);
    let bystander = spell_in_hand(&mut state, &reg, "Divination", P0);
    let ravings = castable_spell(&mut state, &reg, "Desperate Ravings", P0);

    let state = cast_and_resolve(&state, &reg, ravings, vec![]);

    assert_eq!(state.result, Some(mtg_engine::state::GameResult::Winner(P0)),
        "the second draw found the library empty and the Maniac won");
    let messages: Vec<&str> = state.game_log.iter().map(|e| e.message.as_str()).collect();
    let won = messages.iter().position(|m| m.contains("wins the game"))
        .unwrap_or_else(|| panic!("the win is logged: {messages:?}"));
    assert_eq!(won, messages.len() - 1,
        "nothing is logged after the game is won: {messages:?}");
    assert!(!messages.iter().any(|m| m.contains("discarded")),
        "the discard never happened: {messages:?}");
    assert_eq!(state.get_object(bystander).map(|o| o.zone), Some(Zone::Hand),
        "no card left the hand after the game ended");
}

/// The game ends with Desperate Ravings mid-resolution — CR 608.2n's last
/// step, leaving the stack, never comes (CR 104.1) — and that final
/// position is one the engine accepts. Its own invariants rejected it, so
/// `--resume` called the final save invalid instead of finished (#675).
#[test]
fn a_game_won_mid_resolution_ends_in_a_position_the_engine_accepts() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    named_permanent(&mut state, &reg, "Laboratory Maniac", P0);
    stock_library(&mut state, &reg, P0, 1);
    let ravings = castable_spell(&mut state, &reg, "Desperate Ravings", P0);

    let state = cast_and_resolve(&state, &reg, ravings, vec![]);

    assert!(state.result.is_some());
    assert_eq!(state.resolving_spell, Some(ravings), "the game ended mid-resolution");
    // Only the resolution bookkeeping is this position's: the fixture takes
    // shortcuts (an unset name cache, a cast and its resolution sharing one
    // action's events) that a real game does not.
    let v: Vec<String> = mtg_engine::invariants::check_core(&state, &reg).into_iter()
        .filter(|m| m.contains("resolving"))
        .collect();
    assert!(v.is_empty(), "the final position is a valid state: {v:?}");
}

/// An effect that says a player wins is CR 104.2b, and the loser's line says
/// which effect it was. It cited CR 104.2a — a player wins when every opponent
/// has left the game, the inverse of what happened — and said only "the
/// opponent won", so the runner's result line never said how (#624).
#[test]
fn a_laboratory_maniac_loss_names_the_maniac_and_cr_104_2b() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let maniac = named_permanent(&mut state, &reg, "Laboratory Maniac", P0);

    let _ = engine::draw_cards(&mut state, P0, 1, &reg);

    assert_eq!(state.get_player(P1).loss_reason,
        Some(mtg_engine::events::LossReason::OpponentWon { source: maniac }),
        "the loss records the effect that won");
    let why = state.get_player(P1).loss_reason.unwrap().describe(&state);
    assert!(why.contains(&state.obj_name(maniac)) && why.contains("CR 104.2b"),
        "the account names the Maniac and the rule for an effect's win: {why:?}");
    assert!(state.game_log.iter().any(|e| e.message == format!("p1 {why}")),
        "and the log's loss line is that account");
}

// ── Parallel Lives ──────────────────────────────────────────

/// "If one or more tokens would be created under your control, twice that many
/// of those tokens are created instead" (CR 614.1a) — a replacement effect, so
/// it applies to whoever would create them, not to whoever asks for them.
#[test]
fn parallel_lives_doubles_only_its_controllers_tokens() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // Created with a subtype, the way every card in the set does, so the name
    // is derived per CR 111.4: the subtype and "Token", "Spirit Token".
    let make = |state: &mut mtg_engine::state::GameState, subtype: &str, p: PlayerId| {
        state.create_token_with_subtypes(
            "", p, 1, 1, vec![Color::White], vec![CardType::Creature], vec![],
            vec![subtype.to_string()], &reg);
    };

    // Baseline: one token is one token.
    make(&mut state, "Spirit", P0);
    assert_eq!(count_tokens_named_by(&state, "Spirit Token", P0), 1,
        "without Parallel Lives, creating one token creates one token");

    named_permanent(&mut state, &reg, "Parallel Lives", P0);

    make(&mut state, "Angel", P0);
    assert_eq!(count_tokens_named_by(&state, "Angel Token", P0), 2,
        "its controller's tokens are doubled");

    make(&mut state, "Zombie", P1);
    assert_eq!(count_tokens_named_by(&state, "Zombie Token", P1), 1,
        "an opponent's are not");
}

/// Issue #92: the token-creation log line reports what actually ENTERED,
/// not the pre-doubling count — "created 3 Wolf tokens" while six attacked
/// told the defender half the real number of attackers.
#[test]
fn doubled_token_creation_logs_the_real_count() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    named_permanent(&mut state, &reg, "Parallel Lives", P0);
    let cagebreakers = named_permanent(&mut state, &reg, "Kessig Cagebreakers", P0);
    state.get_object_mut(cagebreakers).unwrap().summoning_sick = false;
    // Three creature CARDS in the controller's graveyard.
    for _ in 0..3 {
        let bear = ready_creature(&mut state, P0, 2, 2);
        state.move_object(bear, Zone::Graveyard, &reg);
    }

    let behavior = reg.get(state.get_object(cagebreakers).unwrap().card_id).unwrap();
    behavior.on_attacks(&mut state, cagebreakers,
        mtg_engine::cards::AttackInfo { attacker: cagebreakers, defending_player: P1 },
        &[], &reg);

    assert_eq!(count_tokens_named_by(&state, "Wolf Token", P0), 6,
        "3 creature cards, doubled by Parallel Lives");
    // The count is written where the tokens are made, so it cannot be a
    // number a card printed on itself (issue #329).
    assert!(state.game_log.iter().any(|e|
        e.message.contains("created 6 2/2 Wolf tokens")),
        "the log counts the six that entered, not the three the graveyard \
         suggested: {:?}",
        state.game_log.iter().map(|e| &e.message).collect::<Vec<_>>());
}

/// Issue #329: #92's fix reached the two cards it named by hand, and the
/// other fifteen kept printing the number on the card. Army of the Damned is
/// the loudest — "created 13 tapped Zombie tokens" while 26 entered, so the
/// log understated a lethal board by thirteen attackers.
///
/// It is also the card that shows why the count belongs to the helper: the
/// creation is one event (CR 700.1), so it meets Parallel Lives once and is
/// reported once, whatever the card believes about its own arithmetic.
#[test]
fn a_card_that_creates_many_tokens_at_once_reports_what_entered() {
    let reg = registry();
    let mut state = game_at_step(Step::PostcombatMain, P0);
    named_permanent(&mut state, &reg, "Parallel Lives", P0);

    let card_id = reg.get_id_by_name("Army of the Damned").unwrap();
    let army = state.create_object(card_id, P0, Zone::Stack, None, None);
    state.get_object_mut(army).unwrap().name = "Army of the Damned".into();
    reg.get(card_id).unwrap().on_resolve(&mut state, army, &[], &reg);

    assert_eq!(count_tokens_named_by(&state, "Zombie Token", P0), 26,
        "thirteen, doubled by Parallel Lives");
    let counted: Vec<&String> = state.game_log.iter()
        .map(|e| &e.message)
        .filter(|m| m.contains("created") && m.contains("Zombie"))
        .collect();
    assert_eq!(counted.len(), 1,
        "one creation event, one line — not thirteen lines of two: {counted:?}");
    assert!(counted[0].contains("created 26 2/2 Zombie tokens"),
        "the line counts what entered: {counted:?}");
    assert!(!counted[0].contains("13"),
        "and never the number printed on the card: {counted:?}");
}

/// "If one or more tokens would be created, that many minus two are created
/// instead": a replacement that can leave none. The set prints no such card,
/// but a replacement may answer any count, and the count it answers is the
/// count created (CR 614.1a).
struct Dwindling;

impl mtg_engine::cards::CardBehavior for Dwindling {
    fn card_data(&self) -> mtg_engine::cards::CardData {
        mtg_engine::cards::CardData {
            name: "Dwindling".into(),
            card_types: vec![CardType::Enchantment],
            oracle_text: "If one or more tokens would be created, that many minus two are created instead.".into(),
            ..Default::default()
        }
    }

    fn replace_event(
        &self,
        _: &mut mtg_engine::state::GameState,
        _: ObjectId,
        event: &mtg_engine::replacement::ReplaceableEvent,
        _: &mtg_engine::cards::CardRegistry,
    ) -> Option<mtg_engine::replacement::Replacement> {
        use mtg_engine::replacement::{ReplaceableEvent, Replacement};
        let ReplaceableEvent::CreatesTokens { controller, count } = event else { return None };
        Some(Replacement::Modified(ReplaceableEvent::CreatesTokens {
            controller: *controller,
            count: count.saturating_sub(2),
        }))
    }
}

/// Found by the proof of token creation (`proofs::actions::tokens`), which
/// takes every count the replacement layer may answer: answered none, one
/// token was made all the same, the last of the copies being made outside
/// the loop that makes the rest.
#[test]
fn a_replacement_that_leaves_no_tokens_creates_none() {
    let mut reg = registry();
    let dwindling = reg.register(Box::new(Dwindling));
    let mut state = game_at_step(Step::PrecombatMain, P0);
    state.create_object(dwindling, P0, Zone::Battlefield, None, None);

    let made = state.create_token_with_subtypes(
        "", P0, 1, 1, vec![Color::White], vec![CardType::Creature], vec![],
        vec!["Spirit".to_string()], &reg);
    assert!(made.is_empty(), "one less two is none: {made:?}");
    assert_eq!(count_tokens_named_by(&state, "Spirit Token", P0), 0, "and none entered");

    let three = state.create_tokens_with_subtypes(
        3, "", P0, 1, 1, vec![Color::White], vec![CardType::Creature], vec![],
        vec!["Spirit".to_string()], &reg);
    assert_eq!(three.len(), 1, "three less two is one");
    assert_eq!(count_tokens_named_by(&state, "Spirit Token", P0), 1);
}

// ── Heartless Summoning ──────────────────────────────────────

/// Heartless Summoning's other half: "Creature spells you cast cost {2} less to
/// cast. Creatures you control get -1/-1."
#[test]
fn heartless_summoning_shrinks_the_creatures_it_cheapens() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    named_permanent(&mut state, &reg, "Heartless Summoning", P0);
    let creature = named_permanent(&mut state, &reg, "Kindercatch", P0); // printed 6/6

    assert_eq!(state.effective_power(creature, &reg).unwrap(), 5);
    assert_eq!(state.effective_toughness(creature, &reg).unwrap(), 5);

    // "Creatures YOU control" — an opponent's creature keeps its full size.
    let theirs = named_permanent(&mut state, &reg, "Kindercatch", P1);
    assert_eq!(state.effective_power(theirs, &reg).unwrap(), 6);
    assert_eq!(state.effective_toughness(theirs, &reg).unwrap(), 6);

    // The famous half: a 1-toughness creature you control has toughness 0 and
    // dies to state-based actions the moment anyone looks (CR 704.5f).
    let small = named_permanent(&mut state, &reg, "Doomed Traveler", P0); // 1/1
    mtg_engine::sba::check_state_based_actions(&mut state, &reg);
    assert_eq!(state.get_object(small).unwrap().zone, Zone::Graveyard,
        "a 1/1 under your own Heartless Summoning does not survive");
}

/// Static cost modifiers, and the spells they do and do not reach. A cost
/// reduction is only visible as "with exactly this much mana, may I cast it?",
/// so each row states the mana and the answer.
///
/// Each modifier needs both rows: with only the positive one, a card that
/// cheapened *every* spell would pass.
#[test]
fn a_cost_modifier_reaches_the_spells_its_text_names() {
    // (modifier on the battlefield, spell in hand, mana in pool, castable?, why)
    const CASES: &[(&str, &str, &[(ManaType, u32)], bool, &str)] = &[
        ("Heartless Summoning", "Kindercatch", &[(ManaType::Colorless, 1), (ManaType::Green, 3)], true,
         "{3}{G}{G}{G} less {2} is {1}{G}{G}{G}"),
        ("Heartless Summoning", "Lightning Bolt", &[], false,
         "the reduction is for creature spells, and this is an instant"),
        // A reduction that does not divide the generic part evenly, so
        // "take two off five" and any other arithmetic on the same two
        // numbers give different answers: 5 - 2 is 3, and every other way
        // to combine 5 and 2 is not. Manor Gargoyle is {5}.
        ("Heartless Summoning", "Manor Gargoyle", &[(ManaType::Colorless, 3)], true,
         "{5} less {2} is {3}"),
        ("Heartless Summoning", "Manor Gargoyle", &[(ManaType::Colorless, 2)], false,
         "and {3} is not payable with two mana"),
        ("Rooftop Storm", "Walking Corpse", &[], true,
         "'you may pay {0} rather than pay the mana cost for Zombie creature spells'"),
        ("Rooftop Storm", "Grizzly Bears", &[], false,
         "and the Bears are not a Zombie"),
    ];

    for &(modifier, spell_name, mana, castable, why) in CASES {
        let reg = registry();
        let mut state = game_at_step(Step::PrecombatMain, P0);

        named_permanent(&mut state, &reg, modifier, P0);
        let spell = spell_in_hand(&mut state, &reg, spell_name, P0);
        for &(kind, n) in mana {
            state.get_player_mut(P0).mana_pool.add(kind, n);
        }

        assert_eq!(can_cast(&state, &reg, spell), castable,
            "{modifier} + {spell_name}: {why}");
    }
}

// ── Nevermore ──────────────────────────────────────────

/// "As Nevermore enters the battlefield, choose a nonland card name. Spells with
/// the chosen name can't be cast." Named, not "a card like it" — so the ban has
/// to be checked against the name and nothing else.
#[test]
fn nevermore_bans_the_name_it_chose_and_nothing_else() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P1);

    let nevermore = named_permanent(&mut state, &reg, "Nevermore", P0);
    state.get_object_mut(nevermore).unwrap().instance_continuous_effects = Some(vec![
        ContinuousEffect::PreventCastingNamed { name: "Lightning Bolt".into() },
    ]);

    // Both spells in the opponent's hand, both fully paid for.
    state.priority_player = Some(P1);
    let bolt = spell_in_hand(&mut state, &reg, "Lightning Bolt", P1);
    let growth = spell_in_hand(&mut state, &reg, "Giant Growth", P1);
    state.get_player_mut(P1).mana_pool.add(ManaType::Red, 1);
    state.get_player_mut(P1).mana_pool.add(ManaType::Green, 1);
    ready_creature(&mut state, P1, 2, 2); // a target for Giant Growth

    assert!(!can_cast(&state, &reg, bolt),
        "the named spell can't be cast, by either player");
    assert!(can_cast(&state, &reg, growth),
        "and everything else still can — a ban on all spells would pass the \
         first assertion on its own");
}

/// Ruling (2011-09-22): "The named card can be cast again once Nevermore leaves
/// the battlefield."
///
/// That falls out of `state.global_effects` skipping any source not on the
/// battlefield — but nothing held it there: letting global effects apply from
/// every zone passed the whole workspace, which would leave the ban in force
/// from the graveyard forever.
#[test]
fn nevermores_ban_lifts_when_it_leaves_the_battlefield() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P1);

    let nevermore = named_permanent(&mut state, &reg, "Nevermore", P0);
    state.get_object_mut(nevermore).unwrap().instance_continuous_effects = Some(vec![
        ContinuousEffect::PreventCastingNamed { name: "Lightning Bolt".into() },
    ]);

    state.priority_player = Some(P1);
    let bolt = spell_in_hand(&mut state, &reg, "Lightning Bolt", P1);
    state.get_player_mut(P1).mana_pool.add(ManaType::Red, 1);

    assert!(!can_cast(&state, &reg, bolt), "banned while Nevermore is out");

    state.move_object(nevermore, Zone::Graveyard, &reg);

    assert!(can_cast(&state, &reg, bolt),
        "and castable again the moment Nevermore is not on the battlefield");
}

/// Ruling (2011-09-22): "Although the named card can't be cast, it can still be
/// put onto the battlefield by a spell or ability (if it's a permanent card)."
///
/// "Can't be cast" is a restriction on casting and nothing else, which is why
/// the check lives in `legal/casting.rs` alone. Unburial Rites returns a
/// creature card from a graveyard to the battlefield without casting it, and
/// naming that creature must not stop it.
#[test]
fn a_named_card_can_still_be_put_onto_the_battlefield() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let nevermore = named_permanent(&mut state, &reg, "Nevermore", P0);
    state.get_object_mut(nevermore).unwrap().instance_continuous_effects = Some(vec![
        ContinuousEffect::PreventCastingNamed { name: "Walking Corpse".into() },
    ]);

    let corpse = named_card_in_graveyard(&mut state, &reg, "Walking Corpse", P0);
    // The named card is indeed uncastable — otherwise this test would pass for
    // a Nevermore that banned nothing.
    let in_hand = spell_in_hand(&mut state, &reg, "Walking Corpse", P0);
    state.get_player_mut(P0).mana_pool.add(ManaType::Black, 1);
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 1);
    assert!(!can_cast(&state, &reg, in_hand), "test precondition: the name is banned");

    let rites = castable_spell(&mut state, &reg, "Unburial Rites", P0);
    let state = cast_and_resolve(&state, &reg, rites, vec![Target::Object(corpse)]);

    assert_eq!(state.get_object(corpse).unwrap().zone, Zone::Battlefield,
        "'can't be cast' does not stop it being put onto the battlefield");
}

// ── Devil's Play ──────────────────────────────────────────

/// "Devil's Play deals X damage to any target." X comes from what is left in
/// the pool after the {R}, including nothing at all (CR 107.3).
#[test]
fn devils_play_deals_as_much_damage_as_x_was_paid_for() {
    // (extra colorless mana beyond the {R}, resulting damage)
    for (extra, damage) in [(3, 3), (0, 0)] {
        let reg = registry();
        let mut state = game_at_step(Step::PrecombatMain, P0);

        let spell = spell_in_hand(&mut state, &reg, "Devil's Play", P0);
        state.get_player_mut(P0).mana_pool.add(ManaType::Red, 1);
        if extra > 0 {
            state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, extra);
        }

        let state = cast_and_resolve(&state, &reg, spell, vec![Target::Player(P1)]);
        assert_eq!(state.get_player(P1).life, 20 - damage,
            "{{R}} plus {extra} generic funds X={damage}");
    }
}

// ── Kessig Wolf Run ──────────────────────────────────────────

/// Kessig Wolf Run with {1}{R}{G} funds X = 1, granting +1/+0 and trample.
#[test]
fn kessig_wolf_run_grants_power_and_trample() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let wolf_run = named_permanent(&mut state, &reg, "Kessig Wolf Run", P0);
    let creature = ready_creature(&mut state, P0, 3, 3);

    // {1}{R}{G} in the pool: {R}{G} pays the non-X portion, leaving 1
    // colorless that we'll allocate to X via the funding prompt.
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 1);
    state.get_player_mut(P0).mana_pool.add(ManaType::Red, 1);
    state.get_player_mut(P0).mana_pool.add(ManaType::Green, 1);

    let activated = activate(&state, &reg, wolf_run, 1, vec![Target::Object(creature)]);
    let new_state = resolve_funding_max(&activated, &reg);

    // Creature should have +1/+0 until end of turn (base 3/3 → 4/3).
    assert_eq!(new_state.effective_power(creature, &reg).unwrap(), 4);
    assert_eq!(new_state.effective_toughness(creature, &reg).unwrap(), 3);

    // Creature should have trample.
    assert!(new_state.has_keyword(creature, Keyword::Trample, &reg));
}

/// Kessig Wolf Run taps for colorless mana.
#[test]
fn kessig_wolf_run_taps_for_mana() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let wolf_run = named_permanent(&mut state, &reg, "Kessig Wolf Run", P0);

    // Activate mana ability.
    let new_state = engine::submit_action(
        &state,
        &Action::ActivateManaAbility {
            object_id: wolf_run,
            ability_index: 0,
        },
        &reg,
    );

    assert_eq!(new_state.get_player(P0).mana_pool.get(ManaType::Colorless), 1);
}

// ── Snapcaster Mage ──────────────────────────────────────────

/// Snapcaster Mage grants flashback to an instant/sorcery in graveyard.
#[test]
fn snapcaster_mage_grants_flashback() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // Put Lightning Bolt in P0's graveyard.
    let bolt = named_card_in_graveyard(&mut state, &reg, "Lightning Bolt", P0);

    // Cast Snapcaster Mage (resolve immediately for ETB trigger).
    let snap = castable_spell(&mut state, &reg, "Snapcaster Mage", P0);
    let mut new_state = cast_onto_stack(&state, &reg, snap, vec![]);
    mtg_engine::stack::resolve_top_of_stack(&mut new_state, &reg);

    mtg_engine::triggers::process_triggers(&mut new_state, &reg);

    // The grant is asserted through the engine offering the cast, not by
    // finding the `GrantFlashback` entry: the entry existing and the engine
    // honouring it are two different claims.
    new_state.get_player_mut(P0).mana_pool.add(ManaType::Red, 1);
    assert!(can_cast(&new_state, &reg, bolt),
        "Snapcaster Mage should let Lightning Bolt be cast from the graveyard for {{R}}");
}


/// Issue #128: an alternative cost is a CHOICE made as part of casting
/// (CR 601.2b, 118.9). When the normal cost is also payable, both ways to
/// cast must reach the player — as expanded actions AND as collapsed
/// CastableSpell entries (the CLI/LLM menus build rows from the latter, and
/// used to drop the Rooftop Storm '{0}' way entirely).
#[test]
fn rooftop_storm_offers_both_ways_to_cast_when_both_are_payable() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    named_permanent(&mut state, &reg, "Rooftop Storm", P0);
    let corpse = spell_in_hand(&mut state, &reg, "Walking Corpse", P0);
    // {1}{B} affordable normally.
    state.get_player_mut(P0).mana_pool.add(ManaType::Black, 1);
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 1);

    let legal = mtg_engine::engine::legal_actions(&state, &reg);
    let normal = legal.actions.iter().any(|a| matches!(a,
        Action::CastSpell { object_id, alternative_cost: None, .. } if *object_id == corpse));
    let alt = legal.actions.iter().any(|a| matches!(a,
        Action::CastSpell { object_id, alternative_cost: Some(_), .. } if *object_id == corpse));
    assert!(normal && alt, "both cast actions are offered");

    let entries: Vec<_> = legal.castable_spells.iter()
        .filter(|cs| cs.object_id == corpse)
        .collect();
    assert_eq!(entries.len(), 2, "one collapsed entry per way to cast");
    assert!(entries.iter().any(|cs| cs.alternative_cost.is_none()));
    let alt_entry = entries.iter().find(|cs| cs.alternative_cost.is_some())
        .expect("the alternative-cost entry exists");
    assert!(alt_entry.tap_plan.is_empty(),
        "'without paying its mana cost' taps nothing: {:?}", alt_entry.tap_plan);
}
