use crate::actions::Target;
use crate::cards::CardRegistry;
use crate::ids::{CardId, ObjectId, PlayerId};
use crate::state::{GameState, StackEntry};
use crate::types::Zone;

/// A triggered ability that has been collected but not yet resolved.
/// These are placed on `pending_triggers` in APNAP order, then resolved
/// LIFO (non-active player's triggers resolve first).
///
/// Every trigger is a *source* — the object whose ability this is — plus the
/// *event* it triggered on. Before this it was one enum of twenty variants,
/// each spelling the source out again under whichever name that variant's
/// author picked (`watcher_id`, `object_id`, `dead_id`, `creature_id`), which
/// is why `controller`, `source_object`, `behavior_card_id`, `chosen_targets`
/// and `display_name` were all twenty-arm matches over the same four fields.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PendingTrigger {
    pub source: TriggerSource,
    pub event: TriggerEvent,
    /// Its controller has already put it in order (CR 603.3b) with one
    /// whole-order answer, so it goes on the stack from the front of its
    /// queue without another prompt — including after a target prompt of
    /// its own has interrupted the run (issue #325).
    #[serde(default)]
    pub ordered: bool,
}

/// The object whose triggered ability this is.
///
/// Captured when the trigger is created, which makes it last known information
/// (CR 603.10a): the permanent may be gone by the time the trigger resolves,
/// and the ability resolves anyway (CR 113.7a).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct TriggerSource {
    pub id: ObjectId,
    pub card_id: CardId,
    /// Who controls the ability. For a leave-the-battlefield trigger this is
    /// who controlled the permanent immediately before it left (CR 603.10c).
    pub controller: PlayerId,
    /// The `TriggeredAbilityDef` description, for the stack view.
    pub description: String,
    /// CR 603.3d: targets chosen as the trigger goes on the stack. Empty for
    /// untargeted triggers.
    #[serde(default)]
    pub chosen_targets: Vec<Target>,
    /// Each of `chosen_targets`' objects' `zone_change_count` as the trigger
    /// went on the stack (`GameState::put_on_stack`, CR 400.7, 608.2b).
    #[serde(default)]
    pub target_zone_changes: Vec<u32>,
    /// Whether the permanent was on its back face when this triggered.
    ///
    /// A double-faced card's two faces have different abilities, and the
    /// ability that triggered belongs to one of them. It keeps belonging to
    /// that face after the permanent flips — so an intervening-if re-checked at
    /// resolution (CR 603.4) has to test the condition of the face that
    /// triggered, not whatever face is up by then.
    #[serde(default)]
    pub from_back_face: bool,
    /// The source's transform count as this went on the stack (CR 701.28f);
    /// stamped by `GameState::put_on_stack`.
    #[serde(default)]
    pub source_transforms: Option<u32>,
    /// The source's `zone_change_count` as this went on the stack (CR
    /// 400.7); stamped by `GameState::put_on_stack` and read by
    /// `GameState::is_new_object`.
    #[serde(default)]
    pub source_zone_changes: Option<u32>,
    /// The `zone_change_count` of what the event names (`TriggerEvent::
    /// names`) as this triggered (CR 400.7); stamped by `note_triggers` and
    /// read by `GameState::is_new_object`.
    #[serde(default)]
    pub named_zone_changes: Option<u32>,
}

impl TriggerSource {
    #[must_use]
    pub fn new(id: ObjectId, card_id: CardId, controller: PlayerId, description: impl Into<String>) -> Self {
        Self { id, card_id, controller, description: description.into(),
               chosen_targets: Vec::new(), target_zone_changes: Vec::new(), from_back_face: false, source_transforms: None, source_zone_changes: None,
               named_zone_changes: None }
    }

    /// Record which face this triggered from (CR 712.8 — the faces have
    /// different abilities).
    #[must_use]
    pub fn from_face(mut self, is_transformed: bool) -> Self {
        self.from_back_face = is_transformed;
        self
    }
}

/// Last known information about a creature that died, captured before the zone
/// change cleared its battlefield state (CR 603.10a).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DeadCreature {
    pub id: ObjectId,
    /// Its name as it died. A token is gone from `state.objects` by the time
    /// anyone asks, and a player ordering four Unruly Mob triggers needs to
    /// know which death each one is for (issue #325).
    #[serde(default)]
    pub name: String,
    pub controller: PlayerId,

    pub damaged_by: Vec<ObjectId>,
    pub toughness: i32,
    pub is_token: bool,
    /// The active face's subtypes as it died (CR 608.2g). Not readable from
    /// the object afterwards: `move_object` clears `is_transformed`, so a
    /// Werewolf reads back as the Human on its front face, and a token is gone
    /// from `state.objects` altogether.
    pub subtypes: Vec<String>,
}

/// What the trigger triggered on.
///
/// One variant per `CardBehavior` hook the trigger dispatches to, carrying
/// only what that hook needs beyond the source. "Self" and "watcher" variants
/// stay distinct because they call different hooks and match different
/// `TriggerKind`s — a card can have both, and Blood Artist's "whenever this or
/// another creature dies" must fire its watcher ability when it dies itself.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[repr(u8)] // a tag of its own, for the proofs: scripts/precise-enums.py says why
pub enum TriggerEvent {
    /// This creature died.
    SelfDies,
    /// A creature died, watched by another permanent.
    CreatureDied { dead: DeadCreature },
    /// This permanent entered the battlefield.
    SelfEntered,
    /// A creature entered the battlefield, watched by another permanent.
    CreatureEntered { entered: ObjectId, entered_controller: PlayerId },
    /// This creature dealt combat damage to a player.
    CombatDamageToPlayer { damaged_player: PlayerId, amount: u32 },
    /// A creature dealt combat damage to a player, watched.
    AnyCombatDamageToPlayer { dealer: ObjectId, damaged_player: PlayerId, amount: u32 },
    /// Any damage, combat or not, was dealt to a player, watched.
    AnyDamageToPlayer { dealer: ObjectId, damaged_player: PlayerId, amount: u32 },
    /// This creature dealt combat damage to another creature.
    CombatDamageToCreature { damaged_creature: ObjectId, amount: u32 },
    /// A spell was cast, watched.
    SpellCast { caster: PlayerId, spell_id: ObjectId },
    /// A creature attacked, and this trigger belongs to it or to something
    /// attached to it. `attacker` and `defending_player` are snapshotted at
    /// declaration (CR 508.1) — by resolution the creature may be dead and an
    /// Equipment may be on something else.
    Attacks { attacker: ObjectId, defending_player: PlayerId },
    /// A creature attacked, watched by any permanent (including the attacker
    /// itself — Instigator Gang must see its own attack).
    CreatureAttacked { attacker: ObjectId, attacker_controller: PlayerId },
    /// This creature blocked an attacker.
    Blocks { blocked_attacker: ObjectId },
    /// This attacking creature became blocked.
    BecomesBlocked { blocker_id: ObjectId },
    /// A creature card was milled from an opponent's library, watched.
    CreatureCardMilled { milled_object: ObjectId, milled_player: PlayerId },
    /// This permanent left the battlefield.
    LeftBattlefield,
    /// An upkeep step began.
    Upkeep,
    /// An end step began.
    EndStep,
    /// The end of combat step began.
    EndCombat,
    /// A state-triggered ability (CR 603.8), raised during SBA processing. It
    /// will not fire again while it is already on the stack.
    StateTriggered,
    /// A delayed triggered ability that exiles the tokens one effect created
    /// at end of combat (CR 603.7) — Geist of Saint Traft's Angel, or Angels.
    /// Fires even if the source permanent has since left the battlefield (CR
    /// 603.7d).
    DelayedTokenExile {
        #[serde(alias = "target_id", deserialize_with = "crate::state::tokens_from_save")]
        tokens: Vec<ObjectId>,
    },
}

