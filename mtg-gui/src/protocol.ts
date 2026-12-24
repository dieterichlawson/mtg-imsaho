// The engine's types as serde writes them.
//
// This file mirrors `mtg-engine`'s `GameView`, `LegalActions`, `Action`
// and their parts, in the JSON shape `serde_json` gives them: newtype ids
// are numbers, unit variants are strings, and a data-carrying enum
// variant is an object with one key. It is a description of what the seat
// sends, not a second schema the seat has to satisfy — a field the page
// does not know about is simply ignored, and a field it does know about
// is typed here so the compiler notices when the shape changes.

export type PlayerId = number;
export type ObjectId = number;
export type CardId = number;

export type Color = "White" | "Blue" | "Black" | "Red" | "Green";
export type ManaType = Color | "Colorless";
export type ManaSymbol = "X" | { Colored: Color } | { Generic: number } | string | Record<string, unknown>;
export interface ManaCost { symbols: ManaSymbol[] }
export interface ManaPool { mana: Partial<Record<ManaType, number>> }

export type Step = "Untap" | "Upkeep" | "Draw" | "PrecombatMain" | "BeginCombat" | "DeclareAttackers"
  | "DeclareBlockers" | "CombatDamage" | "EndCombat" | "PostcombatMain" | "EndStep" | "Cleanup";
export type CardType = "Land" | "Creature" | "Instant" | "Sorcery" | "Enchantment" | "Artifact" | "Planeswalker";
export type Supertype = "Basic" | "Legendary" | "Snow";
export type Keyword = string;
export type CounterType = string;
export type Zone = string;

export type Target = { Object: ObjectId } | { Player: PlayerId } | "Illegal";

/** One face of a double-faced card (`GameView.double_faces`, #785). */
export interface FaceText {
  name: string;
  oracle_text: string;
}

/** A card as printed, with no object behind it: what a name a card-name
 *  choice offers stands for (`GameView.nameable_cards`, #846). */
export interface CardText {
  name: string;
  cost: ManaCost | null;
  supertypes: Supertype[];
  card_types: CardType[];
  subtypes: string[];
  power: number | null;
  toughness: number | null;
  star_pt: boolean;
  oracle_text: string;
}

export interface CardView {
  object_id: ObjectId;
  card_id: CardId;
  name: string;
  cost: ManaCost | null;
  supertypes: Supertype[];
  card_types: CardType[];
  power: number | null;
  toughness: number | null;
  oracle_text: string;
  owner: PlayerId;
  /** Every flashback cost the card carries now, granted ones first (CR
   *  702.33 allows several instances at once), empty for a card with none. */
  flashback_costs: ManaCost[];
}

/** "Nothing": the planeswalker it was sent at has left combat (CR 506.4c). */
export type AttackTarget = { Player: PlayerId } | { Planeswalker: ObjectId } | "Nothing";

