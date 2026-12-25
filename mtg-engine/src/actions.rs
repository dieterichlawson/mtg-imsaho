use serde::{Serialize, Deserialize};

use crate::ids::{ObjectId, PlayerId};

/// A target for a spell or ability.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Target {
    /// Target a permanent or creature on the stack.
    Object(ObjectId),
    /// Target a player.
    Player(PlayerId),
    /// A target that was legal when the spell or ability was put on the stack
    /// and is not legal any more (CR 608.2b).
    ///
    /// The engine substitutes this at resolution so a multi-target card keeps
    /// its target *positions* — "targets[0] is the land, targets[1] is the
    /// creature" stays true — while the illegal one simply fails to match
    /// `Target::Object(..)` and is skipped. A card whose ruling is
    /// all-or-nothing (Prey Upon) gets that for free, because its
    /// `(Target::Object(a), Target::Object(b))` pattern no longer matches.
    ///
    /// This never appears in a target list a player chooses from.
    Illegal,
}

/// An action a player can take.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Action {
    /// Pass priority to the next player.
    PassPriority,

    /// Play a land from hand (special action, doesn't use the stack).
    PlayLand { object_id: ObjectId },

    /// Cast a spell (puts it on the stack).
    /// For targeted spells, targets must be chosen at cast time.
    /// If the spell has an additional cost (e.g. sacrifice a creature), `sacrifice` holds the chosen creature.
    /// `exile_count` is used for "exile X cards from graveyard" costs (Harvest Pyre).
    /// `exile_ids` holds the specific graveyard cards chosen to exile (populated by `legal_actions` for `ExileXFromGraveyard`).
    ///   When non-empty, these exact cards are exiled; `exile_count` is derived from the length.
    ///   When empty and `exile_count` is set, the engine falls back to auto-selecting the first N cards (legacy behavior).
    /// `alternative_cost` is an optional alternative mana cost (e.g. Rooftop Storm's {0}).
    /// When set, this cost is used instead of the normal mana cost.
    CastSpell { object_id: ObjectId, targets: Vec<Target>, sacrifice: Option<ObjectId>, exile_count: Option<u32>, exile_ids: Vec<ObjectId>, alternative_cost: Option<crate::types::ManaCost>, tap_plan: Vec<(ObjectId, usize)> },

    /// Activate a mana ability (doesn't use the stack, player retains priority).
    ActivateManaAbility { object_id: ObjectId, ability_index: usize },

    /// Activate a non-mana ability (doesn't use the stack for now, player retains priority).
    /// `tap_plan` lists mana sources to tap before paying the ability's mana cost,
    /// computed by `legal_actions` via the same auto-tap logic spell casting uses.
    /// Empty for free abilities or abilities whose cost is already in the mana pool.
    /// `sacrifice` is the creature the player chose to sacrifice when paying the
    /// `Sacrifice a creature` cost. `None` for abilities without that cost.
    /// `legal_actions` enumerates one `ActivateAbility` per (target, sacrifice) combo
    /// so the player picks both up front, mirroring how `CastSpell` handles it.
    ActivateAbility {
        object_id: ObjectId,
        ability_index: usize,
        targets: Vec<Target>,
        tap_plan: Vec<(ObjectId, usize)>,
        sacrifice: Option<ObjectId>,
        /// For X-cost abilities, the chosen X value. When Some, the apply path
        /// uses this instead of computing X from remaining mana in the pool.
        x_value: Option<u32>,
        /// Disambiguates which behavior contributed this ability. `None` means
        /// the object's native card (or Evil Twin override). `Some(cid)` means
        /// the ability is granted by an attached aura whose card is `cid`.
        /// Required to disambiguate when an aura grants an ability with the
        /// same `ability_index` as a native ability.
        source_card_id: Option<crate::ids::CardId>,
    },

    /// Activate a planeswalker loyalty ability.
    ActivateLoyaltyAbility { object_id: ObjectId, ability_index: usize, targets: Vec<Target> },

    /// Declare which creatures are attacking and who they're attacking.
    /// `planeswalker_attacks` names attackers sent at a planeswalker instead
    /// of at the player: (attacker, planeswalker). Such an attacker appears
    /// ONLY here, not in `attackers` — the engine works out the defending
    /// player (the planeswalker's controller, CR 508.1a).
    DeclareAttackers {
        attackers: Vec<(ObjectId, PlayerId)>,
        #[serde(default)]
        planeswalker_attacks: Vec<(ObjectId, ObjectId)>,
    },

    /// Declare which creatures are blocking and what they're blocking.
    DeclareBlockers { assignments: Vec<(ObjectId, ObjectId)> },

    /// Discard cards to reach hand size limit.
    DiscardCards { cards: Vec<ObjectId> },

    /// London mulligan: keep the current opening hand.
    MulliganKeep,

    /// London mulligan: shuffle hand back and draw seven again.
    /// Offered until the seventh, which leads to an opening hand of no cards
    /// (CR 103.5).
    MulliganMull,

    /// Put the chosen cards from hand on the bottom of the library in
    /// the order given: each goes under the one before, so the last named is
    /// the bottom-most card.
    /// Used after London mulligans are resolved: the player must bottom
    /// one card per mulligan taken.
    BottomCards { cards: Vec<ObjectId> },

    /// Concede the game: the player being asked does.
    Concede,

    /// This player concedes, whoever is being asked something: "A player can
    /// concede the game at any time" (CR 104.3a), the one who is asked
    /// nothing while the other decides among them.
    ///
    /// The word of whoever runs the game, who heard it of that player: taken
    /// at every decision and at every pass a watched loop shows, never
    /// offered by `legal_actions`, and refused by every seat that takes
    /// answers from outside, whose [`Action::Concede`] is its own.
    PlayerConcedes { player: PlayerId },

    /// The harness ends the game against the seat to act because that seat
    /// stopped answering: its backend gave up, or the watchdog saw it make
    /// no progress. The seat loses as by a concede (CR 104.3a), but it did
    /// not choose to: recorded as `Concede`, the game-over line and the
    /// result said "p0 conceded" while the runner's own warning said the
    /// seat forfeited (#742).
    ///
    /// Never offered by `legal_actions`; a player answering it is refused by
    /// every seat that takes answers from outside.
    Forfeit,

    /// Respond to a mid-resolution choice.
    ResolveChoice { choice: ResolvedChoice },

    /// Stop the game loop without playing: the PROCESS is finishing, not the
    /// game. A hot reload, or a runner giving up on a game that has run past
    /// its action budget.
    ///
    /// Not a game action, so it is never offered by `legal_actions`, changes
    /// no state, decides no winner and writes no log line. It used to be
    /// spelled `Concede`, which the engine dutifully recorded — so asking for
    /// a rebuild wrote "p0 conceded" permanently into the run's `--log`,
    /// followed by a fresh GAME_START and a replay of the same game, and
    /// anyone reading that log concluded a seat had quit (issue #233).
    AbandonGame,
}

