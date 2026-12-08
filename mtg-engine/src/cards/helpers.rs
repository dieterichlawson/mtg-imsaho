//! Shared helper functions for common card resolution patterns.
//!
//! Includes:
//! - Spell resolution helpers (`resolve_aura`, `resolve_damage`, `resolve_destroy`)
//! - Choice presentation helpers (`present_target_choice`, `present_yes_no`, etc.)
//! - Target collection helpers (`any_targets`, `creature_targets`, etc.)
//! - Trigger-time condition helpers (`werewolf_should_trigger`, `morbid_should_trigger`)
//! - Library search (`search_library`, `finish_library_search`)

use crate::actions::Target;
use crate::cards::{CardBehavior, CardRegistry, TriggerKind};
use crate::ids::{ObjectId, PlayerId};
use crate::state::{AwaitingAction, GameState, PendingEffect, ResolutionChoiceKind};
use crate::types::Zone;

/// Resolve an aura spell: attach it to the target creature on the battlefield.
/// If the target is no longer on the battlefield, the aura goes to graveyard.
/// Returns true if the aura was successfully attached.
pub fn resolve_aura(state: &mut GameState, aura_id: ObjectId, targets: &[Target], registry: &CardRegistry) -> bool {
    if let Some(Target::Object(target_id)) = targets.first() {
        if state.get_object(*target_id).is_some_and(|o| o.zone == Zone::Battlefield) {
            state.move_object(aura_id, Zone::Battlefield, registry);
            state.attach(aura_id, *target_id);
            return true;
        }
    }
    false
}

/// Resolve an equip ability: attach the Equipment to the target creature.
///
/// CR 702.6b: "Equip [cost] means '[cost]: Attach this permanent to target
/// creature you control. Activate only as a sorcery.'" That is the whole of
/// it, and it was written out eleven times — once per Equipment in the set,
/// four identical lines each, with no shared place for the two rules that are
/// not in those four lines to live.
///
/// The first is target legality on resolution (CR 608.2b): the engine's
/// re-check runs `is_target_legal` and the card's own `is_valid_target`, and
/// for `CreatureWithFilter` the former only re-runs the *filter* — it accepts
/// a target in the Stack zone and asks nothing about creature-ness. So the
/// check is re-run here, where the attachment actually happens, rather than
/// trusted to have happened.
///
/// The second is CR 301.5c: an Equipment that is also a creature does not
/// become attached. Nothing in this set animates an Equipment, so this has
/// never mattered — but it is one line, and the alternative is eleven cards
/// that would each need it if anything ever did.
pub fn resolve_equip(
    state: &mut GameState,
    equipment_id: ObjectId,
    targets: &[Target],
    registry: &CardRegistry,
) -> bool {
    let Some(Target::Object(creature_id)) = targets.first() else { return false };
    // CR 701.3c: attaching does nothing if the object to attach is no longer
    // on the battlefield — an Equipment destroyed in response to its own
    // equip ability must not become "attached" from its graveyard.
    if !state.get_object(equipment_id).is_some_and(|o| o.zone == Zone::Battlefield) {
        return false;
    }
    let controller = controller_of(state, equipment_id);
    if !equip_target_is_legal(state, controller, &Target::Object(*creature_id), registry) {
        return false;
    }
    // CR 301.5c: an Equipment that's also a creature can't equip a creature.
    if state.is_creature(equipment_id, registry) {
        return false;
    }
    // CR 702.6c (move it off the first creature) and CR 701.3b (re-equipping
    // it to the creature it is already on does nothing) both live in
    // `attach`, which is also where the "became unattached" line comes from.
    // The ability resolved either way, so this says so either way.
    state.attach(equipment_id, *creature_id);
    true
}

/// Whether `target` is something an equip ability could attach to: a creature
/// on the battlefield that the equipping player controls (CR 702.6b).
///
/// Ten Equipment cards carried this as a byte-identical `is_valid_target`.
#[must_use]
pub fn equip_target_is_legal(
    state: &GameState,
    caster: PlayerId,
    target: &Target,
    registry: &CardRegistry,
) -> bool {
    match target {
        Target::Object(id) => state.get_object(*id).is_some_and(|o| {
            o.zone == Zone::Battlefield && state.is_creature(o.id, registry) && o.controller == caster
        }),
        // Equip attaches to a creature, never a player, and CR 608.2b skips a
        // target that stopped being legal.
        Target::Player(_) | Target::Illegal => false,
    }
}

/// What an equip ability costs. CR 702.6a lets equip take any cost; in this set
/// that is mana everywhere except Demonmail Hauberk, whose cost is a sacrifice.
pub enum EquipCost {
    Mana(crate::types::ManaCost),
    SacrificeACreature,
}

/// Equip's index among a card's activated abilities. Every Equipment declares
/// it first; Blazing Torch is the only one with a second ability, and that one
/// is granted to the equipped creature rather than being the Equipment's own.
pub const EQUIP_ABILITY_INDEX: usize = 0;

/// The equip keyword ability (CR 702.6a-b): "[cost]: Attach this permanent to
/// target creature you control. Activate only as a sorcery."
///
/// Eleven Equipment cards each spelled this `ActivatedAbilityDef` out in full.
/// The costs genuinely differ; nothing else did, which meant eleven cards had
/// to independently agree on `sorcery_speed_only`, `once_per_turn`, the target
/// requirement, and the gate below — and any future rule about equip would
/// have eleven places to be added to. `resolve_equip` and
/// `equip_target_is_legal` above were already shared; this is the third and
/// last piece.
///
/// The gate is CR 301.5c — an Equipment that's also a creature can't equip a
/// creature — and it is load-bearing for a second, engine-shaped reason:
/// `legal_actions` asks each attached object for its abilities using the
/// *equipped creature's* id, so without it every equip ability would be
/// offered a second time, keyed to the creature that is wearing it.
#[must_use]
pub fn equip_ability(
    state: &GameState,
    object_id: ObjectId,
    registry: &CardRegistry,
    cost: EquipCost,
) -> Vec<crate::cards::ActivatedAbilityDef> {
    use crate::cards::{ActivatedAbilityDef, SacrificeCost, TargetFilter, TargetRequirement};

    let on_battlefield = state.get_object(object_id)
        .is_some_and(|o| o.zone == Zone::Battlefield);
    if !on_battlefield || state.is_creature(object_id, registry) {
        return vec![];
    }

    // The printed reminder text is the cost, so it is rendered from the cost
    // rather than repeated as a string a card could get out of step with.
    let (description, mana, sacrifice_cost) = match cost {
        EquipCost::Mana(c) => (format!("Equip {c}"), c, SacrificeCost::None),
        EquipCost::SacrificeACreature => (
            "Equip—Sacrifice a creature".to_string(),
            crate::types::ManaCost::free(),
            SacrificeCost::SacrificeCreature,
        ),
    };

    vec![ActivatedAbilityDef {
        ability_index: EQUIP_ABILITY_INDEX,
        description,
        cost: mana,
        requires_tap: false,
        sacrifice_cost,
        target_requirement: Some(TargetRequirement::CreatureWithFilter(TargetFilter::YouControl)),
        once_per_turn: false,
        sorcery_speed_only: true,
        counter_cost: None,
        tap_cost: None,
    }]
}

