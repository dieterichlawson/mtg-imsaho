//! Copy effects: what gets copied, what may be chosen, and which abilities
//! trigger when the copy arrives.
//!
//! CR 707.2 defines the copiable values; CR 614.12 says a permanent that
//! "enters as a copy" enters already bearing them, so the abilities that
//! trigger on it entering are the COPIED creature's; and CR 115.1 says an
//! effect targets only where the word "target" appears — so "a copy of any
//! creature on the battlefield" is a choice, not a target.

mod common;
use common::*;
use mtg_engine::actions::{Action, ResolvedChoice, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::state::GameState;
use mtg_engine::triggers::{PendingTrigger, TriggerEvent, TriggerSource};
use mtg_engine::types::*;

/// Bring an Evil Twin in as a copy of `victim`, through the real entering
/// path: the choice is answered first (CR 614.12a), and the copy is applied
/// as the permanent enters.
fn twin_copying(state: &mut GameState, reg: &CardRegistry, victim: ObjectId) -> ObjectId {
    enters_as_copy_of(state, reg, "Evil Twin", P0, Some(victim))
}

// ── Evil Twin: choosing is not targeting ─────────────────────────

/// CR 115.1: hexproof and protection restrict TARGETING. Evil Twin's copy is
/// a choice (CR 614.12a), so an opponent's hexproof creature is fair game.
#[test]
fn evil_twin_may_copy_a_hexproof_creature_it_could_not_target() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let hexproof = named_permanent(&mut state, &reg, "Walking Corpse", P1);
    let twin = spell_in_hand(&mut state, &reg, "Evil Twin", P0);
    state.until_end_of_turn.push(mtg_engine::state::TemporaryEffect::GrantKeyword {
        target: hexproof, keyword: Keyword::Hexproof,
    });
    assert!(state.has_keyword(hexproof, Keyword::Hexproof, &reg), "test precondition");

    // Start the entry and let the engine raise the choice, so this covers the
    // real candidate list rather than a helper in isolation.
    state.move_object(twin, Zone::Battlefield, &reg);
    mtg_engine::replacement::process_pending_entry_choices(&mut state, &reg);

    let options = match &state.awaiting_action {
        Some(mtg_engine::state::AwaitingAction::ResolutionChoice {
            choice: mtg_engine::state::ResolutionChoiceKind::ChooseTarget { options, .. }, ..
        }) => options.clone(),
        other => panic!("Evil Twin should offer a copy choice, got {other:?}"),
    };

    assert!(options.contains(&Target::Object(hexproof)),
        "an opponent's hexproof creature can't be TARGETED but can be chosen \
         to copy — 'any creature on the battlefield' has no 'target' in it; \
         offered {options:?}");
}

/// A generic token's printed keywords live on the object, not in the
/// registry, so copying one used to drop them.
#[test]
fn copying_a_token_preserves_its_keywords() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let token = *state.create_token_with_subtypes(
        "Spirit", P1, 1, 1, vec![Color::White], vec![CardType::Creature],
        vec![Keyword::Flying], vec!["Spirit".into()], &reg)
        .first().expect("token created");
    assert!(state.has_keyword(token, Keyword::Flying, &reg), "test precondition");

    let twin = twin_copying(&mut state, &reg, token);

    assert!(state.has_keyword(twin, Keyword::Flying, &reg),
        "the copy has the token's flying — a generic token has no registry \
         entry, so its printed keywords are the ones on the object");
}

/// CR 614.12: the permanent enters as the copy, so the copied creature's
/// enters-the-battlefield ability is the one that triggers.
#[test]
fn a_copy_fires_the_copied_creatures_etb_ability() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // Fiend Hunter's ETB exiles a creature — an unmistakable ability.
    let hunter = named_permanent(&mut state, &reg, "Fiend Hunter", P1);

    let twin = twin_copying(&mut state, &reg, hunter);
    // The entering event is collected by the engine's own trigger pass.
    mtg_engine::triggers::collect_triggers(&mut state, &reg);

    // The permanent entered already bearing the copied card's abilities, so
    // the ordinary entering event raises the copied creature's trigger.
    let queued = state.pending_trigger_pushes_ap.iter()
        .chain(state.pending_trigger_pushes_nap.iter())
        .chain(state.pending_triggers.iter())
        .any(|t| matches!(t,
            PendingTrigger { source: TriggerSource { id: object_id, .. }, event: TriggerEvent::SelfEntered, .. }
            if *object_id == twin))
        || state.stack.iter().any(|e| matches!(e,
            mtg_engine::state::StackEntry::Trigger(t) if t.source.id == twin));
    assert!(queued,
        "entering as a copy of a creature with an enters-the-battlefield \
         ability must raise that ability for the copy (CR 614.12)");
}