/// A player's response to a mid-resolution choice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ResolvedChoice {
    /// Pay or don't pay (Frightful Delusion).
    PayDecision(bool),
    /// Yes or no for "you may" abilities (Cloistered Youth transform, etc.).
    YesNoDecision(bool),
    /// Choose a target, or None if optional and declined.
    ChosenTarget(Option<Target>),
    /// Choose a card from a revealed set.
    ChosenCard(ObjectId),
    /// Choose an option by index from a numbered list.
    /// The label is a human-readable name for the option
    /// (e.g. "Creature" for a card type choice).
    ChosenIndex(usize, String),
    /// Put every offered option in order, in one answer: the indices of
    /// the prompt's options, each exactly once, first to last.
    ///
    /// For `ChooseTriggerOrder` (CR 603.3b) the first listed trigger goes
    /// on the stack first and so resolves last. The prompt also still takes
    /// a `ChosenIndex` naming the next one alone, and re-asks for the rest:
    /// the shape a player picking from the flat action list uses. One
    /// ordering is one decision (issue #325): a seat with twelve triggers
    /// should not have to answer twelve prompts, and the log should record
    /// the order as the one thing it was.
    ChosenOrder(Vec<usize>),

    /// Choose a subset of objects (e.g., pile division — chosen objects form pile 1, rest form pile 2).
    ChosenSubset(Vec<ObjectId>),
    /// Funding choices for an X-cost spell or ability. Contains the player's
    /// pool drain + tap allocations; the engine derives X from the sum.
    XFunding(crate::funding::FundingResponse),
    /// Chosen set of graveyard cards to exile as an additional cost.
    /// Used by `ChooseExileFromGraveyard` prompts on spells with
    /// `ExileXFromGraveyard` (Harvest Pyre — variable count) or
    /// `ExileCreaturesFromGraveyard(n)` (Stitched Drake / Skaab
    /// Ruinator / etc. — fixed count).
    ChosenExileSet(Vec<ObjectId>),
    /// The targets chosen for an "up to N" slot (CR 601.2c), answering
    /// `ChooseTargetSet`.
    ChosenTargetSet(Vec<Target>),
    /// The objects chosen at a `ChooseObjectSet` prompt.
    ChosenObjectSet(Vec<crate::ids::ObjectId>),
    /// Cancel the cast in progress: the human's escape at the exile-cost
    /// prompt (issue #262), and how a seat answers a fixed-count
    /// exile-choice prompt it cannot satisfy. The engine rolls back: the
    /// spell stays in its origin zone, no mana tapped, no cards exiled.
    ///
    /// Honoured only at a cast-time prompt, where `pending_spell_cast` is
    /// set. At an ability's funding prompt — whose activation costs are
    /// already paid — or any other choice, it is refused like any answer of
    /// the wrong shape, and the question stands.
    CancelCast,
}

