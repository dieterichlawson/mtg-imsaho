use rand::{Rng, SeedableRng};
use rand_chacha::ChaCha12Rng;
use mtg_engine::actions::{Action, CombatPrompt};
use mtg_engine::view::GameView;

use crate::Player;

/// A player that picks randomly from legal actions.
pub struct RandomPlayer<R = ChaCha12Rng> {
    name: String,
    /// `rand`'s `StdRng` is this generator, and seeds it the same way, so
    /// a seed plays the game it always played. Named here because it can
    /// say where it is in its stream, which `StdRng` hides: a save carries
    /// that, so a resumed seat continues the saved game's draws instead of
    /// starting its stream again (#844).
    ///
    /// Any other generator works for a seat that is never saved: the fuzz
    /// target (`fuzz/`) hands it one that reads the fuzzer's input, so
    /// every choice the seat makes comes from bytes the fuzzer can steer.
    rng: R,
}

/// How often this seat backs out of a cast-time prompt instead of
/// answering it.
///
/// Every one of the engine's four `CancelCast` un-stash arms — the fixes
/// for #123, #262 and #290 — was unreachable to the fuzzer, because the
/// only seat it plays always answered with a set or a funding response:
/// 547 structured cast prompts in 70 seeded games, zero cancelled. Those
/// arms are exactly where a spell or an activation gets stranded if the
/// un-stash is wrong, which is the structural wrongness
/// `--check-invariants` exists to catch (issue #457).
///
/// Small on purpose: a seat that cancels often stops casting X spells,
/// which would trade this coverage for the coverage that already works.
const CANCEL_CHANCE: f64 = 0.05;

/// How often an eligible creature blocks at all.
const BLOCK_CHANCE: f64 = 0.5;

/// How often this seat puts two or more blockers on one attacker, when it
/// has that many that legally can.
///
/// Without this a gang block — and the division of combat damage among two
/// blockers (CR 510.1c) that only a gang block raises, and the legal side
/// of CR 509.1b — is reached by coincidence or not at all. See the comment
/// at the declaration.
const GANG_BLOCK_CHANCE: f64 = 0.25;

/// How often this seat makes a declaration the rules refuse anyway: a
/// block of what the creature can't block, a block by fewer than it takes,
/// an attack without a creature that must.
///
/// Kept, and rolled rather than stumbled into: the engine takes such a
/// declaration back whole and asks again (CR 508.1, 509.1), and only this
/// seat fuzzes that. Rare enough that the seat is not long about it: the
/// harness stops a seat after 100 answers that change nothing.
const ILLEGAL_DECLARATION_CHANCE: f64 = 0.15;

/// How often this seat mulligans a hand it is offered.
///
/// It never did. 140 mulligan decisions over 70 seeded games, 140 keeps —
/// so `MulliganMull`, the whole `BottomAfterMulligan` half of the London
/// mulligan, and every invariant written for that path had never been seen
/// by a fuzz game (issue #456). The old comment called keeping a
/// "deterministic mulligan policy", but a seeded roll is just as
/// deterministic; what the constant bought was a stable opening hand, not
/// reproducibility.
const MULLIGAN_CHANCE: f64 = 0.25;

impl<R: Rng> RandomPlayer<R> {
    /// A seat whose every choice comes from `rng`.
    #[must_use]
    pub fn with_rng(name: &str, rng: R) -> Self {
        Self { name: name.to_string(), rng }
    }
}

impl RandomPlayer {
    #[must_use]
    pub fn new(name: &str) -> Self {
        Self { name: name.to_string(), rng: ChaCha12Rng::from_entropy() }
    }

    /// A player whose choices replay identically for the same seed. Pair with
    /// `GameConfig::rng_seed` to make a whole game deterministic.
    #[must_use]
    pub fn with_seed(name: &str, seed: u64) -> Self {
        Self { name: name.to_string(), rng: ChaCha12Rng::seed_from_u64(seed) }
    }

    /// Where this seat's draws are: its key and its position in the stream,
    /// as `<64 hex digits>:<word position>`. [`restore_rng`] puts a seat
    /// back there, so a resumed game is the saved one (#844).
    ///
    /// [`restore_rng`]: Self::restore_rng
    #[must_use]
    pub fn rng_state(&self) -> String {
        let key: String = self.rng.get_seed().iter().map(|b| format!("{b:02x}")).collect();
        format!("{key}:{}", self.rng.get_word_pos())
    }

    /// Put the seat back at a position [`rng_state`](Self::rng_state)
    /// wrote. `Err` says what is wrong with the text, and leaves the seat
    /// as it was.
    pub fn restore_rng(&mut self, state: &str) -> Result<(), String> {
        let (key, pos) = state.split_once(':')
            .ok_or_else(|| format!("'{state}' is not <key>:<position>"))?;
        if key.len() != 64 || !key.is_ascii() {
            return Err(format!("the key '{key}' is not 64 hex digits"));
        }
        let mut seed = [0u8; 32];
        for (i, b) in seed.iter_mut().enumerate() {
            *b = u8::from_str_radix(&key[2 * i..2 * i + 2], 16)
                .map_err(|_| format!("the key '{key}' is not 64 hex digits"))?;
        }
        let pos: u128 = pos.parse().map_err(|_| format!("the position '{pos}' is not a number"))?;
        let mut rng = ChaCha12Rng::from_seed(seed);
        rng.set_word_pos(pos);
        self.rng = rng;
        Ok(())
    }
}

impl<R: Rng> RandomPlayer<R> {
    /// Back out of the cast this prompt belongs to?
    ///
    /// Only ever asked at the three prompt kinds the engine accepts
    /// `CancelCast` for — the two `ChooseXFunding` arms, `ChooseTargetSet`
    /// and `ChooseExileFromGraveyard`. Anywhere else it is an answer of the
    /// wrong shape, which the engine refuses while leaving the question
    /// standing, and a seat that answered that way would spin (#457).
    fn cancels_the_cast(&mut self) -> bool {
        self.rng.gen_bool(CANCEL_CHANCE)
    }
}

impl<R: Rng> Player for RandomPlayer<R> {
    fn name(&self) -> &str {
        &self.name
    }

