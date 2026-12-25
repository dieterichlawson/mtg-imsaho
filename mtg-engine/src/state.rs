use serde::{Serialize, Deserialize};

use crate::ids::{ObjectId, PlayerId, CardId};
use crate::types::{Zone, Step, ManaPool, ContinuousEffect};

/// An entry on the stack — a spell, triggered ability, or activated ability.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[repr(u8)] // a tag of its own, for the proofs: scripts/precise-enums.py says why
pub enum StackEntry {
    /// A spell (instant, sorcery, creature, etc.) on the stack.
    Spell(ObjectId),
    /// A triggered ability on the stack. Resolves by calling the card behavior.
    Trigger(crate::triggers::PendingTrigger),
    /// An activated ability on the stack (CR 602.2a).
    Ability {
        source_id: ObjectId,
        ability_index: usize,
        behavior_card_id: CardId,
        targets: Vec<crate::actions::Target>,
        activator: PlayerId,
        x_value: Option<u32>,
        /// What the ability asks of its target, captured when it went on the
        /// stack (CR 601.2c).
        ///
        /// CR 608.2b re-checks a target against the same requirement that
        /// offered it, and for an ability that requirement cannot be looked up
        /// again on resolution: paying a `SacrificeThis` cost has already
        /// removed the source, and with it the ability list. Before this rode
        /// on the entry, the ability arm re-checked only hexproof and
        /// protection plus whatever the card restated in its own
        /// `is_valid_target` — so an ability whose card restated nothing
        /// resolved against a target that had stopped satisfying it.
        target_requirement: Option<crate::cards::TargetRequirement>,
        /// Each of `targets`' objects' `zone_change_count` as the ability was
        /// put on the stack (CR 400.7, 608.2b), as for a spell.
        #[serde(default)]
        target_zone_changes: Vec<u32>,
        /// The permanent sacrificed to pay this ability's cost, if any: a
        /// creature, the source itself, or the Blazing Torch that gave the
        /// ability, which is what deals its damage (CR 201.5a).
        ///
        /// Disciple of Griselbrand's "you gain life equal to the sacrificed
        /// creature's toughness" needs to know *which* creature that was, and
        /// the cost is paid at activation (CR 601.2h) while the ability
        /// resolves later. It used to scan back for the most recent
        /// `CreatureDied` event, which is whatever died last — including
        /// something the opponent killed in the priority window in between.
        sacrificed: Option<ObjectId>,
        /// The sacrificed creature's toughness as it last existed on the
        /// battlefield (CR 608.2h), captured when the cost was paid. The
        /// events log used to be scanned for it at resolution, but
        /// `submit_action` clears events per action, and the resolving pass
        /// is a later action than the activation — the scan found nothing
        /// and Disciple of Griselbrand gained 0 life in any real game
        /// (issue #141).
        #[serde(default)]
        sacrificed_toughness: Option<i32>,
        /// True for a planeswalker loyalty ability (CR 606.5): it resolves
        /// through `on_loyalty_ability` rather than
        /// `resolve_activated_ability`. Loyalty abilities used to resolve on
        /// the spot at activation, which meant Liliana's -6 built its pile of
        /// "all permanents target player controls" while Liliana — about to
        /// die to the loyalty cost she just paid — was still on the
        /// battlefield, and the pile prompt offered a permanent that no
        /// longer existed by the time anyone could answer it.
        #[serde(default)]
        loyalty: bool,
        /// The source's transform count as this went on the stack (CR
        /// 701.28f); stamped by [`GameState::put_on_stack`]. `None` on an
        /// entry made before it was recorded, which is not checked.
        #[serde(default)]
        source_transforms: Option<u32>,
        /// The source's `zone_change_count` as this went on the stack (CR
        /// 400.7); stamped by [`GameState::put_on_stack`]. A source that has
        /// changed zones since is a new object the ability does not act on
        /// ([`GameState::is_new_object`]). `None` on an entry made before it
        /// was recorded, which is not checked.
        #[serde(default)]
        source_zone_changes: Option<u32>,
        /// The source's name as this went on the stack; stamped by
        /// [`GameState::put_on_stack`]. CR 113.7a: the ability exists
        /// independently of its source, so it is named after the object that
        /// activated it, not after whatever that card is now. Garruk, the
        /// Veil-Cursed killed by his own loyalty cost is a card in the
        /// graveyard showing its front face, and the ability was named
        /// "Garruk Relentless ability" on the stack, in the RESPOND TO
        /// heading, in its search prompt and in the log (#980). `None` on an
        /// entry from before it was recorded, which falls back to the source.
        #[serde(default)]
        source_name: Option<String>,
        /// Whether the player who activated this has lost control of its
        /// source since, whether or not they have it back; set by
        /// [`GameState::change_control`]. What lasts "for as long as you
        /// control" the source does not begin then (CR 611.2b,
        /// [`GameState::has_lost_the_source`]).
        #[serde(default)]
        source_lost: bool,
    },
}

impl StackEntry {
    /// Get the `ObjectId` if this is a spell.
    #[must_use]
    pub fn as_spell(&self) -> Option<ObjectId> {
        match self {
            StackEntry::Spell(id) => Some(*id),
            StackEntry::Trigger(_) | StackEntry::Ability { .. } => None,
        }
    }

    /// Get the trigger if this is a triggered ability.
    #[must_use]
    pub fn as_trigger(&self) -> Option<&crate::triggers::PendingTrigger> {
        match self {
            StackEntry::Trigger(t) => Some(t),
            StackEntry::Spell(_) | StackEntry::Ability { .. } => None,
        }
    }
}

/// A delayed triggered ability that exiles what one effect created at end of
/// combat (CR 603.7), waiting for it. Stored on `GameState` until the end of
/// combat step begins, when it triggers, once (603.7b), and is a
/// `TriggerEvent::DelayedTokenExile` on the stack.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EndOfCombatExileEntry {
    /// Every token the effect created: "that token" is each of them, where
    /// Parallel Lives had it create more than the one it says (Geist of Saint
    /// Traft's ruling: "both are exiled at end of combat"). There was an entry
    /// for each, and so an ability for each, with a round of priority between
    /// two of them.
    #[serde(alias = "target_id", deserialize_with = "tokens_from_save")]
    pub tokens: Vec<ObjectId>,
    /// The permanent whose ability created the delayed trigger. It may be gone
    /// by end of combat — the delayed ability fires anyway (CR 603.7d) — but
    /// the trigger still names it as its source on the stack.
    pub source_id: ObjectId,
    pub source_card_id: CardId,
    pub controller: PlayerId,
    pub description: String,
}

/// The tokens of a delayed exile, from a save: a list, or the one token a
/// save had while each had an ability of its own.
pub(crate) fn tokens_from_save<'de, D>(de: D) -> Result<Vec<ObjectId>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Tokens {
        One(ObjectId),
        All(Vec<ObjectId>),
    }
    Ok(match Tokens::deserialize(de)? {
        Tokens::One(token) => vec![token],
        Tokens::All(tokens) => tokens,
    })
}

/// Every object in the game, by id, in id order.
///
/// A vector in id order, which answers as a `BTreeMap` does and which the
/// proofs can follow: CBMC does not finish inserting one `GameObject` into a
/// `BTreeMap` (`crate::vec_map` says why). The engine asks it only for `get`,
/// `get_mut`, `insert`, `remove`, `values` and `values_mut`. It iterates in id
/// order, which the zone listings (`objects_in_zone` and the rest) rely on.
pub type ObjectMap = crate::vec_map::VecMap<ObjectId, GameObject>;

/// The counters on an object: one slot per kind (`crate::kind_map` says why
/// it is no `BTreeMap`). The engine asks it for `get`, `get_mut`, `insert`,
/// `remove`, `entry(..).or_insert(..)`, `clear` and iteration in counter order.
pub type CounterMap = crate::kind_map::KindMap<crate::types::CounterType>;

/// What a card keeps on its object (`GameObject::card_state`): a vector in
/// key order (`crate::vec_map` says why it is no `BTreeMap`: a proof follows
/// a B-tree's rebalancing, and Divine Reckoning's, clearing the ids it kept,
/// ran out of memory in it).
/// The engine asks it for `get`, `insert`, `remove`, `len`, `is_empty` and
/// `clear`.
pub type CardState = crate::vec_map::VecMap<String, ObjectId>;

/// A map from object ids, and a set of them, as the combat keeps its
/// attackers, blockers and the rest (`CombatState`): each a vector in id
/// order (`crate::vec_map` says why: every proof of a combat ran out of
/// memory in a B-tree's inserts and searches).
pub type IdMap<V> = crate::vec_map::VecMap<ObjectId, V>;
pub type IdSet = crate::vec_map::VecSet<ObjectId>;
/// The indices of the abilities an object has activated this turn, in
/// order, as [`IdSet`] (the proofs of an ability's costs and of the loyalty
/// abilities offered ran out of memory in its tree's inserts and lookups).
pub type IndexSet = crate::vec_map::VecSet<usize>;

/// The complete, immutable game state. Clone to produce new states.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameState {
    /// All game objects keyed by their unique ID.
    /// Ordered by id, not hashed: `HashMap`'s iteration order is seeded per
    /// process, so two identical seeded runs serialized the same game to
    /// byte-different saves and `cmp`/`sha256sum` could not confirm they
    /// matched (issue #199). Same reason `ManaPool` is ordered. Also
    /// makes every iteration over the objects deterministic rather than
    /// merely usually-consistent.
    #[serde(deserialize_with = "objects_from_save")]
    pub objects: ObjectMap,
    /// Monotonic counter for generating unique `ObjectIds`.
    pub next_object_id: u64,

    /// Every random decision the game makes, drawn from here.
    ///
    /// Coin flips (CR 705.2), "at random" choices (CR 701.9c), shuffling
    /// (CR 701.20a) and the opening roll all used to call `rand::thread_rng()`
    /// where they stood. That has two costs. A game was not a function of its
    /// inputs, so a bug seen once in a runner game could not be replayed. And
    /// nothing a card decided at random could be *tested*: Creepy Doll's
    /// "flip a coin, if you win destroy that creature" had a test that ran the
    /// hook fifty times and asserted that at least one run destroyed
    /// something, which is not the same claim.
    ///
    /// `GameState::new` starts from a fixed seed, so a state built in a test
    /// is reproducible by default. `setup_game` overwrites it from
    /// `GameConfig::rng_seed`, which a runner leaves as `None` to get a fresh
    /// game each time and sets to replay one.
    #[serde(default = "default_rng_seed")]
    pub rng_state: u64,

    /// Player states, indexed by PlayerId.0.
    pub players: Vec<PlayerState>,

    /// Turn structure.
    pub turn_number: u32,
    pub active_player: PlayerId,
    pub priority_player: Option<PlayerId>,
    pub step: Step,

    /// The stack. Last element is top of stack. Contains spells and triggered abilities.
    /// Entries go on through [`GameState::put_on_stack`].
    pub stack: Vec<StackEntry>,

    /// How many entries have been put on the stack this game. A trigger has
    /// no object id and an activated ability shows its source's, so two
    /// activations of one ability are identical entries; this count is what
    /// tells "the entry that was there" from "a new one just like it" (#750).
    #[serde(default)]
    pub stack_puts: u64,

    /// [`stack_puts`](Self::stack_puts) by the entry's controller, indexed
    /// by `PlayerId`: what tells a seat the opponent did something while
    /// the engine passed for it (#861).
    #[serde(default)]
    pub stack_puts_by: Vec<u64>,

    /// Combat state, present only during combat phase.
    pub combat: Option<CombatState>,

    /// Delayed end-of-combat exile triggers (CR 603.7) created by earlier effects,
    /// e.g. Geist of Saint Traft's "exile that token at end of combat". Drained
    /// into the stack when the end of combat step begins; fires independently of
    /// the source permanent's presence on the battlefield (CR 603.7d).
    pub end_of_combat_exiles: Vec<EndOfCombatExileEntry>,

    /// Whether the game is waiting for attackers/blockers declaration.
    pub awaiting_action: Option<AwaitingAction>,

    /// CR 510.5: when first/double strikers are in combat, the combat damage
    /// step happens twice. Set after the first-strike damage instance; tells
    /// `advance_step` to repeat `Step::CombatDamage` (with a full SBA /
    /// trigger / priority round in between) instead of moving to EndCombat.
    #[serde(default)]
    pub combat_damage_step_pending: bool,
    /// Which face the trigger currently resolving fired from, if any.
    ///
    /// A double-faced card's faces carry different abilities, so an
    /// intervening-if re-checked on resolution (CR 603.4) must test the
    /// condition of the face that triggered — the permanent may have flipped
    /// in between. Set by the trigger dispatcher around the card's hook and
    /// cleared afterwards; `None` outside a trigger resolution, which is how a
    /// trigger-time check knows to read the current face instead.
    #[serde(default, skip)]
    pub resolving_trigger_from_back_face: Option<bool>,

    /// The controller of the ability currently resolving: who activated an
    /// activated ability (CR 602.2a), and who controlled a triggered
    /// ability's source as it triggered (603.3a).
    ///
    /// An ability's controller is fixed when it is put on the stack and does
    /// not follow its source. Reading the source's `controller` at resolution
    /// instead handed the ability to whoever had stolen the source in
    /// response — the case Olivia Voldaren's ruling is about: "if you activate
    /// Olivia Voldaren's last ability, and before that ability resolves you
    /// lose control of Olivia Voldaren, the ability will resolve with no
    /// effect." A trigger's "you" was read the same way until it was set
    /// here too: a Sturmgeist taken in response drew for the taker.
    #[serde(default, skip)]
    pub resolving_ability_activator: Option<PlayerId>,

    /// The spell currently mid-resolution because it presented a player
    /// choice (`awaiting_action`). The ENGINE owns moving a resolved spell
    /// off the stack: `stack::resolve_spell` for spells that finish in one
    /// step, and `engine::finish_spell_resolution_if_idle` once the choice
    /// chain completes. Card code must never call `move_spell_after_resolve`
    /// from a pending-effect handler.
    #[serde(default)]
    pub resolving_spell: Option<ObjectId>,

    /// The triggered or activated ability resolving now, as it stood on the
    /// stack, while it asks a question of its resolution (or ended the game
    /// part-way, CR 104.1) — `resolving_spell`'s counterpart for an ability.
    ///
    /// An ability leaves `state.stack` as it starts to resolve and is still
    /// on the stack until it finishes (CR 608.2n). Nothing recorded it, so
    /// the view had no entry for it: Mentor of the Meek's "pay {1} to draw a
    /// card?" was asked under an empty STACK pane and a seat with no stack
    /// section, after the events already said the ability resolved (#833).
    /// Set around the card's hook, kept while a choice it raised is pending,
    /// and cleared with `resolving_ability_activator` once the chain runs
    /// out. Read by the view, and for what the ability's source was as it
    /// went on (`is_new_object`, and CR 701.28f's transform count).
    #[serde(default)]
    pub resolving_ability: Option<StackEntry>,

    /// Game result, if the game is over.
    pub result: Option<GameResult>,

    /// The game as it stood the instant it ended (CR 104.1: "a game ends
    /// immediately when a player wins"), captured by `end_game`.
    ///
    /// A game can end in the middle of something: Laboratory Maniac ends it
    /// from inside a draw, and the spell or ability that asked for the draw
    /// is a card's `on_resolve` that simply carries on when `draw_cards`
    /// returns — Desperate Ravings discarded and Bloodgift Demon drained
    /// after "wins the game" (issue #622). Nothing a card writes can be
    /// trusted to check `is_game_over` after every step, so the engine does
    /// it at its entry points instead: `settle_game_end` puts this snapshot
    /// back, and whatever ran after the end is discarded — log lines, zone
    /// moves, life changes, RNG draws and prompts alike. Not saved: a game
    /// loaded from a file has already been settled.
    #[serde(skip)]
    pub final_state: Option<Box<GameState>>,

    /// Number of consecutive priority passes (resets on any non-pass action).
    pub consecutive_passes: u32,

    /// Whether this is the very first turn of the game (skip draw step).
    pub is_first_turn: bool,

    /// Events generated by the most recent action.
    pub events: Vec<crate::events::GameEvent>,

    /// Game log with levels. File gets everything, UI filters by level.
    pub game_log: Vec<LogEntry>,

    /// All temporary effects that expire at end of turn (cleanup step).
    #[serde(default)]
    pub until_end_of_turn: Vec<TemporaryEffect>,

    /// "Gain control of X for as long as ..." effects still in force.
    #[serde(default)]
    pub control_effects: Vec<ControlEffect>,

    /// Whether a creature has died this turn (for morbid).
    #[serde(default)]
    pub creature_died_this_turn: bool,

    /// Day/night state for werewolf transform tracking.
    #[serde(default)]
    pub day_night: Option<DayNight>,

    /// Number of spells cast this turn by each player (for werewolf transforms).
    #[serde(default)]
    pub num_spells_cast_this_turn: std::collections::BTreeMap<PlayerId, u32>,

    /// Spells cast last turn (saved at turn start for werewolf condition checking).
    #[serde(default)]
    pub num_spells_cast_last_turn: std::collections::BTreeMap<PlayerId, u32>,

    /// X value chosen for the most recently activated X-cost ability.
    /// Set by the engine before the ability goes on the stack; cards read this.
    #[serde(default)]
    pub last_activated_x_value: Option<u32>,
    /// The permanent sacrificed to pay the activated ability now resolving.
    /// Threaded exactly like `last_activated_x_value`: set when the ability is
    /// activated, carried on the stack entry, restored on resolution.
    pub last_activated_sacrifice: Option<ObjectId>,
    /// Its toughness as it last existed on the battlefield (CR 608.2h),
    /// captured at cost payment — see `StackEntry::Ability::sacrificed_toughness`.
    #[serde(default)]
    pub last_activated_sacrifice_toughness: Option<i32>,

    /// Context stashed between the `ActivateAbility` handler and the follow-up
    /// `ChooseXFunding` resolution for X-cost activated abilities. Unlike
    /// spells (whose targets/flashback flag are persisted on the stack object
    /// itself), activated abilities don't use the stack in this engine, so we
    /// need a side channel to remember what to fire once the player has
    /// funded X.
    #[serde(default)]
    pub pending_ability_effect: Option<PendingAbilityEffect>,

    /// Context stashed between a `CastSpell` action and the follow-up
    /// `ChooseXFunding` resolution for X-cost spells. See [`PendingSpellCast`].
    /// Populated when the `CastSpell` handler sets up the prompt; consumed
    /// when the prompt resolves so the engine can execute the full casting
    /// sequence atomically. While this is `Some`, the spell is NOT on the
    /// stack — it remains in its origin zone until funding completes.
    #[serde(default)]
    pub pending_spell_cast: Option<PendingSpellCast>,

    /// Index for trigger processing resumption after a resolution choice.
    #[serde(default)]
    pub trigger_event_index: usize,

    /// Where in `events` each state-based-action check began (CR 704.3:
    /// each check is one event, and the check is then repeated). A
    /// leaves-the-battlefield ability looks back only to the event its
    /// source left in (CR 603.10a), so trigger collection reads these to
    /// tell "left in the same check" from "left in an earlier one" (#1000).
    /// Cleared with `events`.
    #[serde(default)]
    pub sba_check_starts: Vec<usize>,

    /// Which of the legends of one name a player controls they have chosen
    /// to keep, in the state-based check now going on (CR 704.5j). The rest
    /// go to the graveyard with everything else that check does (704.3: "all
    /// applicable state-based actions simultaneously as a single event"),
    /// so the answers are held here until every such player has chosen.
    #[serde(default)]
    pub legends_kept: Vec<ObjectId>,

    /// The tokens that have ceased to exist (CR 111.7), each as it last
    /// existed. They are in no zone, and nothing that looks at the game
    /// finds them: this is last known information, for an ability on the
    /// stack whose source one was (CR 113.7a, 608.2h) and read through
    /// [`GameState::as_last_known`]. Emptied when no such ability is left.
    #[serde(default)]
    pub ceased_tokens: ObjectMap,

    /// What each permanent that has left the battlefield was as it left, for
    /// an ability on the stack whose source it was (CR 113.7a, 608.2h) and
    /// read through [`GameState::departed_source`]. Emptied with
    /// `ceased_tokens`.
    #[serde(default)]
    pub departed: Vec<Departed>,

    /// Set while an ability acts on each permanent that fits a description
    /// ([`GameState::for_each_of`]), and never between actions.
    #[serde(skip)]
    pub acting_by_description: bool,

    /// How many actions have been submitted to reach this state. Two
    /// consecutive decision points are one action apart exactly when this
    /// moved by one — the game loop may pass on a player's behalf in
    /// between, and `events` only ever holds the last action's events.
    #[serde(default)]
    pub submit_seq: u64,

    /// When set, the game loop routes the passes and empty attack
    /// declarations it would make on a player's behalf through the decision
    /// callback, so an observer sees every submitted action and every
    /// event buffer. A runtime setting, not part of the game.
    #[serde(skip)]
    pub observe_every_submit: bool,

    /// Pending triggered abilities waiting to resolve, in APNAP order.
    /// Active player's triggers at the front (bottom of "stack"),
    /// non-active player's at the back (top). Resolved LIFO from the back.
    #[serde(default)]
    pub pending_triggers: Vec<crate::triggers::PendingTrigger>,

    /// Permanents whose entry is waiting on an enters-as-a-copy choice
    /// (CR 614.12b). `move_object` puts an object here instead of moving it
    /// when its controller has not been asked yet; the engine drains the
    /// queue before any player receives priority, and each answer completes
    /// that object's move. A queue rather than a single slot because a batch
    /// entry (Grimoire of the Dead returning every creature card in every
    /// graveyard) can need several answers, and one `awaiting_action` cannot
    /// hold them all.
    #[serde(default)]
    pub pending_entry_choices: Vec<ObjectId>,

    /// The controller a deferred entry was requested under, held until the
    /// entry actually happens (Grimoire of the Dead and Moldgraf Monstrosity
    /// return creatures under *their* controller, Fiend Hunter under the
    /// exiled creature's owner). Writing it while the card is still in a
    /// graveyard would contradict CR 108.4, which gives a card off the
    /// battlefield its owner as its controller.
    ///
    /// An [`IdMap`]: a B-tree outside the proofs, a list in them, whose
    /// proof of the entry finished ran out of memory taking a tree of one
    /// entry apart.
    #[serde(default)]
    pub pending_entry_controllers: IdMap<PlayerId>,

    /// Cards one effect puts onto the battlefield at the same time, held
    /// together while any of them waits on its enters-as-a-copy choice
    /// (`put_onto_battlefield_together`). They enter as one event once the
    /// last answer is in, so a copy cannot be of a card entering beside it
    /// (CR 614.12b, 707: it copies what is on the battlefield as it enters),
    /// and nothing that cares what is there sees half the batch (#1064,
    /// #1065).
    #[serde(default)]
    pub pending_entry_batches: Vec<EntryBatch>,

    /// Tokens made and not yet on the battlefield, because what one of them
    /// enters as is still to be chosen (#1068). Each still to be answered
    /// for is in `pending_entry_choices`; those one effect made enter
    /// together, once the last of them is (`tokens_arrive`).
    #[serde(default)]
    pub arriving_tokens: Vec<ArrivingTokens>,

    /// Monotonic timestamp handed to each control-changing effect as it is
    /// created (CR 613.7a). Layer 2 applies them in timestamp order, so when
    /// one ends the permanent goes to whichever of the rest is latest — a
    /// question that cannot be answered from the order two separate lists
    /// happen to be in.
    #[serde(default)]
    pub next_effect_timestamp: u64,

    /// Layer 7b: effects that SET a permanent's power and/or toughness to a
    /// specific value (CR 613.4b) — Tree of Redemption's exchange. They apply
    /// on top of the printed (or characteristic-defining) values and never
    /// change them, which is what keeps the copy rules (CR 706.2) and zone
    /// changes (CR 400.7) honest without each reader having to remember a
    /// card that rewrites its own printed characteristics.
    #[serde(default)]
    pub set_pt_effects: Vec<SetPtEffect>,

    /// CR 603.3d: triggers collected but not yet pushed onto the stack
    /// because they need target selection (or are queued behind one that does).
    /// AP triggers must all be pushed before NAP triggers; within each bucket,
    /// pop from the front and push onto `state.stack` after target choice.
    #[serde(default)]
    pub pending_trigger_pushes_ap: Vec<crate::triggers::PendingTrigger>,
    #[serde(default)]
    pub pending_trigger_pushes_nap: Vec<crate::triggers::PendingTrigger>,

    /// Damage queued but not yet dealt (`damage::queue_damage`). Each entry
    /// is settled — every replacement and prevention effect that applies to
    /// it applied, the affected player choosing the order where it matters
    /// (CR 616.1) — before any of it is dealt. Empty whenever a player holds
    /// priority: the queue lives inside one action, or across the
    /// `ChooseDamageEffect` prompt that action raised.
    #[serde(default)]
    pub pending_damage: Vec<crate::damage::PendingDamage>,

    /// The players whose mulligan is under way (CR 103.5), each with how many
    /// of their new cards they still have to put on the bottom of their
    /// library, in turn order. Queued as they draw the new hand, asked for by
    /// `advance_mulligan_phase` before anyone declares again.
    #[serde(default)]
    pub pending_mulligan_bottoms: Vec<(PlayerId, usize)>,

    /// Position within the current London-mulligan round, indexed from
    /// the active player. Within a round each non-kept player makes one
    /// keep/mull decision in turn order. When `mulligan_round_position`
    /// reaches the player count, the round ends.
    #[serde(default)]
    pub mulligan_round_position: u8,

    /// The players who have declared in the current round that they will take
    /// a mulligan, in turn order. They take it together once every player has
    /// declared (CR 103.5), and another round follows.
    #[serde(default)]
    pub mulligans_declared: Vec<PlayerId>,

    /// CR 514.3a: a cleanup step in which state-based actions were performed
    /// gives players priority, and once they all pass another cleanup step
    /// follows — repeating until one passes without anything happening. Set
    /// by the cleanup turn-based action when it opens that priority window;
    /// consumed by `advance_step`, which re-enters `Step::Cleanup` instead of
    /// starting the next turn.
    #[serde(default)]
    pub cleanup_repeat: bool,
}

/// Log level for game log entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum LogLevel {
    /// Information only ONE player is entitled to see — a CR 701.18a "look
    /// at" (Delver's top card), or whether a fruitless library search had
    /// anything to find. Never shown to players (display_log is Info and
    /// above) and never written to the shared --log file either: in a
    /// hotseat game the log file is readable by both seats, and it used to
    /// carry these lines at Debug level (issue #119).
    Private = 0,
    /// Every priority pass, mana tap, etc.
    Debug = 1,
    /// Actions taken: land plays, phase changes.
    Info = 2,
    /// Important game events: spells cast/resolved, combat, life changes.
    Event = 3,
    /// Major game moments: turn changes, player death, game over.
    Milestone = 4,
}

/// A single log entry with a level.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub level: LogLevel,
    pub message: String,
}

/// A temporary effect that expires during the cleanup step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[repr(u8)] // a tag of its own, for the proofs: scripts/precise-enums.py says why
pub enum TemporaryEffect {
    /// Modify power and/or toughness (e.g., Giant Growth +3/+3).
    ModifyPT { target: ObjectId, power_mod: i32, toughness_mod: i32 },
    /// Grant a keyword (e.g., Moment of Heroism grants lifelink).
    GrantKeyword { target: ObjectId, keyword: crate::types::Keyword },
    /// Remove a keyword (e.g., Manor Gargoyle loses defender).
    RemoveKeyword { target: ObjectId, keyword: crate::types::Keyword },
    /// Creature can't block this turn (e.g., Nightbird's Clutches).
    CantBlock { target: ObjectId },
    /// Grant protection from creatures matching a filter (e.g., Spare from Evil).
    GrantProtection { target: ObjectId, filter: crate::types::CreatureFilter },
    /// Temporary control change; reverts at cleanup (e.g., Traitorous Blood).
    /// CR 611.2b/613.7a: an until-end-of-turn control change (Traitorous
    /// Blood). `controller` is who it hands the permanent to and `timestamp`
    /// is where it sits among the other control effects; the permanent's
    /// default controller is on the object itself, so this effect ending
    /// re-derives rather than restoring a snapshot.
    ChangeControl { target: ObjectId, controller: PlayerId, timestamp: u64 },
    /// Grant flashback to a card in the graveyard (e.g., Snapcaster Mage).
    GrantFlashback { target: ObjectId, cost: crate::types::ManaCost },
    /// "Prevent all combat damage that would be dealt this turn by creatures
    /// other than <filter>." The filter names the creatures that still deal
    /// damage; everything else is prevented. Moonmist supplies Wolves and
    /// Werewolves — the engine does not know that, and shouldn't.
    /// `source_name` is the card that made the effect, for the player
    /// choosing it among other effects on one damage event (CR 616.1) and
    /// for the log; empty in a save from before it existed.
    PreventCombatDamageExcept {
        filter: crate::types::CreatureFilter,
        #[serde(default)]
        source_name: String,
    },
    /// P/T modifier that disappears if source leaves the battlefield.
    /// Used by static abilities like Instigator Gang's "attacking creatures get +1/+0".
    ModifyPTWhileSourceInPlay {
        target: ObjectId,
        source: ObjectId,
        power_mod: i32,
        toughness_mod: i32,
    },
}

/// The single battlefield permanent an until-end-of-turn effect is attached
/// to, if any. Such effects end when that permanent leaves the battlefield
/// (CR 400.7 — the returning object is new and must not inherit them).
/// Controller-scoped, global, and graveyard-targeted effects return `None`.
///
/// Exhaustive by design: a new `TemporaryEffect` variant must be classified
/// here rather than silently defaulting.
pub(crate) fn until_eot_object_target(effect: &TemporaryEffect) -> Option<ObjectId> {
    match effect {
        TemporaryEffect::ModifyPT { target, .. }
        | TemporaryEffect::GrantKeyword { target, .. }
        | TemporaryEffect::RemoveKeyword { target, .. }
        | TemporaryEffect::CantBlock { target }
        | TemporaryEffect::GrantProtection { target, .. }
        | TemporaryEffect::ChangeControl { target, .. }
        | TemporaryEffect::ModifyPTWhileSourceInPlay { target, .. } => Some(*target),
        // Targets a card in the graveyard, not a battlefield permanent:
        // `GameState::move_object` ends it as that card changes zones.
        TemporaryEffect::GrantFlashback { .. } => None,
        // Controller-scoped or global — not tied to one permanent.
        TemporaryEffect::PreventCombatDamageExcept { .. }
        => None,
    }
}

/// The seed a game starts from when nobody chose one.
///
/// Any fixed value would do; this one is arbitrary. What matters is that it
/// is fixed, so a test that does not care about randomness still gets the
/// same game every run.
#[must_use]
pub fn default_rng_seed() -> u64 {
    0x2545_F491_4F6C_DD1D
}

/// Whether `obj` is in `player`'s `zone`: a library, a hand or a
/// graveyard by owner, the battlefield by controller, any other zone
/// whoever's it is (CR 400.3, 108.4).
pub(crate) fn in_zone_of(obj: &GameObject, zone: Zone, player: PlayerId) -> bool {
    obj.zone == zone && match zone {
        Zone::Library | Zone::Hand | Zone::Graveyard => obj.owner == player,
        Zone::Battlefield => obj.controller == player,
        _ => true,
    }
}

impl GameState {
    /// Put an entry on top of the stack (CR 405.1), counting it.
    pub fn put_on_stack(&mut self, mut entry: StackEntry) {
        // CR 701.28f: "since the ability was put onto the stack" is measured
        // from here, so the source's transform count is recorded here, and
        // so is its zone change count: one that leaves and comes back is a
        // new object the ability does not act on (CR 400.7).
        // And what each target is (CR 400.7): the objects named, as they
        // are now.
        match &mut entry {
            StackEntry::Spell(id) => {
                let id = *id;
                let seen = self.get_object(id).map(|o| crate::stack::zone_changes_of(self, &o.targets)).unwrap_or_default();
                if let Some(o) = self.get_object_mut(id) {
                    o.target_zone_changes = seen;
                }
            }
            StackEntry::Trigger(t) => {
                let source = self.get_object(t.source.id);
                t.source.source_transforms = source.map(|o| o.transforms);
                t.source.source_zone_changes = source.map(|o| o.zone_change_count);
                t.source.target_zone_changes = crate::stack::zone_changes_of(self, &t.source.chosen_targets);
            }
            StackEntry::Ability { source_id, source_transforms, source_zone_changes, source_name, sacrificed, targets, target_zone_changes, .. } => {
                let source = self.get_object(*source_id);
                *source_transforms = source.map(|o| o.transforms);
                *source_zone_changes = source.map(|o| o.zone_change_count);
                // Sacrificed to pay for it, the source goes by the name it
                // had (CR 113.7a), which is not the card's if it was a copy
                // of another.
                *source_name = source.map(|o| (*sacrificed == Some(*source_id)).then(|| self.departed_source(*source_id)).flatten()
                    .map_or_else(|| o.name.clone(), |was| was.name.clone()));
                *target_zone_changes = crate::stack::zone_changes_of(self, targets);
            }
        }
        let controller = match &entry {
            StackEntry::Spell(id) => self.get_object(*id).map(|o| o.controller),
            StackEntry::Trigger(trigger) => Some(trigger.controller()),
            StackEntry::Ability { activator, .. } => Some(*activator),
        };
        self.stack.push(entry);
        self.stack_puts += 1;
        if let Some(PlayerId(p)) = controller {
            let p = usize::from(p);
            if self.stack_puts_by.len() <= p {
                self.stack_puts_by.resize(p + 1, 0);
            }
            self.stack_puts_by[p] += 1;
        }
    }

    /// Whether `id` is the resolving ability's own source, or what the event
    /// it triggered on named, or what its source was attached to as it left,
    /// and has changed zones since the ability was put on the stack, since
    /// that event, or since the source left (CR 400.7): the object `id`
    /// names now is a new one, which the ability does not act on.
    ///
    /// Champion of the Parish's trigger put its counter on a Champion that
    /// Fiend Hunter had exiled and the Hunter's death had returned in
    /// response, and Moldgraf Monstrosity's "exile it" exiled one that had
    /// died, come back and died again. The counters, shields, taps, untaps,
    /// transforms and until-end-of-turn effects an ability puts on its
    /// source each ask this; a
    /// trigger's source dead as it triggered is stamped in the graveyard,
    /// where its "it" is (CR 603.10a). A spell is not an ability.
    ///
    /// And of what the event named: Rakish Heir's counter went on a Vampire
    /// that had died and been returned with the trigger on the stack, and
    /// Creepy Doll destroyed one.
    ///
    /// And of "enchanted creature" once the Aura is gone, which is the one
    /// last known (608.2h): Claustrophobia tapped a creature that had died,
    /// taking the Aura with it, and come back.
    #[must_use]
    pub fn is_new_object(&self, id: ObjectId) -> bool {
        if self.acting_by_description {
            return false;
        }
        let named = match &self.resolving_ability {
            Some(StackEntry::Trigger(t)) if t.event.names() == Some(id) => t.source.named_zone_changes,
            _ => None,
        };
        named.or_else(|| self.source_as_stacked(id))
            .or_else(|| self.last_host_of_source(id))
            .is_some_and(|then| self.objects.get(&id).is_some_and(|o| o.zone_change_count != then))
    }

