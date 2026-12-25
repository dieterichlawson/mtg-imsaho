//! Saves written by earlier versions of the rules engine, as this one plays
//! them.
//!
//! A save is the engine's state as it was, so what the engine stops keeping
//! or stops asking is still in the files written before. Serde passes over a
//! field it does not know, and a field it does not find is its default:
//! read like that, a permanent that was a copy had forgotten it was one, a
//! player who had mulliganed owed no card for it, a Fiend Hunter that had
//! died returned nothing, and a game waiting on a question no longer asked
//! was refused. Each change of that kind has its part here, told by what
//! only the older saves hold, or do not.

use mtg_engine::cards::CardRegistry;
use mtg_engine::ids::{CardId, ObjectId, PlayerId};
use mtg_engine::state::{Departed, GameState, OPENING_HAND_SIZE};
use mtg_engine::types::{Keyword, Zone};
use serde_json::{json, Value};

/// The question a save waits on, where that is a choice made as something
/// resolves.
const ASKED: &str = "/state/awaiting_action/ResolutionChoice";

/// What is left to do for an older save once it is read, since it takes the
/// engine: [`finish`] does it.
pub struct Unfinished {
    /// Tokens not made yet, each a copy of that object which that player was
    /// to create.
    tokens: Vec<(ObjectId, PlayerId)>,
    /// It says nothing of what the permanents that left had been.
    nothing_departed: bool,
}

/// `save`, written by any version, as this one would have written it, but
/// for what this returns. `None` if nothing in it is from before.
pub fn bring_up_to_date(save: &mut Value, registry: &CardRegistry) -> Option<Unfinished> {
    save.get("state").filter(|state| state.is_object())?;
    let order = no_damage_order(save);
    let copies = split_copy_grantor(save, registry);
    let mulligans = finish_mulligans_taken(save);
    let search = ask_whether_to_search(save);
    let tokens = tokens_waiting_to_be_copies(save);
    let faces = face_of_copied_tokens(save);
    let nothing_departed = save["state"].get("departed").is_none();
    (order || copies || mulligans || search || tokens.is_some() || faces || nothing_departed)
        .then(|| Unfinished { tokens: tokens.unwrap_or_default(), nothing_departed })
}

/// Do what [`bring_up_to_date`] left to the engine.
pub fn finish(state: &mut GameState, unfinished: &Unfinished, registry: &CardRegistry) {
    if unfinished.nothing_departed {
        state.departed = departed(state, registry);
    }
    ask_for_tokens(state, &unfinished.tokens, registry);
}

/// The attacking player announced a damage assignment order as blockers were
/// declared, a question no longer asked: the next thing that happens is the
/// active player getting priority (CR 509.2). So the question is taken out
/// and they have it.
///
/// An order already announced says nothing now but in which order the
/// blockers are asked about, which is the order they are listed in: a save
/// waiting on what goes to the second of three has it from the first in the
/// order announced, and the rest is divided among the others.
fn no_damage_order(save: &mut Value) -> bool {
    let waiting = save.pointer(&format!("{ASKED}/choice/ChooseDamageAssignmentOrder")).is_some();
    if waiting {
        save["state"]["awaiting_action"] = Value::Null;
        save["state"]["priority_player"] = save["state"]["active_player"].clone();
    }
    let Some(combat) = save.pointer_mut("/state/combat").and_then(Value::as_object_mut) else { return waiting };
    let Some(orders) = combat.remove("damage_assignment_order") else { return waiting };
    for (attacker, order) in orders.as_object().into_iter().flatten() {
        let blockers = combat.get_mut("blocker_assignments").and_then(|b| b.get_mut(attacker)).and_then(Value::as_array_mut);
        if let (Some(blockers), Some(order)) = (blockers, order.as_array()) {
            blockers.sort_by_key(|b| order.iter().position(|o| o == b).unwrap_or(order.len()));
        }
    }
    true
}