impl TriggerEvent {
    /// What the event names besides the ability's source, that the ability
    /// may do something to: "that creature", "that card", "it".
    #[must_use]
    pub fn names(&self) -> Option<ObjectId> {
        match self {
            TriggerEvent::CreatureEntered { entered: id, .. }
            | TriggerEvent::AnyCombatDamageToPlayer { dealer: id, .. }
            | TriggerEvent::AnyDamageToPlayer { dealer: id, .. }
            | TriggerEvent::CombatDamageToCreature { damaged_creature: id, .. }
            | TriggerEvent::Attacks { attacker: id, .. }
            | TriggerEvent::CreatureAttacked { attacker: id, .. }
            | TriggerEvent::Blocks { blocked_attacker: id }
            | TriggerEvent::BecomesBlocked { blocker_id: id }
            | TriggerEvent::CreatureCardMilled { milled_object: id, .. } => Some(*id),
            _ => None,
        }
    }

    /// The creature this event hands the ability to damage or destroy, its
    /// "that creature": the one blocked, the one blocking, the one dealt
    /// combat damage.
    ///
    /// Two triggers of one ability of one source that name different
    /// creatures here are not interchangeable (CR 603.3b): which of the two
    /// is dealt with first is which may die first, and what watches a death
    /// tells the two apart. Ashmouth Hound blocked by an Unruly Mob and a
    /// Voiceless Spirit lives if the Mob is dealt its damage first, and
    /// dies to a Mob grown by the Spirit's death if the Spirit is.
    /// `process_pending_trigger_pushes` asks for their order.
    ///
    /// `None` for every other event, the ones that name something too (the
    /// creature that died, the one that entered, the one that dealt the
    /// damage): what this pool's abilities do for those does not depend on
    /// the order two of them resolve in, and their controller is not asked.
    #[must_use]
    pub fn acted_on(&self) -> Option<ObjectId> {
        match self {
            TriggerEvent::Blocks { blocked_attacker } => Some(*blocked_attacker),
            TriggerEvent::BecomesBlocked { blocker_id } => Some(*blocker_id),
            TriggerEvent::CombatDamageToCreature { damaged_creature, .. } => Some(*damaged_creature),
            _ => None,
        }
    }

    /// The `TriggerKind` whose `TriggeredAbilityDef` describes this trigger.
    ///
    /// `None` for the two triggers the engine raises itself rather than
    /// reading off a card: state-triggered abilities and delayed exile.
    #[must_use]
    pub fn kind(&self) -> Option<crate::cards::TriggerKind> {
        use crate::cards::TriggerKind as K;
        Some(match self {
            TriggerEvent::SelfDies => K::SelfDies,
            TriggerEvent::CreatureDied { .. } => K::AnyCreatureDies,
            TriggerEvent::SelfEntered => K::EntersBattlefield,
            TriggerEvent::CreatureEntered { .. } => K::AnyCreatureEnters,
            TriggerEvent::CombatDamageToPlayer { .. } => K::CombatDamageToPlayer,
            TriggerEvent::AnyCombatDamageToPlayer { .. } => K::AnyCombatDamageToPlayer,
            TriggerEvent::AnyDamageToPlayer { .. } => K::AnyDamageToPlayer,
            TriggerEvent::CombatDamageToCreature { .. } => K::DealsCombatDamageToCreature,
            TriggerEvent::SpellCast { .. } => K::SpellCast,
            TriggerEvent::Attacks { .. } => K::Attacks,
            TriggerEvent::CreatureAttacked { .. } => K::AnyCreatureAttacks,
            TriggerEvent::Blocks { .. } => K::Blocks,
            TriggerEvent::BecomesBlocked { .. } => K::BecomesBlocked,
            TriggerEvent::CreatureCardMilled { .. } => K::CreatureCardMilled,
            TriggerEvent::LeftBattlefield => K::LeavesBattlefield,
            TriggerEvent::Upkeep => K::Upkeep,
            TriggerEvent::EndStep => K::EndStep,
            TriggerEvent::EndCombat => K::EndCombat,
            TriggerEvent::StateTriggered | TriggerEvent::DelayedTokenExile { .. } => return None,
        })
    }

