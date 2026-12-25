// From a decision message to something the page can click.
//
// The seat sends the engine's `LegalActions` as it is. This file turns it
// into one of a handful of widget shapes (menu, pick, mark, attackers,
// blockers, list, order, number) and builds the `Action` the answer is.
// An unknown prompt kind falls through to a plain list of whatever legal
// actions were offered, never to nothing.
import { tag } from "./protocol.js";
// ---------------------------------------------------------------- lookups
/** Every object the view can name, by id. */
export function indexView(view) {
    const idx = new Map();
    const put = (obj, zone, owner) => idx.set(obj.object_id, { obj, zone, owner });
    for (const p of view.battlefield)
        put(p, "battlefield", p.controller);
    for (const c of view.your_hand)
        put(c, "hand", view.you);
    for (const [pid, cards] of view.graveyards)
        for (const c of cards)
            put(c, "graveyard", pid);
    for (const c of view.exile)
        put(c, "exile", c.owner);
    // A stack item is not always an object of its own. `view.rs` gives an
    // activated ability its SOURCE permanent's id and gives every trigger
    // `ObjectId(0)`, and the stack is filled last — so an ability on the
    // stack used to replace its own source here. Hovering the Ghoulcaller's
    // Bell on the battlefield showed "Ghoulcaller's Bell ability / IN STACK"
    // and none of the permanent, `nameOf` renamed it everywhere for the
    // duration, and two triggers at once both resolved to whichever was
    // indexed last (issue #527).
    //
    // A spell on the stack IS its own object and still belongs here. The
    // others are read off the slot they were drawn for, which is the only
    // thing that tells two triggers apart.
    for (const s of view.stack)
        if (s.object_id !== 0 && !idx.has(s.object_id))
            put(s, "stack", s.controller);
    for (const c of view.your_library_cards)
        put(c, "library", view.you);
    for (const [id, name] of Object.entries(view.revealed_names || {})) {
        const n = Number(id);
        // A card in no zone the seat sees is read off the card the view carries
        // for its name: what is revealed is the card, not its name alone (CR
        // 701.20a).
        if (!idx.has(n))
            idx.set(n, { obj: { ...(view.nameable_cards || {})[name], object_id: n, name }, zone: "revealed", owner: null });
    }
    return idx;
}
export function nameOf(state, id) {
    const e = state.index.get(id);
    return e ? e.obj.name : `#${id}`;
}
export function playerLabel(state, pid) {
    return pid === state.view.you ? "You" : "Opponent";
}
/**
 * The engine's own words for a player, in the page's vocabulary.
 *
 * Everything the page writes itself says You or Opponent; two strings it
 * is handed do not. `GameView::display_log` is the engine's log verbatim
 * ("p1 cast Doom Blade (#75)"), and the game-over summary is built by the
 * runner ("Game over! p0 (red-green) wins!"). Nothing on the page ever
 * mapped `p0` onto You, and the page's viewer — unlike the CLI's — never
 * sees the runner's header line, so the one screen whose whole job is to
 * say who won was written in a vocabulary the page never defined
 * (issue #519).
 *
 * The CLI answered this by printing "you are p0" in its status bar (#115);
 * the LLM seat answered it by rewriting the tokens out before the model
 * reads them (#465). The page does both: the life strip names the seat, so
 * the engine's own words stay decodable, and the lines the page quotes are
 * rewritten so they do not have to be decoded.
 */
export function inOurWords(state, line) {
    // A token is a possessive, or the subject of a present-tense verb, as
    // often as it is a bare name: swapping the word alone wrote "you's
    // unspent mana", "you keeps" and "Game over! you (red-green) wins!"
    // (#713). Any verb is conjugated, not a list of them — a list of six left
    // "you looks", "you has" and "each creature you controls" (#737) — unless
    // the token is a preposition's object. A parenthetical between subject
    // and verb — the deck name in the game-over line — is carried across.
    return line.replace(/\bp(\d+)\b('s\b)?((?: \([^()]*\))?)(?: ([a-z]+)\b(?!'))?/g, (whole, n, poss, paren, word, offset, all) => {
        const pid = Number(n);
        const you = pid === state.view.you;
        if (!you && !state.view.opponents.some(o => o.id === pid))
            return whole;
        const head = poss ? (you ? "your" : "opp's") : (you ? "you" : "opp");
        let rest = whole.slice(1 + n.length + (poss ? 2 : 0));
        const base = word && you && !poss && !followsPreposition(all.slice(0, offset)) ? baseForm(word) : null;
        if (base !== null)
            rest = `${paren} ${base}`;
        return head + rest;
    });
}
/**
 * The base form of a third-person-singular present verb ("reveals" →
 * "reveal", "has" → "have", "searches" → "search", "copies" → "copy"), or
 * null when the word does not read as one. The LLM seat's `base_form` in
 * mtg-player/src/llm.rs is the same rule (#737).
 */
export function baseForm(word) {
    const irregular = { has: "have", is: "are", was: "were", does: "do" };
    if (word in irregular)
        return irregular[word];
    const notVerbs = ["its", "this", "his", "hers", "us", "plus", "thus", "yes", "always", "less"];
    if (word.length < 3 || !word.endsWith("s") || word.endsWith("ss") || notVerbs.includes(word))
        return null;
    if (word.length > 4 && word.endsWith("ies"))
        return word.slice(0, -3) + "y";
    if (["sses", "shes", "ches", "xes", "zes", "oes"].some(e => word.endsWith(e)))
        return word.slice(0, -2);
    return word.slice(0, -1);
}
/** Whether `before` ends with a preposition, which makes the token after it an object. */
function followsPreposition(before) {
    const m = /\b([A-Za-z]+) $/.exec(before);
    return m !== null && ["to", "from", "at", "of", "by", "for", "with", "against", "than", "target"]
        .includes(m[1].toLowerCase());
}
/**
 * A line the engine or the runner wrote, as the page shows it: in the
 * page's words for the players, and without the `(#id)`s the board cannot
 * be matched against. #694 stripped ids from titles and rows, but the log
 * band and the log drawer — the two places the page shows the most engine
 * text — only rewrote the players (#714). One function for every engine
 * line the page quotes.
 */
export function engineLine(state, line) {
    return withoutIds(inOurWords(state, line));
}
/**
 * An object's name, with whose zone it is in when that zone is a graveyard
 * or exile: "Mountain (your graveyard)", "Grizzly Bears (opponent's
 * graveyard)". Two copies of one card in two graveyards are different
 * targets, and the bare name made them one row, twice — Purify the Grave
 * offered "Grizzly Bears" four times (#690; the CLI's #669 and the LLM
 * seat's #668 said whose already).
 */
export function nameWithZone(state, id) {
    const e = state.index.get(id);
    const name = nameOf(state, id);
    if (!e || (e.zone !== "graveyard" && e.zone !== "exile") || e.owner === null)
        return name;
    const whose = e.owner === state.view.you ? "your" : "opponent's";
    return `${name} (${whose} ${e.zone})`;
}
export function targetLabel(state, t) {
    if (t === null || t === undefined)
        return "nothing";
    if (t === "Illegal")
        return "(illegal)";
    if ("Object" in t)
        return nameWithZone(state, t.Object);
    if ("Player" in t)
        return playerLabel(state, t.Player);
    return JSON.stringify(t);
}
/**
 * A target a verb commits to without asking, named so it can be told from
 * its namesakes: a battlefield or stack object also says whose it is, as the
 * CLI's row does. "Cast → Invisible Stalker" read alike with a Stalker on
 * each side and only yours legal (#829); a picker needs none of this, since
 * its options are the objects on the board.
 */
export function forcedTargetLabel(state, t) {
    const label = targetLabel(state, t);
    if (typeof t !== "object" || !("Object" in t))
        return label;
    const e = state.index.get(t.Object);
    if (!e || (e.zone !== "battlefield" && e.zone !== "stack"))
        return label;
    const who = e.obj.controller ?? e.owner;
    if (who === null || who === undefined)
        return label;
    return `${label} (${who === state.view.you ? "yours" : "opponent's"})`;
}
/** Whether a priority offer includes playing a land. */
export function offersLandPlay(actions) {
    return actions.some(a => typeof a === "object" && a !== null && "PlayLand" in a);
}
/**
 * How many things passing this priority turns down: spells, non-mana
 * abilities and land plays. What auto-pass declines when it is engaged
 * here, and so what it has to say it declined — the CLI's #296/#618.
 */
export function autoPassDeclines(actions) {
    // One per spell, land or ability, however many targets it is offered
    // with: the engine emits one CastSpell per target, and one Lightning Bolt
    // read "declined 2" (#797, the CLI's `declined_by_auto_pass` since #618).
    const seen = new Set();
    for (const a of actions) {
        if (typeof a !== "object" || a === null)
            continue;
        if ("PlayLand" in a)
            seen.add(`land ${a.PlayLand.object_id}`);
        else if ("CastSpell" in a)
            seen.add(`cast ${a.CastSpell.object_id}`);
        else if ("ActivateAbility" in a)
            seen.add(`ability ${a.ActivateAbility.object_id} ${a.ActivateAbility.ability_index}`);
    }
    return seen.size;
}
/**
 * The turn auto-pass counts from when `f` is pressed at `view`: a stop at
 * "your next Main Phase 1" is one in a turn after this. Pressed at your own
 * untap, upkeep or draw step, that main phase is this turn's, so the count
 * starts a turn earlier — the CLI's `before_our_main` (#45), which the page
 * never had: `f` at your upkeep passed the whole turn (#753).
 */
export function autoPassSince(view) {
    const beforeOurMain = view.active_player === view.you
        && (view.step === "Untap" || view.step === "Upkeep" || view.step === "Draw");
    return beforeOurMain ? view.turn_number - 1 : view.turn_number;
}
/**
 * Why auto-pass, engaged since turn `sinceTurn`, stops at this priority
 * offer, or null to pass it. `asked` is whether the page has something
 * other than a plain pass to put to the player.
 *
 * The opponent's attack is a stop, as it is for the CLI (#295) and the LLM
 * seat: a player with no blocker is never shown the block prompt, so
 * without it the page passed every window of the combat with an instant
 * in hand (#752).
 */