    /// Whether `id` is an "other" permanent to the ability of `source`: any
    /// but the one it came from, which one that has come back since is not
    /// (CR 400.7).
    #[must_use]
    pub fn is_other(&self, id: ObjectId, source: ObjectId) -> bool {
        id != source || self.is_new_object(source)
    }

    /// Do `act` to each of `ids`, found as an ability resolves by fitting
    /// its description: "each other creature you control", not "this
    /// creature" or "that creature". Its own source come back as a new
    /// object fits as any other permanent does, though the ability could
    /// do nothing to it by name ([`Self::is_new_object`]).
    pub fn for_each_of(&mut self, ids: &[ObjectId], mut act: impl FnMut(&mut Self, ObjectId)) {
        let was = std::mem::replace(&mut self.acting_by_description, true);
        for &id in ids {
            act(self, id);
        }
        self.acting_by_description = was;
    }

    /// Whether the player who activated the resolving ability has lost
    /// control of its source `id` since, back with them or not. CR 611.2b: if
    /// a "for as long as" duration "ends before the moment the effect would
    /// first be applied and doesn't begin again during that spell or
    /// ability's resolution, the effect does nothing."
    #[must_use]
    pub fn has_lost_the_source(&self, id: ObjectId) -> bool {
        matches!(&self.resolving_ability, Some(StackEntry::Ability { source_id, source_lost: true, .. }) if *source_id == id)
    }

    /// How often `id` had changed zones when the resolving ability, if `id`
    /// is its source, was put on the stack: which object its source is (CR
    /// 400.7).
    fn source_as_stacked(&self, id: ObjectId) -> Option<u32> {
        match &self.resolving_ability {
            Some(StackEntry::Trigger(t)) if t.source.id == id => t.source.source_zone_changes,
            Some(StackEntry::Ability { source_id, source_zone_changes, .. }) if *source_id == id => *source_zone_changes,
            _ => None,
        }
    }

    /// How often `id` had changed zones when the source of the resolving
    /// ability left the battlefield attached to it: which object the source
    /// was last attached to (CR 400.7, 608.2h).
    fn last_host_of_source(&self, id: ObjectId) -> Option<u32> {
        let source = match &self.resolving_ability {
            Some(StackEntry::Trigger(t)) => t.source.id,
            Some(StackEntry::Ability { source_id, .. }) => *source_id,
            _ => return None,
        };
        let (host, then) = self.departed_source(source)?.attached_to?;
        (host == id).then_some(then)
    }

    /// Create an until-end-of-turn effect, unless what it is about is the
    /// resolving ability's own source come back as a new object
    /// ([`Self::is_new_object`], CR 400.7): Darkthicket Wolf's "+2/+2"
    /// does not pump the Wolf that returned. Whether it was created. One
    /// about a permanent gone altogether is dropped as the resolution ends
    /// ([`Self::prune_effects_on_departed_objects`]).
    pub fn add_until_end_of_turn(&mut self, effect: TemporaryEffect) -> bool {
        if until_eot_object_target(&effect).is_some_and(|id| self.is_new_object(id)) {
            return false;
        }
        self.until_end_of_turn.push(effect);
        true
    }

    /// CR 400.7: an until-end-of-turn effect created for a permanent that is
    /// no longer on the battlefield applies to nothing — the object it was
    /// about is gone, and the card in the graveyard is a new object that
    /// must not carry it back onto the battlefield. `move_object` drops the
    /// effects of a permanent as it leaves; this drops the ones an ability
    /// creates *after* its source has already left (Feral Ridgewolf's pump
    /// resolving after the wolf died in response — found by fuzzing).
    pub fn prune_effects_on_departed_objects(&mut self) {
        self.until_end_of_turn.retain(|e| match until_eot_object_target(e) {
            Some(id) => self.objects.get(&id).is_some_and(|o| o.zone == Zone::Battlefield),
            None => true,
        });
    }

    /// The next value from the game's random stream.
    ///
    /// SplitMix64: a state and an output function, both of which fit in the
    /// `u64` that is serialised with the rest of the game. The specific
    /// generator is not important — being *in* the game state is.
    pub fn next_random(&mut self) -> u64 {
        let (next, number) = Self::random_after(self.rng_state);
        self.rng_state = next;
        number
    }