    /// What set this trigger off, for a player deciding how to order it
    /// against others (issue #325): "Unruly Mob (#23) died", "the upkeep
    /// step began". Objects are named with their ids where they still exist.
    #[must_use]
    pub fn cause(&self, state: &crate::state::GameState) -> String {
        let name = |id: ObjectId| state.obj_name(id);
        match self {
            TriggerEvent::SelfDies => "it died".into(),
            TriggerEvent::CreatureDied { dead } => {
                let who = if dead.name.is_empty() { name(dead.id) } else { format!("{} (#{})", dead.name, dead.id.0) };
                format!("{who} died")
            }
            TriggerEvent::SelfEntered => "it entered the battlefield".into(),
            TriggerEvent::CreatureEntered { entered, .. } =>
                format!("{} entered the battlefield", name(*entered)),
            TriggerEvent::CombatDamageToPlayer { damaged_player, amount } =>
                format!("it dealt {amount} combat damage to p{}", damaged_player.0),
            TriggerEvent::AnyCombatDamageToPlayer { dealer, damaged_player, amount } =>
                format!("{} dealt {amount} combat damage to p{}", name(*dealer), damaged_player.0),
            TriggerEvent::AnyDamageToPlayer { dealer, damaged_player, amount } =>
                format!("{} dealt {amount} damage to p{}", name(*dealer), damaged_player.0),
            TriggerEvent::CombatDamageToCreature { damaged_creature, amount } =>
                format!("it dealt {amount} combat damage to {}", name(*damaged_creature)),
            TriggerEvent::SpellCast { caster, spell_id } =>
                format!("p{} cast {}", caster.0, name(*spell_id)),
            TriggerEvent::Attacks { attacker, defending_player } =>
                format!("{} attacked p{}", name(*attacker), defending_player.0),
            TriggerEvent::CreatureAttacked { attacker, .. } => format!("{} attacked", name(*attacker)),
            TriggerEvent::Blocks { blocked_attacker } => format!("it blocked {}", name(*blocked_attacker)),
            TriggerEvent::BecomesBlocked { blocker_id } => format!("it was blocked by {}", name(*blocker_id)),
            TriggerEvent::CreatureCardMilled { milled_object, milled_player } =>
                format!("{} was milled from p{}'s library", name(*milled_object), milled_player.0),
            TriggerEvent::LeftBattlefield => "it left the battlefield".into(),
            TriggerEvent::Upkeep => "the upkeep step began".into(),
            TriggerEvent::EndStep => "the end step began".into(),
            TriggerEvent::EndCombat => "the end of combat step began".into(),
            TriggerEvent::StateTriggered => "its condition was met".into(),
            TriggerEvent::DelayedTokenExile { tokens } => format!(
                "the end of combat step began, with {} to exile",
                tokens.iter().map(|&t| name(t)).collect::<Vec<_>>().join(" and ")),
        }
    }

    /// How the stack view names a trigger of this kind.
    fn phrase(&self) -> &'static str {

        match self {
            TriggerEvent::SelfDies => "dies trigger",
            TriggerEvent::CreatureDied { .. }
            | TriggerEvent::CreatureEntered { .. }
            | TriggerEvent::AnyCombatDamageToPlayer { .. }
            | TriggerEvent::AnyDamageToPlayer { .. }
            | TriggerEvent::SpellCast { .. } => "triggered ability",
            TriggerEvent::SelfEntered => "ETB trigger",
            TriggerEvent::CombatDamageToPlayer { .. }
            | TriggerEvent::CombatDamageToCreature { .. } => "combat damage trigger",
            TriggerEvent::Attacks { .. } | TriggerEvent::CreatureAttacked { .. } => "attack trigger",
            TriggerEvent::Blocks { .. } | TriggerEvent::BecomesBlocked { .. } => "block trigger",
            TriggerEvent::CreatureCardMilled { .. } => "mill-watcher trigger",
            TriggerEvent::LeftBattlefield => "LTB trigger",
            TriggerEvent::Upkeep => "upkeep trigger",
            TriggerEvent::EndStep => "end step trigger",
            TriggerEvent::EndCombat => "end of combat trigger",
            TriggerEvent::StateTriggered => "state-triggered ability",
            TriggerEvent::DelayedTokenExile { .. } => "delayed exile trigger",
        }
    }

    /// The object this event happened to or was done by, other than the
    /// trigger's own source — the one a watcher's text calls "that Vampire"
    /// or "blocked creature" — with its name as last known, where the event
    /// kept one (a token that died is gone from the game).
    fn subject(&self) -> Option<(ObjectId, Option<&str>)> {
        match self {
            TriggerEvent::CreatureDied { dead } =>
                Some((dead.id, Some(dead.name.as_str()).filter(|n| !n.is_empty()))),
            TriggerEvent::CreatureEntered { entered: id, .. }
            | TriggerEvent::AnyCombatDamageToPlayer { dealer: id, .. }
            | TriggerEvent::AnyDamageToPlayer { dealer: id, .. }
            | TriggerEvent::CombatDamageToCreature { damaged_creature: id, .. }
            | TriggerEvent::SpellCast { spell_id: id, .. }
            | TriggerEvent::Attacks { attacker: id, .. }
            | TriggerEvent::CreatureAttacked { attacker: id, .. }
            | TriggerEvent::Blocks { blocked_attacker: id }
            | TriggerEvent::BecomesBlocked { blocker_id: id }
            | TriggerEvent::CreatureCardMilled { milled_object: id, .. } => Some((*id, None)),
            TriggerEvent::SelfDies | TriggerEvent::SelfEntered
            | TriggerEvent::CombatDamageToPlayer { .. } | TriggerEvent::LeftBattlefield
            | TriggerEvent::Upkeep | TriggerEvent::EndStep | TriggerEvent::EndCombat
            | TriggerEvent::StateTriggered | TriggerEvent::DelayedTokenExile { .. } => None,
        }
    }
}

/// The spans of `description` that refer to the trigger's subject without
/// naming it: "that creature", "that Vampire" (any capitalised subtype),
/// "that card", "that spell", "blocked creature", "blocking creature",
/// "milled creature". "That player" and "that much" are about something
/// else and are left alone.
fn subject_phrases(description: &str) -> Vec<std::ops::Range<usize>> {
    let mut spans = Vec::new();
    for lead in ["that ", "blocked ", "blocking ", "milled "] {
        for (at, _) in description.match_indices(lead) {
            if description[..at].chars().next_back().is_some_and(char::is_alphanumeric) {
                continue; // inside a word
            }
            let start = at + lead.len();
            let word: String = description[start..].chars()
                .take_while(|c| c.is_alphanumeric() || *c == '-')
                .collect();
            let refers = if lead == "that " {
                matches!(word.as_str(), "creature" | "card" | "spell" | "permanent")
                    || word.chars().next().is_some_and(char::is_uppercase)
            } else {
                word == "creature"
            };
            if refers {
                spans.push(at..start + word.len());
            }
        }
    }
    spans.sort_by_key(|r| r.start);
    spans
}

impl PendingTrigger {
    #[must_use]
    pub fn new(source: TriggerSource, event: TriggerEvent) -> Self {
        Self { source, event, ordered: false }
    }

    /// This trigger in the parts a `ChooseTriggerOrder` prompt shows
    /// (issue #325).
    #[must_use]
    pub fn order_option(&self, registry: &crate::cards::CardRegistry, state: &crate::state::GameState)
        -> crate::state::TriggerOrderOption
    {
        let src = self.source.id;
        let power_toughness = if state.get_object(src).is_some_and(|o| o.zone == Zone::Battlefield) {
            match (state.effective_power(src, registry), state.effective_toughness(src, registry)) {
                (Some(p), Some(t)) => Some((p, t)),
                _ => None,
            }
        } else {
            None
        };
        crate::state::TriggerOrderOption {
            source: src,
            source_name: self.source_name(registry),
            power_toughness,
            kind: self.event.phrase().to_string(),
            ability: self.description(registry, Some(state)),
            cause: self.event.cause(state),
        }
    }