/// `equip_ability` for the common case: a mana cost of `n` generic.
#[must_use]
pub fn equip_for_generic(
    state: &GameState,
    object_id: ObjectId,
    registry: &CardRegistry,
    n: u32,
) -> Vec<crate::cards::ActivatedAbilityDef> {
    equip_ability(state, object_id, registry,
        EquipCost::Mana(crate::types::ManaCost::new(vec![crate::types::ManaSymbol::Generic(n)])))
}

// ═══════════════════════════════════════════════════════════════════
// Countering (CR 701.5)
// ═══════════════════════════════════════════════════════════════════

/// Whether `target` is still a spell on the stack — the whole of "target
/// spell" legality, and what CR 608.2b re-checks on the way down.
#[must_use]
pub fn spell_target_is_legal(state: &GameState, target: &Target) -> bool {
    match target {
        Target::Object(id) => state.get_object(*id).is_some_and(|o| o.zone == Zone::Stack),
        // A spell is never a player, and CR 608.2b skips a target that stopped
        // being legal.
        Target::Player(_) | Target::Illegal => false,
    }
}

/// CR 701.5a: to counter a spell is to remove it from the stack and put it
/// into its owner's graveyard — or into exile if it was cast with flashback
/// (CR 702.33a), which `move_countered_spell` applies.
///
/// Returns whether anything was countered. `false` means the target is no
/// longer on the stack, which CR 608.2b makes an ordinary outcome and not an
/// error: something else countered it first, or it already resolved.
///
/// Four places did this by hand — Counterspell, Dissipate, Lost in the Mist,
/// and the choice handler that finishes Frightful Delusion's "unless its
/// controller pays {1}". Removing the stack entry and disposing of the card
/// are two steps that must not come apart, and one of the four had already
/// drifted: Dissipate removed the entry and then called `move_object(Exile)`
/// itself. Exile is the right destination for *that* card, so it was not a
/// bug — but it reached it without going through the pipeline, which is how
/// the next card to want a destination gets it wrong.
pub fn counter_spell(state: &mut GameState, spell_id: ObjectId, registry: &CardRegistry) -> bool {
    counter_spell_inner(state, spell_id, false, registry)
}

/// `counter_spell`, for a card that replaces where the countered spell goes:
/// "exile it instead of putting it into its owner's graveyard" (Dissipate).
/// CR 614.1a — a replacement effect over CR 701.5a's default.
pub fn counter_spell_exiling(state: &mut GameState, spell_id: ObjectId, registry: &CardRegistry) -> bool {
    counter_spell_inner(state, spell_id, true, registry)
}

fn counter_spell_inner(
    state: &mut GameState,
    spell_id: ObjectId,
    exile: bool,
    registry: &CardRegistry,
) -> bool {
    if !state.get_object(spell_id).is_some_and(|o| o.zone == Zone::Stack) {
        return false;
    }
    let name = state.obj_name(spell_id);
    state.stack.retain(|e| e.as_spell() != Some(spell_id));
    if exile {
        state.move_object(spell_id, Zone::Exile, registry);
        state.log(crate::state::LogLevel::Event,
            format!("{name} was countered and exiled"));
    } else {
        state.move_countered_spell(spell_id, registry);
        state.log(crate::state::LogLevel::Event, format!("{name} was countered"));
    }
    true
}

/// Resolve a curse aura: attach to a target player and move to battlefield.
pub fn resolve_curse(state: &mut GameState, curse_id: ObjectId, targets: &[Target], registry: &CardRegistry) -> bool {
    if let Some(Target::Player(player_id)) = targets.first() {
        state.move_object(curse_id, Zone::Battlefield, registry);
        if let Some(obj) = state.get_object_mut(curse_id) {
            obj.attached_to_player = Some(*player_id);
        }
        return true;
    }
    false
}

/// Resolve a damage spell: deal `amount` damage to the first target
/// (creature or player), then move the spell to the appropriate zone.
pub fn resolve_damage(state: &mut GameState, spell_id: ObjectId, targets: &[Target], amount: u32, registry: &CardRegistry) {
    if let Some(target) = targets.first() {
        let effect = PendingEffect::DealDamage {
            amount,
            source_id: spell_id,
        };
        crate::engine::apply_pending_effect(state, target, &effect, registry);
    }
}

/// Resolve a targeted destruction spell: destroy the first target creature
/// via the destruction pipeline (checks indestructible/regeneration).
///
/// The spell's own trip to the graveyard is the engine's — see
/// [`GameState::resolving_spell`] — so this takes no spell id.
pub fn resolve_destroy(
    state: &mut GameState,
    targets: &[Target],
    registry: &crate::cards::CardRegistry,
) {
    if let Some(Target::Object(target_id)) = targets.first() {
        if let Some(obj) = state.get_object(*target_id) {
            if obj.zone == Zone::Battlefield {
                crate::destruction::try_destroy(state, *target_id, registry);
            }
        }
    }
}

// ═══════════════════════════════════════════════════════════════════
// Choice presentation helpers
//
// These set up AwaitingAction::ResolutionChoice so the game loop
// asks the player to make a decision. The CLI and LLM player both
// know how to render these choices.
// ═══════════════════════════════════════════════════════════════════

/// Present a "choose one target" choice to the player.
///
/// - If `targets` is empty, does nothing.
/// - If mandatory (`optional == false`) and exactly 1 target, auto-applies the effect.
/// - Otherwise, sets up a `ResolutionChoice` for the player to pick.
pub fn present_target_choice(
    state: &mut GameState,
    source_id: ObjectId,
    controller: PlayerId,
    targets: Vec<Target>,
    effect: PendingEffect,
    description: &str,
    optional: bool,
    registry: &CardRegistry,
) {
    if targets.is_empty() {
        return;
    }
    if targets.len() == 1 && !optional {
        // Mandatory with exactly 1 target — auto-apply. Through the caller's
        // registry: building a fresh one here rebuilt all 249 card behaviours
        // mid-resolution, and quietly ignored a caller that had registered an
        // extra card in its own.
        crate::engine::apply_pending_effect(state, &targets[0], &effect, registry);
        return;
    }
    state.awaiting_action = Some(AwaitingAction::ResolutionChoice {
        player: controller,
        source: source_id,
        choice: ResolutionChoiceKind::ChooseTarget {
            description: description.into(),
            options: targets,
            optional,
            effect,
        },
    });
}

/// Present a "choose one target" choice that is optional ("you may").
pub fn present_optional_target_choice(
    state: &mut GameState,
    source_id: ObjectId,
    controller: PlayerId,
    targets: Vec<Target>,
    effect: PendingEffect,
    description: &str,
    registry: &CardRegistry,
) {
    present_target_choice(state, source_id, controller, targets, effect, description, true, registry);
}