/// Prompt returned by `legal_actions` for combat.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CombatPrompt {
    /// Choose a subset of these creatures to attack with.
    ChooseAttackers {
        eligible: Vec<ObjectId>,
        /// Creatures that must attack this combat (e.g., Furor of the Bitten).
        must_attack: Vec<ObjectId>,
        defending_player: PlayerId,
        /// Planeswalkers the defending player controls — each may be attacked
        /// instead of the player (CR 508.1a).
        #[serde(default)]
        defending_planeswalkers: Vec<ObjectId>,
    },
    /// Choose blocking assignments.
    ChooseBlockers {
        eligible_blockers: Vec<ObjectId>,
        attackers: Vec<ObjectId>,
        /// For each blocker, the set of attackers it can legally block.
        /// Accounts for flying/reach, intimidate, protection, `CanOnlyBeBlockedBy`, etc.
        legal_blocks: std::collections::HashMap<ObjectId, Vec<ObjectId>>,
        /// Attackers that can't be blocked by fewer than N creatures
        /// (menace, `MinimumBlockers` effects — CR 509.1b), so the players
        /// can refuse an under-minimum declaration up front instead of the
        /// engine silently discarding it (issue #72). Only attackers with a
        /// requirement above 1 appear.
        #[serde(default)]
        min_blockers: std::collections::HashMap<ObjectId, u32>,
    },
}

