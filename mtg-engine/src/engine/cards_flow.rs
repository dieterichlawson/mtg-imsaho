use crate::cards::CardRegistry;
use crate::events::GameEvent;
use crate::ids::{ObjectId, PlayerId};
use crate::mana;
use crate::state::{GameState, LogLevel};
use crate::types::{Zone, CardType, Keyword, Step};
use super::*;

pub(crate) fn card_name(state: &GameState, _registry: &CardRegistry, obj_id: ObjectId) -> String {
    state.obj_name(obj_id)
}

/// " targeting Grizzly Bears (#57)" — what an announced spell or ability is
/// aimed at, worded for `viewer`, the player the prompt is put to.
///
/// The announcement asks its questions after the targets are chosen, and
/// while it does the spell is held off the stack (`pending_spell_cast`,
/// `pending_ability_effect`), where no view shows it. So a prompt raised
/// mid-announcement — how big X is — has to say what it is funding, or a
/// seat that did not just type the target (a resumed game, a model reading
/// the prompt cold) sizes a burn spell without knowing whether it hits a
/// Bear, the opponent or its own caster (issue #613).
pub(crate) fn announced_targets_suffix(
    state: &GameState,
    viewer: PlayerId,
    targets: &[crate::actions::Target],
) -> String {
    use crate::actions::Target;
    if targets.is_empty() {
        return String::new();
    }
    let names: Vec<String> = targets.iter().map(|t| match t {
        Target::Object(id) => state.obj_name(*id),
        Target::Player(p) if *p == viewer => "you".to_string(),
        // No seat number: the LLM seat's prompt speaks only of "you" and
        // "your opponent" (#465), and it reads this description as it is.
        Target::Player(_) => "your opponent".to_string(),
        Target::Illegal => "(no longer a legal target)".to_string(),
    }).collect();
    format!(" targeting {}", names.join(", "))
}

/// The tail that tells two same-named permanents apart in a prompt:
/// ` [source 2/2, #42]`, the same tail the target pickers and the CR 603.3b
/// trigger-ordering menu use.
pub(crate) fn source_tag(state: &GameState, registry: &CardRegistry, id: ObjectId) -> String {
    let pt = match (state.effective_power(id, registry), state.effective_toughness(id, registry)) {
        (Some(p), Some(t)) => format!("{p}/{t}, "),
        _ => String::new(),
    };
    format!(" [source {}#{}]", pt, id.0)
}

