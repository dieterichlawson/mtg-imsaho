//! Tests for Innistrad werewolf double-faced cards.

mod common;
use common::*;
use mtg_engine::actions::{Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::types::*;

// ── Every werewolf, front face to back ────────────────────────────

/// Transforming does not make a new object (CR 701.27c) — it turns the same
/// permanent's other face up, and every characteristic the game reads must
/// come from that face afterwards.
///
/// Seven of these were written one card at a time, each asserting the back
/// face's printed numbers ("should be 7/7", "should be 3/2"). Those numbers
/// are already written down in the card file, so restating them proved
/// nothing about the engine; what needs checking is that the *accessors*
/// follow the face. This asserts each card against its own back-face data,
/// for every werewolf in the set at once.
#[test]
fn every_werewolf_reads_its_back_face_after_transforming() {
    let reg = registry();

    let werewolves: Vec<String> = reg.all_names().iter()
        .filter(|name| {
            reg.get_id_by_name(name)
                .and_then(|id| reg.get(id))
                .and_then(|b| b.back_face_data().map(|back| {
                    let front = b.card_data();
                    front.subtypes.iter().chain(back.subtypes.iter()).any(|s| s == "Werewolf")
                }))
                .unwrap_or(false)
        })
        .map(|n| (*n).to_string())
        .collect();
    assert!(werewolves.len() >= 8,
        "only {} werewolves found — this sweep has stopped covering the set",
        werewolves.len());

    for name in &werewolves {
        let mut state = game_at_step(Step::Upkeep, P0);
        let id = named_permanent(&mut state, &reg, name, P0);
        let behavior = reg.get(state.get_object(id).unwrap().card_id).unwrap();
        let front = behavior.card_data();
        let back = behavior.back_face_data().unwrap();

        // Front face first, so a card that never transformed cannot pass by
        // having had the back face's characteristics all along.
        assert_eq!(state.effective_power(id, &reg), front.power,
            "{name} does not start with its front-face power");
        assert_eq!(state.effective_toughness(id, &reg), front.toughness,
            "{name} does not start with its front-face toughness");

        // "At the beginning of each upkeep, if no spells were cast last turn,
        // transform this creature." No spells were cast, so it transforms.
        fire_step_trigger(&mut state, Step::Upkeep, &reg);

        let obj = state.get_object(id).unwrap();
        assert!(obj.is_transformed, "{name} did not transform on a quiet upkeep");
        assert_eq!(obj.name, back.name, "{name} kept its front-face name");
        assert_eq!(state.effective_power(id, &reg), back.power,
            "{name} kept its front-face power after transforming");
        assert_eq!(state.effective_toughness(id, &reg), back.toughness,
            "{name} kept its front-face toughness after transforming");

        for kw in &back.keywords {
            assert!(state.has_keyword(id, *kw, &reg),
                "{} did not pick up its back face's {kw:?}", back.name);
        }
        for kw in &front.keywords {
            if !back.keywords.contains(kw) {
                assert!(!state.has_keyword(id, *kw, &reg),
                    "{} kept {kw:?} from its front face", back.name);
            }
        }
        for sub in &back.subtypes {
            assert!(state.has_subtype(id, sub, &reg),
                "{} did not pick up its back face's {sub:?} subtype", back.name);
        }
        for sub in &front.subtypes {
            if !back.subtypes.contains(sub) {
                assert!(!state.has_subtype(id, sub, &reg),
                    "{} kept {sub:?} from its front face", back.name);
            }
        }
    }
}

// ── Reckless Waif ─────────────────────────────────────────────────

#[test]
fn reckless_waif_transforms_on_the_games_first_upkeep() {
    // "At the beginning of each upkeep, if no spells were cast last turn,
    // transform this creature." There is no first-turn exception in the
    // oracle text: with no previous turn, no spells were cast in it. (Twelve
    // werewolves each carried a private copy of the condition, and every copy
    // had invented `&& !state.is_first_turn`.)
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    state.is_first_turn = true;
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    let obj = state.get_object(waif).unwrap();
    assert!(obj.is_transformed,
        "no spells were cast last turn — there was no last turn — so the Waif transforms");
}

#[test]
fn reckless_waif_stays_human_when_spells_cast() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    state.num_spells_cast_last_turn.insert(P0, 1);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    let obj = state.get_object(waif).unwrap();
    assert!(!obj.is_transformed, "Should not transform when spells were cast");
}

#[test]
fn reckless_waif_transforms_back_when_two_spells_cast() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);

    // Through the engine's own transform, so the object ends up in the state a
    // real flip leaves it in rather than one the test invented — setting
    // `is_transformed` and `name` by hand walks straight past everything
    // `apply_transform` decides, including its CR 701.27d refusal for a single-faced clone.
    mtg_engine::cards::helpers::apply_transform(&mut state, waif, &reg);
    assert_eq!(state.get_object(waif).unwrap().name, "Merciless Predator", "test setup");

    // Set up: a player cast 2 spells last turn
    state.num_spells_cast_last_turn.insert(P0, 2);

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    let obj = state.get_object(waif).unwrap();
    assert!(!obj.is_transformed, "Should transform back when 2+ spells cast");
    assert_eq!(obj.name, "Reckless Waif");
    assert_eq!(state.effective_power(waif, &reg).unwrap(), 1);
}

/// The body and the colour it keeps, both faces. Three subtypes on the front,
/// one on the back.
#[test]
fn reckless_waif_is_a_red_1_1_human_rogue_that_becomes_a_red_3_2() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);
    assert_eq!(state.effective_power(waif, &reg), Some(1));
    assert_eq!(state.effective_toughness(waif, &reg), Some(1));
    assert_eq!(state.colors_of(waif, &reg), vec![Color::Red],
        "red from its {{R}} cost");
    for sub in ["Human", "Rogue", "Werewolf"] {
        assert!(state.has_subtype(waif, sub, &reg), "front face is a {sub}");
    }

    mtg_engine::cards::helpers::apply_transform(&mut state, waif, &reg);

    assert_eq!(state.get_object(waif).unwrap().name, "Merciless Predator");
    assert_eq!(state.effective_power(waif, &reg), Some(3));
    assert_eq!(state.effective_toughness(waif, &reg), Some(2));
    // CR 204.2: the back face has no mana cost, so this can only come from the
    // colour indicator. Without one it would be colourless.
    assert_eq!(state.colors_of(waif, &reg), vec![Color::Red],
        "red from its colour indicator");
    assert!(state.has_subtype(waif, "Werewolf", &reg));
    for sub in ["Human", "Rogue"] {
        assert!(!state.has_subtype(waif, sub, &reg),
            "the back face is a Werewolf and nothing else — not a {sub}");
    }
}

// ── Gatstaf Shepherd ──────────────────────────────────────────────

#[test]
fn gatstaf_shepherd_loses_intimidate_on_transform_back() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let shepherd = named_permanent(&mut state, &reg, "Gatstaf Shepherd", P0);

    // Transform to werewolf
    mtg_engine::cards::helpers::apply_transform(&mut state, shepherd, &reg);
    assert!(state.has_keyword(shepherd, Keyword::Intimidate, &reg));

    // Set up transform back
    state.num_spells_cast_last_turn.insert(P1, 2);
    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    assert!(!state.get_object(shepherd).unwrap().is_transformed);
    assert!(!state.has_keyword(shepherd, Keyword::Intimidate, &reg),
        "Gatstaf Shepherd should not have Intimidate");
}

/// CR 204.2: a transforming back face has no mana cost, so its colors come
/// from the color indicator printed beside its type line. Gatstaf Howler's is
/// green.
///
/// This is not decoration. The Howler's own intimidate reads "except by
/// artifact creatures and/or creatures that share a color with it", and with
/// the back face colorless nothing shares a color with it — only artifact
/// creatures could ever block, which is a strictly better card than the one
/// printed.
#[test]
fn gatstaf_howler_is_green_and_its_intimidate_lets_green_through() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareBlockers, P0);

    let howler = named_permanent(&mut state, &reg, "Gatstaf Shepherd", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, howler, &reg);
    assert_eq!(state.get_object(howler).unwrap().name, "Gatstaf Howler", "test setup");

    assert_eq!(state.colors_of(howler, &reg), vec![Color::Green],
        "the back face is green by its color indicator, not colorless");

    // A green creature shares a color and may block; a black one may not.
    let green = named_permanent(&mut state, &reg, "Darkthicket Wolf", P1);
    let black = named_permanent(&mut state, &reg, "Walking Corpse", P1);
    assert_eq!(state.colors_of(green, &reg), vec![Color::Green], "test setup");
    assert_eq!(state.colors_of(black, &reg), vec![Color::Black], "test setup");

    assert!(mtg_engine::combat::can_block_attacker(&state, green, howler, &reg),
        "a green creature shares a color with the Howler and can block it");
    assert!(!mtg_engine::combat::can_block_attacker(&state, black, howler, &reg),
        "a black creature shares no color with it and cannot");
}