impl CombatPrompt {
    /// Whether `action` is a declaration the rules allow of what this
    /// prompt asks: "If at any point during the declaration of attackers,
    /// the active player is unable to comply with any of the steps listed
    /// below, the declaration is illegal; the game returns to the moment
    /// before the declaration" (CR 508.1, and 509.1 of blockers). An
    /// attack names creatures that may attack, each at the defending
    /// player or one planeswalker of theirs (508.1a-c), and among them
    /// every one that must (508.1d). A block names creatures each blocking
    /// one attacker it may block (509.1a), and as many of an attacker as
    /// it takes to block it (509.1b, menace).
    ///
    /// The same pair named twice is the one attack, or the one block
    /// (issues #50, #108).
    #[must_use]
    pub fn accepts(&self, action: &Action) -> bool {
        match (self, action) {
            (CombatPrompt::ChooseAttackers { eligible, must_attack, defending_player, defending_planeswalkers },
             Action::DeclareAttackers { attackers, planeswalker_attacks }) => {
                let at_player = |id: ObjectId| attackers.iter().any(|&(a, _)| a == id);
                let at_walker = |id: ObjectId| planeswalker_attacks.iter().any(|&(a, _)| a == id);
                attackers.iter().all(|(a, player)| eligible.contains(a) && player == defending_player)
                    && planeswalker_attacks.iter().all(|&(a, walker)| eligible.contains(&a)
                        && defending_planeswalkers.contains(&walker)
                        && !at_player(a)
                        && planeswalker_attacks.iter().all(|&(b, other)| b != a || other == walker))
                    && must_attack.iter().all(|&id| at_player(id) || at_walker(id))
            }
            (CombatPrompt::ChooseBlockers { attackers, legal_blocks, min_blockers, .. },
             Action::DeclareBlockers { assignments }) => {
                let blocking = |attacker: ObjectId| {
                    let mut blockers: Vec<ObjectId> = Vec::with_capacity(assignments.len());
                    for &(b, a) in assignments {
                        if a == attacker && !blockers.contains(&b) {
                            blockers.push(b);
                        }
                    }
                    blockers.len() as u32
                };
                assignments.iter().all(|&(b, a)| legal_blocks.get(&b).is_some_and(|l| l.contains(&a))
                        && assignments.iter().all(|&(c, other)| c != b || other == a))
                    && attackers.iter().all(|&a| {
                        let n = blocking(a);
                        n == 0 || min_blockers.get(&a).is_none_or(|&min| n >= min)
                    })
            }
            _ => false,
        }
    }
}

/// What a `SetPrompt` is asking for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SetPromptKind {
    /// CR 103.4: the cards put on the bottom after mulligans.
    BottomAfterMulligan,
    /// CR 514.1: the cards discarded down to hand size in the cleanup step.
    DiscardToHandSize,
}

/// A choice of a SET of objects out of a list, offered as the list and the
/// size, not as one action per subset.
///
/// Enumerating the subsets is exponential in the hand and unreadable at any
/// size: "bottom 3 of 7" is 35 rows of `Bottom A, B, C`, which a player has
/// to read as a combination lock to find the three cards they meant. The
/// engine offers the cards and the count; a player marks the ones they
/// want and answers with the action it already answers with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetPrompt {
    pub kind: SetPromptKind,
    /// The player being asked.
    pub player: crate::ids::PlayerId,
    /// The objects that may be chosen, in the order they should be shown.
    pub options: Vec<ObjectId>,
    /// How many must be chosen, at least and at most. Equal for both of
    /// today's uses; a range is what "up to N" will need.
    pub min: usize,
    pub max: usize,
}

impl SetPrompt {
    /// The action that answers this prompt with `cards`.
    #[must_use]
    pub fn answer(&self, cards: Vec<ObjectId>) -> Action {
        match self.kind {
            SetPromptKind::BottomAfterMulligan => Action::BottomCards { cards },
            SetPromptKind::DiscardToHandSize => Action::DiscardCards { cards },
        }
    }

    /// Whether `cards` is a legal answer: the right number, all from the
    /// list, none of them twice.
    #[must_use]
    pub fn accepts(&self, cards: &[ObjectId]) -> bool {
        cards.len() >= self.min && cards.len() <= self.max
            && cards.iter().all(|c| self.options.contains(c))
            && !cards.iter().enumerate().any(|(i, c)| cards[..i].contains(c))
    }
}