/// The players and planeswalkers a token created "tapped and attacking" may
/// be sent at (CR 508.4b): each opponent of the token's controller still in
/// the game, and each planeswalker such an opponent controls. This is not
/// targeting — hexproof and protection say nothing about being attacked — so
/// nothing here consults `can_be_targeted_by`.
pub fn token_attack_options(
    state: &GameState,
    controller: PlayerId,
    registry: &CardRegistry,
) -> Vec<Target> {
    // Allocated at its largest and filled in a loop, as `ids_where` says why.
    let battlefield = state.all_objects_in_zone(Zone::Battlefield);
    let mut options: Vec<Target> = Vec::with_capacity(battlefield.len() + state.players.len());
    for o in battlefield {
        if o.controller != controller
            && state.has_card_type(o.id, crate::types::CardType::Planeswalker, registry)
        {
            options.push(Target::Object(o.id));
        }
    }
    for p in &state.players {
        if p.id != controller && !p.lost {
            options.push(Target::Player(p.id));
        }
    }
    stable(options)
}

/// Put freshly created tokens onto the battlefield tapped and attacking
/// (Geist of Saint Traft's Angel, Kessig Cagebreakers' Wolves).
///
/// CR 508.4b, and both cards' 2011/2020 rulings: the tokens were never
/// *declared* as attackers — no `AttackersDeclared` event, no attack triggers,
/// no `attacked_on_turn` stamp — and their controller chooses which player or
/// planeswalker each one is attacking as it is created. The choice runs
/// through `present_target_choice`, whose mandatory single-option auto-apply
/// means a two-player board with no planeswalkers asks nothing and sends every
/// token at the only opponent — the pre-planeswalker behaviour, now as the
/// degenerate case of the rule rather than the whole of it. With several legal
/// options the controller is asked once per token, chained through
/// `PendingEffect::TokenAttacks`.
pub fn tokens_enter_combat_attacking(
    state: &mut GameState,
    source_id: ObjectId,
    controller: PlayerId,
    token_ids: &[ObjectId],
    registry: &CardRegistry,
) {
    let Some((&first, rest)) = token_ids.split_first() else { return };
    for &token_id in token_ids {
        // "tapped and attacking" — the token arrives that way; nothing tapped
        // it. It was never declared an attacker, so the half of CR 302.6
        // that restricts attacking has nothing to stop (CR 508.4c). The
        // other half still holds: the token came under its controller's
        // control this turn, and a `{T}` ability it is given before their
        // next turn begins can't be activated (CR 602.5a). So the mark of
        // having just arrived stays on it, as on any other token.
        state.arrives_tapped(token_id);
    }
    let options = token_attack_options(state, controller, registry);
    let source_name = state.obj_name(source_id);
    present_target_choice(
        state,
        source_id,
        controller,
        options,
        PendingEffect::TokenAttacks { token_id: first, remaining: rest.to_vec(), source_id },
        &format!("{source_name}: choose which player or planeswalker the token is attacking"),
        false,
        registry,
    );
}

// ═══════════════════════════════════════════════════════════════════
// Target collection helpers
//
// Build lists of valid targets for common patterns.
// ═══════════════════════════════════════════════════════════════════

/// Put a list of targets into a stable order.
///
/// Players — and the LLM player especially — pick from these lists by
/// position, so an unstable order means the same game replays differently
/// and a recorded decision means something else on the way back. Objects
/// sort by id, players after objects and by id among themselves.
///
/// An insertion sort, which is stable as `sort_by_key` is and gives the same
/// list: these are a board's worth of targets, and a general sort over a
/// list of a length the solver leaves open is one the proofs do not get
/// through.
fn stable(mut targets: Vec<Target>) -> Vec<Target> {
    let key = |t: &Target| match t {
        Target::Object(id) => (0u8, id.0),
        Target::Player(p) => (1u8, u64::from(p.0)),
        Target::Illegal => (2u8, 0),
    };
    for i in 1..targets.len() {
        let mut j = i;
        while j > 0 && key(&targets[j - 1]) > key(&targets[j]) {
            targets.swap(j - 1, j);
            j -= 1;
        }
    }
    targets
}

/// All targetable creatures on the battlefield (respects hexproof/protection).
#[must_use]
pub fn creature_targets(state: &GameState, source_id: ObjectId, controller: PlayerId, registry: &CardRegistry) -> Vec<Target> {
    stable(state.all_objects_in_zone(Zone::Battlefield).into_iter()
        .filter(|o| state.is_creature(o.id, registry))
        .filter(|o| crate::engine::can_be_targeted_by(state, o.id, controller, Some(source_id), registry))
        .map(|o| Target::Object(o.id))
        .collect())
}

/// All targetable creatures on the battlefield except a specific one.
#[must_use]
pub fn creature_targets_except(state: &GameState, exclude: ObjectId, source_id: ObjectId, controller: PlayerId, registry: &CardRegistry) -> Vec<Target> {
    stable(state.all_objects_in_zone(Zone::Battlefield).into_iter()
        .filter(|o| state.is_creature(o.id, registry) && o.id != exclude)
        .filter(|o| crate::engine::can_be_targeted_by(state, o.id, controller, Some(source_id), registry))
        .map(|o| Target::Object(o.id))
        .collect())
}

/// All targetable creatures + planeswalkers + all players ("any target").
#[must_use]
pub fn any_targets(state: &GameState, source_id: ObjectId, controller: PlayerId, registry: &CardRegistry) -> Vec<Target> {
    let mut targets = creature_targets(state, source_id, controller, registry);
    // Add planeswalkers (which have power = None, so creature_targets misses them)
    for o in state.all_objects_in_zone(Zone::Battlefield) {
        if !state.is_creature(o.id, registry)
            && state.has_card_type(o.id, crate::types::CardType::Planeswalker, registry)
            && crate::engine::can_be_targeted_by(state, o.id, controller, Some(source_id), registry)
        {
            targets.push(Target::Object(o.id));
        }
    }
    for player in &state.players {
        if crate::engine::can_target_player(state, player.id, controller, registry) {
            targets.push(Target::Player(player.id));
        }
    }
    stable(targets)
}

/// All targetable creatures + planeswalkers + all players, excluding a specific object.
#[must_use]
pub fn any_targets_except(state: &GameState, exclude: ObjectId, source_id: ObjectId, controller: PlayerId, registry: &CardRegistry) -> Vec<Target> {
    let mut targets = creature_targets_except(state, exclude, source_id, controller, registry);
    // Add planeswalkers (which have power = None, so creature_targets misses them)
    for o in state.all_objects_in_zone(Zone::Battlefield) {
        if !state.is_creature(o.id, registry) && o.id != exclude
            && state.has_card_type(o.id, crate::types::CardType::Planeswalker, registry)
            && crate::engine::can_be_targeted_by(state, o.id, controller, Some(source_id), registry)
        {
            targets.push(Target::Object(o.id));
        }
    }
    for player in &state.players {
        if crate::engine::can_target_player(state, player.id, controller, registry) {
            targets.push(Target::Player(player.id));
        }
    }
    stable(targets)
}