    /// The state after `state`, and the number it gives. Apart from the game,
    /// so that a proof can hold any two of the 2^64 states side by side.
    pub(crate) fn random_after(state: u64) -> (u64, u64) {
        let next = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (next ^ (next >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (next, z ^ (z >> 31))
    }

    /// A random number below `bound`. Panics if `bound` is 0.
    pub fn random_below(&mut self, bound: u64) -> u64 {
        assert!(bound > 0, "random_below needs a positive bound");
        self.next_random() % bound
    }

    /// CR 705.2: flip a coin. True is "you win the flip".
    pub fn flip_coin(&mut self) -> bool {
        self.next_random() & 1 == 1
    }

    /// Shuffle in place (CR 701.20a).
    pub fn shuffle<T>(&mut self, items: &mut [T]) {
        // Fisher-Yates, so the shuffle is the game's own randomness rather
        // than `SliceRandom`'s thread-local one.
        for i in (1..items.len()).rev() {
            let j = usize::try_from(self.random_below(i as u64 + 1)).unwrap_or(0);
            items.swap(i, j);
        }
    }

    /// Choose up to `n` of `candidates` at random (CR 701.9c).
    ///
    /// Fewer than `n` candidates yields all of them, which is what "at random"
    /// does with a short list. Six cards say "at random" — Ghoulraiser,
    /// Charmbreaker Devils, Make a Wish, Moldgraf Monstrosity, Woodland
    /// Sleuth, Desperate Ravings — and this is the one place they each ask.
    #[must_use]
    pub fn choose_at_random(&mut self, candidates: &[ObjectId], n: usize) -> Vec<ObjectId> {
        let mut pool = candidates.to_vec();
        self.shuffle(&mut pool);
        pool.truncate(n);
        pool
    }

    /// Create a new game state for a given number of players.
    #[must_use]
    pub fn new(num_players: u8) -> Self {
        let players = (0..num_players)
            .map(|i| PlayerState::new(PlayerId(i)))
            .collect();

        Self {
            objects: ObjectMap::new(),
            next_object_id: 1,
            rng_state: default_rng_seed(),
            players,
            turn_number: 1,
            active_player: PlayerId(0),
            priority_player: None,
            step: Step::Untap,
            stack: Vec::new(),
            stack_puts: 0,
            stack_puts_by: Vec::new(),
            combat: None,
            end_of_combat_exiles: Vec::new(),
            awaiting_action: None,
            combat_damage_step_pending: false,
            resolving_trigger_from_back_face: None,
            resolving_ability_activator: None,
            resolving_spell: None,
            resolving_ability: None,
            result: None,
            final_state: None,
            consecutive_passes: 0,
            is_first_turn: true,
            events: Vec::new(),
            game_log: Vec::new(),
            until_end_of_turn: Vec::new(),
            control_effects: Vec::new(),
            creature_died_this_turn: false,
            day_night: None,
            num_spells_cast_this_turn: std::collections::BTreeMap::new(),
            num_spells_cast_last_turn: std::collections::BTreeMap::new(),
            last_activated_x_value: None,
            last_activated_sacrifice: None,
            last_activated_sacrifice_toughness: None,
            pending_ability_effect: None,
            pending_spell_cast: None,
            trigger_event_index: 0,
            sba_check_starts: Vec::new(),
            legends_kept: Vec::new(),
            ceased_tokens: ObjectMap::new(),
            departed: Vec::new(),
            acting_by_description: false,
            submit_seq: 0,
            observe_every_submit: false,
            pending_triggers: Vec::new(),
            pending_entry_choices: Vec::new(),
            pending_entry_controllers: IdMap::new(),
            pending_entry_batches: Vec::new(),
            arriving_tokens: Vec::new(),
            next_effect_timestamp: 0,
            set_pt_effects: Vec::new(),
            pending_trigger_pushes_ap: Vec::new(),
            pending_trigger_pushes_nap: Vec::new(),
            pending_damage: Vec::new(),
            pending_mulligan_bottoms: Vec::new(),
            mulligan_round_position: 0,
            mulligans_declared: Vec::new(),
            cleanup_repeat: false,
        }
    }

    /// Allocate a fresh `ObjectId`.
    pub fn next_id(&mut self) -> ObjectId {
        let id = ObjectId(self.next_object_id);
        self.next_object_id += 1;
        id
    }

    /// A card of the game, as a deck's cards are made when a game begins:
    /// the object for `card_id` in `zone`, with the power and toughness its
    /// data gives it and its name. Everything else a card prints is read
    /// off its data when asked, and not copied onto the object.
    pub fn create_card(&mut self, card_id: CardId, owner: PlayerId, zone: Zone, registry: &crate::cards::CardRegistry) -> ObjectId {
        let data = registry.card_data(card_id).expect("card must be in registry");
        let id = self.create_object(card_id, owner, zone, data.power, data.toughness);
        self.get_object_mut(id).expect("just created").name = data.name;
        id
    }

    /// Create a new game object and add it to the state.
    pub fn create_object(
        &mut self,
        card_id: CardId,
        owner: PlayerId,
        zone: Zone,
        power: Option<i32>,
        toughness: Option<i32>,
    ) -> ObjectId {
        let id = self.next_id();
        let obj = GameObject {
            id,
            card_id,
            name: String::new(), // Set by caller or setup_game
            owner,
            controller: owner,
            base_controller: owner,
            zone,
            tapped: false,
            summoning_sick: zone == Zone::Battlefield,
            damage_marked: 0,
            dealt_deathtouch_damage: false, damaged_by: Vec::new(),
            power,
            toughness,
            colors: Vec::new(),
            keywords: Vec::new(),
            card_types: Vec::new(),
            subtypes: Vec::new(),
            targets: Vec::new(),
            target_zone_changes: Vec::new(),
            attached_to: None,
            attached_to_player: None,
            last_attached_to_player: None,
            zone_change_count: 0,
            printed_as: None,
            copied_ability: None,
            is_token: false,
            is_legendary: false,
            cast_with_flashback: false,
            cast_from_zone: None,
            instance_oracle_text: None,
            instance_continuous_effects: None,
            card_state: CardState::new(),
            counters: CounterMap::new(),
            regeneration_shields: 0,
            is_transformed: false,
            transforms: 0,
            x_value: None,
            chosen_mode: None,
            abilities_activated_this_turn: IndexSet::new(),
            entering_copy_choice: EnterAsCopyChoice::Unasked,
            state_trigger_on_stack: false,
            attacked_on_turn: None,
            last_controller: None,
            last_transformed: false,
            last_card_id: None,
            token_face: None,
        };
        self.objects.insert(id, obj);
        id
    }

    /// Create a token on the battlefield. Returns all created IDs
    /// (primary + Parallel Lives extras).
    pub fn create_token(
        &mut self,
        name: &str,
        owner: PlayerId,
        power: i32,
        toughness: i32,
        colors: Vec<crate::types::Color>,
        card_types: Vec<crate::types::CardType>,
        keywords: Vec<crate::types::Keyword>,
        registry: &crate::cards::CardRegistry,
    ) -> Vec<ObjectId> {
        self.create_token_with_subtypes(name, owner, power, toughness, colors, card_types, keywords, vec![], registry)
    }

    /// Create a token on the battlefield with specific creature subtypes.
    /// If a permanent with `ReplacementEffect::DoubleTokens` is on the battlefield
    /// under the same controller, extra copies of the token are created.
    ///
    /// `name` is the name the *effect gives* the token, and is almost always
    /// empty: "If the spell or ability doesn’t specify the name of the token,
    /// its name is the same as its subtype(s) plus the word “Token.”" (CR
    /// 111.4), so a "1/1 white Spirit creature token" is named Spirit Token.
    /// No card in this set names a token, so the derived name is what every
    /// one of them gets.
    ///
    /// It is derived here and not passed in by each card because cards match
    /// objects by name (Sever the Bloodline's "all other creatures with the
    /// same name", Evil Twin's granted ability), and cards that make the same
    /// token used to give it different names.
    pub fn create_token_with_subtypes(
        &mut self,
        name: &str,
        owner: PlayerId,
        power: i32,
        toughness: i32,
        colors: Vec<crate::types::Color>,
        card_types: Vec<crate::types::CardType>,
        keywords: Vec<crate::types::Keyword>,
        subtypes: Vec<String>,
        registry: &crate::cards::CardRegistry,
    ) -> Vec<ObjectId> {
        self.create_tokens_with_subtypes(1, name, owner, power, toughness,
            colors, card_types, keywords, subtypes, registry)
    }

    /// The same, for an effect that creates several at once.
    ///
    /// "Create thirteen 2/2 black Zombie creature tokens" is ONE event
    /// (CR 614.1b), so it meets a doubler once and is reported once. Calling
    /// the single-token helper in a loop gives the same total — Parallel
    /// Lives doubles each of the thirteen — but it is thirteen events and
    /// thirteen log lines, and the reader of a log wants the sentence the
    /// card wrote.
    #[allow(clippy::too_many_arguments)]
    pub fn create_tokens_with_subtypes(
        &mut self,
        count: u32,
        name: &str,
        owner: PlayerId,
        power: i32,
        toughness: i32,
        colors: Vec<crate::types::Color>,
        card_types: Vec<crate::types::CardType>,
        keywords: Vec<crate::types::Keyword>,
        subtypes: Vec<String>,
        registry: &crate::cards::CardRegistry,
    ) -> Vec<ObjectId> {
        self.create_tokens_inner(count, name, owner, power, toughness,
            colors, card_types, keywords, subtypes, None, None, TokensEnter::AsTheyAre, registry)
    }

    /// The same, for tokens the effect creates "tapped" or "tapped and
    /// attacking". Said here and not done to what comes back, because the
    /// tokens may not be there yet when this returns: one that enters as a
    /// copy of its controller's choice waits for the choice.
    #[allow(clippy::too_many_arguments)]
    pub fn create_tokens_entering(
        &mut self,
        enter: TokensEnter,
        count: u32,
        name: &str,
        owner: PlayerId,
        power: i32,
        toughness: i32,
        colors: Vec<crate::types::Color>,
        card_types: Vec<crate::types::CardType>,
        keywords: Vec<crate::types::Keyword>,
        subtypes: Vec<String>,
        registry: &crate::cards::CardRegistry,
    ) -> Vec<ObjectId> {
        self.create_tokens_inner(count, name, owner, power, toughness,
            colors, card_types, keywords, subtypes, None, None, enter, registry)
    }

    /// Create a token whose own ability defines its power and toughness
    /// (CR 604.3) — "this token's power and toughness are each equal to the
    /// number of slime counters on Gutter Grime".
    ///
    /// `defined_by` is the permanent whose card prints that ability, and the
    /// link travels WITH the creation for the same reason a copied face
    /// does. Stamped on afterwards it is one step too late: the token had
    /// already entered, and had already been announced, as the 0/0 the
    /// caller passes as a placeholder (issue #505).
    ///
    /// The base P/T is 0/0 because that is what the token is without the
    /// ability — "If Gutter Grime leaves the battlefield, the power and
    /// toughness of each Ooze token it created will become 0."
    #[allow(clippy::too_many_arguments)]
    pub fn create_token_with_defined_pt(
        &mut self,
        defined_by: ObjectId,
        name: &str,
        owner: PlayerId,
        colors: Vec<crate::types::Color>,
        card_types: Vec<crate::types::CardType>,
        keywords: Vec<crate::types::Keyword>,
        subtypes: Vec<String>,
        registry: &crate::cards::CardRegistry,
    ) -> Vec<ObjectId> {
        self.create_tokens_inner(1, name, owner, 0, 0,
            colors, card_types, keywords, subtypes, None, Some(defined_by), TokensEnter::AsTheyAre, registry)
    }

    /// The permanent whose ability defines this token's power and toughness
    /// (CR 604.3), if any.
    ///
    /// The display half of [`token_defined_pt`](Self::token_defined_pt): a
    /// token has no card face, so the `i` screen had no `Printed P/T: */*`
    /// line and no ability text for one, and nothing on any pane said where
    /// its size came from or that it would move (issue #505).
    #[must_use]
    pub fn token_pt_source(&self, id: ObjectId) -> Option<ObjectId> {
        let source = *self.get_object(id)?.card_state.get(crate::cards::PT_DEFINED_BY)?;
        self.get_object(source).map(|o| o.id)
    }

    /// The same, for a token that copies a card (`create_token_copy`) and so
    /// enters already carrying that card's face.
    ///
    /// The face has to be on the object BEFORE it enters the battlefield: a
    /// replacement effect that applies as it enters — Essence of the Wild's
    /// "creatures you control enter the battlefield as copies of Essence of
    /// the Wild" — reads and rewrites exactly these fields, and anything
    /// written afterwards overwrites the rules' answer with the pre-entry one
    /// (#473).
    #[allow(clippy::too_many_arguments)]
    fn create_tokens_inner(
        &mut self,
        count: u32,
        name: &str,
        owner: PlayerId,
        power: i32,
        toughness: i32,
        colors: Vec<crate::types::Color>,
        card_types: Vec<crate::types::CardType>,
        keywords: Vec<crate::types::Keyword>,
        subtypes: Vec<String>,
        face: Option<TokenCopyFace>,
        pt_defined_by: Option<ObjectId>,
        enter: TokensEnter,
        registry: &crate::cards::CardRegistry,
    ) -> Vec<ObjectId> {
        if count == 0 {
            return Vec::new();
        }
        // CR 111.4: unless the effect gives it a name, the token's name is
        // its subtype(s) plus the word "Token" ("Spirit Token"; "Token", of
        // none). It was its subtypes alone, and a card that copied one (Evil
        // Twin entering as a copy of a Spirit token) took that name for its
        // own.
        let mut derived;
        let name = if name.is_empty() {
            // Built without `format!`, which the proofs stub to nothing, and
            // at its full length first, which a proof holds a list to.
            let len = subtypes.iter().map(|s| s.len() + 1).sum::<usize>() + "Token".len();
            derived = String::with_capacity(len);
            for s in &subtypes {
                derived.push_str(s);
                derived.push(' ');
            }
            derived.push_str("Token");
            derived.as_str()
        } else {
            name
        };

        // CR 614: a replacement effect may change how many tokens are created
        // (Parallel Lives). Two doublers compound, which falls out of running
        // the event through each in turn.
        let after = crate::replacement::apply(
            self,
            crate::replacement::ReplaceableEvent::CreatesTokens { controller: owner, count },
            registry,
        );
        let extra_copies = match after {
            // A replacement may leave none to create (CR 614.1b: the count it
            // answers is the count created). The last token is made outside
            // the loop below, so none must stop here, or it made one.
            Some(crate::replacement::ReplaceableEvent::CreatesTokens { count: 0, .. }) =>
                return Vec::new(),
            Some(crate::replacement::ReplaceableEvent::CreatesTokens { count, .. }) => count - 1,
            // Replaced entirely, or replaced with a different kind of event:
            // no tokens are created.
            _ => return Vec::new(),
        };

        let mut tokens = Vec::with_capacity(extra_copies as usize + 1);
        for _ in 0..extra_copies {
            tokens.push(self.make_token(name, owner, power, toughness,
                colors.clone(), card_types.clone(), keywords.clone(), subtypes.clone(),
                face, pt_defined_by));
        }
        // The last, consuming the inputs.
        tokens.push(self.make_token(name, owner, power, toughness,
            colors, card_types, keywords, subtypes, face, pt_defined_by));
        self.tokens_arrive(ArrivingTokens { tokens, owner, enter }, registry)
    }

    /// Tokens made, to be put onto the battlefield: now, or, if any of them
    /// is one whose controller chooses what it enters as a copy of, once
    /// each of those has been answered (CR 614.12a: the choice "is made
    /// before the permanent enters the battlefield"; 707.6: each token has
    /// its own). None of them is anywhere until then
    /// (`GameState::arriving_tokens`), and what comes back is none.
    fn tokens_arrive(&mut self, mut arriving: ArrivingTokens, registry: &crate::cards::CardRegistry) -> Vec<ObjectId> {
        // Those one effect makes are all alike, so what is asked about the
        // last is asked about each.
        let Some(token) = arriving.tokens.pop() else { return Vec::new() };
        let owner = arriving.owner;
        let (token, question) = self.asked_as_it_enters(token, owner, registry);
        arriving.tokens.push(token);
        if question.is_none() {
            return self.enter_tokens(arriving, registry);
        }
        for token in &arriving.tokens {
            self.log(LogLevel::Event, format!("p{}'s {} token is choosing what to enter as", owner.0, token.name));
            self.pending_entry_choices.push(token.id);
        }
        self.arriving_tokens.push(arriving);
        Vec::new()
    }

    /// [`Self::copy_question`] of a token not on the battlefield, looked at
    /// as it would be there (CR 614.12).
    fn asked_as_it_enters(&mut self, token: GameObject, owner: PlayerId, registry: &crate::cards::CardRegistry) -> (GameObject, Option<CopyQuestion>) {
        let id = token.id;
        self.objects.insert(id, token);
        let question = self.copy_question(id, owner, registry);
        (self.objects.remove(&id).expect("just put there"), question)
    }

    /// What the permanent `id`, whose entry waits, is to be asked now, and
    /// whom: the player it enters under (CR 109.5). `None` when it is no
    /// longer anywhere.
    pub(crate) fn waiting_entry(&mut self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Option<(PlayerId, Option<CopyQuestion>)> {
        if let Some(obj) = self.get_object(id) {
            // For a card returned "under your control" that is not the owner
            // who still controls it in the graveyard: p0's Grimoire of the
            // Dead returning p1's Evil Twin asked p1 what p0's permanent
            // would be, and p1 could decline it into a 0/0 (#1066).
            let controller = self.pending_entry_controllers.get(&id).copied().unwrap_or(obj.controller);
            return Some((controller, self.copy_question(id, controller, registry)));
        }
        let token = self.entering_object(id)?.clone();
        let owner = token.owner;
        Some((owner, self.asked_as_it_enters(token, owner, registry).1))
    }

    /// The tokens `token` was made with, if they are waiting to enter, taken
    /// out once none of them is still to be answered for.
    pub(crate) fn take_ready_tokens(&mut self, token: ObjectId) -> Option<Option<ArrivingTokens>> {
        let i = self.arriving_tokens.iter().position(|a| a.tokens.iter().any(|t| t.id == token))?;
        let waiting = self.arriving_tokens[i].tokens.iter()
            .any(|t| self.pending_entry_choices.contains(&t.id));
        Some((!waiting).then(|| self.arriving_tokens.remove(i)))
    }

    /// A permanent about to enter: a card wherever it is entering from, or a
    /// token made and not there yet.
    #[must_use]
    pub fn entering_object(&self, id: ObjectId) -> Option<&GameObject> {
        self.objects.get(&id)
            .or_else(|| self.arriving_tokens.iter().flat_map(|a| &a.tokens).find(|t| t.id == id))
    }

    /// What to call it in the question: a card by its name and id, a token
    /// by its name.
    pub(crate) fn entering_name(&self, id: ObjectId) -> String {
        match self.entering_object(id) {
            Some(o) if o.is_token => format!("{} token", o.name.strip_suffix(" Token").unwrap_or(&o.name)),
            _ => self.obj_name(id),
        }
    }

    pub(crate) fn entering_object_mut(&mut self, id: ObjectId) -> Option<&mut GameObject> {
        if self.objects.contains_key(&id) {
            return self.objects.get_mut(&id);
        }
        self.arriving_tokens.iter_mut().flat_map(|a| &mut a.tokens).find(|t| t.id == id)
    }

    /// What `id`, about to enter under `controller`, has to be asked first:
    /// which permanent it enters as a copy of (CR 614.12a, 616.1c). `None`
    /// when nothing about that is its controller's to choose.
    ///
    /// Where other permanents' effects have it enter as a copy of them
    /// ("creatures you control enter as a copy of this creature"), it is a
    /// copy of the one applied last, whatever its own ability made of it
    /// first (Essence of the Wild's ruling), so its own is not asked, and
    /// which is applied last is asked if they would make different things
    /// of it.
    pub(crate) fn copy_question(&self, id: ObjectId, controller: PlayerId, registry: &crate::cards::CardRegistry) -> Option<CopyQuestion> {
        let obj = self.get_object(id)?;
        let mut others: Vec<ObjectId> = Vec::new();
        let mut any = false;
        for o in self.objects.values() {
            if o.id != id && o.zone == Zone::Battlefield && registry.get(o.card_id)
                .is_some_and(|b| b.has_enter_as_a_copy_of_it(self, o.id, id, controller, registry))
            {
                any = true;
                if !others.iter().any(|&p| self.same_copiable_values(p, o.id)) {
                    others.push(o.id);
                }
            }
        }
        if any {
            return (others.len() > 1).then_some(CopyQuestion::WhichAppliesLast(others));
        }
        registry.get(obj.card_id).is_some_and(super::cards::CardBehavior::chooses_copy_as_it_enters)
            .then_some(CopyQuestion::MayCopyACreature)
    }

    /// Whether a copy of the one permanent would be the same as a copy of
    /// the other (CR 707.2).
    fn same_copiable_values(&self, a: ObjectId, b: ObjectId) -> bool {
        let (Some(a), Some(b)) = (self.get_object(a), self.get_object(b)) else { return false };
        let defined_by = |o: &GameObject| o.card_state.get(crate::cards::PT_DEFINED_BY).copied();
        a.card_id == b.card_id && a.is_transformed == b.is_transformed && a.copied_ability == b.copied_ability
            && (a.card_id != CardId(0) || (a.token_face == b.token_face && defined_by(a) == defined_by(b)))
    }

    /// One token, made but not on the battlefield yet.
    #[allow(clippy::too_many_arguments)]
    fn make_token(
        &mut self,
        name: &str,
        owner: PlayerId,
        power: i32,
        toughness: i32,
        colors: Vec<crate::types::Color>,
        card_types: Vec<crate::types::CardType>,
        keywords: Vec<crate::types::Keyword>,
        subtypes: Vec<String>,
        face: Option<TokenCopyFace>,
        pt_defined_by: Option<ObjectId>,
    ) -> GameObject {
        let id = self.next_id();
        let colors_printed = colors.clone();
        let keywords_printed = keywords.clone();
        let card_types_printed = card_types.clone();
        let subtypes_printed = subtypes.clone();
        GameObject {
            id,
            // A token of no card is `CardId(0)`; a token copy carries the
            // copied card from the moment it is built, so the abilities,
            // triggers and replacement lookups that run as it enters find the
            // card it is a copy of (#473).
            card_id: face.map_or(CardId(0), |f| f.card_id),
            name: name.to_string(),
            owner,
            controller: owner,
            base_controller: owner,
            zone: Zone::Battlefield,
            tapped: false,
            summoning_sick: true,
            damage_marked: 0,
            dealt_deathtouch_damage: false, damaged_by: Vec::new(),
            power: Some(power),
            toughness: Some(toughness),
            colors,
            keywords,
            card_types,
            subtypes,
            targets: Vec::new(),
            target_zone_changes: Vec::new(),
            attached_to: None,
            attached_to_player: None,
            last_attached_to_player: None,
            zone_change_count: 0,
            printed_as: face.and_then(|f| f.printed_as),
            copied_ability: face.and_then(|f| f.copied_ability),
            is_token: true,
            is_legendary: face.is_some_and(|f| f.is_legendary),
            cast_with_flashback: false,
            cast_from_zone: None,
            instance_oracle_text: None,
            instance_continuous_effects: None,
            // CR 604.3: a token whose own ability defines its power and
            // toughness carries the link to whatever prints that ability from
            // the moment it is built, for the same reason a copied face does
            // — written afterwards it is one step too late, and everything
            // that reads the token's P/T as it enters reads 0/0 instead
            // (issue #505).
            card_state: {
                let mut card_state = CardState::new();
                if let Some(src) = pt_defined_by {
                    card_state.insert(crate::cards::PT_DEFINED_BY.to_string(), src);
                }
                card_state
            },
            counters: CounterMap::new(),
            regeneration_shields: 0,
            // CR 707.8a: a copy of a permanent with its back face up shows
            // that face too, and the flag is what makes every accessor agree.
            is_transformed: face.is_some_and(|f| f.is_transformed),
            transforms: 0,
            x_value: None,
            abilities_activated_this_turn: IndexSet::new(),
            chosen_mode: None,
            entering_copy_choice: EnterAsCopyChoice::Unasked,
            state_trigger_on_stack: false,
            attacked_on_turn: None,
            last_controller: None,
            last_transformed: false,
            last_card_id: None,
            // The token's printed half, frozen here. Everything an effect
            // grants it later goes into the vectors above, exactly as it does
            // for a card, and the two stay tellable apart.
            token_face: Some(TokenFace {
                name: name.to_string(),
                power: Some(power),
                toughness: Some(toughness),
                colors: colors_printed,
                keywords: keywords_printed,
                card_types: card_types_printed,
                subtypes: subtypes_printed,
            }),
        }
    }

    /// Tokens one effect creates put onto the battlefield, all at once, each
    /// as what replaces its entering says (CR 614.12, 616.1), and what the
    /// effect has them enter as (`enter`). Their ids, in order.
    ///
    /// Every token's entering is worked out on the board as it is before
    /// any of them is on it, the token itself aside (what applies to it is
    /// what would, were it there). Created one after the other, the second
    /// of two Unbreathing Hordes counted the first.
    pub(crate) fn enter_tokens(&mut self, arriving: ArrivingTokens, registry: &crate::cards::CardRegistry) -> Vec<ObjectId> {
        let ArrivingTokens { tokens, owner, enter } = arriving;
        let n = tokens.len();
        let mut ids = Vec::with_capacity(n);
        let mut plans = Vec::with_capacity(n);
        let mut planned = Vec::with_capacity(n);
        for token in tokens {
            let id = token.id;
            ids.push(id);
            self.objects.insert(id, token);
            plans.push(self.plan_entering(id, None, registry));
            // The last has none after it to be kept from seeing it.
            if ids.len() < n {
                planned.extend(self.objects.remove(&id));
            }
        }
        for token in planned {
            self.objects.insert(token.id, token);
        }
        for plan in &plans {
            self.apply_entering(plan, registry);
        }
        for &id in &ids {
            let controller = self.get_object(id).map_or(owner, |o| o.controller);
            self.events.push(crate::events::GameEvent::EnteredBattlefield { object: id, controller });
        }

        // The count a player reads is the count that entered, and it is
        // counted here rather than claimed by each caller. Seventeen cards
        // logged the number printed on them — "Army of the Damned created 13
        // tapped Zombie tokens" while 26 entered under Parallel Lives (CR
        // 614.1b) — and #92 fixed two of them by hand, which is why the other
        // fifteen were still wrong (issue #329). A doubler cannot desynchronise
        // a line derived from `ids`. Tokens that entered as copies of
        // different things have a line for each.
        let mut at = 0;
        while at < n {
            let same = plans[at..].iter().take_while(|p| p.copy_of == plans[at].copy_of).count();
            let described = self.token_as_entered(ids[at], registry);
            self.log(LogLevel::Event, format!(
                "p{} created {same} {described} token{}", owner.0, if same == 1 { "" } else { "s" }));
            at += same;
        }

        match enter {
            TokensEnter::AsTheyAre => {}
            // They arrive tapped; nothing tapped them.
            TokensEnter::Tapped => {
                for &id in &ids {
                    self.arrives_tapped(id);
                }
            }
            TokensEnter::Attacking { source, exiled } => {
                if let Some((source_card_id, mut description)) = exiled {
                    // One delayed triggered ability (CR 603.7), of however
                    // many tokens there are, put onto the stack as the end of
                    // combat step begins.
                    if n > 1 {
                        description.push('s');
                    }
                    self.end_of_combat_exiles.push(EndOfCombatExileEntry {
                        tokens: ids.clone(), source_id: source, source_card_id,
                        controller: owner, description,
                    });
                }
                crate::cards::helpers::tokens_enter_combat_attacking(self, source, owner, &ids, registry);
            }
        }
        ids
    }

    /// A token as the line that says it was created names it: "1/1 Spirit".
    ///
    /// The size a player reads is the size that entered, derived from the
    /// token rather than claimed by the caller. A token whose own ability
    /// defines its P/T (CR 604.3) is made 0/0, a placeholder standing in for
    /// "ask the ability", and the line printed the placeholder: Gutter
    /// Grime's Ooze was announced as a "0/0 Ooze token" when the slime
    /// counter was already on, so it was a 1/1 from the instant it existed
    /// (issue #505). The same holds for counters a replacement put on it as
    /// it entered (CR 614.1c): Back from the Brink's copy of a morbid
    /// Festerhide Boar was announced as a "3/3 Festerhide Boar token", a 5/5
    /// from the instant it existed (issue #1021). The name is the same
    /// object's, so that a token made a copy of something else as it entered
    /// has the size and the name of one thing.
    fn token_as_entered(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> String {
        let name = self.get_object(id).map_or("", |o| o.name.as_str());
        // "2 1/1 Spirit tokens", not "Spirit Token tokens".
        let name = name.strip_suffix(" Token").unwrap_or(name);
        match self.effective_power(id, registry).zip(self.effective_toughness(id, registry)) {
            Some((power, toughness)) => format!("{power}/{toughness} {name}"),
            None => name.to_string(),
        }
    }

    /// Create a token that copies all characteristics of a source permanent.
    /// Used by Cackling Counterpart, Evil Twin, etc.
    ///
    /// Returns `ObjectId(0)` when no token is there yet: the source is gone,
    /// or the token waits on an enters-as-a-copy choice (`tokens_arrive`). A
    /// copy of an Evil Twin *card* (Back from the Brink exiling one, CR
    /// 707.2) has the Twin's "you may have this enter as a copy" among its
    /// copiable values, and that replacement applies as the token is created
    /// (CR 111.1, 614.12). It used to be skipped — the token entered as a
    /// printed 0/0 and died, with the cost paid for nothing (#1068). A copy
    /// of a Twin that already copied something copies what it copied (its
    /// `card_id` is that card's), so it is not asked.
    pub fn create_token_copy(
        &mut self,
        source_id: ObjectId,
        owner: PlayerId,
        registry: &crate::cards::CardRegistry,
    ) -> ObjectId {
        let Some(source) = self.get_object(source_id) else { return ObjectId(0) };
        // CR 707.8a: a copy of a permanent with its back face up shows that
        // face too. The copied characteristics below already come from the
        // face that is up; the flag is what makes every accessor agree.
        let source_transformed = source.is_transformed;
        let card_id = source.card_id;
        let is_legendary = source.is_legendary;

        // CR 706.2: a copy takes the *copiable* values — what is printed on the
        // face now showing, plus earlier copy effects — and nothing an effect
        // has since done to the permanent.
        //
        // That is exactly what the `printed_*_of` family answers, for a card
        // and for a token alike (the ruling's "if the copied creature is a
        // token, the token copies the original characteristics of that
        // token"). This used to be a second, hand-rolled copy of that logic —
        // read the face, else the object's own vectors — and the two drifted:
        // a token's vectors hold its grants as well as its printed types, so
        // copying a Zombie token that Olivia Voldaren had made a Vampire
        // produced a Vampire Zombie. One caller of one accessor cannot drift
        // from itself.
        // CR 707.2: "as modified by other copy effects" — a source that is
        // itself a copy with an "except it has ..." clause has that clause in
        // its copiable values, so the token gets it too (707.9a). Evil
        // Twin's own ruling says this in as many words: "a copiable value
        // that other effects may copy".
        let copied_ability = source.copied_ability;
        // An ability the effect that created a token gave it, defining its
        // power and toughness, is the token's text (CR 111.3), and what
        // copies the token copies it: a copy of Gutter Grime's Ooze is as
        // large as the Ooze. It was the 0/0 the ability stands over.
        let pt_defined_by = source.card_state.get(crate::cards::PT_DEFINED_BY).copied();
        // CR 707.8a: double-faced if what it copies is.
        let printed_as = source.printed_as
            .filter(|&p| registry.has_back_face(card_id) && !registry.has_back_face(p));

        let name = self.name_of(source_id, registry);
        // `obj.power` on anything with a card face is the FRONT face's, and
        // `effective_power` reads the back face's while it is transformed —
        // the same contract a card keeps. A copy of a transformed permanent
        // used to stamp the back face's P/T here, which was the right number
        // only while the token could never turn front face up (#1060).
        let (power, toughness) = match registry.card_data(card_id) {
            Some(front) if self.face_data(source_id, registry).is_some() => (front.power, front.toughness),
            _ => self.printed_pt_of(source_id, registry),
        };
        // A copy of something with a card face reads its colors, types and
        // keywords from that face (`face_data`: the token carries the same
        // `card_id` and the same face up), so the object-level vectors — the
        // *granted* half every `*_of` accessor unions in — start empty. They
        // used to hold the copied face's printed values, which was harmless
        // until a token copy could transform (CR 707.8a, #1060): flipped, it
        // kept its front face's types and colors on top of the back's, so a
        // transformed token of Villagers of Estwald was still a Human, and
        // Moonmist flipped it straight back. A copy of a token of no card
        // has no face to read and keeps the values here.
        let (colors, keywords, card_types, subtypes) = if self.face_data(source_id, registry).is_some() {
            (Vec::new(), Vec::new(), Vec::new(), Vec::new())
        } else {
            (
                self.printed_colors_of(source_id, registry),
                self.printed_keywords_of(source_id, registry),
                self.printed_card_types_of(source_id, registry),
                self.printed_subtypes_of(source_id, registry),
            )
        };

        // The copied card travels WITH the creation, so every token (the
        // Parallel Lives extras included) is built carrying it: same
        // `CardBehavior`, same legend-rule flag, same face up.
        //
        // This used to be a fix-up loop after the tokens had already entered
        // the battlefield, which is one step too late. A replacement effect
        // applying as a token enters may make it a copy of something else —
        // Essence of the Wild — and `become_copy_of` records that by writing
        // `card_id`, `name` and the printed characteristics. Stamping the
        // exiled card's id over the top afterwards left an object whose name
        // cache and whose face named different cards, which is the invariant
        // violation in #473, and whose abilities were the ones the rules had
        // just replaced away.
        let all_ids = self.create_tokens_inner(
            1,
            &name,
            owner,
            power.unwrap_or(0),
            toughness.unwrap_or(0),
            colors,
            card_types,
            keywords,
            subtypes.clone(),
            Some(TokenCopyFace {
                card_id, is_legendary, is_transformed: source_transformed, printed_as, copied_ability,
            }),
            pt_defined_by,
            TokensEnter::AsTheyAre,
            registry,
        );
        all_ids.into_iter().next().unwrap_or(ObjectId(0))
    }

    /// Remove an object from the game entirely — it ceased to exist
    /// (CR 111.7: a token outside the battlefield; CR 707.10: a copy of a
    /// spell that left the stack).
    ///
    /// Dropping it from `self.objects` is most of it, because a zone's
    /// members are derived from that map and so the zone empties itself. The
    /// exceptions are the two zones whose order is a list of object ids kept
    /// alongside. An id left in a library's is a card that can be drawn and
    /// isn't — the draw comes up empty, the hand doesn't grow, and a player
    /// who should have decked out doesn't. An id left in a graveyard's
    /// (CR 404.2) is a place in the pile held by nothing: every creature
    /// token that died left one there for the rest of the game, which no
    /// listing of the graveyard showed (`objects_in_zone` passes over an id
    /// with no object) and which the pile itself, read as it stands, did.
    ///
    /// It is kept in `ceased_tokens`, out of the game, as last known
    /// information for an ability of its own still on the stack.
    pub fn cease_to_exist(&mut self, id: ObjectId) {
        if let Some(gone) = self.objects.remove(&id) {
            self.ceased_tokens.insert(id, gone);
        }
        for player in &mut self.players {
            player.library_order.retain(|&other| other != id);
            player.graveyard_order.retain(|&other| other != id);
        }
    }

    /// Put an object into its owner's library (CR 401.1).
    ///
    /// A library is the one zone whose order the game tracks, and that order
    /// lives in `PlayerState::library_order` beside the objects themselves.
    /// `move_object` maintains the zone but not the order, so moving a card
    /// into `Zone::Library` by hand puts it in the zone at no position in it:
    /// never drawn, never milled, counted in no library size. Every effect
    /// that puts a card into a library goes through here and says where it
    /// lands — CR 701.15a and 701.17a spell out "on top" and "on the bottom"
    /// precisely because a library has an order and an effect must pick one.
    ///
    /// A token put here is listed like anything else. It ceases to exist as a
    /// state-based action (CR 111.7 / 704.5d), not the moment it arrives, and
    /// `sba::check_state_based_actions` takes it back out of the order when it
    /// does.
    pub fn put_into_library(
        &mut self,
        id: ObjectId,
        position: LibraryPosition,
        registry: &crate::cards::CardRegistry,
    ) {
        let Some(owner) = self.get_object(id).map(|o| o.owner) else { return };
        if !self.move_object(id, Zone::Library, registry) {
            return;
        }
        let library = &mut self.get_player_mut(owner).library_order;
        match position {
            LibraryPosition::Top => library.insert(0, id),
            LibraryPosition::Bottom => library.push(id),
        }
    }

    /// Move an object to a new zone.
    /// Per MTG rules, changing zones makes it a "new object" — we increment `zone_change_count`.
    /// Move a permanent onto the battlefield under a specified controller
    /// (CR 110.2 — reanimation and steal effects put it in under *their*
    /// controller, not its owner).
    ///
    /// The controller is set BEFORE the zone change, because `move_object`
    /// emits `EnteredBattlefield` during the move and the event carries the
    /// controller as it stands at that moment. Cards that moved first and
    /// assigned afterwards fixed the object but left the event — and every
    /// `AnyCreatureEnters` watcher reading it — with the previous controller.
    /// Returns whether the object actually moved — see [`move_object`].
    pub fn move_object_under_control(
        &mut self,
        id: ObjectId,
        to: Zone,
        controller: PlayerId,
        registry: &crate::cards::CardRegistry,
    ) -> bool {
        self.move_object_inner(id, to, Some(controller), None, registry)
    }

    /// Returns whether the object actually moved. It is `false` for one of
    /// two reasons: a token that has left the battlefield stays where it is
    /// (CR 111.8), and an entry is deferred because the permanent has a
    /// choice to be made as it enters outstanding (CR 614.12a). A caller
    /// that writes anything about the permanent *after* the move has to
    /// ask, because otherwise it writes
    /// battlefield state onto a card that is still in a graveyard.
    ///
    /// Grimoire of the Dead did exactly that. It returned eleven creatures
    /// under its controller and stamped each one black Zombie; the one that
    /// was an Evil Twin never moved, and was left in its owner's graveyard
    /// carrying the other player as its controller and a Zombie subtype it
    /// had no business having — a CR 108.4 and CR 400.7 violation the
    /// fuzzer reported from fifteen seeds (issues #335-#349).
    pub fn move_object(&mut self, id: ObjectId, to: Zone, registry: &crate::cards::CardRegistry) -> bool {
        self.move_object_inner(id, to, None, None, registry)
    }

    /// Whether putting this card onto the battlefield, under `under` or its
    /// controller, has to wait for that player to choose what it enters as
    /// (CR 614.12a): it is not there yet, has not been asked, and there is
    /// something to ask.
    fn entry_waits_on_copy_choice(&self, id: ObjectId, under: Option<PlayerId>, registry: &crate::cards::CardRegistry) -> bool {
        self.objects.get(&id).is_some_and(|o| o.zone != Zone::Battlefield
            && o.entering_copy_choice == EnterAsCopyChoice::Unasked
            && self.copy_question(id, under.unwrap_or(o.controller), registry).is_some())
    }

    /// Whether putting this card onto the battlefield has to wait for its
    /// controller to choose a name as it enters (CR 614.12a, Nevermore): it
    /// is not there yet and none is chosen. The name chosen is an effect of
    /// the object's own, which it loses as it leaves the battlefield (CR
    /// 400.7), so one that comes back asks again.
    fn entry_waits_on_a_name(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        self.objects.get(&id).is_some_and(|o| o.zone != Zone::Battlefield
            && o.instance_continuous_effects.is_none()
            && registry.get(o.card_id).is_some_and(super::cards::CardBehavior::chooses_as_it_enters))
    }

    /// Put several cards onto the battlefield as one event — "put all
    /// creature cards from all graveyards onto the battlefield".
    ///
    /// They enter at the same moment (CR 603.6a), so a card among them that
    /// chooses what to enter as a copy of chooses from what was on the
    /// battlefield before any of them arrived: a creature entering beside it
    /// is not there to copy (CR 614.12b, 707). This used to move each card
    /// in turn and defer only the Evil Twins, so a Twin was offered the
    /// creatures returning with it, and state-based actions ran between two
    /// Twins' answers with half the batch in — killing a 0/0 Boneyard Wurm
    /// mid-resolution and making the second Twin's Festerhide Boar copy enter
    /// with morbid (#1064, #1065).
    ///
    /// If any member has a copy choice outstanding, none of them moves: each
    /// chooser is queued under the controller it enters for, and the batch
    /// enters once the last answer is recorded
    /// (`replacement::record_entry_choice`). The additions go on with the
    /// entry, so a deferred member gets them too (#1067).
    pub fn put_onto_battlefield_together(
        &mut self,
        objects: Vec<ObjectId>,
        controller: Option<PlayerId>,
        additions: EntryAdditions,
        source_name: &str,
        each: &str,
        summary: Option<&str>,
        registry: &crate::cards::CardRegistry,
    ) {
        let batch = EntryBatch {
            objects, controller, additions,
            source_name: source_name.to_string(),
            each: each.to_string(),
            summary: summary.map(str::to_string),
        };
        let choosers: Vec<ObjectId> = batch.objects.iter().copied()
            .filter(|&id| self.entry_waits_on_copy_choice(id, controller, registry))
            .collect();
        if choosers.is_empty() {
            self.enter_batch(batch, registry);
            return;
        }
        for id in choosers {
            let name = self.obj_name(id);
            self.log(LogLevel::Event, format!("{source_name}: {name} is choosing what to enter as"));
            if !self.pending_entry_choices.contains(&id) {
                self.pending_entry_choices.push(id);
            }
            if let Some(c) = controller {
                self.pending_entry_controllers.insert(id, c);
            }
        }
        self.pending_entry_batches.push(batch);
    }

    /// The batch whose entry `object` belongs to, if one is held, taken out
    /// once no member is still waiting on its choice.
    pub(crate) fn take_ready_entry_batch(&mut self, object: ObjectId) -> Option<Option<EntryBatch>> {
        let i = self.pending_entry_batches.iter().position(|b| b.objects.contains(&object))?;
        let waiting = self.pending_entry_batches[i].objects.iter()
            .any(|id| self.pending_entry_choices.contains(id));
        Some((!waiting).then(|| self.pending_entry_batches.remove(i)))
    }

    /// Every member of a batch onto the battlefield, each with the batch's
    /// additions, and the lines that say so.
    pub(crate) fn enter_batch(&mut self, batch: EntryBatch, registry: &crate::cards::CardRegistry) {
        let EntryBatch { objects, controller, additions, source_name, each, summary } = batch;
        let described: Vec<String> = additions.colors.iter()
            .map(|c| format!("{c:?}").to_lowercase())
            .chain(additions.subtypes.iter().cloned())
            .collect();
        let described = if described.is_empty() { String::new() }
            else { format!(" as a {}", described.join(" ")) };
        // CR 614.12, 616.1: the replacement effects that modify how a
        // permanent enters are those that exist before the event, applied
        // to the event before it happens. So every member's entry is
        // planned on the board as it is now, before any of them moves, each
        // under the player it enters under; then they move, each as planned.
        // Planned as each moved, a member saw the ones moved before it: an
        // Essence of the Wild returned first made the rest copies of
        // itself, a Dearly Departed returned first had left the graveyard
        // and gave the Humans after it no counter, and an Unbreathing Horde
        // counted a creature just given "Zombie" and a Zombie card from
        // another player's graveyard (defect 44 of
        // docs/plans/formal-verification.md).
        let mut plans: Vec<Option<crate::replacement::EnteringPermanent>> = Vec::with_capacity(objects.len());
        for &id in &objects {
            let from = self.objects.get(&id).map(|o| o.zone);
            if from.is_none_or(|z| z == Zone::Battlefield) || self.entry_waits_on_copy_choice(id, controller, registry) {
                plans.push(None);
                continue;
            }
            // Planned as entering under the batch's controller, which the
            // move writes first; put back, the card not having moved yet
            // (CR 108.4).
            let was = self.objects.get(&id).map(|o| o.controller);
            if let (Some(obj), Some(c)) = (self.get_object_mut(id), controller) {
                obj.controller = c;
            }
            plans.push(Some(self.plan_entering(id, from, registry)));
            if let (Some(obj), Some(was)) = (self.get_object_mut(id), was) {
                obj.controller = was;
            }
        }
        let mut entered = 0;
        for (id, plan) in objects.into_iter().zip(plans) {
            let name = self.obj_name(id);
            // A member answered its choice, so nothing defers it any more;
            // its held controller is the batch's.
            self.pending_entry_controllers.remove(&id);
            let moved = self.move_object_inner(id, Zone::Battlefield, controller, plan, registry);
            if !moved || self.get_object(id).is_none_or(|o| o.zone != Zone::Battlefield) {
                continue;
            }
            entered += 1;
            if let Some(obj) = self.get_object_mut(id) {
                for s in &additions.subtypes {
                    if !obj.subtypes.contains(s) {
                        obj.subtypes.push(s.clone());
                    }
                }
                for c in &additions.colors {
                    if !obj.colors.contains(c) {
                        obj.colors.push(*c);
                    }
                }
            }
            self.log(LogLevel::Event, format!("{source_name}: {name} {each}{described}"));
        }
        if let Some(summary) = summary {
            self.log(LogLevel::Event, format!("{source_name}: {entered} {summary}"));
        }
    }

    /// The move, with the entry already planned (`planned`) when it is one
    /// of several made in one event ([`GameState::enter_batch`]).
    fn move_object_inner(
        &mut self,
        id: ObjectId,
        to: Zone,
        under: Option<PlayerId>,
        planned: Option<crate::replacement::EnteringPermanent>,
        registry: &crate::cards::CardRegistry,
    ) -> bool {
        // CR 111.8: a token that has left the battlefield can neither move to
        // another zone nor come back onto it; it stays where it is until the
        // next state-based check, when it ceases to exist. A token copy of
        // Mirror-Mad Phantasm, shuffled into the library and revealed with
        // the rest of it, went on to the graveyard, and an Undead Alchemist
        // made a Zombie of it.
        if self.get_object(id).is_some_and(|o| o.is_token && o.zone != Zone::Battlefield) {
            return false;
        }
        // CR 614.12b: a permanent that chooses what to enter as makes that
        // choice as part of entering — before it is on the battlefield, not
        // from a trigger afterwards. If the choice has not been made, this
        // entry is deferred: the object stays where it is, the engine asks
        // its controller before anyone receives priority, and the answer
        // re-runs this move. Nothing ever sees the permanent on the
        // battlefield as its printed self with the choice outstanding.
        if to == Zone::Battlefield && self.entry_waits_on_copy_choice(id, under, registry) {
            if !self.pending_entry_choices.contains(&id) {
                self.pending_entry_choices.push(id);
            }
            // The control change is part of the entry, so it waits with it.
            // Written now, it would sit on a card in a graveyard, where CR
            // 108.4 says the owner is the controller.
            if let Some(c) = under {
                self.pending_entry_controllers.insert(id, c);
            }
            return false;
        }
        // CR 614.12a: "As [this] enters, choose ..." is chosen "before the
        // permanent enters the battlefield". So the question is asked with
        // the card where it is, and the answer finishes the move
        // (`replacement::finish_entry`). Nevermore was on the battlefield,
        // naming nothing, while its controller chose the name.
        if to == Zone::Battlefield && self.entry_waits_on_a_name(id, registry) {
            if let Some(c) = under {
                self.pending_entry_controllers.insert(id, c);
            }
            let card_id = self.objects.get(&id).map_or(CardId(0), |o| o.card_id);
            if let Some(behavior) = registry.get(card_id) {
                behavior.on_enter_battlefield(self, id, &[], registry);
            }
            // The player it enters under chooses.
            if let (Some(c), Some(AwaitingAction::ResolutionChoice { player, .. })) = (under, &mut self.awaiting_action) {
                *player = c;
            }
            return false;
        }
        if let Some(c) = under {
            if let Some(obj) = self.get_object_mut(id) {
                obj.controller = c;
            }
        }

        // Collect log info before mutating.
        //
        // Every permanent leaving the battlefield is reported, not only a
        // creature. The gate here used to be `obj.power.is_some()`, so an
        // Aura, an Equipment, a land or any other noncreature permanent
        // changed zone in complete silence: two Claustrophobias put into their
        // owner's graveyard by CR 704.5m produced not one line between them,
        // and a player replaying the log — or an LLM seat reading it — could
        // not tell the Auras were gone (issue #358). The SBA that moves them
        // is one of half a dozen routes off the battlefield, which is why the
        // line belongs here and not in `sba.rs`.
        //
        // Only a creature "dies" (CR 700.4); everything else is put into a
        // graveyard.
        let leaving = self.objects.get(&id)
            .is_some_and(|obj| obj.zone == Zone::Battlefield) && to != Zone::Battlefield;
        let is_creature = leaving && self.is_creature(id, registry);
        let log_msg = leaving.then(|| {
            let dest = match (to, is_creature) {
                (Zone::Graveyard, true) => "died",
                (Zone::Graveyard, false) => "was put into its owner's graveyard",
                (Zone::Exile, _) => "was exiled",
                // A bounce read "left the battlefield", which a reader could
                // not tell from any other zone change, while the card was in
                // a hand to be cast again next turn (#707). A move to a
                // library is still the generic line: every card that does it
                // says where in the library, which this cannot.
                (Zone::Hand, _) => "was returned to its owner's hand",
                _ => "left the battlefield",
            };
            // With the id, like the lines around it: a sweeper's four
            // "Unruly Mob died" were indistinguishable from each other and
            // from the triggers they produced (issue #326).
            format!("{} {}", self.obj_name(id), dest)
        });

        if let Some(msg) = log_msg {
            self.log(LogLevel::Event, msg);
        }

        let from = self.objects.get(&id).map(|o| o.zone);
        // A library's order is kept alongside the zone, so leaving the library
        // means leaving that order too. Doing it here rather than at the call
        // site is the only way it cannot be forgotten: a card left listed in a
        // library it is no longer in is drawn as a card that isn't there.
        if from == Some(Zone::Library) {
            let owner = self.objects.get(&id).map_or(PlayerId(0), |o| o.owner);
            self.get_player_mut(owner).library_order.retain(|&other| other != id);
        }
        // The same for the graveyard's own order (CR 404.2), kept here for
        // the same reason: a pile that is only ordered when someone remembers
        // to order it is not a pile.
        {
            let owner = self.objects.get(&id).map_or(PlayerId(0), |o| o.owner);
            if from == Some(Zone::Graveyard) && to != Zone::Graveyard {
                self.get_player_mut(owner).graveyard_order.retain(|&other| other != id);
            }
            if to == Zone::Graveyard && from != Some(Zone::Graveyard) {
                let pile = &mut self.get_player_mut(owner).graveyard_order;
                pile.retain(|&other| other != id);
                pile.push(id);
            }
        }
        // Capture controller before any mutation: CR 603.10c requires LTB
        // triggers to be controlled by whoever controlled the permanent
        // immediately before it left the battlefield.
        let pre_move_controller = self.objects.get(&id).map(|o| o.controller);
        // A mill emits `CreatureCardMilled`, and both facts have to be read
        // before the move: `is_creature` consults the battlefield-shaped
        // characteristics layer, and the library the card left is its owner's.
        let owner_before_move = self.objects.get(&id).map_or(PlayerId(0), |o| o.owner);
        let was_creature = self.is_creature(id, registry);

        // A tracked mid-resolution spell that leaves the stack (moved by a
        // pending-effect handler, or entering the battlefield as a
        // permanent) no longer needs engine cleanup.
        if self.resolving_spell == Some(id) && to != Zone::Stack {
            self.resolving_spell = None;
        }

        // CR 616.1: replacement effects are applied against the game state as
        // it was BEFORE the event, so the whole entering event is worked out
        // here rather than after the zone change. Unbreathing Horde entering
        // from the graveyard counts itself precisely because it is still in
        // the graveyard at this moment.
        // Asked once and carried, because the same question decides both
        // halves of entering: whether the event is planned here (before the
        // move, per CR 616.1) and whether the plan is applied below. Written
        // out twice, the two could disagree — and a looser copy here plans an
        // entry for a card going to a graveyard, running every replacement
        // effect in the game against an event that is not happening.
        let is_entering = to == Zone::Battlefield
            && from.is_some_and(|z| z != Zone::Battlefield);
        let entering = if is_entering {
            Some(match planned {
                Some(plan) => plan,
                None => self.plan_entering(id, from, registry),
            })
        } else {
            None
        };

        // CR 400.7 / 712.8a: a permanent leaving the battlefield becomes a new
        // object printed as its front face. Its name and base P/T have to come
        // back from the registry, and that lookup needs `&self`, so it happens
        // before the mutable borrow below. For a copy, "printed" means the card
        // it was before the copy effect — which `printed_as` remembers.
        //
        // `leaving`, not `to != Zone::Battlefield`: the only place this value
        // is read is inside the block guarded by "left the battlefield", so
        // the loose condition here was a second, weaker reading of the same
        // question (#548).
        if leaving {
            if let Some(was) = self.departing(id, registry) {
                self.departed.push(was);
            }
        }
        let printed_reset: Option<(String, Option<i32>, Option<i32>)> =
            if leaving && self.get_object(id).is_some_and(|o| !o.is_token) {
                self.get_object(id).and_then(|o| {
                    let printed_card = o.printed_as.unwrap_or(o.card_id);
                    let name = registry.printed_name(printed_card, false)?;
                    let (power, toughness) = registry.printed_pt(printed_card, false)?;
                    Some((name.to_string(), power, toughness))
                })
            } else {
                None
            };

        // CR 400.7: what enters is a new object, which has dealt no damage.
        // An Abattoir Ghoul that died and came back gained life for a
        // creature its earlier self had damaged.
        //
        // Nor is it the Gutter Grime that created an Ooze: "if Gutter Grime
        // leaves the battlefield, the power and toughness of each Ooze token
        // it created will become 0", and the Grime recast later, whose
        // counters are other Oozes', does not make them larger again.
        //
        // Nor is it what was attached to its earlier self: a Mirror-Mad
        // Phantasm shuffled into the library and put back from there within
        // one resolution has none of the Auras and Equipment it had. The
        // Equipment comes off here; an Aura attached to nothing is put into
        // its owner's graveyard as state-based actions are next checked
        // (704.5m), and its going says so. They used to stay where they
        // were, the host's id being the same.
        if is_entering {
            let mut left_behind = Vec::new();
            for other in self.objects.values_mut() {
                if other.attached_to == Some(id) {
                    left_behind.push(other.id);
                }
                other.damaged_by.retain(|&source| source != id);
                if other.card_state.get(crate::cards::PT_DEFINED_BY) == Some(&id) {
                    other.card_state.remove(crate::cards::PT_DEFINED_BY);
                }
            }
            for attachment in left_behind {
                if self.is_equipment(attachment, registry) {
                    self.unattach(attachment);
                } else if let Some(aura) = self.get_object_mut(attachment) {
                    aura.attached_to = None;
                }
            }
        }

        if let Some(obj) = self.objects.get_mut(&id) {
            let from = obj.zone;
            obj.zone = to;
            obj.zone_change_count += 1;

            // Reset battlefield-specific state when leaving the battlefield.
            // Note: card_state is NOT cleared here. It's cleared on re-entry,
            // so an ability about the permanent that left reads what
            // `departing` kept of it (Fiend Hunter's "exiled_creature").
            if from == Zone::Battlefield && to != Zone::Battlefield {
                // CR 108.4: a card has a controller only while it represents a
                // permanent or a spell. Off the battlefield its owner acts as
                // its controller, so a stolen creature that dies stops being
                // the thief's — Boneyard Wurm reads its own controller to pick
                // whose graveyard to count, and a card whose controller was
                // never reset counted the wrong one. Last known information is
                // already captured above in `pre_move_controller`.
                obj.last_controller = Some(obj.controller);
                obj.last_transformed = obj.is_transformed;
                obj.last_card_id = Some(obj.card_id);
                obj.controller = obj.owner;
                obj.tapped = false;
                obj.summoning_sick = false;
                // CR 400.7: what comes back is a new object, and a new object
                // has not attacked — even in the same turn.
                obj.attacked_on_turn = None;
                obj.damage_marked = 0;
                obj.dealt_deathtouch_damage = false; obj.damaged_by.clear();
                if let Some(att) = obj.attached_to {
                    obj.card_state.insert("last_attached_to".into(), att);
                }
                obj.attached_to = None;
                // The player-attachment counterpart, for Curses. Without this
                // a Curse kept `attached_to_player` in the graveyard, so any
                // effect returning it to the battlefield would re-attach it to
                // that player with no targeting and no consent. The value is
                // kept alongside as last known information — a Curse's upkeep
                // trigger already on the stack still knows whom it cursed.
                obj.last_attached_to_player = obj.attached_to_player;
                obj.attached_to_player = None;
                obj.counters.clear();
                obj.regeneration_shields = 0;
                // CR 400.7 with 602.5b/606.3: the record of which of this
                // permanent's abilities were used this turn belongs to the
                // object that leaves; what comes back has used nothing. It
                // was cleared only at turn start, so a Darkthicket Wolf or a
                // planeswalker that used its ability and died stayed locked
                // out after a same-turn reanimation.
                obj.abilities_activated_this_turn.clear();
                // CR 400.7: a permanent that changes zones becomes a new object
                // with no memory of what happened to the old one. For a
                // non-token card the printed characteristics live in the
                // registry, so these object-level vectors hold only what an
                // effect granted at runtime — Olivia Voldaren's "Vampire",
                // Grimoire of the Dead's "Zombie" and black. Those must not
                // follow the card into the graveyard and back onto the
                // battlefield. Tokens are the exception: their object-level
                // fields ARE their printed characteristics.
                //
                // This runs before the CR 712.8a revert below, which writes the
                // front face onto a transformed DFC's object and would
                // otherwise be wiped by the clear.
                // `card_types` and `keywords` are written by the two copy
                // paths (`become_copy_of`, Evil Twin's copy handler), so they
                // are runtime grants too: a dead Evil Twin that had copied
                // Manor Gargoyle answered "artifact" from the graveyard, and
                // a reanimation brought the copied types and keywords back.
                // The legendary flag is the same kind of cache — set by the
                // resolve path or a copy — and follows the printed card on
                // the way out (CR 400.7).
                if !obj.is_token {
                    obj.subtypes.clear();
                    obj.colors.clear();
                    obj.card_types.clear();
                    obj.keywords.clear();
                    obj.is_legendary = false;
                }
                // A copy stops being a copy: `card_id` is what makes it one, so
                // restore the card it is printed as. Otherwise an Evil Twin
                // that died carried the copied creature's identity into the
                // graveyard, and reanimating it ran that creature's ETB
                // handler instead of its own — it came back as a permanent
                // copy that could never offer its own choice again.
                //
                // A token has no printed self to go back to (CR 111.1), and
                // handing it a card's id on its way out makes it claim to be
                // that card for as long as it exists -- which is until the
                // next state-based action pass (CR 111.7), but the death
                // line and the LTB triggers read it in that window.
                if !obj.is_token {
                    if let Some(printed) = obj.printed_as.take() {
                        obj.card_id = printed;
                        // Nor does it keep a size it copied from an Ooze of
                        // Gutter Grime's.
                        obj.card_state.remove(crate::cards::PT_DEFINED_BY);
                    }
                    obj.copied_ability = None;
                    obj.token_face = None;
                }
                // CR 712.8a: a DFC off the battlefield has only its front
                // face. Clearing `is_transformed` does most of it — every
                // characteristics accessor resolves through `face_data`, which
                // reads that flag. What has no registry lookup behind it is
                // `name` and the printed P/T, so those are written back from
                // the printed card, which is where a copy left them.
                obj.is_transformed = false;
                if let Some((name, power, toughness)) = printed_reset {
                    obj.name = name;
                    obj.power = power;
                    obj.toughness = toughness;
                }
                obj.instance_continuous_effects = None;
                obj.instance_oracle_text = None;
            }

            // Clear the marks left by a cast when moving back to hand or
            // library (e.g. Runic Repetition returns an exiled flashback card
            // to hand). They are set during cast and would otherwise persist.
            if matches!(to, Zone::Hand | Zone::Library) {
                obj.cast_with_flashback = false;
                obj.cast_from_zone = None;
            }

            // CR 107.3b: X is a value chosen for one particular cast. It means
            // something in exactly two places — on the stack while that cast is
            // resolving, and on the permanent that cast produced — and nowhere
            // else. A permanent that leaves and comes back is a new object that
            // was never cast at all (CR 400.7), so its X is 0.
            //
            // Without this, Mikaeus, the Lunarch cast for X=5, killed, and
            // reanimated came back with five +1/+1 counters: `x_value` sat on
            // the object through the graveyard and its enters-with-counters
            // replacement read it again on the way back in.
            if !matches!(to, Zone::Battlefield | Zone::Stack) {
                obj.x_value = None;
            }

            // Set summoning sickness and clear stale state when entering the battlefield.
            if to == Zone::Battlefield && from != Zone::Battlefield {
                obj.card_state.clear();
                obj.last_attached_to_player = None;
                obj.summoning_sick = true;
                // CR 110.2a: whoever put it onto the battlefield is its
                // controller by default, and stays so under every control
                // effect that later ends.
                obj.base_controller = obj.controller;
            }

            // CR 400.7: leaving the battlefield makes this a new object, and a
            // new object has not been asked what to enter as. An Evil Twin
            // that entered as a copy, died, and is reanimated chooses again —
            // and one whose controller declined must not stay declined for the
            // rest of the game.
            if to != Zone::Battlefield {
                obj.entering_copy_choice = EnterAsCopyChoice::Unasked;
            }
        }

        // CR 506.4c: a creature that leaves the battlefield is removed from
        // combat. The damage step tolerates this on its own (it snapshots the
        // combat state and skips creatures the live state no longer lists),
        // but the live state must actually drop the id: object ids survive
        // zone changes, so a dead blocker left in `blocker_assignments`
        // becomes whatever that id is next — Grimoire of the Dead reanimating
        // a dead blocker mid-combat under the attacking player produced a
        // "blocker" the defending player didn't control.
        if from == Some(Zone::Battlefield) && to != Zone::Battlefield {
            self.remove_from_combat(id);
        }


        // CR 400.7: a card granted flashback is a new object wherever it
        // goes, and the grant is not the new object's. The one exception is
        // the spell it became by being cast (400.7g), which has flashback
        // until it leaves the stack (Runic Repetition, 2011-09-22: "An effect
        // that gives flashback to an instant or sorcery card in your
        // graveyard stops applying once that card has left the stack."). Ids
        // survive zone changes, so a grant left behind let a Think Twice
        // flashed back, returned to hand and cast again be flashed back once
        // more at the granted cost, and showed the card in exile as having it.
        if matches!(from, Some(Zone::Graveyard | Zone::Stack)) && from != Some(to)
            && !(from == Some(Zone::Graveyard) && to == Zone::Stack)
        {
            self.until_end_of_turn.retain(|e| !matches!(e, TemporaryEffect::GrantFlashback { target, .. } if *target == id));
        }

        // CR 400.7: when a permanent leaves the battlefield it becomes a new
        // object. End any until-end-of-turn effect attached to it, so a
        // same-turn return reusing this ObjectId is a clean object rather than
        // inheriting stale buffs/grants/control changes.
        if from == Some(Zone::Battlefield) && to != Zone::Battlefield {
            self.until_end_of_turn.retain(|e| until_eot_object_target(e) != Some(id));
            // The same rule for "for as long as" control effects. Object ids
            // survive zone changes, so an entry left behind for a stolen
            // creature that died named whatever came back under that id — a
            // reanimated creature (Grimoire of the Dead, under its thief) was
            // handed to its original controller when the thief's source later
            // left. The source side stays: `expire_control_effects` needs the
            // entry to hand the permanent back when the source leaves.
            self.control_effects.retain(|c| c.object != id);
            // A layer-7b set-P/T effect is on the permanent, so it ends with
            // it (CR 400.7). The exchanged toughness used to be written into
            // the printed field and followed the card to the graveyard.
            self.set_pt_effects.retain(|e| e.object != id);
        }

        // Emit zone-change events outside the mutable borrow. Every move is
        // announced (CR 400.7) — a library reorder included, since it counts
        // as a zone change here — so a ledger can pair each change of zone
        // with the verb that caused it.
        if let Some(from_zone) = from {
            self.events.push(crate::events::GameEvent::ObjectMoved { object: id, from: from_zone, to });
            if from_zone == Zone::Battlefield && to != Zone::Battlefield {
                self.events.push(crate::events::GameEvent::LeftBattlefield {
                    object: id,
                    to,
                    last_controller: pre_move_controller.unwrap_or(PlayerId(0)),
                });
            }
            // Library to graveyard is a mill (CR 701.13a), and being one is a
            // property of the zone change, not of the caller having remembered
            // a helper. It used to be emitted by `engine::mill_one` alone, and
            // four cards moved library cards to the graveyard by hand —
            // Trepanation Blade milling the *defending* player, which is
            // exactly whose graveyard Undead Alchemist watches ("whenever a
            // creature card is put into an opponent's graveyard from their
            // library"). Whether a watcher cares is the collector's decision.
            if from_zone == Zone::Library && to == Zone::Graveyard && was_creature {
                self.events.push(crate::events::GameEvent::CreatureCardMilled {
                    object: id,
                    milled_player: owner_before_move,
                });
            }
            if is_entering {
                // Worked out before the move; applied now, before
                // EnteredBattlefield is emitted, so nothing observes a window
                // in which the permanent is untapped or missing its counters.
                if let Some(entering) = entering {
                    self.apply_entering(&entering, registry);
                }

                let controller = self.get_object(id).map_or(PlayerId(0), |o| o.controller);
                self.events.push(crate::events::GameEvent::EnteredBattlefield {
                    object: id,
                    controller,
                });
            }
        }
        true
    }




    /// Work out how a permanent will enter the battlefield, after every
    /// applicable replacement effect (CR 614).
    ///
    /// Separate from applying it because CR 616.1 evaluates replacements
    /// against the game state *before* the event — for something changing
    /// zones, that means before the move. Unbreathing Horde entering from the
    /// graveyard counts itself for exactly this reason.
    fn plan_entering(
        &mut self,
        id: ObjectId,
        from: Option<Zone>,
        registry: &crate::cards::CardRegistry,
    ) -> crate::replacement::EnteringPermanent {
        let controller = self.get_object(id).map_or(PlayerId(0), |o| o.controller);
        crate::replacement::for_entering(
            self,
            crate::replacement::EnteringPermanent {
                object: id,
                from,
                controller,
                tapped: false,
                counters: Vec::new(),
                copy_of: None,
            },
            registry,
        )
    }

    /// Apply a planned entering event: become a copy, gain counters, arrive
    /// tapped. Runs once the object is on the battlefield but before
    /// `EnteredBattlefield` is emitted, so nothing observes a window in which
    /// the permanent is untapped or missing its counters.
    fn apply_entering(
        &mut self,
        entering: &crate::replacement::EnteringPermanent,
        registry: &crate::cards::CardRegistry,
    ) {
        let id = entering.object;
        if let Some(copy) = entering.copy_of {
            self.become_copy_of(id, copy, registry);
        }
        // CR 614.1c: the counters are there the instant the permanent enters,
        // and the count is the whole card for Mikaeus ("enters with X +1/+1
        // counters") and Unbreathing Horde. The log said nothing about them,
        // so a permanent entering with 0 counters — a 0/0 that dies to CR
        // 704.5f at the next SBA check — was recorded as "resolved" then
        // "died" with no cause anywhere in between (issue #299). A card whose
        // replacement does not apply at all (Somberwald Spider with no
        // creature dead this turn) records no entry, and so still says
        // nothing.
        for (counter_type, count) in &entering.counters {
            if *count > 0 {
                self.add_counters_quiet(id, *counter_type, *count);
            }
        }

        if !entering.counters.is_empty() {
            let name = self.obj_name(id);
            let what = entering.counters.iter()
                .map(|(t, n)| format!("{n} {t} counter{}", if *n == 1 { "" } else { "s" }))
                .collect::<Vec<_>>()
                .join(", ");
            self.log(LogLevel::Info, format!("{name} enters with {what}"));
        }
        if entering.tapped {
            self.arrives_tapped(id);
            let name = self.obj_name(id);
            self.log(LogLevel::Info, format!("{name} enters tapped"));
        }
    }

    /// Give `dest` the copiable values of the permanent `source` (CR 706.2).
    ///
    /// Copiable values are what is printed on the card *as modified by other
    /// copy effects* — not what non-copy effects have since done to it. That
    /// distinction is exactly the face-data / object-vector split: the
    /// `printed_*` accessors read the face when there is one and fall back to
    /// the object only for a token, which has none. Reading the object
    /// vectors directly would copy Olivia Voldaren's granted "Vampire" and
    /// Grimoire of the Dead's granted black, which the Evil Twin ruling says
    /// a copy does not get.
    ///
    /// Taking the *permanent* rather than a `CardId` is what makes a copy of
    /// a copy right: an object that is itself a copy carries the copied
    /// card's id, so its copiable values are read straight off it.
    ///
    /// An ability a copy effect gave the source is among those values, and
    /// one this effect gives ("except it has ...") is among the copy's (CR
    /// 707.9a); so is one the effect that created a token gave it to define
    /// its power and toughness (111.3).
    pub(crate) fn become_copy_of(
        &mut self,
        dest: ObjectId,
        copy: crate::replacement::EntersAsCopy,
        registry: &crate::cards::CardRegistry,
    ) {
        let source = copy.of;
        let Some(src) = self.get_object(source) else { return };
        let copied_ability = copy.except.or(src.copied_ability);
        // The ability that defines a token's size, if it has one, is copied
        // too (CR 201.5a), as `create_token_copy` has it.
        let pt_defined_by = src.card_state.get(crate::cards::PT_DEFINED_BY).copied();
        let source_card = src.card_id;
        // CR 707.8: copying a transformed permanent copies the face that is
        // up, and the copy shows that face.
        let transformed = src.is_transformed;
        // Legendary is copiable (CR 707.2): the object flag, or the printed
        // supertype when nothing has set one.
        let legendary = src.is_legendary
            || self.face_supertypes(source, registry).contains(&crate::types::Supertype::Legendary);
        let name = self.name_of(source, registry);
        let (power, toughness) = self.printed_pt_of(source, registry);
        let keywords = self.printed_keywords_of(source, registry);
        let card_types = self.printed_card_types_of(source, registry);
        let subtypes = self.printed_subtypes_of(source, registry);
        let colors = self.printed_colors_of(source, registry);
        let oracle_text = self.face_data(source, registry).map(|d| d.oracle_text.clone());
        // A token of no card has no face in the registry, and what it is
        // printed as is on it: on what copies it too, or what copies the
        // copy found the face the copy was made with (CR 707.3).
        let token_face = self.face_data(source, registry).is_none().then(|| TokenFace {
            name: name.clone(), power, toughness, colors: colors.clone(), keywords: keywords.clone(),
            card_types: card_types.clone(), subtypes: subtypes.clone(),
        });

        let old_name = self.get_object(dest).map(|o| o.name.clone()).unwrap_or_default();
        if let Some(obj) = self.get_object_mut(dest) {
            // CR 706.2: `card_id` is what every ability, trigger and
            // replacement lookup reads, so it is what makes this object a
            // copy. The card it is printed as goes into `printed_as`, which
            // is where `move_object` looks to give the printed card back on
            // the way out.
            if obj.card_id != source_card {
                obj.printed_as = Some(obj.card_id);
                obj.card_id = source_card;
            }
            obj.copied_ability = copied_ability;
            if token_face.is_some() {
                obj.token_face = token_face;
            }
            // It has the size-defining ability of what it copies and not its
            // own: an Ooze that enters as a copy of Essence of the Wild is a
            // 6/6 and counts no slime.
            match pt_defined_by {
                Some(by) => obj.card_state.insert(crate::cards::PT_DEFINED_BY.to_string(), by),
                None => obj.card_state.remove(crate::cards::PT_DEFINED_BY),
            };
            obj.name.clone_from(&name);
            obj.power = power;
            obj.toughness = toughness;
            obj.colors = colors;
            obj.card_types = card_types;
            obj.subtypes = subtypes;
            obj.keywords = keywords;
            obj.is_legendary = legendary;
            obj.is_transformed = transformed;
            // The copy has no instance effects of its own: whatever the
            // pre-copy object was given is gone, and the copied card's static
            // abilities come from its face (CR 706.2).
            obj.instance_continuous_effects = None;
            obj.instance_oracle_text = oracle_text;
        }
        let pt = match (power, toughness) {
            (Some(p), Some(t)) => format!(" ({p}/{t})"),
            _ => String::new(),
        };
        self.log(LogLevel::Event, format!("{old_name} enters as a copy of {name}{pt}"));
    }

    /// Get an object by ID.
    #[must_use]
    pub fn get_object(&self, id: ObjectId) -> Option<&GameObject> {
        self.objects.get(&id)
    }

    /// Return "`CardName` (#id)" for use in log messages.
    ///
    /// The id is already in it. Appending another one — `format!("{} (#{})",
    /// state.obj_name(id), id.0)` — is what three of the callers here did, and
    /// in a comma-joined list of targets the result reads as two entries:
    /// "target Grizzly Bears (#74) (#74) is illegal" is a partial fizzle
    /// (CR 608.2b, second sentence) wearing the shape of a full one (issue
    /// #356). Log lines name an object by calling this and nothing else.
    #[must_use]
    pub fn obj_name(&self, id: ObjectId) -> String {
        let name = self.as_last_known(id).map_or_else(|| "?".into(), |o| o.name.clone());
        format!("{} (#{})", name, id.0)
    }

    /// Get a mutable reference to an object by ID.
    pub fn get_object_mut(&mut self, id: ObjectId) -> Option<&mut GameObject> {
        self.objects.get_mut(&id)
    }

    /// Get a player by ID.
    #[must_use]
    pub fn get_player(&self, id: PlayerId) -> &PlayerState {
        &self.players[id.0 as usize]
    }

    /// Get a mutable reference to a player by ID.
    pub fn get_player_mut(&mut self, id: PlayerId) -> &mut PlayerState {
        &mut self.players[id.0 as usize]
    }

    /// Get all objects in a zone owned/controlled by a player.
    /// For Library/Hand/Graveyard: filter by owner (per rule 400.3).
    /// For Battlefield: filter by controller.
    #[must_use]
    pub fn objects_in_zone(&self, zone: Zone, player: PlayerId) -> Vec<&GameObject> {
        // CR 404.2: a graveyard is an ordered pile, and its order is arrival
        // order — not the order the cards happened to be created in when the
        // decklist was built, which is what id order gives (issue #222).
        // Anything not in the recorded pile (a card put there by a path that
        // predates the order) comes after what is, by id. Every other zone
        // has no order of its own here, and is given no pile.
        //
        // The order is `mtg_kernel::zones::zone_order`'s, proved there for
        // every board. It is handed every object, in id order (the map is
        // ordered by id, and its keys are distinct, as the kernel requires).
        //
        // With no pile, what it lists (the members not in the pile, in the
        // order they were handed) is the members in id order, which is a
        // scan of the map: every zone but a graveyard is listed so, into a
        // list allocated at the most it can hold, with no lists of every
        // object's id and membership built first for a proof to follow.
        if zone != Zone::Graveyard {
            let mut members = Vec::with_capacity(self.objects.len());
            for obj in self.objects.values() {
                if in_zone_of(obj, zone, player) {
                    members.push(obj);
                }
            }
            return members;
        }
        let all: Vec<&GameObject> = self.objects.values().collect();
        let ids: Vec<u64> = all.iter().map(|obj| obj.id.0).collect();
        let members: Vec<bool> = all.iter().map(|obj| in_zone_of(obj, zone, player)).collect();
        let pile: Vec<u64> = self.get_player(player).graveyard_order.iter().map(|id| id.0).collect();
        mtg_kernel::zones::zone_order(&ids, &members, &pile).into_iter().map(|k| all[k]).collect()
    }

    /// Every object in the game, in object-id order.
    ///
    /// A scan that stops at the first match, or whose result is offered to a
    /// player as a list, has to see the objects in an order the game fixes,
    /// or a replay of the same game gives a different answer. Anything that
    /// cares about order goes through this or through `objects_in_zone` /
    /// `all_objects_in_zone`, which list the same way.
    /// `card_data_invariants::nothing_iterates_the_object_map_in_map_order`
    /// keeps card code out of the raw map. The map is ordered by id
    /// (`ObjectMap`), so its own order is this one.
    #[must_use]
    pub fn objects_in_id_order(&self) -> Vec<&GameObject> {
        self.objects.values().collect()
    }

    /// Every object, in id order, as [`Self::objects_in_id_order`] lists
    /// them, with no list built.
    pub fn each_object(&self) -> impl Iterator<Item = &GameObject> + '_ {
        self.objects.values()
    }

    /// The ids of every object in `zone`, whoever's, that `keep` accepts, in
    /// id order as [`Self::all_objects_in_zone`] lists them, into a list
    /// allocated at the most it can hold, with no list of the zone built
    /// first: [`Self::count_in_zone`] says why.
    #[must_use]
    pub fn all_ids_in_zone(&self, zone: Zone, mut keep: impl FnMut(&GameObject) -> bool) -> Vec<ObjectId> {
        let mut ids = Vec::with_capacity(self.objects.len());
        for obj in self.objects.values() {
            if obj.zone == zone && keep(obj) {
                ids.push(obj.id);
            }
        }
        ids
    }

    /// Get all objects in a zone (regardless of player), in id order.
    #[must_use]
    pub fn all_objects_in_zone(&self, zone: Zone) -> Vec<&GameObject> {
        // Allocated at the most it can hold, as `objects_in_zone` says why.
        let mut result = Vec::with_capacity(self.objects.len());
        for obj in self.objects.values() {
            if obj.zone == zone {
                result.push(obj);
            }
        }
        result
    }

    /// How many of `player`'s objects in `zone` `keep` accepts: the count
    /// of `objects_in_zone(zone, player)` filtered by `keep`, with no list
    /// built. A count has no order to keep, and a proof reads that list's
    /// entries as pointers that could be any object's, as many as who
    /// holds each decides: comparing subtypes through them ran out of
    /// memory (Bloodline Keeper's five Vampires).
    #[must_use]
    pub fn count_in_zone(&self, zone: Zone, player: PlayerId, mut keep: impl FnMut(&GameObject) -> bool) -> usize {
        self.objects.values().filter(|obj| in_zone_of(obj, zone, player) && keep(obj)).count()
    }

    /// Whether any of `player`'s objects in `zone` is one `want` accepts,
    /// as [`Self::count_in_zone`] counts them: an answer with no order
    /// either (a check land's Mountain or Plains).
    #[must_use]
    pub fn any_in_zone(&self, zone: Zone, player: PlayerId, mut want: impl FnMut(&GameObject) -> bool) -> bool {
        self.objects.values().any(|obj| in_zone_of(obj, zone, player) && want(obj))
    }

    /// The ids of `player`'s objects in `zone` that `keep` accepts, in the
    /// order `objects_in_zone` lists them, into a list allocated at the
    /// most it can hold (as `helpers::ids_where` says why). Every zone but
    /// a graveyard is listed in id order, so there the objects are scanned
    /// as they are, with no list of the zone built first, for the reason
    /// [`Self::count_in_zone`] gives.
    #[must_use]
    pub fn ids_in_zone(&self, zone: Zone, player: PlayerId, mut keep: impl FnMut(&GameObject) -> bool) -> Vec<ObjectId> {
        let mut ids = Vec::with_capacity(self.objects.len());
        if zone == Zone::Graveyard {
            for obj in self.objects_in_zone(zone, player) {
                if keep(obj) {
                    ids.push(obj.id);
                }
            }
        } else {
            for obj in self.objects.values() {
                if in_zone_of(obj, zone, player) && keep(obj) {
                    ids.push(obj.id);
                }
            }
        }
        ids
    }

    /// Get the next player after the given player (turn order).
    #[must_use]
    pub fn next_player(&self, player: PlayerId) -> PlayerId {
        let next = (player.0 + 1) % u8::try_from(self.players.len()).unwrap_or(u8::MAX);
        PlayerId(next)
    }

    /// Get the opponent in a 2-player game.
    #[must_use]
    pub fn opponent(&self, player: PlayerId) -> PlayerId {
        self.next_player(player)
    }

    /// Number of alive players.
    #[must_use]
    pub fn alive_player_count(&self) -> usize {
        self.players.iter().filter(|p| !p.lost).count()
    }

    /// Add a log entry.
    pub fn log(&mut self, level: LogLevel, msg: String) {
        self.game_log.push(LogEntry { level, message: msg });
    }

    /// Check if a creature matches a `CreatureFilter`, evaluated from the
    /// perspective of the effect's source permanent.
    ///
    /// `source_id` is that permanent. Most filters need only its controller,
    /// but `ControlledByAttachedPlayer` needs the object itself — a Curse's
    /// "creatures enchanted player controls" is a question about whom the
    /// Curse is on, and there is no answering it from a `PlayerId`. This arm
    /// used to fall back to "creatures controlled by anyone who isn't the
    /// source's controller", with a comment saying so; that is a different
    /// set the moment a Curse is put on the player who controls it, which
    /// "Enchant player" allows.
    #[must_use]
    pub fn matches_filter(
        &self,
        creature_id: ObjectId,
        filter: &crate::types::CreatureFilter,
        source_id: ObjectId,
        source_controller: PlayerId,
        registry: &crate::cards::CardRegistry,
    ) -> bool {
        use crate::types::CreatureFilter;
        let Some(creature) = self.get_object(creature_id) else { return false; };
        match filter {
            CreatureFilter::ControlledByYou => creature.controller == source_controller,
            CreatureFilter::ControlledByOpponent => creature.controller != source_controller,
            CreatureFilter::ControlledByYouToken => creature.controller == source_controller && creature.is_token,
            CreatureFilter::HasSubtype(subtype) => self.has_subtype(creature_id, subtype, registry),
            CreatureFilter::HasCardType(ct) => self.has_card_type(creature_id, *ct, registry),
            CreatureFilter::HasKeyword(kw) => self.has_keyword(creature_id, *kw, registry),
            CreatureFilter::And(filters) => filters.iter().all(|f| self.matches_filter(creature_id, f, source_id, source_controller, registry)),
            CreatureFilter::Or(filters) => filters.iter().any(|f| self.matches_filter(creature_id, f, source_id, source_controller, registry)),
            CreatureFilter::Not(inner) => !self.matches_filter(creature_id, inner, source_id, source_controller, registry),
            CreatureFilter::Attacking => {
                self.combat.as_ref().is_some_and(|c| c.attackers.contains_key(&creature_id))
            }
            CreatureFilter::Blocking => {
                self.combat.as_ref().is_some_and(|c| c.is_blocking(creature_id))
            }
            CreatureFilter::ControlledByAttachedPlayer => {
                self.get_object(source_id)
                    .and_then(|o| o.attached_to_player)
                    .is_some_and(|player| creature.controller == player)
            }
        }
    }

    /// Check if a continuous effect applies to a given creature.
    #[must_use]
    fn effect_applies_to(
        &self,
        creature_id: ObjectId,
        scope: &crate::types::EffectScope,
        source_id: ObjectId,
        source_controller: PlayerId,
        registry: &crate::cards::CardRegistry,
    ) -> bool {
        use crate::types::EffectScope;
        match scope {
            EffectScope::OnSelf => creature_id == source_id,
            EffectScope::Attached => {
                self.get_object(source_id)
                    .and_then(|o| o.attached_to)
                    .is_some_and(|target| target == creature_id)
            }
            EffectScope::Global(filter) => {
                self.matches_filter(creature_id, filter, source_id, source_controller, registry)
            }
            EffectScope::GlobalOther(filter) => {
                creature_id != source_id
                    && self.matches_filter(creature_id, filter, source_id, source_controller, registry)
            }
        }
    }

    /// Total (`power_mod`, `toughness_mod`) applying to a creature.
    ///
    /// The static half is the one walk; the dynamic half is auras whose bonus
    /// is computed from the board (Wreath of Geists' "+X/+X where X is the
    /// number of creature cards in your graveyard"), which no enum variant can
    /// express, so the aura's behavior is asked directly.
    fn continuous_pt_mods(&self, creature_id: ObjectId, registry: &crate::cards::CardRegistry) -> (i32, i32) {
        let (mut power, mut toughness) = (0, 0);
        self.walk_effects(
            creature_id,
            &|e| matches!(e, ContinuousEffect::ModifyPT { .. }),
            registry,
            &mut |e, _| {
                if let ContinuousEffect::ModifyPT { power: p, toughness: t, .. } = e {
                    power += p;
                    toughness += t;
                }
                true
            },
        );
        for source in self.objects.values() {
            if source.zone != Zone::Battlefield || source.attached_to != Some(creature_id) {
                continue;
            }
            if let Some(behavior) = registry.get(source.card_id) {
                if let Some((p, t)) = behavior.dynamic_pt(self, source.id, registry) {
                    power += p;
                    toughness += t;
                }
            }
        }
        (power, toughness)
    }

    /// Visit every continuous effect that applies to `id` and satisfies
    /// `want`, from every source on the battlefield.
    ///
    /// The one walk. `has_effect` and the P/T accumulation are
    /// all this function; before, each was its own loop over `self.objects`,
    /// as were the two that handled conditional effects, and the caller had to
    /// dig the `EffectScope` out of the variant itself and hand it back — the
    /// same six-line closure written eleven times.
    ///
    /// `want` is tested against the *unwrapped* effect and before the
    /// condition, so `When { SelfHasKeyword(..), .. }` is only evaluated by a
    /// query that actually wants what it wraps. That matters: evaluating
    /// conditions eagerly would send `has_keyword` back through itself.
    ///
    /// `visit` receives the effect and the permanent providing it — several
    /// effects are relative to their source's controller — and returns false
    /// to stop the walk.
    pub(crate) fn walk_effects<'a>(
        &'a self,
        id: ObjectId,
        want: &dyn Fn(&crate::types::ContinuousEffect) -> bool,
        registry: &'a crate::cards::CardRegistry,
        visit: &mut dyn FnMut(&'a crate::types::ContinuousEffect, &'a GameObject) -> bool,
    ) {
        #[cfg(test)]
        EFFECT_WALKS.with(|n| n.set(n.get() + 1));
        for source in self.objects.values() {
            if source.zone != Zone::Battlefield {
                continue;
            }
            // Read, not built. This used to call `continuous_effects_of`,
            // which goes through `face_data` to `CardBehavior::card_data` —
            // and that CONSTRUCTS a whole `CardData`, strings and vectors
            // and all, on every call. This loop runs once per object in the
            // game per lookup, `has_keyword` is one such lookup, and a view
            // asks for fifteen keywords per permanent: one view of a
            // 1,000-permanent board built about sixteen million of them and
            // took three seconds, growing with the square of the board
            // (issue #565). The printed effects are now built once at
            // registration and the instance ones are already on the object,
            // so nothing here allocates.
            let printed = registry
                .printed_continuous_effects(source.card_id, source.is_transformed);
            let instance = source.instance_continuous_effects.as_deref().unwrap_or(&[]);
            for effect in printed.iter().chain(instance.iter()) {
                let (inner, condition) = effect.unwrap_condition();
                if !want(inner) {
                    continue;
                }
                let Some(scope) = inner.scope() else { continue };
                if !self.effect_applies_to(id, scope, source.id, source.controller, registry) {
                    continue;
                }
                if let Some(c) = condition {
                    if !self.check_condition(c, source.id, source.controller, registry) {
                        continue;
                    }
                }
                if !visit(inner, source) {
                    return;
                }
            }
        }
    }

    /// Whether any continuous effect matching `want` applies to `id`.
    ///
    /// ```ignore
    /// state.has_effect(id, &|e| matches!(e, ContinuousEffect::PreventAttack { .. }), registry)
    /// ```
    #[must_use]
    pub fn has_effect(
        &self,
        id: ObjectId,
        want: &dyn Fn(&crate::types::ContinuousEffect) -> bool,
        registry: &crate::cards::CardRegistry,
    ) -> bool {
        let mut found = false;
        self.walk_effects(id, want, registry, &mut |_, _| { found = true; false });
        found
    }

    /// Continuous effects provided by permanents `player` controls, with
    /// `When` conditions evaluated.
    ///
    /// Cost effects are keyed to who is casting, not to an `EffectScope`, so
    /// they cannot come through `walk_effects`. Reading them here still means
    /// reading what `continuous_effects_of` returns, the active face's and
    /// the granted ones, in that order — the two cost functions
    /// used to walk `card_data().continuous_effects` directly and so ignored
    /// a transformed permanent's back face and anything granted at runtime.
    ///
    /// Each is handed to `visit` where it lies rather than collected: a list
    /// of their clones, dropped once read, is dropped as every shape of
    /// effect and filter there is in a proof that cannot tell which it holds
    /// (what a spell costs ran out of memory on it). `effects_controlled_by`
    /// collects them.
    pub fn visit_effects_controlled_by(
        &self,
        player: crate::ids::PlayerId,
        registry: &crate::cards::CardRegistry,
        visit: &mut dyn FnMut(&crate::types::ContinuousEffect),
    ) {
        for source in self.objects.values() {
            if source.zone != Zone::Battlefield || source.controller != player {
                continue;
            }
            // Read, not built, as `walk_effects` reads them.
            let printed = registry
                .printed_continuous_effects(source.card_id, source.is_transformed);
            let instance = source.instance_continuous_effects.as_deref().unwrap_or(&[]);
            for effect in printed.iter().chain(instance.iter()) {
                let (inner, condition) = effect.unwrap_condition();
                if condition.is_some_and(|c| !self.check_condition(c, source.id, source.controller, registry)) {
                    continue;
                }
                visit(inner);
            }
        }
    }

    /// [`Self::visit_effects_controlled_by`]'s effects, collected.
    #[must_use]
    pub fn effects_controlled_by(
        &self,
        player: crate::ids::PlayerId,
        registry: &crate::cards::CardRegistry,
    ) -> Vec<crate::types::ContinuousEffect> {
        let mut out = Vec::new();
        self.visit_effects_controlled_by(player, registry, &mut |e| out.push(e.clone()));
        out
    }

    /// Visit each continuous effect that modifies the rules of the game
    /// rather than a permanent — the ones with no `EffectScope` — where it
    /// lies. Conditions are evaluated, so a `When`-wrapped rule
    /// modification is visited only while it holds.
    pub fn visit_global_effects<'a>(
        &'a self,
        registry: &'a crate::cards::CardRegistry,
        visit: &mut dyn FnMut(&'a crate::types::ContinuousEffect),
    ) {
        for source in self.objects.values() {
            if source.zone != Zone::Battlefield {
                continue;
            }
            // Read, not built, as `walk_effects` reads them: a copy of
            // every effect, walked by value, was an `Option` of the whole
            // effect per step, which a proof holds field by field, every
            // variant's every field (a payment from the pool, which asks
            // after Stony Silence at each source, ran out of memory).
            let printed = registry
                .printed_continuous_effects(source.card_id, source.is_transformed);
            let instance = source.instance_continuous_effects.as_deref().unwrap_or(&[]);
            for effect in printed.iter().chain(instance.iter()) {
                let (inner, condition) = effect.unwrap_condition();
                if inner.scope().is_some() {
                    continue;
                }
                if condition.is_some_and(|c| !self.check_condition(c, source.id, source.controller, registry)) {
                    continue;
                }
                visit(inner);
            }
        }
    }

    /// [`Self::visit_global_effects`]'s effects, collected.
    #[must_use]
    pub fn global_effects(&self, registry: &crate::cards::CardRegistry) -> Vec<crate::types::ContinuousEffect> {
        let mut out = Vec::new();
        self.visit_global_effects(registry, &mut |e| out.push(e.clone()));
        out
    }

    /// CR 604.3: the P/T a token's *own* ability defines, when the ability
    /// came from the effect that created it rather than from a card face.
    ///
    /// The engine holds only the link. The token records its creator under
    /// [`crate::cards::PT_DEFINED_BY`] and that object's card says what the
    /// numbers are, so the rule stays on the card that prints it. `None` when
    /// the token carries no such ability, or when its creator has left the
    /// game entirely — the token's own base P/T (0/0) is then the answer,
    /// which is the same one its creator would give with its counters gone.
    fn token_defined_pt(&self, obj: &GameObject, registry: &crate::cards::CardRegistry) -> Option<(i32, i32)> {
        let source_id = *obj.card_state.get(crate::cards::PT_DEFINED_BY)?;
        let source = self.get_object(source_id)?;
        registry.get(source.card_id)?
            .token_dynamic_pt(self, source_id, obj.id, registry)
    }

    /// Get the effective power of a creature, including continuous effects,
    /// dynamic P/T, counters, and "until end of turn" effects.
    #[must_use]
    pub fn effective_power(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Option<i32> {
        let obj = self.get_object(id)?;

        // A token whose own ability defines its P/T (CR 604.3) has no card face
        // to declare `dynamic_pt` on, so the object that created it answers.
        let mut power = if let Some((p, _)) = self.token_defined_pt(obj, registry) {
            p
        } else if let Some(behavior) = registry.get(obj.card_id) {
            // Check if this creature's own card has dynamic P/T (e.g.,
            // Geist-Honored Monk). Only creatures (base P/T set — CDA
            // creatures use the Some(0) sentinel) consult their own
            // dynamic_pt: equipment/aura dynamic_pt contributes to the
            // attached creature, not to the source itself.
            if obj.power.is_some() {
                if let Some((p, _)) = behavior.dynamic_pt(self, id, registry) {
                    p
                } else if obj.is_transformed {
                    // CR 712.8: a transformed permanent has its back face's
                    // characteristics, P/T included. `obj.power` is the front
                    // face's, stamped at creation, so nineteen DFCs each
                    // carried a `dynamic_pt` that did nothing but repeat their
                    // own `back_face_data` — one derived fact written twice,
                    // in two places free to disagree.
                    registry.printed_back_pt(obj.card_id).and_then(|(p, _)| p).or(obj.power)?
                } else {
                    obj.power?
                }
            } else {
                obj.power?
            }
        } else {
            obj.power?
        };

        // Everything below layer-7c-and-friends applies to PERMANENTS: an
        // anthem reads "creatures you control", counters sit on permanents,
        // and until-end-of-turn pumps target permanents (CR 613.1). A card in
        // hand or the graveyard shows its printed P/T plus CDAs only (the
        // dynamic_pt above — CR 604.3 makes those work in every zone). Hand
        // cards used to grow with battlefield anthems (issue #57).
        if obj.zone != Zone::Battlefield {
            return Some(power);
        }

        // Layer 7b: an effect that SETS power (CR 613.4b) applies over the
        // base and under everything that modifies it.
        if let (Some(set), _) = self.set_pt_for(id) {
            power = set;
        }

        // Continuous effects (auras, anthems, debuffs — including dynamic aura P/T).
        let (p_mod, _) = self.continuous_pt_mods(id, registry);
        power += p_mod;

        // The card's OWN "gets +N/+N for each ..." static ability — an
        // ordinary layer-7c modification, so battlefield only, unlike the
        // all-zone CDA dynamic_pt above (issue #105).
        if let Some(behavior) = registry.get(obj.card_id) {
            if let Some((p, _)) = behavior.self_static_pt_mod(self, id, registry) {
                power += p;
            }
        }

        // +1/+1 and -1/-1 counter bonuses.
        power += i32::try_from(*obj.counters.get(&crate::types::CounterType::PlusOnePlusOne).unwrap_or(&0)).unwrap_or(i32::MAX);
        power -= i32::try_from(*obj.counters.get(&crate::types::CounterType::MinusOneMinusOne).unwrap_or(&0)).unwrap_or(i32::MAX);

        // Until-end-of-turn effects.
        for effect in &self.until_end_of_turn {
            match effect {
                TemporaryEffect::ModifyPT { target, power_mod, .. } if *target == id => {
                    power += power_mod;
                }
                TemporaryEffect::ModifyPTWhileSourceInPlay { target, source, power_mod, .. } if *target == id => {
                    if self.get_object(*source).is_some_and(|o| o.zone == Zone::Battlefield) {
                        power += power_mod;
                    }
                }
                _ => {}
            }
        }

        Some(power)
    }

    /// Get the effective toughness of a creature.
    #[must_use]
    pub fn effective_toughness(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Option<i32> {
        let obj = self.get_object(id)?;

        // See `effective_power` — the same CR 604.3 token ability.
        let mut toughness = if let Some((_, t)) = self.token_defined_pt(obj, registry) {
            t
        } else if let Some(behavior) = registry.get(obj.card_id) {
            // Check if this creature's own card has dynamic P/T. Same
            // creature-only guard as effective_power — see comment there.
            if obj.toughness.is_some() {
                if let Some((_, t)) = behavior.dynamic_pt(self, id, registry) {
                    t
                } else if obj.is_transformed {
                    // The back face's printed toughness — see effective_power.
                    registry.printed_back_pt(obj.card_id).and_then(|(_, t)| t).or(obj.toughness)?
                } else {
                    obj.toughness?
                }
            } else {
                obj.toughness?
            }
        } else {
            obj.toughness?
        };

        // Same zone guard as effective_power: only a permanent gets anthem,
        // counter, and until-end-of-turn modifications (CR 613.1); CDAs above
        // already applied in every zone (CR 604.3).
        if obj.zone != Zone::Battlefield {
            return Some(toughness);
        }

        // Layer 7b: an effect that SETS toughness applies over the base and
        // under everything that modifies it (CR 613.4b), which is why a Tree
        // of Redemption exchanged at 5 life with two +1/+1 counters is a 2/7
        // and not a 2/5.
        if let (_, Some(set)) = self.set_pt_for(id) {
            toughness = set;
        }

        let (_, t_mod) = self.continuous_pt_mods(id, registry);
        toughness += t_mod;

        // Own "gets +N/+N for each ..." static ability — see effective_power.
        if let Some(behavior) = registry.get(obj.card_id) {
            if let Some((_, t)) = behavior.self_static_pt_mod(self, id, registry) {
                toughness += t;
            }
        }

        // +1/+1 and -1/-1 counter bonuses.
        toughness += i32::try_from(*obj.counters.get(&crate::types::CounterType::PlusOnePlusOne).unwrap_or(&0)).unwrap_or(i32::MAX);
        toughness -= i32::try_from(*obj.counters.get(&crate::types::CounterType::MinusOneMinusOne).unwrap_or(&0)).unwrap_or(i32::MAX);

        for effect in &self.until_end_of_turn {
            match effect {
                TemporaryEffect::ModifyPT { target, toughness_mod, .. } if *target == id => {
                    toughness += toughness_mod;
                }
                TemporaryEffect::ModifyPTWhileSourceInPlay { target, source, toughness_mod, .. } if *target == id => {
                    if self.get_object(*source).is_some_and(|o| o.zone == Zone::Battlefield) {
                        toughness += toughness_mod;
                    }
                }
                _ => {}
            }
        }

        Some(toughness)
    }

    /// Set a permanent's power and/or toughness to a specific value in layer
    /// 7b (CR 613.4b).
    ///
    /// Writing `obj.power` / `obj.toughness` instead would change the object's
    /// *printed* characteristics, which a copy effect reads (CR 706.2) and a
    /// zone change resets (CR 400.7) — Tree of Redemption's exchange did that,
    /// and both of those readers had to be patched by hand to compensate
    /// (issue #302).
    pub fn set_base_pt(&mut self, object: ObjectId, power: Option<i32>, toughness: Option<i32>) {
        let timestamp = self.next_control_timestamp();
        self.set_pt_effects.push(SetPtEffect { object, power, toughness, timestamp });
    }

    /// The layer-7b value in force for `object`, if any (CR 613.7a: latest
    /// timestamp wins).
    #[must_use]
    fn set_pt_for(&self, object: ObjectId) -> (Option<i32>, Option<i32>) {
        // The latest timestamp for each of the two, and of two with the same
        // timestamp the one set later: what applying them in timestamp order
        // (a stable sort) leaves standing, read off in one pass.
        let mut power: Option<(u64, i32)> = None;
        let mut toughness: Option<(u64, i32)> = None;
        for effect in self.set_pt_effects.iter().filter(|e| e.object == object) {
            if let Some(p) = effect.power {
                if power.is_none_or(|(t, _)| effect.timestamp >= t) {
                    power = Some((effect.timestamp, p));
                }
            }
            if let Some(t) = effect.toughness {
                if toughness.is_none_or(|(ts, _)| effect.timestamp >= ts) {
                    toughness = Some((effect.timestamp, t));
                }
            }
        }
        (power.map(|(_, p)| p), toughness.map(|(_, t)| t))
    }

    /// Check if a creature is prevented from attacking (e.g., by Pacifism).
    #[must_use]
    pub fn can_attack(&self, creature_id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        // Conditional "can't attack" (Bonds of Faith on a non-Human) comes
        // through the same query — one walk, not two.
        !self.has_effect(creature_id, &|e| matches!(e, ContinuousEffect::PreventAttack { .. }), registry)
    }

    /// Whether anything says this creature can't block.
    ///
    /// Both halves: a printed or granted static ability (Vampire Interloper,
    /// Bonds of Faith) and a "can't block this turn" effect (Nightbird's
    /// Clutches, Crossway Vampire). This used to answer only the first, and
    /// `combat::can_block_at_all` scanned `until_end_of_turn` for the second
    /// itself — so the question with the name lived in one place and the
    /// answer in two, and anything that asked `can_block` directly got half of
    /// it.
    #[must_use]
    pub fn can_block(&self, creature_id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        if self.has_effect(creature_id, &|e| matches!(e, ContinuousEffect::PreventBlock { .. }), registry) {
            return false;
        }
        !self.until_end_of_turn.iter().any(|e| matches!(e,
            TemporaryEffect::CantBlock { target } if *target == creature_id))
    }

    /// CR 508.1d: whether an effect requires this creature to attack if able
    /// (Curse of the Nightly Hunt, Furor of the Bitten).
    #[must_use]
    pub fn must_attack(&self, creature_id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        self.has_effect(creature_id, &|e| matches!(e, ContinuousEffect::ForceAttack { .. }), registry)
    }

    /// CR 509.1b: whether an effect makes this creature unblockable outright
    /// (Invisible Stalker). A creature that can only be blocked by certain
    /// creatures is a different rule — see `can_block_attacker`.
    #[must_use]
    pub fn cant_be_blocked(&self, creature_id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        self.has_effect(creature_id, &|e| matches!(e, ContinuousEffect::CantBeBlocked { .. }), registry)
    }

    /// CR 502.2: whether this permanent untaps during its controller's untap
    /// step. False while something holds it down (Claustrophobia).
    #[must_use]
    pub fn untaps_normally(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        !self.has_effect(id, &|e| matches!(e, ContinuousEffect::PreventUntap { .. }), registry)
    }

    /// Which of `wanted` this permanent has, reported to `found` as each is
    /// established. `found` returns `false` to stop the scan.
    ///
    /// One walk of the battlefield's continuous effects for the whole set.
    /// `has_keyword` was the only way in, and a view asks it for fifteen
    /// keywords on every permanent — fifteen walks of every object in the
    /// game where one does, which is most of what building a view of a
    /// large board cost (issue #565).
    ///
    /// A keyword may be reported more than once when two sources grant it;
    /// a caller collecting them deduplicates, and a caller asking about one
    /// stops at the first.
    fn scan_keywords(
        &self,
        creature_id: ObjectId,
        wanted: &[crate::types::Keyword],
        registry: &crate::cards::CardRegistry,
        found: &mut dyn FnMut(crate::types::Keyword) -> bool,
    ) {
        use crate::types::Keyword;
        let Some(obj) = self.get_object(creature_id) else { return };
        if obj.zone != Zone::Battlefield {
            return;
        }

        // Removed until end of turn: not had at all, whatever grants it.
        let removed = |kw: Keyword| {
            self.until_end_of_turn.iter().any(|e| matches!(e,
                TemporaryEffect::RemoveKeyword { target, keyword: k }
                if *target == creature_id && *k == kw))
        };

        // 1. Printed on the active face (the back face when transformed).
        // For a card with a registry entry the registry is authoritative —
        // this avoids returning stale front-face keywords after a transform
        // that did not go through `helpers::apply_transform`.
        //
        // Without one (tokens, anonymous objects) `obj.keywords` is where
        // printed keywords live. Deliberately NOT unioned in for a card
        // that HAS a face, unlike subtypes and colors. Those are granted at
        // runtime by writing the object vector (Olivia Voldaren's
        // "Vampire", Grimoire of the Dead's black), so they have to be
        // unioned. Keywords have a real effects layer instead —
        // `ContinuousEffect::GrantKeyword` and `TemporaryEffect`, below —
        // and nothing grants one by writing here. Unioning would resurrect
        // a stale front-face keyword on a transformed DFC.
        let printed: &[Keyword] = registry
            .printed_keywords(obj.card_id, obj.is_transformed)
            .unwrap_or(obj.keywords.as_slice());
        for &kw in wanted {
            if printed.contains(&kw) && !removed(kw) && !found(kw) {
                return;
            }
        }

        // 2. Granted by a continuous effect: auras with GrantKeyword, anthem
        // keyword grants. Conditional grants ("has lifelink as long as it's
        // a Human") come through here too — `walk_effects` unwraps the
        // condition. This used to be a second, near-identical walk in
        // `has_conditional_keyword`.
        let mut stopped = false;
        self.walk_effects(
            creature_id,
            &|e| matches!(e, ContinuousEffect::GrantKeyword { keyword, .. }
                if wanted.contains(keyword)),
            registry,
            &mut |inner, _source| {
                let ContinuousEffect::GrantKeyword { keyword, .. } = inner else { return true };
                if printed.contains(keyword) || removed(*keyword) {
                    return true;
                }
                if found(*keyword) {
                    return true;
                }
                stopped = true;
                false
            },
        );
        if stopped {
            return;
        }

        // 3. Granted until end of turn.
        for effect in &self.until_end_of_turn {
            if let TemporaryEffect::GrantKeyword { target, keyword } = effect {
                if *target == creature_id
                    && wanted.contains(keyword)
                    && !printed.contains(keyword)
                    && !removed(*keyword)
                    && !found(*keyword)
                {
                    return;
                }
            }
        }
    }

    /// Check if a creature on the battlefield has a given keyword ability.
    /// Checks static card keywords, continuous effect grants, aura grants, and until-EOT grants.
    #[must_use]
    pub fn has_keyword(&self, creature_id: ObjectId, keyword: crate::types::Keyword, registry: &crate::cards::CardRegistry) -> bool {
        let mut has = false;
        self.scan_keywords(creature_id, std::slice::from_ref(&keyword), registry, &mut |_| {
            has = true;
            false
        });
        has
    }

    /// Which of `wanted` this permanent has, in `wanted`'s order.
    ///
    /// The batch form of [`GameState::has_keyword`], for a caller that
    /// wants several — a view asks for fifteen per permanent. One walk
    /// rather than one per keyword; the answers are identical.
    #[must_use]
    pub fn keywords_among(
        &self,
        creature_id: ObjectId,
        wanted: &[crate::types::Keyword],
        registry: &crate::cards::CardRegistry,
    ) -> Vec<crate::types::Keyword> {
        let mut found = Vec::new();
        self.scan_keywords(creature_id, wanted, registry, &mut |kw| {
            if !found.contains(&kw) {
                found.push(kw);
            }
            true
        });
        // In the caller's order, not discovery order: a printed keyword and
        // a granted one arrive in different passes.
        wanted.iter().copied().filter(|kw| found.contains(kw)).collect()
    }

    /// Drop repeats from a described-effect list, keeping the first of each.
    ///
    /// `Vec::dedup` only removes *consecutive* equals, and these lists are
    /// built by walking every permanent on the battlefield, so two sources
    /// of the same effect interleave rather than adjoin: six Bonds of Faith
    /// on one creature produced "can't attack, can't block" six times over,
    /// which on the `i` page overflowed the line and on a model seat's board
    /// would be a token flood.
    fn dedup_described(mut described: Vec<String>) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        described.retain(|d| {
            if seen.contains(d) {
                return false;
            }
            seen.push(d.clone());
            true
        });
        described
    }

    /// Every protection in force on `id`, described (CR 702.16).
    ///
    /// Protection is not a `Keyword` — it lives in `ContinuousEffect` and
    /// `TemporaryEffect` with a filter attached — so no pane could render it
    /// even in principle, while the engine acted on it in three places at
    /// once (issue #243). This is the one reader that turns it back into
    /// something a player can be shown.
    #[must_use]
    pub fn protections_of(
        &self,
        id: ObjectId,
        registry: &crate::cards::CardRegistry,
    ) -> Vec<String> {
        use crate::types::ContinuousEffect;
        let mut out: Vec<String> = Vec::new();
        self.walk_effects(
            id,
            &|e| matches!(e,
                ContinuousEffect::ProtectionFrom { .. } | ContinuousEffect::ProtectionFromSubtype { .. }),
            registry,
            &mut |e, _src| {
                match e {
                    ContinuousEffect::ProtectionFrom { filter, .. } =>
                        out.push(format!("protection from {}", filter.describe())),
                    ContinuousEffect::ProtectionFromSubtype { subtype, .. } =>
                        out.push(format!("protection from {}", crate::types::plural_of(subtype))),
                    _ => {}
                }
                true
            },
        );
        for effect in &self.until_end_of_turn {
            if let TemporaryEffect::GrantProtection { target, filter } = effect {
                if *target == id {
                    out.push(format!("protection from {}", filter.describe()));
                }
            }
        }
        Self::dedup_described(out)
    }

    /// Every continuous effect in force on `id` that restricts or compels
    /// what it may do, described.
    ///
    /// The sibling of [`protections_of`](Self::protections_of), and for the
    /// same reason: these live in `ContinuousEffect` and `TemporaryEffect`
    /// with a scope attached, so no pane could render them even in
    /// principle, while the engine acts on them in combat every turn. A
    /// Bonds of Faith on a non-Human deletes the creature from the legal
    /// attacker and blocker sets — correctly, CR 508.1a/509.1b — and the
    /// declare-attackers prompt is then skipped with no eligible attackers,
    /// so a 2/2 with no marks on it silently stopped being able to attack
    /// and every surface agreed it was fine (issue #504).
    ///
    /// Restrictions only. The P/T and keyword effects a permanent carries
    /// are already visible as its effective P/T and its keyword list; what
    /// is here is what nothing else answers.
    #[must_use]
    pub fn restrictions_of(
        &self,
        id: ObjectId,
        registry: &crate::cards::CardRegistry,
    ) -> Vec<String> {
        use crate::types::ContinuousEffect as CE;
        let mut out: Vec<String> = Vec::new();
        self.walk_effects(
            id,
            &|e| matches!(e,
                CE::PreventAttack { .. } | CE::PreventBlock { .. } | CE::CantBeBlocked { .. }
                | CE::CanOnlyBeBlockedBy { .. } | CE::MinimumBlockers { .. }
                | CE::PreventCombatDamage { .. } | CE::PreventUntap { .. }
                | CE::ForceAttack { .. }),
            registry,
            &mut |e, _src| {
                match e {
                    CE::PreventAttack { .. } => out.push("can't attack".into()),
                    CE::PreventBlock { .. } => out.push("can't block".into()),
                    CE::CantBeBlocked { .. } => out.push("can't be blocked".into()),
                    CE::CanOnlyBeBlockedBy { allowed_blockers, .. } => out.push(
                        format!("can't be blocked except by {}", allowed_blockers.describe())),
                    CE::MinimumBlockers { count, .. } => out.push(
                        format!("can't be blocked except by {count} or more creatures")),
                    CE::PreventCombatDamage { .. } => out.push(
                        "all combat damage it would deal or be dealt is prevented".into()),
                    CE::PreventUntap { .. } => out.push(
                        "doesn't untap during its controller's untap step".into()),
                    CE::ForceAttack { .. } => out.push("attacks each combat if able".into()),
                    _ => {}
                }
                true
            },
        );
        // The timed half, which has no permanent on the battlefield to hint
        // at it — a Nightbird's Clutches on a defender leaves no aura tag and
        // no line anywhere, so it is strictly more invisible than the static
        // case (issue #504).
        for effect in &self.until_end_of_turn {
            if let TemporaryEffect::CantBlock { target } = effect {
                if *target == id {
                    out.push("can't block this turn".into());
                }
            }
        }
        Self::dedup_described(out)
    }

    /// Check if a creature has protection from a given source.
    /// Returns true if the target has protection from the source's subtypes or matches
    /// a `ProtectionFrom` filter. Used for targeting, blocking, and damage prevention.
    #[must_use]
    pub fn has_protection_from(&self, target_id: ObjectId, source_id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        self.protection_set(target_id, registry).covers(self, source_id, registry)
    }

    /// Everything `target_id` has protection from, read off the board once,
    /// to be asked about any number of sources with [`Protections::covers`].
    ///
    /// `has_protection_from` walked the battlefield's effects for every
    /// (target, source) pair it was asked about, and declaring blockers asks
    /// it for every (attacker, blocker) pair — cubic in the board, 27 s for
    /// one decision at 2,000 permanents (#641). The walk depends only on the
    /// protected permanent; only the match depends on the source.
    #[must_use]
    pub fn protection_set<'a>(&'a self, target_id: ObjectId, registry: &'a crate::cards::CardRegistry) -> Protections<'a> {
        use crate::types::ContinuousEffect;
        let mut p = Protections {
            target: target_id,
            target_controller: self.get_object(target_id)
                .map_or(crate::ids::PlayerId(0), |o| o.controller),
            subtypes: Vec::new(),
            statics: Vec::new(),
            grants: Vec::new(),
        };
        self.walk_effects(
            target_id,
            &|e| matches!(e, ContinuousEffect::ProtectionFrom { .. } | ContinuousEffect::ProtectionFromSubtype { .. }),
            registry,
            &mut |e, src_obj| {
                match e {
                    ContinuousEffect::ProtectionFromSubtype { subtype, .. } => p.subtypes.push(subtype),
                    // The filter is read against the granting permanent's
                    // controller, so this keeps the source the walk found it on.
                    ContinuousEffect::ProtectionFrom { filter, .. } =>
                        p.statics.push((filter, src_obj.id, src_obj.controller)),
                    _ => {}
                }
                true
            },
        );
        // Until-end-of-turn protection grants (e.g., Spare from Evil).
        for effect in &self.until_end_of_turn {
            if let TemporaryEffect::GrantProtection { target, filter } = effect {
                if *target == target_id {
                    p.grants.push(filter);
                }
            }
        }
        p
    }

    /// Evaluate an `EffectCondition` for a given controller.
    fn check_condition(&self, condition: &crate::types::EffectCondition, source_id: ObjectId, controller: crate::ids::PlayerId, registry: &crate::cards::CardRegistry) -> bool {
        use crate::types::EffectCondition;
        match condition {
            EffectCondition::YouControlSubtype(subtype) => {
                self.objects.values()
                    .filter(|o| o.zone == Zone::Battlefield && o.controller == controller)
                    .any(|o| self.has_subtype(o.id, subtype, registry))
            }
            EffectCondition::OpponentControlsSubtype(subtype) => {
                let opponent = self.opponent(controller);
                self.objects.values()
                    .filter(|o| o.zone == Zone::Battlefield && o.controller == opponent)
                    .any(|o| self.has_subtype(o.id, subtype, registry))
            }
            EffectCondition::SelfHasKeyword(kw) => {
                // Just ask. This used to re-check `until_end_of_turn` for a
                // `RemoveKeyword` on `kw` first, which `has_keyword` already
                // does as its very first step — two copies of "was this
                // keyword removed this turn", free to disagree, and neither
                // one a guard against the recursion the walk order handles.
                self.has_keyword(source_id, *kw, registry)
            }
            EffectCondition::AttachedHasSubtype(subtype) => {
                // Subtypes are additive: `obj.subtypes` holds only what was
                // granted at runtime (Olivia's "Vampire", Grimoire's "Zombie"),
                // while the creature's printed types live on its active face.
                // Treating a non-empty `obj.subtypes` as the whole truth made a
                // Human that Olivia had turned into a Vampire stop counting as
                // a Human. `has_subtype` unions both, and reads the back face
                // for a transformed DFC.
                self.get_object(source_id)
                    .and_then(|o| o.attached_to)
                    .is_some_and(|target_id| self.has_subtype(target_id, subtype, registry))
            }
            EffectCondition::AttachedLacksSubtype(subtype) => {
                !self.check_condition(&EffectCondition::AttachedHasSubtype(subtype.clone()), source_id, controller, registry)
            }
        }
    }

    /// CR 701.20a: untap a permanent, emitting `Untapped`. Returns whether it
    /// actually became untapped.
    ///
    /// "Only tapped permanents can be untapped", so this is a no-op on an
    /// untapped one — and, as with [`GameState::tap`], a caller that logs the
    /// untap as a fact must branch on the return rather than assert it (issue
    /// #359).
    ///
    /// The one place an *effect* clears `tapped`, so the event is emitted the
    /// same way wherever the untap comes from — the untap step, "Untap target
    /// creature", Grimgrin's activated ability, Village Bell-Ringer's ETB.
    /// Six cards wrote the field by hand and none of them emitted anything;
    /// nothing in this pool watches for an untap yet, and the first card that
    /// does would have seen five sixths of them.
    ///
    /// Not for a permanent *leaving* the battlefield, where the flag is reset
    /// because CR 400.7 makes it a new object rather than because anything
    /// untapped it, and not for one entering tapped, which was never untapped.
    pub fn untap(&mut self, id: ObjectId) -> bool {
        if self.is_new_object(id) {
            return false;
        }
        match self.get_object_mut(id) {
            // CR 110.5, as for `tap`: tapped is a status of permanents, and
            // only a permanent is untapped. Leaving the battlefield clears
            // the flag (`move_object`), so this asks what the rule says
            // rather than relying on every path that writes it.
            Some(obj) if obj.zone == crate::types::Zone::Battlefield && obj.tapped => obj.tapped = false,
            _ => return false,
        }
        self.events.push(crate::events::GameEvent::Untapped { object: id });
        true
    }

    /// Untap `id` as an effect of `source`, and say so: "Spidery Grasp
    /// untaps Grizzly Bears (#49)". `tap_for`'s other half: a card that
    /// untapped something called `untap` and wrote nothing, so the board lost
    /// a `[T]` between two lines that never mentioned it — five creatures at
    /// once under Village Bell-Ringer (#704). Nothing is logged when nothing
    /// was untapped (CR 701.20a, #359).
    pub fn untap_for(&mut self, id: ObjectId, source: &str) -> bool {
        let untapped = self.untap(id);
        if untapped {
            let name = self.obj_name(id);
            self.log(LogLevel::Event, format!("{source} untaps {name}"));
        }
        untapped
    }

    /// Tap a permanent (CR 701.21a), emitting `Tapped`. Returns whether it
    /// actually became tapped.
    ///
    /// "Only untapped permanents can be tapped", so tapping one that is
    /// already tapped does nothing at all — not even an event. That is the
    /// half a bare `obj.tapped = true` gets wrong: the field is already true,
    /// so the write is invisible, but the event it should not have sent is
    /// not.
    ///
    /// The return value is the other half. A caller that writes a log line
    /// *asserting the tap* must branch on it, exactly as `resolve_card_effect`
    /// branches on `DestroyResult`: a second Claustrophobia on a creature the
    /// first one is already holding down logged "Claustrophobia taps enchanted
    /// creature" about a tap that did not happen, and a player replaying the
    /// log cannot tell that case from the real one (issue #359). A caller that
    /// only wants the permanent tapped can ignore it.
    ///
    /// This is for a permanent *becoming* tapped. A permanent that arrives on
    /// the battlefield tapped was never untapped there and is not tapped by
    /// anything — see [`GameState::arrives_tapped`].
    /// Tap `id` as an effect of `source`, and say so: "Feeling of Dread taps
    /// Savannah Lions (#91)". A card that taps something as its effect called
    /// `tap` and wrote nothing, so the log read "resolved" while the board
    /// showed the creatures `[T]` — and for a two-target spell with one target
    /// gone illegal, nothing said which creature it was (#638). Nothing is
    /// logged when nothing was tapped (CR 701.21a, #359). Same shape as
    /// `change_life_for`.
    pub fn tap_for(&mut self, id: ObjectId, source: &str) -> bool {
        let tapped = self.tap(id);
        if tapped {
            let name = self.obj_name(id);
            self.log(LogLevel::Event, format!("{source} taps {name}"));
        }
        tapped
    }

    pub fn tap(&mut self, id: ObjectId) -> bool {
        if self.is_new_object(id) {
            return false;
        }
        match self.get_object_mut(id) {
            // CR 110.5: tapped is a status of permanents. An effect resolving
            // through last-known information can name an object that has
            // since left the battlefield (Claustrophobia's enters-tap after
            // the enchanted creature bounced itself); tapping applies to
            // nothing then — the object in its new zone is a new object, and
            // a card in a hand cannot be tapped.
            Some(obj) if obj.zone == crate::types::Zone::Battlefield && !obj.tapped => {
                obj.tapped = true;
            }
            _ => return false,
        }
        self.events.push(crate::events::GameEvent::Tapped { object: id });
        true
    }

    /// A permanent arrives on the battlefield tapped.
    ///
    /// The counterpart to [`GameState::tap`] and deliberately not the same
    /// thing. "Create a 2/2 Wolf that's tapped and attacking", "search for a
    /// basic land and put it onto the battlefield tapped", and every
    /// enters-tapped replacement (CR 614.1c) describe the state a permanent
    /// is in when it arrives — nothing tapped it, so nothing that watches for
    /// a permanent becoming tapped should see it.
    ///
    /// The two are one field and two events' worth of difference, which is
    /// exactly why they are two named operations rather than one assignment
    /// spelled the same way in sixteen places.
    pub fn arrives_tapped(&mut self, id: ObjectId) {
        // A permanent, as `tap` asks: a card that never got onto the
        // battlefield (an entry deferred for a copy choice, CR 614.12b) is
        // not one, and a card in a graveyard or a library has no tapped
        // status to give it.
        if let Some(obj) = self.get_object_mut(id).filter(|o| o.zone == Zone::Battlefield) {
            obj.tapped = true;
        }
    }

    /// Change control of a battlefield permanent (CR 800.4a).
    ///
    /// The permanent becomes summoning-sick for the new controller: it hasn't
    /// been under their control continuously since their most recent turn began
    /// (CR 302.6 / 508.1a), so it can't attack or use tap/untap abilities until
    /// their next untap step — unless it has haste, which is checked at
    /// use-time (`eligible_attackers`, tap-ability legality), not here. Effects
    /// that grant haste alongside the steal (e.g. Act-of-Treason variants) thus
    /// still work. This is the single correct way to reassign controller for an
    /// in-play permanent; assigning `obj.controller` directly skips the
    /// summoning-sickness reset and is a bug.
    pub fn change_control(&mut self, id: ObjectId, new_controller: PlayerId) {
        let changed = match self.get_object_mut(id) {
            // Only a permanent changes control: off the battlefield a card's
            // owner is its controller (CR 108.4), whatever an effect says.
            Some(obj) if obj.zone == Zone::Battlefield && obj.controller != new_controller => {
                let from = obj.controller;
                obj.controller = new_controller;
                obj.summoning_sick = true;
                Some(from)
            }
            _ => None,
        };
        // CR 506.4d: an attacking or blocking creature whose controller
        // changes is removed from combat — a stolen attacker deals no combat
        // damage for its old controller's attack.
        if let Some(from) = changed {
            self.remove_from_combat(id);
            for entry in &mut self.stack {
                if let StackEntry::Ability { source_id, activator, source_lost, .. } = entry {
                    *source_lost |= *source_id == id && *activator == from;
                }
            }
            self.events.push(crate::events::GameEvent::ControlChanged { object: id, from, to: new_controller });
        }
    }

    /// A player loses the game (CR 104.3): record why, say so in the log,
    /// and raise the event. The single chokepoint, so no loss is ever
    /// silent — `LossReason` used to be constructed at four sites and then
    /// discarded, leaving the log with no line for the loss and the result
    /// naming only the winner (issue #86).
    /// End the game with `result`, announcing it (CR 104.2). Every path that
    /// decides a game goes through here so the record always carries the
    /// `GameEnded` event the state-based check would have written.
    pub fn end_game(&mut self, result: GameResult) {
        if self.result.is_some() {
            return;
        }
        self.events.push(crate::events::GameEvent::GameEnded { result: result.clone() });
        self.result = Some(result);
        self.final_state = Some(Box::new(self.clone()));
    }

    /// End the game if at most one player is left in it (CR 104.2a, a draw
    /// when none is, CR 104.4a). Returns whether it ended it just now.
    ///
    /// The state-based check calls this after its losses; a concede calls it
    /// at once, because a player who concedes leaves the game immediately
    /// (CR 104.3a) — waiting for the next state-based check left a pending
    /// resolution choice to be re-asked of the player who had conceded, and
    /// the effect to finish after the game was lost (issue #764).
    pub fn end_game_if_decided(&mut self) -> bool {
        if self.result.is_some() {
            return false;
        }
        if !self.is_decided() {
            return false;
        }
        let winner = self.players.iter().find(|p| !p.lost).map(|p| p.id);
        self.end_game(winner.map_or(GameResult::Draw, GameResult::Winner));
        true
    }

    /// Whether at most one player is left in the game, so that it is won or
    /// drawn (CR 104.2a, 104.4a): over, or about to be ended by the check
    /// that found the last of the losses.
    #[must_use]
    pub fn is_decided(&self) -> bool {
        self.players.iter().filter(|p| !p.lost).count() <= 1
    }

    /// Put the game back the way it was when it ended, discarding anything
    /// that ran after `end_game` (CR 104.1; see `final_state`). A no-op for
    /// a game still in progress.
    ///
    /// Called by an engine entry point on its way out, with whether the game
    /// was already over when it was entered. Only a game that ended *during*
    /// the call is settled: a caller that deliberately drives a finished game
    /// onward — a test stepping through turns after a deck-out it does not
    /// care about — gets what it asked for, as before. Idempotent, so entry
    /// points nest: a resolution inside a pass settles, and the pass's own
    /// post-game work is discarded again when it settles in turn.
    pub fn settle_game_end(&mut self, over_on_entry: bool) {
        if over_on_entry {
            return;
        }
        if let Some(frozen) = self.final_state.take() {
            *self = (*frozen).clone();
            self.final_state = Some(frozen);
        }
    }

    pub fn player_loses(&mut self, player: PlayerId, reason: crate::events::LossReason) {
        if self.get_player(player).lost {
            return;
        }
        self.get_player_mut(player).lost = true;
        self.get_player_mut(player).loss_reason = Some(reason);
        self.log(LogLevel::Milestone, format!("p{} {}", player.0, reason.describe(self)));
        self.events.push(crate::events::GameEvent::PlayerLost { player, reason });
    }

    /// Remove a creature from the current combat (if any) — regeneration
    /// (CR 701.15c), control changes (CR 506.4d), and anything else that
    /// pulls a creature out of combat.
    ///
    /// Every piece of combat bookkeeping that names the creature goes with
    /// it — a removed attacker left in `blocked_attackers` is a creature the
    /// combat state says was blocked but never says attacked. (CR 509.1h's
    /// "remains blocked" is about an attacker whose *blockers* leave; a
    /// creature removed from combat is not an attacker at all, CR 506.4c.)
    /// The same holds the other way: removing an attacker takes its list of
    /// blockers with it, but those blockers stay blocking creatures (CR
    /// 510.1d) — only their own removal ends that (#983).
    pub fn remove_from_combat(&mut self, id: ObjectId) {
        if let Some(ref mut combat) = self.combat {
            combat.attackers.remove(&id);
            combat.blocker_assignments.remove(&id);
            combat.blocked_attackers.remove(&id);
            combat.blocking_creatures.remove(&id);
            combat.planeswalker_defenders.remove(&id);
            combat.dealt_first_strike.remove(&id);
            for blockers in combat.blocker_assignments.values_mut() {
                blockers.retain(|&b| b != id);
            }
        }
    }

    /// "Gain control of `object` for as long as `source`'s controller
    /// controls it" (CR 611.2b).
    ///
    /// Records the duration so the engine can end it — see `ControlEffect`.
    /// Card code must not keep its own list of what it stole: doing that meant
    /// the control effect only ended in the one way that card happened to
    /// check for.
    pub fn gain_control_while_source_controlled(
        &mut self,
        object: ObjectId,
        source: ObjectId,
        registry: &crate::cards::CardRegistry,
    ) {
        let Some(source_obj) = self.get_object(source) else { return };
        // CR 611.2b: "for as long as you control" a permanent that has left
        // is over before it begins, whatever has come back as a new object.
        if self.is_new_object(source) {
            return;
        }
        let source_controller = source_obj.controller;
        if self.get_object(object).is_none() {
            return;
        }
        let _ = registry;
        // The effect exists even when the object is already yours. Nothing in
        // CR 611/613 makes a redundant layer-2 effect fail to happen, and the
        // "gain control ... for as long as" template is specifically the
        // durable half of a pair: steal a creature with Traitorous Blood
        // ("until end of turn"), then point Olivia Voldaren at it, and when
        // the temporary effect ends in the cleanup step the later-timestamped
        // one is still there. Returning early on
        // `controller == source_controller` made that line a five-mana no-op
        // whose log claimed a steal that had not happened (issue #253).
        let original_controller = self.base_controller(object).unwrap_or(source_controller);
        // Re-activating on the same object under the same source is the same
        // effect with a fresh timestamp, not a second one to unwind later.
        self.control_effects.retain(|e| !(e.object == object && e.source == source));
        let timestamp = self.next_control_timestamp();
        self.control_effects.push(ControlEffect {
            object,
            controller: source_controller,
            original_controller,
            source,
            source_controller,
            timestamp,
        });
        // Layer 2 is re-derived from every effect in force, so a permanent
        // already under a later-timestamped effect stays where it is.
        if let Some(controller) = self.derived_controller(object) {
            self.change_control(object, controller);
        }
    }

    /// Take the next control-effect timestamp (CR 613.7a).
    pub fn next_control_timestamp(&mut self) -> u64 {
        self.next_effect_timestamp += 1;
        self.next_effect_timestamp
    }

    /// Who a permanent goes back to once every control-changing effect on it
    /// has ended: its default controller (CR 110.2a), the player who put it
    /// onto the battlefield.
    #[must_use]
    pub fn base_controller(&self, object: ObjectId) -> Option<PlayerId> {
        self.get_object(object).map(|o| o.base_controller)
    }

    /// Who controls `object` according to the control-changing effects
    /// currently in force (CR 613.7a): the latest-timestamped one that
    /// applies, or its default controller when none does.
    ///
    /// This is the question every "the effect ended, now what?" path has to
    /// ask. Each such path used to answer it from a snapshot the effect took
    /// when it was created, which is not the same question: a Traitorous
    /// Blood cast on a creature Olivia Voldaren had stolen recorded "give it
    /// back to the thief", and when Olivia died first the cleanup step handed
    /// the creature to a player with no effect on it at all — permanently
    /// (issue #285).
    #[must_use]
    pub fn derived_controller(&self, object: ObjectId) -> Option<PlayerId> {
        let durable = self.control_effects.iter()
            .filter(|e| e.object == object)
            .map(|e| (e.timestamp, e.controller));
        let temporary = self.until_end_of_turn.iter()
            .filter_map(|e| match e {
                TemporaryEffect::ChangeControl { target, controller, timestamp } if *target == object =>
                    Some((*timestamp, *controller)),
                _ => None,
            });
        durable.chain(temporary)
            .max_by_key(|(timestamp, _)| *timestamp)
            .map(|(_, controller)| controller)
            .or_else(|| self.base_controller(object))
    }

    /// End every control effect whose condition has stopped being true, giving
    /// each permanent back to whoever had it (CR 611.2b). Returns true if
    /// anything changed.
    ///
    /// Run whenever state-based actions are checked, which is the closest the
    /// engine has to "the moment the condition becomes false", and not one of
    /// them (`sba::check_state_based_actions`).
    pub fn expire_control_effects(&mut self) -> bool {
        // Whether each effect still holds: its source still on the
        // battlefield AND still controlled by the player who gained control.
        // The effects that end are then read where they lie, each beside its
        // answer, rather than copied into a list of their own: a proof reads
        // a list filtered out of another at positions the board decides, so
        // every permanent it named was any of them (`proofs::actions::
        // state_based`).
        let holds: Vec<bool> = self.control_effects.iter()
            .map(|e| self.get_object(e.source)
                .is_some_and(|s| s.zone == Zone::Battlefield && s.controller == e.source_controller))
            .collect();
        if holds.iter().all(|&h| h) {
            return false;
        }
        let effects = std::mem::take(&mut self.control_effects);
        self.control_effects = Vec::with_capacity(effects.len());
        for (effect, &h) in effects.iter().zip(&holds) {
            if h {
                self.control_effects.push(effect.clone());
            }
        }
        for (effect, &h) in effects.iter().zip(&holds) {
            if h || self.get_object(effect.object).is_none_or(|o| o.zone != Zone::Battlefield) {
                continue;
            }
            // With this effect gone, control is whatever the remaining ones
            // say (CR 613.7a) — an until-end-of-turn steal on the same
            // permanent keeps it until the cleanup step, rather than this
            // effect's own record of who had it first winning.
            let Some(controller) = self.derived_controller(effect.object) else { continue };
            let changing = self.get_object(effect.object)
                .is_some_and(|o| o.controller != controller);
            let name = self.obj_name(effect.object);
            self.change_control(effect.object, controller);
            if changing {
                self.log(LogLevel::Event, format!(
                    "{name} returns to p{}: the control effect's condition no longer holds",
                    controller.0));
            }
        }
        true
    }

    /// Move a spell that has finished resolving to the appropriate zone.
    /// Flashback spells go to exile (CR 702.33a); others go to graveyard.
    ///
    /// Cleanup of a *resolving* spell is the engine's, not card code's — see
    /// [`GameState::resolving_spell`]. `crate`-visible so that stays true; a
    /// guard test in `test_suite_guards.rs` keeps card code from calling it.
    pub(crate) fn move_spell_after_resolve(&mut self, object_id: ObjectId, registry: &crate::cards::CardRegistry) {
        let exile = self.get_object(object_id)
            .is_some_and(|o| o.cast_with_flashback);
        if exile {
            self.move_object(object_id, Zone::Exile, registry);
        } else {
            self.move_object(object_id, Zone::Graveyard, registry);
        }
    }

    /// CR 701.5a: a countered spell is put into its owner's graveyard — or
    /// into exile if it was cast with flashback, the same zone rule a
    /// resolved spell follows.
    ///
    /// Countering moves a spell *other* than the one resolving, which is why
    /// this is public where [`GameState::move_spell_after_resolve`] is not:
    /// a counterspell disposing of its target is not a spell cleaning up
    /// after itself.
    pub fn move_countered_spell(&mut self, object_id: ObjectId, registry: &crate::cards::CardRegistry) {
        self.move_spell_after_resolve(object_id, registry);
    }

    /// Check if a player has hexproof (e.g., from Witchbane Orb).
    #[must_use]
    pub fn player_has_hexproof(&self, player: PlayerId, registry: &crate::cards::CardRegistry) -> bool {
        self.objects.values().any(|o| {
            o.zone == Zone::Battlefield
                && o.controller == player
                && registry.get(o.card_id)
                    .is_some_and(super::cards::CardBehavior::grants_player_hexproof)
        })
    }

    /// Whether a player has protection from `color`.
    #[must_use]
    pub fn player_has_protection_from(&self, player: PlayerId, color: crate::types::Color, registry: &crate::cards::CardRegistry) -> bool {
        self.objects.values().any(|o| {
            o.zone == Zone::Battlefield
                && o.controller == player
                && registry.get(o.card_id)
                    .is_some_and(|b| b.grants_player_protection_from().contains(&color))
        })
    }

    /// Whether a player has protection from `source` (CR 702.16b, e). The
    /// protection is asked for first and the colors are read only for one: no
    /// card of the pool gives a player any. They are the colors the source
    /// has now, or its card's where it has left the battlefield: what color
    /// it was as it left ([`Departed`]) is not kept.
    #[must_use]
    pub fn player_is_protected_from(&self, player: PlayerId, source: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        self.objects.values().any(|o| {
            o.zone == Zone::Battlefield
                && o.controller == player
                && registry.get(o.card_id).is_some_and(|b| {
                    let from = b.grants_player_protection_from();
                    !from.is_empty() && self.colors_of(source, registry).iter().any(|c| from.contains(c))
                })
        })
    }

    /// Whether `aura_id` can legally be attached to `player`.
    ///
    /// CR 702.16c: a player with protection from a color can't be enchanted by
    /// Auras of that color. CR 303.4h: an Aura that would enter the
    /// battlefield attached to something it can't legally enchant doesn't
    /// enter at all — so this is checked both when offering the choice and
    /// again when the attachment is actually made.
    #[must_use]
    pub fn player_can_be_enchanted_by(&self, aura_id: ObjectId, player: PlayerId, registry: &crate::cards::CardRegistry) -> bool {
        !self.player_is_protected_from(player, aura_id, registry)
    }

    /// Add counters to a permanent, and say so.
    ///
    /// The line is written here, once, for the same reason `deal_damage`
    /// and `change_life` write theirs: every caller used to be responsible
    /// for its own, and most had none. Twelve Unruly Mob triggers resolving
    /// in a row took two survivors from 1/1 to 4/4 with no log entry at all,
    /// so the order the player had chosen for them (CR 603.3b) could not be
    /// read back out of `--log` (issue #326). A card's own line, where it
    /// has one, says *why*; this one says what changed and what it is now.
    ///
    /// A permanent *entering* with counters (CR 614.1c) says so in its own
    /// words instead — see `add_counters_quiet`.
    pub fn add_counters(&mut self, id: ObjectId, counter_type: crate::types::CounterType, count: u32) {
        if !self.add_counters_quiet(id, counter_type, count) {
            return;
        }
        let now = self.get_counter_count(id, counter_type);
        let name = self.obj_name(id);
        self.log(LogLevel::Event, format!(
            "{name} gets {} (now {now})", Self::counters_phrase(counter_type, count)));
    }

    /// `add_counters` without the log line. For the one caller that already
    /// has a better line — a permanent entering with its counters, which is
    /// one event ("enters with 2 +1/+1 counters", issue #299) and not an
    /// entry followed by a placement. Returns whether the counters landed.
    pub fn add_counters_quiet(&mut self, id: ObjectId, counter_type: crate::types::CounterType, count: u32) -> bool {
        // CR 121.1: counters go on permanents. A permanent that has left the
        // battlefield is a different object, so a counter aimed at it lands
        // nowhere — an ability that resolves after its source was destroyed
        // simply fails to put the counter on.
        //
        // Without this, Gutter Grime destroyed in response to its own trigger
        // still gained a slime counter in the graveyard, and since P/T reads
        // counters regardless of zone, the Ooze it made came in 1/1 instead of
        // the 0/0 the ruling requires. The counter then rode along if the
        // Grime was ever reanimated.
        // Nor does one land on a source that has come back since its
        // ability went on the stack: that is a new object (`is_new_object`).
        if count == 0 || self.objects.get(&id).is_none_or(|o| o.zone != Zone::Battlefield) || self.is_new_object(id) {
            return false;
        }
        if let Some(obj) = self.objects.get_mut(&id) {
            *obj.counters.entry(counter_type).or_insert(0) += count;
        }
        true
    }

    /// "a +1/+1 counter", "2 loyalty counters" — how a number of counters
    /// reads in a log line.
    fn counters_phrase(counter_type: crate::types::CounterType, count: u32) -> String {
        if count == 1 {
            format!("a {counter_type} counter")
        } else {
            format!("{count} {counter_type} counters")
        }
    }


    /// Create a regeneration shield on a permanent (CR 701.15).
    ///
    /// Like `add_counters`, this refuses anything that is not on the
    /// battlefield. Regeneration is a replacement effect on "the next time
    /// this permanent would be destroyed", and a permanent that has left is a
    /// different object (CR 400.7) which cannot be destroyed — so a shield
    /// aimed at one lands nowhere.
    ///
    /// Without the guard it landed on the graveyard object and stayed there:
    /// the cleanup step clears unused shields only from permanents *on the
    /// battlefield*, so a creature destroyed in response to its own
    /// "{B}: Regenerate this creature" kept the shield through the graveyard
    /// and came back from a reanimation with a free regeneration it never
    /// earned. Grimoire of the Dead, Unburial Rites and Moldgraf Monstrosity
    /// are all in this set.
    pub fn add_regeneration_shield(&mut self, id: ObjectId) {
        if self.objects.get(&id).is_none_or(|o| o.zone != Zone::Battlefield) || self.is_new_object(id) {
            return;
        }
        let Some(obj) = self.objects.get_mut(&id) else { return };
        obj.regeneration_shields += 1;
        let total = obj.regeneration_shields;
        // A live shield is public information and it changes both players'
        // decisions, but the log only ever mentioned one when it was *spent*
        // ("X regenerated"). The ability resolving said "ability resolved",
        // so the player who put the shield up could not confirm it took and
        // the opponent could not find out at all (#468).
        let name = self.obj_name(id);
        self.log(LogLevel::Event, if total == 1 {
            format!("{name} gets a regeneration shield")
        } else {
            format!("{name} gets a regeneration shield (now {total})")
        });
    }

    /// Remove up to `count` counters of a type from a permanent.
    ///
    /// Removal, unlike `add_counters`, is not restricted to the battlefield:
    /// counters can be removed as a cost from a permanent that is being
    /// sacrificed in the same cost, and the removal has to happen before the
    /// zone change clears them all (CR 601.2h).
    pub fn remove_counters(&mut self, id: ObjectId, counter_type: crate::types::CounterType, count: u32) {
        if self.is_new_object(id) {
            return;
        }
        let before = self.get_counter_count(id, counter_type);
        if let Some(obj) = self.objects.get_mut(&id) {
            if let Some(current) = obj.counters.get_mut(&counter_type) {
                *current = current.saturating_sub(count);
                if *current == 0 {
                    obj.counters.remove(&counter_type);
                }
            }
        }
        // Logged like `add_counters`, for what actually came off: "remove
        // three" from a permanent holding two removes two.
        let removed = before.saturating_sub(self.get_counter_count(id, counter_type));
        if removed > 0 {
            let name = self.obj_name(id);
            self.log(LogLevel::Event, format!(
                "{name} loses {} (now {})",
                Self::counters_phrase(counter_type, removed), before - removed));
        }
    }


    /// Get the number of counters of a type on a permanent.
    #[must_use]
    pub fn get_counter_count(&self, id: ObjectId, counter_type: crate::types::CounterType) -> u32 {
        self.get_object(id)
            .and_then(|o| o.counters.get(&counter_type))
            .copied()
            .unwrap_or(0)
    }

    /// The player the engine is currently asking, if anyone.
    ///
    /// An outstanding prompt owns the decision and names its own player:
    /// CR 508.1 makes declaring attackers a turn-based action of the active
    /// player, a block is declared by the defending player, and every
    /// discard, mulligan and resolution choice carries the player it is
    /// asked of. Only with no prompt outstanding is the decision priority's.
    ///
    /// Read priority alone and the answer is wrong in two different ways at
    /// once: `None` through the whole mulligan phase and at a declaration,
    /// and the *other* player at a blocker prompt. A concede submitted at
    /// such a prompt is legal (CR 104.3a) and used to land on
    /// `priority_player`, so it conceded nobody and the game went on — which
    /// is what a runner's stall forfeit is, and why it could not stop a seat
    /// spinning at a mulligan (issue #559).
    #[must_use]
    pub fn player_to_act(&self) -> Option<PlayerId> {
        match &self.awaiting_action {
            Some(AwaitingAction::DeclareAttackers) => Some(self.active_player),
            Some(AwaitingAction::DeclareBlockers { defending_player }) => Some(*defending_player),
            Some(
                AwaitingAction::DiscardToHandSize { player, .. }
                | AwaitingAction::ResolutionChoice { player, .. }
                | AwaitingAction::MulliganDecision { player }
                | AwaitingAction::BottomAfterMulligan { player, .. },
            ) => Some(*player),
            None => self.priority_player,
        }
    }

    /// Is the game over?
    #[must_use]
    pub fn is_game_over(&self) -> bool {
        self.result.is_some()
    }

    /// Change a player's life total and emit the `LifeChanged` event.
    ///
    /// Every caller used to hand-roll this — read `life`, write `life`, push
    /// the event — which meant a site that forgot the event silently broke any
    /// "whenever you gain life" watcher. `delta` is signed: negative loses.
    pub fn change_life(&mut self, player: crate::ids::PlayerId, delta: i32) {
        self.change_life_inner(player, delta, None);
    }

    /// `change_life`, naming the effect that caused it: "Tribute to Hunger:
    /// p1 gained 3 life (23)". One line, with the source and the total.
    ///
    /// A card that wanted its name on a life change used to call
    /// `change_life` and then write its own line, so every such change was
    /// logged twice — "p1 gained 3 life (23)" and then "Tribute to Hunger: p1
    /// gained 3 life" (#628). Same shape as `discard_card_for`.
    pub fn change_life_for(&mut self, player: crate::ids::PlayerId, delta: i32, source: &str) {
        self.change_life_inner(player, delta, Some(source));
    }

    fn change_life_inner(&mut self, player: crate::ids::PlayerId, delta: i32, source: Option<&str>) {
        self.change_life_quiet(player, delta);
        if delta == 0 {
            return;
        }
        // Every life transition is logged HERE, with the resulting total —
        // per-card logging left non-combat life loss (Bump in the Night)
        // invisible in the log, so the totals couldn't be reconciled
        // (issue #129; #89 fixed the same for combat damage and lifelink).
        // Paths that write their own richer line with the total (the damage
        // pipeline) use `change_life_quiet`.
        let verb = if delta > 0 { "gained" } else { "lost" };
        let new_life = self.get_player(player).life;
        let prefix = source.map_or_else(String::new, |s| format!("{s}: "));
        self.log(LogLevel::Info,
            format!("{prefix}p{} {} {} life ({})", player.0, verb, delta.abs(), new_life));
    }

    /// `change_life` without the generic log line, for callers that log the
    /// change themselves with the running total (the damage pipeline's
    /// "took N combat damage (T)" and lifelink lines).
    pub fn change_life_quiet(&mut self, player: crate::ids::PlayerId, delta: i32) {
        if delta == 0 {
            return;
        }
        let old = self.get_player(player).life;
        let new_life = old + delta;
        self.get_player_mut(player).life = new_life;
        self.events.push(crate::events::GameEvent::LifeChanged { player, old, new_life });
    }

    /// `change_life` with a positive amount (CR 118.3).
    pub fn gain_life(&mut self, player: crate::ids::PlayerId, amount: i32) {
        self.change_life(player, amount);
    }

    /// Add mana to a player's pool and announce it (CR 106.4). Every source of
    /// mana — mana abilities and mana-producing spells alike — goes through
    /// here so the `ManaAdded` event is never skipped.
    pub fn add_mana(&mut self, player: crate::ids::PlayerId, mana_type: crate::types::ManaType, amount: u32) {
        self.get_player_mut(player).mana_pool.add(mana_type, amount);
        self.events.push(crate::events::GameEvent::ManaAdded { player, mana_type, amount });
    }

    /// `change_life` with a negative amount. Note this is life LOSS, which is
    /// not damage — it bypasses protection, prevention and damage triggers.
    pub fn lose_life(&mut self, player: crate::ids::PlayerId, amount: i32) {
        self.change_life(player, -amount);
    }

    /// Discard a card: move it to its owner's graveyard and announce it
    /// (CR 701.8a).
    ///
    /// The move and the `Discarded` event were written out side by side at
    /// thirteen call sites; a site that forgot the event silently broke every
    /// discard watcher (Murder of Crows, Civilized Scholar's transform).
    pub fn discard_card(&mut self, id: ObjectId, registry: &crate::cards::CardRegistry) {
        self.discard_card_inner(id, None, registry);
    }

    /// Discard a card, naming the effect that caused it: "Liliana +1: p0
    /// discarded Forest". Prefer this over [`GameState::discard_card`]
    /// wherever a source is known — a discard the log cannot attribute is a
    /// card leaving a hand for no visible reason.
    pub fn discard_card_for(
        &mut self,
        id: ObjectId,
        source: &str,
        registry: &crate::cards::CardRegistry,
    ) {
        self.discard_card_inner(id, Some(source), registry);
    }

    fn discard_card_inner(
        &mut self,
        id: ObjectId,
        source: Option<&str>,
        registry: &crate::cards::CardRegistry,
    ) {
        // CR 701.8a: a discard moves a card from its owner's hand, and a
        // card anywhere else is not one that can be discarded. Every caller
        // offers only a hand's cards, so this asks what the rule says
        // rather than relying on each of them.
        let Some(player) = self.get_object(id).filter(|o| o.zone == Zone::Hand).map(|o| o.owner) else { return; };
        // A discard is public: the card moves into a public zone (CR 400.2),
        // and CR 701.8a's discard is not a hidden action. Logged HERE rather
        // than at each caller, because a caller that forgets loses the line
        // entirely — Desperate Ravings' random discard was the one path that
        // did, so a card moved hand→graveyard and the log said only "drew 2
        // cards" (issue #301).
        let name = self.obj_name(id);
        self.move_object(id, Zone::Graveyard, registry);
        let line = match source {
            Some(s) => format!("{s}: p{} discarded {name}", player.0),
            None => format!("p{} discarded {name}", player.0),
        };
        self.log(LogLevel::Event, line);
        self.events.push(crate::events::GameEvent::Discarded { player, object: id });
    }

    // ===== Characteristics layer =====
    //
    // THE RULE: an object's characteristics are
    //
    //     printed (its active face)  UNION  granted (its object-level fields)
    //
    // `face_data` is the printed half: the back face when a DFC is
    // transformed, the front face otherwise. The object-level vectors
    // (`card_types`, `subtypes`, `colors`, `keywords`) are the granted half —
    // what an effect added at runtime, like Olivia Voldaren's "Vampire" or
    // Grimoire of the Dead's "Zombie". A token has no registry face, so
    // `token_face` is its printed half: its object-level vectors start as a
    // copy of it and then accumulate grants exactly as a card's do. Reading
    // those vectors as a token's printed characteristics — which the
    // `printed_*_of` family used to do — hands a grant to a copy effect, which
    // takes copiable values only (CR 707.2).
    //
    // Union, never override, and never duplicate the face onto the object.
    // Both of those went wrong here before: `card_types_of` and `colors_of`
    // used to return the object's vector *instead of* the face's whenever it
    // was non-empty, while `subtypes_of` unioned — so the same question got two
    // different answers depending on which field you asked about. And
    // `setup_game` used to copy every card's data onto its object while
    // `create_object` left it empty, so a card's raw fields were populated in a
    // real game and empty in a test, and code reading them directly appeared to
    // work while silently doing nothing under test.
    //
    // ALWAYS go through these accessors. Reading `obj.card_types` /
    // `obj.subtypes` / `obj.colors` / `obj.keywords` / `obj.name` directly, or
    // calling `registry.card_data` (which is always the FRONT face), is a bug —
    // `characteristics_invariant.rs` fails the build if card code does it.

    /// The `CardData` of the object's active face: the back face for a
    /// transformed DFC, the front face otherwise. `None` for objects with
    /// no registry entry (anonymous test objects).
    #[must_use]
    pub fn face_data(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Option<crate::cards::CardData> {
        let obj = self.get_object(id)?;
        let behavior = registry.get(obj.card_id)?;
        if obj.is_transformed {
            if let Some(back) = behavior.back_face_data() {
                return Some(back);
            }
        }
        Some(behavior.card_data())
    }

    /// The card types printed on the object's active face — what
    /// `face_data(id).card_types` says, read off the faces the registry kept
    /// at registration instead of building the card's data again. Empty for
    /// an object with no registry entry, where `face_data` is `None`.
    #[must_use]
    pub fn face_card_types<'r>(&self, id: ObjectId, registry: &'r crate::cards::CardRegistry) -> &'r [crate::types::CardType] {
        self.get_object(id).map_or(&[], |o| registry.printed_card_types(o.card_id, o.is_transformed))
    }

    /// The supertypes printed on the object's active face, as
    /// [`Self::face_card_types`].
    #[must_use]
    pub fn face_supertypes<'r>(&self, id: ObjectId, registry: &'r crate::cards::CardRegistry) -> &'r [crate::types::Supertype] {
        self.get_object(id).map_or(&[], |o| registry.printed_supertypes(o.card_id, o.is_transformed))
    }