/// A spell that can be cast, with its valid target options.
/// Used by player implementations to present a collapsed casting UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CastableSpell {
    pub object_id: ObjectId,
    pub name: String,
    pub is_flashback: bool,
    pub target_spec: CastTargetSpec,
    /// Pre-computed mana sources to tap when casting this spell.
    pub tap_plan: Vec<(ObjectId, usize)>,
    /// For spells with an "exile X cards from your graveyard" additional
    /// cost (Harvest Pyre), the maximum X the caster can pay right now —
    /// i.e. the number of exilable cards in their graveyard. `None` for
    /// spells without this cost. Player implementations use this to
    /// display the effective X (and resulting damage) in the action
    /// label and to fill in `exile_count` / `exile_ids` when casting.
    pub exile_x_from_gy_max: Option<u32>,
    /// Creatures eligible to sacrifice as an additional cost (Altar's Reap,
    /// Infernal Plunge). Empty if the spell has no sacrifice cost.
    /// Player implementations should prompt the agent to choose one.
    pub sacrifice_options: Vec<ObjectId>,
    /// Human-readable summary of additional costs beyond mana (e.g.
    /// "exile a creature from GY", "sacrifice a creature"). `None`
    /// when the spell has no additional cost.
    pub additional_cost_label: Option<String>,
    /// The alternative cost this entry casts with (CR 118.9), when it does —
    /// Rooftop Storm's "without paying its mana cost", or flashback's cost.
    /// When both the normal and an alternative cost are payable the engine
    /// emits one CastableSpell per way to cast, so the CR 601.2b choice
    /// reaches the player instead of being collapsed away (issue #128).
    /// Player implementations must carry this into the CastSpell they build.
    pub alternative_cost: Option<crate::types::ManaCost>,
    /// Cast from the owner's graveyard under the card's own permission
    /// ("You may cast this card from your graveyard", CR 601.3a) — Skaab
    /// Ruinator. That is permission to cast from another zone, NOT an
    /// alternative cost: the mana cost is the printed one. A flashback cast
    /// is also from the graveyard but says so through `is_flashback`, which
    /// has its own verb.
    pub from_graveyard: bool,
}

/// An activated ability that can be activated, with its valid target options.
/// Used by player implementations to present a collapsed ability UI.
///
/// `option_combos` is the canonical list of (target, sacrifice) combinations the
/// player can pick from. Each entry corresponds to exactly one underlying
/// `Action::ActivateAbility` in the legal action list. `target_options` is kept
/// for backwards compatibility with simple targeted abilities (no sacrifice
/// cost) — for those, `target_options` is the list of legal targets and each
/// `option_combos` entry is `(vec![target], None)`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivatableAbility {
    pub object_id: ObjectId,
    pub ability_index: usize,
    /// Disambiguates aura-granted abilities from native ones. See
    /// [`Action::ActivateAbility::source_card_id`].
    pub source_card_id: Option<crate::ids::CardId>,
    pub name: String,
    pub description: String,
    pub target_options: Vec<Target>,
    /// Pre-computed mana sources to tap when paying this ability's cost.
    /// Empty if the cost is already in the mana pool, or if the ability has no mana cost.
    pub tap_plan: Vec<(ObjectId, usize)>,
    /// All player-chooseable (targets, sacrifice) combinations for this ability.
    /// One entry per legal `Action::ActivateAbility` for this (`object_id`, `ability_index`).
    /// For abilities with no sacrifice cost the sacrifice is None; for untargeted
    /// abilities the targets vector is empty.
    pub option_combos: Vec<ActivatableAbilityOption>,
    /// "Activate only as a sorcery" (CR 602.5d), as the engine enforces it.
    /// A seat used to guess this from `description`, which Brain Weevil's
    /// ("Sacrifice: Target player discards two cards") does not say (#751).
    #[serde(default)]
    pub sorcery_speed: bool,
}

/// One concrete (target, sacrifice) choice for an activated ability.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActivatableAbilityOption {
    pub targets: Vec<Target>,
    pub sacrifice: Option<ObjectId>,
}