    /// The player who controls this trigger.
    #[must_use]
    pub fn controller(&self) -> PlayerId {
        self.source.controller
    }

    /// The source object the trigger fires from — the "source" for target
    /// validation and the object whose `TriggeredAbilityDef` is consulted.
    #[must_use]
    pub fn source_object(&self) -> ObjectId {
        self.source.id
    }

    /// The card id of the behavior that owns this trigger.
    #[must_use]
    pub fn behavior_card_id(&self) -> CardId {
        self.source.card_id
    }

    /// The targets chosen as this trigger went on the stack (CR 603.3d).
    #[must_use]
    pub fn chosen_targets(&self) -> &[Target] {
        &self.source.chosen_targets
    }

    /// Display name for the stack view, including what the trigger does.
    #[must_use]
    pub fn display_name(&self, registry: &crate::cards::CardRegistry) -> String {
        self.display_name_with_state(registry, None)
    }

    /// Display name with optional game state: the source named from the face
    /// the ability triggered from (#996), and the state names what the
    /// description refers to (#835).
    #[must_use]
    pub fn display_name_with_state(&self, registry: &crate::cards::CardRegistry, state: Option<&crate::state::GameState>) -> String {
        self.named(registry, state, false)
    }

    /// The name a log line uses: the display name with the source's object
    /// id on the source — `Unruly Mob (#34)'s triggered ability (...)`.
    ///
    /// The prompt that orders simultaneous triggers tells same-named
    /// sources apart by id (#116), and the lines recording what was chosen
    /// did not, so twelve different decisions logged as twelve identical
    /// lines and the order could not be read back (issue #326). Every other
    /// id-bearing line in the log puts the id right after the object's
    /// name, so this does too.
    #[must_use]
    pub fn log_name(&self, registry: &crate::cards::CardRegistry, state: &crate::state::GameState) -> String {
        self.named(registry, Some(state), true)
    }

    /// [`Self::log_name`], worked out only when a log line writes it.
    ///
    /// Worked out before the line, the name was built for no reader in a
    /// proof, where `format!` stands in as nothing: substituting the
    /// event's objects into the description is string searching, which
    /// symbolic execution ran out of memory on in every proof of a trigger
    /// resolving with an object in its event (`proofs::actions::trigger_resolving`).
    pub(crate) fn logged<'a>(&'a self, registry: &'a crate::cards::CardRegistry, state: &'a crate::state::GameState) -> Named<'a> {
        Named { trigger: self, registry, state, with_id: true }
    }

    /// [`Self::display_name_with_state`], worked out only when the text it
    /// is in is written, as [`Self::logged`].
    pub(crate) fn shown<'a>(&'a self, registry: &'a crate::cards::CardRegistry, state: &'a crate::state::GameState) -> Named<'a> {
        Named { trigger: self, registry, state, with_id: false }
    }

    /// The source's name, from the face the ability triggered from.
    ///
    /// Not the face up now: once on the stack a triggered ability exists
    /// independently of its source (CR 113.7a) and stays that face's ability
    /// (CR 712.8). Read off the permanent, a Delver's upkeep trigger flipped
    /// in response was "Insectile Aberration's upkeep trigger" on the stack
    /// and in the log, a face with no such trigger, while its own question
    /// said Delver (#996), and a back-face source that had left the
    /// battlefield read as its front. `from_back_face` is the face
    /// `trigger_face_is_back` resolves with, so the name and the effect
    /// agree; `every_back_face_trigger_records_its_face` holds the pool to
    /// collectors that record it.
    fn source_name(&self, registry: &crate::cards::CardRegistry) -> String {
        let is_transformed = self.source.from_back_face;
        registry
            .get(self.source.card_id)
            .and_then(|b| if is_transformed { b.back_face_data().map(|d| d.name) } else { None })
            .or_else(|| registry.card_data(self.source.card_id).map(|d| d.name))
            .unwrap_or_else(|| "Unknown".into())
    }

    /// The name of the source, from the face that triggered; then whose
    /// ability and what it does.
    fn named(&self, registry: &crate::cards::CardRegistry, state: Option<&crate::state::GameState>, with_id: bool) -> String {
        let mut name = self.source_name(registry);
        if with_id {

            name = format!("{name} (#{})", self.source.id.0);
        }
        let phrase = self.event.phrase();
        let description = self.description(registry, state);
        if description.is_empty() {
            format!("{name}'s {phrase}")
        } else {
            format!("{name}'s {phrase} ({description})")
        }
    }

    /// What this trigger does, with the object its text refers to only as
    /// "that Vampire" or "blocked creature" named: "put a +1/+1 counter on
    /// Stromkirk Noble (#40)".
    ///
    /// The text is the card's `TriggeredAbilityDef` description, which is
    /// written once for every instance, so the instances a watcher puts on
    /// the stack for different creatures read byte-identically — two Rakish
    /// Heir triggers, one for the Heir and one for a Stromkirk Noble, were
    /// two rows saying "put a +1/+1 counter on that Vampire" beside the
    /// Heir's own id, and an LLM seat read them as "Rakish Heir gets two
    /// counters" (#835). The event knows which creature it was. Without a
    /// state to name it from, the phrase keeps its id: "that Vampire (#40)".
    #[must_use]
    pub fn description(&self, registry: &crate::cards::CardRegistry, state: Option<&crate::state::GameState>) -> String {
        let text = &self.source.description;
        let Some((id, known)) = self.event.subject() else { return text.clone() };
        let spans = subject_phrases(text);
        if spans.is_empty() {
            return text.clone();
        }
        let name = known.map(str::to_string).or_else(|| state
            .filter(|s| s.get_object(id).is_some())
            .map(|s| s.name_of(id, registry)));
        let mut out = String::with_capacity(text.len() + 16);
        let mut at = 0;
        for span in spans {
            out.push_str(&text[at..span.start]);
            match &name {
                Some(n) => out.push_str(&format!("{n} (#{})", id.0)),
                None => out.push_str(&format!("{} (#{})", &text[span.clone()], id.0)),
            }
            at = span.end;
        }
        out.push_str(&text[at..]);
        out
    }
}