    fn choose_action(&mut self, view: &GameView, legal: &mtg_engine::engine::LegalActions) -> Action {
        let legal_actions = &legal.actions;

        // X-cost funding: no enumerated actions to pick from. The value is
        // rolled across the X values the board can actually fund and then
        // allocated the way the terminal allocates it.
        //
        // Rolled across `fundable_x_values`, not `0..=max_announceable_x()`.
        // Those differ whenever a source makes more than one mana a tap: a
        // lone Sol Ring funds 0 and 2 and nothing between, and rolling 1
        // got the allocator's shortfall arm, whose response this seat
        // discarded the second element of — so the seat announced an X it
        // did not roll, silently, and `validate` was happy because an
        // under-funded response is a legal response. That is CLAUDE.md's
        // rule 2 by a back route: the seat's answer collapses onto a legal
        // no-op that no invariant can see (#593). Roll the fundable set and
        // the rolled X is the announced X, so a shortfall here is a bug.
        //
        // NOT the maximum, which is what this used to do — drain the pool,
        // tap every group to its `max_contribution` — and
        // `FundingOptions::max_x` is defined as exactly that sum, so the
        // announced X was `max_announceable_x()` on every board, every
        // seed and every card. Never an intermediate X; never a response
        // that funds less than the board allows, so `funding::validate`'s
        // error arms and the under-tapping branch were reached by no seat;
        // and X's own rules (CR 601.2b, CR 120.8 for a zero-damage Devil's
        // Play, the `x_discount` reduction of CR 601.2f) exercised at one
        // point of their range per board. The same defect as #455, #456 and
        // #457 below with the sign flipped, and this seat is what the
        // invariant fuzzer plays (#564).
        if let Some(mtg_engine::state::ResolutionChoiceKind::ChooseXFunding { options, .. }) =
            legal.resolution_prompt.as_ref()
        {
            use mtg_engine::actions::ResolvedChoice;
            if self.cancels_the_cast() {
                return Action::ResolveChoice { choice: ResolvedChoice::CancelCast };
            }
            let fundable = mtg_engine::funding::fundable_x_values(options);
            let x = fundable[self.rng.gen_range(0..fundable.len())];
            let (response, shortfall) = mtg_engine::funding::allocate_for_x(options, x);
            debug_assert_eq!(
                shortfall, 0,
                "fundable_x_values offered X = {x} and the allocator could not fund it"
            );
            return Action::ResolveChoice { choice: ResolvedChoice::XFunding(response) };
        }

        // Exile-from-graveyard additional cost. The count is rolled across
        // the whole range, not taken at the minimum.
        //
        // For a fixed-count cost — Stitched Drake, Makeshift Mauler, Corpse
        // Lunge, Skaab Goliath, Skaab Ruinator — `min == max` and the roll
        // is the forced answer either way. For `ExileXFromGraveyard` the
        // count IS X, and `min` is zero: taking it meant this seat cast
        // Harvest Pyre 191 times in 20 seeded games, exiled nothing every
        // time, and dealt 0 damage every time, which CR 120.8 makes nothing
        // at all. The one card in the pool with that cost had its whole
        // "this spell does damage" half invisible to the fuzzer (#455).
        //
        // A random subset rather than the first `how_many`, for the reason
        // the target set below gives: in order, the oldest cards in the
        // graveyard are the only ones ever exiled.
        if let Some(mtg_engine::state::ResolutionChoiceKind::ChooseExileFromGraveyard {
            options, min, max, ..
        }) = legal.resolution_prompt.as_ref()
        {
            use mtg_engine::actions::ResolvedChoice;
            use rand::seq::SliceRandom;
            if self.cancels_the_cast() {
                return Action::ResolveChoice { choice: ResolvedChoice::CancelCast };
            }
            let how_many = if max > min { self.rng.gen_range(*min..=*max) } else { *min };
            let chosen: Vec<mtg_engine::ids::ObjectId> =
                options.choose_multiple(&mut self.rng, how_many).copied().collect();
            return Action::ResolveChoice { choice: ResolvedChoice::ChosenExileSet(chosen) };
        }

        // An "up to N" target slot: no enumerated actions — the subsets are
        // exponential in the board — so the count is rolled and the targets
        // taken in order, no target twice (CR 601.2c).
        //
        // NOT the minimum, unlike the costs above. `min` is zero for every
        // "up to N" slot in the pool, so taking it would mean this seat
        // never casts Feeling of Dread at a creature, never taps anything
        // with it, and never resolves the half of those cards that does
        // something — and this seat is what the invariant fuzzer plays.
        if let Some(mtg_engine::state::ResolutionChoiceKind::ChooseTargetSet {
            options, min, max, by_count, ..
        }) = legal.resolution_prompt.as_ref()
        {
            use mtg_engine::actions::ResolvedChoice;
            use rand::seq::SliceRandom;
            if self.cancels_the_cast() {
                return Action::ResolveChoice { choice: ResolvedChoice::CancelCast };
            }
            // A modal set's count is its mode, and each mode names from its
            // own list: roll the mode, then the targets from that list. A
            // count rolled over the union drew a legal two-Zombie pair for
            // Ghoulcaller's Chant 1 time in 28, so mode two was fuzzed in
            // 1.8% of casts (issue #666).
            if !by_count.is_empty() {
                let (n, allowed) = &by_count[self.rng.gen_range(0..by_count.len())];
                let chosen: Vec<mtg_engine::actions::Target> =
                    allowed.choose_multiple(&mut self.rng, *n).cloned().collect();
                return Action::ResolveChoice { choice: ResolvedChoice::ChosenTargetSet(chosen) };
            }
            let how_many = if max > min { self.rng.gen_range(*min..=*max) } else { *min };
            // A random subset, not the first `how_many`: taking them in
            // order would mean the last creature on a wide board is never
            // targeted at all.
            let chosen: Vec<mtg_engine::actions::Target> =
                options.choose_multiple(&mut self.rng, how_many).cloned().collect();
            return Action::ResolveChoice { choice: ResolvedChoice::ChosenTargetSet(chosen) };
        }

        // A set of objects chosen while something resolves (Curse of
        // Oblivion's two cards). Roll the count and take a random subset,
        // for the same reason the target set above does: the minimum is
        // sometimes zero, and a seat that always answers with nothing is a
        // seat that never exercises the effect.
        if let Some(mtg_engine::state::ResolutionChoiceKind::ChooseObjectSet {
            options, min, max, effect, ..
        }) = legal.resolution_prompt.as_ref()
        {
            use mtg_engine::actions::ResolvedChoice;
            use rand::seq::SliceRandom;
            // The creatures an activation's cost taps (#670) are a cost still
            // being assembled, and backing out of it is an engine path of its
            // own: take it now and then, or no fuzz game ever does.
            if matches!(effect, mtg_engine::state::PendingEffect::PayActivationTaps { .. })
                && self.rng.gen_bool(0.1)
            {
                return Action::ResolveChoice { choice: ResolvedChoice::CancelCast };
            }
            let how_many = if max > min { self.rng.gen_range(*min..=*max) } else { *min };
            let chosen: Vec<mtg_engine::ids::ObjectId> =
                options.choose_multiple(&mut self.rng, how_many).copied().collect();
            return Action::ResolveChoice { choice: ResolvedChoice::ChosenObjectSet(chosen) };
        }

        // An ordering prompt (CR 603.3b, triggers) is
        // answered two ways by the seats people and models sit at: the
        // CLI, the LLM seat and the page all send the whole order at once
        // as `ChosenOrder`, while `legal.actions` enumerates only "this one
        // next". Answering only from the list left the whole-order engine
        // path — the permutation check, lifting the group out of its
        // queue — to the unit tests, and no fuzz game reached it (issue
        // #665). Roll the shape, then roll the order.
        let ordering_len = match legal.resolution_prompt.as_ref() {
            Some(mtg_engine::state::ResolutionChoiceKind::ChooseTriggerOrder { options, .. }) =>
                Some(options.len()),
            _ => None,
        };
        if let Some(n) = ordering_len.filter(|&n| n > 1) {
            if self.rng.gen_bool(0.5) {
                use rand::seq::SliceRandom;
                let mut order: Vec<usize> = (0..n).collect();
                order.shuffle(&mut self.rng);
                return Action::ResolveChoice {
                    choice: mtg_engine::actions::ResolvedChoice::ChosenOrder(order),
                };
            }
        }

        // Dividing combat damage among blockers (CR 510.1c): roll the
        // amount uniformly over everything the prompt allows, from none to
        // all that is left. A seat that answered with the least would put
        // every point on the last blocker, and one that answered with
        // lethal would never leave a blocker short of it, over-assign, or
        // hold a trampler's damage back (#637).
        if let Some(mtg_engine::state::ResolutionChoiceKind::AssignCombatDamage {
            options, ..
        }) = legal.resolution_prompt.as_ref()
        {
            if !options.is_empty() {
                let i = self.rng.gen_range(0..options.len());
                return Action::ResolveChoice {
                    choice: mtg_engine::actions::ResolvedChoice::ChosenIndex(i, options[i].clone()),
                };
            }
        }

        // Pile division (Liliana of the Veil -6): no enumerated actions —
        // 2^N subsets don't fit in memory on a wide board. Flip a coin per
        // permanent, mirroring the 50% conventions used for combat.
        if let Some(mtg_engine::state::ResolutionChoiceKind::DividePermanentsIntoPiles {
            permanents, ..
        }) = legal.resolution_prompt.as_ref()
        {
            use mtg_engine::actions::ResolvedChoice;
            let chosen: Vec<mtg_engine::ids::ObjectId> = permanents.iter()
                .filter(|_| self.rng.gen_bool(0.5))
                .copied()
                .collect();
            return Action::ResolveChoice { choice: ResolvedChoice::ChosenSubset(chosen) };
        }

        // A set of cards out of a list — the mulligan bottoming and the
        // cleanup discard. There are no enumerated actions to pick from:
        // the subsets are C(hand, n), which is a menu nobody can read and,
        // for this player, a list to index into for no benefit. A random
        // subset of the size asked for: the first `min` in hand order is
        // the same card every time a hand has the same shape, so a
        // bottoming or a discard never reaches past the front of the hand.
        if let Some(prompt) = legal.set_prompt.as_ref() {
            use rand::seq::SliceRandom;
            let chosen: Vec<mtg_engine::ids::ObjectId> =
                prompt.options.choose_multiple(&mut self.rng, prompt.min).copied().collect();
            return prompt.answer(chosen);
        }

        // Mulligan: rolled each time one is offered. The rules stop it at
        // seven (CR 103.5), so the seat has no cap of its own.
        if let Some(keep_idx) = legal_actions.iter().position(|a| matches!(a, Action::MulliganKeep)) {
            let offered_mull = legal_actions.iter().any(|a| matches!(a, Action::MulliganMull));
            if offered_mull && self.rng.gen_bool(MULLIGAN_CHANCE) {
                return Action::MulliganMull;
            }
            return legal_actions[keep_idx].clone();
        }

        // Filter out Concede.
        let non_concede: Vec<usize> = legal_actions.iter().enumerate()
            .filter(|(_, a)| !matches!(a, Action::Concede))
            .map(|(i, _)| i)
            .collect();

        let candidates = if non_concede.is_empty() {
            (0..legal_actions.len()).collect::<Vec<_>>()
        } else {
            non_concede
        };

        if candidates.len() == 1 {
            return legal_actions[candidates[0]].clone();
        }

        // Roll the DECISION, then roll the way of taking it.
        //
        // `legal.actions` is a list of encodings, not of decisions: the
        // engine emits one `ActivateAbility` per (target, sacrifice) pair and
        // one `CastSpell` per way of filling a spell's slots, so a choice
        // with a product behind it occupies `|a| x |b|` entries while passing
        // priority occupies one. Drawing uniformly over that list is drawing
        // over encodings — with one Demonmail Hauberk and eight creatures,
        // 64 of the 65 non-concede entries are the one equip ability, and
        // this seat equipped 98.5% of the time: 126 equip activations against
        // 63 creature casts in one seeded game, and no other ability
        // activated at all across five (#472).
        //
        // That is not a seat playing badly, which would be fine; it is a seat
        // whose priority distribution is dominated by whichever permanent has
        // the largest encoding, so combat, casting and every other ability go
        // unreached whenever a sac outlet is on the battlefield — and this
        // seat is the one the invariant fuzzer plays.
        //
        // Grouping first and rolling inside the group is the same thing as
        // rolling the target and the sacrifice independently, because the
        // engine enumerates the full product: every pair is present exactly
        // once, so a uniform draw within the group is a uniform draw over
        // each slot.
        let mut groups: Vec<(Decision, Vec<usize>)> = Vec::new();
        for &i in &candidates {
            let key = Decision::of(&legal_actions[i], i, view);
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, members)) => members.push(i),
                None => groups.push((key, vec![i])),
            }
        }
        let group = if groups.len() == 1 { 0 } else { self.rng.gen_range(0..groups.len()) };
        let members = &groups[group].1;
        let pick = if members.len() == 1 { 0 } else { self.rng.gen_range(0..members.len()) };
        legal_actions[members[pick]].clone()
    }
}