/// Copying something with no ETB ability raises nothing.
#[test]
fn a_copy_of_a_vanilla_creature_raises_no_etb_trigger() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let vanilla = named_permanent(&mut state, &reg, "Walking Corpse", P1);

    state.pending_triggers.clear();
    let _twin = twin_copying(&mut state, &reg, vanilla);

    assert!(state.pending_triggers.is_empty(),
        "Walking Corpse has no enters-the-battlefield ability, so nothing \
         should be queued; got {:?}", state.pending_triggers);
}

// ── Cackling Counterpart ─────────────────────────────────────────

/// The basic case, which had no coverage at all: a token copy of a creature
/// you control, with the copied creature's characteristics.
#[test]
fn cackling_counterpart_creates_a_token_copy() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let original = named_permanent(&mut state, &reg, "Avacyn's Pilgrim", P0);
    let spell = castable_spell(&mut state, &reg, "Cackling Counterpart", P0);
    let state = cast_and_resolve(&state, &reg, spell, vec![Target::Object(original)]);

    let copies: Vec<&mtg_engine::state::GameObject> = state.objects.values()
        .filter(|o| o.is_token && o.zone == Zone::Battlefield)
        .collect();
    assert_eq!(copies.len(), 1, "exactly one token copy should exist");

    let token = copies[0].id;
    assert_eq!(state.name_of(token, &reg), "Avacyn's Pilgrim",
        "the token copies the creature's name");
    assert!(state.has_subtype(token, "Human", &reg),
        "and its subtypes; subtypes_of = {:?}", state.subtypes_of(token, &reg));
    assert_eq!(state.effective_power(token, &reg), state.effective_power(original, &reg),
        "and its power");
}

/// The token is a copy of the card, so the copied creature's ETB ability
/// triggers when the token enters.
#[test]
fn a_token_copy_fires_the_copied_creatures_etb_ability() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let mentor = named_permanent(&mut state, &reg, "Mentor of the Meek", P0);
    let original = named_permanent(&mut state, &reg, "Avacyn's Pilgrim", P0);

    // A 1/1 token entering under P0's control satisfies Mentor's condition.
    state.stack.clear();
    let token = state.create_token_copy(original, P0, &reg);
    assert_eq!(state.name_of(token, &reg), "Avacyn's Pilgrim", "test precondition");
    mtg_engine::triggers::collect_triggers(&mut state, &reg);

    let mentor_triggered = state.stack.iter().any(|e| matches!(e,
        mtg_engine::state::StackEntry::Trigger(
            PendingTrigger {
                source: TriggerSource { id: watcher_id, .. },
                event: TriggerEvent::CreatureEntered { .. },
                ..
            })
        if *watcher_id == mentor));
    assert!(mentor_triggered,
        "a token copy entering the battlefield is a creature entering, and \
         watchers must see it");
}


/// A copy takes the source's colours. When the source is a card, they come
/// from its face; when the source is a token, they live on the object — two
/// different places for `create_token_copy` to read from, so both are checked.
#[test]
fn a_token_copy_takes_its_sources_colors_from_wherever_they_live() {
    let reg = registry();

    // From a card's face.
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let bears = named_permanent(&mut state, &reg, "Grizzly Bears", P0);
    let cc = castable_spell(&mut state, &reg, "Cackling Counterpart", P0);
    let state = cast_and_resolve(&state, &reg, cc, vec![Target::Object(bears)]);
    let token = find_token_named(&state, "Grizzly Bears").expect("token copy exists");
    // Through the accessor: a copy of a card reads its colours from the
    // card's face, so the object-level list (the granted half) stays empty.
    assert_eq!(state.colors_of(token, &reg), vec![Color::Green],
        "the copy of a green Bear is green — an empty colour list is the bug \
         this catches, and so is the wrong colour");

    // From a token's own object.
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let zombie = state.create_token_with_subtypes(
        "Zombie", P0, 2, 2, vec![Color::Black], vec![CardType::Creature],
        vec![], vec!["Zombie".to_string()], &reg)[0];
    let copy = state.create_token_copy(zombie, P0, &reg);
    let copy_obj = state.get_object(copy).expect("copy token exists");

    assert_eq!((copy_obj.power, copy_obj.toughness), (Some(2), Some(2)), "a copy of a 2/2 is a 2/2");
    assert!(copy_obj.card_types.contains(&CardType::Creature),
        "card types carry over, got {:?}", copy_obj.card_types);
    assert!(copy_obj.subtypes.contains(&"Zombie".to_string()),
        "subtypes carry over, got {:?}", copy_obj.subtypes);
    assert!(copy_obj.colors.contains(&Color::Black),
        "and colour, got {:?}", copy_obj.colors);
}