export function autoPassStop(view, actions, sinceTurn, asked) {
    if (asked)
        return "you are asked something.";
    // A land drop is never auto-passed, whatever the phase: once a turn and
    // free, it is always worth stopping for — the CLI's #39 (#691).
    if (offersLandPlay(actions))
        return "you have a land to play.";
    const ourTurn = view.active_player === view.you;
    const reached = view.turn_number > sinceTurn;
    if (ourTurn && view.step === "PrecombatMain" && reached)
        return "your main phase.";
    // On your own turn, once the turn it passes towards is here, a spell or an
    // ability on offer is a stop wherever it is — the CLI's MeaningfulAction:
    // the page passed your upkeep and draw with an instant castable (#758).
    if (ourTurn && reached && actions.some(a => typeof a === "object" && a !== null
        && ("CastSpell" in a || "ActivateAbility" in a)))
        return "you have a spell or ability to use.";
    // Something on the stack is a stop when there is an answer to it, not
    // just a pass, a concede or a mana ability — the CLI's StackResponse; any
    // entry used to stop it, and `f` pressed over one engaged and passed the
    // response window the CLI refuses to pass (#758).
    if (view.stack.length > 0 && actions.some(a => a !== "PassPriority" && a !== "Concede"
        && !(typeof a === "object" && a !== null && "ActivateManaAbility" in a)))
        return "something is on the stack.";
    if (!ourTurn && view.step === "DeclareAttackers"
        && view.battlefield.some(p => p.controller !== view.you && p.attacking))
        return "attackers declared against you.";
    // Your attacker blocked: the combat changed after you passed, and the
    // window before damage is the one a pump spell is for — the LLM seat's
    // pass-until stops here, and the page passed it with Giant Growth in hand
    // (#798).
    if (ourTurn && view.step === "DeclareBlockers"
        && view.battlefield.some(p => p.controller === view.you && p.attacking && p.blocked))
        return "your attacker is blocked.";
    // Your own postcombat main, for removal on what combat damaged: the CLI's
    // YourPostcombatMain and the LLM seat's pass-until both keep it, and `f` at
    // your Main Phase 1 passed it and the whole of the opponent's turn (#758).
    if (ourTurn && view.step === "PostcombatMain")
        return "your postcombat main phase.";
    // A Main Phase 1 with nothing to do is passed without the page seeing it
    // (the engine's own pass, or the page's pass-only short-circuit), and
    // auto-pass then ran on into the next turn, passing what it would have
    // shown (#972). The first priority after it is the stop instead: later in
    // that turn, or on the opponent's turn after it (two players alternate,
    // so the turn before theirs was yours).
    const beforeMain = view.step === "Untap" || view.step === "Upkeep" || view.step === "Draw";
    if ((ourTurn && reached && !beforeMain) || (!ourTurn && view.turn_number - 1 > sinceTurn))
        return "your main phase went by.";
    return null;
}
/** The notice for engaging (`stillOn`) or ending auto-pass, as the CLI words it. */
export function autoPassNotice(declined, stillOn) {
    const what = (n) => `${n} spell${n === 1 ? "" : "s"}/abilit${n === 1 ? "y" : "ies"}/land play${n === 1 ? "" : "s"}`;
    if (stillOn && declined === 0)
        return "Auto-pass on — passing to your next Main Phase 1. Press f again to turn it off.";
    if (stillOn)
        return `Auto-pass on — it declined ${what(declined)} at that prompt, and passes to your next Main Phase 1. Press f again to turn it off.`;
    if (declined === 0)
        return null;
    // Said after "Auto-pass off: <why>", so it does not say it stopped again (#973).
    return `When it was turned on it declined ${what(declined)}.`;
}
/**
 * The letter a colour or mana type is written with: W U B R G, and C for
 * colourless. The first letter of the name made Blue and Black both "B"
 * (#808): Think Twice's flashback read "{2}{B}", a floating blue "Pool 1B".
 */
export function manaLetter(name) {
    const letters = { White: "W", Blue: "U", Black: "B", Red: "R", Green: "G", Colorless: "C" };
    return letters[name] ?? name;
}
/** Mana cost as text: {1}{R}. */
export function costText(cost) {
    if (!cost || !cost.symbols)
        return "";
    return cost.symbols.map(s => {
        if (s === "X")
            return "{X}";
        if (typeof s === "string")
            return `{${s}}`;
        if ("Colored" in s)
            return `{${manaLetter(String(s.Colored))}}`;
        if ("Generic" in s)
            return `{${String(s.Generic)}}`;
        // `{C}`, colourless mana specifically (CR 107.4c): serde writes it as
        // `{"Colorless": n}` — no card in the pool costs it yet.
        if ("Colorless" in s)
            return "{C}".repeat(Number(s.Colorless));
        return `{${JSON.stringify(s)}}`;
    }).join("");
}
/** What a cast row says about the cost it will pay, or "" when it pays the
 *  printed one.
 *
 *  The page's copy of `cast_cost_note` in `mtg-player/src/lib.rs`. A
 *  flashback row used to say only "Flashback", so two flashback costs on one
 *  graveyard card (CR 113.2c allows several instances at once; Past in Flames
 *  grants one) hung two identical verbs off the card with nothing to choose
 *  between (issue #611). */
export function costNote(cs) {
    const alt = cs.alternative_cost;
    if (!alt)
        return "";
    const amount = costText(alt) || "{0}";
    if (cs.is_flashback)
        return `flashback cost ${amount}`;
    if (!alt.symbols || alt.symbols.length === 0)
        return "without paying its mana cost";
    return `alternative cost ${amount}`;
}
/**
 * What auto-tap will spend, as the CLI's and the LLM seat's rows say it:
 * "tap 2x Swamp, Forest", or "" when the plan taps nothing. The page sent
 * the plan back with every cast and activation but never showed it, so a
 * person could not see that a click would tap the land whose ability they
 * were saving (#842).
 */
export function tapNote(state, plan) {
    if (!plan || plan.length === 0)
        return "";
    const counts = [];
    for (const [id] of plan) {
        const name = nameOf(state, id);
        const e = counts.find(([n]) => n === name);
        if (e)
            e[1]++;
        else
            counts.push([name, 1]);
    }
    return "tap " + counts.map(([n, c]) => c > 1 ? `${c}x ${n}` : n).join(", ");
}
function isObj(a) { return typeof a === "object"; }
/** What one legal action does, for a row or a popover item. */
export function describeAction(state, a) {
    if (a === "PassPriority")
        return "Pass priority";
    if (a === "Concede")
        return "Concede";
    if (a === "MulliganKeep")
        return "Keep this hand";
    if (a === "MulliganMull")
        return "Mulligan";
    if (a === "AbandonGame")
        return "Abandon (harness)";
    if (a === "Forfeit")
        return "Forfeit (harness)";
    if ("PlayLand" in a)
        return `Play ${nameOf(state, a.PlayLand.object_id)}`;
    if ("CastSpell" in a) {
        const v = a.CastSpell;
        // The amount, not just that there is one: two flashback costs on one
        // card are two different casts (#611).
        const alt = v.alternative_cost ? ` (cost ${costText(v.alternative_cost) || "{0}"})` : "";
        const t = v.targets.length ? ` → ${v.targets.map(x => forcedTargetLabel(state, x)).join(", ")}` : "";
        const tap = tapNote(state, v.tap_plan);
        return `Cast ${nameOf(state, v.object_id)}${alt}${tap ? ` (${tap})` : ""}${t}`;
    }
    if ("ActivateManaAbility" in a) {
        const v = a.ActivateManaAbility;
        const p = state.index.get(v.object_id)?.obj;
        const d = p?.mana_abilities?.find(([i]) => i === v.ability_index)?.[1] || "for mana";
        return `${nameOf(state, v.object_id)}: ${d}`;
    }
    if ("ActivateAbility" in a) {
        const v = a.ActivateAbility;
        const t = v.targets.length ? ` → ${v.targets.map(x => forcedTargetLabel(state, x)).join(", ")}` : "";
        const tap = tapNote(state, v.tap_plan);
        return `${nameOf(state, v.object_id)}: ability ${v.ability_index}${tap ? ` (${tap})` : ""}${t}`;
    }
    if ("ActivateLoyaltyAbility" in a) {
        const v = a.ActivateLoyaltyAbility;
        const p = state.index.get(v.object_id)?.obj;
        const d = p?.loyalty_abilities?.find(([i]) => i === v.ability_index)?.[1] || `loyalty ${v.ability_index}`;
        const t = v.targets.length ? ` → ${v.targets.map(x => forcedTargetLabel(state, x)).join(", ")}` : "";
        return `${nameOf(state, v.object_id)}: ${d}${t}`;
    }
    if ("DeclareAttackers" in a)
        return `Attack with ${a.DeclareAttackers.attackers.length + (a.DeclareAttackers.planeswalker_attacks || []).length}`;
    if ("DeclareBlockers" in a)
        return `Block with ${a.DeclareBlockers.assignments.length}`;
    if ("DiscardCards" in a)
        return `Discard ${a.DiscardCards.cards.map(id => nameOf(state, id)).join(", ")}`;
    if ("BottomCards" in a)
        return `Bottom ${a.BottomCards.cards.map(id => nameOf(state, id)).join(", ")}`;
    if ("ResolveChoice" in a)
        return describeChoice(state, a.ResolveChoice.choice);
    return JSON.stringify(a);
}
function describeChoice(state, c) {
    if (c === "CancelCast")
        return "Cancel the cast";
    if ("PayDecision" in c)
        return c.PayDecision ? "Pay" : "Don't pay";
    if ("YesNoDecision" in c)
        return c.YesNoDecision ? "Yes" : "No";
    if ("ChosenTarget" in c)
        return c.ChosenTarget === null ? "Decline" : targetLabel(state, c.ChosenTarget);
    if ("ChosenCard" in c)
        return nameOf(state, c.ChosenCard);
    if ("ChosenIndex" in c)
        return withoutIds(c.ChosenIndex[1]);
    if ("ChosenOrder" in c)
        return `Order: ${c.ChosenOrder.join(", ")}`;
    if ("ChosenSubset" in c)
        return `Pile: ${c.ChosenSubset.map(id => nameOf(state, id)).join(", ")}`;
    if ("ChosenExileSet" in c)
        return `Exile ${c.ChosenExileSet.map(id => nameOf(state, id)).join(", ")}`;
    if ("ChosenTargetSet" in c)
        return `Targets: ${c.ChosenTargetSet.map(x => forcedTargetLabel(state, x)).join(", ")}`;
    if ("ChosenObjectSet" in c)
        return `Choose ${c.ChosenObjectSet.map(id => nameOf(state, id)).join(", ")}`;
    if ("XFunding" in c)
        return `X funding ${JSON.stringify(c.XFunding)}`;
    return JSON.stringify(c);
}
// ------------------------------------------------------------- the widget
function resolve(choice) { return { ResolveChoice: { choice } }; }
/** The name a `ChosenIndex` answer carries, or null for any other action. */
function chosenName(a) {
    const c = isObj(a) && "ResolveChoice" in a ? a.ResolveChoice.choice : null;
    return c && typeof c === "object" && "ChosenIndex" in c ? c.ChosenIndex[1] : null;
}
export function targetKey(t) {
    if (t && typeof t === "object") {
        if ("Object" in t)
            return `o${t.Object}`;
        if ("Player" in t)
            return `p${t.Player}`;
    }
    return null;
}
/** The object a board key names: `o12` is object 12, and a player's key
 * (`p1`) is no object. Read as `Number(key.slice(1))`, `p1` was object 1, so
 * the opponent's life strip lit up and opened object #1's verbs (#801). */