/// What an enumerated action is a way of DOING, with the player's slot
/// choices taken back out.
///
/// Two entries that name the same ability of the same permanent, or the same
/// spell cast the same way, are one decision offered several ways — that is
/// what the engine's `activatable_abilities` and `castable_spells` say, and
/// what the LLM seat collapses on before it asks the slots. Everything else
/// is its own decision, keyed by where it sits in the list so that two
/// genuinely different actions never merge.
#[derive(PartialEq, Eq)]
enum Decision {
    Ability(mtg_engine::ids::ObjectId, usize, Option<mtg_engine::ids::CardId>),
    /// WHICH cost is being paid is part of the decision: a spell castable
    /// both normally and via Rooftop Storm is two choices, and a graveyard
    /// card carrying two instances of flashback at once (CR 702.33 — Past in
    /// Flames grants one alongside the printed one) is two more. Keyed on
    /// whether there *was* an alternative cost, two flashback costs were one
    /// decision here and one menu row on the CLI (issue #610); the engine
    /// keys the offer on the cost itself (`invariants/legal.rs`).
    ///
    /// WHICH copy in hand is cast is not: copies of a card in hand are
    /// interchangeable, and the engine already offers an untargeted spell
    /// once however many copies there are. Keyed on the object, three
    /// Lightning Bolts were three decisions to three Kalonian Tuskers' one
    /// (issue #667). A card cast from anywhere else keeps its object, since
    /// where it sits is part of what is being done.
    Cast(CastSource, String),
    /// A loyalty ability is an activated ability (CR 606.3) whose target is
    /// a slot of the one decision (CR 602.2b), as it is for `Ability`. The
    /// engine emits one entry per target, so keyed on the entry Garruk
    /// Relentless's fight took a share per creature on the battlefield
    /// (issue #664).
    Loyalty(mtg_engine::ids::ObjectId, usize),
    Itself(usize),
}

#[derive(PartialEq, Eq)]
enum CastSource {
    Hand(mtg_engine::ids::CardId),
    Object(mtg_engine::ids::ObjectId),
}

impl Decision {
    fn of(action: &Action, index: usize, view: &GameView) -> Self {
        match action {
            Action::ActivateAbility { object_id, ability_index, source_card_id, .. } =>
                Decision::Ability(*object_id, *ability_index, *source_card_id),
            Action::ActivateLoyaltyAbility { object_id, ability_index, .. } =>
                Decision::Loyalty(*object_id, *ability_index),
            Action::CastSpell { object_id, alternative_cost, .. } => {
                let source = view.your_hand.iter()
                    .find(|c| c.object_id == *object_id)
                    .map_or(CastSource::Object(*object_id), |c| CastSource::Hand(c.card_id));
                Decision::Cast(source, format!("{alternative_cost:?}"))
            }
            _ => Decision::Itself(index),
        }
    }
}