/// And the front face, which does have a mana cost, still takes its color from
/// that cost — the indicator belongs to the back face only (CR 204.2).
#[test]
fn gatstaf_shepherd_is_green_from_its_mana_cost() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let shepherd = named_permanent(&mut state, &reg, "Gatstaf Shepherd", P0);

    assert_eq!(state.colors_of(shepherd, &reg), vec![Color::Green],
        "a {{1}}{{G}} cost makes the front face green");
}

// ── Village Ironsmith ─────────────────────────────────────────────

/// First strike is on **both** faces here — unlike Kruin Outlaw, where the
/// back face replaces it with double strike. The transform is +2/+0 and
/// nothing else.
#[test]
fn village_ironsmith_keeps_first_strike_across_the_transform() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let smith = named_permanent(&mut state, &reg, "Village Ironsmith", P0);
    assert_eq!(state.effective_power(smith, &reg), Some(1));
    assert_eq!(state.effective_toughness(smith, &reg), Some(1));
    assert!(state.has_keyword(smith, Keyword::FirstStrike, &reg));
    assert!(state.has_subtype(smith, "Human", &reg));

    mtg_engine::cards::helpers::apply_transform(&mut state, smith, &reg);

    assert_eq!(state.get_object(smith).unwrap().name, "Ironfang");
    assert_eq!(state.effective_power(smith, &reg), Some(3));
    assert_eq!(state.effective_toughness(smith, &reg), Some(1));
    assert!(state.has_keyword(smith, Keyword::FirstStrike, &reg),
        "Ironfang has first strike too — this is not a keyword the flip trades away");
    assert!(!state.has_subtype(smith, "Human", &reg));
}

// ── Villagers of Estwald ──────────────────────────────────────────

/// A vanilla body on both faces, so the body and the colour it keeps are the
/// whole card. Its back face is what several other tests reach for when they
/// need a Werewolf that stopped being a Human.
#[test]
fn villagers_of_estwald_is_a_green_2_3_that_becomes_a_green_4_6() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let villagers = named_permanent(&mut state, &reg, "Villagers of Estwald", P0);
    assert_eq!(state.effective_power(villagers, &reg), Some(2));
    assert_eq!(state.effective_toughness(villagers, &reg), Some(3));
    assert_eq!(state.colors_of(villagers, &reg), vec![Color::Green],
        "green from its {{2}}{{G}} cost");
    assert!(state.has_subtype(villagers, "Human", &reg));

    mtg_engine::cards::helpers::apply_transform(&mut state, villagers, &reg);

    assert_eq!(state.get_object(villagers).unwrap().name, "Howlpack of Estwald");
    assert_eq!(state.effective_power(villagers, &reg), Some(4));
    assert_eq!(state.effective_toughness(villagers, &reg), Some(6));
    // CR 204.2: the back face has no mana cost, so this can only come from the
    // colour indicator. Without one it would be colourless.
    assert_eq!(state.colors_of(villagers, &reg), vec![Color::Green],
        "green from its colour indicator");
    assert!(!state.has_subtype(villagers, "Human", &reg),
        "the back face is a Werewolf and no longer a Human");
}

// ── Hanweir Watchkeep ─────────────────────────────────────────────

#[test]
fn hanweir_watchkeep_loses_defender_gains_force_attack() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let watchkeep = named_permanent(&mut state, &reg, "Hanweir Watchkeep", P0);

    // Front face: Defender
    assert!(state.has_keyword(watchkeep, Keyword::Defender, &reg));
    assert_eq!(state.effective_power(watchkeep, &reg).unwrap(), 1);

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    // Back face (Bane of Hanweir): 5/5, no Defender, attacks each combat
    assert!(state.get_object(watchkeep).unwrap().is_transformed);
    assert_eq!(state.effective_power(watchkeep, &reg).unwrap(), 5);
    assert!(!state.has_keyword(watchkeep, Keyword::Defender, &reg),
        "Bane of Hanweir should not have Defender");

    // ForceAttack is a continuous effect on the back face
    assert!(state.has_effect(watchkeep, &|e| matches!(e, ContinuousEffect::ForceAttack { .. }), &reg), "Bane of Hanweir should have ForceAttack");
}

/// Put Bane of Hanweir — the back face — onto `owner`'s battlefield, ready to
/// attack.
fn bane_of_hanweir(
    state: &mut mtg_engine::state::GameState,
    reg: &mtg_engine::cards::CardRegistry,
    owner: PlayerId,
) -> ObjectId {
    let id = named_permanent(state, reg, "Hanweir Watchkeep", owner);
    mtg_engine::cards::helpers::apply_transform(state, id, reg);
    assert_eq!(state.get_object(id).unwrap().name, "Bane of Hanweir", "test setup");
    id
}

/// "This creature attacks each combat if able." The existing test asserts the
/// effect is *present*; this one asserts it reaches combat — the Bane is an
/// attacker even though its controller declared no attackers at all.
#[test]
fn bane_of_hanweir_attacks_whether_you_declare_it_or_not() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let bane = bane_of_hanweir(&mut state, &reg, P0);
    // A creature with no such effect, to show the force is `OnSelf` and not
    // dragging the whole board in with it.
    let bystander = ready_creature(&mut state, P0, 2, 2);

    submit_declare_attackers(&mut state, &[], &reg);

    let combat = state.combat.as_ref().expect("combat exists");
    assert!(combat.attackers.contains_key(&bane),
        "the Bane attacks each combat if able, declared or not");
    assert!(!combat.attackers.contains_key(&bystander),
        "and the effect is on itself only — it does not drag other creatures in");
}

/// "…if **able**." A creature that cannot attack is not forced to: the Bane
/// summoning-sick, and the Bane already tapped.
#[test]
fn bane_of_hanweir_is_not_forced_when_it_cannot_attack() {
    for (label, sick, tapped) in [("summoning sick", true, false), ("tapped", false, true)] {
        let reg = registry();
        let mut state = game_at_step(Step::DeclareAttackers, P0);

        let bane = bane_of_hanweir(&mut state, &reg, P0);
        {
            let obj = state.get_object_mut(bane).unwrap();
            obj.summoning_sick = sick;
            obj.tapped = tapped;
        }

        submit_declare_attackers(&mut state, &[], &reg);

        let attacking = state.combat.as_ref()
            .is_some_and(|c| c.attackers.contains_key(&bane));
        assert!(!attacking,
            "a {label} creature is not able to attack, so 'attacks each combat \
             if able' does not force it");
    }
}

/// The front face has Defender, so it cannot attack — and a "must attack"
/// effect could not make it, either.
#[test]
fn hanweir_watchkeep_cannot_attack_behind_its_defender() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);

    let watchkeep = named_permanent(&mut state, &reg, "Hanweir Watchkeep", P0);
    state.get_object_mut(watchkeep).unwrap().summoning_sick = false;
    assert!(state.has_keyword(watchkeep, Keyword::Defender, &reg), "test setup");

    assert!(!mtg_engine::combat::eligible_attackers(&state, P0, &reg).contains(&watchkeep),
        "a creature with defender is not an eligible attacker");

    submit_declare_attackers(&mut state, &[(watchkeep, P1)], &reg);

    let attacking = state.combat.as_ref()
        .is_some_and(|c| c.attackers.contains_key(&watchkeep));
    assert!(!attacking, "and declaring it anyway does not make it one");
}

// ── Tormented Pariah ──────────────────────────────────────────────