export function objectOfKey(key) {
    return key && key[0] === "o" ? Number(key.slice(1)) : null;
}
function newUi(mode, title) {
    return { mode, title: withoutIds(title), hint: "", buttons: [], marked: [] };
}
/**
 * Engine text with its object ids taken out: "Devil's Play (#34) targeting
 * Grizzly Bears (#62)" reads "Devil's Play targeting Grizzly Bears", and a
 * trigger row's "[source 2/2, #42]" reads "[source 2/2]".
 *
 * The engine writes `(#id)` so the CLI and the LLM seat, which print ids
 * beside every permanent, can tell copies apart. The page draws no id
 * anywhere — four Bears are one "x4" stack — so on the page an id names
 * nothing a person can find (#694, the page's half of #634).
 */
export function withoutIds(s) {
    return s.replace(/ \(#\d+\)/g, "").replace(/,\s*#\d+(?=\])/g, "").replace(/ #\d+\b/g, "");
}
/**
 * A stack chip's key. A spell is keyed `o<id>` — it is its own object, and
 * a click on it targets it. An activated ability carries its source's id,
 * so its chip used to be keyed `o<source>`: a click on it targeted the
 * creature, and in the menu it opened the creature's verbs (#807). An
 * ability's chip is keyed by its slot, `s<i>`, which names no object.
 */
export function stackChipKey(item, i) {
    return item.card_types && item.card_types.length ? `o${item.object_id}` : `s${i}`;
}
/** How many of `n` stack entries the band draws as chips (#991): five fit
 *  between "STACK →" and the turn line at BAND_X (180 + 28i, 26 wide, short
 *  of 326); past five, four and a "+N" chip that opens the rest. */
export function stackChipsShown(n) {
    return n > 5 ? 4 : n;
}
/** Cards a graveyard, exile, library or hand overlay shows a page. */
export const ZONE_OVERLAY_PAGE = 50;
/** The hand row's geometry: a card is 66 wide, the row runs from x=4 to 4
 *  short of the side panel at x=480, and cards overlap down to a 10px
 *  stride. */
export const HAND_ROW = { cardW: 66, x0: 4, width: 480 - 8, gap: 2 };
/** How many of `n` hand cards the row draws (#994). Past what fits at the
 *  narrowest stride, the last place is a "+N" slot that opens the whole
 *  hand, as the battlefield rows do (#513): a card drawn past x=480 was
 *  painted over by the side panel and still answered clicks there. */
export function handCardsShown(n) {
    const { cardW, width, gap } = HAND_ROW;
    if (n === 0)
        return 0;
    const stride = Math.max(10, Math.min(cardW + gap, Math.floor((width - cardW) / Math.max(1, n - 1))));
    const fits = Math.floor((width - cardW) / stride) + 1;
    return n > fits ? fits - 1 : n;
}
/** A widget over a set of targets or object ids. */
function withOptions(ui, list) {
    const options = new Map();
    for (const t of list) {
        if (typeof t === "number")
            options.set(`o${t}`, t);
        else {
            const k = targetKey(t);
            if (k)
                options.set(k, t);
        }
    }
    ui.options = options;
    ui.isOption = (key) => options.has(key);
    return ui;
}
/** Zones drawn on the board itself; everything else is reached through rows. */
const ON_BOARD = new Set(["battlefield", "hand", "stack"]);
/**
 * Rows for the options the board does not draw: a graveyard or exile card,
 * a looked-at card, a library card. A graveyard or exile that holds an
 * option is also opened, so the card can be clicked where it lives.
 */
function offBoardRows(state, ui, run, lent) {
    const rows = [];
    // The zones the off-board options are in. One overlay can show one of
    // them, so it opens only when there is one: it used to open the first
    // option's owner's graveyard, so a target in the opponent's was offered
    // under a panel titled "You: graveyard" (#690).
    const zones = new Map();
    // A stack entry behind the band's "+N" chip is not drawn either: it gets
    // a row, so it can be answered whichever overlay opens (#991's review).
    const shown = stackChipsShown(state.view.stack.length);
    const hiddenKeys = new Set(state.view.stack.map((it, i) => stackChipKey(it, i)).filter((_, i) => i >= shown));
    // So is a hand card behind the hand row's "+N" slot (#994).
    const hand = state.view.your_hand;
    const hiddenHand = new Set(hand.slice(handCardsShown(hand.length)).map(c => `o${c.object_id}`));
    for (const [key, t] of ui.options ?? []) {
        const id = objectOfKey(key);
        const e = id === null ? null : state.index.get(id);
        if (key[0] === "p" || (e && ON_BOARD.has(e.zone) && !hiddenKeys.has(key) && !hiddenHand.has(key)))
            continue;
        // A copy lent an offered card's answer is one more place to click it,
        // not one more answer: seventeen Forests in a search were one row.
        if (lent?.has(key))
            continue;
        if (e && (e.zone === "graveyard" || e.zone === "exile") && e.owner !== null)
            zones.set(`${e.zone}:${e.owner}`, { zone: e.zone, pid: e.owner });
        // Your library's cards are drawn by the `d` overlay, so an option there
        // opens it as one in a graveyard opens that (#994's review).
        else if (e && e.zone === "library" && state.view.your_library_cards.some(c => c.object_id === id))
            zones.set("library", { zone: "library", pid: state.view.you });
        const label = id === null ? targetLabel(state, t) : nameWithZone(state, id);
        rows.push({ label, run: () => run(key), key, cardName: e ? e.obj.name : null });
    }
    // Opened at the page that holds the first option there: a zone overlay
    // shows 50 cards a page, and the 51st card's option was on a page the
    // person was not shown (#994's review).
    const pageOf = (cards) => {
        const i = cards.findIndex(c => ui.options?.has(`o${c.object_id}`) && !lent?.has(`o${c.object_id}`));
        return i < 0 ? 0 : Math.floor(i / ZONE_OVERLAY_PAGE);
    };
    if (zones.size === 1) {
        const z = [...zones.values()][0];
        const cards = z.zone === "graveyard" ? (state.view.graveyards.find(([p]) => p === z.pid)?.[1] ?? [])
            : z.zone === "library" ? state.view.your_library_cards
                : state.view.exile.filter(c => c.owner === z.pid);
        state.overlay = { ...z, page: pageOf(cards) };
    }
    // An option behind the band's "+N" chip is not clickable where the band
    // draws: the stack is opened for it, as a graveyard is (#991's review).
    else if (zones.size === 0 && [...hiddenKeys].some(k => ui.options?.has(k))) {
        const i = state.view.stack.findIndex((it, j) => ui.options?.has(stackChipKey(it, j)));
        state.overlay = { zone: "stack", pid: state.view.you, page: i < 0 ? 0 : Math.floor(i / ZONE_OVERLAY_PAGE) };
    }
    else if (zones.size === 0 && [...hiddenHand].some(k => ui.options?.has(k)))
        state.overlay = { zone: "hand", pid: state.view.you, page: pageOf(hand) };
    return rows;
}
/**
 * Decide how the pending decision is answered. Sets `state.ui`.
 * `send(action)` answers; `state.notice` shows text in the panel.
 */
/**
 * The widget for the decision in hand, with a way to concede on it.
 *
 * A person may concede at any time (CR 104.3a), and the engine accepts it at
 * every decision. The button used to exist only on the priority menu, so the
 * mulligan, both combat declarations and every mid-resolution question had
 * no way to end the game but to answer them first (#676). Every widget gets
 * it here, once; "No" comes back through this function and restores the
 * question as it was.
 */
export function beginDecision(state, send) {
    const ui = beginDecisionWidget(state, send);
    if (!ui.buttons.some(b => b.label === "Concede"))
        ui.buttons.push(concedeButton(state, send));
    return ui;
}
function concedeButton(state, send) {
    return { label: "Concede", run: () => {
            const back = () => { beginDecision(state, send); };
            const ui = beginList(state, newUi("list", "Concede the game?"), [{ label: "Yes, concede", run: () => send("Concede") }, { label: "No", run: back }], "Concede the game?", send, false, true);
            // Escape and right-click say No, as they back out of everything else (#802).
            ui.onCancel = back;
        } };
}
/**
 * What a person can do while the other player decides: concede, "at any
 * time" (CR 104.3a), and not only at the next question of their own. Asked
 * twice, as at a question, and "No" is drawn where "Concede" was, so a
 * double-click does not concede.
 */
export function waitingButtons(state, concede) {
    if (state.conceding === "said")
        return [];
    if (state.conceding === "asked")
        return [
            { label: "Yes, concede", run: () => { state.conceding = "said"; concede(); } },
            { label: "No", run: () => { state.conceding = null; } },
        ];
    return [{ label: "Concede", run: () => { state.conceding = "asked"; } }];
}
/**
 * The heading for a priority the engine sent with no context: the pass the
 * loop shows a watching seat (`LegalActions::observed_pass`), which is what
 * `s` stops at. Worded as the engine words the priorities it does head
 * (`legal_actions`' context), so a stop with a spell on the stack says what
 * it is a stop over, and every other one names the step (#974).
 */
export function priorityHeading(view) {
    if (!view)
        return "";
    const top = view.stack[view.stack.length - 1];
    if (top)
        return `RESPOND TO ${top.controller === view.you ? "your" : `p${top.controller}'s`} ${top.name}`;
    const names = {
        PrecombatMain: "MAIN PHASE 1", PostcombatMain: "MAIN PHASE 2", BeginCombat: "BEGIN COMBAT",
        EndCombat: "END COMBAT", Upkeep: "UPKEEP", EndStep: "END STEP", Draw: "DRAW",
        DeclareAttackers: "AFTER ATTACKERS DECLARED", DeclareBlockers: "AFTER BLOCKERS DECLARED",
        CombatDamage: view.first_strike_damage_step ? "FIRST-STRIKE COMBAT DAMAGE" : "COMBAT DAMAGE",
        Untap: "UNTAP", Cleanup: "CLEANUP",
    };
    const step = names[view.step] ?? view.step;
    return view.active_player === view.you ? step : `OPPONENT'S TURN: ${step}`;
}
function beginDecisionWidget(state, send) {
    const d = state.decision;
    if (!d)
        throw new Error("no decision to begin");
    const legal = d.legal;
    const actions = legal.actions || [];
    // A priority with no context is the loop's pass shown to a watching seat;
    // a resolution menu without one keeps the empty title it always had.
    const ui = newUi("menu", legal.context || (actions.includes("PassPriority") ? priorityHeading(state.view) : ""));
    state.ui = ui;
    state.selected = null;
    // Combat, asked as its own prompt.
    if (d.combat) {
        if ("ChooseAttackers" in d.combat)
            return beginAttackers(state, d.combat.ChooseAttackers, send);
        if ("ChooseBlockers" in d.combat)
            return beginBlockers(state, d.combat.ChooseBlockers, send);
    }
    // A set of cards out of a list: mulligan bottoming, cleanup discard.
    if (legal.set_prompt) {
        const sp = legal.set_prompt;
        const answer = (cards) => sp.kind === "BottomAfterMulligan" ? { BottomCards: { cards } } : { DiscardCards: { cards } };
        return beginMark(state, ui, {
            title: legal.context || (sp.kind === "BottomAfterMulligan" ? "Put cards on the bottom" : "Discard to hand size"),
            options: sp.options, min: sp.min, max: sp.max,
            onConfirm: (chosen) => send(answer(chosen)),
        });
    }
    // A mid-resolution prompt.
    if (legal.resolution_prompt)
        return aboutSource(state, beginResolution(state, ui, legal, actions, send), legal.context);
    // Every action is a resolution answer with no prompt record (a library
    // search offered as ChosenCard rows, for one): rows or board picks.
    return beginOther(state, ui, legal, actions, send);
}
/**
 * The permanent a prompt's `[source 2/2, #12]` tag names (`cards_flow::
 * source_tag`), or null. The engine adds the tag only where the card's name
 * cannot say which permanent a prompt is about — the player controls two of
 * that name (#362) — and the trigger-ordering rows carry it per row (#116).
 * The page strips ids from what it prints (#694), which turned two tagged
 * prompts into the same words, so it reads the id here instead and points at
 * the permanent (#786).
 */
export function sourceOfTag(s) {
    const m = s ? /\[source [^\]]*#(\d+)\]/.exec(s) : null;
    return m ? Number(m[1]) : null;
}
/** Which of two same-named permanents a prompt is about, where its context
 * says so. */
function aboutSource(state, ui, context) {
    return about(state, ui, sourceOfTag(context));
}
/** The permanent a prompt is about: shown in the inspector and outlined on
 * a board the prompt leaves undimmed. */
function about(state, ui, id) {
    const e = id === null ? undefined : state.index.get(id);
    if (id === null || !e)
        return ui;
    state.selected = id;
    ui.source = `o${id}`;
    ui.keepBoard = true;
    const pt = "effective_power" in e.obj && e.obj.effective_power !== null ? ` (${e.obj.effective_power}/${e.obj.effective_toughness})` : "";
    ui.hint = `About the ${e.obj.name}${pt} outlined on the board. ${ui.hint}`.trim();
    return ui;
}
function beginResolution(state, ui, legal, actions, send) {
    const kind = tag(legal.resolution_prompt);
    const rp = legal.resolution_prompt[kind];
    const desc = withoutIds(rp.description || legal.context || kind);
    const ids = (rp.options ?? []);
    switch (kind) {
        case "ChooseXFunding": return beginNumber(state, ui, rp.options, desc, send);
        case "AssignCombatDamage": return beginDamageAmount(state, ui, rp, desc, send);
        case "ChooseExileFromGraveyard":
            return beginMark(state, ui, { title: desc, options: ids, min: rp.min ?? 0, max: rp.max ?? ids.length,
                onConfirm: (chosen) => send(resolve({ ChosenExileSet: chosen })),
                onCancel: () => send(resolve("CancelCast")), cancelLabel: "Cancel cast" });
        case "ChooseObjectSet": {
            // The creatures an activation's cost taps (#670) are a cost still
            // being assembled: nothing is paid, so it can be backed out of. An
            // effect resolving cannot.
            const isCost = typeof rp.effect === "object" && rp.effect !== null && "PayActivationTaps" in rp.effect;
            return beginMark(state, ui, { title: desc, options: ids, min: rp.min ?? 0, max: rp.max ?? ids.length,
                onConfirm: (chosen) => send(resolve({ ChosenObjectSet: chosen })),
                ...(isCost ? { onCancel: () => send(resolve("CancelCast")), cancelLabel: "Cancel activation" } : {}) });
        }
        case "ChooseTargetSet": {
            const targets = (rp.options ?? []);
            return beginMark(state, ui, { title: desc, options: targets, min: rp.min ?? 0, max: rp.max ?? targets.length,
                onConfirm: (chosen) => send(resolve({ ChosenTargetSet: chosen })),
                onCancel: () => send(resolve("CancelCast")), cancelLabel: "Cancel cast" });
        }
        case "DividePermanentsIntoPiles": {
            const perms = rp.permanents ?? [];
            return beginMark(state, ui, { title: desc + " (mark pile A)", options: perms, min: 0, max: perms.length,
                onConfirm: (chosen) => send(resolve({ ChosenSubset: chosen })) });
        }
        case "ChooseTriggerOrder":
            return beginOrder(state, ui, rp, desc, send);
        case "ChooseTarget":
        case "ChooseCardFromHand":
        case "ChooseFromLibrary":
            return beginPickFromActions(state, ui, actions, desc, send, true);
        // The looked-at cards are a few of the library's: a copy further down
        // was never looked at, and is lent nothing (#1004's review). The engine
        // offers one of each card among them, and the prompt carries all of
        // them: a second looked-at Forest is the same answer as the first.
        case "ChooseFromLookedAt":
            return beginPickFromActions(state, ui, actions, desc, send, false, rp.looked_at ?? []);
        case "ChooseCardName": {
            // Every nonland name in the pool, most of them cards in no zone: each
            // row names its card, which the view carries for this question, so
            // hovering one shows what it is (#846).
            const list = beginList(state, ui, actions.map(a => ({ label: describeAction(state, a), run: () => send(a), cardName: chosenName(a) })), desc, send, true);
            list.hint = "Type to filter. Hover a name to read the card; click it to choose.";
            return list;
        }
        default:
            // PayOrNot, YesNo, ChooseCardType, ChooseDamageEffect, ChoosePile,
            // and anything newer: the offered actions as rows.
            return beginList(state, ui, actions, desc, send, false);
    }
}
function beginOther(state, ui, legal, actions, send) {
    if (actions.length > 0 && actions.every(a => isObj(a) && "ResolveChoice" in a)) {
        return beginPickFromActions(state, ui, actions, legal.context || "Choose", send);
    }
    // The opening hand: the list sits beside the hand it is about.
    if (actions.some(a => a === "MulliganKeep" || a === "MulliganMull")) {
        return beginList(state, ui, actions, legal.context || "Keep or mulligan?", send, false, true);
    }
    return beginMenu(state, ui, actions, legal, send);
}
// ------------------------------------------------------------------- menu
/** The ordinary priority menu: verbs hang off the cards they belong to. */
function beginMenu(state, ui, actions, legal, send) {
    ui.mode = "menu";
    const verbs = new Map();
    ui.verbs = verbs;
    const add = (id, label, run) => {
        if (!verbs.has(id))
            verbs.set(id, []);
        verbs.get(id).push({ label, run });
    };
    const hasPass = actions.includes("PassPriority");
    // The engine offers one "Tap Forest" for five untapped Forests (the CLI's
    // menu and the LLM's schema want one row per card) and lists the other
    // four in `mana_ability_copies`, which it accepts like the offer. Each
    // copy taps itself, so a Forest drawn apart from the offered one is not a
    // verb-less stack, and a tapped Forest — never in the list — offers
    // nothing (#1003).
    for (const a of [...actions, ...(legal.mana_ability_copies || [])]) {
        if (!isObj(a))
            continue;
        if ("PlayLand" in a)
            add(a.PlayLand.object_id, "Play land", () => send(a));
        else if ("ActivateManaAbility" in a)
            add(a.ActivateManaAbility.object_id, describeAction(state, a).split(": ")[1] || "Tap for mana", () => send(a));
        else if ("ActivateLoyaltyAbility" in a)
            add(a.ActivateLoyaltyAbility.object_id, describeAction(state, a).split(": ").slice(1).join(": "), () => send(a));
        else if ("CastSpell" in a || "ActivateAbility" in a) { /* collapsed below */ }
        else
            add(-1, describeAction(state, a), () => send(a));
    }
    for (const cs of legal.castable_spells || []) {
        const verb = cs.is_flashback ? "Flashback" : cs.from_graveyard ? "Cast from graveyard" : "Cast";
        const notes = [costNote(cs), cs.additional_cost_label || ""].filter(n => n);
        // The plan in its own parentheses, which `clipKeepingTail` keeps whole.
        const tap = tapNote(state, cs.tap_plan);
        const extra = (notes.length ? ` (${notes.join(", ")})` : "") + (tap ? ` (${tap})` : "");
        const forced = forcedTargets(cs.target_spec);
        const named = forced.length ? ` → ${forced.map(t => forcedTargetLabel(state, t)).join(", ")}` : "";
        const sac = cs.sacrifice_options.length === 1 ? `, sacrificing ${nameOf(state, cs.sacrifice_options[0])}` : "";
        add(cs.object_id, `${verb}${extra}${named}${sac}`, () => castFlow(state, cs, send));
    }
    for (const ab of legal.activatable_abilities || []) {
        const { targets, sacrifices } = abilitySlots(ab);
        const named = targets.length === 1 && targets[0].length ? ` → ${targets[0].map(t => forcedTargetLabel(state, t)).join(", ")}` : "";
        const sac = sacrifices.length === 1 && sacrifices[0] !== null && sacrifices[0] !== ab.object_id
            ? `, sacrificing ${nameOf(state, sacrifices[0])}` : "";
        const tap = tapNote(state, ab.tap_plan);
        add(ab.object_id, `${ab.description || ab.name || "Activate"}${tap ? ` (${tap})` : ""}${named}${sac}`, () => abilityFlow(state, ab, send));
    }
    // Rows that hang off nothing (a stray ResolveChoice) get the panel.
    ui.looseRows = verbs.get(-1) || [];
    verbs.delete(-1);
    // The engine offers one PlayLand per land *name* — with three Forests in
    // hand `legal.actions` names one object id — and the CLI's menu and the
    // LLM's schema want exactly that. This page hangs verbs off cards, so the
    // other two Forests drew with no marker and answered no click, which to
    // a person reads as "one of your Forests is playable and the others are
    // not" (issue #572, G13). Two cards of one name in one hand are the same
    // card to the rules, so a copy with nothing of its own borrows what its
    // namesake was offered: any Forest plays a Forest.
    //
    // The graveyard has the same shape: identical untargeted flashbacks are
    // one offer for every copy (`castable_spells` names one of three Think
    // Twice), so the other two answered no click in the `g` overlay (#968).
    // Copies borrow within their own zone only — a Think Twice in hand does
    // not flash back.
    const ownGraveyard = (state.view.graveyards || []).find(([pid]) => pid === state.view.you)?.[1] || [];
    for (const zone of [state.view.your_hand || [], ownGraveyard]) {
        for (const card of zone) {
            if (verbs.has(card.object_id))
                continue;
            const twin = zone.find(c => c.object_id !== card.object_id && c.name === card.name && verbs.has(c.object_id));
            if (twin)
                verbs.set(card.object_id, verbs.get(twin.object_id));
        }
    }
    ui.hint = hasPass ? "Click a card for what it can do. Enter passes." : "Choose an action.";
    if (hasPass)
        ui.buttons.push({ label: "Pass", primary: true, run: () => send("PassPriority") });
    if (actions.includes("Concede"))
        ui.buttons.push(concedeButton(state, send));
    ui.canPass = hasPass;
    return ui;
}
function forcedTargets(spec) {
    if (typeof spec === "object" && "SingleTarget" in spec && spec.SingleTarget.length === 1)
        return spec.SingleTarget;
    return [];
}
function abilitySlots(ab) {
    const targets = [];
    const sacrifices = [];
    const seenT = new Set();
    const seenS = new Set();
    for (const o of ab.option_combos || []) {
        const tk = JSON.stringify(o.targets);
        if (!seenT.has(tk)) {
            seenT.add(tk);
            targets.push(o.targets);
        }
        const sk = JSON.stringify(o.sacrifice);
        if (!seenS.has(sk)) {
            seenS.add(sk);
            sacrifices.push(o.sacrifice);
        }
    }
    return { targets, sacrifices };
}
/** Cast a spell: pick the targets and the sacrifice it still needs. */
function castFlow(state, cs, send) {
    const finish = (targets, sacrifice) => send({ CastSpell: {
            object_id: cs.object_id, targets, sacrifice, exile_count: null, exile_ids: [],
            alternative_cost: cs.alternative_cost, tap_plan: cs.tap_plan,
        } });
    const back = () => { beginDecision(state, send); };
    const withSacrifice = (targets) => {
        if (cs.sacrifice_options.length === 0)
            return finish(targets, null);
        if (cs.sacrifice_options.length === 1)
            return finish(targets, cs.sacrifice_options[0]);
        beginPick(state, { title: `${cs.name}: choose a creature to sacrifice`, options: cs.sacrifice_options,
            onPick: (_key, id) => finish(targets, id), onCancel: back });
    };
    const spec = cs.target_spec;
    if (spec === "NoTargets" || spec === "ChosenAtCast")
        return withSacrifice([]);
    if ("SingleTarget" in spec) {
        if (spec.SingleTarget.length === 1)
            return withSacrifice(spec.SingleTarget);
        beginPick(state, { title: `${cs.name}: choose a target`, options: spec.SingleTarget,
            onPick: (_key, t) => withSacrifice([t]), onCancel: back });
        return;
    }
    if ("TwoTargets" in spec) {
        beginPick(state, { title: `${cs.name}: choose the first target`, options: spec.TwoTargets.first,
            onPick: (_key, t) => withSacrifice([t]), onCancel: back });
        return;
    }
    withSacrifice([]);
}
function abilityFlow(state, ab, send) {
    const back = () => { beginDecision(state, send); };
    const finish = (targets, sacrifice) => send({ ActivateAbility: {
            object_id: ab.object_id, ability_index: ab.ability_index, targets, tap_plan: ab.tap_plan,
            sacrifice, x_value: null, source_card_id: ab.source_card_id,
        } });
    const { targets } = abilitySlots(ab);
    const withSacrifice = (chosen) => {
        const sacs = [];
        const seen = new Set();
        for (const o of ab.option_combos || []) {
            if (JSON.stringify(o.targets) !== JSON.stringify(chosen))
                continue;
            const k = JSON.stringify(o.sacrifice);
            if (!seen.has(k)) {
                seen.add(k);
                sacs.push(o.sacrifice);
            }
        }
        if (sacs.length <= 1)
            return finish(chosen, sacs.length ? sacs[0] : null);
        beginPick(state, { title: `${ab.name}: choose a creature to sacrifice`, options: sacs.filter((s) => s !== null),
            onPick: (_key, id) => finish(chosen, id), onCancel: back });
    };
    if (targets.length === 0)
        return withSacrifice([]);
    if (targets.length === 1)
        return withSacrifice(targets[0]);
    const firsts = targets.map(t => t[0]).filter(Boolean);
    beginPick(state, { title: `${ab.name}: choose a target`, options: firsts,
        onPick: (key, t) => withSacrifice(targets.find(x => targetKey(x[0]) === key) || [t]), onCancel: back });
}
/** Pick one thing on the board. `options` are targets or object ids. */
export function beginPick(state, { title, options, onPick, onCancel, declineLabel, onDecline, lent }) {
    const ui = newUi("pick", title);
    ui.hint = "Click a highlighted card or player.";
    withOptions(ui, options);
    ui.onPick = (key) => onPick(key, ui.options.get(key));
    if (onDecline)
        ui.buttons.push({ label: declineLabel || "Decline", run: onDecline });
    if (onCancel)
        ui.buttons.push({ label: "Cancel", run: onCancel });
    ui.onCancel = onCancel;
    ui.rows = offBoardRows(state, ui, (key) => ui.onPick(key), lent);
    state.ui = ui;
    state.selected = null;
    return ui;
}
/**
 * Why a confirmed selection was refused, in the terms the screen asked in.
 *
 * The same three sentences `CliPlayer::set_count_error` gives, because it
 * is the same prompt asked on another surface.
 */
function markCountError(have, min, max) {
    const card = (n) => (n === 1 ? "card" : "cards");
    if (min === max)
        return `${have} marked — mark exactly ${min} ${card(min)}`;
    if (min === 0)
        return `${have} marked — mark at most ${max} ${card(max)}`;
    return `${have} marked — mark between ${min} and ${max} cards`;
}
/** What the screen says when the idle key would commit an empty answer. */
const NOTHING_MARKED = "nothing marked — mark what you want, or press Confirm none";
/** Mark between min and max of the options, then confirm. */
function beginMark(state, ui, { title, options, min, max, onConfirm, onCancel, cancelLabel }) {
    ui.mode = "mark";
    ui.title = withoutIds(title);
    withOptions(ui, options);
    ui.min = min;
    ui.max = max;
    ui.marked = [];
    ui.hint = min === max ? `Mark ${min}.` : `Mark ${min} to ${max}.`;
    // Whether the player has touched the selection at all. Where an empty
    // answer is legal — Harvest Pyre exiling nothing, "up to N" targets — the
    // idle key would otherwise COMMIT it, and Enter *is* the idle key here:
    // in menu mode it passes priority, which a player presses dozens of times
    // a turn. Issue #262 settled this for the CLI's set screen — "the safe
    // key must not be an answer" — and this is the fourth surface of that
    // same prompt (issues #520, #524).
    //
    // Nothing to mark is not that case: there is nothing else the player
    // could say, so refusing would be a dead end rather than a guard. That is
    // the same carve-out `pick_set` makes for a forced set.
    let touched = options.length === 0;
    ui.toggle = (key) => {
        touched = true;
        const i = ui.marked.indexOf(key);
        if (i >= 0)
            ui.marked.splice(i, 1);
        else if (ui.marked.length < max)
            ui.marked.push(key);
    };
    const canConfirm = () => ui.marked.length >= min && ui.marked.length <= max;
    ui.canConfirm = canConfirm;
    // Refusing out loud, both ways round. This used to be a guarded no-op
    // with no else: below the minimum the keyboard got the identical frame
    // back and no reason, which stopped a game dead at DISCARD 1 CARD for 24
    // presses (issue #524a, #518). `beginBlockers` in this same file already
    // refuses out loud, and so does the CLI's set screen.
    ui.onConfirm = () => {
        if (!canConfirm()) {
            state.notice = markCountError(ui.marked.length, min, max);
            return;
        }
        if (ui.marked.length === 0 && !touched) {
            state.notice = NOTHING_MARKED;
            return;
        }
        onConfirm(ui.marked.map(k => ui.options.get(k)));
    };
    ui.buttons.push({ label: "Confirm", primary: true, run: ui.onConfirm, enabled: canConfirm });
    // The page's `n`: the deliberate empty answer, kept reachable now that
    // the idle key no longer means it. A button saying what it does is the
    // considered act pressing Enter out of habit is not.
    if (min === 0 && options.length > 0) {
        ui.buttons.push({ label: "Confirm none", run: () => { ui.marked = []; onConfirm([]); } });
    }
    if (onCancel) {
        ui.buttons.push({ label: cancelLabel || "Cancel", run: onCancel });
        ui.onCancel = onCancel;
    }
    ui.rows = offBoardRows(state, ui, (key) => ui.toggle(key));
    state.ui = ui;
    return ui;
}
/** Actions that are each one choice of a card or target: pick on the board. */
/** The other copies, in your hand, of the card `id` is, if `id` is in your hand. */
export function copiesInHand(state, id) {
    return copiesAmong(state.view.your_hand || [], id);
}
/** The other copies of `id`'s card in the zone the engine collapses copies
 *  in: your hand (#739) and your library as the `d` overlay shows it,
 *  where every search offers one copy of each card (`one_of_each_card`,
 *  #1004). A copy elsewhere — a graveyard, the battlefield — is not the
 *  same answer to the rules, so none is lent there. */
export function copiesInZone(state, id) {
    const hand = copiesInHand(state, id);
    return hand.length ? hand : copiesAmong(state.view.your_library_cards || [], id);
}
function copiesAmong(cards, id) {
    const card = cards.find(c => c.object_id === id);
    if (!card)
        return [];
    return cards.filter(c => c.card_id === card.card_id && c.object_id !== id).map(c => c.object_id);
}
/** `lendLibrary`: the question's offers stand for every copy of their card
 *  in your library, as a search's do (`one_of_each_card`). `lookedAt`: they
 *  stand for every copy among these library cards only (#1004). */
function beginPickFromActions(state, ui, actions, title, send, lendLibrary = false, lookedAt = null) {
    const options = [];
    const byKey = new Map();
    let decline = null;
    const rows = [];
    const lent = new Set();
    for (const a of actions) {
        const c = isObj(a) && "ResolveChoice" in a ? a.ResolveChoice.choice : null;
        if (!c || typeof c === "string") {
            rows.push({ label: describeAction(state, a), run: () => send(a) });
            continue;
        }
        if ("ChosenTarget" in c) {
            if (c.ChosenTarget === null) {
                decline = a;
                continue;
            }
            const k = targetKey(c.ChosenTarget);
            if (k) {
                options.push(c.ChosenTarget);
                byKey.set(k, a);
            }
            // A library search offers one copy of each card (#1004), as a hand
            // choice does: any copy in the library overlay is the same answer.
            const t = c.ChosenTarget;
            if (typeof t === "object" && "Object" in t) {
                for (const id of lendLibrary ? copiesAmong(state.view.your_library_cards || [], t.Object) : []) {
                    if (!byKey.has(`o${id}`)) {
                        options.push({ Object: id });
                        byKey.set(`o${id}`, a);
                        lent.add(`o${id}`);
                    }
                }
            }
        }
        else if ("ChosenCard" in c) {
            options.push(c.ChosenCard);
            byKey.set(`o${c.ChosenCard}`, a);
            // The engine offers one copy of each card in a hand (#739) and in a
            // library search (#1004): a click on any other copy of it is the same
            // answer, or four of five Scholars in the hand would not respond.
            const copies = lookedAt
                ? copiesAmong((state.view.your_library_cards || []).filter(x => lookedAt.includes(x.object_id)), c.ChosenCard)
                : lendLibrary ? copiesInZone(state, c.ChosenCard) : copiesInHand(state, c.ChosenCard);
            for (const id of copies) {
                if (!byKey.has(`o${id}`)) {
                    options.push(id);
                    byKey.set(`o${id}`, a);
                    lent.add(`o${id}`);
                }
            }
        }
        else {
            rows.push({ label: describeAction(state, a), run: () => send(a) });
        }
    }
    if (options.length === 0)
        return beginList(state, ui, actions, title, send, false);
    const declined = decline;
    // An offer the engine named later can also be a copy lent earlier: it
    // is an answer of its own, with its own row.
    for (const a of actions) {
        const c = isObj(a) && "ResolveChoice" in a ? a.ResolveChoice.choice : null;
        if (c && typeof c === "object" && "ChosenCard" in c)
            lent.delete(`o${c.ChosenCard}`);
        if (c && typeof c === "object" && "ChosenTarget" in c && c.ChosenTarget && typeof c.ChosenTarget === "object" && "Object" in c.ChosenTarget)
            lent.delete(`o${c.ChosenTarget.Object}`);
    }
    const pick = beginPick(state, { title, options, onPick: (key) => send(byKey.get(key)),
        onDecline: declined ? () => send(declined) : null, lent });
    pick.rows.push(...rows);
    return pick;
}
// ------------------------------------------------------------- list / order
function isRow(r) { return typeof r === "object" && "label" in r && "run" in r; }
/** A modal list of rows. Rows are actions or {label, run}. */
export function beginList(state, ui, rows, title, send, filter, keepBoard = false) {
    ui.mode = "list";
    ui.title = withoutIds(title);
    ui.rows = rows.map(r => isRow(r) ? r : { label: describeAction(state, r), run: () => send(r) });
    ui.filter = filter || ui.rows.length > 14;
    ui.query = "";
    ui.scroll = 0;
    ui.hint = ui.filter ? "Type to filter, click a row." : "Click a row.";
    ui.keepBoard = keepBoard;
    state.ui = ui;
    return ui;
}
/**
 * The rows of the ordering screen: each trigger in the engine's words, with
 * the ids out, and the object a hover on it shows.
 *
 * That is its source, from its `[source …, #id]` tag: two Thraben Sentries'
 * rows strip to the same words, and hovering one shows which (#786). Of two
 * triggers of one source it is what each is about, the one object of the
 * row, or of what set it off (`details`), that the rows reading the same do
 * not name: a Rakish Heir's rows for two Vampires of one name were the same
 * words with the same key, and the player orders the counters (CR 603.3b).
 * Where no zone the page draws holds that object, its id stays in the row,
 * and where two rows are one still, two Heirs' for one Vampire, their
 * source's does.
 */
export function orderRows(options, details, drawn) {
    const words = options.map(withoutIds);
    const ids = options.map((label, i) => [...`${label} ${details[i]?.cause ?? ""}`.matchAll(/#(\d+)/g)].map(m => Number(m[1])));
    const rows = options.map((label, i) => {
        const src = sourceOfTag(label);
        const alike = options.map((_, j) => j).filter(j => j !== i && words[j] === words[i] && sourceOfTag(options[j]) === src);
        const about = alike.length === 0 ? undefined : ids[i].find(id => id !== src && alike.every(j => !ids[j].includes(id)));
        if (about === undefined)
            return { label: words[i], i, key: src === null ? undefined : `o${src}` };
        return { label: drawn(about) ? words[i] : `${words[i]} (#${about})`, i, key: `o${about}` };
    });
    return rows.map((r, i) => {
        const src = sourceOfTag(options[i]);
        const twin = rows.some((o, j) => j !== i && o.label === r.label && o.key === r.key && sourceOfTag(options[j]) !== src);
        return twin ? { ...r, label: `${r.label} (#${src})` } : r;
    });
}
function beginOrder(state, ui, rp, title, send) {
    ui.mode = "order";
    ui.title = withoutIds(title);
    const order = orderRows((rp.options ?? []), (rp.details ?? []), id => state.index.has(id));
    ui.order = order;
    ui.hint = "First listed goes first. Use ▲ ▼ to reorder, then confirm.";
    ui.move = (pos, dir) => {
        const j = pos + dir;
        if (j < 0 || j >= order.length)
            return;
        [order[pos], order[j]] = [order[j], order[pos]];
    };
    // Enter answers here too. The order widget had a Confirm button and no
    // `ui.onConfirm`, so the key `main.ts` routes into that field did nothing
    // at all on this prompt — the one widget where every arrangement is a
    // legal answer and there is nothing to refuse (issue #518).
    ui.canConfirm = () => true;
    ui.onConfirm = () => send(resolve({ ChosenOrder: order.map(o => o.i) }));
    ui.buttons.push({ label: "Confirm", primary: true, run: ui.onConfirm });
    state.ui = ui;
    return ui;
}
/** A typed token as a refusal may echo it: control characters out, clipped.
 *  The terminal's `quote_input` (#282, #283) — a 400-column paste in a
 *  notice is a notice nobody can read. */
function clipToken(typed) {
    const shown = [...typed].map(c => (c < " " || c === "\u007f" ? "\u00b7" : c)).join("");
    return shown.length <= 40 ? shown : shown.slice(0, 40) + "\u2026";
}
// ------------------------------------------------------- X funding, exactly
// The page's copy of `mtg-engine/src/funding.rs`. It is a copy because the
// page builds the `Action` itself — the seat sends `LegalActions` as it is
// and reads one `Action` back — so a change to the allocator has to be made
// here too, and `mtg-gui/tests/x-funding-cases.json` is the fixture that
// fails when only one side of it moves (#404 and #561 are what happens when
// a second request path misses a fix).
/** Tap sums groups `i..` can produce exactly: `rows[i][s]`, bounded at
 *  `limit`. Per residue class, so a group of 4,000 lands is O(limit). */
export function tapReachability(groups, limit) {
    const width = limit + 1;
    const rows = new Array(groups.length + 1);
    const last = new Array(width).fill(false);
    last[0] = true;
    rows[groups.length] = last;
    for (let i = groups.length - 1; i >= 0; i--) {
        const prev = rows[i + 1];
        const q = groups[i].mana_per_tap;
        if (!q) {
            rows[i] = prev.slice();
            continue;
        }
        const maxTaps = groups[i].source_ids.length;
        const next = new Array(width).fill(false);
        for (let r = 0; r < Math.min(q, width); r++) {
            // Steps of `q` back to the nearest reachable sum; the nearest is the
            // criterion, since everything behind it is further still.
            let tapsBack = -1;
            for (let s = r; s < width; s += q) {
                tapsBack = prev[s] ? 0 : (tapsBack < 0 ? -1 : tapsBack + 1);
                if (tapsBack >= 0 && tapsBack <= maxTaps)
                    next[s] = true;
            }
        }
        rows[i] = next;
    }
    return rows;
}
const manaForX = (opts, x) => Math.max(0, x - (opts.x_discount || 0));
const poolTotal = (opts) => Object.values(opts.pool || {}).reduce((a, n) => a + (n || 0), 0);
/** Every X the player may announce that some allocation funds exactly.
 *  Not `0..=max_x + x_discount`: a lone Sol Ring pays 0 and 2, and nothing
 *  between (#595). Always contains 0. */
export function fundableXValues(opts) {
    const maxX = (opts.max_x || 0) + (opts.x_discount || 0);
    const reachable = tapReachability(opts.groups || [], opts.max_x || 0)[0];
    const pool = poolTotal(opts);
    const largestAtOrBelow = new Array(reachable.length).fill(-1);
    let best = -1;
    for (let s = 0; s < reachable.length; s++) {
        if (reachable[s])
            best = s;
        largestAtOrBelow[s] = best;
    }
    const out = [];
    for (let x = 0; x <= maxX; x++) {
        const mana = manaForX(opts, x);
        const s = mana < largestAtOrBelow.length ? largestAtOrBelow[mana] : -1;
        if (s >= 0 && mana - s <= pool)
            out.push(x);
    }
    return out;
}
/** The response that announces `x` and funds it, and what could not be
 *  funded; one that falls short announces no X in particular.
 *  Exact whenever the board can pay it — the page used to take whole
 *  activations greedily in category order, so one Mountain and one Sol Ring
 *  funded 1 for a player who typed 2 and left the Sol Ring untapped
 *  (#593) — with the pool drained before taps and lands before rocks before
 *  dorks as the tie-break among the exact allocations. */
export function allocateForX(opts, x) {
    const response = { pool: {}, taps: {} };
    const target = manaForX(opts, x);
    const groups = opts.groups || [];
    const rows = tapReachability(groups, target);
    const reachable = rows[0];
    const pool = poolTotal(opts);
    const floor = Math.max(0, target - pool);
    let tapSum = -1;
    for (let s = floor; s <= target; s++)
        if (reachable[s]) {
            tapSum = s;
            break;
        }
    if (tapSum < 0) {
        // Nothing in the window: spend the whole pool behind the largest tap
        // sum there is and report the rest.
        tapSum = 0;
        for (let s = floor - 1; s >= 0; s--)
            if (reachable[s]) {
                tapSum = s;
                break;
            }
    }
    let remaining = target - tapSum;
    // In the engine's `pool_order` when it sent one — mana another cost needs
    // is spent last — otherwise largest buckets first, as funding.rs does.
    const poolSorted = Object.entries(opts.pool || {})
        .filter(([, n]) => (n || 0) > 0)
        .sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
    const order = opts.pool_order || [];
    if (order.length > 0) {
        const rank = (mt) => { const i = order.indexOf(mt); return i < 0 ? order.length : i; };
        poolSorted.sort((a, b) => rank(a[0]) - rank(b[0]));
    }
    // What the hand keeps back (`pool_keep`) is spent only once nothing
    // spare is left: a pass over what is spare, then a pass over the rest,
    // as the engine's proved `pay_around` does. Without `pool_keep` the first
    // pass takes everything and the second has nothing to do.
    const keep = opts.pool_keep || {};
    for (const spareOnly of [true, false]) {
        for (const [mt, avail] of poolSorted) {
            if (remaining === 0)
                break;
            const taken = response.pool[mt] || 0;
            const floor = spareOnly ? (keep[mt] || 0) : 0;
            const take = Math.min(Math.max(0, avail - taken - floor), remaining);
            if (take > 0) {
                response.pool[mt] = taken + take;
                remaining -= take;
            }
        }
    }
    let left = tapSum;
    for (let i = 0; i < groups.length; i++) {
        if (left === 0)
            break;
        const g = groups[i];
        if (!g.mana_per_tap)
            continue;
        const ceiling = Math.min(Math.floor(left / g.mana_per_tap), g.source_ids.length);
        let taps = 0;
        for (let t = ceiling; t >= 0; t--) {
            if (rows[i + 1][left - t * g.mana_per_tap]) {
                taps = t;
                break;
            }
        }
        if (taps > 0) {
            const amount = taps * g.mana_per_tap;
            response.taps[g.name] = amount;
            left -= amount;
        }
    }
    if (remaining === 0)
        response.x = x;
    return { response, shortfall: remaining };
}
/** What announcing `x` spends on X, the engine's `funding::describe_x_plan`:
 *  "X = 3: for X, tap Nephalia Drownyard, 2x Island" — X's share, which the
 *  same confirm pays with the rest of the cost (#937) — or null when `x` is not
 *  payable. The X box took a number and tapped lands it never named, so a
 *  person learned which from the log after the cast (#845); the modal shows
 *  this for the value being typed. `x-funding-cases.jsonl` holds it to the
 *  engine's words. */
export function describeXPlan(opts, x) {
    if (!Number.isInteger(x) || x < 0 || x > (opts.max_x || 0) + (opts.x_discount || 0))
        return null;
    const { response, shortfall } = allocateForX(opts, x);
    if (shortfall > 0)
        return null;
    const parts = [];
    // In the engine's map order, which is the enum's.
    const manaOrder = ["White", "Blue", "Black", "Red", "Green", "Colorless"];
    const pool = manaOrder.filter(mt => (response.pool[mt] || 0) > 0).map(mt => `${response.pool[mt]} ${mt}`);
    if (pool.length > 0)
        parts.push(`${pool.join(", ")} from the pool`);
    // In the order the groups are spent.
    const taps = [];
    for (const g of opts.groups || []) {
        const amount = response.taps[g.name] || 0;
        if (amount === 0 || !g.mana_per_tap)
            continue;
        const count = Math.floor(amount / g.mana_per_tap);
        taps.push(count > 1 ? `${count}x ${g.name}` : g.name);
    }
    if (taps.length > 0)
        parts.push(`tap ${taps.join(", ")}`);
    // What a cost reduction pays of X, said as the engine says it (#979).
    const reducedBy = Math.min(x, opts.x_discount || 0);
    const reduced = reducedBy > 0 ? ` (the cost reduction pays ${reducedBy})` : "";
    return parts.length === 0 ? `X = ${x}: nothing for X${reduced}` : `X = ${x}: for X, ${parts.join(", ")}${reduced}`;
}
/** The payable set as one line, runs collapsed, capped, both ends kept —
 *  the terminal's `describe_fundable_x` (#595). */
export function describeFundableX(values) {
    const MAX = 44;
    const runs = [];
    for (let i = 0; i < values.length; i++) {
        const start = values[i];
        let end = start;
        while (i + 1 < values.length && values[i + 1] === end + 1)
            end = values[++i];
        runs.push(start === end ? `${start}` : `${start}-${end}`);
    }
    const full = runs.join(", ");
    if (full.length <= MAX || runs.length < 3)
        return full;
    const last = runs[runs.length - 1];
    const budget = Math.max(0, MAX - (last.length + 5));
    const kept = [];
    let cols = 0;
    for (const run of runs.slice(0, -1)) {
        const next = cols + run.length + 2;
        if (next > budget)
            break;
        cols = next;
        kept.push(run);
    }
    return `${kept.join(", ")}, \u2026 ${last}`;
}
/** X: one number, distributed over the pool and the tap groups the way the CLI does. */
function beginNumber(state, ui, opts, title, send) {
    const maxX = (opts.max_x || 0) + (opts.x_discount || 0);
    ui.mode = "number";
    ui.title = withoutIds(title);
    ui.max = maxX;
    ui.value = "";
    const summary = [];
    ui.summary = summary;
    // Why the sources sum to less than the largest X: the engine's
    // `funding::describe_x_discount` (#979).
    if ((opts.x_discount || 0) > 0)
        summary.push(`A cost reduction pays the first ${opts.x_discount} of X`);
    // In letters, as the strip writes it: "Pool: 2 White, 2 Blue, …" was
    // cut in the 152px side panel with nothing counting what went (#995's
    // review).
    const pool = Object.entries(opts.pool || {}).filter(([, n]) => (n ?? 0) > 0).map(([k, n]) => `${n}${manaLetter(k)}`).join(" ");
    if (pool)
        summary.push(`Pool: ${pool}`);
    for (const g of opts.groups || [])
        summary.push(`${g.name} x${g.source_ids.length} (${g.mana_per_tap}/tap)`);
    // Which values of X the sources can actually pay. The page used to state
    // `0-N`, accept every integer in it, fund a smaller X and send it with
    // `state.notice` left null — a card spent, the popover closed, and
    // nothing on the page ever mentioning it (#594). The terminal's half of
    // the same silence is #595.
    const fundable = fundableXValues(opts);
    const payable = new Set(fundable);
    if (fundable.length !== maxX + 1)
        summary.push(`Payable X: ${describeFundableX(fundable)}`);
    ui.hint = `Type X (0-${maxX}) and press Enter.`;
    // What the typed X would tap, before Enter commits it (#845) — the line
    // a cast's verb carries as "(tap Forest, Swamp)". The terminal's reader
    // paints the same words under its input row.
    ui.preview = (typed) => {
        const t = typed.trim();
        return /^\+?[0-9]+$/.test(t) ? describeXPlan(opts, Number(t)) : null;
    };
    ui.submit = () => {
        // The terminal's reader, not JavaScript's. `Number("")` is 0 and
        // `Number.isInteger(0)` is true, so Enter at an empty box announced
        // X = 0 and completed the cast — a card gone, irreversibly, from the
        // key the rest of the program treats as "do nothing". That is #123,
        // whose fix went into `cli.rs` and never reached this page, which
        // copied the refusal string next to it and not the empty-input arm
        // it sits in (#561, the shape of #520/#524).
        //
        // `Number` also takes `0x2`, `0b11`, `2.0`, `1e1` and `-0`, none of
        // which `str::parse::<u32>()` takes, so the two surfaces disagreed
        // about what a legal answer to one prompt is. This is that parser: an
        // optional `+` and ASCII digits, nothing else.
        const typed = (ui.value ?? "").trim();
        // A refusal empties the box, the way the terminal's reader starts each
        // attempt on a cleared row. Keeping the refused token meant the next
        // digit appended to it, so answering `1` and then `2` at a prompt that
        // refused the 1 asked for X = 12.
        const refuse = (msg) => { state.notice = msg; ui.value = ""; };
        if (typed === "") {
            state.notice = "Enter a value for X.";
            return;
        }
        const x = /^\+?[0-9]+$/.test(typed) ? Number(typed) : NaN;
        if (!Number.isInteger(x) || x < 0 || x > maxX) {
            refuse(`Invalid input '${clipToken(typed)}' — enter an integer between 0 and ${maxX}.`);
            return;
        }
        // In range and unpayable: say which values are, and keep asking. The
        // cast is still cancellable, and nothing is spent until a payable X is
        // confirmed.
        if (!payable.has(x)) {
            refuse(`X = ${x} is not payable with these sources — payable X: ${describeFundableX(fundable)}.`);
            return;
        }
        send(resolve({ XFunding: allocateForX(opts, x).response }));
    };
    ui.buttons.push({ label: "Confirm", primary: true, run: ui.submit });
    // Nothing is paid until X is confirmed, so the cast backs out by Escape and
    // right-click as well as by the button (#802).
    ui.onCancel = () => send(resolve({ ChosenTarget: null }));
    ui.buttons.push({ label: "Cancel", run: ui.onCancel });
    state.ui = ui;
    return ui;
}
/**
 * How much of an attacker's combat damage goes to one blocker (CR 510.1c,
 * #637): one number, from `min` to everything left (`max`). `min` is none,
 * but for a trampler's last blocker, where the rest goes past it and it is
 * lethal (CR 702.19b). The answer is the prompt's index, `amount - min`.
 * Enter at an empty box is lethal, or all that is left where that is less:
 * the division the engine makes when nobody is asked, and what the
 * terminal's Enter does. The hint says which.
 */
export function beginDamageAmount(state, ui, rp, title, send) {
    const min = rp.min ?? 0;
    const max = rp.max ?? min;
    const lethal = rp.lethal ?? min;
    const onEnter = Math.max(min, Math.min(max, lethal));
    const isLethal = onEnter >= lethal;
    const labels = (rp.options ?? []);
    const choose = (amount) => {
        const i = amount - min;
        send(resolve({ ChosenIndex: [i, labels[i] ?? String(amount)] }));
    };
    ui.mode = "number";
    // The engine's description runs to ~150 characters and says where the
    // rest goes only at its end, which the modal's two title lines and the
    // panel both cut off; its option labels were never drawn, and its "p1"
    // was never put in the page's words (#720). The title is the page's own
    // short one; the description's tail (the range, which amounts are lethal,
    // where the rest goes and what trample needs) is the notes, a clause to a
    // line, and every option is the summary.
    const named = (k) => typeof rp[k] === "number" ? nameOf(state, rp[k]) : null;
    const attacker = named("attacker"), blocker = named("blocker");
    ui.title = attacker && blocker ? `Damage from ${attacker} to ${blocker}` : engineLine(state, title);
    ui.min = min;
    ui.max = max;
    ui.value = "";
    ui.placeholder = `${min}-${max}`;
    const tail = title.includes("? ") ? title.slice(title.indexOf("? ") + 2) : "";
    ui.notes = tail ? engineLine(state, tail).split("; ") : [];
    ui.summary = labels.map(l => engineLine(state, l));
    ui.hint = `Type an amount (${min}-${max}) and press Enter. Enter alone assigns ${onEnter}, ${isLethal ? "lethal" : "all that is left"}.`;
    ui.submit = () => {
        // The terminal's parser: an optional `+` and ASCII digits (#561).
        const typed = (ui.value ?? "").trim();
        const refuse = (msg) => { state.notice = msg; ui.value = ""; };
        if (typed === "") {
            choose(onEnter);
            return;
        }
        const a = /^\+?[0-9]+$/.test(typed) ? Number(typed) : NaN;
        if (!Number.isInteger(a)) {
            refuse(`'${clipToken(typed)}' is not a number — enter an amount from ${min} to ${max}.`);
            return;
        }
        // Named as typed when the number read is not what was typed: 21 or
        // more digits read as "1e+21", a number the player never typed, and
        // `+3` or `03` as 3 (#1017; the terminal quotes the token too).
        const said = String(a) === typed ? `${a}` : `'${clipToken(typed)}'`;
        // Only a trampler's last blocker has a least above none.
        if (a < min) {
            refuse(`${said} is less than lethal — at least ${min} must go to this blocker (CR 702.19b).`);
            return;
        }
        if (a > max) {
            refuse(`${said} is more than is left — at most ${max}.`);
            return;
        }
        choose(a);
    };
    ui.buttons.push({ label: "Confirm", primary: true, run: ui.submit });
    ui.buttons.push({ label: isLethal ? `Lethal (${onEnter})` : `All left (${onEnter})`, run: () => choose(onEnter) });
    state.ui = ui;
    // Which blocker: two of one name are two questions in the same words, and
    // the ids that tell them apart elsewhere are not on this page.
    return about(state, ui, typeof rp.blocker === "number" ? rp.blocker : null);
}
function beginAttackers(state, c, send) {
    const ui = newUi("attackers", "Declare attackers");
    withOptions(ui, c.eligible);
    const locked = new Set(c.must_attack.map(id => `o${id}`));
    ui.locked = locked;
    ui.marked = [...locked];
    const defenders = [{ label: "Opponent", player: c.defending_player },
        ...(c.defending_planeswalkers || []).map(id => ({ label: nameOf(state, id), planeswalker: id }))];
    ui.defenders = defenders;
    const attackTarget = new Map();
    ui.attackTarget = attackTarget;
    ui.hint = defenders.length > 1 ? "Click a creature to attack; click again to change whom it attacks, again to withdraw." : "Click creatures to attack with, then confirm.";
    ui.toggle = (key) => {
        if (!ui.marked.includes(key)) {
            ui.marked.push(key);
            attackTarget.set(key, 0);
            return;
        }
        const cur = attackTarget.get(key) || 0;
        if (cur + 1 < defenders.length) {
            attackTarget.set(key, cur + 1);
            return;
        }
        if (locked.has(key)) {
            attackTarget.set(key, 0);
            return;
        }
        ui.marked.splice(ui.marked.indexOf(key), 1);
        attackTarget.delete(key);
    };
    ui.badge = (key) => {
        if (!ui.marked.includes(key))
            return null;
        const d = defenders[attackTarget.get(key) || 0];
        return d.planeswalker !== undefined ? `→${d.label.slice(0, 6)}` : "ATK";
    };
    ui.canConfirm = () => true;
    ui.onConfirm = () => {
        const attackers = [];
        const planeswalker_attacks = [];
        for (const key of ui.marked) {
            const id = Number(key.slice(1));
            const d = defenders[attackTarget.get(key) || 0];
            if (d.planeswalker !== undefined)
                planeswalker_attacks.push([id, d.planeswalker]);
            else
                attackers.push([id, d.player]);
        }
        send({ DeclareAttackers: { attackers, planeswalker_attacks } });
    };
    ui.buttons.push({ label: "Attack", primary: true, run: ui.onConfirm });
    // The CLI's `all`. Without it a wide board was one click per creature —
    // 649 on a flood board, 13 after one Army of the Damned (#643). Marks
    // every creature not already attacking, at the player; those already
    // marked keep the defender they were given.
    ui.buttons.push({ label: "All", run: () => {
            for (const id of c.eligible) {
                const key = `o${id}`;
                if (!ui.marked.includes(key)) {
                    ui.marked.push(key);
                    attackTarget.set(key, 0);
                }
            }
        } });
    ui.buttonLabel = () => (ui.marked.length ? `Attack with ${ui.marked.length}` : "No attackers");
    state.ui = ui;
    state.selected = null;
    return ui;
}
function beginBlockers(state, c, send) {
    const ui = newUi("blockers", "Declare blockers");
    ui.hint = "Click a blocker, then the attacker it blocks. Click a blocker again to unassign.";
    withOptions(ui, c.eligible_blockers);
    const attackers = new Set(c.attackers.map(id => `o${id}`));
    ui.attackers = attackers;
    const legal = new Map(Object.entries(c.legal_blocks || {}).map(([k, v]) => [`o${k}`, new Set(v.map(id => `o${id}`))]));
    ui.legal = legal;
    const minBlockers = new Map(Object.entries(c.min_blockers || {}).map(([k, v]) => [`o${k}`, v]));
    ui.minBlockers = minBlockers;
    const assignments = new Map();
    ui.assignments = assignments;
    // A selected blocker is a block half made: Escape and right-click put it
    // down, and while one is up the widget will not commit (#805) — Enter sent
    // "No blocks" over a blue-framed creature and threw the selection away.
    const select = (key) => {
        ui.selectedBlocker = key;
        if (key)
            ui.onCancel = () => select(null);
        else
            delete ui.onCancel;
    };
    select(null);
    ui.clickBlocker = (key) => {
        if (assignments.has(key)) {
            assignments.delete(key);
            select(null);
            return;
        }
        select(ui.selectedBlocker === key ? null : key);
    };
    ui.clickAttacker = (key) => {
        if (!ui.selectedBlocker) {
            state.notice = "Click one of your creatures first, then the attacker it blocks.";
            return;
        }
        const allowed = legal.get(ui.selectedBlocker);
        if (allowed && !allowed.has(key)) {
            state.notice = `${nameOf(state, Number(ui.selectedBlocker.slice(1)))} cannot block that.`;
            return;
        }
        assignments.set(ui.selectedBlocker, key);
        select(null);
    };
    ui.canAttackerTake = (key) => !!ui.selectedBlocker && (!legal.get(ui.selectedBlocker) || legal.get(ui.selectedBlocker).has(key));
    ui.badge = (key) => {
        const a = assignments.get(key);
        if (a)
            return `⛨${nameOf(state, Number(a.slice(1))).slice(0, 5)}`;
        return ui.selectedBlocker === key ? "?" : null;
    };
    const blockersOn = (attackerKey) => [...assignments].filter(([, a]) => a === attackerKey).length;
    ui.blockersOn = blockersOn;
    const canConfirm = () => {
        for (const [ak, min] of minBlockers) {
            const n = blockersOn(ak);
            if (n > 0 && n < min)
                return false;
        }
        return true;
    };
    ui.canConfirm = canConfirm;
    ui.onConfirm = () => {
        if (ui.selectedBlocker) {
            state.notice = `${nameOf(state, Number(ui.selectedBlocker.slice(1)))} is selected but blocks nothing — click the attacker it blocks, or press Escape to put it down.`;
            return;
        }
        if (!canConfirm()) {
            state.notice = "An attacker with menace needs two or more blockers, or none.";
            return;
        }
        send({ DeclareBlockers: { assignments: [...assignments].map(([b, a]) => [Number(b.slice(1)), Number(a.slice(1))]) } });
    };
    ui.buttons.push({ label: "Confirm blocks", primary: true, run: ui.onConfirm, enabled: canConfirm });
    ui.buttonLabel = () => (assignments.size ? `Block with ${assignments.size}` : "No blocks");
    state.ui = ui;
    state.selected = null;
    return ui;
}