export interface PermanentView {
  object_id: ObjectId;
  card_id: CardId;
  name: string;
  supertypes: Supertype[];
  card_types: CardType[];
  controller: PlayerId;
  owner: PlayerId;
  tapped: boolean;
  power: number | null;
  toughness: number | null;
  effective_power: number | null;
  effective_toughness: number | null;
  damage_marked: number;
  /**
   * What has dealt this permanent damage this turn, each once (#932):
   * Abattoir Ghoul's trigger reads it when the creature dies.
   */
  damaged_by: ObjectId[];
  /** Declared as an attacker this turn (#954). */
  attacked_this_turn: boolean;
  /** An "only once each turn" or loyalty ability of it is spent this turn (#954). */
  once_per_turn_used: boolean;
  regeneration_shields: number;
  /**
   * Whether summoning sickness is stopping this permanent doing anything
   * (CR 302.6), which the engine decides — not the raw "entered this turn"
   * field, which is set on every permanent and on a hasty creature for its
   * whole first turn (#604, and #139 in the terminal before it).
   */
  affected_by_summoning_sickness: boolean;
  attached_to: ObjectId | null;
  attached_to_player: PlayerId | null;
  keywords: Keyword[];
  colors: Color[];
  subtypes: string[];
  printed_power: number | null;
  printed_toughness: number | null;
  star_pt: boolean;
  is_token: boolean;
  /** CR 707.2: a copy of another permanent rather than its printed self. */
  is_copy: boolean;
  attacking: AttackTarget | null;
  blocking: ObjectId[];
  /**
   * A blocking creature (CR 509.1g), which stays true when the attacker it
   * blocked has left combat — `blocking` is then empty and it deals no
   * combat damage (CR 510.1d, #983).
   */
  is_blocking: boolean;
  blocked_by: ObjectId[];
  /**
   * Blocked (CR 509.1h), which stays true when every blocker has left
   * combat — the attacker then deals no combat damage unless it has
   * trample, and `blocked_by` is empty (#725).
   */
  blocked: boolean;
  protections: string[];
  restrictions: string[];
  oracle_text: string;
  granted_abilities: string[];
  counters: Partial<Record<CounterType, number>>;
  loyalty_abilities: [number, string][];
  mana_abilities: [number, string][];
  named_card: string | null;
}

export interface StackItemView {
  object_id: ObjectId;
  card_id: CardId;
  name: string;
  /**
   * The permanent or card this entry is on the stack FOR: the spell itself,
   * or the source of the ability. A trigger is not an object, so its
   * `object_id` is a placeholder and this is the only thing that says which
   * of several same-named sources it came from (issue #555).
   */
  source_id: ObjectId | null;
  controller: PlayerId;
  targets: Target[];
  x_value: number | null;
  /** A spell's characteristics, public on the stack (CR 400.2) as in hand;
   *  null and empty for an ability, which has none (CR 113.1). */
  cost: ManaCost | null;
  supertypes: Supertype[];
  card_types: CardType[];
  power: number | null;
  toughness: number | null;
  /** The spell's rules text, or for an ability the text of the card it is
   *  printed on — so hovering the opponent's spell says what it will do
   *  (issue #646). */
  oracle_text: string;
  /** The spell or ability resolving now: off the engine's stack list but
   *  still on the stack (CR 608.2n) while it asks its question, or as the
   *  game ended part-way. Always the first entry when present (#766, #833). */
  resolving: boolean;
}

export interface OpponentView {
  id: PlayerId;
  life: number;
  hand_size: number;
  library_size: number;
  mana_pool: ManaPool;
  mulligan_count: number;
}

export interface GameView {
  you: PlayerId;
  your_hand: CardView[];
  your_life: number;
  your_mana_pool: ManaPool;
  your_library_size: number;
  your_library_cards: CardView[];
  your_mulligan_count: number;
  opponents: OpponentView[];
  battlefield: PermanentView[];
  graveyards: [PlayerId, CardView[]][];
  stack: StackItemView[];
  stack_puts: number;
  opponent_stack_puts: number;
  first_strike_damage_step: boolean;
  exile: CardView[];
  double_faces: Record<string, [FaceText, FaceText]>;
  /** While this seat names a card (Nevermore): what each offered name is,
   *  by name (#846). While it is shown cards of the other player's hand
   *  (Night Terrors): what each of them is. Empty otherwise. */
  nameable_cards: Record<string, CardText>;
  creature_died_this_turn: boolean;
  spells_cast_this_turn: [PlayerId, number][];
  /** Until-end-of-turn effects in force on no one permanent, each a sentence `Source: what it does` (#953). */
  turn_effects: string[];
  step: Step;
  active_player: PlayerId;
  priority_player: PlayerId | null;
  turn_number: number;
  display_log: string[];
  full_log: string[];
  revealed_names: Record<string, string>;
}

/** Anything the view can name: a permanent, a card in a zone, a stack item, or just a name. */
export type ViewObject = (PermanentView | CardView | StackItemView | { object_id: ObjectId; name: string })
  & Partial<PermanentView> & Partial<CardView> & Partial<StackItemView>;