/// Is a prompt that names only `id`'s card unable to say WHICH permanent it
/// is about — because `player` controls more than one permanent of that
/// name?
///
/// Thraben Sentry is "whenever another creature you control dies, you may
/// transform this creature". Control two, lose a third, and both trigger:
/// the ordering menu identifies each source, and then the two yes/no
/// choices it orders are byte-identical, with nothing on screen saying
/// which Sentry each one will flip. That is not cosmetic — one Sentry may
/// be a summoning-sick body just cast and the other an untapped vigilance
/// blocker, and Thraben Militia has lost vigilance, so yes on one and no on
/// the other are materially different plays (issue #362).
pub(crate) fn source_needs_disambiguating(
    state: &GameState,
    registry: &CardRegistry,
    player: PlayerId,
    id: ObjectId,
) -> bool {
    // The name a card's own prose uses, not `obj_name` — `obj_name` always
    // carries the object id, which is exactly why the log could say which
    // Sentry transformed while the prompt could not. Read through `name_of`
    // so a transformed permanent is compared by the face that is up
    // (CR 712.6d), not by the display cache.
    if state.get_object(id).is_none() {
        return false;
    }
    let name = state.name_of(id, registry);
    state
        .objects_in_zone(Zone::Battlefield, player)
        .iter()
        .map(|o| o.id)
        .filter(|&other| state.name_of(other, registry) == name)
        .count()
        > 1
}
/// Draw `count` cards for a player, one at a time (CR 121.2), and log them in
/// one line. How many were drawn: fewer than asked where the library ran out.
///
/// That number is what a line of the log says of the draw. It is not what "If
/// you do" asks: that is whether the player chose to draw, "regardless of what
/// events actually occurred" (CR 118.12), so a player who draws for Murder of
/// Crows with no card in their library discards a card all the same.
#[must_use = "a library may have fewer cards than were to be drawn"]
pub fn draw_cards(state: &mut GameState, player: PlayerId, count: usize, registry: &CardRegistry) -> usize {
    let mut drawn: usize = 0;
    let mut ran_out = false;
    for _ in 0..count {
        let card_id = {
            let player_state = state.get_player_mut(player);
            player_state.draw_top_card()
        };
        if let Some(id) = card_id {
            state.move_object(id, Zone::Hand, registry);
            state.events.push(GameEvent::CardDrawn { player, object: id });
            drawn += 1;
        } else {
            ran_out = true;
            break;
        }
    }
    // The summary of what was drawn goes first, because that is the order the
    // draws happened in: CR 121.2 makes a multi-card draw N individual draws,
    // one at a time, so a draw that runs the library out succeeded on the
    // cards before it and only then failed. Logging the failure from inside
    // the loop and the summary after it printed those backwards — "tried to
    // draw from an empty library" above the four cards that were drawn first,
    // and, when Laboratory Maniac replaced the failed draw, "p0 drew a card"
    // two lines *after* "p0 wins the game" (issue #236).
    if drawn > 0 {
        if drawn == 1 {
            state.log(LogLevel::Info, format!("p{} drew a card", player.0));
        } else {
            state.log(LogLevel::Info, format!("p{} drew {} cards", player.0, drawn));
        }
    }
    if ran_out {
        // The failed attempt is a real game event and the usual way a
        // mill race ends — logged, not silent (issue #86): the loss it
        // leads to (CR 704.5b) otherwise appeared from nowhere.
        state.log(LogLevel::Info,
            format!("p{} tried to draw from an empty library", player.0));
        // CR 614: drawing from an empty library can be replaced
        // (Laboratory Maniac wins instead). The effect does whatever it
        // does; either way the draw does not happen.
        // Otherwise SBA will catch the empty library draw.
        crate::replacement::apply(
            state,
            crate::replacement::ReplaceableEvent::DrawsFromEmptyLibrary { player },
            registry,
        );
    }
    drawn
}
/// Put one card from a library into its owner's graveyard: the top one, for
/// each card a player mills (CR 701.17a), or the one a card says, such as the
/// bottom one (Cellar Door) or one revealed (Trepanation Blade).
///
/// `CreatureCardMilled` is `move_object`'s, emitted for any library-to-
/// graveyard move, mill or not, as Undead Alchemist's "put into an opponent's
/// graveyard from their library" wants; so a card that does the move by hand
/// cannot lose the event the way four of them used to. The card's place in
/// `library_order` goes the same way, for the same reason. What is left here
/// is the name, so a reader looking for where it happens should find it.
pub fn mill_one(state: &mut GameState, obj_id: ObjectId, registry: &CardRegistry) {
    state.move_object(obj_id, Zone::Graveyard, registry);
}
/// Cards that went to a public zone, for a log line: their names in the
/// order they went, a name that went more than once counted once ("Forest
/// x3, Doomed Traveler"), so a library milled whole is a line of its kinds
/// rather than of its forty cards (#1001).
pub(crate) fn card_list(names: &[String]) -> String {
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    for n in names {
        match kinds.iter_mut().find(|(k, _)| *k == n.as_str()) {
            Some((_, c)) => *c += 1,
            None => kinds.push((n.as_str(), 1)),
        }
    }
    kinds.iter().map(|&(k, c)| if c > 1 { format!("{k} x{c}") } else { k.to_string() })
        .collect::<Vec<_>>().join(", ")
}