/// CR 707.2: a copy takes copiable values only — never what an effect has
/// since done to the permanent. Olivia Voldaren's "it becomes a Vampire" is
/// such an effect, and it is not copied, whether the creature it points at is
/// a card or a token.
///
/// A token used to be the exception by accident: its printed types and its
/// grants shared one vector, so `create_token_copy` and `printed_subtypes_of`
/// both handed the granted Vampire to the copy.
#[test]
fn a_copy_does_not_take_a_creature_type_granted_after_printing() {
    let reg = registry();

    // The source is a token.
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let zombie = state.create_token_with_subtypes(
        "", P0, 2, 2, vec![Color::Black], vec![CardType::Creature],
        vec![], vec!["Zombie".to_string()], &reg)[0];
    state.get_object_mut(zombie).unwrap().subtypes.push("Vampire".to_string());
    assert!(state.has_subtype(zombie, "Vampire", &reg), "test precondition");

    let copy = state.create_token_copy(zombie, P0, &reg);
    assert!(state.has_subtype(copy, "Zombie", &reg),
        "the printed type is copied, got {:?}", state.subtypes_of(copy, &reg));
    assert!(!state.has_subtype(copy, "Vampire", &reg),
        "a granted type is not copiable (CR 707.2), got {:?}", state.subtypes_of(copy, &reg));
    assert_eq!(state.get_object(copy).unwrap().name, "Zombie Token");

    // The source is a card, which has always worked — the two must agree.
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let bears = named_permanent(&mut state, &reg, "Grizzly Bears", P0);
    state.get_object_mut(bears).unwrap().subtypes.push("Vampire".to_string());
    let copy = state.create_token_copy(bears, P0, &reg);
    assert!(state.has_subtype(copy, "Bear", &reg),
        "the printed type is copied, got {:?}", state.subtypes_of(copy, &reg));
    assert!(!state.has_subtype(copy, "Vampire", &reg),
        "a granted type is not copiable (CR 707.2), got {:?}", state.subtypes_of(copy, &reg));
}

// ── Evil Twin's "except it has..." clause ────────────────────────


/// "You may have this creature enter as a copy of any creature on the
/// battlefield, except it has '{U}{B}, {T}: Destroy target creature with the
/// same name as this creature.'"
///
/// The granted ability comes from the "except it has" clause, which only
/// applies once a copy is actually made. Ruling: "You can choose not to copy
/// anything. In that case, Evil Twin enters as a 0/0 creature" — with no
/// destroy ability.
///
/// The previous version asserted `!(has_marker && has_choice)`, which is
/// satisfied by either half being false — including by an Evil Twin that never
/// offered a choice at all. Both halves are asserted separately now.
#[test]
fn evil_twin_is_not_marked_as_a_copy_until_the_choice_is_made() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    ready_creature(&mut state, P1, 3, 3);
    let twin = spell_in_hand(&mut state, &reg, "Evil Twin", P0);
    state.move_object(twin, Zone::Battlefield, &reg);
    mtg_engine::replacement::process_pending_entry_choices(&mut state, &reg);

    assert!(state.awaiting_action.is_some(),
        "with a creature on the battlefield, the copy choice must be offered");
    assert_eq!(state.get_object(twin).unwrap().zone, Zone::Hand,
        "and the permanent does not enter until it is answered (CR 614.12a)");
    assert!(state.get_object(twin).is_some_and(|o| o.printed_as.is_none()),
        "so nothing has been copied, and the 'except it has' ability is not \
         granted yet");
}

/// After the copy, the granted ability is still reachable — the copy changes
/// which card the permanent's abilities are looked up from, and the "except it
/// has" clause has to survive that.
#[test]
fn evil_twin_keeps_its_granted_ability_after_copying() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let victim = named_permanent(&mut state, &reg, "Grizzly Bears", P1);
    let twin = spell_in_hand(&mut state, &reg, "Evil Twin", P0);
    state.move_object(twin, Zone::Battlefield, &reg);
    mtg_engine::replacement::process_pending_entry_choices(&mut state, &reg);

    assert!(state.awaiting_action.is_some(), "the copy choice is offered");
    state = mtg_engine::engine::submit_action(&state, &Action::ResolveChoice {
        choice: mtg_engine::actions::ResolvedChoice::ChosenTarget(Some(Target::Object(victim))),
    }, &reg);

    // It entered this turn; the ability taps, so let it settle (CR 302.6).
    state.get_object_mut(twin).unwrap().summoning_sick = false;
    add_mana(&mut state, P0, &[(ManaType::Blue, 1), (ManaType::Black, 1)]);
    assert!(offers_ability_of(&state, &reg, twin),
        "{{U}}{{B}}, {{T}}: Destroy target creature with the same name — the \
         ability is granted by the copy effect, not by the copied card, so \
         looking abilities up from the new card_id must not lose it");
}