/// `copy_grantor`, on a permanent a copy effect had made another card, was
/// two things: the card it is printed as, which it is again once it leaves
/// the battlefield (CR 400.7), and, where that card's own effect did the
/// copying, the card whose "except it has" ability it has (707.9a). They are
/// `printed_as` and `copied_ability` now.
fn split_copy_grantor(node: &mut Value, registry: &CardRegistry) -> bool {
    match node {
        Value::Object(fields) => {
            let grantor = fields.remove("copy_grantor");
            let found = grantor.is_some();
            if let Some(card) = card_of(grantor.as_ref()) {
                let gives_one = registry.get(card).is_some_and(|c| c.chooses_copy_as_it_enters());
                // A card that chooses what it enters as, and was not asked
                // or chose nothing, was made a copy by another's effect.
                let chose = fields.get("entering_copy_choice").is_some_and(|c| c.get("Copy").is_some());
                // A token copied from a copy was never asked, and is printed
                // as nothing: it had the card for the ability, and for not
                // being double-faced though what it shows is (CR 707.8a).
                let token_of_a_copy = gives_one && !chose && fields.get("is_token") == Some(&json!(true));
                if gives_one && (chose || token_of_a_copy) {
                    fields.insert("copied_ability".into(), json!(card));
                }
                let one_face_of_two = card_of(fields.get("card_id"))
                    .is_some_and(|shown| registry.has_back_face(shown) && !registry.has_back_face(card));
                if !token_of_a_copy || one_face_of_two {
                    fields.insert("printed_as".into(), json!(card));
                }
            }
            fields.values_mut().fold(found, |found, value| split_copy_grantor(value, registry) || found)
        }
        Value::Array(values) => values.iter_mut()
            .fold(false, |found, value| split_copy_grantor(value, registry) || found),
        _ => false,
    }
}

/// What a token of no card is printed as is its `token_face`, beside what
/// effects have made of it since. A permanent that had entered as a copy of
/// one kept the face it was made with, or had none, and is printed as what
/// it copied (CR 707.3). Its name says which subtypes that has ("Zombie
/// Token", 111.4), and the rest is what the copy has.
fn face_of_copied_tokens(save: &mut Value) -> bool {
    let mut found = false;
    for o in save["state"]["objects"].as_object_mut().into_iter().flat_map(|all| all.values_mut()) {
        if card_of(o.get("card_id")) != Some(CardId(0)) || o["token_face"]["name"] == o["name"] {
            continue;
        }
        let Some(types) = o["name"].as_str().and_then(|n| n.strip_suffix(" Token")) else { continue };
        let subtypes: Vec<&str> = types.split_whitespace().collect();
        let face = json!({
            "name": o["name"], "power": o["power"], "toughness": o["toughness"], "colors": o["colors"],
            "keywords": o["keywords"], "card_types": o["card_types"], "subtypes": subtypes,
        });
        o["token_face"] = face;
        found = true;
    }
    found
}

fn card_of(id: Option<&Value>) -> Option<CardId> {
    id?.as_u64().and_then(|n| u32::try_from(n).ok()).map(CardId)
}

/// A mulligan was seven new cards at once, and the cards it puts on the
/// bottom were owed until every player had kept. Each mulligan is finished
/// before anyone declares again now (CR 103.5: a player "draws a new hand of
/// cards equal to their starting hand size, then puts a number of those
/// cards equal to the number of times that player has taken a mulligan on
/// the bottom").
///
/// So whoever owes cards puts them on the bottom first, in turn order, and
/// then declares with the hand that leaves, as they would have: one who had
/// kept did so holding all seven.
fn finish_mulligans_taken(save: &mut Value) -> bool {
    let state = &mut save["state"];
    let Some(fields) = state.as_object_mut() else { return false };
    if fields.remove("mulligan_round_mulled").is_none() {
        return false;
    }
    let asked = |state: &Value| ["MulliganDecision", "BottomAfterMulligan"].iter()
        .any(|kind| state["awaiting_action"].get(kind).is_some());
    let Some(players) = state["players"].as_array().map(Vec::len).filter(|_| asked(state)) else { return true };

    let first = state["active_player"].as_u64().and_then(|p| usize::try_from(p).ok()).filter(|&p| p < players).unwrap_or(0);
    let mut owing = Vec::new();
    for p in (0..players).map(|i| (first + i) % players) {
        let taken = state["players"][p]["mulligan_count"].as_u64().and_then(|n| usize::try_from(n).ok()).unwrap_or(0);
        // The seventh leaves no hand, and there is no eighth.
        let owed = taken.min(OPENING_HAND_SIZE);
        let hand = state["objects"].as_object().map_or(0, |objects|
            objects.values().filter(|o| o["zone"] == "Hand" && o["owner"] == json!(p)).count());
        if owed > 0 && hand + owed > OPENING_HAND_SIZE {
            state["players"][p]["mulligan_count"] = json!(owed);
            state["players"][p]["mulligan_kept"] = json!(false);
            owing.push((p, owed));
        }
    }
    if owing.is_empty() {
        // Nobody has mulliganed: what was owed was nothing.
        state["pending_mulligan_bottoms"] = json!([]);
        return true;
    }
    let (player, count) = owing.remove(0);
    state["awaiting_action"] = json!({"BottomAfterMulligan": {"player": player, "count": count}});
    state["pending_mulligan_bottoms"] = json!(owing);
    state["mulligan_round_position"] = json!(0);
    true
}