    /// The subtypes printed on the object's active face, as
    /// [`Self::face_card_types`].
    #[must_use]
    pub fn face_subtypes<'r>(&self, id: ObjectId, registry: &'r crate::cards::CardRegistry) -> &'r [String] {
        self.get_object(id).map_or(&[], |o| registry.printed_subtypes(o.card_id, o.is_transformed))
    }

    /// The mana cost printed on the object's active face, as
    /// [`Self::face_card_types`]: `None` for a face with no mana cost and
    /// for an object with no registry entry.
    #[must_use]
    pub fn face_cost<'r>(&self, id: ObjectId, registry: &'r crate::cards::CardRegistry) -> Option<&'r crate::types::ManaCost> {
        let o = self.get_object(id)?;
        registry.printed_cost(o.card_id, o.is_transformed)
    }

    /// The flashback cost printed on the object's active face (CR 702.33),
    /// as [`Self::face_cost`].
    #[must_use]
    pub fn face_flashback_cost<'r>(&self, id: ObjectId, registry: &'r crate::cards::CardRegistry) -> Option<&'r crate::types::ManaCost> {
        let o = self.get_object(id)?;
        registry.printed_flashback_cost(o.card_id, o.is_transformed)
    }

    /// The name printed on the object's active face, as
    /// [`Self::face_card_types`]; `None` for an object with no registry
    /// entry.
    #[must_use]
    pub fn face_name<'r>(&self, id: ObjectId, registry: &'r crate::cards::CardRegistry) -> Option<&'r str> {
        let o = self.get_object(id)?;
        registry.printed_name(o.card_id, o.is_transformed)
    }

    /// The color indicator printed on the object's active face (CR 204), as
    /// [`Self::face_card_types`].
    #[must_use]
    pub fn face_color_indicator<'r>(&self, id: ObjectId, registry: &'r crate::cards::CardRegistry) -> &'r [crate::types::Color] {
        self.get_object(id).map_or(&[], |o| registry.printed_color_indicator(o.card_id, o.is_transformed))
    }

    /// The object's name, from its active face — the back face when a DFC is
    /// transformed. `obj.name` is only authoritative for tokens, which have no
    /// registry face; for a real card it is a display cache that goes stale
    /// (CR 712.8a: a DFC outside the battlefield has its front face's name).
    #[must_use]
    pub fn name_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> String {
        if let Some(name) = self.face_name(id, registry) {
            return name.to_string();
        }
        self.get_object(id).map(|o| o.name.clone()).unwrap_or_default()
    }

    /// The name of the source of what is resolving, which it has or last had
    /// (CR 113.7a, 608.2h): that of the object the ability came from, not of
    /// the card it has become in another zone.
    #[must_use]
    pub fn source_name(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> String {
        self.departed_source(id).map_or_else(|| self.name_of(id, registry), |was| was.name.clone())
    }

    /// The name an activated ability's source goes by: as it was when the
    /// ability went on the stack (CR 113.7a), else the source's own name now.
    /// The face up now is not the one that had the ability once the source
    /// has left the battlefield or flipped (#980).
    #[must_use]
    pub fn ability_source_name(&self, entry: &StackEntry, registry: &crate::cards::CardRegistry) -> Option<String> {
        match entry {
            StackEntry::Ability { source_name: Some(name), .. } => Some(name.clone()),
            StackEntry::Ability { source_id, .. } => Some(self.name_of(*source_id, registry)),
            StackEntry::Spell(_) | StackEntry::Trigger(_) => None,
        }
    }

    /// `obj_name` for the source of whatever is resolving: "Name (#id)",
    /// with the name an activated ability went on the stack under when
    /// `id` is that ability's source (CR 113.7a). What a resolving ability
    /// asks or logs is headed by it, and Garruk, the Veil-Cursed's search,
    /// after his own cost killed him, was "Garruk Relentless (#3)" (#980).
    ///
    /// A triggered ability's source goes by the name it had as it left
    /// ([`Self::departed_source`]): the damage of a Pitchburn Devils that was
    /// an Evil Twin was dealt by "Evil Twin".
    #[must_use]
    pub fn resolving_source_name(&self, id: ObjectId) -> String {
        let name = match &self.resolving_ability {
            Some(StackEntry::Ability { source_id, source_name: Some(name), .. }) if *source_id == id => Some(name),
            _ => self.departed_source(id).map(|was| &was.name),
        };
        name.map_or_else(|| self.obj_name(id), |name| format!("{name} (#{})", id.0))
    }

    /// Card types of the object: the union of the active face's types and any
    /// granted at runtime. Union, not override — see the module rule above.
    #[must_use]
    pub fn card_types_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Vec<crate::types::CardType> {
        let Some(obj) = self.get_object(id) else { return Vec::new() };
        let face = registry.printed_card_types(obj.card_id, obj.is_transformed);
        let mut types = Vec::with_capacity(obj.card_types.len() + face.len() + 1);
        types.extend_from_slice(&obj.card_types);
        for t in face {
            if !types.contains(t) {
                types.push(*t);
            }
        }
        // CR 205.1b: power and toughness belong to creatures, so an object
        // carrying a runtime P/T is one — that is what "becomes a 3/3" means.
        //
        // This lived in `is_creature` alone, as `|| o.power.is_some()`, which
        // left `has_card_type(Creature)` answering "no" about objects the rest
        // of the engine treated as creatures. Spare from Evil is where the
        // split showed: its "non-Human *creature*" filter has to ask about
        // card types, and got a different board than `is_creature` sees.
        if !types.contains(&crate::types::CardType::Creature)
            && self.get_object(id).is_some_and(|o| o.power.is_some())
        {
            types.push(crate::types::CardType::Creature);
        }
        types
    }

    /// Whether the object has the given card type on its active face.
    #[must_use]
    pub fn has_card_type(&self, id: ObjectId, card_type: crate::types::CardType, registry: &crate::cards::CardRegistry) -> bool {
        // `card_types_of(id).contains(card_type)`, asked of each part of the
        // union without building it.
        let Some(obj) = self.get_object(id) else { return false };
        obj.card_types.contains(&card_type)
            || registry.printed_card_types(obj.card_id, obj.is_transformed).contains(&card_type)
            || (card_type == crate::types::CardType::Creature && obj.power.is_some())
    }

    /// The player a Curse is attached to, falling back to the player it was
    /// attached to immediately before it left the battlefield.
    ///
    /// CR 113.7a and 608.2: a Curse's triggered ability on the stack resolves
    /// even if the Curse is destroyed in response, and it still knows whom it
    /// cursed. Every Curse used to answer this itself as
    /// `get_object(id).filter(|o| o.zone == Battlefield).attached_to_player`,
    /// which is exactly the ability the rule says does not go away.
    #[must_use]
    pub fn attached_player(&self, id: ObjectId) -> Option<PlayerId> {
        let obj = self.get_object(id)?;
        obj.attached_to_player.or(obj.last_attached_to_player)
    }

    /// The creature an Aura or Equipment is attached to, falling back to the
    /// one it was attached to immediately before it left the battlefield.
    ///
    /// The counterpart of `attached_player`, and it exists for the same reason.
    /// CR 113.7a and CR 608.2g: an ability on the stack resolves even if its
    /// source is destroyed in response, and it still knows what that source was
    /// attached to. Claustrophobia's "when this Aura enters, tap enchanted
    /// creature" read `attached_to` directly, which the zone change clears —
    /// so destroying the Aura in response to its own enters trigger meant the
    /// creature was never tapped.
    ///
    /// The last known value is the one `move_object` stashes in
    /// `card_state["last_attached_to"]` on the way out.
    #[must_use]
    pub fn attached_creature(&self, id: ObjectId) -> Option<ObjectId> {
        let obj = self.get_object(id)?;
        obj.attached_to.or_else(|| obj.card_state.get("last_attached_to").copied())
    }

    /// The creatures a player controls right now, as a fixed list.
    ///
    /// CR 611.2c: a continuous effect created by a resolving spell or ability
    /// affects the objects that were there when it resolved, and that set never
    /// changes afterwards. Pump spells and one-shot ability effects take their
    /// list from here; a permanent's *static* anthem does not, because that one
    /// really does pick up creatures as they arrive.
    #[must_use]
    pub fn creatures_controlled_snapshot(&self, controller: PlayerId, registry: &crate::cards::CardRegistry) -> Vec<ObjectId> {
        // Allocated at the most it can hold, as `all_objects_in_zone` is: a
        // filtered `collect` allocates when it keeps its first creature, so
        // whether the list was allocated at all is a question about the
        // board, and a proof's board leaves it open.
        let mut ids = Vec::with_capacity(self.objects.len());
        for o in self.objects.values() {
            if o.zone == Zone::Battlefield && o.controller == controller && self.is_creature(o.id, registry) {
                ids.push(o.id);
            }
        }
        ids
    }

    /// An object, or a token that has ceased to exist as it last was (CR
    /// 111.7, 113.7a): what an ability asks about its own source, which it
    /// does not need to still exist. Anything asking what is in the game
    /// asks [`Self::get_object`].
    #[must_use]
    pub fn as_last_known(&self, id: ObjectId) -> Option<&GameObject> {
        self.get_object(id).or_else(|| self.ceased_tokens.get(&id))
    }

    /// [`Self::as_last_known`], for an ability to keep on its source what it
    /// needs from one of its steps to the next.
    pub fn as_last_known_mut(&mut self, id: ObjectId) -> Option<&mut GameObject> {
        if self.get_object(id).is_some() {
            return self.get_object_mut(id);
        }
        self.ceased_tokens.get_mut(&id)
    }

    /// What `id`, on the battlefield, is as it leaves.
    fn departing(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Option<Departed> {
        let obj = self.get_object(id)?;
        Some(Departed {
            id,
            zone_changes: obj.zone_change_count,
            controller: obj.controller,
            is_token: obj.is_token,
            name: self.name_of(id, registry),
            card_types: self.card_types_of(id, registry),
            subtypes: self.subtypes_of(id, registry),
            keywords: self.keywords_among(id, &crate::types::Keyword::ALL, registry),
            card_state: obj.card_state.clone(),
            attached_to: obj.attached_to.and_then(|host| {
                let on = self.get_object(host)?;
                // An Aura is put into the graveyard after the creature it
                // was on has left (CR 704.5m), and the one it was on is the
                // one before that move.
                let moves = if on.zone == Zone::Battlefield { 0 } else { 1 };
                Some((host, on.zone_change_count.saturating_sub(moves)))
            }),
        })
    }

    /// The source of an ability as it was when it left the battlefield, if
    /// it is no longer the object the ability came from (CR 113.7a: "if the
    /// source is no longer in the zone it's expected to be in at that time,
    /// its last known information is used"). `None` for one that is still
    /// there, for a spell, and for a card that was never a permanent: those
    /// are what they are now.
    ///
    /// Asked of a source only, of what an ability does and of whom it may
    /// target: a creature card in a graveyard is not a creature, and what
    /// it was says nothing about the card. Lifelink from a Butcher's
    /// Cleaver died with its bearer, so a Skirsdag Cultist that sacrificed
    /// itself gained nothing for its damage (702.15c); an Evil Twin that had
    /// died looked for creatures named "Evil Twin"; and a Twin of a Human
    /// was no Human to Spare from Evil once it was in the graveyard.
    ///
    /// Which object of that id, when it has left more than once: the one
    /// the resolving ability went on the stack from (400.7). An ability
    /// that triggers on its source dying goes on the stack with its source
    /// already gone, so the one before that.
    #[must_use]
    pub fn departed_source(&self, id: ObjectId) -> Option<&Departed> {
        self.departed.get(self.departed_source_index(id)?)
    }

    /// [`Self::departed_source`], for one of a source's two abilities to
    /// leave the other what it did (CR 607.2a) when both resolve after the
    /// source is gone.
    pub fn departed_source_mut(&mut self, id: ObjectId) -> Option<&mut Departed> {
        let index = self.departed_source_index(id)?;
        self.departed.get_mut(index)
    }

    fn departed_source_index(&self, id: ObjectId) -> Option<usize> {
        let of = |zone_changes: u32| self.departed.iter().position(|d| d.id == id && d.zone_changes == zone_changes);
        let obj = self.as_last_known(id)?;
        let stacked = self.source_as_stacked(id).unwrap_or(obj.zone_change_count);
        if stacked == obj.zone_change_count && matches!(obj.zone, Zone::Battlefield | Zone::Stack) {
            return None;
        }
        of(stacked).or_else(|| of(stacked.checked_sub(1)?))
    }

    /// As an action begins, nothing has happened yet: no event, no check that
    /// began among them, none of them already asked what it triggers.
    ///
    /// The three go together. With the events cleared and nothing else, the
    /// place `trigger_event_index` keeps among them is past what comes next,
    /// and that triggers nothing.
    pub fn forget_events(&mut self) {
        self.events.clear();
        self.sba_check_starts.clear();
        self.trigger_event_index = 0;
    }

    /// The card whose ability is asking, when what is resolving asks its
    /// player something and is answered: the one the ability went on the
    /// stack as (CR 113.7a), and for a spell, or a permanent entering, the
    /// object's own.
    ///
    /// Not the source's card now. An Evil Twin that had copied Fiend Hunter
    /// and died is an Evil Twin again, and a token copy of the Hunter is
    /// nothing at all: "you may exile it", answered yes, was handed to the
    /// Twin or to nobody, and exiled nothing.
    #[must_use]
    pub fn asking_card(&self, source: ObjectId) -> Option<CardId> {
        let stacked = match &self.resolving_ability {
            Some(StackEntry::Trigger(t)) if t.source.id == source => Some(t.source.card_id),
            Some(StackEntry::Ability { source_id, behavior_card_id, .. }) if *source_id == source => Some(*behavior_card_id),
            _ => None,
        };
        stacked.or_else(|| self.as_last_known(source).map(|o| o.card_id))
    }

    /// Who controls this object, or — once it has left the battlefield — who
    /// controlled it last (CR 608.2g).
    ///
    /// For anything still on the battlefield this is just `controller`. It
    /// differs only for a permanent that has left, where `controller` has been
    /// reset to the owner and the answer a resolving ability wants is the
    /// player who controlled the permanent when it triggered.
    #[must_use]
    pub fn last_known_controller(&self, id: ObjectId) -> PlayerId {
        let Some(obj) = self.as_last_known(id) else { return PlayerId(0) };
        if obj.zone == Zone::Battlefield {
            return obj.controller;
        }
        obj.last_controller.unwrap_or(obj.controller)
    }

    /// Whether this permanent was declared as an attacker this turn (CR 508.1).
    ///
    /// Homicidal Brute's "if this creature didn't attack this turn" is the
    /// caller. Note the ruling this satisfies: an attack made while the card
    /// was front-face-up still counts once it has transformed, because
    /// transforming does not make a new object (CR 712.8).
    #[must_use]
    pub fn attacked_this_turn(&self, id: ObjectId) -> bool {
        self.get_object(id).and_then(|o| o.attacked_on_turn) == Some(self.turn_number)
    }

    /// Whether the object is a creature. Card types are the whole answer —
    /// `card_types_of` already counts a runtime power and toughness as
    /// creature-ness (CR 205.1b), so this and `has_card_type(Creature)` cannot
    /// disagree.
    #[must_use]
    pub fn is_creature(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        self.has_card_type(id, crate::types::CardType::Creature, registry)
    }

    /// Subtypes of the object: the union of object-level subtypes and the
    /// active face's subtypes.
    #[must_use]
    pub fn subtypes_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Vec<String> {
        let mut subs = self.get_object(id).map(|o| o.subtypes.clone()).unwrap_or_default();
        for s in self.face_subtypes(id, registry) {
            if !subs.contains(s) {
                subs.push(s.clone());
            }
        }
        subs
    }

    /// Whether the object has the given subtype on its active face.
    #[must_use]
    pub fn has_subtype(&self, id: ObjectId, subtype: &str, registry: &crate::cards::CardRegistry) -> bool {
        let Some(obj) = self.get_object(id) else { return false };
        obj.subtypes.iter().any(|s| s == subtype)
            || registry.printed_subtypes(obj.card_id, obj.is_transformed).iter().any(|s| s == subtype)
    }

    /// CR 301.5: an Equipment is an artifact with the Equipment subtype.
    ///
    /// This was a per-object `is_equipment` bool that eleven cards each set in
    /// an `on_resolve` override — overrides that otherwise only repeated the
    /// trait default's "move a permanent to the battlefield". Anything that put
    /// an Equipment onto the battlefield by another route left the flag false,
    /// and `sba.rs` then treated it as an unattached Aura and put it into the
    /// graveyard (CR 704.5m) instead of detaching it and leaving it there.
    ///
    /// Derived from the subtype, through the characteristics layer, so a
    /// granted Equipment subtype counts too.
    pub fn is_equipment(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        self.has_subtype(id, "Equipment", registry)
    }

    /// Stop `id` being attached to whatever it is attached to, and say so.
    /// Returns the permanent it came off, or `None` if it was attached to
    /// nothing.
    ///
    /// Two events in the rules, one thing happening to the object: CR 704.5n
    /// unattaches an Equipment whose creature has left the battlefield and
    /// leaves it on the battlefield, and CR 702.6c moves an Equipment off one
    /// creature when an equip ability attaches it to another. Neither is a
    /// zone change, so neither rides on `move_object`, which is how the Aura
    /// half of this got its line (#358) and the Equipment half did not
    /// (#502) — a reader saw a creature die, saw a line for the Aura, and
    /// nothing at all for the Equipment whose `+2/+0` had just stopped
    /// applying. CR 704.5n was the only state-based action in `sba.rs` that
    /// changed the game state and wrote nothing.
    pub fn unattach(&mut self, id: ObjectId) -> Option<ObjectId> {
        let host = self.get_object(id)?.attached_to?;
        let name = self.obj_name(id);
        let host_name = self.obj_name(host);
        if let Some(obj) = self.get_object_mut(id) {
            obj.attached_to = None;
        }
        self.log(LogLevel::Event, format!("{name} became unattached from {host_name}"));
        Some(host)
    }

    /// `unattach` for the player half of the same field pair: stop `id` being
    /// attached to a player, and say so. Returns the player it came off.
    ///
    /// CR 704.5n unattaches an Equipment attached to a player, which is a
    /// state no card in the set can currently make and which the sweep
    /// nonetheless has to be able to clean up (#552) — the alternative is an
    /// Equipment that the invariant checker calls corrupt for the rest of the
    /// game with nothing able to fix it. A reader gets the same line they get
    /// for the object case, for the same reason (#502).
    pub fn unattach_from_player(&mut self, id: ObjectId) -> Option<PlayerId> {
        let player = self.get_object(id)?.attached_to_player?;
        let name = self.obj_name(id);
        if let Some(obj) = self.get_object_mut(id) {
            obj.attached_to_player = None;
        }
        self.log(LogLevel::Event, format!("{name} became unattached from p{}", player.0));
        Some(player)
    }

    /// Attach `id` to `host`, taking it off whatever it was on first.
    ///
    /// CR 701.3b: "If an effect tries to attach an Aura, Equipment, or
    /// Fortification to the object or player it's already attached to, the
    /// effect does nothing." Nothing is not the same as doing the same thing
    /// again. Becoming unattached is a named game event (CR 701.3d) and
    /// `unattach`'s line exists so that a reader knows a bonus stopped
    /// applying (#502) — run unconditionally it tells the LOG pane, the LLM
    /// seat's event delta and the browser's log band the opposite of the
    /// truth: that an Equipment came off a creature it never left (#544).
    ///
    /// Otherwise CR 702.6c: attaching it to a second object moves it off the
    /// first. That is the same "stop being attached" event, so it goes
    /// through `unattach` and gets the same line. And CR 701.3a takes it
    /// "from where it currently is", which may be a player (a Curse) as
    /// well as an object, so it comes off a player the same way.
    ///
    /// Returns whether the attachment changed.
    pub fn attach(&mut self, id: ObjectId, host: ObjectId) -> bool {
        let Some(obj) = self.get_object(id) else { return false };
        if obj.attached_to == Some(host) {
            return false;
        }
        self.unattach(id);
        self.unattach_from_player(id);
        if let Some(obj) = self.get_object_mut(id) {
            obj.attached_to = Some(host);
        }
        true
    }

    /// CR 109.1: a "card" is a physical game object. A token is not one, so
    /// any effect whose text says "card" must exclude tokens.
    ///
    /// This matters in the graveyard specifically. SBA removes a token from a
    /// non-battlefield zone (CR 704.5e), but that is a discrete pass, not
    /// something that happens the instant the token arrives — so a count taken
    /// mid-resolution can see a token that is on its way out.
    #[must_use]
    pub fn is_card(&self, id: ObjectId) -> bool {
        self.get_object(id).is_some_and(|o| !o.is_token)
    }

    /// The cards in `player`'s hand, in the order `objects_in_zone` lists
    /// them. A token put into a hand is in it until state-based actions are
    /// next checked (CR 111.7), but it is no card (CR 108.2b), so it is
    /// neither counted nor discarded.
    #[must_use]
    pub fn cards_in_hand(&self, player: PlayerId) -> Vec<ObjectId> {
        self.ids_in_zone(Zone::Hand, player, |o| !o.is_token)
    }

    /// Whether summoning sickness stops this permanent doing anything
    /// (CR 302.6).
    ///
    /// `Object::summoning_sick` is the raw fact — "came under its
    /// controller's control since their most recent turn began" — and it is
    /// set on *every* permanent that entered this turn. The restriction is
    /// narrower than the fact in two ways, and both have been got wrong
    /// separately: it applies only to creatures, so it means nothing on a
    /// planeswalker or an enchantment that has just resolved (#221), and a
    /// creature with haste is not restricted by it (#139).
    ///
    /// One definition, because that difference is not obvious from the field
    /// name and every surface that re-derived it forgot a different half of
    /// it. Anything asking "may this creature attack / pay `{T}`" and
    /// anything *displaying* summoning sickness asks here; the view carries
    /// the answer so the four seats cannot each get it wrong again.
    #[must_use]
    pub fn has_summoning_sickness(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        self.get_object(id).is_some_and(|obj| {
            obj.summoning_sick
                && self.is_creature(id, registry)
                && !self.has_keyword(id, crate::types::Keyword::Haste, registry)
        })
    }

    /// Whether this permanent can pay a `{T}` cost right now.
    ///
    /// Three conditions, and they are the same for every permanent in the
    /// game: it has to be on the battlefield, it has to be untapped, and — if
    /// it is a creature — it has to have been under its controller's control
    /// since their most recent turn began, unless it has haste (CR 302.6).
    /// Non-creature permanents are never affected by summoning sickness even
    /// though the flag is set on them.
    ///
    /// Card code must not re-derive this. Two of the twenty-odd cards with a
    /// `{T}` ability used to spell the check out by hand; both forgot haste,
    /// and the nineteen others forgot summoning sickness entirely. The engine
    /// applies this gate when it enumerates abilities, so a card's
    /// `activated_abilities` / `mana_abilities` states only the conditions
    /// particular to that ability.
    #[must_use]
    pub fn can_pay_tap_cost(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        let Some(obj) = self.get_object(id) else { return false; };
        if obj.zone != Zone::Battlefield || obj.tapped {
            return false;
        }
        !self.has_summoning_sickness(id, registry)
    }

    /// The printed half of a token — the characteristics the effect that
    /// created it gave it (CR 111.4, CR 707.2).
    ///
    /// This is what `face_data` is for a card, and the `printed_*_of` family
    /// consults it for the same reason: a token's object-level vectors carry
    /// its grants as well as its printed types, so they are not the printed
    /// half and must not be read as one.
    #[must_use]
    pub fn token_face_of(&self, id: ObjectId) -> Option<&TokenFace> {
        self.get_object(id).and_then(|o| o.token_face.as_ref())
    }

    /// Printed keywords of the object: the active face's, or a token's
    /// `token_face` — the keywords the effect that created it gave it.
    ///
    /// This is the printed set only — keywords granted by continuous or
    /// temporary effects are not included. Ask `has_keyword` for the full
    /// picture; use this when copying, which copies printed values (CR 707.2).
    #[must_use]
    pub fn printed_keywords_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Vec<crate::types::Keyword> {
        if let Some(data) = self.face_data(id, registry) {
            return data.keywords;
        }
        if let Some(face) = self.token_face_of(id) {
            return face.keywords.clone();
        }
        self.get_object(id).map(|o| o.keywords.clone()).unwrap_or_default()
    }

    /// Card types as printed on the active face, ignoring anything granted at
    /// runtime. The copy counterpart of `card_types_of`.
    #[must_use]
    pub fn printed_card_types_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Vec<crate::types::CardType> {
        if let Some(data) = self.face_data(id, registry) {
            return data.card_types;
        }
        if let Some(face) = self.token_face_of(id) {
            return face.card_types.clone();
        }
        self.get_object(id).map(|o| o.card_types.clone()).unwrap_or_default()
    }

    /// Subtypes as printed on the active face, ignoring anything granted at
    /// runtime — Olivia Voldaren's "Vampire", Grimoire of the Dead's "Zombie".
    /// The copy counterpart of `subtypes_of`.
    #[must_use]
    pub fn printed_subtypes_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Vec<String> {
        if let Some(data) = self.face_data(id, registry) {
            return data.subtypes;
        }
        if let Some(face) = self.token_face_of(id) {
            return face.subtypes.clone();
        }
        self.get_object(id).map(|o| o.subtypes.clone()).unwrap_or_default()
    }

    /// Colors as printed — derived from the active face's mana cost — ignoring
    /// anything granted at runtime (Grimoire of the Dead's black). The copy
    /// counterpart of `colors_of`.
    #[must_use]
    pub fn printed_colors_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Vec<crate::types::Color> {
        if let Some(data) = self.face_data(id, registry) {
            // CR 204.2: a face with no mana cost says its colors with a color
            // indicator instead — every transforming back face in the set.
            if !data.color_indicator.is_empty() {
                return data.color_indicator;
            }
            let mut cols = Vec::new();
            if let Some(cost) = data.cost {
                for sym in &cost.symbols {
                    if let crate::types::ManaSymbol::Colored(c) = sym {
                        if !cols.contains(c) {
                            cols.push(*c);
                        }
                    }
                }
            }
            return cols;
        }
        if let Some(face) = self.token_face_of(id) {
            return face.colors.clone();
        }
        self.get_object(id).map(|o| o.colors.clone()).unwrap_or_default()
    }

    /// Power and toughness as printed on the active face, ignoring runtime
    /// grants. The copy counterpart of `effective_power`/`effective_toughness`.
    #[must_use]
    pub fn printed_pt_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> (Option<i32>, Option<i32>) {
        if let Some(data) = self.face_data(id, registry) {
            return (data.power, data.toughness);
        }
        if let Some(face) = self.token_face_of(id) {
            return (face.power, face.toughness);
        }
        self.get_object(id).map_or((None, None), |o| (o.power, o.toughness))
    }

    /// Whether this permanent is legendary (CR 205.4), read from the active
    /// face rather than from a flag.
    ///
    /// `obj.is_legendary` is a cache, and only the default "resolve a permanent
    /// spell" path ever filled it in. Everything that puts a permanent onto the
    /// battlefield another way — reanimation, a leaves-the-battlefield return,
    /// a blink — had to remember to stamp it, or the legend rule (CR 704.5j)
    /// silently skipped that permanent. Grimoire of the Dead remembered;
    /// nothing made the others.
    ///
    /// The flag survives for objects with no face to read: a token copy of a
    /// legendary creature is legendary and has no card behind it.
    #[must_use]
    pub fn is_legendary(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        self.face_supertypes(id, registry).contains(&crate::types::Supertype::Legendary)
            || self.get_object(id).is_some_and(|o| o.is_legendary)
    }

    /// Colors of the object: the union of any granted at runtime (Grimoire of
    /// the Dead's black) and those of the active face: its colour indicator
    /// if it has one, else those derived from its mana cost (CR 204, 202.2).
    #[must_use]
    pub fn colors_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Vec<crate::types::Color> {
        let mut cols = self.get_object(id).map(|o| o.colors.clone()).unwrap_or_default();
        // CR 204.2: a face with no mana cost states its colors with a color
        // indicator. Reading the cost alone made every transformed permanent
        // colorless, which Gatstaf Howler's intimidate reads directly.
        let indicator = self.face_color_indicator(id, registry);
        if !indicator.is_empty() {
            for c in indicator {
                if !cols.contains(c) {
                    cols.push(*c);
                }
            }
            return cols;
        }
        if let Some(cost) = self.face_cost(id, registry) {
            for sym in &cost.symbols {
                if let crate::types::ManaSymbol::Colored(c) = sym {
                    if !cols.contains(c) {
                        cols.push(*c);
                    }
                }
            }
        }
        cols
    }

    /// Continuous effects the object provides: the active face's, plus any
    /// this particular object was given.
    ///
    /// The instance list is *additional*, never a replacement. It used to be
    /// read as an override — a `Some(_)` answered for the whole object and the
    /// face was never consulted — and the only two writers both mean "these
    /// are effects this object has of its own": Nevermore's chosen name, and
    /// `become_copy_of` clearing what the pre-copy object had. Under the
    /// override reading the second of those blinded the face, so a permanent
    /// that entered as a copy had no static abilities at all: a copy of
    /// Grimgrin untapped in its untap step, a copy of Mayor of Avabruck gave
    /// no anthem (CR 706.2, 613.2).
    #[must_use]
    pub fn continuous_effects_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Vec<crate::types::ContinuousEffect> {
        let Some(obj) = self.get_object(id) else { return Vec::new() };
        // The printed half comes from the registry's one-time build rather
        // than from a freshly constructed `CardData` (#565); the active
        // face is chosen the same way `face_data` chooses it.
        let mut effects = registry
            .printed_continuous_effects(obj.card_id, obj.is_transformed)
            .to_vec();
        if let Some(ref inst) = obj.instance_continuous_effects {
            effects.extend(inst.iter().cloned());
        }
        effects
    }

    /// Triggered abilities of the object's active face.
    #[must_use]
    pub fn triggered_abilities_of(&self, id: ObjectId, registry: &crate::cards::CardRegistry) -> Vec<crate::cards::TriggeredAbilityDef> {
        self.face_data(id, registry).map(|d| d.triggered_abilities).unwrap_or_default()
    }
}


/// A single game object — an instance of a card on the battlefield, in hand, etc.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameObject {
    pub id: ObjectId,
    pub card_id: CardId,
    pub name: String,
    pub owner: PlayerId,
    pub controller: PlayerId,
    /// CR 110.2a: the player who put this permanent onto the battlefield.
    /// Control-changing effects (layer 2) are applied on top of this, and it
    /// is who the permanent goes back to once every one of them has ended.
    /// Stamped on entry, so it is a fact about the object rather than a
    /// snapshot some effect took of whoever held it at the time.
    ///
    /// A save written before this field existed has no answer for it; those
    /// load as the object's owner (see [`objects_from_save`]), which is only
    /// wrong for a permanent put onto the battlefield under someone else's
    /// control.
    #[serde(default = "unrecorded_controller")]
    pub base_controller: PlayerId,
    pub zone: Zone,

    // Battlefield state
    pub tapped: bool,
    pub summoning_sick: bool,
    /// Who controlled this permanent immediately before it left the
    /// battlefield (CR 608.2g — last known information).
    ///
    /// A triggered ability on the stack outlives its source (CR 113.7a), so a
    /// handler resolving after the permanent has died still has to know whose
    /// ability it is. `controller` is reset to the owner on the way out, per
    /// CR 108.4, so it cannot answer that. The Curse pair
    /// `last_attached_to_player` exists for the same reason.
    pub last_controller: Option<PlayerId>,
    /// Whether this permanent was on its back face as it last left the
    /// battlefield (CR 712.8, 603.10a). Leaving turns a double-faced card
    /// face up (712.8a), so a watcher that died in the same event as the
    /// creature it saw die reads the face it had here: a Thraben Militia
    /// dying beside another creature is not a Thraben Sentry.
    #[serde(default)]
    pub last_transformed: bool,
    /// The card this permanent was as it last left the battlefield (CR
    /// 603.10a). A copy is its printed card again from then on (400.7), and
    /// the abilities that trigger on its leaving, or on what left with it,
    /// are the copy's: an Evil Twin that died as Fiend Hunter raised
    /// nothing, and the creature it had exiled stayed there for good.
    #[serde(default)]
    pub last_card_id: Option<CardId>,
    /// The turn this permanent was last declared as an attacker, if any
    /// (CR 508.1). "Didn't attack this turn" is a plain fact about the game,
    /// asked by Homicidal Brute among others; it is not a triggered ability,
    /// and a card that needs the answer should not have to fabricate one to
    /// record it.
    ///
    /// Turn-stamped rather than a bare flag so it needs no per-turn sweep to
    /// clear, and kept across a transform — CR 712.8, transforming does not
    /// make a new object, so an attack made by one face counts for the other.
    pub attacked_on_turn: Option<u32>,
    pub damage_marked: u32,
    /// Which creatures have dealt damage to this creature this turn.
    /// Used by Abattoir Ghoul ("when creature dealt damage by this dies").
    #[serde(default)]
    pub damaged_by: Vec<ObjectId>,
    /// Whether this creature has been dealt damage by a source with deathtouch.
    pub dealt_deathtouch_damage: bool,

    // Characteristics (from card data, may be modified by effects later)
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub colors: Vec<crate::types::Color>,
    /// Keywords on this object (populated from `card_data` for real cards, set directly for tokens).
    pub keywords: Vec<crate::types::Keyword>,
    /// Card types on this object (populated from `card_data`, set directly for tokens).
    pub card_types: Vec<crate::types::CardType>,
    /// Subtypes on this object (for tokens — regular cards use CardData.subtypes via registry).
    #[serde(default)]
    pub subtypes: Vec<String>,

    // Targets chosen when this spell was cast (only relevant while on the stack).
    pub targets: Vec<crate::actions::Target>,
    /// Each of `targets`' objects' `zone_change_count` as the spell was put
    /// on the stack (`GameState::put_on_stack`): a target is that object
    /// only while it stays where it is, and one that left and came back is
    /// a new object the spell does not target (CR 400.7, 608.2b).
    #[serde(default)]
    pub target_zone_changes: Vec<u32>,

    // Aura/equipment: what this is attached to.
    pub attached_to: Option<ObjectId>,
    // Curse aura: attached to a player (instead of an object).
    pub attached_to_player: Option<PlayerId>,
    /// Who this was attached to immediately before it left the battlefield —
    /// last known information (CR 608.2) for a Curse whose triggered ability
    /// is still on the stack after the Curse is destroyed. The object-valued
    /// counterpart is `card_state["last_attached_to"]`.
    #[serde(default)]
    pub last_attached_to_player: Option<PlayerId>,

    // Tracks zone changes for staleness detection (XMage pattern).
    pub zone_change_count: u32,

    /// The card this one is printed as, while a copy effect has made
    /// `card_id` another (CR 707.2): what it is again when it leaves the
    /// battlefield (400.7), and what says whether it has another face to
    /// turn up (701.27d). `None` for anything whose `card_id` is its own.
    ///
    /// On a token copy it is set only where the token shows a double-faced
    /// card's face and is not double-faced itself, because what it copies
    /// was not (an Evil Twin showing a Werewolf): 707.8a makes a token of a
    /// double-faced permanent double-faced, and of no other.
    #[serde(default)]
    pub printed_as: Option<CardId>,

    /// The card whose copy effect gave this an ability: "enter as a copy
    /// ... except it has '...'" (CR 707.9a). That ability "becomes part of
    /// the copiable values for the copy", so whatever copies this has it
    /// too, whatever effect does the copying, and it goes when another copy
    /// effect without one writes over this. What the ability is, the card's
    /// `activated_abilities` says of an object that has this.
    ///
    /// Not `printed_as`, which this once shared a field with: the Grizzly
    /// Bears under Essence of the Wild that enters as a copy of the other
    /// player's Evil Twin copying an Essence is printed as Bears and has
    /// the Twin's ability, and an Evil Twin that copies a printed Evil Twin
    /// has the ability and is printed as what it is.
    #[serde(default)]
    pub copied_ability: Option<CardId>,

    /// Whether this object is a token (tokens cease to exist when not on the battlefield).
    pub is_token: bool,
    /// Whether this permanent is legendary (for the legend rule SBA).
    #[serde(default)]
    pub is_legendary: bool,

    /// Whether this spell was cast using flashback (exiled instead of going to graveyard).
    #[serde(default)]
    pub cast_with_flashback: bool,

    /// The zone this spell was cast from (CR 601.2a), recorded as it goes on
    /// the stack. "Whenever you cast a spell from your graveyard" (Burning
    /// Vengeance) is a question about the event, and by the time a trigger is
    /// dispatched the spell has already left the zone it was cast from, so
    /// nothing else can answer it.
    ///
    /// It is not the same question as `cast_with_flashback`: flashback is one
    /// of three ways to cast a spell out of a graveyard in this pool, next to
    /// a card's own permission (Skaab Ruinator) and an alternative cost
    /// (Rooftop Storm). Asking the flashback flag missed the other two.
    #[serde(default)]
    pub cast_from_zone: Option<Zone>,

    /// Per-instance oracle text override (e.g., Bonds of Faith conditional effect).
    /// When set, aura parsing uses this instead of the card's static oracle text.
    #[serde(default)]
    pub instance_oracle_text: Option<String>,

    /// Continuous effects this particular object was given, on top of the ones
    /// printed on its active face (Nevermore's chosen name). Read through
    /// `continuous_effects_of`, which appends them to the face's.
    #[serde(default)]
    pub instance_continuous_effects: Option<Vec<crate::types::ContinuousEffect>>,

    /// Card-specific persistent state (e.g., Fiend Hunter stores the exiled creature ID).
    /// Keyed by purpose string, value is an `ObjectId`.
    #[serde(default)]
    pub card_state: CardState,

    /// Counters on this permanent (+1/+1, -1/-1, etc.).
    pub counters: CounterMap,

    /// Number of regeneration shields (consumed instead of destruction).
    #[serde(default)]
    pub regeneration_shields: u32,

    /// Whether this double-faced card is on its back face.
    #[serde(default)]
    pub is_transformed: bool,

    /// How many times this object has transformed. It only ever counts up.
    ///
    /// CR 701.28f: an ability of a permanent that tries to transform it does
    /// so only if the permanent hasn't transformed since the ability was put
    /// onto the stack. The stack entry records this count as it goes on
    /// ([`GameState::put_on_stack`]), and `transform_quietly` compares (#987).
    #[serde(default)]
    pub transforms: u32,

    /// Whether a state-triggered ability (CR 603.8) for this object is currently
    /// on the stack. While true, the trigger won't fire again.
    #[serde(default)]
    pub state_trigger_on_stack: bool,

    /// Chosen X value for X-cost spells (stored while on the stack).
    #[serde(default)]
    pub x_value: Option<u32>,

    /// Chosen mode index for `ModalChoice` spells (stored while on the stack).
    /// Set when a spell with a `ModalChoice` target requirement is cast.
    #[serde(default)]
    pub chosen_mode: Option<usize>,

    /// Activated abilities used this turn (for once-per-turn tracking).
    #[serde(default)]
    pub abilities_activated_this_turn: IndexSet,

    /// The enters-as-a-copy choice this card's controller made for it
    /// (CR 614.12b, Evil Twin). Recorded *before* the object is put onto the
    /// battlefield, and read by the card's own replacement effect as it
    /// enters, so the permanent is never on the battlefield as its printed
    /// self with the choice still outstanding. Reset on every zone change
    /// (CR 400.7) — a new object makes a new choice.
    #[serde(default)]
    pub entering_copy_choice: EnterAsCopyChoice,

    /// A token's printed characteristics, as the effect that created it set
    /// them, or those of the token that this entered as a copy of (CR 707.2).
    /// `None` for anything else.
    ///
    /// The characteristics layer above splits an object into a printed half
    /// (its active face) and a granted half (the object-level vectors). A
    /// token has no face, so both halves used to share one vector and
    /// nothing could tell them apart. Two things read the wrong half as a
    /// result: the CR 111.4 check took a token's *current* subtypes for the
    /// ones its name was derived from — "once a token is on the battlefield,
    /// changing its name doesn't change its subtype(s), and vice versa", so
    /// Olivia Voldaren making a Zombie token a Vampire looked like a
    /// violation — and `printed_subtypes_of` handed that granted Vampire to
    /// copy effects, which take only copiable values (CR 707.2).
    ///
    /// Written at creation, or as it enters as a copy of a token, and never
    /// again: no other effect changes what it is printed as.
    #[serde(default)]
    pub token_face: Option<TokenFace>,
}