/// And activating it does what the granted ability says.
///
/// Offering the ability and dispatching it are two lookups. The permanent's
/// `card_id` is the COPIED card now, so the ability has to be dispatched to
/// the card whose copy effect granted it (CR 707.9a) — `printed_as`, which
/// for a plain enters-as-a-copy is just the printed card remembered for the
/// zone-change revert, and only for a card that grants abilities to its
/// copies is it the dispatch target. Sending the activation to the copied
/// card instead resolves a Grizzly Bears' abilities, which are none: the
/// mana is spent, the permanent taps, and nothing happens.
#[test]
fn activating_evil_twins_granted_ability_destroys_the_creature_it_names() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let victim = named_permanent(&mut state, &reg, "Grizzly Bears", P1);
    let twin = spell_in_hand(&mut state, &reg, "Evil Twin", P0);
    state.move_object(twin, Zone::Battlefield, &reg);
    mtg_engine::replacement::process_pending_entry_choices(&mut state, &reg);
    let mut state = mtg_engine::engine::submit_action(&state, &Action::ResolveChoice {
        choice: mtg_engine::actions::ResolvedChoice::ChosenTarget(Some(Target::Object(victim))),
    }, &reg);
    assert_eq!(state.name_of(twin, &reg), "Grizzly Bears", "test precondition");

    state.get_object_mut(twin).unwrap().summoning_sick = false;
    add_mana(&mut state, P0, &[(ManaType::Blue, 1), (ManaType::Black, 1)]);

    let after = activate_offered(&state, &reg, twin, Some(Target::Object(victim)));

    assert_eq!(after.get_object(victim).map(|o| o.zone), Some(Zone::Graveyard),
        "the creature with the same name is destroyed");
    assert_eq!(after.get_object(twin).map(|o| o.zone), Some(Zone::Battlefield),
        "and the Twin, which shares that name, is not: the ability targets");
}

/// CR 614.12a: "enter as a copy" is a replacement effect, so the permanent is
/// already the copy when it arrives — and until the choice is answered it has
/// not arrived at all. Evil Twin's printed body is 0/0, which SBA 704.5f
/// would destroy; there is no such window to protect any more, because the
/// deferred entry keeps the card out of the battlefield entirely.
#[test]
fn no_0_0_is_ever_exposed_while_the_copy_choice_is_pending() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // Something to copy, so the choice is not a silent no-op.
    let bear = ready_creature(&mut state, P1, 2, 2);

    // Enter through the real chokepoint, which defers the entry.
    let card_id = reg.get_id_by_name("Evil Twin").unwrap();
    let twin = state.create_object(card_id, P0, Zone::Hand, Some(0), Some(0));
    state.get_object_mut(twin).unwrap().name = "Evil Twin".into();
    state.move_object(twin, Zone::Battlefield, &reg);

    mtg_engine::sba::check_state_based_actions(&mut state, &reg);
    assert_eq!(state.get_object(twin).map(|o| o.zone), Some(Zone::Hand),
        "nothing is on the battlefield for state-based actions to destroy");

    // Answering completes the entry, as the copy.
    mtg_engine::replacement::record_entry_choice(
        &mut state, twin, mtg_engine::state::EnterAsCopyChoice::Copy(bear), &reg);
    mtg_engine::sba::check_state_based_actions(&mut state, &reg);
    assert_eq!(state.get_object(twin).map(|o| o.zone), Some(Zone::Battlefield),
        "and what enters is a 2/2, which survives");
}

// ── CR 707.2: copiable values only ───────────────────────────────