/// The last of the three sections in this file that were headers with nothing
/// under them. A vanilla body on both faces, so the body, the subtypes and the
/// colour it keeps are the whole card — and its front face carries three
/// subtypes, which is the part most easily dropped.
#[test]
fn tormented_pariah_is_a_red_3_2_human_warrior_that_becomes_a_red_6_4() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let pariah = named_permanent(&mut state, &reg, "Tormented Pariah", P0);
    assert_eq!(state.effective_power(pariah, &reg), Some(3));
    assert_eq!(state.effective_toughness(pariah, &reg), Some(2));
    assert_eq!(state.colors_of(pariah, &reg), vec![Color::Red],
        "red from its {{3}}{{R}} cost");
    for sub in ["Human", "Warrior", "Werewolf"] {
        assert!(state.has_subtype(pariah, sub, &reg), "front face is a {sub}");
    }

    mtg_engine::cards::helpers::apply_transform(&mut state, pariah, &reg);

    assert_eq!(state.get_object(pariah).unwrap().name, "Rampaging Werewolf");
    assert_eq!(state.effective_power(pariah, &reg), Some(6));
    assert_eq!(state.effective_toughness(pariah, &reg), Some(4));
    // CR 204.2: the back face has no mana cost, so this can only come from the
    // colour indicator. Without one it would be colourless.
    assert_eq!(state.colors_of(pariah, &reg), vec![Color::Red],
        "red from its colour indicator");
    assert!(state.has_subtype(pariah, "Werewolf", &reg));
    for sub in ["Human", "Warrior"] {
        assert!(!state.has_subtype(pariah, sub, &reg),
            "the back face is a Werewolf and nothing else — not a {sub}");
    }
}

// ── Grizzled Outcasts ─────────────────────────────────────────────

/// The plainest werewolf in the set: a vanilla body on both faces, so what
/// there is to get wrong is the body itself and the colour it keeps.
///
/// Its section here was an empty header — the card was only ever exercised
/// incidentally, by the two tests that flip several werewolves at once.
#[test]
fn grizzled_outcasts_is_a_green_4_4_that_becomes_a_green_7_7() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let outcasts = named_permanent(&mut state, &reg, "Grizzled Outcasts", P0);
    assert_eq!(state.effective_power(outcasts, &reg), Some(4));
    assert_eq!(state.effective_toughness(outcasts, &reg), Some(4));
    assert_eq!(state.colors_of(outcasts, &reg), vec![Color::Green],
        "green from its {{4}}{{G}} cost");
    assert!(state.has_subtype(outcasts, "Human", &reg), "Human on the front face");

    mtg_engine::cards::helpers::apply_transform(&mut state, outcasts, &reg);

    assert_eq!(state.get_object(outcasts).unwrap().name, "Krallenhorde Wantons");
    assert_eq!(state.effective_power(outcasts, &reg), Some(7));
    assert_eq!(state.effective_toughness(outcasts, &reg), Some(7));
    // CR 204.2: the back face has no mana cost, so this can only come from the
    // colour indicator. Without one it would be colourless.
    assert_eq!(state.colors_of(outcasts, &reg), vec![Color::Green],
        "green from its colour indicator");
    assert!(!state.has_subtype(outcasts, "Human", &reg),
        "the back face is a Werewolf and no longer a Human");
    assert!(state.has_subtype(outcasts, "Werewolf", &reg));
}

// ── Mayor of Avabruck ─────────────────────────────────────────────

#[test]
fn mayor_of_avabruck_buffs_humans_on_front_face() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    let human = named_permanent(&mut state, &reg, "Reckless Waif", P0);

    // Mayor gives other Humans +1/+1
    assert_eq!(state.effective_power(human, &reg).unwrap(), 2, "Reckless Waif should get +1/+1 from Mayor");
    assert_eq!(state.effective_toughness(human, &reg).unwrap(), 2);
    // Mayor doesn't buff itself
    assert_eq!(state.effective_power(mayor, &reg).unwrap(), 1);
}

#[test]
fn mayor_of_avabruck_transforms_and_buffs_werewolves() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    let other_wolf = named_permanent(&mut state, &reg, "Reckless Waif", P0);

    // Transform both
    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    // Mayor is now Howlpack Alpha (3/3), gives other Werewolves/Wolves +1/+1
    assert!(state.get_object(mayor).unwrap().is_transformed);
    assert_eq!(state.effective_power(mayor, &reg).unwrap(), 3);

    // Other werewolf should get the buff: Merciless Predator is 3/2 + 1/1 = 4/3
    assert!(state.get_object(other_wolf).unwrap().is_transformed);
    assert_eq!(state.effective_power(other_wolf, &reg).unwrap(), 4,
        "Merciless Predator should get +1/+1 from Howlpack Alpha");
    assert_eq!(state.effective_toughness(other_wolf, &reg).unwrap(), 3);
}

#[test]
fn howlpack_alpha_creates_wolf_token_on_end_step() {
    let reg = registry();
    let mut state = game_at_step(Step::EndStep, P0);
    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, mayor, &reg);
    assert_eq!(state.name_of(mayor, &reg), "Howlpack Alpha");

    fire_step_trigger(&mut state, Step::EndStep, &reg);

    // Should have created a 2/2 Wolf token
    assert_eq!(count_tokens_named(&state, "Wolf Token"), 1, "Howlpack Alpha should create one Wolf token");
    let wolf = find_token_named(&state, "Wolf Token").unwrap();
    assert_eq!(state.get_object(wolf).unwrap().power, Some(2));
    assert_eq!(state.get_object(wolf).unwrap().toughness, Some(2));
}

#[test]
fn howlpack_alpha_does_not_create_token_on_front_face() {
    let reg = registry();
    let mut state = game_at_step(Step::EndStep, P0);
    let _mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    // Front face (not transformed)

    fire_step_trigger(&mut state, Step::EndStep, &reg);

    assert_eq!(count_tokens_named(&state, "Wolf Token"), 0,
        "Front face Mayor should not create Wolf tokens");
}

#[test]
fn howlpack_alpha_does_not_create_token_on_opponents_end_step() {
    let reg = registry();
    // Active player is P1 (opponent), but Mayor belongs to P0
    let mut state = game_at_step(Step::EndStep, P1);
    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    // Transform to Howlpack Alpha
    mtg_engine::cards::helpers::apply_transform(&mut state, mayor, &reg);

    fire_step_trigger(&mut state, Step::EndStep, &reg);

    // Should NOT create a Wolf token on opponent's end step
    assert_eq!(count_tokens_named(&state, "Wolf Token"), 0,
        "Howlpack Alpha should not create Wolf tokens on opponent's end step");
}

#[test]
fn mayor_of_avabruck_does_not_transform_when_a_spell_was_cast() {
    // The condition is about spells, not about which turn it is: a single
    // spell cast last turn keeps the front face up, on turn one or any other.
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    state.is_first_turn = true;
    state.num_spells_cast_last_turn.insert(P0, 1);
    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    let obj = state.get_object(mayor).unwrap();
    assert!(!obj.is_transformed,
        "a spell was cast last turn, so Mayor of Avabruck stays human");
}

#[test]
fn howlpack_alpha_werewolf_wolf_creature_gets_only_plus_one() {
    // Ruling [2025-01-24]: A creature that is both a Werewolf and a Wolf will
    // only get +1/+1 from Howlpack Alpha's first ability.
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    // Transform to Howlpack Alpha
    mtg_engine::cards::helpers::apply_transform(&mut state, mayor, &reg);

    // Create a token that is both a Werewolf and a Wolf (2/2 base)
    let dual_id = state.create_token_with_subtypes(
        "Test Werewolf Wolf",
        P0,
        2, 2,
        vec![Color::Green],
        vec![CardType::Creature],
        vec![],
        vec!["Werewolf".into(), "Wolf".into()],
        &reg,
    )[0];

    // The creature should get exactly +1/+1 (not +2/+2) from Howlpack Alpha
    assert_eq!(state.effective_power(dual_id, &reg).unwrap(), 3,
        "Werewolf+Wolf creature should get only +1/+1 from Howlpack Alpha (not +2/+2)");
    assert_eq!(state.effective_toughness(dual_id, &reg).unwrap(), 3,
        "Werewolf+Wolf creature should get only +1/+1 from Howlpack Alpha (not +2/+2)");
}

// ── Daybreak Ranger ───────────────────────────────────────────────