/// All creatures controlled by a specific player.
#[must_use]
pub fn creatures_controlled_by(state: &GameState, player: PlayerId, registry: &CardRegistry) -> Vec<Target> {
    // Allocated at the most it can hold, every object, and filled in a
    // loop, as `ids_where` says why: allocated at the length of the
    // battlefield's listing, a length a proof leaves open, it was a buffer
    // of that open size. Not sorted after: `objects_in_zone` lists the
    // battlefield in id order, which is the order `stable` gives a list of
    // objects, and a proof walked the sort's swaps over places it left open
    // all the same.
    let mut creatures = Vec::with_capacity(state.objects.len());
    for o in state.objects_in_zone(Zone::Battlefield, player) {
        if state.is_creature(o.id, registry) {
            creatures.push(Target::Object(o.id));
        }
    }
    creatures
}

/// The single opponent in a 2-player game (auto-target convenience).
#[must_use]
pub fn opponent_player(state: &GameState, controller: PlayerId) -> Target {
    Target::Player(state.opponent(controller))
}

/// The controller of the ability currently resolving — the player its "you"
/// refers to.
///
/// CR 602.2a: an activated ability's controller is the player who activated
/// it, and 603.3a: a triggered ability's is the player who controlled its
/// source as it triggered; both are fixed when it went on the stack. That is
/// not always the source's controller by the time it resolves: take the
/// source in response and `controller_of` names the thief, so "you gain 2
/// life" paid the wrong player, "for as long as you control it" handed over
/// the wrong permanent, and Sturmgeist's "draw a card" drew for the taker.
///
/// Falls back to the source's last known controller outside a resolving
/// ability: a spell's controller, which does not change on the stack, or a
/// card's hook called directly, as a card proof calls it.
#[must_use]
pub fn ability_controller(state: &GameState, source_id: ObjectId) -> PlayerId {
    state.resolving_ability_activator
        .unwrap_or_else(|| controller_of(state, source_id))
}

/// The controller of an ability's source — the player the ability's "you"
/// refers to.
///
/// CR 608.2g: an ability that resolves after its source has left the
/// battlefield uses the source's last known information, and that includes who
/// controlled it. Reading `o.controller` instead gave the wrong answer in
/// exactly that case, because leaving the battlefield resets `controller` to
/// `owner` — so a card whose comment said "this still happens if the source is
/// destroyed in response" (CR 113.7a) handed the effect to the owner. For a
/// source still on the battlefield the two are the same.
#[must_use]
pub fn controller_of(state: &GameState, object_id: ObjectId) -> PlayerId {
    state.last_known_controller(object_id)
}

/// Is this object still on the battlefield?
///
/// The companion question to `controller_of`, and a separate one. Cards kept
/// asking both at once:
///
/// ```ignore
/// let controller = match state.get_object(self_id) {
///     Some(o) if o.zone == Zone::Battlefield => o.controller,
///     _ => return,
/// };
/// ```
///
/// which reads as "who is my controller" but *behaves* as "do nothing at all
/// if my source is gone" — and that is wrong for a triggered ability, which
/// resolves whether or not its source survived (CR 113.7a). Hamlet Captain
/// stopped pumping the team, and Ghoulraiser stopped returning a Zombie, if
/// the source was killed in response to its own trigger.
///
/// Splitting the two makes each card say which one it meant. An ability whose
/// effect genuinely needs the permanent — Tree of Redemption exchanging a life
/// total with *its* toughness — asks this; everything else just asks
/// `controller_of` and lets the individual effects (`add_counters`,
/// `apply_transform`) decline on their own, which they already do.
#[must_use]
pub fn still_on_battlefield(state: &GameState, object_id: ObjectId) -> bool {
    state.get_object(object_id).is_some_and(|o| o.zone == Zone::Battlefield) && !state.is_new_source(object_id)
}

// ═══════════════════════════════════════════════════════════════════
// Transform helpers
//
// Generic transform logic for double-faced cards.
// ═══════════════════════════════════════════════════════════════════

/// What came of asking a permanent to transform.
///
/// The others are refusals, and they are different refusals: a single-faced
/// card wearing a double-faced creature's face, nothing there to transform
/// at all, and a permanent its own ability finds already transformed. A
/// caller that cannot tell them apart cannot say which happened, and neither
/// can a reader of the log (issue #500).
///
/// There is no refusal for a token. A token copy of a transforming
/// permanent, or of a double-faced card off the battlefield, is a
/// transforming token with both faces (CR 707.8a), and CR 701.28c refuses a
/// transform only to a permanent that "isn't represented by a transforming
/// token or a transforming double-faced card". The engine used to refuse
/// every token, on the pre-Innistrad: Midnight Hunt rule (#1060).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransformResult {
    /// The permanent flipped; it is now showing its other face.
    Transformed,
    /// CR 701.28c: the card under the permanent has no other face. A
    /// single-faced clone (Evil Twin) copying a werewolf, or any of the
    /// single-faced Humans "transform all Humans" sweeps up.
    SingleFaced,
    /// CR 400.7: there is nothing on the battlefield to transform. The
    /// ability still resolves (CR 113.7a); it just has no permanent.
    NotAPermanent,
    /// CR 701.28f: the permanent's own ability tried to transform it, and it
    /// has transformed since that ability was put onto the stack: Moonmist
    /// in response to a werewolf's upkeep trigger, or a second activation of
    /// Bloodline Keeper's transform held under the first.
    AlreadyTransformed,
}

impl TransformResult {
    /// Whether the permanent actually flipped.
    #[must_use]
    pub fn transformed(self) -> bool {
        matches!(self, Self::Transformed)
    }
}

/// The one line that says what came of a transform.
///
/// The same shape as `destruction::destroy_line`, for the same reason: every
/// caller that announces a transform writes this line, so there is one
/// wording and one place the four outcomes are spelled out. `new_name` is
/// read only by the `Transformed` arm.
#[must_use]
pub fn transform_line(name: &str, result: TransformResult, new_name: &str) -> String {
    match result {
        TransformResult::Transformed => format!("{name} transforms into {new_name}"),
        TransformResult::SingleFaced =>
            format!("{name} does not transform — the card under it has only one face (CR 701.28c)"),
        TransformResult::NotAPermanent =>
            format!("{name} does not transform — it is no longer on the battlefield (CR 400.7)"),
        TransformResult::AlreadyTransformed =>
            format!("{name} does not transform — it has transformed since this ability was put on the stack (CR 701.28f)"),
    }
}