impl<R: Rng> RandomPlayer<R> {
    /// Choose a random combat action from a combat prompt.
    pub fn choose_combat(&mut self, prompt: &CombatPrompt) -> Action {
        let rng = &mut self.rng;
        match prompt {
            CombatPrompt::ChooseAttackers {
                eligible, must_attack, defending_player, defending_planeswalkers,
            } => {
                // An attack without a creature that must is refused and
                // asked for again (CR 508.1d), so each of those attacks,
                // but for a declaration this seat rolls to have refused.
                let leaves_out = !must_attack.is_empty() && rng.gen_bool(ILLEGAL_DECLARATION_CHANCE);
                // Each other eligible creature has a 50% chance of attacking, and
                // each attacker picks uniformly among the legal defenders:
                // the defending player, or any planeswalker they control
                // (CR 508.1a).
                //
                // Sending every attacker at the player was a hard-coded empty
                // `planeswalker_attacks`, which made the walker-combat path
                // unreachable for a random seat no matter how many games ran —
                // so every invariant over it (`planeswalker_defenders`, damage
                // routed to an attacked walker, the CR 702.19b trample
                // assignment measured in loyalty) was unfuzzable (issue #220).
                let mut attackers = Vec::new();
                let mut planeswalker_attacks = Vec::new();
                for &id in eligible {
                    if (leaves_out || !must_attack.contains(&id)) && !rng.gen_bool(0.5) {
                        continue;
                    }
                    // Slot 0 is the player; slots 1.. are the walkers.
                    let slot = rng.gen_range(0..=defending_planeswalkers.len());
                    match slot.checked_sub(1) {
                        None => attackers.push((id, *defending_player)),
                        Some(w) => planeswalker_attacks.push((id, defending_planeswalkers[w])),
                    }
                }
                Action::DeclareAttackers { attackers, planeswalker_attacks }
            }
            CombatPrompt::ChooseBlockers {
                eligible_blockers, attackers, legal_blocks, min_blockers,
            } => {
                if attackers.is_empty() {
                    return Action::DeclareBlockers { assignments: vec![] };
                }
                let mut assignments: Vec<(mtg_engine::ids::ObjectId, mtg_engine::ids::ObjectId)> =
                    Vec::new();
                let mut unused: Vec<mtg_engine::ids::ObjectId> = eligible_blockers.clone();

                // Gang up on an attacker on purpose.
                //
                // Two blockers landing on one attacker used to need two
                // independent uniform picks to coincide, so a gang block
                // was reached by luck or not at all — 7 of 57 non-empty
                // declarations in 40 seeded games, and a gang is what the
                // attacking player's division of damage is asked about
                // (CR 510.1c, issue #497). The legal side of CR 509.1b
                // needs it too: declaring 2+ on a menace attacker and
                // having the block STAND is the case the accidental
                // version never produced, while it kept producing the
                // under-minimum one.
                //
                // Walked in `attackers` order, not the map's: a HashMap's
                // iteration order is not stable, and a seeded game has to
                // replay the same way every time.
                for &attacker in attackers {
                    if !rng.gen_bool(GANG_BLOCK_CHANCE) {
                        continue;
                    }
                    // Enough to satisfy the requirement where there is one,
                    // and two where there is not — either way a gang.
                    let want = min_blockers.get(&attacker).copied().unwrap_or(1).max(2) as usize;
                    let able: Vec<mtg_engine::ids::ObjectId> = unused.iter().copied()
                        .filter(|b| legal_blocks.get(b).is_some_and(|l| l.contains(&attacker)))
                        .take(want)
                        .collect();
                    if able.len() < want {
                        continue;
                    }
                    for b in able {
                        assignments.push((b, attacker));
                        unused.retain(|&u| u != b);
                    }
                }

                // Each remaining blocker has a 50% chance of blocking, and
                // picks from the attackers it CAN block. `legal_blocks` was
                // destructured away, so the seat routinely named a block the
                // rules refuse — a ground creature "blocking" a flyer — and
                // the engine dropped the pair (it takes the declaration back
                // and asks again since): the declaration was silently
                // thinner than the decision, and `--check-invariants`, which
                // sees the state after the drop, is consistent either way.
                for &blocker in &unused {
                    if !rng.gen_bool(BLOCK_CHANCE) {
                        continue;
                    }
                    let legal: Vec<mtg_engine::ids::ObjectId> = legal_blocks.get(&blocker)
                        .map(|l| l.iter().copied().filter(|a| attackers.contains(a)).collect())
                        .unwrap_or_default();
                    // Still name a refused block sometimes, deliberately:
                    // the engine takes the declaration back and asks again
                    // (CR 509.1), and this seat is the only thing that
                    // fuzzes that. Rolled rather than stumbled into, and rolled
                    // over the attackers this blocker CANNOT block, so the
                    // roll produces a refusal instead of usually landing on
                    // a legal attacker anyway. A blocker with nothing legal
                    // to block declines, rather than picking from the whole
                    // attacker list, which is a guaranteed refusal every
                    // single time — that fallback was the old behaviour and
                    // most of the 11 accidental refusals in 40 games.
                    let refused: Vec<mtg_engine::ids::ObjectId> = attackers.iter().copied()
                        .filter(|a| !legal.contains(a))
                        .collect();
                    let pool = if !refused.is_empty() && rng.gen_bool(ILLEGAL_DECLARATION_CHANCE) {
                        &refused
                    } else if legal.is_empty() {
                        continue;
                    } else {
                        &legal
                    };
                    assignments.push((blocker, pool[rng.gen_range(0..pool.len())]));
                }

                // Fewer blockers on an attacker than it takes to block it
                // (menace, CR 702.111b) have the whole declaration refused.
                // Independent picks come to that often, so the seat gives
                // up such a block, but for one it rolls to have refused.
                let too_few = |blocks: &[(mtg_engine::ids::ObjectId, mtg_engine::ids::ObjectId)], attacker| {
                    let n = blocks.iter().filter(|(_, a)| *a == attacker).count();
                    min_blockers.get(&attacker).is_some_and(|&min| n < min as usize)
                };
                if assignments.iter().any(|&(_, a)| too_few(&assignments, a))
                    && !rng.gen_bool(ILLEGAL_DECLARATION_CHANCE)
                {
                    let declared = assignments.clone();
                    assignments.retain(|&(_, a)| !too_few(&declared, a));
                }
                Action::DeclareBlockers { assignments }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtg_engine::ids::{ObjectId, PlayerId};

    fn attackers_prompt(eligible: &[u64], walkers: &[u64]) -> CombatPrompt {
        CombatPrompt::ChooseAttackers {
            eligible: eligible.iter().map(|&i| ObjectId(i)).collect(),
            must_attack: vec![],
            defending_player: PlayerId(1),
            defending_planeswalkers: walkers.iter().map(|&i| ObjectId(i)).collect(),
        }
    }

    fn blockers_prompt() -> CombatPrompt {
        // Attacker 1 is the menace one; blockers 12 and 13 cannot block
        // attacker 2 at all (say it flies).
        use std::collections::HashMap;
        CombatPrompt::ChooseBlockers {
            eligible_blockers: vec![ObjectId(10), ObjectId(11), ObjectId(12), ObjectId(13)],
            attackers: vec![ObjectId(1), ObjectId(2)],
            legal_blocks: HashMap::from([
                (ObjectId(10), vec![ObjectId(1), ObjectId(2)]),
                (ObjectId(11), vec![ObjectId(1), ObjectId(2)]),
                (ObjectId(12), vec![ObjectId(1)]),
                (ObjectId(13), vec![ObjectId(1)]),
            ]),
            min_blockers: HashMap::from([(ObjectId(1), 2)]),
        }
    }

    /// Issue #497: the seat destructured `legal_blocks` and `min_blockers`
    /// away, so it named blocks the rules refuse (11 of 255 declarations in
    /// 40 seeded games, which the engine then dropped — the declaration
    /// silently thinner than the decision, with `--check-invariants` seeing
    /// only the state after the drop), and it could never satisfy a menace
    /// minimum on purpose. Two blockers landed on one attacker only when
    /// two independent uniform picks coincided, so the LEGAL side of CR
    /// 509.1b, and the division of combat damage that only a gang block
    /// raises (CR 510.1c), rode entirely on coincidence.
    #[test]
    fn a_random_seat_reads_legal_blocks_and_can_satisfy_a_minimum() {
        let prompt = blockers_prompt();
        let mut legal_gangs = 0;
        let mut refused_pairs = 0;
        let mut legal_pairs = 0;
        let mut illegal_pairs = 0;

        for seed in 0..200 {
            let mut player = RandomPlayer::with_seed("r", seed);
            let Action::DeclareBlockers { assignments } = player.choose_combat(&prompt) else {
                panic!("a blockers prompt is answered with a declaration");
            };
            let on_menace = assignments.iter().filter(|(_, a)| *a == ObjectId(1)).count();
            if on_menace >= 2 {
                legal_gangs += 1;
            }
            let mut seen: Vec<ObjectId> = Vec::new();
            for &(blocker, attacker) in &assignments {
                // CR 509.1b: one attacker per blocker, and only blockers
                // and attackers the prompt offered.
                assert!(!seen.contains(&blocker), "{blocker:?} blocks twice: {assignments:?}");
                seen.push(blocker);
                assert!([10, 11, 12, 13].contains(&blocker.0), "{blocker:?} was offered");
                assert!([1, 2].contains(&attacker.0), "{attacker:?} was offered");
                let can = matches!(blocker.0, 10 | 11) || attacker == ObjectId(1);
                if can { legal_pairs += 1; } else { illegal_pairs += 1; refused_pairs += 1; }
            }
        }

        assert!(legal_gangs > 0,
            "the seat can satisfy a menace minimum on purpose (never did in 200 declarations)");
        assert!(refused_pairs > 0,
            "and still names a refused block sometimes, so the engine's refusal of \
             a declaration stays fuzzed");
        // The refusals are the exception now, not the rule: they used to be
        // whatever a uniform pick over every attacker happened to produce.
        assert!(illegal_pairs * 4 < legal_pairs,
            "most declared blocks are ones the rules allow: {illegal_pairs} refused \
             vs {legal_pairs} legal");
    }

    /// A declaration the rules refuse is asked for again, and a seat whose
    /// answers change nothing is stopped by the harness after 100: this
    /// seat's attacks include what must attack, and its blocks of an
    /// attacker with menace are by two, in most of its declarations and
    /// not in all (CR 508.1d, 509.1b).
    #[test]
    fn most_of_a_random_seats_declarations_are_ones_the_rules_allow() {
        let forced = CombatPrompt::ChooseAttackers {
            eligible: (10..20).map(ObjectId).collect(),
            must_attack: (10..18).map(ObjectId).collect(),
            defending_player: PlayerId(1),
            defending_planeswalkers: vec![ObjectId(30)],
        };
        let menace: Vec<ObjectId> = (1..9).map(ObjectId).collect();
        let blockers: Vec<ObjectId> = (10..18).map(ObjectId).collect();
        let menacing = CombatPrompt::ChooseBlockers {
            eligible_blockers: blockers.clone(),
            attackers: menace.clone(),
            legal_blocks: blockers.iter().map(|&b| (b, menace.clone())).collect(),
            min_blockers: menace.iter().map(|&a| (a, 2)).collect(),
        };
        for prompt in [forced, menacing] {
            let mut player = RandomPlayer::with_seed("r", 11);
            let accepted = (0..400).filter(|_| prompt.accepts(&player.choose_combat(&prompt))).count();
            assert!(accepted > 200 && accepted < 400, "{accepted} of 400 declarations are allowed by {prompt:?}");
        }
    }

    /// A random seat must be able to send an attacker at a planeswalker.
    ///
    /// `planeswalker_attacks` was hard-coded empty, so across 30 seeded games
    /// with 464 planeswalkers on the battlefield and 303 attack declarations,
    /// a walker was attacked exactly zero times — leaving every CR 508.1a
    /// property invisible to the fuzzer that is supposed to be hunting them
    /// (issue #220).
    #[test]
    fn a_random_seat_attacks_planeswalkers_when_the_defender_has_them() {
        let mut player = RandomPlayer::with_seed("r", 1);
        let prompt = attackers_prompt(&[10, 11, 12, 13], &[20, 21]);

        let mut at_player = 0;
        let mut at_walker = 0;
        for _ in 0..200 {
            let Action::DeclareAttackers { attackers, planeswalker_attacks } =
                player.choose_combat(&prompt)
            else {
                panic!("an attackers prompt is answered with a declaration");
            };
            at_player += attackers.len();
            at_walker += planeswalker_attacks.len();
        }

        assert!(at_walker > 0, "a random seat sends attackers at walkers (got {at_walker})");
        assert!(at_player > 0, "and still attacks the player too (got {at_player})");
        // Uniform over {player, walker 20, walker 21}: roughly a third each.
        // The bound is loose enough not to be a flake, tight enough that
        // "walkers are attacked once in a blue moon" would fail it.
        let total = at_player + at_walker;
        assert!(at_walker * 3 > total, "walkers are a real share of the targets, \
            not a rounding error: {at_walker} of {total}");
    }

    /// Whatever it picks must be a declaration the engine offered: every
    /// walker attacked is one the prompt listed, and no creature attacks twice.
    #[test]
    fn a_random_declaration_only_names_offered_attackers_and_walkers() {
        let mut player = RandomPlayer::with_seed("r", 7);
        let eligible = [10, 11, 12, 13];
        let walkers = [20, 21];
        let prompt = attackers_prompt(&eligible, &walkers);

        for _ in 0..200 {
            let Action::DeclareAttackers { attackers, planeswalker_attacks } =
                player.choose_combat(&prompt)
            else {
                panic!("an attackers prompt is answered with a declaration");
            };
            let mut declared: Vec<ObjectId> = Vec::new();
            for (id, defender) in &attackers {
                assert!(eligible.contains(&id.0), "attacker {id:?} was offered");
                assert_eq!(*defender, PlayerId(1), "the player attacked is the defender");
                declared.push(*id);
            }
            for (id, walker) in &planeswalker_attacks {
                assert!(eligible.contains(&id.0), "attacker {id:?} was offered");
                assert!(walkers.contains(&walker.0), "walker {walker:?} was offered");
                declared.push(*id);
            }
            let mut unique = declared.clone();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), declared.len(),
                "no creature attacks two defenders at once: {declared:?}");
        }
    }

    /// With no walkers to attack, the declaration is exactly what it always
    /// was — every attacker at the player.
    #[test]
    fn with_no_walkers_every_attacker_still_goes_at_the_player() {
        let mut player = RandomPlayer::with_seed("r", 3);
        let prompt = attackers_prompt(&[10, 11, 12], &[]);
        let mut attacked = 0;
        for _ in 0..100 {
            let Action::DeclareAttackers { attackers, planeswalker_attacks } =
                player.choose_combat(&prompt)
            else {
                panic!("an attackers prompt is answered with a declaration");
            };
            assert!(planeswalker_attacks.is_empty(), "no walkers, no walker attacks");
            attacked += attackers.len();
        }
        assert!(attacked > 0, "it still attacks (got {attacked})");
    }
}

// ── The seat that answers with a constant (issues #455, #456, #457) ──────
//
// `CLAUDE.md`: "Never let a non-interactive seat answer with a constant
// where the constant is a legal no-op. Roll it, or the fuzzer covers
// nothing." Three arms of this seat broke it, and each one made a whole
// class of engine code unreachable to the only seat the invariant fuzzer
// plays. These are the guards that were missing.
#[cfg(test)]
mod rolls {
    use super::*;
    use mtg_engine::actions::{ResolvedChoice, SetPrompt, SetPromptKind};
    use mtg_engine::engine::LegalActions;
    use mtg_engine::ids::{ObjectId, PlayerId};
    use mtg_engine::state::ResolutionChoiceKind;
    use mtg_engine::types::{ManaPool, Step};
    use std::collections::HashMap;