/// Evil Twin's ruling: "Evil Twin copies exactly what was printed on the
/// original creature ... It doesn't copy ... any non-copy effects that have
/// changed its power, toughness, types, color, or so on."
///
/// Olivia Voldaren's "That creature becomes a Vampire in addition to its other
/// types" is exactly such an effect, and it is implemented by writing
/// `obj.subtypes` — the same object vector that stands in for *printed*
/// subtypes on a token. The copy used to read that vector directly, so it
/// picked up the granted Vampire type along with the real ones.
#[test]
fn a_copy_does_not_pick_up_a_subtype_granted_by_a_non_copy_effect() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // A real card with a registry face, so `printed_subtypes_of` has a face to
    // read. Ambush Viper is a Snake.
    let victim = named_permanent(&mut state, &reg, "Ambush Viper", P1);
    assert!(state.has_subtype(victim, "Snake", &reg), "printed subtype");

    // Olivia grants the Vampire type by writing the object vector.
    state.get_object_mut(victim).unwrap().subtypes.push("Vampire".into());
    assert!(state.has_subtype(victim, "Vampire", &reg), "granted subtype is live");

    let twin = twin_copying(&mut state, &reg, victim);

    assert!(state.has_subtype(twin, "Snake", &reg),
        "the copy has the printed subtypes");
    assert!(!state.has_subtype(twin, "Vampire", &reg),
        "but not one a non-copy effect granted to the original");
}

/// The same rule for colors. Grimoire of the Dead's "becomes black" is a
/// non-copy effect written into `obj.colors`.
#[test]
fn a_copy_does_not_pick_up_a_color_granted_by_a_non_copy_effect() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // Ambush Viper is green ({1}{G}).
    let victim = named_permanent(&mut state, &reg, "Ambush Viper", P1);
    state.get_object_mut(victim).unwrap().colors.push(Color::Black);
    assert!(state.colors_of(victim, &reg).contains(&Color::Black),
        "granted colour is live");

    let twin = twin_copying(&mut state, &reg, victim);

    assert!(state.colors_of(twin, &reg).contains(&Color::Green),
        "the copy is the printed colour");
    assert!(!state.colors_of(twin, &reg).contains(&Color::Black),
        "but not one a non-copy effect granted to the original");
}

/// The token case the object vectors exist for must keep working: a token has
/// no registry face, so its object vectors ARE its printed characteristics.
#[test]
fn a_copy_of_a_token_still_takes_the_tokens_printed_characteristics() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let ids = state.create_token_with_subtypes(
        "Spirit", P1, 1, 1, vec![Color::White], vec![CardType::Creature],
        vec![Keyword::Flying], vec!["Spirit".into()], &reg);
    let token = ids[0];

    let twin = twin_copying(&mut state, &reg, token);

    assert!(state.has_subtype(twin, "Spirit", &reg), "token subtypes still copied");
    assert!(state.has_keyword(twin, Keyword::Flying, &reg), "and its keywords");
    assert_eq!(state.effective_power(twin, &reg), Some(1));
    assert!(!state.get_object(twin).unwrap().is_token,
        "copying a token does not make Evil Twin a token");
}

/// CR 707.8a: a token copy of a transforming permanent is a transforming
/// token with both faces, so Cackling Counterpart's copy of Bloodline Keeper
/// is offered `{B}: Transform` and it works. Both halves used to refuse a
/// token, on the pre-2021 rule that it has only the copied face (#1060).
#[test]
fn a_token_copy_of_bloodline_keeper_can_transform() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let keeper = named_permanent(&mut state, &reg, "Bloodline Keeper", P0);

    // A token copy of it, as Cackling Counterpart would make.
    let ids = state.create_token_with_subtypes(
        "Bloodline Keeper", P0, 3, 3, vec![Color::Black], vec![CardType::Creature],
        vec![Keyword::Flying], vec!["Vampire".into()], &reg);
    let token = ids[0];
    state.get_object_mut(token).unwrap().card_id =
        state.get_object(keeper).unwrap().card_id;

    // Five Vampires so the ability's own condition is satisfied.
    for _ in 0..4 {
        let v = ready_creature(&mut state, P0, 1, 1);
        state.get_object_mut(v).unwrap().subtypes = vec!["Vampire".into()];
    }

    let behavior = reg.get(state.get_object(token).unwrap().card_id).unwrap();
    let abilities = behavior.activated_abilities(&state, token, &reg);
    assert!(abilities.iter().any(|a| a.description.contains("Transform")),
        "a token copy is offered its transform: {:?}",
        abilities.iter().map(|a| &a.description).collect::<Vec<_>>());

    behavior.resolve_activated_ability(&mut state, token, 1, &[], &reg);
    assert!(state.get_object(token).unwrap().is_transformed,
        "CR 707.8a: a token copy of a DFC transforms");
    assert_eq!(state.name_of(token, &reg), "Lord of Lineage");
}