#[test]
fn daybreak_ranger_has_activated_ability_on_front_face() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let ranger = named_permanent(&mut state, &reg, "Daybreak Ranger", P0);

    let abilities = reg.get(state.get_object(ranger).unwrap().card_id).unwrap()
        .activated_abilities(&state, ranger, &reg);
    assert_eq!(abilities.len(), 1);
    assert!(abilities[0].description.contains("flying"));
}

#[test]
fn nightfall_predator_has_fight_ability() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let ranger = named_permanent(&mut state, &reg, "Daybreak Ranger", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, ranger, &reg);

    let abilities = reg.get(state.get_object(ranger).unwrap().card_id).unwrap()
        .activated_abilities(&state, ranger, &reg);
    assert_eq!(abilities.len(), 1);
    assert!(abilities[0].description.contains("Fight"));
}

#[test]
fn nightfall_predator_can_fight_own_creature() {
    // Per oracle: "{R}, {T}: This creature fights target creature." — no controller restriction.
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let ranger = named_permanent(&mut state, &reg, "Daybreak Ranger", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, ranger, &reg);

    // Own creature to fight.
    let own_creature = ready_creature(&mut state, P0, 2, 2);

    // Give mana for the {R} cost.
    state.get_player_mut(P0).mana_pool.add(ManaType::Red, 1);

    let new_state = activate(&state, &reg, ranger, 1, vec![Target::Object(own_creature)]);

    // Both creatures should have dealt damage to each other.
    // Nightfall Predator is 4/4, own creature is 2/2.
    assert_eq!(new_state.get_object(own_creature).unwrap().damage_marked, 4,
        "Own creature should take 4 damage from Nightfall Predator");
    assert_eq!(new_state.get_object(ranger).unwrap().damage_marked, 2,
        "Nightfall Predator should take 2 damage from own creature");
}

// ── Instigator Gang ───────────────────────────────────────────────

#[test]
fn instigator_gang_transforms_and_gains_trample() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let gang = named_permanent(&mut state, &reg, "Instigator Gang", P0);

    assert!(!state.has_keyword(gang, Keyword::Trample, &reg));

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    assert!(state.get_object(gang).unwrap().is_transformed);
    assert_eq!(state.effective_power(gang, &reg).unwrap(), 5);
    assert!(state.has_keyword(gang, Keyword::Trample, &reg),
        "Wildblood Pack should have Trample");
}

#[test]
fn instigator_gang_buffs_itself_when_attacking() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    let gang = named_permanent(&mut state, &reg, "Instigator Gang", P0);

    // Base power is 2.
    assert_eq!(state.effective_power(gang, &reg).unwrap(), 2);

    // Declare Instigator Gang as attacker — it should buff itself +1/+0.
    submit_declare_attackers(&mut state, &[(gang, P1)], &reg);

    // Should be 2 base + 1 from own buff = 3.
    assert_eq!(state.effective_power(gang, &reg).unwrap(), 3,
        "Instigator Gang should buff itself when attacking (+1/+0)");
}

#[test]
fn instigator_gang_buffs_other_attackers_you_control() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    let gang = named_permanent(&mut state, &reg, "Instigator Gang", P0);
    let ally = ready_creature(&mut state, P0, 3, 3);

    // Declare both as attackers.
    submit_declare_attackers(&mut state, &[(gang, P1), (ally, P1)], &reg);

    // Gang: 2 + 1 = 3 (buffs itself too).
    assert_eq!(state.effective_power(gang, &reg).unwrap(), 3,
        "Instigator Gang should be 3 power when attacking");
    // Ally: 3 + 1 = 4 (buffed by Instigator Gang).
    assert_eq!(state.effective_power(ally, &reg).unwrap(), 4,
        "Ally should get +1/+0 from Instigator Gang");
}

#[test]
fn instigator_gang_does_not_buff_opponent_attackers() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P1);
    let _gang = named_permanent(&mut state, &reg, "Instigator Gang", P0);
    let enemy = ready_creature(&mut state, P1, 2, 2);

    // Opponent's creature attacks.
    submit_declare_attackers(&mut state, &[(enemy, P0)], &reg);

    // Enemy should NOT be buffed (different controller).
    assert_eq!(state.effective_power(enemy, &reg).unwrap(), 2,
        "Opponent's creature should not get Instigator Gang's buff");
}

#[test]
fn wildblood_pack_buffs_itself_plus_3() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareAttackers, P0);
    let gang = named_permanent(&mut state, &reg, "Instigator Gang", P0);

    // Transform to Wildblood Pack.
    mtg_engine::cards::helpers::apply_transform(&mut state, gang, &reg);
    assert_eq!(state.effective_power(gang, &reg).unwrap(), 5);

    // Declare Wildblood Pack as attacker — should buff itself +3/+0.
    submit_declare_attackers(&mut state, &[(gang, P1)], &reg);

    // Should be 5 base + 3 from own buff = 8.
    assert_eq!(state.effective_power(gang, &reg).unwrap(), 8,
        "Wildblood Pack should buff itself +3/+0 when attacking");
}

// ── Ulvenwald Mystics ─────────────────────────────────────────────

#[test]
fn ulvenwald_mystics_transforms_and_gains_regenerate() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let mystics = named_permanent(&mut state, &reg, "Ulvenwald Mystics", P0);

    // Front face: no activated abilities
    let front_abilities = reg.get(state.get_object(mystics).unwrap().card_id).unwrap()
        .activated_abilities(&state, mystics, &reg);
    assert_eq!(front_abilities.len(), 0, "Front face should have no activated abilities");

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    // Back face: {G}: Regenerate
    assert!(state.get_object(mystics).unwrap().is_transformed);
    assert_eq!(state.effective_power(mystics, &reg).unwrap(), 5);
    let back_abilities = reg.get(state.get_object(mystics).unwrap().card_id).unwrap()
        .activated_abilities(&state, mystics, &reg);
    assert_eq!(back_abilities.len(), 1, "Ulvenwald Primordials should have regenerate ability");
    assert!(back_abilities[0].description.contains("Regenerate"));
}

/// Ruling: "You can regenerate Ulvenwald Primordials in response to the
/// triggered ability that would transform it. If you do, the regeneration
/// shield will apply to Ulvenwald Mystics that turn."
///
/// The shield outlives the transform because transforming does not make a new
/// object (CR 712.15) — it is not a zone change, so none of the leave-the-
/// battlefield cleanup runs. This is the card's only published ruling and had
/// no test.
#[test]
fn a_regeneration_shield_survives_transforming_back_into_ulvenwald_mystics() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let mystics = named_permanent(&mut state, &reg, "Ulvenwald Mystics", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, mystics, &reg);
    assert_eq!(state.name_of(mystics, &reg), "Ulvenwald Primordials");

    // Regenerate the Primordials — this is the "in response" part of the ruling.
    state.get_player_mut(P0).mana_pool.add(ManaType::Green, 1);
    let mut state = activate(&state, &reg, mystics, 0, vec![]);
    assert_eq!(state.get_object(mystics).unwrap().regeneration_shields, 1);

    // Then the transform ability resolves and it becomes Mystics again.
    mtg_engine::cards::helpers::apply_transform(&mut state, mystics, &reg);
    assert_eq!(state.name_of(mystics, &reg), "Ulvenwald Mystics");
    assert_eq!(state.get_object(mystics).unwrap().regeneration_shields, 1,
        "the shield came with it — transforming is not a zone change");

    // And it still works, on the front face, which has no regenerate ability
    // of its own.
    let result = mtg_engine::destruction::try_destroy(&mut state, mystics, &reg);
    assert_eq!(result, mtg_engine::destruction::DestroyResult::Regenerated,
        "the shield applies to Ulvenwald Mystics that turn");
    assert_eq!(state.get_object(mystics).unwrap().zone, Zone::Battlefield);
}

/// CR 701.19: a regeneration shield lasts until end of turn. An unused one does
/// not bank into the next turn.
#[test]
fn an_unused_regeneration_shield_does_not_survive_the_turn() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let mystics = named_permanent(&mut state, &reg, "Ulvenwald Mystics", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, mystics, &reg);
    state.get_player_mut(P0).mana_pool.add(ManaType::Green, 1);
    let mut state = activate(&state, &reg, mystics, 0, vec![]);
    assert_eq!(state.get_object(mystics).unwrap().regeneration_shields, 1);

    advance_to_next_turn(&mut state, &reg);

    assert_eq!(state.get_object(mystics).unwrap().regeneration_shields, 0,
        "the shield expired at end of turn");
}