    fn view() -> GameView {
        GameView {
            stack_puts: 0,
            opponent_stack_puts: 0,
            you: PlayerId(0),
            your_hand: vec![],
            your_life: 20,
            your_mana_pool: ManaPool::new(),
            your_library_size: 40,
            your_library_cards: vec![],
            your_mulligan_count: 0,
            opponents: vec![],
            battlefield: vec![],
            graveyards: vec![],
            stack: vec![],
            exile: vec![],
            first_strike_damage_step: false,
            creature_died_this_turn: false,
            spells_cast_this_turn: vec![],
            turn_effects: vec![],
            double_faces: Default::default(),
            nameable_cards: Default::default(),
            step: Step::PrecombatMain,
            active_player: PlayerId(0),
            priority_player: Some(PlayerId(0)),
            turn_number: 1,
            display_log: vec![],
            full_log: vec![],
            revealed_names: HashMap::new(),
        }
    }

    fn prompted(kind: ResolutionChoiceKind) -> LegalActions {
        LegalActions {
            actions: vec![],
            combat_prompt: None,
            castable_spells: vec![],
            activatable_abilities: vec![],
            context: None,
            resolution_prompt: Some(kind),
            set_prompt: None,
            mana_ability_copies: vec![],
        }
    }

    fn ids(n: u64) -> Vec<ObjectId> {
        (0..n).map(ObjectId).collect()
    }