/// A copy of a real card takes the card's colors, which for a card with no
/// color indicator derive from its mana cost (CR 202.2). Walking Corpse costs
/// {1}{B}: the copy is black — via the cost-derivation path, not a runtime
/// grant (those are covered elsewhere).
#[test]
fn a_copy_derives_the_copied_cards_colors_from_its_cost() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let victim = named_permanent(&mut state, &reg, "Walking Corpse", P1);
    let twin = twin_copying(&mut state, &reg, victim);

    let colors = &state.get_object(twin).unwrap().colors;
    assert_eq!(colors, &vec![Color::Black],
        "the copy's color comes from the copied card's {{1}}{{B}} cost");
}

// ── A token copy is a permanent entering the battlefield ─────────

/// CR 614.1c and CR 707.2: a token created as a copy of a card still ENTERS
/// the battlefield, so a replacement effect that applies as it enters applies
/// to it — and may make it a copy of something else. Essence of the Wild,
/// "creatures you control enter the battlefield as copies of Essence of the
/// Wild", is that effect, and its answer is the one that has to survive.
///
/// The seed that found this (#473) ran Back from the Brink under a stolen
/// Essence of the Wild: the token was built as a Village Ironsmith, the
/// entering replacement made it an Essence of the Wild, and the creation then
/// stamped the exiled card's id back over the top. What was left named one
/// card in its cache and another on its face — the CR 707.8 invariant the
/// fuzzer trips — and carried the abilities the rules had just replaced away.
#[test]
fn a_token_copy_entering_under_essence_of_the_wild_is_an_essence_of_the_wild() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // The card Back from the Brink exiles, in the graveyard as it was there.
    let ironsmith = named_card_in_graveyard(&mut state, &reg, "Village Ironsmith", P0);
    named_permanent(&mut state, &reg, "Essence of the Wild", P0);

    let token = state.create_token_copy(ironsmith, P0, &reg);
    state.trigger_event_index = state.events.len();

    assert_eq!(state.name_of(token, &reg), "Essence of the Wild",
        "the entering replacement decides what the token is");
    assert_eq!(state.get_object(token).unwrap().name, "Essence of the Wild",
        "and the name cache says the same thing the face does (CR 707.8)");
    assert_eq!(
        (state.effective_power(token, &reg), state.effective_toughness(token, &reg)),
        (Some(6), Some(6)),
        "an Essence of the Wild is a 6/6, not a 1/1 Village Ironsmith");
    assert_eq!(
        state.get_object(token).unwrap().card_id,
        reg.get_id_by_name("Essence of the Wild").unwrap(),
        "the card id is what every ability, trigger and replacement lookup \
         reads, so it is what makes the object a copy");
    // The fuzzer's own oracle, which is how this was found. (The rest of
    // `check_core` is not asserted here: a card put into a graveyard by hand
    // on turn 1 trips unrelated clauses about how it got there.)
    let violations = mtg_engine::invariants::check_core(&state, &reg);
    assert!(!violations.iter().any(|v| v.contains("name cache")),
        "the CR 707.8 name-cache clause must not fire: {violations:?}");
}

/// The other half of the same mechanism: with nothing replacing the entry, a
/// token copy is still a copy of the card it was made from — face, legend
/// flag and all. Handing the copied card in at creation rather than stamping
/// it afterwards must not lose it.
#[test]
fn a_token_copy_of_a_legendary_card_keeps_its_face_and_its_legend_flag() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let grimgrin = named_permanent(&mut state, &reg, "Grimgrin, Corpse-Born", P0);
    let token = state.create_token_copy(grimgrin, P0, &reg);

    assert_eq!(state.name_of(token, &reg), "Grimgrin, Corpse-Born");
    assert_eq!(
        state.get_object(token).unwrap().card_id,
        reg.get_id_by_name("Grimgrin, Corpse-Born").unwrap(),
        "the copy carries the copied card");
    assert!(state.get_object(token).unwrap().is_legendary,
        "legendary is copiable (CR 707.2), and the legend rule reads this flag");
}