/// The printed half of a token — what the effect that created it said it was
/// (CR 111.4, CR 707.2). The face a token would have if it had a card.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TokenFace {
    pub name: String,
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    pub colors: Vec<crate::types::Color>,
    pub keywords: Vec<crate::types::Keyword>,
    pub card_types: Vec<crate::types::CardType>,
    pub subtypes: Vec<String>,
}

/// The card a token copy is built from (CR 707.2), carried into creation.
///
/// A token created as a copy is not a token of no card: it has the copied
/// card's `CardId`, and with it that card's abilities, triggers and
/// replacement effects, plus the legend-rule flag and the face that is up.
/// Those have to be on the object before it enters the battlefield, because
/// what applies as it enters may make it a copy of something else and write
/// the same fields (#473).
#[derive(Debug, Clone, Copy)]
pub(crate) struct TokenCopyFace {
    pub card_id: CardId,
    pub is_legendary: bool,
    pub is_transformed: bool,
    /// As on the object: set where the token is not double-faced though the
    /// card it copies is.
    pub printed_as: Option<CardId>,
    /// CR 707.2: the copiable values are the printed text *as modified by
    /// other copy effects*, so an "except it has ..." clause the source
    /// picked up when it became a copy (Evil Twin) is copied along with
    /// everything else.
    pub copied_ability: Option<CardId>,
}