    fn exile_prompt(min: usize, max: usize) -> LegalActions {
        prompted(ResolutionChoiceKind::ChooseExileFromGraveyard {
            description: "exile".into(),
            options: ids(8),
            min,
            max,
            source_id: ObjectId(99),
        })
    }

    fn funding_prompt(is_ability: bool) -> LegalActions {
        prompted(ResolutionChoiceKind::ChooseXFunding {
            description: "X".into(),
            options: mtg_engine::funding::FundingOptions {
                pool: std::collections::BTreeMap::new(),
                groups: vec![],
                max_x: 0,
                x_discount: 0,
                pool_order: vec![],
                pool_keep: std::collections::BTreeMap::new(),
            },
            source_id: ObjectId(99),
            is_ability,
        })
    }

    /// A board that can fund X: `pool` floating mana of one colour and
    /// `groups` of tap sources, given as (name, mana per tap, sources).
    fn funding_prompt_on(
        pool: u32,
        groups: &[(&str, u32, u32)],
        x_discount: u32,
    ) -> LegalActions {
        use mtg_engine::funding::{FundingCategory, FundingGroup, FundingOptions};
        use mtg_engine::types::ManaType;
        let mut options = FundingOptions {
            pool: std::collections::BTreeMap::new(),
            groups: vec![],
            max_x: 0,
            x_discount,
            pool_order: vec![],
            pool_keep: std::collections::BTreeMap::new(),
        };
        if pool > 0 {
            options.pool.insert(ManaType::Red, pool);
        }
        let mut next_id = 200u64;
        for (name, per_tap, sources) in groups {
            let source_ids: Vec<ObjectId> = (0..*sources)
                .map(|_| {
                    next_id += 1;
                    ObjectId(next_id)
                })
                .collect();
            options.groups.push(FundingGroup {
                name: (*name).to_string(),
                category: FundingCategory::Lands,
                mana_per_tap: *per_tap,
                source_ids,
                colors_produced: vec![],
            });
        }
        // The ceiling is defined as the sum, which is exactly what the seat
        // used to answer with every time.
        options.max_x = pool + options.groups.iter().map(|g| g.max_contribution()).sum::<u32>();
        prompted(ResolutionChoiceKind::ChooseXFunding {
            description: "X".into(),
            options,
            source_id: ObjectId(99),
            is_ability: false,
        })
    }

    /// Answer `n` times and report what came back.
    fn answers(legal: &LegalActions, n: usize) -> Vec<Action> {
        let mut p = RandomPlayer::with_seed("r", 7);
        let v = view();
        (0..n).map(|_| p.choose_action(&v, legal)).collect()
    }

    fn cancels(legal: &LegalActions, n: usize) -> usize {
        answers(legal, n).iter()
            .filter(|a| matches!(a, Action::ResolveChoice { choice: ResolvedChoice::CancelCast }))
            .count()
    }

    /// Issue #564: the seat answered every X prompt by draining the pool
    /// and tapping every group to its `max_contribution`, and
    /// `FundingOptions::max_x` is defined as exactly that sum — so the
    /// announced X was `max_announceable_x()` on every board, every seed
    /// and every card. Not "usually": arithmetically, always. No seeded
    /// game had ever announced an X strictly between 0 and the maximum,
    /// which is the whole interesting range of CR 601.2b, and this is the
    /// seat the invariant fuzzer plays.
    #[test]
    fn the_x_funding_prompt_rolls_its_value_across_the_whole_range() {
        // One floating Red and four one-mana Forests: max X is 5.
        let legal = funding_prompt_on(1, &[("Forest", 1, 4)], 0);
        let Some(ResolutionChoiceKind::ChooseXFunding { options, .. }) =
            legal.resolution_prompt.as_ref()
        else {
            panic!("a funding prompt")
        };
        assert_eq!(options.max_announceable_x(), 5, "the fixture's ceiling");

        let mut seen = std::collections::HashSet::new();
        for a in answers(&legal, 400) {
            if let Action::ResolveChoice { choice: ResolvedChoice::XFunding(r) } = a {
                assert!(
                    mtg_engine::funding::validate(&r, options).is_ok(),
                    "the seat must answer with a response the engine accepts: {r:?}"
                );
                seen.insert(r.mana_total());
            }
        }
        for x in 0..=5 {
            assert!(
                seen.contains(&x),
                "X={x} is fundable on this board and the seat never announced it; saw {seen:?}"
            );
        }
    }

    /// The allocation a rolled X produces is the terminal's, so what a
    /// player can reach the fuzzer can reach: a group that makes two mana
    /// a tap cannot fund an odd X, and the seat under-taps rather than
    /// rounding up — the branch `cli.rs` prints "could not allocate" for,
    /// which no seat could reach while the answer was always the maximum.
    #[test]
    fn a_rolled_x_under_taps_a_group_it_cannot_divide() {
        // No pool, one group of three sources making two mana each: only
        // even values of X are fundable, and the ceiling is 6.
        let legal = funding_prompt_on(0, &[("Sol Ring", 2, 3)], 0);
        let Some(ResolutionChoiceKind::ChooseXFunding { options, .. }) =
            legal.resolution_prompt.as_ref()
        else {
            panic!("a funding prompt")
        };

        let mut seen = std::collections::HashSet::new();
        for a in answers(&legal, 400) {
            if let Action::ResolveChoice { choice: ResolvedChoice::XFunding(r) } = a {
                assert!(
                    mtg_engine::funding::validate(&r, options).is_ok(),
                    "an under-tapped response is still a legal one: {r:?}"
                );
                assert_eq!(r.mana_total() % 2, 0, "a two-mana tap cannot fund an odd X: {r:?}");
                seen.insert(r.mana_total());
            }
        }
        for x in [0, 2, 4, 6] {
            assert!(seen.contains(&x), "X={x} is fundable here; saw {seen:?}");
        }
    }

    /// #593: the roll used to span `0..=max_announceable_x()` and the
    /// allocator's shortfall was discarded, so on a board with a big
    /// quantum most rolls were silently replaced by a smaller X — the
    /// answer collapsing toward the legal no-op that CLAUDE.md's rule 2
    /// exists to keep a non-interactive seat away from, reached by the
    /// parser rather than by the seat's own choice.
    #[test]
    fn a_rolled_x_is_the_x_the_seat_announces() {
        // One source making four mana: only X = 0 and X = 4 are fundable.
        // Rolling 0..=4 sent four of five rolls to X = 0.
        let legal = funding_prompt_on(0, &[("Worn Powerstone", 4, 1)], 0);
        let Some(ResolutionChoiceKind::ChooseXFunding { options, .. }) =
            legal.resolution_prompt.as_ref()
        else {
            panic!("a funding prompt")
        };
        assert_eq!(options.max_announceable_x(), 4, "the fixture's ceiling");
        assert_eq!(mtg_engine::funding::fundable_x_values(options), vec![0, 4]);

        let mut counts = std::collections::BTreeMap::new();
        for a in answers(&legal, 400) {
            if let Action::ResolveChoice { choice: ResolvedChoice::XFunding(r) } = a {
                // Every answer funds an X the seat could have rolled: no
                // response comes back under-funded.
                let (exact, shortfall) =
                    mtg_engine::funding::allocate_for_x(options, r.mana_total());
                assert_eq!(shortfall, 0, "the seat announced an unfundable X: {r:?}");
                assert_eq!(exact, r, "the seat's answer is the allocation for its X");
                *counts.entry(r.mana_total()).or_insert(0usize) += 1;
            }
        }
        assert_eq!(
            counts.keys().copied().collect::<Vec<u32>>(), vec![0, 4],
            "only the fundable values are announced: {counts:?}"
        );
        // Two fundable values rolled evenly is ~half each of the ~400
        // non-cancelled answers. Rolling the stated range instead gave
        // X = 4 one fifth of them, so 150 separates the two by a wide
        // margin without asserting on the exact stream.
        assert!(
            counts[&4] >= 150,
            "X = 4 is half the fundable set and came back {} times: {counts:?}",
            counts[&4]
        );
    }