/// CR 707.9a: the view says what the permanent HAS, not what its face prints.
///
/// A permanent that entered as a copy shows the copied card's oracle text,
/// and that text is the copied card's alone. The `i` detail screen printed
/// it and nothing else, so an Evil Twin clone's destroy ability was offered
/// in the action menu one keypress away and absent from its own card text —
/// and the clone and the creature it copied, same name, same P/T, different
/// ability sets, read identically (issue #501).
///
/// The guard in the other direction is issue #93's: a plain enters-as-copy
/// remembers its printed card in `printed_as` too, and reading abilities
/// off it handed an Essence of the Wild copy its printed card's own
/// abilities back.
#[test]
fn the_view_carries_an_ability_the_copy_effect_granted() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let victim = named_permanent(&mut state, &reg, "Grizzly Bears", P1);
    let twin = twin_copying(&mut state, &reg, victim);

    let view = mtg_engine::view::GameView::for_player(&state, P0, &reg);
    let seen = |id: ObjectId| view.battlefield.iter()
        .find(|p| p.object_id == id).expect("on the battlefield").clone();

    let clone = seen(twin);
    assert_eq!(clone.name, "Grizzly Bears", "it is showing the copied card");
    assert!(clone.granted_abilities.iter().any(|a| a.contains("Destroy target creature")),
        "the 'except it has' ability is the permanent's: {:?}", clone.granted_abilities);
    assert!(!clone.oracle_text.contains("Destroy target creature"),
        "and it is not in the copied card's printed text, which is why it needs \
         a field of its own: {:?}", clone.oracle_text);

    assert!(seen(victim).granted_abilities.is_empty(),
        "the creature it copied has no such ability");
}

/// Issue #93's half: `printed_as` alone is not the question. For a plain
/// enters-as-copy it only remembers what the permanent is printed as, so
/// reading abilities off it would hand the copy its printed card's own back.
#[test]
fn a_plain_enters_as_copy_is_granted_nothing_by_its_printed_card() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let essence = castable_spell(&mut state, &reg, "Essence of the Wild", P0);
    let mut state = cast_and_resolve(&state, &reg, essence, vec![]);

    // Daybreak Ranger has a printed activated ability, and enters as an
    // Essence copy — so its own card is what `printed_as` remembers.
    let ranger = castable_spell(&mut state, &reg, "Daybreak Ranger", P0);
    let state = cast_and_resolve(&state, &reg, ranger, vec![]);
    assert_eq!(state.get_object(ranger).unwrap().name, "Essence of the Wild",
        "test precondition: the Ranger entered as an Essence copy");

    let view = mtg_engine::view::GameView::for_player(&state, P0, &reg);
    let copy = view.battlefield.iter()
        .find(|p| p.object_id == ranger).expect("on the battlefield");

    assert!(copy.granted_abilities.is_empty(),
        "no copy effect granted it anything — `printed_as` here only \
         remembers what it is printed as: {:?}", copy.granted_abilities);
}

// ── An ability had by copying is an ability ──────────────────────

/// CR 707.9a: the ability a copy effect gives is the permanent's as much as
/// what it copied is, so a land that has one is tapped for mana after a land
/// that has nothing else to do. Only a creature can be an Evil Twin's copy
/// with the cards there are, and a creature is tapped later still, so the
/// land's is set here by hand.
#[test]
fn a_land_with_an_ability_it_copied_is_tapped_after_one_without() {
    let reg = registry();
    for given in [None, Some(0), Some(1)] {
        let mut state = game_at_step(Step::PrecombatMain, P0);
        let lands = [0, 1].map(|_| named_permanent(&mut state, &reg, "Forest", P0));
        let bears = named_permanent(&mut state, &reg, "Grizzly Bears", P0);
        let growth = spell_in_hand(&mut state, &reg, "Giant Growth", P0);
        if let Some(at) = given {
            state.get_object_mut(lands[at]).unwrap().copied_ability = reg.get_id_by_name("Evil Twin");
        }
        let plan = mtg_engine::engine::legal_actions(&state, &reg).actions.into_iter().find_map(|a| match a {
            Action::CastSpell { object_id, tap_plan, targets, .. } if object_id == growth && targets == [Target::Object(bears)] => Some(tap_plan),
            _ => None,
        }).expect("Giant Growth can be cast");
        let tapped: Vec<ObjectId> = plan.iter().map(|&(id, _)| id).collect();
        match given {
            None => assert_eq!(tapped.len(), 1),
            Some(at) => assert_eq!(tapped, [lands[1 - at]], "the land with an ability to use stays untapped"),
        }
    }
}

/// CR 113.7a: "if the source is no longer in the zone it's expected to be in
/// at that time, its last known information is used". A creature sacrificed
/// to pay for its own ability had the name it had by copying, and the card it
/// is in the graveyard has another: a Brain Weevil's "Sacrifice this
/// creature: Target player discards two cards" was said to be an Evil Twin's
/// ability, on the stack and in the log.
#[test]
fn the_ability_a_copy_was_sacrificed_for_goes_by_the_name_the_copy_had() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let weevil = named_permanent(&mut state, &reg, "Brain Weevil", P1);
    let twin = twin_copying(&mut state, &reg, weevil);

    let state = activate_onto_stack(&state, &reg, twin, Some(Target::Player(P1)));
    let card = state.get_object(twin).unwrap();
    assert_eq!((card.zone, card.name.as_str()), (Zone::Graveyard, "Evil Twin"), "the cost is paid");
    let view = mtg_engine::view::GameView::for_player(&state, P1, &reg);
    assert_eq!(view.stack.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["Brain Weevil ability"]);

    let state = resolve_activated(state, &reg);
    assert!(state.game_log.iter().any(|l| l.message == "Brain Weevil ability resolved"),
        "{:?}", state.game_log.iter().map(|l| &l.message).collect::<Vec<_>>());
}