/// The tokens one effect makes, on their way onto the battlefield
/// (`GameState::enter_tokens`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArrivingTokens {
    pub tokens: Vec<GameObject>,
    /// Who creates them, and so owns and controls them and is asked what
    /// they enter as.
    pub owner: PlayerId,
    pub enter: TokensEnter,
}

/// What the effect that creates tokens says of how they enter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum TokensEnter {
    #[default]
    AsTheyAre,
    /// "... that are tapped" (Army of the Damned).
    Tapped,
    /// "... that's tapped and attacking" (CR 508.4): `source` is what the
    /// question of which player or planeswalker is asked for. `exiled` is
    /// the card and the words of "Exile that token at end of combat" (Geist
    /// of Saint Traft): "exile the Angel token", to which an "s" is put where
    /// more than one was created.
    Attacking { source: ObjectId, exiled: Option<(CardId, String)> },
}

/// What a permanent's controller is asked before it enters
/// (`GameState::copy_question`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CopyQuestion {
    /// "You may have this creature enter as a copy of any creature on the
    /// battlefield" (Evil Twin).
    MayCopyACreature,
    /// Several permanents' effects each have it enter as a copy of them, and
    /// not of the same thing: one of each kind, the one chosen being the
    /// one applied last (CR 616.1c, f).
    WhichAppliesLast(Vec<ObjectId>),
}

