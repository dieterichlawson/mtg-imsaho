//! What a permanent's text does once it is on the battlefield, by hand:
//! the lines of the cards that give other permanents something for as
//! long as they are there. The frame of each card is the Oracle's
//! (`oracle::printed`), as are the lines the rows are of
//! (`scripts/kani/claims.tsv` has each row against its line).

use super::*;

/// What is beside the card in a row of [`gives`].
#[derive(Clone, Copy)]
enum Beside {
    /// A permanent of a plain card.
    A(Permanent),
    /// A 1/1 creature token of no subtype.
    AToken,
}

/// A permanent beside the card: what it is, whether its controller is
/// the card's (`YOURS`) or the other player (`THEIRS`), and what the
/// card's text gives it there: power and toughness, and keywords.
type Given = (Beside, bool, (i32, i32), &'static [Keyword]);
const YOURS: bool = true;
const THEIRS: bool = false;

/// What the card is cast at, in a row of [`gives`].
#[derive(Clone, Copy, PartialEq)]
enum CastAt {
    Nothing,
    /// A Curse, at the other player.
    TheOtherPlayer,
    /// A Curse, at its own caster.
    ItsCaster,
}

/// A permanent card whose text gives permanents power and toughness or
/// keywords for as long as it is on the battlefield (CR 604.1, 611.3),
/// cast by `cast` for the Oracle's cost with the permanents of `beside`
/// there, and resolved. It is on the battlefield as the Oracle prints
/// it, with `its_own` keywords besides where its text gives it some on
/// this board, and attached to the player it was cast at if it is a
/// Curse (303.4). Each permanent beside it has the power and toughness
/// its card prints and what the row says the text gives it, as the
/// layers have them (613), and its card's keywords, those the row says
/// and no other. Nothing else of the game has changed: the whole game
/// after is the game before with the card there and its mana spent.
///
/// What the text gives is in the row, written from the Oracle's line; a
/// permanent the line does not speak of is in the row with nothing
/// given, so that "other", "you control" and the kind of creature the
/// line names are each held from both sides.
fn gives((card, name, its_own, cast, at, beside): (Box<dyn CardBehavior>, &'static str, &'static [Keyword], Cast, CastAt, &'static [Given])) {
    let (mut registry, mut state, card) = board(card);
    let caster = PlayerId(cast.by);
    let printed = Printed { with_its_own: its_own, ..oracle::printed(name) };
    assert!(beside.len() <= 4 && oracle::printed(name).with_its_own.is_empty());
    let (mut there, mut opposing) = ([None; 4], 0);
    for (i, (what, yours, _, _)) in beside.iter().enumerate() {
        let whose = if *yours { cast.by } else { 1 - cast.by };
        there[i] = Some(match what {
            Beside::A(permanent) => {
                opposing += i32::from(!*yours && permanent.is_a_creature());
                a_permanent(&mut state, &mut registry, *permanent, (whose, whose))
            }
            Beside::AToken => {
                opposing += i32::from(!*yours);
                let made = state.create_token("Plain Token", PlayerId(whose), 1, 1, Vec::new(), vec![CardType::Creature], Vec::new(), &registry);
                let id = made[0];
                std::mem::forget(made);
                id
            }
        });
    }
    state.active_player = caster;
    state.step = Step::PrecombatMain;
    state.priority_player = Some(caster);
    let spell = state.create_card(card, caster, Zone::Hand, &registry);
    mana_for_symbols(&mut state, caster, printed.cost);
    let mut expected = everything(&state, &registry);

    let targets = match at {
        CastAt::Nothing => Vec::new(),
        CastAt::TheOtherPlayer => vec![Target::Player(PlayerId(1 - cast.by))],
        CastAt::ItsCaster => vec![Target::Player(caster)],
    };
    cast_and_resolve(&mut state, &registry, spell, targets);

    assert!(state.awaiting_action.is_none());
    is_there_as_printed(&state, &registry, spell, printed, caster);
    *expected.of(spell) = printed.on_the_battlefield(*expected.of(spell), opposing);
    expected.of(spell).attached_to_player = match at {
        CastAt::Nothing => None,
        CastAt::TheOtherPlayer => Some(PlayerId(1 - cast.by)),
        CastAt::ItsCaster => Some(caster),
    };
    for (i, (what, _, (power, toughness), has)) in beside.iter().enumerate() {
        let id = there[i].expect("made");
        let seen = expected.of(id);
        seen.power_now = seen.power_now.map(|p| p + power);
        seen.toughness_now = seen.toughness_now.map(|t| t + toughness);
        let prints: &[Keyword] = match what {
            Beside::A(permanent) => permanent.card().keywords,
            Beside::AToken => &[],
        };
        for k in Keyword::ALL {
            assert!(state.has_keyword(id, k, &registry) == (prints.contains(&k) || has.contains(&k)));
        }
    }
    expected.players[usize::from(cast.by)].mana = 0;
    assert!(the_same(&everything(&state, &registry), &expected));
    std::mem::forget((registry, state));
}

const NO_KEYWORD: &[Keyword] = &[];
const A_CREATURE: Beside = Beside::A(Permanent::Creature);
const A_HUMAN: Beside = Beside::A(Permanent::Human);
const A_SPIRIT: Beside = Beside::A(Permanent::Spirit);
const A_WEREWOLF: Beside = Beside::A(Permanent::Werewolf);
const A_FLIER: Beside = Beside::A(Permanent::Flier);

use crate::cards::glorious_anthem::GloriousAnthem;
use crate::cards::isd::{
    angelic_overseer::AngelicOverseer, battleground_geist::BattlegroundGeist, curse_of_deaths_hold::CurseOfDeathsHold,
    full_moons_rise::FullMoonsRise, gallows_warden::GallowsWarden, heartless_summoning::HeartlessSummoning,
    intangible_virtue::IntangibleVirtue, mayor_of_avabruck::MayorOfAvabruck, night_revelers::NightRevelers,
    one_eyed_scarecrow::OneEyedScarecrow,
};

// "Creatures you control get +1/+1."
through_the_stack! {
    glorious_anthem_cast_by_the_first_player_gives_its_controllers_creatures_one_and_one: gives((Box::new(GloriousAnthem), "Glorious Anthem", NO_KEYWORD, FIRST, CastAt::Nothing,
        &[(A_CREATURE, YOURS, (1, 1), NO_KEYWORD), (A_SPIRIT, YOURS, (1, 1), NO_KEYWORD), (A_CREATURE, THEIRS, (0, 0), NO_KEYWORD), (Beside::A(Permanent::Artifact), YOURS, (0, 0), NO_KEYWORD)]));
    glorious_anthem_cast_by_the_second_player_gives_its_controllers_creatures_one_and_one: gives((Box::new(GloriousAnthem), "Glorious Anthem", NO_KEYWORD, SECOND, CastAt::Nothing,
        &[(A_CREATURE, YOURS, (1, 1), NO_KEYWORD), (A_CREATURE, THEIRS, (0, 0), NO_KEYWORD)]));
}

// "Other Spirit creatures you control get +1/+0.", of a Spirit.
through_the_stack! {
    battleground_geist_cast_by_the_first_player_gives_its_controllers_other_spirits_one_power: gives((Box::new(BattlegroundGeist), "Battleground Geist", NO_KEYWORD, FIRST, CastAt::Nothing,
        &[(A_SPIRIT, YOURS, (1, 0), NO_KEYWORD), (A_HUMAN, YOURS, (0, 0), NO_KEYWORD), (A_SPIRIT, THEIRS, (0, 0), NO_KEYWORD)]));
    battleground_geist_cast_by_the_second_player_gives_its_controllers_other_spirits_one_power: gives((Box::new(BattlegroundGeist), "Battleground Geist", NO_KEYWORD, SECOND, CastAt::Nothing,
        &[(A_SPIRIT, YOURS, (1, 0), NO_KEYWORD), (A_SPIRIT, THEIRS, (0, 0), NO_KEYWORD)]));
}

// "Other Spirit creatures you control get +0/+1.", of a Spirit.
through_the_stack! {
    gallows_warden_cast_by_the_first_player_gives_its_controllers_other_spirits_one_toughness: gives((Box::new(GallowsWarden), "Gallows Warden", NO_KEYWORD, FIRST, CastAt::Nothing,
        &[(A_SPIRIT, YOURS, (0, 1), NO_KEYWORD), (A_HUMAN, YOURS, (0, 0), NO_KEYWORD), (A_SPIRIT, THEIRS, (0, 0), NO_KEYWORD)]));
    gallows_warden_cast_by_the_second_player_gives_its_controllers_other_spirits_one_toughness: gives((Box::new(GallowsWarden), "Gallows Warden", NO_KEYWORD, SECOND, CastAt::Nothing,
        &[(A_SPIRIT, YOURS, (0, 1), NO_KEYWORD), (A_SPIRIT, THEIRS, (0, 0), NO_KEYWORD)]));
}

// "Other Human creatures you control get +1/+1.", of a Human.
through_the_stack! {
    mayor_of_avabruck_cast_by_the_first_player_gives_its_controllers_other_humans_one_and_one: gives((Box::new(MayorOfAvabruck), "Mayor of Avabruck", NO_KEYWORD, FIRST, CastAt::Nothing,
        &[(A_HUMAN, YOURS, (1, 1), NO_KEYWORD), (A_SPIRIT, YOURS, (0, 0), NO_KEYWORD), (A_HUMAN, THEIRS, (0, 0), NO_KEYWORD)]));
    mayor_of_avabruck_cast_by_the_second_player_gives_its_controllers_other_humans_one_and_one: gives((Box::new(MayorOfAvabruck), "Mayor of Avabruck", NO_KEYWORD, SECOND, CastAt::Nothing,
        &[(A_HUMAN, YOURS, (1, 1), NO_KEYWORD), (A_HUMAN, THEIRS, (0, 0), NO_KEYWORD)]));
}

// "As long as you control a Human, this creature has hexproof and
// indestructible."
through_the_stack! {
    angelic_overseer_with_a_human_of_its_controllers_has_hexproof_and_indestructible: gives((Box::new(AngelicOverseer), "Angelic Overseer", &[Keyword::Hexproof, Keyword::Indestructible], FIRST, CastAt::Nothing,
        &[(A_HUMAN, YOURS, (0, 0), NO_KEYWORD), (A_SPIRIT, THEIRS, (0, 0), NO_KEYWORD)]));
    angelic_overseer_cast_by_the_second_player_with_a_human_of_theirs_has_hexproof_and_indestructible: gives((Box::new(AngelicOverseer), "Angelic Overseer", &[Keyword::Hexproof, Keyword::Indestructible], SECOND, CastAt::Nothing,
        &[(A_HUMAN, YOURS, (0, 0), NO_KEYWORD)]));
    angelic_overseer_with_a_human_of_the_other_players_only_has_neither: gives((Box::new(AngelicOverseer), "Angelic Overseer", NO_KEYWORD, FIRST, CastAt::Nothing,
        &[(A_HUMAN, THEIRS, (0, 0), NO_KEYWORD), (A_SPIRIT, YOURS, (0, 0), NO_KEYWORD)]));
}

// "Werewolf creatures you control get +1/+0 and have trample."
through_the_stack! {
    full_moons_rise_cast_by_the_first_player_gives_its_controllers_werewolves_one_power_and_trample: gives((Box::new(FullMoonsRise), "Full Moon's Rise", NO_KEYWORD, FIRST, CastAt::Nothing,
        &[(A_WEREWOLF, YOURS, (1, 0), &[Keyword::Trample]), (A_HUMAN, YOURS, (0, 0), NO_KEYWORD), (A_WEREWOLF, THEIRS, (0, 0), NO_KEYWORD)]));
    full_moons_rise_cast_by_the_second_player_gives_its_controllers_werewolves_one_power_and_trample: gives((Box::new(FullMoonsRise), "Full Moon's Rise", NO_KEYWORD, SECOND, CastAt::Nothing,
        &[(A_WEREWOLF, YOURS, (1, 0), &[Keyword::Trample]), (A_WEREWOLF, THEIRS, (0, 0), NO_KEYWORD)]));
}

// "Creatures you control get -1/-1."
through_the_stack! {
    heartless_summoning_cast_by_the_first_player_takes_one_and_one_from_its_controllers_creatures: gives((Box::new(HeartlessSummoning), "Heartless Summoning", NO_KEYWORD, FIRST, CastAt::Nothing,
        &[(A_CREATURE, YOURS, (-1, -1), NO_KEYWORD), (A_SPIRIT, YOURS, (-1, -1), NO_KEYWORD), (A_CREATURE, THEIRS, (0, 0), NO_KEYWORD)]));
    heartless_summoning_cast_by_the_second_player_takes_one_and_one_from_its_controllers_creatures: gives((Box::new(HeartlessSummoning), "Heartless Summoning", NO_KEYWORD, SECOND, CastAt::Nothing,
        &[(A_CREATURE, YOURS, (-1, -1), NO_KEYWORD), (A_CREATURE, THEIRS, (0, 0), NO_KEYWORD)]));
}

// "This creature has haste as long as an opponent controls a Human."
through_the_stack! {
    night_revelers_with_a_human_of_the_other_players_has_haste: gives((Box::new(NightRevelers), "Night Revelers", &[Keyword::Haste], FIRST, CastAt::Nothing,
        &[(A_HUMAN, THEIRS, (0, 0), NO_KEYWORD), (A_SPIRIT, YOURS, (0, 0), NO_KEYWORD)]));
    night_revelers_cast_by_the_second_player_with_a_human_of_the_first_players_has_haste: gives((Box::new(NightRevelers), "Night Revelers", &[Keyword::Haste], SECOND, CastAt::Nothing,
        &[(A_HUMAN, THEIRS, (0, 0), NO_KEYWORD)]));
    night_revelers_with_a_human_of_its_controllers_only_has_no_haste: gives((Box::new(NightRevelers), "Night Revelers", NO_KEYWORD, FIRST, CastAt::Nothing,
        &[(A_HUMAN, YOURS, (0, 0), NO_KEYWORD), (A_SPIRIT, THEIRS, (0, 0), NO_KEYWORD)]));
}

// "Creatures with flying your opponents control get -1/-0."
through_the_stack! {
    one_eyed_scarecrow_cast_by_the_first_player_takes_one_power_from_the_other_players_fliers: gives((Box::new(OneEyedScarecrow), "One-Eyed Scarecrow", NO_KEYWORD, FIRST, CastAt::Nothing,
        &[(A_FLIER, THEIRS, (-1, 0), NO_KEYWORD), (A_CREATURE, THEIRS, (0, 0), NO_KEYWORD), (A_FLIER, YOURS, (0, 0), NO_KEYWORD)]));
    one_eyed_scarecrow_cast_by_the_second_player_takes_one_power_from_the_other_players_fliers: gives((Box::new(OneEyedScarecrow), "One-Eyed Scarecrow", NO_KEYWORD, SECOND, CastAt::Nothing,
        &[(A_FLIER, THEIRS, (-1, 0), NO_KEYWORD), (A_FLIER, YOURS, (0, 0), NO_KEYWORD)]));
}

// "Creature tokens you control get +1/+1 and have vigilance."
through_the_stack! {
    intangible_virtue_cast_by_the_first_player_gives_its_controllers_creature_tokens_one_and_one_and_vigilance: gives((Box::new(IntangibleVirtue), "Intangible Virtue", NO_KEYWORD, FIRST, CastAt::Nothing,
        &[(Beside::AToken, YOURS, (1, 1), &[Keyword::Vigilance]), (A_CREATURE, YOURS, (0, 0), NO_KEYWORD), (Beside::AToken, THEIRS, (0, 0), NO_KEYWORD)]));
    intangible_virtue_cast_by_the_second_player_gives_its_controllers_creature_tokens_one_and_one_and_vigilance: gives((Box::new(IntangibleVirtue), "Intangible Virtue", NO_KEYWORD, SECOND, CastAt::Nothing,
        &[(Beside::AToken, YOURS, (1, 1), &[Keyword::Vigilance]), (Beside::AToken, THEIRS, (0, 0), NO_KEYWORD)]));
}

// "Creatures enchanted player controls get -1/-1.", of a Curse.
through_the_stack! {
    curse_of_deaths_hold_cast_at_the_other_player_takes_one_and_one_from_their_creatures: gives((Box::new(CurseOfDeathsHold), "Curse of Death's Hold", NO_KEYWORD, FIRST, CastAt::TheOtherPlayer,
        &[(A_CREATURE, THEIRS, (-1, -1), NO_KEYWORD), (A_SPIRIT, THEIRS, (-1, -1), NO_KEYWORD), (A_CREATURE, YOURS, (0, 0), NO_KEYWORD)]));
    curse_of_deaths_hold_cast_by_the_second_player_at_the_first_takes_one_and_one_from_their_creatures: gives((Box::new(CurseOfDeathsHold), "Curse of Death's Hold", NO_KEYWORD, SECOND, CastAt::TheOtherPlayer,
        &[(A_CREATURE, THEIRS, (-1, -1), NO_KEYWORD), (A_CREATURE, YOURS, (0, 0), NO_KEYWORD)]));
    curse_of_deaths_hold_cast_at_its_caster_takes_one_and_one_from_their_own_creatures: gives((Box::new(CurseOfDeathsHold), "Curse of Death's Hold", NO_KEYWORD, FIRST, CastAt::ItsCaster,
        &[(A_CREATURE, YOURS, (-1, -1), NO_KEYWORD), (A_CREATURE, THEIRS, (0, 0), NO_KEYWORD)]));
}