/// "Its controller may search their library for a basic land card" (Ghost
/// Quarter) was one question, which card or none. It is two: whether to
/// search, and what to take. The first is the one to ask.
fn ask_whether_to_search(save: &mut Value) -> bool {
    if save.pointer(&format!("{ASKED}/choice/ChooseTarget/effect/FinishLibrarySearch")).is_none() {
        return false;
    }
    let source = save["state"]["awaiting_action"]["ResolutionChoice"]["source"].clone();
    save["state"]["awaiting_action"]["ResolutionChoice"]["choice"] = json!({"YesNo": {
        "description": "Ghost Quarter: search your library for a basic land card, put it onto the battlefield, then shuffle?",
        "source_card": source,
    }});
    true
}

/// A token copy of a card that chooses what it enters as was not made until
/// its creator had been asked, and what waited was which object to copy. The
/// token itself waits now (`GameState::arriving_tokens`), so the question is
/// taken out, for `ask_for_tokens` to create them and ask it.
fn tokens_waiting_to_be_copies(save: &mut Value) -> Option<Vec<(ObjectId, PlayerId)>> {
    let waiting = save["state"].as_object_mut()?.remove("pending_token_copies")?;
    if save.pointer(&format!("{ASKED}/choice/ChooseTarget/effect/EnterAsCopyToken")).is_some() {
        save["state"]["awaiting_action"] = Value::Null;
    }
    // That each waits was the last thing logged, and is logged again.
    if let Some(log) = save.pointer_mut("/state/game_log").and_then(Value::as_array_mut) {
        while log.last().and_then(|e| e["message"].as_str()).is_some_and(|m| m.ends_with(" token is choosing what to enter as")) {
            log.pop();
        }
    }
    Some(waiting.as_array()?.iter().filter_map(|t| {
        Some((ObjectId(t["of"].as_u64()?), PlayerId(u8::try_from(t["owner"].as_u64()?).ok()?)))
    }).collect())
}

/// What a permanent was as it left is kept for an ability of its that is
/// still to resolve (CR 608.2h), and used to be read off the card it had
/// become: which creature a Fiend Hunter exiled was a note on the card in
/// the graveyard, and is asked of what was kept. So each card that has left
/// the battlefield is what it was, as that card has it.
fn departed(state: &GameState, registry: &CardRegistry) -> Vec<Departed> {
    state.objects_in_id_order().into_iter()
        .filter(|o| !matches!(o.zone, Zone::Battlefield | Zone::Stack))
        .filter_map(|o| Some(Departed {
            id: o.id,
            zone_changes: o.zone_change_count.checked_sub(1)?,
            controller: o.last_controller?,
            is_token: o.is_token,
            name: state.name_of(o.id, registry),
            card_types: state.card_types_of(o.id, registry),
            subtypes: state.subtypes_of(o.id, registry),
            keywords: Keyword::ALL.into_iter().filter(|&k| state.has_keyword(o.id, k, registry)).collect(),
            card_state: o.card_state.clone(),
            attached_to: None,
        }))
        .collect()
}

/// Create the tokens found not made yet, which asks what each enters as,
/// unless another question is open already.
fn ask_for_tokens(state: &mut GameState, tokens: &[(ObjectId, PlayerId)], registry: &CardRegistry) {
    if tokens.is_empty() {
        return;
    }
    for &(of, owner) in tokens {
        state.create_token_copy(of, owner, registry);
    }
    mtg_engine::replacement::process_pending_entry_choices(state, registry);
}