/// The same of a triggered ability, "it deals 3 damage to any target" as the
/// creature dies: the log said the damage was an Evil Twin's.
#[test]
fn the_damage_of_a_copy_that_died_is_that_of_what_it_was() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let devils = named_permanent(&mut state, &reg, "Pitchburn Devils", P1);
    let twin = twin_copying(&mut state, &reg, devils);
    kill_by_damage(&mut state, &reg, twin);
    process_triggers_auto_target_opponent(&mut state, &reg);
    assert_eq!(state.get_player(P1).life, 17);
    let line = format!("Pitchburn Devils (#{}) dealt 3 damage to p1 (17)", twin.0);
    assert!(state.game_log.iter().any(|l| l.message == line),
        "{:?}", state.game_log.iter().map(|l| &l.message).collect::<Vec<_>>());
}

/// CR 707.2: a copy has "the copiable values", "as modified by other copy
/// effects". An Evil Twin that is itself a token (Back from the Brink) and
/// entered as a copy of a Spirit token is a Spirit token, and so is what
/// copies it. The copy was a blue 0/0 of no creature type and died at once:
/// it took what the Evil Twin token had been created as.
#[test]
fn a_copy_of_a_token_that_copied_a_token_is_that_token() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let spirit = a_spirit_token(&mut state, &reg);
    let card = spell_in_hand(&mut state, &reg, "Evil Twin", P0);
    state.move_object(card, Zone::Exile, &reg);
    state.create_token_copy(card, P0, &reg);
    mtg_engine::replacement::process_pending_entry_choices(&mut state, &reg);
    assert!(state.awaiting_action.is_some(), "what it enters as is asked");
    let choice = ResolvedChoice::ChosenTarget(Some(Target::Object(spirit)));
    let mut state = mtg_engine::engine::submit_action(&state, &Action::ResolveChoice { choice }, &reg);
    let twin = state.objects_in_id_order().iter().rfind(|o| o.is_token && o.zone == Zone::Battlefield).unwrap().id;
    assert_ne!(twin, spirit);
    is_a_spirit_token(&state, &reg, twin);

    let copy = state.create_token_copy(twin, P0, &reg);
    is_a_spirit_token(&state, &reg, copy);
}

/// The rest of the rule: "Other effects (including type-changing and
/// text-changing effects) ... are not copied." An Evil Twin that entered as
/// a copy of a Spirit token and is a Vampire besides by an Olivia Voldaren
/// is copied as a Spirit. The copy was a Vampire too.
#[test]
fn a_copy_of_a_copy_of_a_token_does_not_have_the_type_the_copy_was_given() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let spirit = a_spirit_token(&mut state, &reg);
    let twin = twin_copying(&mut state, &reg, spirit);
    state.get_object_mut(twin).unwrap().subtypes.push("Vampire".into());
    assert_eq!(state.subtypes_of(twin, &reg), ["Spirit", "Vampire"]);

    let copy = state.create_token_copy(twin, P0, &reg);
    is_a_spirit_token(&state, &reg, copy);
}

fn a_spirit_token(state: &mut GameState, reg: &CardRegistry) -> ObjectId {
    state.create_token_with_subtypes("Spirit Token", P0, 1, 1, vec![Color::White], vec![CardType::Creature],
        vec![Keyword::Flying], vec!["Spirit".into()], reg)[0]
}

fn is_a_spirit_token(state: &GameState, reg: &CardRegistry, id: ObjectId) {
    assert_eq!(state.obj_name(id), format!("Spirit Token (#{})", id.0));
    assert_eq!((state.effective_power(id, reg), state.effective_toughness(id, reg)), (Some(1), Some(1)));
    assert_eq!(state.subtypes_of(id, reg), ["Spirit"]);
    assert_eq!(state.colors_of(id, reg), [Color::White]);
    assert_eq!(state.card_types_of(id, reg), [CardType::Creature]);
    assert!(state.has_keyword(id, Keyword::Flying, reg));
}