/// Mill up to `count` cards, and say how many actually went (CR 701.17b: a
/// player with fewer cards than that mills all of them and does not lose).
///
/// `source` names the card doing it, so there is one line and it is accurate.
/// Six cards used to log their *intended* count next to this function's real
/// one — "Curse of the Bloody Tome: p1 milled 2 cards" beside "p1 milled 1
/// card" — and the card's line, the one naming the source, was the one a
/// reader would trust.
///
/// Returns the cards that went, in the order they were milled. A caller that
/// only wants the count reads `.len()`; the ones that ask "what did I mill" —
/// Mindshrieker's "+X/+X where X is the milled card's mana value", Heretic's
/// Punishment's "the greatest mana value among them" — each used to walk
/// `library_order` and call `mill_one` themselves to find out, which is how
/// they ended up logging their own unsourced line next to nothing at all.
pub fn mill_cards(state: &mut GameState, player: PlayerId, count: usize, source: &str, registry: &CardRegistry) -> Vec<ObjectId> {
    let mut milled_ids = Vec::new();
    let mut names: Vec<String> = Vec::new();
    for _ in 0..count {
        let obj_id = {
            let player_state = state.get_player_mut(player);
            if player_state.library_order.is_empty() {
                break;
            }
            player_state.library_order[0]
        };
        names.push(state.get_object(obj_id).map(|o| o.name.clone()).unwrap_or_default());
        mill_one(state, obj_id, registry);
        milled_ids.push(obj_id);
    }
    let milled = milled_ids.len();
    if milled > 0 {
        let short = if milled < count { format!(" (of {count} — library ran out)") } else { String::new() };
        // The cards are named: a graveyard is public (CR 400.2), and "milled
        // 2 cards" left a person diffing the graveyard viewer and a model
        // seat, sent no earlier prompt, with no way to learn which (#1001).
        state.log(LogLevel::Event, format!(
            "{source}: p{} milled {milled} card{}{short}: {}",
            player.0, if milled == 1 { "" } else { "s" }, card_list(&names)));
    } else if count > 0 {
        state.log(LogLevel::Event, format!("{source}: p{} has an empty library, nothing to mill", player.0));
    }
    milled_ids
}
/// Have `player` discard `count` cards of their choice — the whole of "target
/// player discards two cards", including the asking.
///
/// A player with fewer cards than that discards all of them (CR 609.3: you do
/// as much as you can). Where there is nothing to decide — one card left, or
/// none — no prompt is raised; where there is, the choice is the discarding
/// player's, and the engine comes back for the next one when it is answered.
///
/// Returns the number of cards it could not ask for, which is zero unless the
/// hand ran out before the prompt was raised. The rest of the count travels
/// with the choice, in `ChooseCardFromHand::remaining`.
///
/// Brain Weevil used to do this itself: discard one, then chain the second
/// from `on_discard_choice`, keeping the target player between the two in
/// `card_state` as `ObjectId(player.0 as u64)`. Discarding N cards is a rules
/// action, not one card's problem.
pub fn discard_cards(
    state: &mut GameState,
    player: PlayerId,
    count: usize,
    source_id: ObjectId,
    source: &str,
    registry: &CardRegistry,
) {
    if count == 0 {
        return;
    }
    let hand = state.cards_in_hand(player);

    if hand.is_empty() {
        state.log(LogLevel::Event,
            format!("{source}: p{} has no cards to discard", player.0));
        return;
    }
    // With no more cards than the count, every one of them goes and there is
    // nothing to decide — asking would be a prompt with one answer.
    if hand.len() <= count {
        for card in &hand {
            state.discard_card_for(*card, source, registry);
            notify_discard(state, source_id, *card, registry);
        }
        if hand.len() < count {
            state.log(LogLevel::Event, format!(
                "{source}: p{} discarded {} of {count} — their hand ran out",
                player.0, hand.len()));
        }
        return;
    }
    state.awaiting_action = Some(crate::state::AwaitingAction::ResolutionChoice {
        player,
        source: source_id,
        choice: crate::state::ResolutionChoiceKind::ChooseCardFromHand {
            description: format!("{source}: choose a card to discard{}",
                if count > 1 { format!(" ({count} to go)") } else { String::new() }),
            player,
            cards: hand,
            discard_immediately: true,
            remaining: count,
        },
    });
}

/// Tell the source card that a card was discarded for it — Civilized Scholar
/// wants to know whether it was a creature.
pub(crate) fn notify_discard(
    state: &mut GameState,
    source_id: ObjectId,
    discarded: ObjectId,
    registry: &CardRegistry,
) {
    let source_card_id = state.asking_card(source_id);
    if let Some(behavior) = source_card_id.and_then(|cid| registry.get(cid)) {
        behavior.on_discard_choice(state, source_id, discarded, registry);
    }
}

/// Whether tapping something for mana now could matter to a player with
/// nothing to spend the mana on, who is passed for otherwise (CR 117.1d: "a
/// player may activate a mana ability whenever they have priority").
///
/// A creature that must attack is spared the attack if it is tapped (508.1d):
/// an Avacyn's Pilgrim under Curse of the Nightly Hunt. The beginning of
/// combat is the last time they can, and the one time they are asked for it.
///
/// And a source the other player's spell or ability on top of the stack
/// targets may be gone or tapped once that has resolved, and with it the
/// mana for a card its player draws later in the step: a Pilgrim that is
/// about to be destroyed, a land under Ghost Quarter.
pub(crate) fn a_mana_tap_would_matter(
    state: &GameState,
    player: PlayerId,
    offered: &[Action],
    registry: &CardRegistry,
) -> bool {
    use crate::actions::Target;
    use crate::state::StackEntry;
    let aimed_at: &[Target] = match state.stack.last() {
        Some(StackEntry::Spell(id)) => state.get_object(*id).filter(|o| o.controller != player).map_or(&[], |o| o.targets.as_slice()),
        Some(StackEntry::Trigger(t)) if t.controller() != player => t.chosen_targets(),
        Some(StackEntry::Ability { activator, targets, .. }) if *activator != player => targets,
        _ => &[],
    };
    let before_an_attack = state.step == Step::BeginCombat && state.active_player == player;
    offered.iter().any(|a| matches!(a, Action::ActivateManaAbility { object_id, .. }
        if aimed_at.contains(&Target::Object(*object_id))
            || before_an_attack && state.must_attack(*object_id, registry)
                && crate::combat::eligible_attackers(state, player, registry).contains(object_id)))
}