/// Look up the description for a trigger from the card's `TriggeredAbilityDef`.
/// For transformed DFCs, also check the back face's triggered abilities.
fn trigger_description(registry: &CardRegistry, card_id: CardId, kind: &crate::cards::TriggerKind, is_transformed: bool) -> String {
    // The printed faces say whether there is one to find, without building
    // the card's data: most cards asked print no trigger of the kind.
    if !registry.prints_trigger(card_id, false, kind) && !(is_transformed && registry.prints_trigger(card_id, true, kind)) {
        return String::new();
    }
    if let Some(behavior) = registry.get(card_id) {
        // Check front face triggers.
        if let Some(t) = crate::cards::transient(behavior.card_data()).triggered_abilities.iter().find(|t| &t.kind == kind) {
            return t.description.clone();
        }
        // For transformed DFCs, also check back face triggers.
        if is_transformed {
            if let Some(back) = crate::cards::transient(behavior.back_face_data()).as_ref() {
                if let Some(t) = back.triggered_abilities.iter().find(|t| &t.kind == kind) {
                    return t.description.clone();
                }
            }
        }
    }
    String::new()
}

/// True if this card has a `TriggeredAbilityDef` for `kind` on either face.
/// Used to gate empty trigger creation — only cards with a declared ability of
/// this kind should put a trigger on the stack. Checks both front and back
/// face because (a) by the time SelfDies/LeftBattlefield is collected the
/// creature may have already been reset to front face by `move_object`, and
/// (b) either face having the ability means the card legitimately cares about
/// the event.
fn card_has_trigger(registry: &CardRegistry, card_id: CardId, kind: &crate::cards::TriggerKind) -> bool {
    registry.prints_trigger(card_id, false, kind) || registry.prints_trigger(card_id, true, kind)
}

/// Look up a trigger description from the currently visible face only.
/// Unlike `trigger_description`, this does not fall back to the back face
/// for transformed cards — it reads the face that matches `is_transformed`.
/// Used where a per-face ability (e.g. Homicidal Brute's end-step trigger)
/// must not fire when the card is on the other face.
fn face_trigger_description(registry: &CardRegistry, card_id: CardId, kind: &crate::cards::TriggerKind, is_transformed: bool) -> String {
    // As in `trigger_description`. The face read when transformed is the
    // front, for a card with no back, which prints at least what the body
    // below finds there (nothing).
    if !registry.prints_trigger(card_id, is_transformed, kind) {
        return String::new();
    }
    let Some(behavior) = registry.get(card_id) else { return String::new() };
    let face = crate::cards::transient(if is_transformed { behavior.back_face_data() } else { Some(behavior.card_data()) });
    face.as_ref()
        .and_then(|d| d.triggered_abilities.iter().find(|t| &t.kind == kind))
        .map(|t| t.description.clone())
        .unwrap_or_default()
}

pub mod collect;

/// Note the abilities that the events since the last call have triggered
/// (CR 603.2), and leave them waiting to be put on the stack. Whether there
/// were any.
///
/// An ability triggers when its event happens, and what it triggered on,
/// whose it is and what its condition says are settled then (603.3a, 603.4,
/// 603.10). It waits to be put on the stack until a player would receive
/// priority, which is after the state-based actions (704.3). So this is
/// called before each state-based check, with the board as the event left
/// it, and `collect_triggers` puts what it noted on the stack after the last.
pub(crate) fn note_triggers(state: &mut GameState, registry: &CardRegistry) -> bool {
    if state.trigger_event_index >= state.events.len() && state.pending_triggers.is_empty() {
        return false;
    }
    // The batch is read where it lies, held apart while the collectors take
    // the state, rather than cloned: no collector adds an event, and in a
    // proof a clone of events read off the heap is one of every kind of
    // event there is, which every collector then follows.
    let events = std::mem::take(&mut state.events);
    let start = state.trigger_event_index;
    let active_player = state.active_player;

    let mut c = collect::Collector::new(active_player);

    for (i, event) in events.iter().enumerate().skip(start) {
        // A collector is shown the events from the start of the one this
        // event belongs to (CR 704.3: each state-based check is its own
        // event), so a permanent that left in an earlier check does not
        // count as present for this one (CR 603.10a, #1000).
        let from = state.sba_check_starts.iter().rev()
            .find(|&&b| b <= i).copied().unwrap_or(0);
        collect::for_event(state, &events[from..], event, registry, &mut c);
    }
    debug_assert!(state.events.is_empty(), "collecting triggers added an event");
    state.events = events;

    // Drain any pending triggers (e.g., state-triggered abilities added during SBA)
    // into the appropriate APNAP bucket.
    let pending: Vec<PendingTrigger> = state.pending_triggers.drain(..).collect();
    for t in pending {
        c.push(t);
    }

    // Which object the event named, now, while it is what the event was
    // about (CR 400.7).
    for t in c.ap.iter_mut().chain(&mut c.nap) {
        t.source.named_zone_changes = t.event.names()
            .and_then(|id| state.get_object(id)).map(|o| o.zone_change_count);
    }

    let had_triggers = !c.is_empty();

    // CR 603.3d: triggers go on the stack in APNAP order — AP first, then NAP.
    // For each trigger, if it has a target requirement, the player chooses the
    // target as it goes on the stack (handled by process_pending_trigger_pushes).
    state.pending_trigger_pushes_ap.extend(c.ap);
    state.pending_trigger_pushes_nap.extend(c.nap);

    // Mark all events as processed.
    state.trigger_event_index = state.events.len();

    had_triggers
}

/// Whether an ability that has triggered is waiting to be put on the stack
/// (CR 514.3a), those of the events since the last call among them.
pub(crate) fn abilities_waiting(state: &mut GameState, registry: &CardRegistry) -> bool {
    note_triggers(state, registry);
    !(state.pending_trigger_pushes_ap.is_empty() && state.pending_trigger_pushes_nap.is_empty())
}

/// Put the abilities that have triggered on the stack in APNAP order (active
/// player first on bottom, non-active player on top): those already noted
/// and those of the events since. Whether there were any that could be put
/// there, or any new ones to wait.
///
/// Does NOT resolve them — the game loop resolves them one at a time,
/// giving players priority between each.
pub fn collect_triggers(state: &mut GameState, registry: &CardRegistry) -> bool {
    let noted = note_triggers(state, registry);
    let waiting = state.awaiting_action.is_none()
        && !(state.pending_trigger_pushes_ap.is_empty() && state.pending_trigger_pushes_nap.is_empty());

    // Process the queue: push triggers onto the stack one at a time, prompting
    // for targets where needed. Returns early if a prompt is set up.
    process_pending_trigger_pushes(state, registry);

    noted || waiting
}

