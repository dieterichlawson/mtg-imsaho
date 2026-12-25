//! CR 113.2c: a card can carry several instances of flashback at once, and
//! the player may pay any of them.
//!
//! The action generator picked a single winner — a granted flashback always
//! beat the printed one — and discarded the rest. That is not merely a missing
//! choice. With Bump in the Night ({B} mana cost, {5}{R} printed flashback) in
//! the graveyard and only red mana available, Past in Flames' granted {B} cost
//! was found unaffordable and the payable {5}{R} was never offered at all.
//!
//! Separately, "the flashback cost is equal to its mana cost", say Snapcaster
//! Mage and Past in Flames, so a card with NO mana cost gains no flashback
//! that can be paid (CR 118.6). Three places substituted a free cost instead,
//! which made such a card castable for {0}.

mod common;
use common::*;
use mtg_engine::actions::{Action, Target};
use mtg_engine::cards::CardRegistry;
use mtg_engine::ids::ObjectId;
use mtg_engine::state::{GameState, TemporaryEffect};
use mtg_engine::types::*;

/// Every distinct flashback cost offered for `card` this turn.
fn flashback_costs(state: &GameState, reg: &CardRegistry, card: ObjectId) -> Vec<ManaCost> {
    let mut costs: Vec<ManaCost> = Vec::new();
    for action in &mtg_engine::engine::legal_actions(state, reg).actions {
        if let Action::CastSpell { object_id, alternative_cost: Some(cost), .. } = action {
            // `ManaCost` is not ordered, so this is the dedup rather than
            // `sort` + `dedup` — which would drop only *adjacent* repeats and
            // quietly let "both costs offered" pass on one cost listed twice.
            if *object_id == card && !costs.contains(cost) {
                costs.push(cost.clone());
            }
        }
    }
    costs
}

/// A card with printed flashback that is also granted flashback must offer
/// both costs.
#[test]
fn both_granted_and_printed_flashback_costs_are_offered() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // Geistflame has a printed flashback cost distinct from its mana cost.
    let card = named_card_in_graveyard(&mut state, &reg, "Geistflame", P0);
    let printed = reg.card_data(state.get_object(card).unwrap().card_id).unwrap()
        .flashback_cost.expect("Geistflame has printed flashback");
    let mana_cost = reg.card_data(state.get_object(card).unwrap().card_id).unwrap()
        .cost.expect("Geistflame has a mana cost");
    assert_ne!(printed, mana_cost, "test precondition: the two costs differ");

    // Grant flashback equal to the mana cost, the way Snapcaster does.
    state.until_end_of_turn.push(TemporaryEffect::GrantFlashback {
        target: card, cost: mana_cost.clone(),
    });
    // Plenty of mana so affordability isn't what's being tested.
    state.get_player_mut(P0).mana_pool.add(ManaType::Red, 8);
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 8);

    let costs = flashback_costs(&state, &reg, card);
    assert!(costs.contains(&mana_cost),
        "the granted flashback cost must be offered; got {costs:?}");
    assert!(costs.contains(&printed),
        "the printed flashback cost must ALSO be offered — CR 113.2c lets the \
         player choose any instance; got {costs:?}");
}

/// The affordable option must survive even when the other one isn't payable.
#[test]
fn an_unaffordable_granted_cost_does_not_hide_the_payable_printed_one() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    let card = named_card_in_graveyard(&mut state, &reg, "Geistflame", P0);
    let data = reg.card_data(state.get_object(card).unwrap().card_id).unwrap();
    let printed = data.flashback_cost.clone().unwrap();

    // Grant a cost the player cannot pay: five blue.
    state.until_end_of_turn.push(TemporaryEffect::GrantFlashback {
        target: card,
        cost: ManaCost::new(vec![ManaSymbol::Colored(Color::Blue); 5]),
    });
    // Enough for the printed {3}{R} flashback, but no blue at all.
    state.get_player_mut(P0).mana_pool.add(ManaType::Red, 4);
    state.get_player_mut(P0).mana_pool.add(ManaType::Colorless, 4);

    let costs = flashback_costs(&state, &reg, card);
    assert!(costs.contains(&printed),
        "the granted cost is unaffordable, so the payable printed flashback \
         must still be offered; got {costs:?}");
}

/// CR 118.6: no mana cost means a cost that can't be paid — not a free one.
#[test]
fn a_card_with_no_mana_cost_gains_no_flashback() {
    let reg = registry();
    let mut state = game_at_step(Step::PrecombatMain, P0);

    // Snapcaster's grant reads the target's mana cost.
    let snapcaster = reg.get_id_by_name("Snapcaster Mage").unwrap();
    let behavior = reg.get(snapcaster).unwrap();

    // A graveyard card with no mana cost at all.
    let costless = state.create_object(mtg_engine::ids::CardId(0), P0, Zone::Graveyard, None, None);

    let snap_obj = named_permanent(&mut state, &reg, "Snapcaster Mage", P0);
    let before = state.until_end_of_turn.len();
    behavior.on_enter_battlefield(&mut state, snap_obj,
        &[mtg_engine::actions::Target::Object(costless)], &reg);

    assert_eq!(state.until_end_of_turn.len(), before,
        "a card with no mana cost has no flashback cost, so no grant should be \
         made — substituting a free cost made it castable for {{0}}");
}