/// Whether a permanent that chooses what to enter as has been asked yet, and
/// what its controller answered (CR 614.12b).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum EnterAsCopyChoice {
    /// The controller has not been asked. Nothing may enter in this state:
    /// `move_object` defers the entry until the choice is made.
    #[default]
    Unasked,
    /// Asked, and declined — "you may" (CR 614.12b). The permanent enters as
    /// its printed self, which for Evil Twin is a 0/0 that dies immediately.
    Declined,
    /// Asked, and answered with the permanent to enter as a copy of.
    Copy(ObjectId),
}

/// What an effect that puts cards onto the battlefield adds to each of them
/// as they arrive (Grimoire of the Dead: "They're black Zombies in addition
/// to their other colors and types").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryAdditions {
    pub colors: Vec<crate::types::Color>,
    pub subtypes: Vec<String>,
}

/// One effect's simultaneous entry, held while a member chooses what to
/// enter as (see `GameState::pending_entry_batches`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryBatch {
    /// Every card the effect puts onto the battlefield, in the order logged.
    pub objects: Vec<ObjectId>,
    /// The controller they enter under, when not their owners.
    pub controller: Option<PlayerId>,
    pub additions: EntryAdditions,
    /// The effect's source, for the log lines.
    pub source_name: String,
    /// What each card's line says happened to it ("returned").
    pub each: String,
    /// What the count line says arrived ("creatures returned from all
    /// graveyards"), if the effect has one.
    pub summary: Option<String>,
}

/// Serde fallback for `GameObject::base_controller` in saves written before
/// the field existed (or whose key was misspelled): a placeholder no player
/// has, which [`objects_from_save`] replaces with the object's owner.
fn unrecorded_controller() -> PlayerId {
    PlayerId(u8::MAX)
}

/// Deserialize `GameState::objects`, giving an object whose save recorded no
/// `base_controller` its owner (CR 110.2a: by default a permanent is
/// controlled by whoever put it onto the battlefield, which is nearly always
/// its owner). The fallback used to be p0 for every object, so p1's own
/// permanents loaded as p0's by default, and a creature p0 stole from p1
/// stayed p0's when the control effect ended (#1047).
fn objects_from_save<'de, D>(d: D) -> Result<ObjectMap, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut objects = ObjectMap::deserialize(d)?;
    for o in objects.values_mut() {
        if o.base_controller == unrecorded_controller() {
            o.base_controller = o.owner;
        }
    }
    Ok(objects)
}

/// A player's state.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayerState {
    pub id: PlayerId,
    pub life: i32,
    pub mana_pool: ManaPool,
    pub land_plays_remaining: u32,
    pub lost: bool,
    /// Why `lost` is set (CR 104.3), recorded so the end-of-game report can
    /// say how the game was decided rather than only who won (issue #86).
    #[serde(default)]
    pub loss_reason: Option<crate::events::LossReason>,
    pub has_drawn_from_empty: bool,
    /// Order of cards in library (first element is top of library).
    pub library_order: Vec<ObjectId>,
    /// CR 404.2: the graveyard is a single face-up pile with an order, and
    /// that order is arrival order — first element is the bottom, last is the
    /// card that got there most recently. Public information, and the answer
    /// to "which three cards did that mill just put here".
    #[serde(default)]
    pub graveyard_order: Vec<ObjectId>,
    /// Number of mulligans this player has taken, one they have just declared
    /// included: how many cards the latest puts on the bottom (CR 103.5). At
    /// most seven.
    #[serde(default)]
    pub mulligan_count: u32,
    /// True once this player has chosen `MulliganKeep`, or has no card left
    /// to keep and so no further mulligan to take.
    /// Players with `mulligan_kept = true` are skipped in subsequent
    /// mulligan rounds.
    #[serde(default)]
    pub mulligan_kept: bool,
}

impl PlayerState {
    #[must_use]
    pub fn new(id: PlayerId) -> Self {
        Self {
            id,
            life: 40, // commander starting life
            mana_pool: ManaPool::new(),
            land_plays_remaining: 1,
            lost: false,
            loss_reason: None,
            has_drawn_from_empty: false,
            library_order: Vec::new(),
            graveyard_order: Vec::new(),
            mulligan_count: 0,
            mulligan_kept: false,
        }
    }

    /// Draw the top card of the library. Returns None if library is empty.
    pub fn draw_top_card(&mut self) -> Option<ObjectId> {
        if self.library_order.is_empty() {
            self.has_drawn_from_empty = true;
            None
        } else {
            Some(self.library_order.remove(0))
        }
    }

    /// Remove the top card from the library without setting `has_drawn_from_empty`.
    /// Used for reveal/search loops that are NOT drawing (e.g., Mirror-Mad Phantasm).
    pub fn reveal_top_card(&mut self) -> Option<ObjectId> {
        if self.library_order.is_empty() {
            None
        } else {
            Some(self.library_order.remove(0))
        }
    }
}

/// Where a card goes when an effect puts it into a library.
///
/// A library has an order, so no effect can put a card into one without
/// saying where: CR 701.15a ("put ... on top of") and CR 701.17a ("on the
/// bottom of") are separate keyword actions for that reason. Shuffling in is
/// [`LibraryPosition::Bottom`] followed by a shuffle, which is what the
/// shuffle makes of any position.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryPosition {
    Top,
    Bottom,
}

/// One "gain control of X for as long as you control this permanent" effect
/// (CR 611.2b).
///
/// The duration ends the *moment* its condition stops being true, however that
/// happens — the source leaving the battlefield is the obvious way, but an
/// opponent taking the source with Act of Treason ends it just as surely, with
/// no zone change to notice. Reverting only in the source's
/// `on_leave_battlefield` handled the first and missed the second, so the
/// condition is written down here and checked with the state-based actions
/// instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlEffect {
    /// The permanent whose control was gained.
    pub object: ObjectId,
    /// Who controls it while the effect lasts.
    pub controller: PlayerId,
    /// Who controlled it before, and gets it back when the effect ends.
    pub original_controller: PlayerId,
    /// The permanent the duration depends on ("...for as long as you control
    /// **Olivia Voldaren**").
    pub source: ObjectId,
    /// Who has to keep controlling `source`. The effect ends if `source`
    /// leaves the battlefield or comes under anyone else's control.
    pub source_controller: PlayerId,
    /// When this effect was created (CR 613.7a). Two control effects on one
    /// permanent are applied in this order, so the highest timestamp is the
    /// one whose controller the permanent actually has.
    #[serde(default)]
    pub timestamp: u64,
}

/// A layer-7b effect setting a permanent's power and/or toughness to a
/// specific value (CR 613.4b).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetPtEffect {
    pub object: ObjectId,
    /// `None` leaves that half alone: Tree of Redemption sets only toughness.
    pub power: Option<i32>,
    pub toughness: Option<i32>,
    /// CR 613.7a: several 7b effects on one permanent apply in this order,
    /// so the highest timestamp is the one that decides.
    pub timestamp: u64,
}

/// Combat state, tracking attackers and blockers.
///
/// Ordered collections ([`IdMap`], [`IdSet`]), not hashed ones: combat
/// damage is dealt and prompts are built by iterating these, and a
/// `HashMap`'s per-process iteration order made the same seeded game deal
/// its damage — and offer its blocker choices — in a different order on
/// each replay.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CombatState {
    /// Map of attacker `ObjectId` -> defending `PlayerId`. Every attacker is
    /// in here — one attacking a planeswalker defends against its controller
    /// (CR 508.1a), and additionally appears in `planeswalker_defenders`.
    pub attackers: IdMap<PlayerId>,
    /// Attackers sent at a planeswalker rather than at the player:
    /// attacker -> the planeswalker it attacks.
    #[serde(default)]
    pub planeswalker_defenders: IdMap<ObjectId>,
    /// Map of attacker `ObjectId` -> list of blockers assigned to it, in the
    /// order the blocks were declared.
    pub blocker_assignments: IdMap<Vec<ObjectId>>,
    /// Attackers that became blocked when blockers were declared. Blocked-ness
    /// is permanent for the combat (CR 509.1h): an attacker whose blockers all
    /// leave combat is still blocked (deals no combat damage without trample),
    /// which `blocker_assignments` alone can't express once its list empties.
    #[serde(default)]
    pub blocked_attackers: IdSet,
    /// Creatures that blocked when blockers were declared and have not
    /// themselves been removed from combat: the blocking creatures (CR
    /// 509.1g). The mirror of `blocked_attackers`. A blocker whose attacker
    /// leaves combat is still a blocking creature, blocking nothing — it
    /// assigns no combat damage (CR 510.1d), but it still counts for
    /// whether the phase gets a first-strike step (CR 510.4) and for
    /// "blocking creature" (CR 506.4). `blocker_assignments` alone can't say
    /// this once the attacker's entry is gone (#983, the blocker side of
    /// #725). Read through `CombatState::blocking`.
    #[serde(default)]
    pub blocking_creatures: IdSet,
    /// Creatures that had first/double strike when first-strike combat damage
    /// was dealt (CR 510.5): they don't deal damage again in the regular
    /// combat damage step unless they have double strike.
    #[serde(default)]
    pub dealt_first_strike: IdSet,
    /// Whether any attackers were declared this combat. CR 508.8 skips the
    /// declare blockers and combat damage steps when none were — and the
    /// question is about the declaration, not about who is still in combat,
    /// so `attackers.is_empty()` can't answer it (a lone attacker removed
    /// from combat during the declare attackers step leaves the map empty,
    /// but the steps still happen).
    #[serde(default)]
    pub any_attackers_declared: bool,
    /// The amounts the attacking player chose at `AssignCombatDamage`
    /// prompts in the combat damage step under way (CR 510.1c): attacker
    /// -> (blocker, amount), in the order they were asked. A blocker with
    /// no entry takes the default: lethal, or what is left if that is less,
    /// and the rest forward.
    /// Consumed and cleared when the step's damage is queued, so the
    /// first-strike step's answers never carry into the regular step.
    #[serde(default)]
    pub chosen_damage: IdMap<Vec<(ObjectId, u32)>>,
}