/// CR 603.3d: process the queue of triggers waiting to be pushed onto the
/// stack. For each trigger, if it has a target requirement, prompt the player
/// to choose targets (or auto-pick if there's exactly one legal target).
///
/// Returns when the queue is empty or when a prompt has been set up
/// (`state.awaiting_action.is_some()`). The caller (or `Action::ResolveChoice`
/// handler) will re-enter this function to continue processing the queue
/// after the player has made their choice.
pub fn process_pending_trigger_pushes(state: &mut GameState, registry: &CardRegistry) {
    while state.awaiting_action.is_none() {
        // Process AP queue first, then NAP.
        let ap_queue = !state.pending_trigger_pushes_ap.is_empty();
        if !ap_queue && state.pending_trigger_pushes_nap.is_empty() {
            return;
        }

        // CR 603.3b: a player whose abilities triggered simultaneously puts
        // them on the stack in any order — the order is that player's choice,
        // not the collector's scan order. The front trigger's controller owns
        // the front of the queue; their group is every queued trigger they
        // control (in a two-player game that is the whole queue).
        //
        // Several instances of the same ability from the same source — two
        // Thraben Sentry triggers from two simultaneous deaths — are
        // interchangeable: no ordering of them is distinguishable, so they
        // are taken front-first without a prompt. The prompt is raised only
        // when the group holds two triggers that differ by source, by
        // ability, or by the creature each is to damage or destroy
        // (`TriggerEvent::acted_on`: Ashmouth Hound's two triggers when two
        // creatures block it were taken front-first, defect 48).
        {
            let queue = if ap_queue {
                &state.pending_trigger_pushes_ap
            } else {
                &state.pending_trigger_pushes_nap
            };
            // A trigger its controller has already placed with a whole-order
            // answer goes on next without asking again (issue #325). The
            // front is the next of that order: a target prompt puts the
            // trigger it interrupted back at the front, flag and all.
            let settled = queue[0].ordered;
            let controller = queue[0].source.controller;

            let indices: Vec<usize> = queue.iter().enumerate()
                .filter(|(_, t)| t.source.controller == controller)
                .map(|(i, _)| i)
                .collect();
            // The front of the group is the front of the queue: the group
            // is every trigger its controller controls.
            let first = &queue[0];
            let distinguishable = indices.iter().any(|&i| {
                queue[i].source.id != first.source.id
                    || queue[i].source.description != first.source.description
                    || queue[i].event.acted_on() != first.event.acted_on()
            });
            if !settled && indices.len() >= 2 && distinguishable {
                let (options, details) = order_question_words(state, registry, queue, &indices);
                let source = first.source.id;
                state.awaiting_action = Some(crate::state::AwaitingAction::ResolutionChoice {
                    player: controller,
                    source,
                    choice: crate::state::ResolutionChoiceKind::ChooseTriggerOrder {
                        description: "Your abilities triggered together: put them on the stack \
                                      in the order you choose (the last one put on resolves first)"
                            .into(),
                        options,
                        ap_queue,
                        indices,
                        details,
                    },
                });
                return;
            }
        }

        let trigger = if ap_queue {
            state.pending_trigger_pushes_ap.remove(0)
        } else {
            state.pending_trigger_pushes_nap.remove(0)
        };
        push_one_pending_trigger(state, trigger, registry);
    }
}


/// What an ordering question says of each trigger of the group at
/// `indices` of `queue`: its name, and the details a seat shows beside it
/// (its source, the source's power and toughness, what set it off).
///
/// CR 603.3b: an ordering choice must identify what is being ordered. Two
/// same-named permanents' triggers rendered byte-identical (issue #116), so
/// each repeated option is tagged with the source's P/T and object id, the
/// same tail the target pickers use.
///
/// Its own function because it is display: the proofs of the order
/// (`proofs::actions::trigger_order`) stand in for it, as for the names
/// and details it is made of. Followed through, the comparison of every
/// name with every other was most of what the proof of a question cost.
fn order_question_words(
    state: &GameState,
    registry: &CardRegistry,
    queue: &[PendingTrigger],
    indices: &[usize],
) -> (Vec<String>, Vec<crate::state::TriggerOrderOption>) {
    let mut options: Vec<String> = indices.iter()
        .map(|&i| queue[i].display_name_with_state(registry, Some(state)))
        .collect();
    let details: Vec<crate::state::TriggerOrderOption> = indices.iter()
        .map(|&i| queue[i].order_option(registry, state))
        .collect();
    let repeated: Vec<bool> = options.iter()
        .map(|o| options.iter().filter(|x| *x == o).count() > 1)
        .collect();
    for (k, &i) in indices.iter().enumerate() {
        if repeated[k] {
            options[k] = format!("{}{}", options[k],
                crate::engine::cards_flow::source_tag(state, registry, queue[i].source.id));
        }
    }
    (options, details)
}

/// A trigger's name, as [`PendingTrigger::logged`] and
/// [`PendingTrigger::shown`] hand it out.
pub(crate) struct Named<'a> {
    trigger: &'a PendingTrigger,
    registry: &'a crate::cards::CardRegistry,
    state: &'a crate::state::GameState,
    with_id: bool,
}

impl std::fmt::Display for Named<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.trigger.named(self.registry, Some(self.state), self.with_id))
    }
}

/// Log the trigger that was just pushed onto the stack, with its targets.
/// Triggered abilities were invisible in the log — nothing recorded the
/// trigger, its controller or its target (issue #135). Called immediately
/// after each `StackEntry::Trigger` push.
pub(crate) fn log_trigger_pushed(state: &mut GameState, registry: &crate::cards::CardRegistry) {
    let Some(crate::state::StackEntry::Trigger(t)) = state.stack.last() else { return };
    let controller = t.controller();

    // The names are worked out as the line is written (`PendingTrigger::logged`,
    // `TargetNames`).
    let msg = if t.chosen_targets().is_empty() {
        format!("p{}'s {} goes on the stack", controller.0, t.logged(registry, state))
    } else {
        format!("p{}'s {} goes on the stack targeting {}", controller.0, t.logged(registry, state),
            TargetNames { targets: t.chosen_targets(), state })
    };
    state.log(crate::state::LogLevel::Event, msg);
}

/// A trigger's targets as its line in the log names them, worked out only
/// when the line is written, as [`PendingTrigger::logged`] is. Collected
/// into a list of names and joined as `format!`'s argument, they were built
/// whether or not a line was, and every proof that puts a targeted trigger
/// on the stack, with the log stood in for, built them: a third of the
/// proof of the delayed exile of Geist of Saint Traft's token.
struct TargetNames<'a> {
    targets: &'a [Target],
    state: &'a GameState,
}

impl std::fmt::Display for TargetNames<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, target) in self.targets.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            match target {
                Target::Object(id) => f.write_str(&self.state.obj_name(*id))?,
                Target::Player(p) => write!(f, "p{}", p.0)?,
                Target::Illegal => f.write_str("an illegal target")?,
            }
        }
        Ok(())
    }
}