/// CR 113.2c allows several instances of flashback at once, so nothing about
/// a card's *existing* flashback makes it an illegal Snapcaster target —
/// whether that flashback is printed on the card or was granted earlier this
/// turn. Refusing either removed a second Snapcaster's trigger under
/// CR 603.3c instead of stacking a second instance.
///
/// The control row is a plain card with no flashback of any kind: without it,
/// an `is_valid_target` that said yes to everything would pass this test.
#[test]
fn a_cards_existing_flashback_never_makes_it_an_illegal_snapcaster_target() {
    let reg = registry();
    let behavior = reg.get(reg.get_id_by_name("Snapcaster Mage").unwrap()).unwrap();

    // (what the card already has, the card, whether a grant is added on top)
    let cases: [(&str, &str, bool); 3] = [
        ("no flashback at all", "Geistflame", false),
        ("flashback printed on the card", "Think Twice", false),
        ("flashback granted earlier this turn", "Geistflame", true),
    ];

    for (what, name, grant) in cases {
        let mut state = game_at_step(Step::PrecombatMain, P0);
        let card = named_card_in_graveyard(&mut state, &reg, name, P0);
        if grant {
            state.until_end_of_turn.push(TemporaryEffect::GrantFlashback {
                target: card,
                cost: ManaCost::new(vec![ManaSymbol::Colored(Color::Red)]),
            });
        }
        assert!(behavior.is_valid_target(&state, P0, &Target::Object(card), &reg),
            "{name} ({what}) is an instant or sorcery card in a graveyard, so it \
             is a legal Snapcaster target (CR 113.2c)");
    }

    // And the requirement Snapcaster does have is still enforced: the target
    // has to be an instant or sorcery card in a graveyard.
    let mut state = game_at_step(Step::PrecombatMain, P0);
    let creature = named_card_in_graveyard(&mut state, &reg, "Walking Corpse", P0);
    assert!(!behavior.is_valid_target(&state, P0, &Target::Object(creature), &reg),
        "a creature card in the graveyard is not a legal Snapcaster target");
}

/// The view has to carry every instance too, and for the same reason: the LLM
/// seat's prompt names a flashback cost in exactly one place, and that place
/// read a single `Option` that could only ever be the printed cost. So with a
/// granted cost also on the card the prompt stated the cost of a way to cast
/// the seat was not offered, and said nothing about the one it was — one mana
/// spent against the `{3}{R}` the prompt had named (issue #611).
#[test]
fn the_view_carries_every_flashback_cost_the_card_has() {
    let reg = registry();

    // Geistflame in p0's graveyard, with `grant` also on it if given — the
    // shape Past in Flames leaves behind when it resolves. One state per case
    // rather than clearing `until_end_of_turn`, which is a step's own work.
    let costs_in_view = |grant: Option<&ManaCost>| -> Vec<ManaCost> {
        let mut state = game_at_step(Step::PrecombatMain, P0);
        let card = named_card_in_graveyard(&mut state, &reg, "Geistflame", P0);
        if let Some(cost) = grant {
            state.until_end_of_turn.push(TemporaryEffect::GrantFlashback {
                target: card, cost: cost.clone(),
            });
        }
        mtg_engine::view::GameView::for_player(&state, P0, &reg).graveyards.iter()
            .find(|(pid, _)| *pid == P0).expect("p0 has a graveyard").1.iter()
            .find(|c| c.object_id == card).expect("the card is in it")
            .flashback_costs.clone()
    };

    let data = {
        let mut state = game_at_step(Step::PrecombatMain, P0);
        let card = named_card_in_graveyard(&mut state, &reg, "Geistflame", P0);
        reg.card_data(state.get_object(card).unwrap().card_id).unwrap()
    };
    let printed = data.flashback_cost.clone().expect("Geistflame has printed flashback");
    let granted = data.cost.clone().expect("and a mana cost to grant");
    assert_ne!(printed, granted, "test precondition: the two costs differ");

    assert_eq!(costs_in_view(None), vec![printed.clone()],
        "with no grant out, the printed cost is the only instance");

    assert_eq!(costs_in_view(Some(&granted)), vec![granted, printed.clone()],
        "both instances are payable and each is its own way to cast (CR 113.2c, \
         CR 601.2b), so the view names both — granted first, the order the \
         action generator offers them in");

    // Two identical costs are one option, not two: the same dedupe the action
    // generator does, or the prompt reads "flashback {3}{R} or {3}{R}" for one
    // row.
    assert_eq!(costs_in_view(Some(&printed)), vec![printed],
        "a granted cost equal to the printed one is still one way to cast");
}