// ── Kruin Outlaw ──────────────────────────────────────────────────

#[test]
fn kruin_outlaw_transforms_gains_double_strike_and_menace() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let outlaw = named_permanent(&mut state, &reg, "Kruin Outlaw", P0);

    // Front: first strike, no double strike or menace
    assert!(state.has_keyword(outlaw, Keyword::FirstStrike, &reg));
    assert!(!state.has_keyword(outlaw, Keyword::DoubleStrike, &reg));
    assert!(!state.has_keyword(outlaw, Keyword::Menace, &reg));

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    // Back: double strike, "can't be blocked except by two or more creatures" for
    // all Werewolves (implemented as MinimumBlockers, not as Keyword::Menace).
    assert!(state.get_object(outlaw).unwrap().is_transformed);
    assert_eq!(state.effective_power(outlaw, &reg).unwrap(), 3);
    assert!(state.has_keyword(outlaw, Keyword::DoubleStrike, &reg),
        "Terror of Kruin Pass should have Double Strike");
    // The blocking restriction is enforced via MinimumBlockers continuous effect,
    // not as a menace keyword. See kruin_outlaw.rs tests for blocking validation.
}

// ── Subtype tests ─────────────────────────────────────────────────

#[test]
fn transformed_werewolf_has_werewolf_subtype_not_human() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);

    // Front face: Human subtype
    assert!(state.matches_filter(waif,
        &CreatureFilter::HasSubtype("Human".into()), waif, P0, &reg),
        "Front face should have Human subtype");

    // Transform
    mtg_engine::cards::helpers::apply_transform(&mut state, waif, &reg);

    // Back face: Werewolf subtype, not Human
    assert!(state.matches_filter(waif,
        &CreatureFilter::HasSubtype("Werewolf".into()), waif, P0, &reg),
        "Back face should have Werewolf subtype");
    assert!(!state.matches_filter(waif,
        &CreatureFilter::HasSubtype("Human".into()), waif, P0, &reg),
        "Back face should not have Human subtype");
}

// ── All werewolves transform together ─────────────────────────────

#[test]
fn multiple_werewolves_transform_on_same_upkeep() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);
    let shepherd = named_permanent(&mut state, &reg, "Gatstaf Shepherd", P0);
    let outcasts = named_permanent(&mut state, &reg, "Grizzled Outcasts", P0);

    // No spells cast last turn, all should transform
    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    assert!(state.get_object(waif).unwrap().is_transformed, "Reckless Waif should transform");
    assert!(state.get_object(shepherd).unwrap().is_transformed, "Gatstaf Shepherd should transform");
    assert!(state.get_object(outcasts).unwrap().is_transformed, "Grizzled Outcasts should transform");
}

#[test]
fn multiple_werewolves_transform_back_together() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);
    let shepherd = named_permanent(&mut state, &reg, "Gatstaf Shepherd", P0);

    // Manually transform to werewolf side
    mtg_engine::cards::helpers::apply_transform(&mut state, waif, &reg);
    mtg_engine::cards::helpers::apply_transform(&mut state, shepherd, &reg);

    // A player cast 2 spells last turn
    state.num_spells_cast_last_turn.insert(P1, 2);

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    assert!(!state.get_object(waif).unwrap().is_transformed, "Should transform back");
    assert!(!state.get_object(shepherd).unwrap().is_transformed, "Should transform back");
}

// ── Werewolf does not transform when shouldn't ────────────────────

#[test]
fn werewolf_side_stays_if_one_spell_cast() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, waif, &reg);

    // Only 1 spell cast last turn: not enough to transform back
    state.num_spells_cast_last_turn.insert(P0, 1);

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    assert!(state.get_object(waif).unwrap().is_transformed,
        "Werewolf should stay transformed with only 1 spell cast");
}

#[test]
fn human_side_stays_if_any_spell_cast() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let waif = named_permanent(&mut state, &reg, "Reckless Waif", P0);

    // Opponent cast 1 spell last turn
    state.num_spells_cast_last_turn.insert(P1, 1);

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    assert!(!state.get_object(waif).unwrap().is_transformed,
        "Human should stay on front face when any spell was cast last turn");
}

// -------------------------------------------------------------------------
// From the bug-audit files, re-filed by the rule each one exercises.
// -------------------------------------------------------------------------

/// Bug: `num_spells_cast_this_turn` is never incremented when spells are cast.
/// This breaks werewolf transform conditions which check `num_spells_cast_last_turn`.
/// If no spells are ever counted, the "no spells cast last turn" condition
/// is always true and werewolves would transform every upkeep.
#[test]
fn bug_num_spells_cast_this_turn_never_incremented() {
    let registry = CardRegistry::with_all_cards();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // Record spells cast before
    let cast_before: u32 = state.num_spells_cast_this_turn.values().sum();

    // Cast a spell
    let bolt = castable_spell(&mut state, &registry, "Lightning Bolt", P0);
    let target = ready_creature(&mut state, P1, 3, 3);
    state = cast_and_resolve(&state, &registry, bolt, vec![Target::Object(target)]);

    // num_spells_cast_this_turn should have been incremented
    let cast_after: u32 = state.num_spells_cast_this_turn.values().sum();

    // BUG: Count is still 0 because submit_action never updates num_spells_cast_this_turn
    assert!(cast_after > cast_before,
        "num_spells_cast_this_turn should increment when a spell is cast. Before: {cast_before}, After: {cast_after}");
}

// -------------------------------------------------------------------------
// Kruin Outlaw / Terror of Kruin Pass
// -------------------------------------------------------------------------

/// Put Terror of Kruin Pass — the back face — onto `owner`'s battlefield.
fn terror_of_kruin_pass(
    state: &mut mtg_engine::state::GameState,
    reg: &mtg_engine::cards::CardRegistry,
    owner: PlayerId,
) -> ObjectId {
    let id = named_permanent(state, reg, "Kruin Outlaw", owner);
    // Through the engine's own transform, so the object ends up in the state a
    // real transform leaves it in rather than one the test invented.
    mtg_engine::cards::helpers::apply_transform(state, id, reg);
    assert_eq!(state.get_object(id).unwrap().name, "Terror of Kruin Pass", "test setup");
    id
}

/// Declare `blockers` against `attacker` and report how many the engine kept.
fn blockers_accepted(
    state: &mut mtg_engine::state::GameState,
    reg: &mtg_engine::cards::CardRegistry,
    attacker: ObjectId,
    defender: PlayerId,
    blockers: &[ObjectId],
) -> usize {
    attacks_unblocked(state, attacker, defender);

    let pairs: Vec<_> = blockers.iter().map(|b| (*b, attacker)).collect();
    submit_declare_blockers(state, defender, &pairs, reg);
    state.combat.as_ref().unwrap().blocker_assignments[&attacker].len()
}

/// Who the menace reaches, and who it does not.
///
/// The negative rows are what separate this from a Terror that gave menace to
/// every creature on the battlefield — including the opponent's, which would
/// be helping them.
#[test]
fn terror_of_kruin_pass_gives_menace_to_your_werewolves_only() {
    // (whose creature, its subtype, does one blocker suffice)
    const CASES: &[(bool, &str, bool, &str)] = &[
        (true, "Werewolf", false, "your Werewolf needs two blockers"),
        (true, "Human", true, "a non-Werewolf of yours does not"),
        (false, "Werewolf", true, "and neither does an opponent's Werewolf"),
    ];

    for &(yours, subtype, one_blocker_is_enough, why) in CASES {
        let reg = registry();
        let (attacker_owner, defender) = if yours { (P0, P1) } else { (P1, P0) };
        let mut state = game_at_step(Step::DeclareBlockers, attacker_owner);
        state.active_player = attacker_owner;

        terror_of_kruin_pass(&mut state, &reg, P0);

        let attacker = ready_creature(&mut state, attacker_owner, 3, 3);
        state.get_object_mut(attacker).unwrap().subtypes = vec![subtype.into()];
        let blocker = ready_creature(&mut state, defender, 2, 2);

        let accepted = blockers_accepted(&mut state, &reg, attacker, defender, &[blocker]);
        assert_eq!(accepted == 1, one_blocker_is_enough, "{why}");
    }
}