impl CombatState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `id` is a blocking creature (CR 509.1g) — including one
    /// blocking nothing because its attacker left combat (CR 510.1d).
    ///
    /// Also reads `blocker_assignments`, so a save from before
    /// `blocking_creatures` existed answers the same way it used to.
    #[must_use]
    pub fn is_blocking(&self, id: ObjectId) -> bool {
        self.blocking_creatures.contains(&id)
            || self.blocker_assignments.values().any(|bs| bs.contains(&id))
    }

    /// Whether `f` holds of some blocking creature (see `is_blocking`).
    ///
    /// Two loops, not a set gathered through `flatten`: Kani follows a
    /// `Flatten` it is asked for the next item of through every round its
    /// loop is unwound to, and one blocker so gathered cost the combat
    /// damage proofs half a million steps where these cost ten thousand.
    pub fn any_blocking(&self, mut f: impl FnMut(ObjectId) -> bool) -> bool {
        for &id in self.blocking_creatures.iter() {
            if f(id) {
                return true;
            }
        }
        for blockers in self.blocker_assignments.values() {
            for &id in blockers {
                if f(id) {
                    return true;
                }
            }
        }
        false
    }
}

/// Context for an X-cost activated ability whose effect is deferred until
/// the player completes the funding choice. Populated when the
/// `ActivateAbility` handler sets up a `ChooseXFunding` prompt; consumed
/// when that prompt resolves to fire the ability's effect with the
/// now-known X value.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingAbilityEffect {
    /// The permanent that owns the ability.
    pub source_id: ObjectId,
    /// Which of its activated abilities was activated.
    pub ability_index: usize,
    /// The card whose behavior contributed this ability (may differ from
    /// the source permanent for aura-granted abilities / Evil Twin).
    pub behavior_card_id: CardId,
    /// Targets chosen at activation time.
    pub targets: Vec<crate::actions::Target>,
    /// Human-readable description of the ability (for log message).
    pub description: String,
    /// Player who activated the ability.
    pub activator: PlayerId,
    /// What the ability asks of its target, read before its costs were paid
    /// (the source may be gone by the time X is funded).
    #[serde(default)]
    pub target_requirement: Option<crate::cards::TargetRequirement>,
    /// The costs this activation has NOT paid yet, because X had not been
    /// announced (CR 601.2b precedes 601.2h, via 602.2b). `None` means the
    /// costs were already paid — the old order, kept only so a save written
    /// under it still loads.
    #[serde(default)]
    pub unpaid: Option<DeferredActivationCost>,
    /// The ability has an X to announce once the creatures it taps are
    /// chosen (issue #670). False for the X-funding stash itself, which is
    /// already that announcement.
    #[serde(default)]
    pub has_x: bool,
}

/// The whole cost of an activation, held while its X is announced.
///
/// The ability path used to tap the permanent, pay the mana, remove the
/// counters and perform the SACRIFICE, and only then ask what X was — a
/// prompt whose only purpose was to confirm a cost after that cost had been
/// charged, and therefore one with nothing to cancel. CR 602.2b applies the
/// CR 601.2 sequence to activating an ability, and in that sequence 601.2b
/// (announce X) precedes 601.2h (pay the total cost). The cast path already
/// worked this way; this is the same stash (issue #290).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeferredActivationCost {
    /// Mana sources to tap before paying, as `legal_actions` planned them.
    pub tap_plan: Vec<(ObjectId, usize)>,
    /// The mana cost with X stripped out; the X half is the funding response.
    pub non_x_mana_cost: crate::types::ManaCost,
    /// The `{T}` in the cost, if any.
    pub requires_tap: bool,
    /// Counters to remove from the source.
    pub counter_cost: Option<(crate::types::CounterType, u32)>,
    /// The creature the player chose to sacrifice, when the cost lets them
    /// choose one.
    pub sacrifice: Option<ObjectId>,
    pub sacrifice_cost: crate::cards::SacrificeCost,
    pub once_per_turn: bool,
    /// The creatures the player chose to tap for a "tap N creatures you
    /// control" cost (issue #670). Empty for an ability without one.
    #[serde(default)]
    pub tapped_creatures: Vec<ObjectId>,
}

/// Context stashed between `CastSpell` action submission and the follow-up
/// `ChooseXFunding` resolution for X-cost spells. The spell stays in its
/// originating zone (Hand for normal casts, Graveyard for flashback/
/// cast-from-graveyard) until funding completes — per CR 601.2h → 601.2i
/// the total cost is paid before the spell becomes cast. Once funding
/// resolves the engine executes the stashed plan atomically: tap mana,
/// pay mana (non-X + X), pay additional costs, move to stack, fire
/// `SpellCast`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingSpellCast {
    /// The spell object being cast (still in its origin zone).
    pub object_id: ObjectId,
    /// Player casting the spell.
    pub player: PlayerId,
    /// Card ID for behavior / `card_data` lookups.
    pub card_id: CardId,
    /// Chosen targets.
    pub targets: Vec<crate::actions::Target>,
    /// Chosen sacrifice for `AdditionalCost::SacrificeCreature`, if any.
    pub sacrifice: Option<ObjectId>,
    /// Chosen graveyard cards for `ExileXFromGraveyard` /
    /// `ExileCreaturesFromGraveyard` additional costs.
    pub exile_ids: Vec<ObjectId>,
    /// Count chosen for `ExileXFromGraveyard`.
    pub exile_count: Option<u32>,
    /// Autotap plan produced by `compute_autotap` on the non-X portion.
    pub tap_plan: Vec<(ObjectId, usize)>,
    /// Alternative cost (e.g. Rooftop Storm) if in effect.
    pub alternative_cost: Option<crate::types::ManaCost>,
    /// Non-X portion of the spell's mana cost (ready for `auto_pay`).
    pub non_x_mana_cost: crate::types::ManaCost,
    /// True if this is a flashback cast.
    pub is_flashback: bool,
    /// True if this is a cast from the graveyard under the card's own
    /// permission (CR 601.3a) rather than from hand. Recorded here because
    /// by the time the cast finalizes the spell is on the stack and the zone
    /// it came from can no longer be read off it.
    #[serde(default)]
    pub cast_from_graveyard: bool,
}

/// What the engine is waiting for the player to do.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[repr(u8)] // a tag of its own, for the proofs: scripts/precise-enums.py says why
pub enum AwaitingAction {
    DeclareAttackers,
    DeclareBlockers { defending_player: PlayerId },
    DiscardToHandSize { player: PlayerId, discard_count: usize },
    /// A card or trigger needs a player to make a choice during resolution.
    ResolutionChoice {
        player: PlayerId,
        source: ObjectId,
        choice: ResolutionChoiceKind,
    },
    /// London mulligan: `player` declares whether they will take a mulligan.
    MulliganDecision { player: PlayerId },
    /// London mulligan: `player` has drawn a new hand and must put `count`
    /// cards of it on the bottom of their library (one per mulligan taken).
    BottomAfterMulligan { player: PlayerId, count: usize },
}

/// The starting hand size (CR 103.5): the cards each mulligan draws, and the
/// most mulligans a player may take, the seventh leaving them an opening
/// hand of no cards.
pub const OPENING_HAND_SIZE: usize = 7;

/// One trigger as a `ChooseTriggerOrder` prompt describes it, in parts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriggerOrderOption {
    /// The object whose ability this is.
    pub source: ObjectId,
    /// Its name, from the face the ability triggered from (#996).
    pub source_name: String,
    /// Its power and toughness, when it is a creature on the battlefield.
    pub power_toughness: Option<(i32, i32)>,
    /// What kind of trigger: "dies trigger", "upkeep trigger".
    pub kind: String,
    /// What the ability does, in the card's own words (may be empty), with
    /// the creature it calls "that Vampire" named (#835).
    pub ability: String,
    /// What set it off: "Unruly Mob (#23) died", "the upkeep step began".
    pub cause: String,
}

/// Describes what kind of mid-resolution choice is needed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[repr(u8)] // a tag of its own, for the proofs: scripts/precise-enums.py says why
pub enum ResolutionChoiceKind {
    /// Choose whether to pay a cost (Frightful Delusion's "pay {1}").
    PayOrNot {
        description: String,
        spell_id: ObjectId,
        source_spell_id: ObjectId,
        /// What the player is being asked to pay. The engine offers the "pay"
        /// answer only when they can produce this much (CR 608.2g), and pays
        /// exactly this when they take it — it used to be hardcoded to {1} at
        /// the one place that deducted it.
        cost: crate::types::ManaCost,
    },
    /// Choose one target from a list (damage, destroy, return, counters).
    ChooseTarget {
        description: String,
        options: Vec<crate::actions::Target>,
        optional: bool,
        effect: PendingEffect,
    },
    /// A yes/no choice ("you may" abilities).
    /// If yes, the card's trigger continues with its effect.
    /// If no, nothing happens.
    YesNo {
        description: String,
        source_card: ObjectId,
    },
    /// Choose a card from hand to discard (Murder of Crows, future discard effects).
    ChooseCardFromHand {
        description: String,
        player: PlayerId,
        cards: Vec<ObjectId>,
        /// Whether the engine discards the chosen card as soon as it is
        /// chosen. True for an ordinary one-player discard.
        ///
        /// False when this is one of several choices being collected under
        /// CR 101.4 — "each player discards a card" has every player choose in
        /// APNAP order and the cards leave their hands *simultaneously*, so
        /// the source card holds the choices and discards them together once
        /// the last player has chosen. Discarding as we go would let a discard
        /// trigger fire, and be seen, while a later player is still choosing.
        discard_immediately: bool,
        /// How many cards this player still has to discard, counting this
        /// one. "Target player discards two cards" is one choice with
        /// `remaining: 2`; the engine re-presents it against the refreshed
        /// hand until the count runs out or the hand does.
        ///
        /// Brain Weevil used to chain its second discard itself, keeping the
        /// target player between the two in `card_state` — a
        /// `String -> ObjectId` map — as `ObjectId(player.0 as u64)`, read
        /// back with an `unwrap_or(u8::MAX)` that would have named a player
        /// who does not exist. Discarding N cards is not one card's problem.
        ///
        /// Only meaningful with `discard_immediately`: the CR 101.4 path,
        /// where several players each choose one card and they leave together,
        /// always collects exactly one per player.
        remaining: usize,
    },
    /// Choose one of a set of cards the player has *looked at* to keep
    /// (Forbidden Alchemy).
    ///
    /// Looking at a card is not revealing it (CR 701.18a): only the player
    /// who looked knows what these are, and the one they take goes to a
    /// hidden zone (CR 400.2). This used to be called `ChooseFromRevealed`
    /// with a field named `revealed`, and the handler logged the names at
    /// `Event` accordingly, which put all four cards and the one kept into
    /// the shared --log and both seats' on-screen LOG pane (issue #217).
    /// The name is the fix as much as the log level is.
    ChooseFromLookedAt {
        description: String,
        looked_at: Vec<ObjectId>,
    },
    /// Search library for a card matching criteria and choose one (Garruk -1, etc.).
    /// All matching cards are shown to the player. They pick one to put into hand.
    /// After choosing, the library is shuffled.
    ChooseFromLibrary {
        description: String,
        /// All cards in the library that match the search criteria.
        options: Vec<ObjectId>,
        /// The player whose library is being searched.
        searcher: PlayerId,
        /// The source permanent that initiated the search.
        source_id: ObjectId,
        /// Where the found card goes (CR 701.19). Hand for a tutor, battlefield
        /// for a land-fetch. This used to be hardcoded to `Hand`, which is why
        /// every card that fetched onto the battlefield hand-rolled its own
        /// search instead of using this.
        destination: Zone,
        /// Whether it arrives tapped — only meaningful for the battlefield.
        tapped: bool,
    },
    /// Choose a permanent type from a list of options (Creeping Renaissance).
    ChooseCardType {
        description: String,
        options: Vec<String>,
        controller: PlayerId,
    },
    /// CR 603.3b: a player whose abilities triggered simultaneously puts them
    /// on the stack in any order. Answered by `ChosenIndex`: the chosen
    /// trigger goes on the stack *next*, so of the group the one chosen last
    /// resolves first. Raised only when the group holds at least two
    /// distinguishable triggers — several instances of the same ability from
    /// the same source are interchangeable where the ability reads nothing
    /// of what set it off (`CardBehavior::reads_its_event`), and are not
    /// worth a prompt.
    ChooseTriggerOrder {
        description: String,
        /// Display names of the triggers still to be ordered, parallel to
        /// `indices`.
        options: Vec<String>,
        /// Which pending queue the group lives in (AP or NAP). No player
        /// receives priority while this prompt is up, so the queue cannot
        /// change underneath it.
        ap_queue: bool,
        /// Positions of the group's triggers in that queue, parallel to
        /// `options`.
        indices: Vec<usize>,
        /// What each trigger is, in parts, parallel to `options` — the
        /// source, its P/T, the ability, and what set it off — so a player
        /// ordering a dozen can be shown everything about each of them,
        /// not one line of prose per row (issue #325). Empty in a prompt
        /// saved before this field existed.
        #[serde(default)]
        details: Vec<TriggerOrderOption>,
    },

    /// CR 510.1c: the attacking player divides a blocked attacker's combat
    /// damage among its blockers as they choose, one blocker at a time, any
    /// amounts, lethal or not. Whatever is not assigned here goes on to the
    /// next blocker, the last taking all that is left; or, with trample,
    /// past the last one, if every blocker was assigned lethal damage (CR
    /// 702.19b).
    ///
    /// Answered by `ChosenIndex` over `options`: index `i` assigns
    /// `min + i`. Raised only where there is a choice (`min < max`): at a
    /// blocker that is not the last while damage is left, from none; and at
    /// the last blocker of an attacker with trample, every blocker before
    /// it assigned lethal damage and more than lethal to it left, from
    /// lethal.
    AssignCombatDamage {
        description: String,
        /// The attacker whose damage is being divided.
        attacker: ObjectId,
        /// The blocker this prompt assigns to.
        blocker: ObjectId,
        /// The least `blocker` may be assigned.
        min: u32,
        /// All the attacker's damage not yet assigned: the most it may be.
        max: u32,
        /// What is lethal damage to `blocker` now: its toughness less the
        /// damage marked on it, and no more than 1 from a source with
        /// deathtouch (CR 702.19b, 702.2c). Any amount from this up is
        /// lethal; it may be more than `max`. A prompt saved before this
        /// field existed had it as its `min` and reads here as 0:
        /// `combat::default_assignment` gives the same for both.
        #[serde(default)]
        lethal: u32,
        /// One label per amount, `min..=max` in order.
        options: Vec<String>,
        /// Which combat damage step this is (CR 510.4): the first-strike
        /// step, or the regular one.
        first_strike_only: bool,
    },
    /// CR 616.1: two or more replacement and/or prevention effects apply to
    /// one damage event and the order changes what happens, so the affected
    /// player — the damaged player, or the damaged permanent's controller —
    /// chooses which applies first. Answered by `ChosenIndex` over
    /// `options`. The chosen effect applies, and the effects that still
    /// apply to the event as modified are asked about again if the order
    /// among them still matters (issue #323).
    ChooseDamageEffect {
        description: String,
        /// The effects that apply, parallel to `options`.
        effects: Vec<crate::damage::DamageEffect>,
        /// What each would do, for the player choosing.
        options: Vec<String>,
        /// The event as it stands — the first unsettled entry of
        /// `pending_damage`, which the answer is checked against.
        source: ObjectId,
        target: crate::events::DamageTarget,
        amount: u32,
        kind: crate::damage::DamageKind,
    },
    /// Divide permanents into two piles (Liliana of the Veil -6).
    /// The choosing player selects a subset to form pile 1; the rest form pile 2.
    /// After division, the target player chooses which pile to sacrifice.
    DividePermanentsIntoPiles {
        description: String,
        /// All permanents to divide.
        permanents: Vec<ObjectId>,
        /// The player who will choose which pile to sacrifice (the target player).
        target_player: PlayerId,
        /// The source permanent (Liliana).
        source_id: ObjectId,
    },
    /// Choose one of two piles to sacrifice (Liliana of the Veil -6, step 2).
    ChoosePile {
        description: String,
        /// Permanents in pile 1.
        pile_1: Vec<ObjectId>,
        /// Permanents in pile 2.
        pile_2: Vec<ObjectId>,
        /// The source permanent (Liliana).
        source_id: ObjectId,
    },
    /// Choose a card name from all implemented nonland cards (Nevermore).
    ChooseCardName {
        description: String,
        /// All valid card names the player can choose from.
        options: Vec<String>,
        /// The source permanent that needs the chosen name.
        source_id: ObjectId,
    },
    /// Choose how to fund X for an X-cost spell or activated ability.
    ///
    /// The player picks specific mana sources to tap plus amounts to drain
    /// from each color in their pool; the sum determines X. This replaces
    /// the older `ChooseXValue` flow which only let the player pick X as a
    /// single number and auto-selected sources.
    ///
    /// Rules ordering: this prompt runs BEFORE the spell is placed on the
    /// stack and before `SpellCast`-style triggers fire, matching CR 601.2b
    /// (announce X) → 601.2h (pay total cost) → 601.2i (spell becomes cast).
    /// Choose which cards to exile from the graveyard as an additional
    /// cost to cast a spell with `AdditionalCost::ExileXFromGraveyard`
    /// (Harvest Pyre) or `AdditionalCost::ExileCreaturesFromGraveyard(n)`
    /// (Stitched Drake / Skaab Ruinator / Makeshift Mauler / Corpse
    /// Lunge).
    ///
    /// Rules ordering: this prompt runs BEFORE the spell is placed on the
    /// stack. Per CR 601.2h → 601.2i the total cost (including additional
    /// costs) is paid before the spell becomes cast. The engine stashes
    /// the partially-specified cast context on
    /// [`GameState::pending_spell_cast`]; the resolution handler fills in
    /// the chosen exile set and executes the cast atomically (tap mana,
    /// pay mana, exile cards, move to stack, fire `SpellCast`).
    ///
    /// For `ExileXFromGraveyard` (variable count): any size `0..=options.len()`
    /// is legal — the damage/etc. scales with X. For
    /// `ExileCreaturesFromGraveyard(n)` (fixed count): exactly `n` must be
    /// chosen. The count constraint is surfaced to players via `min`/`max`
    /// and enforced at resolve time.
    /// CR 601.2c: the targets for a spell whose requirement is "up to N",
    /// chosen as a set rather than enumerated as one cast per subset.
    ///
    /// Enumerating them is `sum(C(n, k))`: Memory's Journey with a
    /// fifteen-card graveyard is about 1,150 `CastSpell` actions, one per
    /// way of naming up to three cards, and that list IS the menu a
    /// non-interactive seat reads.
    ChooseTargetSet {
        description: String,
        /// The legal targets for the "up to" slot.
        options: Vec<crate::actions::Target>,
        /// How many may be chosen. `min` is 0 for a plain "up to N".
        min: usize,
        max: usize,
        /// The spell being cast, still in its origin zone.
        source_id: ObjectId,
        /// The targets already fixed by the earlier slots of the
        /// requirement — Memory's Journey names a player first.
        fixed: Vec<crate::actions::Target>,
        /// For a modal spell whose count is its mode, what each count may
        /// name (Ghoulcaller's Chant: one creature card, or two Zombie
        /// cards). A set of that size must come from that list. Empty when
        /// every count draws from all of `options`.
        #[serde(default)]
        by_count: Vec<(usize, Vec<crate::actions::Target>)>,
    },
    /// Choose a set of objects while something resolves, and run the
    /// source's effect on each of them.
    ///
    /// The set form of [`ChooseTarget`](Self::ChooseTarget), for an effect
    /// that names a number rather than a target: "that player exiles two
    /// cards from their graveyard" is one question with two answers, and
    /// asking it twice in a row is two screens of `n` rows where one screen
    /// of `n` rows will do.
    ///
    /// Not [`ChooseTargetSet`](Self::ChooseTargetSet), which belongs to a
    /// cast still in its origin zone and resumes it; nothing is mid-cast
    /// here.
    ChooseObjectSet {
        description: String,
        options: Vec<ObjectId>,
        /// How many must be chosen, and how many may be. Both are clamped to
        /// what is actually there — a graveyard of one cannot yield two.
        min: usize,
        max: usize,
        /// Applied once per chosen object, in the order chosen.
        effect: PendingEffect,
    },
    ChooseExileFromGraveyard {
        description: String,
        /// Graveyard cards eligible for exile — filtered per the spell's
        /// additional cost (creatures only for Stitched Drake et al.,
        /// all cards for Harvest Pyre).
        options: Vec<ObjectId>,
        /// Minimum number of cards the player must choose.
        min: usize,
        /// Maximum number of cards the player may choose.
        max: usize,
        /// The spell being cast (currently in its origin zone until the
        /// prompt resolves).
        source_id: ObjectId,
    },
    ChooseXFunding {
        description: String,
        /// All available funding options (pool mana + tap sources).
        options: crate::funding::FundingOptions,
        /// For spells: the object being cast (currently in `Zone::Stack` as a
        /// staging area with `x_value = None` until funding completes).
        /// For abilities: the source permanent.
        source_id: ObjectId,
        /// True for activated abilities (sets `last_activated_x_value`),
        /// false for spells (sets `obj.x_value` on the stack object).
        is_ability: bool,
    },
}

/// What happens to the chosen target when a `ResolutionChoice` is resolved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[repr(u8)] // a tag of its own, for the proofs: scripts/precise-enums.py says why
pub enum PendingEffect {
    /// Deal N damage to the chosen target.
    /// CR 119.3: damage has a source, and the source is an object — not its
    /// name. The name used to ride along beside it and was read by nothing:
    /// `deal_damage` writes the log line itself, from the source object.
    DealDamage { amount: u32, source_id: ObjectId },
    /// Destroy the chosen permanent.
    Destroy { source_name: String },
    /// Apply -N/-M until end of turn to the chosen creature.
    DebuffUntilEOT { power: i32, toughness: i32, source_name: String },
    /// Target creature can't block this turn.
    CantBlockThisTurn { source_name: String },



    /// Destroy target creature matching a filter (Reaper from the Abyss).
    DestroyCreature { source_name: String },

    /// Return the chosen object to its owner's hand.
    ReturnToHand { source_name: String },




    /// Sacrifice the chosen creature (generic sacrifice, e.g. Liliana -2).
    SacrificeCreature { source_name: String },
    /// The answer to what a permanent enters as a copy of: "you may have
    /// this creature enter as a copy of any creature on the battlefield"
    /// (Evil Twin), or which of several effects that make it a copy applies
    /// last (CR 614.12a, 616.1c). `object` is the permanent that is *about
    /// to* enter: a card still on the stack (or wherever it is coming from)
    /// or a token not on the battlefield yet, and recording the answer is
    /// what releases its deferred entry.
    EnterAsCopy { object: ObjectId },







    /// The legend rule: the chosen permanent is KEPT, all others with the same name
    /// under that player's control are sent to the graveyard.
    LegendRuleKeep { player: PlayerId, legend_name: String },
    /// CR 603.3d: attach the chosen target to the next pending trigger
    /// in the AP/NAP push queue, then push it onto the stack and continue
    /// processing remaining pending triggers.
    /// A deferred resolution that belongs to the card that queued it.
    ///
    /// The engine routes the chosen target back to `source_id`'s behavior via
    /// `CardBehavior::resolve_card_effect` and does nothing else. Use this for
    /// anything card-specific: the alternative is a new engine enum variant
    /// plus an engine match arm executing one card's rules, which is how the
    /// engine ended up knowing about Ghost Quarter, Moorland Haunt, Curse of
    /// Oblivion and Elder Cathar's Human bonus by name.
    ///
    /// `key` distinguishes multiple deferred effects on the same card; a card
    /// with only one can pass `""`. Carry extra state in the source's
    /// `card_state`, not in new engine variants.
    CardEffect { source_id: ObjectId, key: String },

    AttachTargetToPendingTrigger,

    /// CR 508.4b: a token put onto the battlefield attacking was never
    /// declared as an attacker; its controller chooses which player or
    /// planeswalker it is attacking as it's created. The chosen target is a
    /// `Target::Player` (an opponent) or a `Target::Object` (a planeswalker an
    /// opponent controls). `remaining` carries the tokens still to be asked
    /// about — a multi-token creation (Kessig Cagebreakers) chains one choice
    /// per token, per its ruling ("You declare which player or planeswalker
    /// **each** token is attacking"). `source_id` names the prompt.
    TokenAttacks { token_id: ObjectId, remaining: Vec<ObjectId>, source_id: ObjectId },
    /// Not an effect: the creatures an activation taps as part of its cost
    /// ("Tap two untapped creatures you control" — Skirsdag High Priest),
    /// asked through `ChooseObjectSet` while the activation waits in
    /// `pending_ability_effect` with nothing paid (CR 602.2b, 601.2h; issue
    /// #670). The flag that tells every surface the set is a cost, and that
    /// backing out (`CancelCast`) is allowed. `source_id` is the permanent
    /// whose ability is being activated.
    PayActivationTaps { source_id: ObjectId },
}

/// Game result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GameResult {
    Winner(PlayerId),
    Draw,
}

/// Day/night state for werewolf transform tracking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DayNight {
    Day,
    Night,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::CardId;

    #[test]
    fn create_and_move_object() {
        let registry = crate::cards::CardRegistry::with_all_cards();
        let mut state = GameState::new(2);
        let id = state.create_object(CardId(1), PlayerId(0), Zone::Hand, None, None);

        assert_eq!(state.get_object(id).unwrap().zone, Zone::Hand);

        state.move_object(id, Zone::Battlefield, &registry);
        let obj = state.get_object(id).unwrap();
        assert_eq!(obj.zone, Zone::Battlefield);
        assert!(obj.summoning_sick);
        assert_eq!(obj.zone_change_count, 1);
    }

    #[test]
    fn objects_in_zone_filters_correctly() {
        let mut state = GameState::new(2);
        let p0 = PlayerId(0);
        let p1 = PlayerId(1);

        state.create_object(CardId(1), p0, Zone::Hand, None, None);
        state.create_object(CardId(2), p0, Zone::Hand, None, None);
        state.create_object(CardId(1), p1, Zone::Hand, None, None);

        assert_eq!(state.objects_in_zone(Zone::Hand, p0).len(), 2);
        assert_eq!(state.objects_in_zone(Zone::Hand, p1).len(), 1);
    }

    #[test]
    fn leaving_battlefield_resets_state() {
        let registry = crate::cards::CardRegistry::with_all_cards();
        let mut state = GameState::new(2);
        let id = state.create_object(CardId(1), PlayerId(0), Zone::Battlefield, Some(2), Some(2));

        {
            let obj = state.get_object_mut(id).unwrap();
            obj.tapped = true;
            obj.damage_marked = 1;
        }

        state.move_object(id, Zone::Graveyard, &registry);
        let obj = state.get_object(id).unwrap();
        assert!(!obj.tapped);
        assert_eq!(obj.damage_marked, 0);
        assert!(!obj.summoning_sick);
    }

    #[test]
    fn draw_from_empty_library() {
        let mut state = GameState::new(2);
        let player = state.get_player_mut(PlayerId(0));
        assert!(player.draw_top_card().is_none());
        assert!(player.has_drawn_from_empty);
    }

    #[test]
    fn face_data_uses_back_face_when_transformed() {
        let registry = crate::cards::CardRegistry::with_all_cards();
        let mut state = GameState::new(2);
        let dfc = registry.get_id_by_name("Daybreak Ranger").unwrap();
        let id = state.create_object(dfc, PlayerId(0), Zone::Battlefield, Some(2), Some(2));

        assert_eq!(state.face_data(id, &registry).unwrap().name, "Daybreak Ranger");
        state.get_object_mut(id).unwrap().is_transformed = true;
        assert_eq!(state.face_data(id, &registry).unwrap().name, "Nightfall Predator");
    }

    #[test]
    fn card_types_of_falls_back_to_registry_for_non_tokens() {
        let registry = crate::cards::CardRegistry::with_all_cards();
        let mut state = GameState::new(2);
        let pike = registry.get_id_by_name("Runechanter's Pike").unwrap();
        // Non-token permanents have empty object-level card_types.
        let id = state.create_object(pike, PlayerId(0), Zone::Battlefield, None, None);
        assert!(state.get_object(id).unwrap().card_types.is_empty());

        assert!(state.has_card_type(id, crate::types::CardType::Artifact, &registry));
        assert!(!state.is_creature(id, &registry));
    }

    #[test]
    fn is_creature_covers_cards_tokens_and_anonymous_objects() {
        let registry = crate::cards::CardRegistry::with_all_cards();
        let mut state = GameState::new(2);

        let bears = registry.get_id_by_name("Grizzly Bears").unwrap();
        let card = state.create_object(bears, PlayerId(0), Zone::Battlefield, Some(2), Some(2));
        assert!(state.is_creature(card, &registry));

        // Anonymous object with P/T (test convention).
        let anon = state.create_object(CardId(9999), PlayerId(0), Zone::Battlefield, Some(1), Some(1));
        assert!(state.is_creature(anon, &registry));

        // Aura: no P/T, not a creature.
        let pacifism = registry.get_id_by_name("Pacifism").unwrap();
        let aura = state.create_object(pacifism, PlayerId(0), Zone::Battlefield, None, None);
        assert!(!state.is_creature(aura, &registry));
    }

    #[test]
    fn subtypes_of_is_transform_aware() {
        let registry = crate::cards::CardRegistry::with_all_cards();
        let mut state = GameState::new(2);
        let dfc = registry.get_id_by_name("Daybreak Ranger").unwrap();
        let id = state.create_object(dfc, PlayerId(0), Zone::Battlefield, Some(2), Some(2));

        assert!(state.has_subtype(id, "Human", &registry));
        state.get_object_mut(id).unwrap().is_transformed = true;
        let subs = state.subtypes_of(id, &registry);
        assert!(subs.iter().any(|s| s == "Werewolf"), "back face subtypes: {subs:?}");
    }

    #[test]
    fn equipment_dynamic_pt_does_not_leak_into_own_effective_pt() {
        // Runechanter's Pike implements dynamic_pt for the equipped creature.
        // The equipment itself (base P/T None) must not report effective P/T.
        let registry = crate::cards::CardRegistry::with_all_cards();
        let mut state = GameState::new(2);
        let pike = registry.get_id_by_name("Runechanter's Pike").unwrap();
        let id = state.create_object(pike, PlayerId(0), Zone::Battlefield, None, None);

        assert_eq!(state.effective_power(id, &registry), None,
            "equipment must not have effective power from its own dynamic_pt");
        assert_eq!(state.effective_toughness(id, &registry), None,
            "equipment must not have effective toughness from its own dynamic_pt");
    }
}

/// A permanent as it was immediately before it left the battlefield: what
/// is asked of the source of an ability once it is gone (CR 113.7a, 608.2h).
/// [`GameState::departed_source`] finds it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Departed {
    pub id: ObjectId,
    /// How often it had changed zones: which object of that id (CR 400.7).
    pub zone_changes: u32,
    pub controller: PlayerId,
    pub is_token: bool,
    pub name: String,
    pub card_types: Vec<crate::types::CardType>,
    pub subtypes: Vec<String>,
    pub keywords: Vec<crate::types::Keyword>,
    /// What its card had kept on it (`GameObject::card_state`): the card a
    /// Fiend Hunter exiled. The object forgets it when it enters again.
    #[serde(default)]
    pub card_state: CardState,
    /// The permanent it was attached to, and how often that had changed
    /// zones: which object it enchanted or equipped (CR 400.7).
    #[serde(default)]
    pub attached_to: Option<(ObjectId, u32)>,
}

impl Departed {
    /// Whether it had `keyword`, printed or given, as it left.
    #[must_use]
    pub fn had_keyword(&self, keyword: crate::types::Keyword) -> bool {
        self.keywords.contains(&keyword)
    }

    /// [`GameState::matches_filter`] of what it was. It is not attacking or
    /// blocking: it left combat with the battlefield (CR 506.4).
    fn matches(&self, state: &GameState, filter: &crate::types::CreatureFilter, by: ObjectId, by_controller: PlayerId) -> bool {
        use crate::types::CreatureFilter;
        match filter {
            CreatureFilter::ControlledByYou => self.controller == by_controller,
            CreatureFilter::ControlledByOpponent => self.controller != by_controller,
            CreatureFilter::ControlledByYouToken => self.controller == by_controller && self.is_token,
            CreatureFilter::HasSubtype(subtype) => self.subtypes.iter().any(|s| s == subtype),
            CreatureFilter::HasCardType(ct) => self.card_types.contains(ct),
            CreatureFilter::HasKeyword(kw) => self.keywords.contains(kw),
            CreatureFilter::And(filters) => filters.iter().all(|f| self.matches(state, f, by, by_controller)),
            CreatureFilter::Or(filters) => filters.iter().any(|f| self.matches(state, f, by, by_controller)),
            CreatureFilter::Not(inner) => !self.matches(state, inner, by, by_controller),
            CreatureFilter::Attacking | CreatureFilter::Blocking => false,
            CreatureFilter::ControlledByAttachedPlayer =>
                state.get_object(by).and_then(|o| o.attached_to_player) == Some(self.controller),
        }
    }
}

/// What one permanent has protection from (CR 702.16), as
/// [`GameState::protection_set`] read it.
///
/// It borrows what it holds from the board it was read off: a filter cloned
/// off the heap is one a proof cannot tell from any other, and matching a
/// source against it matched every filter there is.
#[derive(Debug, Clone)]
pub struct Protections<'a> {
    target: ObjectId,
    target_controller: PlayerId,
    /// `ProtectionFromSubtype` — from any source with one of these subtypes.
    subtypes: Vec<&'a str>,
    /// Static `ProtectionFrom` filters, with the permanent granting each and
    /// its controller.
    statics: Vec<(&'a crate::types::CreatureFilter, ObjectId, PlayerId)>,
    /// Until-end-of-turn grants.
    grants: Vec<&'a crate::types::CreatureFilter>,
}

impl Protections<'_> {
    /// Whether this permanent has protection from `source_id`, as it last
    /// was if it has left ([`GameState::departed_source`]).
    #[must_use]
    pub fn covers(&self, state: &GameState, source_id: ObjectId, registry: &crate::cards::CardRegistry) -> bool {
        if let Some(was) = state.departed_source(source_id) {
            return self.subtypes.iter().any(|s| was.subtypes.iter().any(|t| t == s))
                || self.statics.iter().any(|(filter, by, by_controller)| was.matches(state, filter, *by, *by_controller))
                || self.grants.iter().any(|filter| was.matches(state, filter, self.target, self.target_controller));
        }
        // The source's subtypes, active face — transform-aware. Asked of
        // each subtype, not read off a list built of them: the built list
        // was a clone of every string to compare against, which a proof
        // follows byte by byte, and ran out of memory.
        if self.subtypes.iter().any(|s| state.has_subtype(source_id, s, registry)) {
            return true;
        }
        if self.statics.iter().any(|(filter, by, by_controller)|
            state.matches_filter(source_id, filter, *by, *by_controller, registry))
        {
            return true;
        }
        // An until-end-of-turn grant has no permanent behind it any more
        // (Spare from Evil is a spell that has resolved), so the protected
        // creature stands in as the source. Only `ControlledByAttachedPlayer`
        // would notice, and no grant in the set uses it — a Curse's filter is
        // a static ability, not a grant.
        self.grants.iter().any(|filter|
            state.matches_filter(source_id, filter, self.target, self.target_controller, registry))
    }
}

#[cfg(test)]
thread_local! {
    /// How many times `walk_effects` has run on this thread, so a test can
    /// hold a query to the number of battlefield walks it costs (#641).
    pub(crate) static EFFECT_WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}