// ------------------------------------------------------------- actions

/** `x` is the X announced: the mana does not say it where a cost reduction
 *  pays for part of X. Left out, X is the most the mana pays for. */
export interface FundingResponse { pool: Partial<Record<ManaType, number>>; taps: Record<string, number>; x?: number }

export type ResolvedChoice =
  | "CancelCast"
  | { PayDecision: boolean }
  | { YesNoDecision: boolean }
  | { ChosenTarget: Target | null }
  | { ChosenCard: ObjectId }
  | { ChosenIndex: [number, string] }
  | { ChosenOrder: number[] }
  | { ChosenSubset: ObjectId[] }
  | { XFunding: FundingResponse }
  | { ChosenExileSet: ObjectId[] }
  | { ChosenTargetSet: Target[] }
  | { ChosenObjectSet: ObjectId[] };

export interface CastSpellAction {
  object_id: ObjectId;
  targets: Target[];
  sacrifice: ObjectId | null;
  exile_count: number | null;
  exile_ids: ObjectId[];
  alternative_cost: ManaCost | null;
  tap_plan: [ObjectId, number][];
}

export interface ActivateAbilityAction {
  object_id: ObjectId;
  ability_index: number;
  targets: Target[];
  tap_plan: [ObjectId, number][];
  sacrifice: ObjectId | null;
  x_value: number | null;
  source_card_id: CardId | null;
}

export type Action =
  | "PassPriority" | "Concede" | { PlayerConcedes: { player: PlayerId } } | "MulliganKeep" | "MulliganMull" | "AbandonGame" | "Forfeit"
  | { PlayLand: { object_id: ObjectId } }
  | { CastSpell: CastSpellAction }
  | { ActivateManaAbility: { object_id: ObjectId; ability_index: number } }
  | { ActivateAbility: ActivateAbilityAction }
  | { ActivateLoyaltyAbility: { object_id: ObjectId; ability_index: number; targets: Target[] } }
  | { DeclareAttackers: { attackers: [ObjectId, PlayerId][]; planeswalker_attacks: [ObjectId, ObjectId][] } }
  | { DeclareBlockers: { assignments: [ObjectId, ObjectId][] } }
  | { DiscardCards: { cards: ObjectId[] } }
  | { BottomCards: { cards: ObjectId[] } }
  | { ResolveChoice: { choice: ResolvedChoice } };

// ------------------------------------------------------------- prompts

export type CastTargetSpec =
  | "NoTargets" | "ChosenAtCast"
  | { SingleTarget: Target[] }
  | { TwoTargets: { first: Target[]; second: Target[][]; second_min: number; second_max: number } };

export interface CastableSpell {
  object_id: ObjectId;
  name: string;
  is_flashback: boolean;
  target_spec: CastTargetSpec;
  tap_plan: [ObjectId, number][];
  exile_x_from_gy_max: number | null;
  sacrifice_options: ObjectId[];
  additional_cost_label: string | null;
  alternative_cost: ManaCost | null;
  from_graveyard: boolean;
}

export interface ActivatableAbilityOption { targets: Target[]; sacrifice: ObjectId | null }

export interface ActivatableAbility {
  object_id: ObjectId;
  ability_index: number;
  source_card_id: CardId | null;
  name: string;
  description: string;
  target_options: Target[];
  tap_plan: [ObjectId, number][];
  option_combos: ActivatableAbilityOption[];
  sorcery_speed: boolean;
}

export type CombatPrompt =
  | { ChooseAttackers: { eligible: ObjectId[]; must_attack: ObjectId[]; defending_player: PlayerId; defending_planeswalkers?: ObjectId[] } }
  | { ChooseBlockers: { eligible_blockers: ObjectId[]; attackers: ObjectId[]; legal_blocks: Record<string, ObjectId[]>; min_blockers?: Record<string, number> } };