/// Transform a double-faced permanent, and say in the log what came of it.
///
/// This is what an ability whose job is to transform one permanent wants:
/// the refusals are outcomes of that ability, not silences. A transform
/// trigger used to announce itself on the stack, take a full priority round,
/// and then resolve with no line at all — leaving "nothing happened" and
/// "never resolved" written identically (issue #500). Use
/// [`transform_quietly`] where many permanents are asked and most are
/// expected to refuse.
///
/// The line belongs here, with the flip, and not in each card. Nineteen
/// cards used to write their own around this call, which meant they
/// announced a transform on the paths this function refuses one — a token
/// copy of a double-faced card logged "Reckless Waif transforms into
/// Merciless Predator" and then stayed a Waif. Several also hardcoded both
/// face names, and one ("Transforms into Stalking Vampire") named neither
/// the permanent nor its controller. Removing those lines left the refusals
/// with nothing at all, which is what this fixes.
///
/// The flip itself is [`transform_quietly`]'s.
pub fn apply_transform(
    state: &mut GameState,
    object_id: ObjectId,
    registry: &CardRegistry,
) -> TransformResult {
    let old_name = state.obj_name(object_id);
    let result = transform_quietly(state, object_id, registry);
    let new_name = state.obj_name(object_id);
    state.log(crate::state::LogLevel::Event, transform_line(&old_name, result, &new_name));
    result
}

/// Transform a double-faced permanent, logging only when it flips.
///
/// This flips `is_transformed` and nothing else that matters: every
/// characteristics accessor resolves through `GameState::face_data`, which
/// reads that flag, so the permanent's subtypes, keywords, card types and
/// colors all follow automatically. `name` is refreshed only because it is a
/// display cache for logging with no registry lookup behind it — rules code
/// reads `GameState::name_of`.
///
/// It used to copy the new face's name, keywords and subtypes onto the object,
/// which made those fields a second source of truth that a card hand-rolling
/// its own transform could leave stale. There is nothing left to leave stale.
///
/// The quiet half exists for "transform all Humans", which asks every Human
/// on the battlefield and expects most of them to refuse. Anything asking
/// about one named permanent wants [`apply_transform`] instead.
pub fn transform_quietly(
    state: &mut GameState,
    object_id: ObjectId,
    registry: &CardRegistry,
) -> TransformResult {
    let card_id = match state.get_object(object_id) {
        // A token is not refused for being a token. A token copy carries the
        // copied card's `card_id` and face (`create_token_copy`), which is
        // CR 707.8a's transforming token: both faces, each the copiable
        // values of the same face of what it copied. Whether that is a
        // double-faced card is the printed-card test below, the same one an
        // Evil Twin answers — a token copy of an Evil Twin copying a
        // werewolf carries the Twin as its `copy_grantor` and is refused
        // there (CR 701.28c), because the Twin is single-faced (#1060).
        // CR 400.7: the ability's own source back on the battlefield since
        // it went on the stack is a new object, not the permanent it names.
        Some(o) if o.zone == Zone::Battlefield && !state.is_new_source(object_id) =>
            (o.card_id, o.is_transformed, o.copy_grantor),
        _ => return TransformResult::NotAPermanent,
    };
    let (card_id, was_transformed, copy_grantor) = (card_id.0, card_id.1, card_id.2);
    if registry.get(card_id).is_none() { return TransformResult::SingleFaced; }

    // CR 701.28c: it is the *card* that has to be double-faced. A single-faced
    // clone (Evil Twin) copying a werewolf shows the werewolf's face, but the
    // card under it has no other face — nothing happens when it would
    // transform.
    let printed = copy_grantor.unwrap_or(card_id);
    if !registry.has_back_face(printed) {
        return TransformResult::SingleFaced;
    }

    // CR 701.28c: only a double-faced permanent can transform. Without this,
    // "transform all Humans" flipped `is_transformed` on a single-faced Human
    // — a permanent claiming to show a face it does not have. Moonmist filtered
    // for a back face itself before asking, which made the card right and left
    // this function willing to corrupt anything else that asked.
    //
    // `back_face_data` is the whole test: `every_card_with_a_back_face_declares_it`
    // holds every card Scryfall gives a back face to declaring one, Garruk
    // Relentless included. `has_back_face` asks it of the kept faces.
    if !registry.has_back_face(card_id) {
        return TransformResult::SingleFaced;
    }

    // CR 701.28f, `transformed_since_its_own_ability_was_stacked`. The entry
    // resolving is held across a question it asks, so a "you may transform"
    // answered later is still that ability's.
    if transformed_since_its_own_ability_was_stacked(state, object_id) {
        return TransformResult::AlreadyTransformed;
    }

    // Refresh the display cache with the face now showing.
    let new_name = if was_transformed {
        registry.printed_name(card_id, false)
    } else {
        registry.printed_back_name(card_id)
    }.map(str::to_string);

    if let Some(obj) = state.get_object_mut(object_id) {
        obj.is_transformed = !was_transformed;
        obj.transforms += 1;
        if let Some(name) = new_name {
            obj.name = name;
        }
    }
    TransformResult::Transformed
}

/// CR 701.28f: "If an activated or triggered ability of a permanent that
/// isn't a delayed triggered ability of that permanent tries to transform it,
/// the permanent transforms only if it hasn't transformed or converted since
/// the ability was put onto the stack."
///
/// The ability asking is the one resolving, and its stack entry carries the
/// source's transform count from when it went on (`put_on_stack`). A spell
/// (Moonmist), another permanent's ability, and the engine's one delayed
/// trigger are not this rule's business. Each werewolf's upkeep trigger
/// re-checked only its CR 603.4 condition, so Moonmist in response flipped it
/// forward and the trigger flipped it straight back (#987).
fn transformed_since_its_own_ability_was_stacked(state: &GameState, object_id: ObjectId) -> bool {
    use crate::state::StackEntry;
    let stamped = match &state.resolving_ability {
        Some(StackEntry::Trigger(t))
            if t.source.id == object_id
                && !matches!(t.event, crate::triggers::TriggerEvent::DelayedTokenExile { .. }) =>
            t.source.source_transforms,
        Some(StackEntry::Ability { source_id, source_transforms, .. }) if *source_id == object_id =>
            *source_transforms,
        _ => None,
    };
    stamped.is_some_and(|then| state.get_object(object_id).is_some_and(|o| o.transforms != then))
}