/// Put one pending trigger onto the stack: directly when it is untargeted,
/// with its single legal target attached when there is exactly one
/// (CR 603.3d), with a target prompt when there are several, and not at all
/// when there are none (CR 603.3c).
pub(crate) fn push_one_pending_trigger(
    state: &mut GameState,
    trigger: PendingTrigger,
    registry: &CardRegistry,
) {
    // Look up the target requirement for this trigger.
    let card_id = trigger.source.card_id;
    let target_req = target_requirement(registry, card_id, trigger.event.kind());

    let Some(req) = target_req else {
        // Untargeted: push directly onto the stack.
        state.put_on_stack(StackEntry::Trigger(trigger));
        log_trigger_pushed(state, registry);
        return;
    };

    // Compute valid targets via the same helper as spell casting.
    let source_id = trigger.source.id;
    let controller = trigger.source.controller;
    let Some(behavior) = registry.get(card_id) else {
        // Card behavior not found — skip the trigger (shouldn't happen).
        return;
    };
    let valid_targets = crate::engine::valid_targets_for_req(
        state, controller, source_id, &req, behavior, registry,
    );

    match valid_targets.len() {
        0 => {
            // CR 603.3c: a triggered ability with no legal targets is
            // removed from the stack (i.e., never goes on it).
            let line = format!("Trigger removed: no legal targets ({})", trigger.logged(registry, state));
            state.log(crate::state::LogLevel::Event, line);

        }
        1 => {
            // Auto-pick the single legal target.
            let target = valid_targets[0].clone();
            let mut t = trigger;
            t.source.chosen_targets = vec![target];
            state.put_on_stack(StackEntry::Trigger(t));
            log_trigger_pushed(state, registry);
        }
        _ => {
            // Multiple legal targets: prompt the player. Stash the trigger
            // back at the front of its queue, set up awaiting_action, and
            // return. When the player chooses, AttachTargetToPendingTrigger
            // will pop the trigger, attach the target, and re-enter here.
            let is_ap = controller == state.active_player;
            if is_ap {
                state.pending_trigger_pushes_ap.insert(0, trigger.clone());
            } else {
                state.pending_trigger_pushes_nap.insert(0, trigger.clone());
            }
            let description = format!("{}: choose target", trigger.shown(registry, state));
            state.awaiting_action = Some(crate::state::AwaitingAction::ResolutionChoice {
                player: controller,
                source: source_id,
                choice: crate::state::ResolutionChoiceKind::ChooseTarget {
                    description,
                    options: valid_targets,
                    optional: false,
                    effect: crate::state::PendingEffect::AttachTargetToPendingTrigger,
                },
            });
        }
    }
}

/// The `TargetRequirement` a card's `TriggeredAbilityDef` of this kind
/// declares, if any. Used both when the trigger goes on the stack (CR 603.3d)
/// and when its targets are re-checked on resolution (CR 608.2b).
pub(crate) fn target_requirement(
    registry: &CardRegistry,
    card_id: CardId,
    kind: Option<crate::cards::TriggerKind>,
) -> Option<crate::cards::TargetRequirement> {
    let kind = kind?;
    // The printed face says whether there is one to find, as in
    // `trigger_description`; and the data built to find it is read, not
    // dropped, in a proof (`cards::transient`).
    if !registry.prints_trigger(card_id, false, &kind) {
        return None;
    }
    crate::cards::transient(registry.get(card_id)?.card_data())
        .triggered_abilities
        .iter()
        .find(|t| t.kind == kind)
        .and_then(|t| t.target_requirement.clone())
}

/// CR 603.7c: the delayed ability exiles each token it was created for that is
/// still on the battlefield, whatever it has become.
fn exile_delayed_tokens(state: &mut GameState, tokens: &[ObjectId], registry: &CardRegistry) {
    for &token in tokens {
        if state.get_object(token).is_some_and(|o| o.zone == Zone::Battlefield) {
            // `move_object` logs the exile; a second line after it told the
            // same move again (#738).
            state.move_object(token, Zone::Exile, registry);
        }
    }
}