    /// And the reduction of CR 601.2f: the first `x_discount` of X costs no
    /// mana, so the announceable range is wider than the board.
    #[test]
    fn a_rolled_x_spends_the_cost_reduction_first() {
        let legal = funding_prompt_on(2, &[], 3);
        let Some(ResolutionChoiceKind::ChooseXFunding { options, .. }) =
            legal.resolution_prompt.as_ref()
        else {
            panic!("a funding prompt")
        };
        assert_eq!(options.max_announceable_x(), 5, "2 of mana plus 3 discounted");

        let mut seen = std::collections::HashSet::new();
        for a in answers(&legal, 400) {
            if let Action::ResolveChoice { choice: ResolvedChoice::XFunding(r) } = a {
                assert!(mtg_engine::funding::validate(&r, options).is_ok(), "{r:?}");
                seen.insert((r.announced_x(options), r.mana_total()));
            }
        }
        // Every X from 0 to 5, the first three points of it free: the seat
        // announcing 5 spends 2 mana for it, and one announcing 0, 1, 2 or
        // 3 spends none (CR 107.3a, 601.2f).
        assert_eq!(seen, (0..=5u32).map(|x| (x, x.saturating_sub(3))).collect());
    }

    /// Issue #455: the count exiled for an `ExileXFromGraveyard` cost IS X,
    /// and `min` is zero — so a seat that took the minimum cast Harvest
    /// Pyre 191 times in 20 seeded games, exiled nothing every time, and
    /// dealt zero damage every time. The whole "this spell does damage"
    /// half of the one card in the pool with that cost was invisible.
    #[test]
    fn the_exile_cost_rolls_its_count_across_the_whole_range() {
        let mut seen = std::collections::HashSet::new();
        for a in answers(&exile_prompt(0, 5), 400) {
            if let Action::ResolveChoice { choice: ResolvedChoice::ChosenExileSet(set) } = a {
                assert!(set.len() <= 5, "never past max: {}", set.len());
                let mut sorted = set.clone();
                sorted.sort_unstable();
                sorted.dedup();
                assert_eq!(sorted.len(), set.len(), "no card exiled twice: {set:?}");
                seen.insert(set.len());
            }
        }
        for n in 0..=5 {
            assert!(seen.contains(&n), "X={n} is reachable; saw {seen:?}");
        }

        // A fixed-count cost — Stitched Drake and the rest — has one legal
        // answer and still gets it.
        for a in answers(&exile_prompt(2, 2), 60) {
            if let Action::ResolveChoice { choice: ResolvedChoice::ChosenExileSet(set) } = a {
                assert_eq!(set.len(), 2);
            }
        }
    }

    /// And which cards, not only how many: taking them in graveyard order
    /// means the oldest cards are the only ones ever exiled.
    #[test]
    fn the_exile_cost_reaches_every_card_in_the_graveyard() {
        let mut seen = std::collections::HashSet::new();
        for a in answers(&exile_prompt(1, 1), 400) {
            if let Action::ResolveChoice { choice: ResolvedChoice::ChosenExileSet(set) } = a {
                seen.extend(set);
            }
        }
        assert_eq!(seen.len(), 8, "every card in the graveyard is reachable: {seen:?}");
    }

    /// Issue #457: every one of the engine's four `CancelCast` un-stash arms
    /// — the fixes for #123, #262 and #290 — was unreachable, because this
    /// seat always answered a cast-time prompt with an answer. 547
    /// structured cast prompts in 70 seeded games, zero cancelled.
    #[test]
    fn a_cast_time_prompt_is_sometimes_declined() {
        for (what, legal) in [
            ("an X-cost spell (#123)", funding_prompt(false)),
            ("an X-cost ability (#290)", funding_prompt(true)),
            ("an exile cost (#262)", exile_prompt(0, 3)),
            ("a target set", prompted(ResolutionChoiceKind::ChooseTargetSet {
                description: "targets".into(),
                options: vec![],
                fixed: vec![],
                min: 0,
                max: 2,
                source_id: ObjectId(99),
                by_count: vec![],
            })),
        ] {
            let n = cancels(&legal, 400);
            assert!(n > 0, "{what}: the seat never backs out");
            assert!(n < 100, "{what}: and does not do it often enough to stop \
                casting X spells altogether ({n} of 400)");
        }
    }

    /// Cancel is only an answer to those three. Anywhere else the engine
    /// refuses it and leaves the question standing, which would wedge a
    /// random game into a loop — so the seat must never produce it there.
    #[test]
    fn nothing_else_is_ever_declined() {
        let object_set = prompted(ResolutionChoiceKind::ChooseObjectSet {
            description: "objects".into(),
            options: ids(4),
            min: 0,
            max: 2,
            effect: mtg_engine::state::PendingEffect::DealDamage {
                amount: 1,
                source_id: ObjectId(99),
            },
        });
        let piles = prompted(ResolutionChoiceKind::DividePermanentsIntoPiles {
            description: "piles".into(),
            permanents: ids(4),
            target_player: PlayerId(1),
            source_id: ObjectId(99),
        });
        for (what, legal) in [("an object set", object_set), ("a pile split", piles)] {
            assert_eq!(cancels(&legal, 400), 0,
                "{what} does not accept CancelCast; answering it that way \
                 leaves the question standing");
        }
    }

    /// Issue #456: 140 mulligan decisions over 70 seeded games, 140 keeps.
    /// `MulliganMull`, the whole `BottomAfterMulligan` half of the London
    /// mulligan, and every invariant written for that path had never been
    /// seen by a fuzz game.
    #[test]
    fn the_opening_hand_is_sometimes_mulliganed_and_the_seat_stops() {
        let mull_or_keep = LegalActions {
            actions: vec![Action::MulliganKeep, Action::MulliganMull],
            combat_prompt: None,
            castable_spells: vec![],
            activatable_abilities: vec![],
            context: None,
            resolution_prompt: None,
            set_prompt: None,
            mana_ability_copies: vec![],
        };
        let mut p = RandomPlayer::with_seed("r", 7);
        let v = view();
        let (mut kept, mut mulled) = (0, 0);
        for _ in 0..400 {
            match p.choose_action(&v, &mull_or_keep) {
                Action::MulliganKeep => kept += 1,
                Action::MulliganMull => mulled += 1,
                other => panic!("a mulligan prompt is answered with one of the two: {other:?}"),
            }
        }
        assert!(mulled > 0, "the seat mulligans");
        assert!(kept > mulled, "and keeps more often than it does not: {kept}/{mulled}");

        // Where none is on offer, none is taken.
        let keep = LegalActions { actions: vec![Action::MulliganKeep], ..mull_or_keep };
        for _ in 0..200 {
            assert!(matches!(p.choose_action(&v, &keep), Action::MulliganKeep), "the only answer there is");
        }
    }

    /// The bottoming and cleanup-discard answer reaches past the front of
    /// the hand: the first `min` in hand order is the same card every time.
    #[test]
    fn a_card_set_is_marked_across_the_whole_hand() {
        let legal = LegalActions {
            actions: vec![],
            combat_prompt: None,
            castable_spells: vec![],
            activatable_abilities: vec![],
            context: None,
            resolution_prompt: None,
            set_prompt: Some(SetPrompt {
                kind: SetPromptKind::BottomAfterMulligan,
                player: PlayerId(0),
                options: ids(7),
                min: 1,
                max: 1,
            }),
            mana_ability_copies: vec![],
        };
        let mut seen = std::collections::HashSet::new();
        for a in answers(&legal, 400) {
            if let Action::BottomCards { cards } = a {
                assert_eq!(cards.len(), 1, "exactly the count asked for");
                seen.extend(cards);
            }
        }
        assert_eq!(seen.len(), 7, "every card in hand can be bottomed: {seen:?}");
    }
}

#[cfg(test)]
mod decisions {
    use super::*;
    use mtg_engine::actions::Target;
    use mtg_engine::engine::LegalActions;
    use mtg_engine::ids::{ObjectId, PlayerId};
    use mtg_engine::types::{ManaPool, Step};
    use std::collections::{HashMap, HashSet};