/// The werewolf upkeep trigger: "At the beginning of each upkeep, if <no
/// spells were cast last turn / a player cast two or more spells last turn>,
/// transform this creature."
///
/// Whether it transforms is `should_transform`, which every werewolf answers
/// with `werewolf_should_transform`; whether it triggers at all is
/// `werewolf_should_trigger`. What is left — the battlefield check and the
/// flip — is the same twelve times over, so it lives here.
///
/// CR 603.4 makes the condition an intervening-if, re-checked on resolution,
/// which is why `should_transform` is asked again here and not only at
/// trigger time.
pub fn werewolf_on_upkeep(
    behavior: &dyn CardBehavior,
    state: &mut GameState,
    self_id: ObjectId,
    registry: &CardRegistry,
) {
    if !still_on_battlefield(state, self_id) {
        let name = state.obj_name(self_id);
        state.log(crate::state::LogLevel::Event,
            transform_line(&name, TransformResult::NotAPermanent, ""));
        return;
    }
    if behavior.should_transform(state, self_id, registry) {
        apply_transform(state, self_id, registry);
    } else {
        // CR 603.4: the intervening "if" is checked again as the ability
        // resolves, and a false answer removes it from the stack doing
        // nothing. That is the fourth way one of these triggers can end, and
        // it used to end the same way the other three did — in silence, which
        // is also what an unresolved trigger looks like (issue #500).
        let name = state.obj_name(self_id);
        state.log(crate::state::LogLevel::Event, format!(
            "{name} does not transform — its condition is no longer true (CR 603.4)"));
    }
}

/// "You may pay {cost}": ask `player` with a Yes/No naming what Yes taps,
/// when the cost can be paid. When it cannot, the "may" is a no (CR 117.3:
/// no player can choose to pay a cost they cannot pay) and nothing is
/// asked; returns whether the question was put.
///
/// `describe` gets the tap plan in the words a cast row uses ("Forest,
/// 2x Swamp"), empty when the pool alone pays. Mentor of the Meek asked
/// with nothing untapped, and Yes logged "could not pay {1}" — a question
/// with an answer it could not honour, which Screeching Bat, the other
/// copy of this, had never asked (#940). The plan is the one
/// `engine::pay_cost_with_sources` runs on the Yes (#866).
pub fn ask_may_pay(
    state: &mut GameState,
    player: PlayerId,
    source: ObjectId,
    cost: &crate::types::ManaCost,
    registry: &crate::cards::CardRegistry,
    describe: impl FnOnce(&str) -> String,
) -> bool {
    let Some(plan) = crate::engine::payment_plan_with_sources(state, player, cost, registry) else {
        return false;
    };
    let description = describe(&format_tap_plan_names(state, &plan));
    state.awaiting_action = Some(crate::state::AwaitingAction::ResolutionChoice {
        player,
        source,
        choice: crate::state::ResolutionChoiceKind::YesNo { description, source_card: source },
    });
    true
}

/// Format a tap plan as a short human-readable string like `tap 2x Swamp, Sol Ring`.
/// Groups identical names with a count prefix; returns an empty string if the
/// tap plan is empty. Engine-side analogue of `format_tap_plan` in mtg-player,
/// for use in resolution-prompt descriptions (e.g. Screeching Bat's may-pay,
/// and the "(Pay: …)" every seat shows for a may-pay, #621).
///
/// The sources are the payer's own and the payer does not choose them, so
/// they are named bare. Through `obj_name`, which always adds the id, no two
/// names were equal and it read "tap Swamp (#3), Swamp (#4)" — the grouping
/// this function exists for never happened (#746).
#[must_use]
pub fn format_tap_plan_names(state: &GameState, tap_plan: &[(ObjectId, usize)]) -> String {
    if tap_plan.is_empty() {
        return String::new();
    }
    // Group identical names into "Nx Name" form, in order of first use.
    let mut groups: Vec<(String, usize)> = Vec::new();
    for &(id, _) in tap_plan {
        let name = state.get_object(id).map_or_else(|| state.obj_name(id), |o| o.name.clone());
        match groups.iter_mut().find(|(n, _)| *n == name) {
            Some(g) => g.1 += 1,
            None => groups.push((name, 1)),
        }
    }
    let parts: Vec<String> = groups.into_iter()
        .map(|(n, c)| if c == 1 { n } else { format!("{c}x {n}") })
        .collect();
    format!("tap {}", parts.join(", "))
}

/// CR 603.4 intervening-if gate for the werewolf day/night transform trigger.
///
/// Every werewolf DFC in the set reads "At the beginning of each upkeep, **if**
/// [no spells were cast last turn | a player cast two or more spells last
/// turn], transform this creature." That `if` is an intervening-if clause: the
/// ability only triggers when the condition already holds at the beginning of
/// upkeep. When it doesn't, nothing goes on the stack — and so no player gets
/// the priority window that a stack entry would open.
///
/// Delegating to the card's own `should_transform` is what keeps the
/// dispatch-time check and the resolution-time check from ever disagreeing.
/// Werewolves pass this straight through from `CardBehavior::should_trigger`.
///
/// Only `Upkeep` is gated; a werewolf face with an unconditional trigger of
/// another kind (Howlpack Alpha's end-step Wolf token) still fires normally.
/// The Innistrad werewolf transform condition, both directions.
///
/// Front face: "At the beginning of each upkeep, if no spells were cast last
/// turn, transform this creature."
/// Back face: "...if a player cast two or more spells last turn, transform
/// this creature."
///
/// Twelve cards carried a byte-identical private copy of this, and every copy
/// carried the same invention: `&& !state.is_first_turn`. There is no such
/// clause in the oracle text. "No spells were cast last turn" is satisfied
/// when there was no last turn — zero spells were cast in it.
#[must_use]
// ═══════════════════════════════════════════════════════════════════
// Replacement effects (CR 614)
//
// Two shapes cover nearly every replacement a permanent has about its own
// arrival, so they are written once here rather than at each card.
// ═══════════════════════════════════════════════════════════════════

/// "This permanent enters the battlefield tapped unless <condition>"
/// (CR 614.1d) — the five Innistrad check lands.
pub fn enters_tapped_unless(
    self_id: ObjectId,
    event: &crate::replacement::ReplaceableEvent,
    untapped_if: impl FnOnce() -> bool,
) -> Option<crate::replacement::Replacement> {
    use crate::replacement::{ReplaceableEvent, Replacement};
    let ReplaceableEvent::EntersBattlefield(e) = event else { return None };
    if e.object != self_id || e.tapped || untapped_if() {
        return None;
    }
    let mut e = e.clone();
    e.tapped = true;
    Some(Replacement::Modified(ReplaceableEvent::EntersBattlefield(e)))
}

/// "This permanent enters the battlefield with N counters on it"
/// (CR 614.1c). `counters` is only consulted for this permanent's own arrival.
pub fn enters_with_counters(
    self_id: ObjectId,
    event: &crate::replacement::ReplaceableEvent,
    counters: impl FnOnce() -> Vec<(crate::types::CounterType, u32)>,
) -> Option<crate::replacement::Replacement> {
    use crate::replacement::{ReplaceableEvent, Replacement};
    let ReplaceableEvent::EntersBattlefield(e) = event else { return None };
    if e.object != self_id {
        return None;
    }
    let extra = counters();
    if extra.is_empty() {
        return None;
    }
    Some(Replacement::Modified(ReplaceableEvent::EntersBattlefield(entering_with_more_counters(e, extra))))
}