/// Check if a player could cast any spell if they tapped all available mana sources.
/// Used by the auto-pass check to avoid skipping turns where mana abilities are
/// the only listed actions but the player has castable spells.
pub(crate) fn has_castable_with_potential_mana(
    state: &GameState,
    player: PlayerId,
    registry: &CardRegistry,
) -> bool {
    // What the player could produce: the pool plus the sources the auto-tap
    // planner would see. `mana::within_reach` counts each source once, for
    // one ability, net of a filter's own cost (issue #617).
    let pool = &state.get_player(player).mana_pool;
    let sources = gather_mana_sources(state, player, registry);

    // Check if any spell in hand could be cast with this potential mana.
    // For instant-speed spells, only count them as meaningful when something
    // interesting is happening (stack items, active combat). This prevents
    // prompting at every step just because the player has an instant + mana.
    let is_sorcery_speed = state.step.is_main_phase()
        && state.stack.is_empty()
        && state.active_player == player;
    let stack_has_items = !state.stack.is_empty();
    // Instants are relevant during Declare Attackers / Declare Blockers
    // (key combat trick windows), but not during Combat Damage / End Combat.
    let in_key_combat_step = state.combat.as_ref()
        .is_some_and(|c| !c.attackers.is_empty())
        && matches!(state.step, Step::DeclareAttackers | Step::DeclareBlockers);
    let instants_relevant = stack_has_items || in_key_combat_step;

    for obj in state.objects_in_zone(Zone::Hand, player) {
        if let Some(behavior) = registry.get(obj.card_id) {
            let data = behavior.card_data();
            // Check timing — for instants, only consider them when the stack
            // has items (responding to something). Otherwise auto-pass.
            let is_instant = data.card_types.contains(&CardType::Instant);
            let has_flash = data.keywords.contains(&Keyword::Flash);
            let can_cast_timing = if is_instant || has_flash {
                // Instants can be cast at sorcery speed too (main phase, empty stack).
                instants_relevant || is_sorcery_speed
            } else if data.card_types.contains(&CardType::Sorcery)
                || data.card_types.contains(&CardType::Creature)
                || data.card_types.contains(&CardType::Enchantment)
                || data.card_types.contains(&CardType::Artifact)
            {
                is_sorcery_speed
            } else {
                false
            };
            if !can_cast_timing { continue; }

            // Check if potential mana could pay the cost. No mana pays an
            // unpayable one, which is what having no mana cost is (CR 118.6).
            if !data.cost.as_ref().is_some_and(|cost| mana::within_reach(cost, pool, &sources)) {
                continue;
            }

            // Check if the spell has valid targets (or needs none).
            let target_req = behavior.target_requirement();
            let chosen_in = crate::engine::targeting::as_targets_are_chosen(state, obj.id, &target_req);
            let cast_actions = generate_cast_actions_with_targets(
                &chosen_in, player, obj.id, &target_req, behavior, registry,
            );
            if !cast_actions.is_empty() {
                return true;
            }
        }
    }

    // Activated abilities are NOT re-derived here. This used to ask only
    // "is the mana cost affordable out of every source I control?", which is
    // a laxer question than the one `legal_actions` asks and disagreed with
    // it constantly: it counted an ability that is sorcery-speed-only outside
    // a main phase, one with no legal target (an Equipment's equip with no
    // creature to equip), one Stony Silence forbids, one on a
    // summoning-sick creature, and one whose cost can only be paid by
    // counting the source's own mana ability — which the payment then has to
    // tap. Any Equipment on the battlefield stopped both seats at every
    // priority window for the rest of the game (issue #269).
    //
    // `legal::abilities::activated` already answers it properly, autotap
    // included, so an ability that really is activatable appears in
    // `legal.actions` and the caller counts it there.
    false
}
