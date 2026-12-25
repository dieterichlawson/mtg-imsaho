//! Ranges of the rules of priority, costs, damage, counters, the zones and
//! what a permanent is (117 to 405 of the Comprehensive Rules in force,
//! effective November 6, 2026) that only the prover had ranged over, one
//! engine function at a time with its neighbours stood in for. Here every
//! function is the shipped one: every combination of what each test says it
//! ranges over, played through the engine's own game loop, every action one
//! the engine offers, and what must come of it worked out from the rule.
mod common;
#[path = "common/every.rs"]
mod every;
#[path = "common/table.rs"]
mod table;

use common::*;
use every::every;
use mtg_engine::actions::ResolvedChoice;
use mtg_engine::state::ResolutionChoiceKind;
use mtg_engine::types::*;
use std::collections::BTreeSet;
use table::*;

// ---------------------------------------------------------------------------
// The answer to what order triggered abilities go on the stack in: 603.3b
// ---------------------------------------------------------------------------

/// All there is to a game, to compare with, but its log and the engine's list
/// of what the last action did, which it begins anew with each.
fn all_of(state: &mtg_engine::state::GameState) -> serde_json::Value {
    let mut s = state.clone();
    s.game_log.clear();
    s.forget_events();
    let mut all = serde_json::to_value(&s).expect("a game can be written down");
    // How many answers there have been, the refused among them.
    all.as_object_mut().unwrap().remove("submit_seq");
    all
}

/// The two are the same; or which fields are not.
fn same(is: &serde_json::Value, was: &serde_json::Value, why: &str) {
    if is == was { return; }
    let (is, was) = (is.as_object().unwrap(), was.as_object().unwrap());
    let changed: Vec<String> = is.iter().filter(|(k, v)| was.get(*k) != Some(v)).map(|(k, v)| format!("{k}: {v}, was {}", was[k])).collect();
    panic!("{why}, and yet {}", changed.join("; "));
}

/// CR 603.3b: "each player, in APNAP order, puts each triggered ability they
/// control [...] on the stack in any order they choose". 405.3: "those
/// controlled by the active player are put on lowest, followed by each other
/// player's objects in APNAP order [...]. If a player controls more than one
/// of these objects, that player chooses their relative order on the stack."
///
/// An order is each of them once. Whatever else is answered is no order: the
/// game stands as it did, to the last field, and asks again.
#[test]
fn every_answer_that_is_no_order_of_the_triggers_leaves_the_question_as_it_was() {
    let names = ["Lumberknot", "Murder of Crows", "Village Cannibals", "Galvanic Juggernaut"];
    let way = Way::new();
    every("two to four triggered abilities of different creatures of either player's, set off by one death in either player's turn, the other player having one more or none; answered with every list of numbers from none to the number of abilities, which is past the last, as long as there are abilities or shorter, or one longer for two and three; or with every single number as far as two past the last, and the same again for those that are left",
        |e| {
            let (active, who, more, n) = (e.one(&[P0, P1]), e.one(&[P0, P1]), e.yes(), 2 + e.of(3));
            let (t, theirs, one_more, before) = way.at(0, (active, who, more, n), || {
                let mut t = Table::new(Step::PrecombatMain, active);
                let theirs: Vec<ObjectId> = names[..n].iter().map(|name| t.put(name, who)).collect();
                let one_more = more.then(|| t.put("Lumberknot", other(who)));
                let doomed = t.put("Selfless Cathar", P0);
                t.start();
                t.play_through(active, "Lightning Bolt", &[obj(doomed)]);
                let before = all_of(&t.state);
                (t, theirs, one_more, before)
            });
            let mut t = t;
            // The other player's is below if it is their turn, and above, if
            // it is not, once this question is answered.
            let below: Vec<On> = one_more.filter(|_| who != active).map(On::Trigger).into_iter().collect();
            let above: Vec<On> = one_more.filter(|_| who == active).map(On::Trigger).into_iter().collect();
            let asked = |t: &Table, left: &[ObjectId]| match t.prompt() {
                (p, ResolutionChoiceKind::ChooseTriggerOrder { options, details, .. }) => {
                    assert_eq!((p, details.iter().map(|d| d.source).collect::<Vec<_>>()), (who, left.to_vec()));
                    options
                }
                other => panic!("{other:?}"),
            };
            asked(&t, &theirs);
            assert_eq!(t.stack(), below, "nothing of theirs is on the stack before they answer");

            let mut left = theirs;
            let mut on = below;
            if e.yes() {
                let long = e.of(if n < 4 { n + 2 } else { n + 1 });
                let order: Vec<usize> = (0..long).map(|_| e.of(n + 1)).collect();
                t.answer(ResolvedChoice::ChosenOrder(order.clone()));
                if order.iter().copied().collect::<BTreeSet<_>>() != (0..n).collect() || long != n {
                    same(&all_of(&t.state), &before, &format!("{order:?} is no order of {n}"));
                    return;
                }
                on.extend(order.iter().map(|&k| On::Trigger(left[k])));
            } else {
                // One is chosen after the other, until one is left.
                let mut before = before;
                while left.len() > 1 {
                    let options = asked(&t, &left);
                    let k = e.of(left.len() + 2);
                    t.answer(ResolvedChoice::ChosenIndex(k, options.get(k).cloned().unwrap_or_default()));
                    if k >= left.len() {
                        same(&all_of(&t.state), &before, &format!("{k} is none of {}", left.len()));
                        return;
                    }
                    on.push(On::Trigger(left.remove(k)));
                    if left.len() > 1 { assert_eq!(t.stack(), on); }
                    before = all_of(&t.state);
                }
                on.push(On::Trigger(left[0]));
            }
            on.extend(above);
            assert_eq!(t.stack(), on, "the first of an order is put on the stack first");
            assert_eq!(t.holder(), active);
        });
}