/// The permanent `e` entering with `extra` counters after the ones it
/// already enters with.
///
/// Its counters allocated at what they come to, rather than a clone's
/// (exactly as long as the counters it had) grown to take more: a proof
/// holds a list to the room it was given (`proofs::cards::no_growing`).
#[must_use]
pub fn entering_with_more_counters(
    e: &crate::replacement::EnteringPermanent,
    extra: Vec<(crate::types::CounterType, u32)>,
) -> crate::replacement::EnteringPermanent {
    let mut e = e.clone();
    let mut all = Vec::with_capacity(e.counters.len() + extra.len());
    all.append(&mut e.counters);
    all.extend(extra);
    e.counters = all;
    e
}

/// Which face of `object_id` a triggered ability belongs to. Inside a trigger's
/// resolution it is the face the ability triggered from, recorded with the
/// trigger; outside one (the trigger-time check) it is the face up now.
///
/// A trigger stays the ability of the face it came from whichever face is up
/// by the time it resolves (CR 113.7a, CR 712.8): a permanent flipped in
/// response (Moonmist) still does what that face's ability says, and only a
/// "transform it" in it does nothing (CR 701.28f, `transform_quietly`). A hook
/// that reads `is_transformed` off the permanent instead drops the rest of
/// the effect (Delver's look, #986; Homicidal Brute's tap, #988).
///
/// Only the step triggers (upkeep, end of combat, end step) record their
/// face today: they are collected with `emit_from_face`. Every other
/// collector uses `emit`, which records the front, and no card in the pool
/// has a back-face trigger outside a step. A card that adds one must have its
/// collector record the face before its hook can ask this.
pub fn trigger_face_is_back(state: &GameState, object_id: ObjectId) -> bool {
    state.resolving_trigger_from_back_face
        .unwrap_or_else(|| state.get_object(object_id).is_some_and(|o| o.is_transformed))
}

pub fn werewolf_should_transform(state: &GameState, object_id: ObjectId) -> bool {
    // Which face's condition to test. Inside a trigger resolution it is the
    // face the ability triggered from (CR 603.4 re-checks *that* ability's
    // condition, and CR 712.8 keeps it the same object across a flip); outside
    // one — the trigger-time check — it is the face that is up now.
    //
    // These differ when the permanent transforms between the trigger and its
    // resolution: Moonmist in response to a front-face Werewolf's upkeep
    // trigger flips it forward. The front face's condition is the one
    // re-checked, and it is still true ("no spells were cast last turn" is
    // unchanged by anything cast this turn) — but the transform it asks for
    // then does nothing, because the permanent has transformed since the
    // ability went on the stack (CR 701.28f, `transform_quietly`; #987).
    if trigger_face_is_back(state, object_id) {
        state.num_spells_cast_last_turn.values().any(|&count| count >= 2)
    } else {
        state.num_spells_cast_last_turn.values().sum::<u32>() == 0
    }
}

pub fn werewolf_should_trigger(
    behavior: &dyn CardBehavior,
    state: &GameState,
    self_id: ObjectId,
    kind: &TriggerKind,
    registry: &CardRegistry,
) -> bool {
    if *kind == TriggerKind::Upkeep {
        // CR 603.4: the only thing that can stop an intervening-"if" ability
        // from triggering is the clause's own condition — here "if no spells
        // were cast last turn" / "if a player cast two or more spells last
        // turn". Nothing else belongs in this gate.
        //
        // Whether the permanent can transform (CR 701.28c) is a fact about
        // *resolution*, and `apply_transform` answers it there. Refusing a
        // token here as well kept the trigger off the stack altogether, so a
        // token copy of a werewolf never announced itself and the opponent
        // never got the priority window CR 603.3b gives them (issue #469) —
        // and a token copy can transform anyway (CR 707.8a, #1060). An Evil
        // Twin copying a werewolf, which cannot, triggers too.
        return behavior.should_transform(state, self_id, registry);
    }
    true
}

/// CR 603.4 intervening-if gate for the morbid enters-the-battlefield trigger.
///
/// "Morbid — When this creature enters, **if** a creature died this turn, ..."
/// is an intervening-if clause, so with no creature dead this turn the ability
/// doesn't trigger and no stack entry appears. Resolution handlers keep their
/// own `creature_died_this_turn` guard, which is what made the *outcome*
/// correct before this gate existed — only the phantom stack entry was wrong.
pub fn morbid_should_trigger(state: &GameState, kind: &TriggerKind) -> bool {
    if *kind == TriggerKind::EntersBattlefield {
        return state.creature_died_this_turn;
    }
    true
}

/// The ids of the objects in `objects`, in their order, that `keep` holds
/// for: what `objects.into_iter().filter(keep).map(|o| o.id).collect()`
/// gives, into a list allocated at the most it can hold.
///
/// A filtered `collect` allocates when it keeps its first object, so
/// whether the list was allocated at all is a question about the board,
/// which a proof of the card has to take both ways; allocated first, every
/// id lands in the one list.
#[must_use]
pub fn ids_where(objects: Vec<&crate::state::GameObject>, mut keep: impl FnMut(&crate::state::GameObject) -> bool) -> Vec<ObjectId> {
    let mut ids = Vec::with_capacity(objects.len());
    for o in objects {
        if keep(o) {
            ids.push(o.id);
        }
    }
    ids
}

/// One offer per card, not per copy, for a choice out of a library.
///
/// Copies of a card in a library are interchangeable — the zone is hidden
/// and is shuffled after the search (CR 701.19a) — so "which Mountain" is
/// not a choice anyone makes. Listing each copy made Ghost Quarter's search
/// 17 rows for 3 distinct answers, byte-identical in the LLM prompt (issue
/// #673); Bitterheart Witch and Caravan Vigil built their choices by hand
/// and kept doing it after that (#692). Every library choice goes through
/// this, and the invariant checker flags one that offers two copies.
#[must_use]
pub fn one_of_each_card(state: &GameState, candidates: Vec<ObjectId>) -> Vec<ObjectId> {
    // A list rather than a hash set: a library holds a few dozen cards, and
    // a hash set's seed is drawn from the operating system, which the
    // proofs of this function (`proofs::actions::searching`) cannot model.
    let mut seen_cards: Vec<crate::ids::CardId> = Vec::new();
    candidates.into_iter()
        .filter(|&id| state.get_object(id).is_none_or(|o| {
            let fresh = !seen_cards.contains(&o.card_id);
            if fresh {
                seen_cards.push(o.card_id);
            }
            fresh
        }))
        .collect()
}

/// What [`one_of_each_card`]'s offers leave out when they collapse
/// copies, as "2 of the 4 are Moan of the Unhallowed" (and ", 2 are
/// Mountain" for each further card with copies), or `None` when every card
/// among `ids` is there once.
#[must_use]
pub fn copies_note(state: &GameState, ids: &[ObjectId]) -> Option<String> {
    let mut seen: Vec<(Option<crate::ids::CardId>, String, usize)> = Vec::new();
    for &id in ids {
        let card = state.get_object(id).map(|o| o.card_id);
        match seen.iter_mut().find(|(c, _, _)| card.is_some() && *c == card) {
            Some(entry) => entry.2 += 1,
            None => seen.push((card, state.get_object(id).map_or_else(|| state.obj_name(id), |o| o.name.clone()), 1)),
        }
    }
    let copies: Vec<String> = seen.iter().filter(|(_, _, n)| *n > 1)
        .enumerate()
        .map(|(i, (_, name, n))| if i == 0 { format!("{n} of the {} are {name}", ids.len()) } else { format!("{n} are {name}") })
        .collect();
    (!copies.is_empty()).then(|| copies.join(", "))
}