/// "Werewolves you control" includes the Terror itself, so it needs two
/// blockers too — and two is enough.
#[test]
fn terror_of_kruin_pass_needs_two_blockers_itself() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareBlockers, P0);

    let terror = terror_of_kruin_pass(&mut state, &reg, P0);
    let first = ready_creature(&mut state, P1, 2, 2);
    let second = ready_creature(&mut state, P1, 2, 2);

    assert_eq!(blockers_accepted(&mut state, &reg, terror, P1, &[first]), 0,
        "one blocker is turned away");
    assert_eq!(blockers_accepted(&mut state, &reg, terror, P1, &[first, second]), 2,
        "two are accepted — the restriction is 'except by two or more', not \
         'can't be blocked'");
}

/// Ruling: "If Kruin Outlaw somehow transforms after blockers have been
/// declared but before combat ends, any Werewolves you control that are
/// blocked by a single creature will remain blocked."
///
/// Menace is a restriction on *declaring* blockers (CR 509.1b), so a block
/// already declared is not re-examined. CR 509.1h also makes blocked-ness
/// permanent for the combat.
#[test]
fn transforming_after_blockers_leaves_a_single_blocker_in_place() {
    let reg = registry();
    let mut state = game_at_step(Step::DeclareBlockers, P0);

    // The Outlaw is on its front face, so nothing has menace yet.
    let outlaw = named_permanent(&mut state, &reg, "Kruin Outlaw", P0);
    assert!(!state.get_object(outlaw).unwrap().is_transformed, "test setup");

    let pack_mate = ready_creature(&mut state, P0, 3, 3);
    state.get_object_mut(pack_mate).unwrap().subtypes = vec!["Werewolf".into()];
    let blocker = ready_creature(&mut state, P1, 2, 2);

    assert_eq!(blockers_accepted(&mut state, &reg, pack_mate, P1, &[blocker]), 1,
        "test precondition: one blocker is legal before the transform");

    // Now it flips, and every Werewolf P0 controls gains menace.
    mtg_engine::cards::helpers::apply_transform(&mut state, outlaw, &reg);
    assert!(state.has_keyword(pack_mate, Keyword::Menace, &reg),
        "test precondition: the Werewolf has menace now");

    let combat = state.combat.as_ref().unwrap();
    assert_eq!(combat.blocker_assignments[&pack_mate], vec![blocker],
        "the block was declared legally and menace does not undo it");
    assert!(combat.blocked_attackers.contains(&pack_mate),
        "CR 509.1h: it stays a blocked creature for the rest of this combat");
}

/// The restriction is the Menace keyword, so it shows up in `has_keyword` and
/// not only in the blocker validation.
#[test]
fn terror_of_kruin_pass_grants_menace_as_a_keyword() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let terror = terror_of_kruin_pass(&mut state, &reg, P0);
    let wolf = ready_creature(&mut state, P0, 2, 2);
    state.get_object_mut(wolf).unwrap().subtypes = vec!["Werewolf".into()];
    let human = ready_creature(&mut state, P0, 2, 2);
    state.get_object_mut(human).unwrap().subtypes = vec!["Human".into()];

    assert!(state.has_keyword(terror, Keyword::Menace, &reg), "the Terror itself");
    assert!(state.has_keyword(wolf, Keyword::Menace, &reg), "another of your Werewolves");
    assert!(!state.has_keyword(human, Keyword::Menace, &reg), "but not a non-Werewolf");
}

/// CR 113.7a: a triggered ability on the stack exists independently of its
/// source. "At the beginning of your end step, create a 2/2 green Wolf creature
/// token" says nothing about Howlpack Alpha, so killing the Alpha in response to
/// its own trigger does not stop the Wolf.
///
/// The handler used to require the source to still be on the battlefield *and*
/// still transformed — and leaving the battlefield clears `is_transformed`, so a
/// dead Alpha failed both checks and the token silently never appeared.
#[test]
fn howlpack_alphas_wolf_arrives_even_if_the_alpha_dies_in_response() {
    let reg = registry();
    let mut state = game_at_step(Step::EndStep, P0);
    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, mayor, &reg);

    // The trigger goes on the stack...
    state.events.push(mtg_engine::events::GameEvent::StepStarted { step: Step::EndStep });
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    assert!(!state.stack.is_empty(), "the end-step trigger is on the stack");

    // ...and the Alpha is killed in response.
    state.move_object(mayor, Zone::Graveyard, &reg);

    mtg_engine::triggers::resolve_next_trigger(&mut state, &reg);

    assert_eq!(count_tokens_named(&state, "Wolf Token"), 1,
        "the Wolf is created even though its source is gone");
    let wolf = find_token_named(&state, "Wolf Token").unwrap();
    assert_eq!(state.get_object(wolf).unwrap().controller, P0,
        "under the player who controlled the Alpha when it triggered");
}

/// CR 701.28f, #987: "If an activated or triggered ability of a permanent
/// that isn't a delayed triggered ability of that permanent tries to transform
/// it, the permanent transforms only if it hasn't transformed or converted
/// since the ability was put onto the stack."
///
/// Moonmist ("Transform all Humans") in response to a front-face Werewolf's
/// upkeep trigger is the reachable case. Mayor of Avabruck is a Human, so
/// Moonmist flips it to Howlpack Alpha. The trigger on the stack is still the
/// front face's (CR 603.4 re-checks *its* condition, "no spells were cast last
/// turn", which casting Moonmist this turn does not change) — but the Alpha
/// has transformed since the trigger went on the stack, so the trigger's
/// transform does nothing and it stays an Alpha. The engine used to flip it
/// straight back to the Mayor.
#[test]
fn a_werewolf_trigger_does_not_transform_it_again_after_moonmist_flipped_it_in_response() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    // Nobody cast anything last turn: the front face's condition holds.
    state.num_spells_cast_last_turn.clear();

    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    assert!(!state.get_object(mayor).unwrap().is_transformed);

    // The upkeep trigger goes on the stack, from the front face.
    state.events.push(mtg_engine::events::GameEvent::StepStarted { step: Step::Upkeep });
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    assert!(!state.stack.is_empty(), "the front face's transform trigger is on the stack");

    // In response, Moonmist transforms it — it is a Human.
    mtg_engine::cards::helpers::apply_transform(&mut state, mayor, &reg);
    assert_eq!(state.name_of(mayor, &reg), "Howlpack Alpha");

    // The front face's ability resolves. Its condition is still true, and the
    // transform it asks for does nothing.
    mtg_engine::triggers::resolve_next_trigger(&mut state, &reg);

    assert!(state.get_object(mayor).unwrap().is_transformed,
        "it has transformed since the trigger went on the stack, so it stays an Alpha");
    assert_eq!(state.name_of(mayor, &reg), "Howlpack Alpha");
    assert!(state.game_log.iter().any(|l| l.message.contains("CR 701.27g")),
        "the log says why it did not transform");
}

/// #987's mirror: a back face's "if a player cast two or more spells last
/// turn" trigger, with the permanent flipped to its front face in response,
/// does not flip it back either.
#[test]
fn a_back_face_werewolf_trigger_does_not_transform_it_again_after_it_flipped_in_response() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    state.num_spells_cast_last_turn.clear();
    state.num_spells_cast_last_turn.insert(P1, 2);

    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, mayor, &reg);
    assert_eq!(state.name_of(mayor, &reg), "Howlpack Alpha");

    state.events.push(mtg_engine::events::GameEvent::StepStarted { step: Step::Upkeep });
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    assert!(!state.stack.is_empty(), "the back face's transform trigger is on the stack");

    // Something flips it back in response.
    mtg_engine::cards::helpers::apply_transform(&mut state, mayor, &reg);
    assert_eq!(state.name_of(mayor, &reg), "Mayor of Avabruck");

    mtg_engine::triggers::resolve_next_trigger(&mut state, &reg);
    assert_eq!(state.name_of(mayor, &reg), "Mayor of Avabruck",
        "it has transformed since the trigger went on the stack");
}