/// Resolve the top trigger from the stack.
/// Returns true if a trigger was resolved, false if the top of stack is not a trigger.
///
/// # Panics
/// Panics if the stack is mutated between the top-of-stack check and the pop
/// such that the popped entry is missing or not a trigger. Under normal
/// single-threaded use this cannot happen.
pub fn resolve_next_trigger(state: &mut GameState, registry: &CardRegistry) -> bool {
    // Check if the top of stack is a trigger.
    let is_trigger = state.stack.last()
        .is_some_and(|e| matches!(e, crate::state::StackEntry::Trigger(_)));
    if !is_trigger {
        return false;
    }
    let entry = state.stack.pop().expect("stack must have trigger entry");
    let crate::state::StackEntry::Trigger(trigger) = entry else { unreachable!() };
    // It is the ability resolving from here on, its targets' legality
    // included: its source may have left, or come back as another object (CR
    // 113.7a, 400.7), and which one it was is read here.
    state.resolving_ability = Some(crate::state::StackEntry::Trigger(trigger.clone()));

    // CR 608.2b: re-check target legality before resolving. If the trigger
    // has targets and ALL are now illegal, the ability is countered by game rules.
    if !trigger.source.chosen_targets.is_empty() {
        let card_id = trigger.source.card_id;
        let controller = trigger.source.controller;
        let target_req = target_requirement(registry, card_id, trigger.event.kind())
            .unwrap_or(crate::cards::TargetRequirement::None);
        // Both halves of legality, the way `resolve_spell` already does it:
        // the generic zone/hexproof/filter check AND the card's own
        // restriction. Checking only the generic half let a trigger resolve
        // against a target that had stopped satisfying the card's wording —
        // Grimgrin's "creature the defending player controls" survived the
        // creature changing controller in response.
        //
        // And whether it may still be targeted at all, as an activated
        // ability's re-check asks (`stack.rs`): `is_target_legal` asks
        // hexproof and not protection (CR 702.16b), so a creature given
        // protection from non-Human creatures by Spare from Evil in response
        // was destroyed by Reaper from the Abyss's ability anyway.
        let any_legal = trigger.source.chosen_targets.iter().enumerate().any(|(i, t)| {
            // A new object since it went on the stack is not its target
            // (CR 400.7), as for a spell.
            crate::stack::still_the_object(state, t, &trigger.source.target_zone_changes, i)
                && crate::stack::is_target_legal(state, t, &target_req, controller, Some(trigger.source.id), registry)
                && match *t {
                    Target::Object(id) =>
                        crate::engine::can_be_targeted_by(state, id, controller, Some(trigger.source.id), registry),
                    _ => true,
                }
                && registry.get(card_id)
                    .is_some_and(|b| b.is_valid_target(state, controller, t, registry))
        });
        if !any_legal {
            let line = format!("{} fizzled (all targets illegal)", trigger.logged(registry, state));
            state.log(crate::state::LogLevel::Event, line);
            state.resolving_ability = None;
            return true;
        }
    }
    // A spell and an activated ability each log "resolved"; a trigger did
    // not, so after "... trigger goes on the stack" the log went straight to
    // whatever came next, and what the trigger did had nothing to hang off
    // (#704).
    let line = format!("{} resolved", trigger.logged(registry, state));
    state.log(crate::state::LogLevel::Event, line);

    // CR 113.7a: a triggered ability on the stack exists independently of its
    // source, so removing the source after the trigger is on the stack does
    // not counter it. Half these arms used to gate on the source still being
    // on the battlefield and half did not — the two halves of the same pair
    // (a creature's own combat-damage trigger and a watcher's) disagreed —
    // which silently cancelled Reaper from the Abyss's end-step destruction
    // and cost Rakish Heir its counter when the Heir traded in combat. There
    // is one rule and it is stated here: the source's zone is not consulted.
    // A handler that genuinely needs its permanent present checks for itself.
    //
    // The trigger is still on the stack while it resolves (CR 608.2n), and a
    // question its hook asks is asked under it (#833).
    let PendingTrigger { source, event, .. } = trigger;

    let targets = source.chosen_targets;
    let Some(behavior) = registry.get(source.card_id) else {
        // The delayed exile trigger is raised by the engine and needs no
        // behavior; everything else is a card ability and cannot resolve
        // without one.
        if let TriggerEvent::DelayedTokenExile { tokens } = event {
            exile_delayed_tokens(state, &tokens, registry);
        }
        state.resolving_ability = None;
        return true;
    };
    let self_id = source.id;
    // CR 603.4: the ability's own condition is re-checked on resolution, and
    // "its own" means the face it triggered from — which is not necessarily the
    // face that is up now.
    state.resolving_trigger_from_back_face = Some(source.from_back_face);
    // CR 603.3a: the ability is its controller's as it triggered, whoever
    // controls the source now. Its "you" was read off the source as it
    // resolved, so a Sturmgeist Olivia Voldaren took in response drew for
    // her controller. `helpers::ability_controller` reads this.
    state.resolving_ability_activator = Some(source.controller);
    match event {
        TriggerEvent::SelfEntered => {
            behavior.on_enter_battlefield(state, self_id, &targets, registry);
        }
        TriggerEvent::SelfDies => {
            behavior.on_dies(state, self_id, &targets, registry);
        }
        TriggerEvent::CreatureDied { dead } => {
            behavior.on_any_creature_dies(state, self_id, dead.id, dead.controller,
                &dead.damaged_by, dead.toughness, dead.is_token, &targets, registry);
        }
        TriggerEvent::CreatureEntered { entered, entered_controller } => {
            behavior.on_any_creature_enters(state, self_id, entered, entered_controller, registry);
        }
        TriggerEvent::CombatDamageToPlayer { damaged_player, amount } => {
            behavior.on_combat_damage_to_player(state, self_id, damaged_player, amount, registry);
        }
        TriggerEvent::CombatDamageToCreature { damaged_creature, amount } => {
            behavior.on_deals_combat_damage_to_creature(state, self_id, damaged_creature, amount, registry);
        }
        TriggerEvent::AnyCombatDamageToPlayer { dealer, damaged_player, amount } => {
            behavior.on_any_combat_damage_to_player(state, self_id, dealer, damaged_player, amount, registry);
        }
        TriggerEvent::AnyDamageToPlayer { dealer, damaged_player, amount } => {
            behavior.on_any_damage_to_player(state, self_id, dealer, damaged_player, amount, registry);
        }
        TriggerEvent::EndCombat => behavior.on_end_combat(state, self_id, registry),
        TriggerEvent::Upkeep => behavior.on_upkeep(state, self_id, &targets, registry),
        TriggerEvent::EndStep => behavior.on_end_step(state, self_id, &targets, registry),
        TriggerEvent::SpellCast { caster, spell_id } => {
            behavior.on_spell_cast(state, self_id, caster, spell_id, &targets, registry);
        }
        TriggerEvent::LeftBattlefield => behavior.on_leave_battlefield(state, self_id, registry),
        TriggerEvent::Attacks { attacker, defending_player } => {
            let attack = crate::cards::AttackInfo::new(attacker, defending_player);
            behavior.on_attacks(state, self_id, attack, &targets, registry);
        }
        TriggerEvent::CreatureAttacked { attacker, attacker_controller } => {
            behavior.on_any_creature_attacks(state, self_id, attacker, attacker_controller, registry);
        }
        TriggerEvent::Blocks { blocked_attacker } => {
            behavior.on_blocks(state, self_id, blocked_attacker, registry);
        }
        TriggerEvent::BecomesBlocked { blocker_id } => {
            behavior.on_becomes_blocked(state, self_id, blocker_id, registry);
        }
        TriggerEvent::CreatureCardMilled { milled_object, milled_player } => {
            behavior.on_creature_card_milled(state, self_id, milled_object, milled_player, registry);
        }
        TriggerEvent::StateTriggered => {
            // Clear the "on stack" flag so the ability can fire again if the
            // condition is still true after resolution (CR 603.8).
            if let Some(obj) = state.get_object_mut(self_id) {
                obj.state_trigger_on_stack = false;
            }
            behavior.on_state_trigger(state, self_id, registry);
        }
        TriggerEvent::DelayedTokenExile { tokens } => {
            exile_delayed_tokens(state, &tokens, registry);
        }
    }


    state.resolving_trigger_from_back_face = None;
    // Finished, unless the hook asked something: then it resolves on until
    // the answer's chain runs out (`choices.rs`), its "you" held with it.
    if state.awaiting_action.is_none() {
        state.resolving_ability_activator = None;
        state.resolving_ability = None;
    }
    true
}

/// Process all triggers synchronously: collect from events, push to stack,
/// and resolve all triggers in LIFO order. Used by tests and code that
/// doesn't go through the full game loop.
pub fn process_triggers(state: &mut GameState, registry: &CardRegistry) {
    collect_triggers(state, registry);

    // Resolve all triggers from the stack in LIFO order.
    while resolve_next_trigger(state, registry) {
        // If a trigger set an awaiting_action, pause and let the caller handle it.
        if state.awaiting_action.is_some() {
            return;
        }

        // Collect any new triggers that the resolution may have caused.
        collect_triggers(state, registry);
    }

    state.trigger_event_index = 0;
}