    fn view() -> GameView {
        GameView {
            stack_puts: 0,
            opponent_stack_puts: 0,
            you: PlayerId(0),
            your_hand: vec![],
            your_life: 20,
            your_mana_pool: ManaPool::new(),
            your_library_size: 40,
            your_library_cards: vec![],
            your_mulligan_count: 0,
            opponents: vec![],
            battlefield: vec![],
            graveyards: vec![],
            stack: vec![],
            exile: vec![],
            first_strike_damage_step: false,
            creature_died_this_turn: false,
            spells_cast_this_turn: vec![],
            turn_effects: vec![],
            double_faces: Default::default(),
            nameable_cards: Default::default(),
            step: Step::PrecombatMain,
            active_player: PlayerId(0),
            priority_player: Some(PlayerId(0)),
            turn_number: 1,
            display_log: vec![],
            full_log: vec![],
            revealed_names: HashMap::new(),
        }
    }

    /// A Demonmail Hauberk and `n` creatures, exactly as `legal_actions`
    /// enumerates it: one `ActivateAbility` per (target, sacrifice) pair,
    /// plus passing priority and conceding.
    fn hauberk_board(n: u64) -> LegalActions {
        let mut actions = vec![Action::PassPriority];
        for target in 0..n {
            for sac in 0..n {
                actions.push(Action::ActivateAbility {
                    object_id: ObjectId(100),
                    ability_index: 0,
                    targets: vec![Target::Object(ObjectId(target))],
                    tap_plan: vec![],
                    sacrifice: Some(ObjectId(sac)),
                    x_value: None,
                    source_card_id: None,
                });
            }
        }
        actions.push(Action::Concede);
        LegalActions {
            actions,
            combat_prompt: None,
            castable_spells: vec![],
            activatable_abilities: vec![],
            context: None,
            resolution_prompt: None,
            set_prompt: None,
            mana_ability_copies: vec![],
        }
    }

    /// #472: this seat drew uniformly over `legal.actions`, which is a draw
    /// over ENCODINGS. One equip ability with a chooseable sacrifice held 64
    /// of the 65 non-concede entries on an eight-creature board, so the seat
    /// equipped 98.5% of the time and the fuzzer stopped reaching combat,
    /// casting and every other ability whenever a sac outlet was out.
    ///
    /// Passing priority and activating the one ability are two decisions, so
    /// each is about half the draws — not 1 in 65.
    #[test]
    fn one_ability_with_a_product_behind_it_does_not_crowd_out_passing() {
        let mut player = RandomPlayer::with_seed("r", 7);
        let legal = hauberk_board(8);
        let v = view();

        let mut passes = 0;
        const DRAWS: usize = 2000;
        for _ in 0..DRAWS {
            if matches!(player.choose_action(&v, &legal), Action::PassPriority) {
                passes += 1;
            }
        }
        let share = passes as f64 / DRAWS as f64;
        assert!((0.40..=0.60).contains(&share),
            "passing is one of two decisions, so about half the draws, not {share:.3} \
             (uniform over the 65 encodings would be 0.015)");
    }

    /// The other half of the same property: collapsing must not cost the
    /// fuzzer coverage INSIDE the ability. Every target and every sacrifice
    /// is still reachable, because the roll within a decision is uniform
    /// over the ways of taking it.
    #[test]
    fn every_target_and_every_sacrifice_is_still_rolled() {
        let mut player = RandomPlayer::with_seed("r", 11);
        let legal = hauberk_board(5);
        let v = view();

        let mut targets: HashSet<u64> = HashSet::new();
        let mut sacrifices: HashSet<u64> = HashSet::new();
        for _ in 0..2000 {
            if let Action::ActivateAbility { targets: t, sacrifice, .. } =
                player.choose_action(&v, &legal)
            {
                if let Some(Target::Object(id)) = t.first() { targets.insert(id.0); }
                if let Some(id) = sacrifice { sacrifices.insert(id.0); }
            }
        }
        assert_eq!(targets.len(), 5, "every creature can be equipped: {targets:?}");
        assert_eq!(sacrifices.len(), 5, "and every creature can be the one sacrificed: {sacrifices:?}");
    }

    /// Two different alternative costs on one spell are two decisions, the
    /// way the engine keys them (issue #610): Geistflame in the graveyard with
    /// Past in Flames' granted `{R}` flashback alongside its printed `{3}{R}`
    /// is two ways to cast, and CR 601.2b makes which one to pay the caster's
    /// choice. Keyed on whether there was an alternative cost at all, the two
    /// shared one decision's share of the draws.
    #[test]
    fn two_alternative_costs_on_one_spell_are_two_decisions() {
        use mtg_engine::types::{Color, ManaCost, ManaSymbol};
        let mut player = RandomPlayer::with_seed("r", 5);
        let cast = |alt: Option<ManaCost>| Action::CastSpell {
            object_id: ObjectId(30),
            targets: vec![],
            tap_plan: vec![],
            alternative_cost: alt,
            exile_count: None,
            exile_ids: vec![],
            sacrifice: None,
        };
        let granted = ManaCost::new(vec![ManaSymbol::Colored(Color::Red)]);
        let printed = ManaCost::new(vec![
            ManaSymbol::Generic(3), ManaSymbol::Colored(Color::Red)]);
        let legal = LegalActions {
            actions: vec![
                Action::PassPriority,
                cast(Some(granted.clone())),
                cast(Some(printed.clone())),
            ],
            combat_prompt: None,
            castable_spells: vec![],
            activatable_abilities: vec![],
            context: None,
            resolution_prompt: None,
            set_prompt: None,
            mana_ability_copies: vec![],
        };
        let v = view();

        let mut costs: HashMap<String, usize> = HashMap::new();
        const DRAWS: usize = 3000;
        for _ in 0..DRAWS {
            if let Action::CastSpell { alternative_cost: Some(c), .. } =
                player.choose_action(&v, &legal)
            {
                *costs.entry(c.to_string()).or_default() += 1;
            }
        }
        assert_eq!(costs.len(), 2, "both costs are rolled: {costs:?}");
        for cost in [granted.to_string(), printed.to_string()] {
            let share = costs[&cost] as f64 / DRAWS as f64;
            assert!((0.25..=0.42).contains(&share),
                "{cost} is one of three decisions, so about a third of the draws, \
                 not {share:.3} — grouped with the other cost it would be a sixth: {costs:?}");
        }
    }

    /// Two abilities on one permanent, or one ability on two permanents, are
    /// two decisions — the collapse is by ability, never by kind of action.
    #[test]
    fn two_abilities_are_two_decisions_even_on_one_permanent() {
        let mut player = RandomPlayer::with_seed("r", 3);
        let ability = |object: u64, index: usize| Action::ActivateAbility {
            object_id: ObjectId(object),
            ability_index: index,
            targets: vec![],
            tap_plan: vec![],
            sacrifice: None,
            x_value: None,
            source_card_id: None,
        };
        let legal = LegalActions {
            actions: vec![Action::PassPriority, ability(1, 0), ability(1, 1), ability(2, 0)],
            combat_prompt: None,
            castable_spells: vec![],
            activatable_abilities: vec![],
            context: None,
            resolution_prompt: None,
            set_prompt: None,
            mana_ability_copies: vec![],
        };
        let v = view();

        let mut seen: HashSet<(u64, usize)> = HashSet::new();
        for _ in 0..500 {
            if let Action::ActivateAbility { object_id, ability_index, .. } =
                player.choose_action(&v, &legal)
            {
                seen.insert((object_id.0, ability_index));
            }
        }
        assert_eq!(seen.len(), 3,
            "three abilities, three decisions, all reachable: {seen:?}");
    }
}