/// The rule is about the transform since the ability went on the stack, not
/// any transform ever: a werewolf that transformed on an earlier turn and
/// triggers now still transforms.
#[test]
fn a_werewolf_that_transformed_before_its_trigger_went_on_the_stack_still_transforms() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    state.num_spells_cast_last_turn.clear();

    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, mayor, &reg);
    mtg_engine::cards::helpers::apply_transform(&mut state, mayor, &reg);
    assert_eq!(state.name_of(mayor, &reg), "Mayor of Avabruck");

    state.events.push(mtg_engine::events::GameEvent::StepStarted { step: Step::Upkeep });
    mtg_engine::triggers::collect_triggers(&mut state, &reg);
    mtg_engine::triggers::resolve_next_trigger(&mut state, &reg);
    assert_eq!(state.name_of(mayor, &reg), "Howlpack Alpha");
}

/// CR 701.14b: "If one or both creatures instructed to fight are no longer on
/// the battlefield or are no longer creatures, neither of them fights or deals
/// damage."
///
/// Killing Nightfall Predator in response to its own fight ability spares the
/// target completely. The ability still resolves (CR 113.7a) — it just does
/// nothing. `combat::fight` used to read the dead creature's printed power off
/// its face and deal the damage anyway.
#[test]
fn nightfall_predators_fight_does_nothing_if_the_predator_dies_in_response() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let ranger = named_permanent(&mut state, &reg, "Daybreak Ranger", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, ranger, &reg);
    assert_eq!(state.name_of(ranger, &reg), "Nightfall Predator");

    let victim = ready_creature(&mut state, P1, 2, 2);

    // The Predator is killed while its ability is on the stack.
    state.move_object(ranger, Zone::Graveyard, &reg);

    mtg_engine::combat::fight(&mut state, ranger, victim, &reg);

    assert_eq!(state.get_object(victim).unwrap().damage_marked, 0,
        "neither creature fights, so the target takes nothing");
}

/// CR 113.7a: an ability on the stack is its own object, the ability of the
/// face it was activated from. Daybreak Ranger's "{T}: This creature deals 2
/// damage to target creature with flying", answered by Moonmist ("Transform all
/// Humans" — the Ranger is one), resolves as itself on what is now Nightfall
/// Predator: 2 damage to the flyer, and no fight. Both faces' abilities are
/// index 0, and the card used to pick between them by the face up at
/// resolution, so the Predator fought the flyer and killed it.
#[test]
fn daybreak_rangers_ability_is_still_its_own_after_a_transform_in_response() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let ranger = named_permanent(&mut state, &reg, "Daybreak Ranger", P0);
    let geist = named_permanent(&mut state, &reg, "Chapel Geist", P1);

    activate_via_hooks(&mut state, &reg, ranger, 0, &[Target::Object(geist)]);
    // Moonmist, in response.
    mtg_engine::cards::helpers::apply_transform(&mut state, ranger, &reg);
    assert_eq!(state.name_of(ranger, &reg), "Nightfall Predator");
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);

    assert_eq!(state.get_object(geist).unwrap().zone, Zone::Battlefield, "2 damage does not kill a 2/3");
    assert_eq!(state.get_object(geist).unwrap().damage_marked, 2);
    assert_eq!(state.get_object(ranger).unwrap().damage_marked, 0, "no fight, so nothing back");
}

/// The other half of the same rule: the *target* leaving does not let the
/// fighter deal its damage into an empty seat either.
#[test]
fn a_fight_deals_no_damage_when_the_target_has_left_the_battlefield() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let fighter = ready_creature(&mut state, P0, 4, 4);
    let victim = ready_creature(&mut state, P1, 2, 2);
    state.move_object(victim, Zone::Graveyard, &reg);

    mtg_engine::combat::fight(&mut state, fighter, victim, &reg);

    assert_eq!(state.get_object(fighter).unwrap().damage_marked, 0,
        "neither of them fights, so the survivor takes nothing back");
}

/// Issue #357: the engine knew the Howler was green and no seat could find
/// out.
///
/// Intimidate (CR 702.13a) is decided entirely by color, and `GameView`
/// carried no color at all. For most permanents a player could infer it
/// from the mana cost the CARDS panel prints; for a face with no mana cost
/// — whose color CR 204.2 states with an indicator instead — there was
/// nothing on screen to infer it from. A defender facing a Gatstaf Howler
/// could learn it was green only by reading back which of their own
/// creatures the engine had already allowed to block it: the game handed
/// them the answer and withheld the reason.
///
/// Checked from the DEFENDER's view, which is the seat that needs it.
#[test]
fn a_defenders_view_carries_the_colors_intimidate_is_decided_by() {
    use mtg_engine::types::colors_line;
    let reg = registry();
    let mut state = game_at_step(Step::DeclareBlockers, P0);

    let howler = named_permanent(&mut state, &reg, "Gatstaf Shepherd", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, howler, &reg);
    assert_eq!(state.get_object(howler).unwrap().name, "Gatstaf Howler", "test setup");
    let bears = named_permanent(&mut state, &reg, "Grizzly Bears", P1);
    // A colorless artifact creature: the other half of CR 105.2c, and the
    // case where "colorless" has to be stated rather than left blank.
    let juggernaut = named_permanent(&mut state, &reg, "Galvanic Juggernaut", P0);

    let view = mtg_engine::view::GameView::for_player(&state, P1, &reg);
    let colors = |id| view.battlefield.iter()
        .find(|p| p.object_id == id)
        .unwrap_or_else(|| panic!("#{id:?} is on the defender's battlefield view"))
        .colors.clone();

    assert_eq!(colors(howler), vec![Color::Green],
        "the back face's color comes from its indicator (CR 204.2), and the \
         view is where a seat can read it");
    assert_eq!(colors_line(&colors(howler)), "Green");
    assert_eq!(colors(bears), vec![Color::Green]);
    assert!(colors(juggernaut).is_empty());
    assert_eq!(colors_line(&colors(juggernaut)), "Colorless",
        "colorless is an answer, not an absence: it is what makes the \
         Juggernaut blockable by artifact creatures alone (CR 105.2c)");

    // And the view agrees with the rule it exists to explain.
    assert!(mtg_engine::combat::can_block_attacker(&state, bears, howler, &reg));
    assert_eq!(colors(bears).iter().any(|c| colors(howler).contains(c)), true,
        "the view says why: they share a color");
}

/// `colors_line` reads WUBRG, the order a card's characteristics are
/// printed in — not the order the colors happened to be collected.
#[test]
fn colors_read_in_wubrg_order() {
    use mtg_engine::types::colors_line;
    assert_eq!(colors_line(&[]), "Colorless");
    assert_eq!(colors_line(&[Color::Green]), "Green");
    assert_eq!(colors_line(&[Color::Blue, Color::White]), "White, Blue");
    assert_eq!(colors_line(&[Color::Green, Color::Red, Color::Black]), "Black, Red, Green");
}

/// Issue #469, CR 603.4: an ability with an intervening-"if" clause fails to
/// trigger only when *the clause's condition* is false. The werewolf clause is
/// "if no spells were cast last turn" / "if a player cast two or more spells
/// last turn", and nothing else belongs in the gate.
///
/// `werewolf_should_trigger` also refused a token, on the grounds that a token
/// copy cannot transform. Whether a permanent can transform is a fact about
/// *resolution*, which `apply_transform` answers where it belongs — so the
/// refusal here only cost the trigger its stack entry and the opponent the
/// priority window CR 603.3b gives them. (And a token copy can: CR 707.8a,
/// #1060.)
///
/// The inconsistency that gives it away is below: Evil Twin copying a werewolf
/// is a non-token that equally cannot transform, and it triggers correctly.
#[test]
fn a_token_copy_of_a_werewolf_still_triggers_at_upkeep() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let shepherd = named_permanent(&mut state, &reg, "Gatstaf Shepherd", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, shepherd, &reg);
    assert_eq!(state.get_object(shepherd).unwrap().name, "Gatstaf Howler", "test setup");

    // Cackling Counterpart's token: a copy of the face that is up (CR 707.8a).
    let token = state.create_token_copy(shepherd, P0, &reg);
    assert!(state.get_object(token).unwrap().is_token, "test setup");
    assert_eq!(state.get_object(token).unwrap().name, "Gatstaf Howler", "test setup");

    // The back face's printed condition, true for both permanents alike.
    state.num_spells_cast_last_turn.insert(P1, 2);

    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    let announced: Vec<&str> = state.game_log.iter()
        .map(|e| e.message.as_str())
        .filter(|m| m.contains("upkeep trigger") && m.contains("goes on the stack"))
        .collect();
    assert_eq!(announced.len(), 2,
        "both werewolves' abilities trigger; the log announced {announced:#?}");
    assert!(announced.iter().any(|m| m.contains(&format!("(#{})", token.0))),
        "including the token's; the log announced {announced:#?}");

    // And both resolve the same way: the card flips back, and so does the
    // token, a transforming token with both faces (CR 707.8a, #1060).
    assert!(!state.get_object(shepherd).unwrap().is_transformed,
        "the double-faced card transforms back");
    assert!(!state.get_object(token).unwrap().is_transformed,
        "the token copy transforms back too (CR 707.8a)");
    assert_eq!(state.name_of(token, &reg), "Gatstaf Shepherd");
}