/// Describes how targets should be chosen for a castable spell.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum CastTargetSpec {
    /// No targets needed. Cast directly.
    NoTargets,
    /// Choose exactly one target from this list.
    SingleTarget(Vec<Target>),
    /// Choose two target instances: one from `first`, then `second_min..=second_max`
    /// from the list in `second` at the same index as the chosen first target.
    /// The second slot's legal candidates can depend on the first choice
    /// ("target player shuffles ... cards from THEIR graveyard"), so each
    /// first option carries its own pre-narrowed second-slot list.
    TwoTargets {
        first: Vec<Target>,
        /// Parallel to `first`: the legal second-slot options once that
        /// first target is chosen.
        second: Vec<Vec<Target>>,
        /// 0 when the second slot is "up to N" (choosing none is legal), else 1.
        second_min: usize,
        second_max: usize,
    },
    /// The cast itself asks: submit it with no targets and answer the
    /// `ChooseTargetSet` prompt it raises (CR 601.2c).
    ///
    /// This is every slot whose answer is not one target picked from one
    /// list — an "up to N" set, a pair of single slots asked one at a time,
    /// a modal whose modes differ only in how many targets they take. Each
    /// was once enumerated as one cast per way of filling it, which is the
    /// menu that grows as `C(n, k)`, `|a| x |b|`, or `n + C(n, 2)`.
    ///
    /// A client that builds its own `CastSpell` has nothing to choose here:
    /// it submits the cast bare and waits to be asked.
    ChosenAtCast,
}

impl std::fmt::Display for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Action::PassPriority => write!(f, "Pass priority"),
            Action::AbandonGame => write!(f, "Abandon game (harness)"),
            Action::PlayLand { object_id } => write!(f, "Play land {object_id}"),
            Action::CastSpell { object_id, targets, sacrifice, alternative_cost, .. } => {
                let alt_prefix = if alternative_cost.is_some() { "Cast spell (alt cost) " } else { "Cast spell " };
                if targets.is_empty() && sacrifice.is_none() {
                    write!(f, "{alt_prefix}{object_id}")
                } else if let Some(sac) = sacrifice {
                    write!(f, "{alt_prefix}{object_id} (sacrifice {sac}) targeting {targets:?}")
                } else {
                    write!(f, "{alt_prefix}{object_id} targeting {targets:?}")
                }
            }
            Action::ActivateManaAbility { object_id, ability_index } =>
                write!(f, "Activate mana ability {ability_index} on {object_id}"),
            Action::ActivateAbility { object_id, ability_index, targets, sacrifice, .. } => {
                let sac_str = match sacrifice {
                    Some(id) => format!(" (sacrificing {id})"),
                    None => String::new(),
                };
                if targets.is_empty() {
                    write!(f, "Activate ability {ability_index} on {object_id}{sac_str}")
                } else {
                    write!(f, "Activate ability {ability_index} on {object_id} targeting {targets:?}{sac_str}")
                }
            }
            Action::DeclareAttackers { attackers, planeswalker_attacks } =>
                write!(f, "Declare {} attackers", attackers.len() + planeswalker_attacks.len()),
            Action::DeclareBlockers { assignments } =>
                write!(f, "Declare {} blockers", assignments.len()),
            Action::DiscardCards { cards } =>
                write!(f, "Discard {} card{}", cards.len(),
                    if cards.len() == 1 { "" } else { "s" }),
            Action::MulliganKeep => write!(f, "Keep opening hand"),
            Action::MulliganMull => write!(f, "Mulligan"),
            Action::BottomCards { cards } =>
                write!(f, "Bottom {} card(s)", cards.len()),
            Action::Forfeit => write!(f, "Forfeit (harness: the seat stopped answering)"),
            Action::Concede => write!(f, "Concede"),
            Action::PlayerConcedes { player } => write!(f, "p{} concedes", player.0),
            Action::ActivateLoyaltyAbility { object_id, ability_index, .. } =>
                write!(f, "Activate loyalty ability {ability_index} on {object_id}"),
            Action::ResolveChoice { choice } => write!(f, "Choice: {choice:?}"),
        }
    }
}