export interface SetPrompt {
  kind: "BottomAfterMulligan" | "DiscardToHandSize";
  player: PlayerId;
  options: ObjectId[];
  min: number;
  max: number;
}

export interface FundingGroup { name: string; source_ids: ObjectId[]; mana_per_tap: number; [k: string]: unknown }
export interface FundingOptions {
  pool: Partial<Record<ManaType, number>>;
  groups: FundingGroup[];
  max_x: number;
  x_discount?: number;
  /** The order floating mana is spent on X in; absent: largest first. */
  pool_order?: ManaType[];
  /** What the rest of the hand needs of each type: spent on X only once
   *  nothing spare is left. Absent: nothing is kept back. */
  pool_keep?: Partial<Record<ManaType, number>>;
}

/**
 * One `ResolutionChoiceKind`, externally tagged: `{ ChooseTarget: {...} }`.
 * The payload is typed by the fields the page reads; every kind has a
 * `description`, and the rest are present for the kinds that carry them.
 */
export interface ResolutionPayload {
  description: string;
  options?: unknown[];
  min?: number;
  max?: number;
  /** AssignCombatDamage: the least amount that is lethal to the blocker. */
  lethal?: number;
  permanents?: ObjectId[];
  fixed?: Target[];
  source_id?: ObjectId;
  cards?: ObjectId[];
  /** ChooseFromLookedAt: every card looked at, offered or not (#1004). */
  looked_at?: ObjectId[];
  player?: PlayerId;
  [k: string]: unknown;
}
export type ResolutionPrompt = Record<string, ResolutionPayload>;

export interface LegalActions {
  actions: Action[];
  combat_prompt: CombatPrompt | null;
  castable_spells: CastableSpell[];
  activatable_abilities: ActivatableAbility[];
  context: string | null;
  resolution_prompt: ResolutionPrompt | null;
  set_prompt: SetPrompt | null;
  /** The mana abilities `actions` folded away: the same ability of the same
   *  card on every other permanent that could activate it now (#1003). */
  mana_ability_copies?: Action[];
  /** What this player would be offered and is not, because it led back to
   *  this very position before (CR 733.3). `context`, and a prompt's
   *  description, say so. */
  not_again?: Action[];
}

// ------------------------------------------------------------ messages

export interface Decision { seq: number; legal: LegalActions; combat: CombatPrompt | null }

export type ServerMessage =
  | { type: "decision"; seq: number; seat: PlayerId; view: GameView; legal: LegalActions; combat: CombatPrompt | null }
  | { type: "view"; seat: PlayerId; view: GameView }
  | { type: "notice"; seq: number; text: string }
  | { type: "game_over"; seat: PlayerId; view: GameView; summary: string }
  /** Decision `seq` has been answered — by this page or another one on the
   *  same seat. Whoever still holds it must stop offering it (issue #516). */
  | { type: "answered"; seq: number }
  /** The seat's settings, which every page attached to it shares. A page
   *  that decides for the seat — auto-passing a priority — cannot decide it
   *  from settings only it can see (issue #515). */
  | { type: "settings"; stop_at_pass: boolean; auto_pass_since_turn: number | null }
  /** A hosted table's word on the match around the game — "Game 2 of a
   *  best-of-3 · you 1, them 0" (#855) — and on the opponent when it is not
   *  thinking but has closed its page (#822). Either may be null. */
  | { type: "table"; match_line: string | null; opponent: string | null }
  /** The host ended the table: nothing to reconnect to (#824). */
  | { type: "closed"; reason: string };

export type ClientMessage =
  | { type: "hello" }
  | { type: "action"; seq: number; action: Action }
  | { type: "settings"; stop_at_pass: boolean; auto_pass_since_turn: number | null }
  /** The person concedes while no question of theirs is open: "A player can
   *  concede the game at any time" (CR 104.3a). At a question they answer it
   *  with the action. */
  | { type: "concede" };

/** The one key of an externally tagged enum value. */
export function tag(v: object): string {
  return Object.keys(v)[0];
}