/// The other half of the inconsistency, pinned so the gate cannot grow back
/// in either direction: Evil Twin copying a werewolf is a non-token whose
/// *card* is single-faced, so it cannot transform either (CR 701.27d) and
/// `apply_transform` refuses it. It triggers, exactly as the token now does.
#[test]
fn a_non_token_clone_of_a_werewolf_triggers_and_does_not_transform() {
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);

    let shepherd = named_permanent(&mut state, &reg, "Gatstaf Shepherd", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, shepherd, &reg);
    let twin = enters_as_copy_of(&mut state, &reg, "Evil Twin", P0, Some(shepherd));
    assert!(!state.get_object(twin).unwrap().is_token, "test setup");

    state.num_spells_cast_last_turn.insert(P1, 2);
    fire_step_trigger(&mut state, Step::Upkeep, &reg);

    let announced = state.game_log.iter()
        .filter(|e| e.message.contains("upkeep trigger") && e.message.contains("goes on the stack"))
        .count();
    assert_eq!(announced, 2, "the clone's ability triggers like the card's");
    assert!(state.get_object(twin).unwrap().is_transformed,
        "and does nothing on resolution: the card under it has no other face");
}

/// The ability a Daybreak Ranger activated, offered and put on the stack at
/// `target` — not yet resolved.
fn ranger_ability_on_the_stack(
    state: &mtg_engine::state::GameState,
    reg: &CardRegistry,
    ranger: mtg_engine::ids::ObjectId,
    target: mtg_engine::ids::ObjectId,
) -> mtg_engine::state::GameState {
    let legal = mtg_engine::engine::legal_actions(state, reg);
    let action = legal.actions.iter()
        .find(|a| matches!(a, mtg_engine::actions::Action::ActivateAbility { object_id, targets, .. }
            if *object_id == ranger && targets.contains(&Target::Object(target))))
        .expect("the ability is offered at the target");
    let after = mtg_engine::engine::submit_action(state, action, reg);
    assert!(matches!(after.stack.last(), Some(mtg_engine::state::StackEntry::Ability { .. })),
        "the ability is on the stack");
    after
}

/// #986, A. CR 113.7a: the Predator's fight is on the stack independently of
/// the Predator, and it stays a fight when the Predator dies in response.
/// CR 701.14b: a fight whose creature has left deals no damage. A card in the
/// graveyard shows its front face, and the ability used to resolve as that
/// face's "2 damage to target creature with flying".
#[test]
fn nightfall_predators_fight_stays_a_fight_when_the_predator_is_sacrificed_in_response() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let ranger = named_permanent(&mut state, &reg, "Daybreak Ranger", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, ranger, &reg);
    let spirit = named_permanent(&mut state, &reg, "Voiceless Spirit", P1);
    state.get_player_mut(P0).mana_pool.add(ManaType::Red, 1);

    let mut state = ranger_ability_on_the_stack(&state, &reg, ranger, spirit);
    // In response, the Predator is sacrificed (Tribute to Hunger).
    state.move_object(ranger, Zone::Graveyard, &reg);
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);

    let spirit_obj = state.get_object(spirit).unwrap();
    assert_eq!(spirit_obj.zone, Zone::Battlefield, "the Spirit survives");
    assert_eq!(spirit_obj.damage_marked, 0,
        "a fight whose fighter has left deals no damage (CR 701.14b)");
}

/// #986, B. CR 712.6 and CR 113.7a: transforming the source does not change
/// the ability already on the stack. The front face's "2 damage to target
/// creature with flying", with Moonmist cast in response, used to resolve as
/// the Predator's 4-power fight, and the Spirit dealt 2 back.
#[test]
fn daybreak_rangers_two_damage_stays_two_damage_when_it_transforms_in_response() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let ranger = named_permanent(&mut state, &reg, "Daybreak Ranger", P0);
    let spirit = named_permanent(&mut state, &reg, "Voiceless Spirit", P1);

    let mut state = ranger_ability_on_the_stack(&state, &reg, ranger, spirit);
    // In response, Moonmist transforms it.
    mtg_engine::cards::helpers::apply_transform(&mut state, ranger, &reg);
    assert_eq!(state.name_of(ranger, &reg), "Nightfall Predator");
    mtg_engine::stack::resolve_top_of_stack(&mut state, &reg);

    assert_eq!(state.get_object(ranger).unwrap().damage_marked, 0,
        "nothing fought, so nothing dealt damage back");
    let spirit_obj = state.get_object(spirit).unwrap();
    assert!(spirit_obj.zone != Zone::Battlefield || spirit_obj.damage_marked == 2,
        "the Spirit took the activated ability's 2 damage, not 4");
    assert!(state.game_log.iter().any(|l| l.message.contains("dealt 2 damage to Voiceless Spirit")),
        "the front face's 2 damage was dealt: {:?}",
        state.game_log.iter().rev().take(8).map(|l| &l.message).collect::<Vec<_>>());
}

/// CR 701.28f names whose ability it is: an ability "of a permanent that
/// isn't a delayed triggered ability of that permanent". Another
/// permanent's ability, or a delayed trigger of this one, transforms it
/// however often it has flipped since that ability went on the stack. No
/// card in the pool has either today (every ability that transforms
/// transforms its own source), so the resolving entry is set by hand, with
/// a stamp the Alpha's transform count has already moved past.
#[test]
fn only_the_permanents_own_undelayed_ability_is_refused_a_second_transform() {
    use mtg_engine::cards::helpers::{transform_quietly, TransformResult};
    use mtg_engine::state::StackEntry;
    use mtg_engine::triggers::{PendingTrigger, TriggerEvent, TriggerSource};
    let reg = registry();
    let mut state = game_at_step(Step::Upkeep, P0);
    let mayor = named_permanent(&mut state, &reg, "Mayor of Avabruck", P0);
    let other = named_permanent(&mut state, &reg, "Moon Heron", P0);
    mtg_engine::cards::helpers::apply_transform(&mut state, mayor, &reg);
    let stale = Some(state.get_object(mayor).unwrap().transforms - 1);
    let card = state.get_object(mayor).unwrap().card_id;
    let other_card = state.get_object(other).unwrap().card_id;

    let ability = |source_id| StackEntry::Ability {
        source_id, ability_index: 0, behavior_card_id: other_card, targets: vec![],
        activator: P0, x_value: None, target_requirement: None, sacrificed: None,
        sacrificed_toughness: None, loyalty: false, source_transforms: stale, source_zone_changes: None, source_name: None, source_lost: false,
        target_zone_changes: vec![],
    };
    let trigger = |id, card_id, event| {
        let mut source = TriggerSource::new(id, card_id, P0, "test");
        source.source_transforms = stale;
        StackEntry::Trigger(PendingTrigger { source, event, ordered: false })
    };
    let cases = [
        ("its own activated ability", ability(mayor), false),
        ("another permanent's activated ability", ability(other), true),
        ("its own triggered ability", trigger(mayor, card, TriggerEvent::SelfDies), false),
        ("another permanent's triggered ability", trigger(other, other_card, TriggerEvent::SelfDies), true),
        ("its own delayed triggered ability",
            trigger(mayor, card, TriggerEvent::DelayedTokenExile { tokens: vec![mayor] }), true),
    ];
    for (what, entry, transforms) in cases {
        let mut s = state.clone();
        s.resolving_ability = Some(entry);
        let result = transform_quietly(&mut s, mayor, &reg);
        assert_eq!(result == TransformResult::Transformed, transforms,
            "{what}: {result:?}");
    }
}