/// CR 701.19: search a library, take at most one matching card, then shuffle.
///
/// Handles the whole shape once: no match (shuffle and move on), exactly one
/// (take it without asking — there is no choice to make), or several (ask, and
/// finish in `finish_library_search` when the answer comes back). Five cards
/// each had their own copy of this, with subtly different behaviour in the
/// zero- and one-candidate cases.
///
/// `candidates` is what the card considers a legal find; `destination` and
/// `tapped` are where it ends up. The shuffle always happens, even when
/// nothing is found — you searched.
pub fn search_library(
    state: &mut GameState,
    source_id: ObjectId,
    searcher: PlayerId,
    candidates: Vec<ObjectId>,
    destination: Zone,
    tapped: bool,
    optional: bool,
    description: &str,
) {
    // "You MAY search" is a real decision even when only one card qualifies —
    // the player is entitled to decline, and a player who declines never
    // searched, so they do not shuffle either. With no candidates there is no
    // decision left to represent: the only reachable answer was "decline", and
    // a prompt whose option list is empty is a choice with nothing to choose
    // (the game contract every player implementation is written against). So
    // that case resolves as declined without asking. Private level for the
    // same reason as the mandatory branch below: whether the library held a
    // match is the searcher's own hidden information.
    if optional && candidates.is_empty() {
        state.log(crate::state::LogLevel::Private,
            format!("{}: no matching card in library; search declined", state.resolving_source_name(source_id)));
        return;
    }
    let candidates = one_of_each_card(state, candidates);
    if optional {
        let options: Vec<Target> = candidates.into_iter().map(Target::Object).collect();
        state.awaiting_action = Some(AwaitingAction::ResolutionChoice {
            player: searcher,
            source: source_id,
            choice: ResolutionChoiceKind::ChooseTarget {
                description: description.to_string(),
                options,
                optional: true,
                effect: PendingEffect::FinishLibrarySearch { searcher, destination, tapped },
            },
        });
        return;
    }

    // Mandatory search from here on. CR 701.19a: the search happened whether or
    // not anything was found, so the shuffle happens either way.
    //
    // CR 701.19b: a player searching a hidden zone "isn't required to find some
    // or all of those cards even if they're present in that zone". Mandatory
    // means the player must search and shuffle — not that they must take a
    // card. So the choice is offered even when exactly one card qualifies,
    // where this used to take it for them.
    if candidates.is_empty() {
        // Nothing to offer, so nothing to decline. Private level on purpose:
        // a player who searched and came back with nothing is not obliged to
        // say whether there was anything to find, and this line would say it
        // for them — including through the shared --log file (issue #119).
        state.log(crate::state::LogLevel::Private,
            format!("{}: no matching card in library", state.resolving_source_name(source_id)));
        shuffle_library(state, searcher);
        return;
    }
    state.awaiting_action = Some(AwaitingAction::ResolutionChoice {
        player: searcher,
        source: source_id,
        choice: ResolutionChoiceKind::ChooseFromLibrary {
            description: description.to_string(),
            options: candidates,
            searcher,
            source_id,
            destination,
            tapped,
        },
    });
}

/// Move a found card out of the library to its destination, then shuffle.
/// Shared by the auto-pick path in `search_library` and the engine's handler
/// for the player's answer, so both behave identically.
pub fn finish_library_search(
    state: &mut GameState,
    searcher: PlayerId,
    found: ObjectId,
    destination: Zone,
    tapped: bool,
    registry: &CardRegistry,
) {
    let name = state.obj_name(found);
    state.move_object(found, destination, registry);
    // A permanent put onto the battlefield is summoning sick as entering
    // made it (CR 302.6), which is no matter for a land. This used to clear
    // it, so a creature card a search put onto the battlefield could have
    // attacked, or paid a {T} cost, the turn it arrived.
    if destination == Zone::Battlefield && tapped {
        // "put it onto the battlefield tapped" — the land arrives tapped
        // rather than being tapped by anything (CR 614.1c).
        state.arrives_tapped(found);
    }
    // Every search into a hand in the pool reveals the card it finds
    // ("reveal it, put it into your hand": Traveler's Amulet, Garruk, the
    // Veil-Cursed), so the line says so (CR 701.16a), and only a revealed
    // card is named in the log every seat is sent; `card_semantics` holds
    // the pool to it (`every_search_into_a_hand_reveals_what_it_finds`). A
    // search that did not reveal would name its card at `Private`.
    let found = if destination == Zone::Hand { "revealed" } else { "found" };
    state.log(crate::state::LogLevel::Event,
        format!("p{} searched their library and {found} {name}", searcher.0));
    shuffle_library(state, searcher);
}

/// `names` in order: card names offered to a player to choose among, in
/// the order a person reads a list (Nevermore's question). A function of
/// its own so that a proof can stand in for the sort: with the names on
/// the heap, Kani could not tell how any two compared, and sorting even
/// three of them did not finish symbolic execution in half an hour.
#[must_use]
pub fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

/// CR 701.20: shuffle a player's library.
pub fn shuffle_library(state: &mut GameState, player: PlayerId) {
    let mut order = std::mem::take(&mut state.get_player_mut(player).library_order);
    state.shuffle(&mut order);
    state.get_player_mut(player).library_order = order;
    state.events.push(crate::events::GameEvent::LibraryShuffled { player });
}

/// Exile `card` from a graveyard to pay for an activated ability of `source`
/// (CR 602.2b: everything before the colon is cost, paid on activation),
/// saying so as it happens: "p0 exiled Grizzly Bears (#13) from graveyard to
/// pay for Back from the Brink (#3)'s ability", in `sacrifice_for_ability`'s
/// words. Back from the Brink paid this silently and then said "exiled" at
/// resolution, after the token, as if the effect had done it (#760).
pub fn exile_from_graveyard_for_ability(state: &mut GameState, card: ObjectId, source: ObjectId, registry: &CardRegistry) {
    // CR 109.1: the cost names a card, and a token in a graveyard is not one.
    let Some(who) = state.get_object(card).filter(|o| o.zone == Zone::Graveyard && state.is_card(card)).map(|o| o.owner) else {
        return;
    };
    let name = state.obj_name(card);
    let source_name = state.obj_name(source);
    state.log(crate::state::LogLevel::Event,
        format!("p{} exiled {name} from graveyard to pay for {source_name}'s ability", who.0));
    state.move_object(card, Zone::Exile, registry);
}
