// Drawing the board at 640x360, and saying what was drawn where.
//
// Every call to `render` returns the list of hit rectangles it drew, with
// what each one is and what a click on it does. Input never looks at the
// view; it looks at the last frame.
import { drawArt, frameColor, darker, uiImage } from "./assets.js";
import { nameOf, targetLabel, playerLabel, engineLine, objectOfKey, manaLetter, withoutIds, stackChipKey, stackChipsShown, handCardsShown, waitingButtons, HAND_ROW, ZONE_OVERLAY_PAGE } from "./prompts.js";
export const W = 640, H = 360;
export const PANEL_X = 480;
const BOARD_W = PANEL_X;
const CARD = { w: 40, h: 52 }; // on the battlefield
const ART_S = { w: 32, h: 24 };
const HAND = { w: 66, h: 92 };
const ART_L = { w: 64, h: 48 };
const ROWS = {
    oppStrip: 0, oppOther: 16, oppCreatures: 68, band: 120, myCreatures: 152, myOther: 204, hand: 268,
};
const STEPS = ["Untap", "Upkeep", "Draw", "PrecombatMain", "BeginCombat", "DeclareAttackers",
    "DeclareBlockers", "CombatDamage", "EndCombat", "PostcombatMain", "EndStep", "Cleanup"];
const STEP_SHORT = { Untap: "UN", Upkeep: "UP", Draw: "DR", PrecombatMain: "M1", BeginCombat: "BC",
    DeclareAttackers: "DA", DeclareBlockers: "DB", CombatDamage: "CD", EndCombat: "EC", PostcombatMain: "M2",
    EndStep: "ES", Cleanup: "CL" };
/** Keywords as the card prints them, "First strike, flying": the
 *  engine's `Keyword::label`, which is the variant's words in lowercase
 *  (FirstStrike and DoubleStrike are the two with more than one). The
 *  inspector printed the serde names, "FirstStrike" over the card's own
 *  "First strike" (#955, the page's #363). */
export function keywordLine(keywords) {
    const line = keywords.map(k => k.replace(/([a-z])([A-Z])/g, "$1 $2").toLowerCase()).join(", ");
    return line.charAt(0).toUpperCase() + line.slice(1);
}
const KEYWORD_SHORT = { Flying: "Fly", FirstStrike: "FS", DoubleStrike: "DS", Trample: "Tr", Deathtouch: "DT",
    Lifelink: "LL", Vigilance: "Vig", Flash: "Fl", Reach: "Rch", Haste: "Hst", Defender: "Def", Hexproof: "Hex",
    Intimidate: "Int", Menace: "Men", Indestructible: "Ind" };
// ------------------------------------------------------------ text helpers
/**
 * Paint one line, clipped to the room it has.
 *
 * Canvas `fillText` does not clip, so a string wider than the space it was
 * given is painted straight over whatever is to its right — and past the
 * canvas edge there is no canvas left, so those glyphs do not exist at all.
 * #532 put the rule in `wrap`, which covers every line that goes through
 * it. The inspector's two P/T lines do not, and a damaged 13/13 read
 * "13/13 10 dm" with the "g" painted at x=640..648 (issue #568).
 *
 * The rule lives here now rather than at the fifteen call sites, so it
 * holds for the next one as well: nothing is ever painted off the canvas,
 * and a caller that knows the pane it is drawing into says so with `maxW`
 * and is clipped to that instead.
 */
export function text(ctx, s, x, y, { font = "8px Silkscreen", color = "#e8e0d0", align = "left", maxW } = {}) {
    ctx.font = font;
    ctx.fillStyle = color;
    ctx.textAlign = align;
    ctx.textBaseline = "top";
    const px = Math.round(x);
    // How much room the line has before it leaves the canvas, given where its
    // anchor sits and which way the text grows from there.
    const toEdge = align === "center" ? 2 * Math.min(px, ctx.canvas.width - px)
        : align === "right" ? px
            : ctx.canvas.width - px;
    const room = Math.max(0, Math.min(maxW === undefined ? Infinity : maxW, toEdge));
    ctx.fillText(clip(ctx, s, room, font), px, Math.round(y));
    ctx.textAlign = "left";
}
export function wrap(ctx, s, maxW, font = "8px Silkscreen") {
    ctx.font = font;
    const lines = [];
    for (const para of String(s).split("\n")) {
        let line = "";
        for (const word of para.split(" ")) {
            const t = line ? line + " " + word : word;
            if (ctx.measureText(t).width <= maxW || !line)
                line = t;
            else {
                lines.push(line);
                line = word;
            }
        }
        lines.push(line);
    }
    // A word longer than the pane has nowhere to break, and `!line` above
    // keeps it on a line of its own at full width. Canvas `fillText` does not
    // clip, so that line was painted straight over whatever was to its right
    // — for the inspector, which is flush with the canvas edge, over the edge
    // itself: "Ghoulcaller's" lost its "'s" with no ellipsis, on 34 of the
    // 279 cards in the set. Clipping here rather than at each of the fifteen
    // call sites is what makes the rule hold for the next one (issue #532).
    return lines.map(l => clip(ctx, l, maxW, font));
}
/**
 * How many lines the panel's notice may wrap to, given the height left
 * above the buttons once the hint and the mark count have theirs. A fixed
 * three cut the auto-pass stop notice before its declined count (#796),
 * the only new thing in it, with the panel empty below (#973). It takes
 * up to NOTICE_LINES as the room allows, leaving the question one line
 * (9px) and, when the panel has rows, ROWS_LEAST for one row and its
 * pager line above the buttons; never fewer than three, which is what it
 * always had. A long notice now wins over a long question in a short
 * panel: the question is cut to one line before the notice is.
 */
export const NOTICE_LINES = 8;
/** The gap from `floor` to the buttons' top (13), the rows' offset (2), and one row and its pager line (22). */
export const ROWS_LEAST = 37;
export function noticeLineCap(room, hasRows = false) {
    return Math.max(3, Math.min(NOTICE_LINES, Math.floor((room - 9 - (hasRows ? ROWS_LEAST : 0)) / 8)));
}
/**
 * The lines a panel text above the rows may take (the question, the X plan,
 * the summary): `want` at most, `least` at least, out of the height left
 * above the buttons once `reserved` is spent, and with rows below, less
 * ROWS_LEAST. The question took its four lines out of the rows' reserve
 * and put the pager on the button (#973's review).
 */
export function panelLines(left, reserved, hasRows, lineH, want, least = 0) {
    return Math.max(least, Math.min(want, Math.floor((left - reserved - (hasRows ? ROWS_LEAST : 0)) / lineH)));
}
/**
 * [`wrap`], capped at `maxLines`, with the cut marked.
 *
 * A bare `.slice(0, n)` over wrapped lines drops the rest silently: "Curse
 * of the Bloody Tome" wraps to three lines in a hand card and rendered as
 * "CURSE OF / THE BLOODY", with the word "Tome" simply gone. Clipping the
 * surviving lines does not help, because each of them fits. The ellipsis
 * has to go on the last line that is kept (issue #532).
 */
export function wrapCapped(ctx, s, maxW, font, maxLines) {
    const lines = wrap(ctx, s, maxW, font);
    if (lines.length <= maxLines)
        return lines;
    const kept = lines.slice(0, maxLines);
    kept[maxLines - 1] = clip(ctx, kept[maxLines - 1] + "…", maxW, font);
    return kept;
}
// The longest prefix that fits with its "…", found by bisection. Trimming one
// character per `measureText` was O(L²) in the string's length, and a
// "declared attackers" line names every creature: 14,000 characters at 2,000
// permanents, 8 s to show the ~100 that fit, on every frame (#640). Width is
// monotonic in prefix length, so log₂(L) measurements find the same cut.
export function clip(ctx, s, maxW, font = "8px Silkscreen") {
    ctx.font = font;
    if (ctx.measureText(s).width <= maxW)
        return s;
    let lo = 1, hi = Math.max(1, s.length - 1);
    while (lo < hi) {
        const mid = (lo + hi + 1) >> 1;
        if (ctx.measureText(s.slice(0, mid) + "…").width <= maxW)
            lo = mid;
        else
            hi = mid - 1;
    }
    return s.slice(0, lo) + "…";
}
/**
 * `clip`, keeping a verb's ` → target` tail whole and cutting the
 * description before it instead.
 *
 * Two verbs of one permanent often differ only in what they point at:
 * Liliana of the Veil's -6 is "-6: Separate all permanents target player
 * controls into two piles … → You" and the same "… → Opponent". Clipped
 * from the end, both rows read "-6: Separate all permanents target player
 * co…", and the one that divides your own board was a coin flip (#689,
 * the page's half of #633 and #681).
 *
 * A verb's " (tap …)" is kept with the tail too: what auto-tap will spend
 * is why the verb names it (#842), and a long ability description would
 * otherwise push it off the end.
 */
export function clipKeepingTail(ctx, s, maxW, font = "8px Silkscreen") {
    ctx.font = font;
    if (ctx.measureText(s).width <= maxW)
        return s;
    const tapAt = s.indexOf(" (tap ");
    const at = tapAt >= 0 ? tapAt : s.lastIndexOf(" → ");
    if (at < 0)
        return clip(ctx, s, maxW, font);
    const tail = s.slice(at);
    const room = maxW - ctx.measureText(tail).width;
    if (room > ctx.measureText("x…").width)
        return clip(ctx, s.slice(0, at), room, font) + tail;
    // The tail alone is wider than the row. Clipped from the end it lost the
    // end of the tap plan, which is where the creatures it taps are: auto-tap
    // spends them last (#938's review). Keep the head's start and the tail's
    // end: "Cast Devil's Play (tap …2x Avacyn's Pilgrim)".
    // The end gets most of the row, whole items of it where it can.
    const lead = tapAt >= 0 ? " (tap " : " → ";
    let end = suffixFitting(ctx, tail.slice(lead.length), maxW * 0.8 - ctx.measureText(lead + "…").width);
    const item = end.indexOf(", ");
    if (item >= 0 && !tail.slice(lead.length).startsWith(end))
        end = end.slice(item + 2);
    if (!end)
        return clip(ctx, s, maxW, font);
    const head = clip(ctx, s.slice(0, at), maxW - ctx.measureText(lead + "…" + end).width, font);
    return head + lead + "…" + end;
}
/** The longest end of `s` within `maxW`, found by bisection; "" if none. */
function suffixFitting(ctx, s, maxW) {
    if (maxW <= 0)
        return "";
    let lo = 0, hi = s.length;
    while (lo < hi) {
        const mid = (lo + hi) >> 1;
        if (ctx.measureText(s.slice(mid)).width <= maxW)
            hi = mid;
        else
            lo = mid + 1;
    }
    return s.slice(lo);
}
/**
 * The summary lines a number widget can show in `max` rows: all of them if
 * they fit, else as many as fit with a "+N more" line, and the "Payable X"
 * line — what the typed value is checked against — always.
 *
 * It used to be the first four, silently: twelve source groups showed four
 * and read complete, and "Payable X", pushed last, never showed at all once
 * there were four groups or a floating pool (#693, the shape of #680).
 */
export function fitSummary(lines, max) {
    if (lines.length <= max)
        return lines;
    const kept = lines.filter(l => l.startsWith("Payable X"));
    const rest = lines.filter(l => !l.startsWith("Payable X"));
    const room = Math.max(0, max - kept.length - 1);
    const shown = rest.slice(0, room);
    return [...shown, `+${rest.length - shown.length} more`, ...kept];
}
function panel(ctx, x, y, w, h, fill = "#1a1620", stroke = "#5a4a6a") {
    ctx.fillStyle = fill;
    ctx.fillRect(x, y, w, h);
    ctx.strokeStyle = stroke;
    ctx.lineWidth = 1;
    ctx.strokeRect(x + 0.5, y + 0.5, w - 1, h - 1);
}
function button(ctx, hits, x, y, w, h, label, run, { primary = false, enabled = true } = {}) {
    panel(ctx, x, y, w, h, enabled ? (primary ? "#4a3a5a" : "#2a2430") : "#1c1a20", primary ? "#c9a84a" : "#6a5a7a");
    text(ctx, label, x + w / 2, y + (h - 8) / 2, { align: "center", color: enabled ? "#f0e8d8" : "#7a7280", font: "8px Silkscreen" });
    hits.push({ x, y, w, h, kind: "button", label, onClick: enabled ? run : null });
}
/** Draw `img` stretched to w×h keeping its `slice`-pixel border crisp. */
function nineSlice(ctx, img, x, y, w, h, slice) {
    const iw = img.width, ih = img.height, s = slice;
    const cols = [[0, s, x, s], [s, iw - 2 * s, x + s, w - 2 * s], [iw - s, s, x + w - s, s]];
    const rows = [[0, s, y, s], [s, ih - 2 * s, y + s, h - 2 * s], [ih - s, s, y + h - s, s]];
    for (const [sx, sw, dx, dw] of cols)
        for (const [sy, sh, dy, dh] of rows) {
            if (sw > 0 && sh > 0 && dw > 0 && dh > 0)
                ctx.drawImage(img, sx, sy, sw, sh, dx, dy, dw, dh);
        }
}
/** A textured panel where the art exists, a flat one where it does not. */
function texturedPanel(ctx, x, y, w, h, fallback = "#171320", stroke = "#4a3a5a") {
    const img = uiImage("panel");
    if (img) {
        // The riveted border is the point; the mottled middle is not a
        // background text can be read on.
        nineSlice(ctx, img, x, y, w, h, 9);
        ctx.fillStyle = "rgba(20,17,26,0.92)";
        ctx.fillRect(x + 7, y + 7, w - 14, h - 14);
    }
    else
        panel(ctx, x, y, w, h, fallback, stroke);
}
/** 0..1, slowly, so a highlight breathes rather than blinks. */
function pulse() { return (Math.sin(Date.now() / 220) + 1) / 2; }
// --------------------------------------------------------------- cards
function manaDots(ctx, cost, x, y) {
    if (!cost || !cost.symbols)
        return x;
    // Black is lighter than the panels it sits on (#793's review): #403050
    // was a disc of nearly the panel's colour, and a dot has no letter.
    const col = { White: "#f0e6c0", Blue: "#5088e0", Black: "#8a6aa0", Red: "#e05040", Green: "#50a050" };
    for (const s of cost.symbols) {
        let fill = "#9a9aa0", label = "";
        if (s === "X")
            label = "X";
        else if (typeof s === "object" && "Colored" in s)
            fill = col[s.Colored] || fill;
        else if (typeof s === "object" && "Generic" in s)
            label = String(s.Generic);
        ctx.fillStyle = fill;
        ctx.beginPath();
        ctx.arc(x + 3.5, y + 3.5, 3.5, 0, Math.PI * 2);
        ctx.fill();
        if (label)
            text(ctx, label, x + 3.5, y, { font: "7px Silkscreen", color: "#101010", align: "center" });
        x += 8;
    }
    return x;
}
/** The band's right-hand text block: where it starts and how wide it is. */
export const BAND_X = 330;
export const BAND_W = PANEL_X - BAND_X - 4;
const STEP_WORDS = { Untap: "untap", Upkeep: "upkeep", Draw: "draw", PrecombatMain: "main phase 1",
    BeginCombat: "begin combat", DeclareAttackers: "declare attackers", DeclareBlockers: "declare blockers",
    CombatDamage: "combat damage", EndCombat: "end of combat", PostcombatMain: "main phase 2", EndStep: "end step",
    Cleanup: "cleanup" };
/**
 * The band's turn/step line, clipped to the block it is drawn in.
 *
 * It was the one string on the board drawn through neither `clip` nor
 * `wrap`, while the two log lines beneath it went through `clip`. Canvas
 * `fillText` does not clip, so "OPPONENT'S TURN · declare attackers" — 161px
 * in a 150px block — was painted past the board/panel seam and then covered
 * by the panel fill: amputated mid-glyph, with no ellipsis, at exactly the
 * two steps where this line is what says why the game has stopped and is
 * asking (issue #522). Named rather than inline so the sweep in the tests
 * measures what is drawn.
 */
export function bandTurnLine(ctx, mine, step) {
    return clip(ctx, `${mine ? "YOUR TURN" : "OPPONENT'S TURN"} · ${STEP_WORDS[step]}`, BAND_W, "7px Silkscreen");
}
/** The badge strip's room inside a card: 3px in from each edge. */
export const BADGE_ROOM = CARD.w - 6;
const BADGE_FONT = "7px Silkscreen";
/**
 * The colour of the "N more, hover to see them" marker, and its prefix.
 *
 * The prefix is not `+`: a `+1/+1` counter badge already reads `+1`, and a
 * marker saying `+1` next to it would be a second badge claiming to be a
 * counter.
 */
const BADGE_MORE = "#9090a0";
const BADGE_MORE_MARK = "\u2026";
/**
 * Where each badge of `badges` goes in a strip `maxW` wide, dropping the
 * ones that do not fit and ending with a marker that says how many
 * went.
 *
 * The strip used to be `slice(0, 3)` laid out from `x + 3` with no bound,
 * and three badges never fit: the mildest three a creature can wear
 * (`ATK`, `+1`, `1d`) ran 2px past the card, a 10-counter 12-damage
 * attacker ran 12px past, and the gutter between two cards in a row is
 * 1px — so the overflow was painted onto the neighbouring permanent's art
 * (issue #603). The cap also dropped whatever came after the third badge
 * silently, so a regeneration shield on a damaged attacker simply was not
 * on the card.
 *
 * Both halves are the same question — how many fit — so both are answered
 * here: take badges while they and the marker for the rest still fit, and
 * say in the marker how many are only in the inspector (`\u20262` — two
 * more, hover the card). Exported so the "everything printed fits" sweep
 * measures what is drawn.
 */
export function badgeStrip(ctx, badges, maxW) {
    ctx.font = BADGE_FONT;
    const box = (t) => ctx.measureText(t).width + 2;
    // Width of a strip of the first `k`, plus the marker for the rest: each
    // badge is its box, and the boxes are 1px apart.
    const stripW = (k) => {
        const boxes = badges.slice(0, k).map(b => box(b.t));
        if (k < badges.length)
            boxes.push(box(`${BADGE_MORE_MARK}${badges.length - k}`));
        return boxes.reduce((a, b) => a + b, 0) + Math.max(0, boxes.length - 1);
    };
    let k = badges.length;
    while (k > 0 && stripW(k) > maxW)
        k--;
    const out = [];
    let bx = 0;
    for (const b of badges.slice(0, k)) {
        const w = box(b.t);
        out.push({ t: b.t, c: b.c, x: bx, w });
        bx += w + 1;
    }
    if (k < badges.length) {
        const t = `${BADGE_MORE_MARK}${badges.length - k}`;
        out.push({ t, c: BADGE_MORE, x: bx, w: box(t) });
    }
    return out;
}
/** Status marks for a permanent: tapped, attacking, blocking, sick, counters, damage. */
export function permBadges(p, state) {
    const b = [];
    // An attacker whose blockers all left combat is still blocked (CR
    // 509.1h) and deals no combat damage; a bare ATK read as unblocked (#725).
    if (p.attacking)
        b.push(p.blocked && !(p.blocked_by && p.blocked_by.length) ? { t: "BLKD", c: "#a08060" } : { t: "ATK", c: "#e07040" });
    // A blocker whose attacker left combat is still blocking (CR 510.1d), so
    // it keeps its mark to the end of combat (#983).
    if ((p.blocking && p.blocking.length) || p.is_blocking)
        b.push({ t: "BLK", c: "#60a0e0" });
    if (p.affected_by_summoning_sickness)
        b.push({ t: "z", c: "#8080a0" });
    const c = p.counters || {};
    if (c.PlusOnePlusOne)
        b.push({ t: `+${c.PlusOnePlusOne}`, c: "#80e080" });
    if (c.MinusOneMinusOne)
        b.push({ t: `-${c.MinusOneMinusOne}`, c: "#e08080" });
    if (c.Loyalty)
        b.push({ t: `L${c.Loyalty}`, c: "#e0d080" });
    // A planeswalker whose loyalty ability is spent this turn (CR 606.3): with
    // two of one name at the legend rule, loyalty and this are what the choice
    // turns on, and it was only in the hover detail (#981).
    if (p.once_per_turn_used && (p.card_types || []).includes("Planeswalker"))
        b.push({ t: "USED", c: "#a0a0a0" });
    if (p.damage_marked)
        b.push({ t: `${p.damage_marked}d`, c: "#e05050" });
    if (p.regeneration_shields)
        b.push({ t: "R", c: "#a0e0a0" });
    if (p.attached_to !== null && p.attached_to !== undefined)
        b.push({ t: "→" + nameOf(state, p.attached_to).slice(0, 4), c: "#c0a0e0" });
    return b;
}
/**
 * A stack chip's board key. A spell is an object, `o<id>`, and can be a
 * target. An ability has no characteristics (CR 113.1: no card types) and
 * the view gives it its source's id, so keyed `o<id>` its chip was the
 * source permanent to every click: at a target pick it lit as an option and
 * a click on it targeted the creature, and in the menu it opened the
 * creature's verbs (#807). An ability's chip is keyed by its slot, `s<i>`,
 * which names no object.
 */
export { stackChipKey, stackChipsShown, handCardsShown } from "./prompts.js";
export function highlightFor(state, key) {
    const ui = state.ui;
    if (!ui)
        return null;
    const isOption = ui.isOption ? ui.isOption(key) : false;
    if (ui.mode === "pick" && isOption)
        return "option";
    if ((ui.mode === "mark" || ui.mode === "attackers") && isOption)
        return ui.marked.includes(key) ? "marked" : "option";
    if (ui.mode === "blockers") {
        if (isOption)
            return ui.assignments.has(key) ? "marked" : ui.selectedBlocker === key ? "selected" : "option";
        if (ui.attackers.has(key))
            return ui.canAttackerTake(key) ? "target" : null;
    }
    const id = objectOfKey(key);
    if (ui.mode === "menu" && ui.verbs && id !== null && ui.verbs.has(id))
        return "verb";
    if (ui.source === key)
        return "selected";
    return null;
}
const HL = { option: "#e0c040", marked: "#60e060", selected: "#60c0ff", target: "#ff6060", verb: "#c8b060" };
const HL_DIM = { option: "#a08830", marked: "#40a040", selected: "#4080b0", target: "#b04040", verb: "#8a7a50" };
function highlightColor(hl) { return pulse() > 0.5 ? HL[hl] : HL_DIM[hl]; }
export function clickFor(state, key) {
    const ui = state.ui;
    if (!ui)
        return null;
    const id = objectOfKey(key);
    const isOption = ui.isOption ? ui.isOption(key) : false;
    switch (ui.mode) {
        case "pick": return isOption ? () => ui.onPick(key) : null;
        case "mark": return isOption ? () => ui.toggle(key) : null;
        case "attackers": return isOption ? () => ui.toggle(key) : null;
        case "blockers":
            if (isOption)
                return () => ui.clickBlocker(key);
            if (ui.attackers.has(key))
                return () => ui.clickAttacker(key);
            return null;
        case "menu":
            if (ui.verbs && id !== null && ui.verbs.has(id))
                return (hit) => { state.popover = { id, items: ui.verbs.get(id), x: hit.x, y: hit.y, h: hit.h }; };
            return null;
        default: return null;
    }
}
/** One battlefield card. `group` is the ids stacked under it (lands). */
function drawPerm(ctx, hits, state, p, x, y, group) {
    const key = `o${p.object_id}`;
    const colors = p.colors || [];
    const c = frameColor(colors);
    const hl = highlightFor(state, key);
    const hovered = state.hover !== null && state.hover.key === key;
    ctx.fillStyle = hl ? highlightColor(hl) : hovered ? "#d0c8e0" : darker(c, 0.8);
    ctx.fillRect(x - 1, y - 1, CARD.w + 2, CARD.h + 2);
    ctx.fillStyle = darker(c, 0.45);
    ctx.fillRect(x, y, CARD.w, CARD.h);
    drawArt(ctx, x + 4, y + 3, ART_S.w, ART_S.h, p.name, colors, p.is_token);
    if (p.is_token) {
        ctx.fillStyle = "rgba(255,255,255,0.15)";
        ctx.fillRect(x, y, CARD.w, 2);
    }
    // P/T or a type glyph on the right; keyword marks in whatever is left.
    let rightW = 0;
    if (p.effective_power !== null && p.effective_power !== undefined) {
        const pt = `${p.effective_power}/${p.effective_toughness}`;
        const boosted = p.effective_power !== p.power || p.effective_toughness !== p.toughness;
        text(ctx, pt, x + CARD.w - 3, y + CARD.h - 10, { align: "right", color: boosted ? "#a0e0ff" : "#f0e8d8", font: "8px PressStart" });
        ctx.font = "8px PressStart";
        rightW = ctx.measureText(pt).width;
    }
    else {
        const t = p.card_types.includes("Land") ? "L" : p.card_types.includes("Artifact") ? "A" : p.card_types.includes("Planeswalker") ? "PW" : "E";
        text(ctx, t, x + CARD.w - 3, y + CARD.h - 10, { align: "right", color: "#a0a0b0" });
        ctx.font = "8px Silkscreen";
        rightW = ctx.measureText(t).width;
    }
    const kw = (p.keywords || []).map(k => KEYWORD_SHORT[k] || k.slice(0, 3)).slice(0, 2).join(" ");
    const kwRoom = CARD.w - 8 - rightW;
    if (kw && kwRoom >= 10)
        text(ctx, clip(ctx, kw, kwRoom, "7px Silkscreen"), x + 3, y + CARD.h - 10, { color: "#c0c8d8", font: "7px Silkscreen" });
    // Badges strip below the art, bounded by the card it is drawn on (#603).
    for (const b of badgeStrip(ctx, permBadges(p, state), BADGE_ROOM)) {
        ctx.fillStyle = "rgba(0,0,0,0.6)";
        ctx.fillRect(x + 3 + b.x, y + 29, b.w, 9);
        text(ctx, b.t, x + 4 + b.x, y + 30, { color: b.c, font: BADGE_FONT });
    }
    if (group && group.length > 1) {
        ctx.fillStyle = "#101010";
        ctx.fillRect(x + CARD.w - 12, y - 3, 14, 10);
        text(ctx, `x${group.length}`, x + CARD.w - 5, y - 2, { align: "center", font: "7px Silkscreen", color: "#ffe080" });
    }
    if (state.ui && state.ui.badge) {
        const b = state.ui.badge(key);
        if (b) {
            ctx.fillStyle = "#101010";
            ctx.fillRect(x, y + 12, CARD.w, 10);
            text(ctx, b, x + CARD.w / 2, y + 13, { align: "center", color: "#ffe080", font: "7px Silkscreen" });
        }
    }
    if (p.tapped) {
        ctx.fillStyle = "rgba(0,0,0,0.45)";
        ctx.fillRect(x, y, CARD.w, CARD.h);
        ctx.fillStyle = "#101010";
        ctx.fillRect(x, y, 11, 9);
        text(ctx, "↻", x + 5, y + 1, { align: "center", font: "7px Silkscreen", color: "#e0d0a0" });
    }
    const verbs = state.ui && state.ui.mode === "menu" && state.ui.verbs ? state.ui.verbs.get(p.object_id) : undefined;
    hits.push({ x: x - 1, y: y - 1, w: CARD.w + 2, h: CARD.h + 2, kind: "perm", key, id: p.object_id, group, verbs, onClick: clickFor(state, key) });
}
function drawHandCard(ctx, hits, state, card, x, y, raised) {
    const key = `o${card.object_id}`;
    const colors = colorsOfCost(card.cost);
    const c = frameColor(colors);
    const hl = highlightFor(state, key);
    const hovered = state.hover !== null && state.hover.key === key;
    if (raised)
        y -= 10;
    ctx.fillStyle = hl ? highlightColor(hl) : hovered ? "#d0c8e0" : darker(c, 0.85);
    ctx.fillRect(x - 1, y - 1, HAND.w + 2, HAND.h + 2);
    ctx.fillStyle = darker(c, 0.4);
    ctx.fillRect(x, y, HAND.w, HAND.h);
    drawArt(ctx, x + 1, y + 3, ART_L.w, ART_L.h, card.name, colors, false);
    ctx.fillStyle = "rgba(0,0,0,0.35)";
    ctx.fillRect(x + 1, y + 52, HAND.w - 2, HAND.h - 55);
    // Cards overlap to the right, so what matters sits on the left edge.
    const lines = wrapCapped(ctx, card.name, HAND.w - 6, "8px Silkscreen", 2);
    lines.forEach((l, i) => text(ctx, l, x + 3, y + 54 + i * 9, { color: "#f4ecdc" }));
    manaDots(ctx, card.cost, x + 3, y + 73);
    const types = card.card_types || [];
    if (card.power !== null && card.power !== undefined) {
        text(ctx, `${card.power}/${card.toughness}`, x + 3, y + 82, { font: "8px PressStart", color: "#f4ecdc" });
    }
    else {
        const word = types.includes("Land") ? "LAND" : types.includes("Instant") ? "INSTANT" : types.includes("Sorcery") ? "SORCERY"
            : types.includes("Planeswalker") ? "WALKER" : types.includes("Artifact") ? "ARTIFACT" : types.includes("Enchantment") ? "ENCHANT" : types.join("/");
        text(ctx, word, x + 3, y + 83, { color: "#b0b0c0", font: "7px Silkscreen" });
    }
    const verbs = state.ui && state.ui.mode === "menu" && state.ui.verbs ? state.ui.verbs.get(card.object_id) : undefined;
    if (verbs) {
        ctx.fillStyle = highlightColor("verb");
        ctx.fillRect(x + 2, y + 2, 6, 6);
        ctx.fillStyle = "#101010";
        ctx.fillRect(x + 3, y + 3, 4, 4);
        ctx.fillStyle = highlightColor("verb");
        ctx.fillRect(x + 4, y + 4, 2, 2);
    }
    hits.push({ x: x - 1, y: y - 1, w: HAND.w + 2, h: HAND.h + 2, kind: "hand", key, id: card.object_id, verbs, onClick: clickFor(state, key) });
}
/** The hand row's "+N" slot (#994): it counts the cards the row has no
 *  room for, lights in the strongest highlight one of them carries, and
 *  opens the whole hand. */
function drawHandMore(ctx, hits, state, hidden, x, y) {
    const w = Math.min(HAND.w, HAND_ROW.x0 + HAND_ROW.width - x);
    const verbs = state.ui && state.ui.mode === "menu" && state.ui.verbs ? state.ui.verbs : null;
    const carried = hidden.map(c => highlightFor(state, `o${c.object_id}`));
    const hl = ["target", "selected", "marked", "option", "verb"].find(h => carried.includes(h))
        ?? (verbs && hidden.some(c => verbs.has(c.object_id)) ? "verb" : null);
    const hovered = state.hover !== null && state.hover.kind === "zone" && state.hover.zone === "hand" && !!state.hover.more;
    ctx.fillStyle = hl ? HL[hl] : hovered ? "#d0c8e0" : "#6a5a7a";
    ctx.fillRect(x - 1, y - 1, w + 2, HAND.h + 2);
    ctx.fillStyle = "#241d2c";
    ctx.fillRect(x, y, w, HAND.h);
    text(ctx, `+${hidden.length}`, x + 3, y + HAND.h / 2 - 4, { font: "8px PressStart", color: "#ffe080" });
    const pid = state.view.you;
    hits.push({ x: x - 1, y: y - 1, w: w + 2, h: HAND.h + 2, kind: "zone", zone: "hand", more: true, pid, onClick: () => {
            state.overlay = state.overlay && state.overlay.zone === "hand" ? null : { zone: "hand", pid };
        } });
}
export function colorsOfCost(cost) {
    const out = [];
    for (const s of (cost && cost.symbols) || []) {
        if (typeof s === "object" && "Colored" in s) {
            const c = s.Colored;
            if (!out.includes(c))
                out.push(c);
        }
    }
    return out;
}
// ---------------------------------------------------------------- zones
/** Lay `n` items across a row: shrink the stride until they fit. */
function rowLayout(n, cardW, x0, width, gap = 3) {
    if (n === 0)
        return { stride: cardW + gap, x0 };
    const stride = Math.max(10, Math.min(cardW + gap, Math.floor((width - cardW) / Math.max(1, n - 1))));
    return { stride, x0 };
}
/**
 * What makes two permanents the same row of the board, or `null` when this
 * one is its own card.
 *
 * The rule used to be "an untapped basic land with no counters", and
 * creatures never reached it at all — they were passed to `drawRow` one to
 * a group. So the one class of permanent that actually reaches large
 * counts, identical tokens, was the one class that never collapsed: 108
 * Zombies drew as 108 slivers 10px wide (issue #513).
 *
 * The key is everything the board can show about a permanent, so two cards
 * that share it are genuinely interchangeable to look at: anything with a
 * counter, damage, a shield, an attachment either way, a combat role or a
 * named card is its own card, and the rest group by what `drawPerm` and
 * `permBadges` would paint. That is the same rule the old one was a
 * special case of, so basic lands still stack exactly as before.
 */
export function stackKey(p, attachedTo) {
    if (p.attached_to !== null && p.attached_to !== undefined)
        return null;
    if (attachedTo.has(p.object_id))
        return null;
    if (p.counters && Object.values(p.counters).some(n => n))
        return null;
    if (p.damage_marked || p.regeneration_shields)
        return null;
    if (p.attacking || (p.blocking && p.blocking.length) || p.is_blocking || (p.blocked_by && p.blocked_by.length))
        return null;
    if (p.named_card)
        return null;
    return [
        p.name, p.tapped, p.is_token,
        // The engine's answer, which is already "no" for a non-creature and for
        // a creature with haste — the two cases this used to narrow by hand and
        // the badge did not (#604).
        p.affected_by_summoning_sickness,
        p.effective_power, p.effective_toughness, p.star_pt,
        (p.keywords || []).join(","), (p.protections || []).join(","), (p.restrictions || []).join(","),
        (p.card_types || []).join(","), (p.subtypes || []).join(","), (p.supertypes || []).join(","),
        // What the inspector says and what a click can do. A stack draws its
        // first card and offers only that card's verbs, so an Evil Twin copying
        // your Walking Corpse stacked with it as one "x2", and the ability the
        // copy granted itself was on no card a person could click (#722).
        p.is_copy, (p.colors || []).join(","), p.oracle_text,
        (p.granted_abilities || []).join("\n"), p.owner,
    ].join("|");
}
/**
 * What the page itself has pending on a permanent in the open prompt: an
 * attack mark and whom it attacks, a blocker assignment, the blocker being
 * placed, a mark in a set. None of it is in the view — the engine learns
 * of an attacker when the declaration is sent — so `stackKey` alone let
 * two Doomed Travelers stay one "x2" card after the first was marked: the
 * stack still showed that first one, the next click withdrew it, and the
 * second Traveler could not be reached at all (issue #573). A member that
 * that has any of it is drawn as its own card — the way `stackKey` treats
 * a declared attacker or blocker — so each copy can be marked and
 * withdrawn on its own, and the stack left behind offers the next one.
 */
function pendingKey(state, key) {
    const ui = state.ui;
    if (!ui)
        return "";
    const pending = ui.marked.includes(key)
        || (ui.assignments !== undefined && ui.assignments.has(key))
        || ui.selectedBlocker === key
        || (ui.badge !== undefined && ui.badge(key) !== null);
    return pending ? key : "";
}
/**
 * What a click on this permanent can do in the open menu. A stack draws
 * one member and hangs only that member's verbs on the card, so members
 * offered different things are different cards: once one Darkthicket Wolf
 * had used its once-a-turn pump, with the ability still on the stack and
 * its P/T not yet changed, the two Wolves were one "x2" card drawn as the
 * spent one, and the other's pump was on no card a person could click
 * (#748; #722 and #573 had the same shape from other causes). Whatever
 * per-object state changes the offer, the offer itself is what tells them
 * apart; identical lands are offered identical verbs and still stack.
 */
export function offerKey(ui, id) {
    if (!ui || ui.mode !== "menu" || !ui.verbs)
        return "";
    const verbs = ui.verbs.get(id);
    return verbs ? verbs.map(v => v.label).join("\n") : "";
}
/** Battlefield permanents of one controller, grouped into the two rows. */
function splitBoard(state, view, controller) {
    const mine = view.battlefield.filter(p => p.controller === controller);
    const attachedTo = new Set();
    for (const p of view.battlefield)
        if (p.attached_to !== null && p.attached_to !== undefined)
            attachedTo.add(p.attached_to);
    const group = (list) => {
        const out = [];
        const byKey = new Map();
        for (const p of list) {
            const base = stackKey(p, attachedTo);
            const k = base === null ? null : `${base}|${pendingKey(state, `o${p.object_id}`)}|${offerKey(state.ui, p.object_id)}`;
            const g = k === null ? undefined : byKey.get(k);
            if (g)
                g.push(p);
            else {
                const ng = [p];
                if (k !== null)
                    byKey.set(k, ng);
                out.push(ng);
            }
        }
        return out;
    };
    const creatures = group(mine.filter(p => p.card_types.includes("Creature")));
    const groups = group(mine.filter(p => !p.card_types.includes("Creature")));
    // Non-lands first, then lands.
    groups.sort((a, b) => Number(a[0].card_types.includes("Land")) - Number(b[0].card_types.includes("Land")));
    return { creatures, groups };
}
function drawRow(ctx, hits, state, all, y) {
    const width = BOARD_W - 12;
    const { stride, x0 } = rowLayout(all.length, CARD.w, 6, width);
    // The stride bottoms out at 10px and nothing used to cap the row, so past
    // that point cards were simply drawn at ever-larger x: at 108 tokens the
    // last one reached x=1117 in a 640px frame, 60 of them painted and then
    // covered by the side panel — invisible, and still answering clicks,
    // because the hit rectangles went in all the same (issue #513).
    //
    // What fits, fits; the rest are counted in the last slot. Nothing is
    // drawn past the pane and nothing off the pane pushes a hit.
    const fits = Math.floor((width - CARD.w) / stride) + 1;
    const overflow = all.length > fits;
    const items = overflow ? all.slice(0, Math.max(0, fits - 1)) : all;
    const draw = (item, i) => {
        const group = item.length > 1 ? item.map(q => q.object_id) : null;
        // In a pick or mark, a stack whose members are options should offer
        // a member that IS an option, not merely its first card. Members
        // already marked or assigned are split out by `pendingKey`, so the
        // option this finds is one the next click can still act on.
        let shown = item[0];
        if (group && state.ui && state.ui.isOption) {
            const opt = item.find(q => state.ui.isOption(`o${q.object_id}`));
            if (opt)
                shown = opt;
        }
        drawPerm(ctx, hits, state, shown, x0 + i * stride, y, group);
    };
    // A crowded row overlaps; the hovered card is drawn last so it is the
    // one on top and can be read.
    const hoveredKey = state.hover ? state.hover.key : null;
    let hovered = -1;
    items.forEach((item, i) => {
        if (hoveredKey && item.some(q => `o${q.object_id}` === hoveredKey)) {
            hovered = i;
            return;
        }
        draw(item, i);
    });
    if (hovered >= 0)
        draw(items[hovered], hovered);
    if (overflow) {
        const hidden = all.slice(items.length).reduce((n, g) => n + g.length, 0);
        const mx = x0 + items.length * stride;
        panel(ctx, mx, y, Math.min(CARD.w, BOARD_W - 6 - mx), CARD.h, "#241d2c", "#6a5a7a");
        text(ctx, `+${hidden}`, mx + 3, y + CARD.h / 2 - 4, { font: "8px PressStart", color: "#ffe080" });
    }
}
const STRIP_GAP = 10;
/**
 * A player strip's counts and floating mana, in the widest form that fits.
 *
 * The strip ran `Hand`, `Lib`, `GY`, `Exile`, `Cast` and `Pool` left to
 * right and clipped the last at the board's edge. The pool is the last and
 * the longest, so six kinds floating beside double-digit zones read "Pool
 * 2W 2U 2B 3R 2…": which mana was floating was shown nowhere on the page,
 * and nothing counted what was cut (#995). Before anything is clipped the
 * pool is written without spaces, then the labels are shortened; every
 * count and every kind of mana is kept in each form.
 */
export function stripParts(c, pool, fits, isYou = false) {
    const kinds = Object.entries(pool).filter(([, n]) => (n ?? 0) > 0).map(([k, n]) => `${n}${manaLetter(k)}`);
    const form = (short, sep) => {
        const out = [
            // Your own count opens your whole hand, as `h` does (#994's review).
            { text: short ? `H${c.hand}` : `Hand ${c.hand}`, zone: isYou ? "hand" : null },
            { text: short ? `L${c.library}` : `Lib ${c.library}`, zone: "library" },
            { text: short ? `GY${c.gy}` : `GY ${c.gy}`, zone: "graveyard" },
        ];
        if (c.exile)
            out.push({ text: short ? `Ex${c.exile}` : `Exile ${c.exile}`, zone: "exile" });
        if (c.cast)
            out.push({ text: short ? `Cast${c.cast}` : `Cast ${c.cast}`, zone: null });
        if (kinds.length)
            out.push({ text: `Pool ${kinds.join(sep)}`, zone: null });
        return out;
    };
    const forms = [form(false, " "), form(false, ""), form(true, "")];
    return forms.find(f => fits(f.map(p => p.text))) ?? forms[forms.length - 1];
}
function drawStrip(ctx, hits, state, y, pid, life, handSize, library, gy, exile, pool, isYou) {
    const key = `p${pid}`;
    const hl = highlightFor(state, key);
    ctx.fillStyle = hl ? HL[hl] : "#151218";
    ctx.fillRect(0, y, BOARD_W, 14);
    ctx.fillStyle = "#151218";
    ctx.fillRect(1, y + 1, BOARD_W - 2, 12);
    const heart = uiImage("life-heart");
    if (heart)
        ctx.drawImage(heart, 0, 0, heart.width, heart.height, 4, y + 1, 12, 12);
    const active = state.view.active_player === pid;
    const priority = state.view.priority_player === pid;
    text(ctx, String(life), 18, y + 3, { font: "8px PressStart", color: life <= 5 ? "#ff7060" : "#ffffff" });
    // Named with its seat number, so every `p0`/`p1` the engine's log and the
    // runner's game-over line use has a definition somewhere on screen. This
    // is #115's fix for the CLI's status bar, on the fourth surface — and the
    // surface where it matters most, because this viewer never sees the
    // runner's header line at all (issue #519).
    // Clipped to the space before the zone counts at x=150, like everything
    // else on the board.
    text(ctx, clip(ctx, `${isYou ? "You" : "Opponent"} (p${pid})${active ? " ★" : ""}${priority ? " ●" : ""}`, 98), 50, y + 3, { color: active ? "#ffe080" : "#c0b8c8" });
    // Spells this player cast this turn: a werewolf transforms at the next
    // upkeep on it, and no zone shows it (#832).
    const cast = ((state.view.spells_cast_this_turn || []).find(([p]) => p === pid) || [pid, 0])[1];
    const x0 = 150, room = BOARD_W - 4 - x0;
    ctx.font = "8px Silkscreen";
    const parts = stripParts({ hand: handSize, library, gy, exile, cast }, (pool && pool.mana) || {}, texts => texts.reduce((w, t) => w + ctx.measureText(t).width, 0) + STRIP_GAP * (texts.length - 1) <= room, isYou);
    let x = x0;
    for (const { text: whole, zone } of parts) {
        // Only a strip that fits in no form is clipped, at the board's edge
        // rather than painted into the side panel; stripParts has already
        // shortened the labels and the pool before that (#832, #995).
        if (x > BOARD_W - 24)
            break;
        const part = clip(ctx, whole, BOARD_W - 4 - x);
        ctx.font = "8px Silkscreen";
        const w = ctx.measureText(part).width;
        text(ctx, part, x, y + 3, { color: zone ? "#b0c0e0" : "#c0b8c8" });
        if (zone)
            hits.push({ x: x - 2, y, w: w + 4, h: 14, kind: "zone", zone, pid, onClick: () => {
                    state.overlay = state.overlay && state.overlay.zone === zone && state.overlay.pid === pid ? null : { zone, pid };
                } });
        x += w + STRIP_GAP;
    }
    hits.push({ x: 0, y, w: 140, h: 14, kind: "player", key, pid, onClick: clickFor(state, key) });
}
function drawBand(ctx, hits, state) {
    const y = ROWS.band;
    const view = state.view;
    ctx.fillStyle = "#120f16";
    ctx.fillRect(0, y, BOARD_W, 30);
    ctx.strokeStyle = "#3a3048";
    ctx.beginPath();
    ctx.moveTo(0, y + 0.5);
    ctx.lineTo(BOARD_W, y + 0.5);
    ctx.moveTo(0, y + 29.5);
    ctx.lineTo(BOARD_W, y + 29.5);
    ctx.stroke();
    // Turn and step tracker.
    text(ctx, `T${view.turn_number}`, 4, y + 3, { font: "8px PressStart", color: "#ffe080" });
    STEPS.forEach((s, i) => {
        const sx = 4 + i * 14, sy = y + 14;
        const on = view.step === s;
        ctx.fillStyle = on ? "#c9a84a" : "#2a2430";
        ctx.fillRect(sx, sy, 13, 12);
        text(ctx, STEP_SHORT[s], sx + 7, sy + 3, { align: "center", font: "7px Silkscreen", color: on ? "#101010" : "#9a90a0" });
    });
    // The flags and the effects in force share 40..176, short of the stack.
    // Drawn in turn, an effect was dropped whenever both flags were on — the
    // regular damage step after first-strike deaths, which is when Moonmist's
    // prevention matters — and a third effect vanished behind one "…" (#993).
    // So the row is fitted as a whole: the flags shorten before an effect
    // loses its name, and an effect that is not named is counted.
    ctx.font = "7px Silkscreen";
    const flagRow = bandFlagRow((s) => ctx.measureText(s).width, 176 - 40, !!view.first_strike_damage_step, 
    // What morbid reads, which nothing on the board shows once the log has
    // moved past the death (#832).
    !!view.creature_died_this_turn, 
    // An effect in force for the rest of the turn on no one permanent, by
    // its source: Moonmist's prevention was in the log only (#953).
    bandTurnEffects(view));
    let flagX = 40;
    for (const part of flagRow) {
        const t = clip(ctx, part.text, 176 - flagX, "7px Silkscreen");
        text(ctx, t, flagX, y + 3, { color: part.color, font: "7px Silkscreen" });
        ctx.font = "7px Silkscreen";
        flagX += ctx.measureText(t).width + 6;
    }
    // The stack: the top (next to resolve) on the left, as the view lists it.
    const sx0 = 180;
    text(ctx, view.stack.length ? "STACK →" : "stack empty", sx0, y + 2, { color: "#8a8090", font: "7px Silkscreen" });
    // Whose turn, which step, and the last two things that happened.
    const mine = view.active_player === view.you;
    text(ctx, bandTurnLine(ctx, mine, view.step), BAND_X, y + 2, { font: "7px Silkscreen", color: mine ? "#ffe080" : "#c0b0d0" });
    bandLogLines(state).forEach((l, i) => text(ctx, clip(ctx, engineLine(state, l), BAND_W, "7px Silkscreen"), BAND_X, y + 12 + i * 8, { font: "7px Silkscreen", color: "#8a8898" }));
    // The chips stop short of the turn line at BAND_X. A sixth drew over
    // "YOUR TURN" and the log lines, and past eleven they ran off the board,
    // with nothing counting what could not be seen (#991). When they do not
    // all fit, the last place is a "+N" chip that opens the whole stack.
    const shown = stackChipsShown(view.stack.length);
    if (shown < view.stack.length) {
        const x = sx0 + shown * 28, sy = y + 9;
        const hidden = view.stack.length - shown;
        // A hidden entry the question offers lights the chip that reaches it.
        // In the colour of the strongest it carries: a hidden target already
        // chosen reads as chosen, not as one more option (#991's review).
        const carried = view.stack.slice(shown).map((item, j) => highlightFor(state, stackChipKey(item, shown + j)));
        const hl = ["target", "selected", "marked", "option", "verb"].find(h => carried.includes(h)) ?? null;
        const hovered = state.hover !== null && state.hover.kind === "zone" && state.hover.zone === "stack";
        ctx.fillStyle = hl ? HL[hl] : hovered ? "#d0c8e0" : "#5a5068";
        ctx.fillRect(x - 1, sy - 1, 26, 22);
        ctx.fillStyle = "#201828";
        ctx.fillRect(x, sy, 24, 20);
        text(ctx, `+${hidden}`, x + 12, sy + 6, { align: "center", font: "7px Silkscreen", color: "#ffe080" });
        hits.push({ x: x - 1, y: sy - 1, w: 26, h: 22, kind: "zone", zone: "stack", pid: view.you, onClick: () => {
                state.overlay = state.overlay && state.overlay.zone === "stack" ? null : { zone: "stack", pid: view.you };
            } });
    }
    view.stack.slice(0, shown).forEach((item, i) => {
        const key = stackChipKey(item, i);
        const x = sx0 + i * 28, sy = y + 9;
        const hovered = state.hover !== null && state.hover.key === key;
        const hl = highlightFor(state, key);
        ctx.fillStyle = hl ? HL[hl] : hovered ? "#d0c8e0" : item.controller === view.you ? "#6a5a8a" : "#8a5a5a";
        ctx.fillRect(x - 1, sy - 1, 26, 22);
        ctx.fillStyle = "#201828";
        ctx.fillRect(x, sy, 24, 20);
        drawArt(ctx, x + 2, sy + 2, 16, 12, item.name, [], false);
        // The spell or ability resolving now is marked R, not given a place in
        // the queue (#766, #833).
        // The waiting entries still count from 1 under it.
        const queued = i + 1 - (view.stack[0]?.resolving ? 1 : 0);
        text(ctx, item.resolving ? "R" : String(queued), x + 20, sy + 12, { align: "center", font: "6px Silkscreen", color: "#ffe080" });
        // A spell's key stays `o<id>` so it is still clickable as a target; the
        // slot is what says WHICH stack item this chip is, since an ability's id
        // names its source and a trigger's names nothing (issue #527).
        hits.push({ x: x - 1, y: sy - 1, w: 26, h: 22, kind: "stack", key, id: item.object_id, stackIndex: i, onClick: clickFor(state, key) });
    });
}
/**
 * The band's two log lines: what has happened since the page last stopped
 * for the player, not simply the last two things in the log.
 *
 * The page answers by itself every decision whose only actions are a pass
 * and a concede — rightly, there is nothing to decide — so the interval
 * between two frames a person actually reads is not one priority but
 * however many in a row they had no play for. A whole opposing turn fits
 * inside one. Anchored to `slice(-2)`, the band then reported that
 * interval as "the opponent drew a card and attacked", with the Doom Blade
 * that killed your only creature three lines further back; across four
 * driven games, 113 of 276 prompts (41%) arrived with more new lines than
 * the band could show (issue #523).
 *
 * Two rows is what the 30px band has, so when the interval does not fit
 * the band says the line in it that matters most (`bandHeadline`), how
 * much else there was, and where it ended. The count is the signal that the
 * `l` drawer is worth opening; there is no room on this line to say so in
 * words.
 */
/** The band's name for each effect in force this turn: its source, the part of the sentence before the colon (#953). */
/** The band's flag row, fitted to `room` as a whole (#993): the full
 *  words if they fit; then the flags shortened; then the first effect named
 *  and the rest counted; then the effects only counted. The last choice
 *  that is still too wide is clipped by the caller. Pure, for a test. */
export function bandFlagRow(measure, room, firstStrike, died, effects) {
    const FS = "#e0c0a0", DIED = "#e09080", FX = "#a0c0e0";
    const flags = (short) => [
        ...(firstStrike ? [{ text: short ? "1st str" : "first strike", color: FS }] : []),
        ...(died ? [{ text: short ? "died" : "creature died", color: DIED }] : []),
    ];
    const fx = (shape) => {
        if (effects.length === 0)
            return [];
        if (shape === 0)
            return [{ text: effects.join(" "), color: FX }];
        if (shape === 1 && effects.length > 1)
            return [{ text: `${effects[0]} +${effects.length - 1}`, color: FX }];
        return [{ text: effects.length === 1 ? "1 in force" : `${effects.length} in force`, color: FX }];
    };
    const width = (row) => row.reduce((w, p) => w + measure(p.text), 0) + 6 * Math.max(0, row.length - 1);
    const tries = [
        [...flags(false), ...fx(0)], [...flags(true), ...fx(0)],
        [...flags(true), ...fx(1)], [...flags(true), ...fx(2)],
    ];
    return tries.find(r => width(r) <= room) ?? tries[tries.length - 1];
}
export function bandTurnEffects(view) {
    return (view.turn_effects || []).map(e => e.split(":")[0]);
}
export function bandLogLines(state) {
    const log = state.view.display_log;
    const fresh = log.slice(state.logSince ?? 0);
    if (fresh.length === 0)
        return log.slice(-2);
    if (fresh.length <= 2)
        return fresh;
    // The second row is the interval's last line, unless something else was
    // done to you after the headline: two removals in one unseen run named
    // the first and gave the second's slot to your own draw (#975).
    const head = bandHeadline(state, fresh.slice(0, -1));
    const after = fresh.slice(fresh.indexOf(head) + 1);
    const second = [...after].reverse().find(l => doneToYou(state, l)) ?? fresh[fresh.length - 1];
    return [head, `+${fresh.length - 2} · ${second}`];
}
/** A line an opponent wrote that names you or something of yours. */
function doneToYou(state, l) {
    const you = state.view.you;
    const m = /^p(\d+)\b/.exec(l);
    if (!m || Number(m[1]) === you)
        return false;
    return lineAboutYou(state, l);
}
/** Whether a log line names you, or an object you own or control. */
function lineAboutYou(state, l) {
    const you = state.view.you;
    const yours = (id) => {
        const e = state.index.get(id);
        return e !== undefined && (e.owner === you || e.obj.owner === you || e.obj.controller === you);
    };
    return new RegExp(`\\bp${you}\\b`).test(l) || [...l.matchAll(/#(\d+)/g)].some(m => yours(Number(m[1])));
}
/**
 * Which line of an interval the band leads with, when it cannot show them
 * all: the first line an opponent wrote that names you or something of
 * yours ("p1 cast Swords to Plowshares (#70) targeting Goblin Piker (#24)");
 * failing that, the first thing an opponent chose to do (a cast, an
 * attack), then any line of theirs (a land, a draw); failing that, a line
 * nobody wrote that is not about yours (a turn banner); failing that, the
 * first line.
 *
 * It used to be the interval's first line, and the interval is measured
 * from the frame the person answered, so that line was nearly always the
 * echo of their own answer: "You tapped Mountain for mana" / "+17 · You
 * drew a card", with the Swords to Plowshares that exiled their Goblin
 * Piker inside the 17. In one driven game 23 of 36 such frames led with
 * the person's own tap, play or cast, and five hid the removal of one of
 * their creatures — the case #523 was filed for (#847). What an opponent
 * did to you is the news; what you did, you know.
 */
export function bandHeadline(state, lines) {
    const you = state.view.you;
    const author = (l) => { const m = /^p(\d+)\b/.exec(l); return m ? Number(m[1]) : null; };
    // An opponent's line, which a turn banner or an "X resolved" is not: a
    // line with no author counted as one (null !== you), and came first, so
    // "── Turn 5 (p1) ──" or your own "Coral Merfolk resolved" led an
    // interval holding the opponent's Doom Blade (#1026).
    const theirs = (l) => { const a = author(l); return a !== null && a !== you; };
    // What they chose to do, over what every turn holds.
    const routine = /^p\d+ (drew|tapped|played|passed)\b/;
    return lines.find(l => doneToYou(state, l))
        ?? lines.find(l => theirs(l) && !routine.test(l) && !lineAboutYou(state, l))
        ?? lines.find(l => theirs(l) && !lineAboutYou(state, l))
        ?? lines.find(l => author(l) === null && !lineAboutYou(state, l))
        ?? lines[0];
}
/** Lines from each stack item to what it targets. */
function stackLines(ctx, hits, state) {
    const view = state.view;
    if (!view.stack.length)
        return;
    const rectOf = (key) => hits.find(h => h.key === key && (h.kind === "perm" || h.kind === "stack" || h.kind === "player" || h.kind === "hand"));
    view.stack.forEach((item, i) => {
        // An ability's chip shares its key with the source permanent, so
        // `rectOf` would draw the arrow from whichever was pushed first. The
        // slot names the chip (issue #527).
        // An entry the band has no chip for draws from the "+N" chip that
        // stands for it (#991's review). The stack overlay, drawn after,
        // covers these when it is open.
        const more = hits.find(h => h.kind === "zone" && h.zone === "stack");
        const from = hits.find(h => h.kind === "stack" && h.stackIndex === i) ?? more;
        if (!from)
            return;
        for (const t of item.targets) {
            const key = typeof t === "object" ? ("Object" in t ? `o${t.Object}` : `p${t.Player}`) : null;
            const onStack = key !== null && view.stack.some((it, j) => stackChipKey(it, j) === key);
            // A card behind the hand row's "+N" slot is drawn to from the slot
            // (#994's review), as a hidden stack entry is from the stack's.
            const inHand = key !== null && view.your_hand.some(c => `o${c.object_id}` === key);
            // The slot, not your strip's "Hand N", which opens the same zone.
            const handMore = inHand ? hits.find(h => h.kind === "zone" && h.zone === "hand" && h.more) : undefined;
            const to = key ? rectOf(key) ?? (onStack ? more : handMore) : null;
            if (!to)
                continue;
            // The chip's own key: an ability's is its slot (#807), so hovering its
            // source permanent no longer lights the ability's arrow either.
            const hovered = state.hover !== null && state.hover.key === stackChipKey(item, i);
            ctx.strokeStyle = hovered ? "#ffe080" : item.controller === view.you ? "rgba(160,140,220,0.8)" : "rgba(220,120,120,0.8)";
            ctx.lineWidth = 1;
            ctx.beginPath();
            ctx.moveTo(Math.round(from.x + from.w / 2) + 0.5, Math.round(from.y + from.h / 2) + 0.5);
            ctx.lineTo(Math.round(to.x + to.w / 2) + 0.5, Math.round(to.y + to.h / 2) + 0.5);
            ctx.stroke();
            ctx.fillStyle = ctx.strokeStyle;
            ctx.fillRect(Math.round(to.x + to.w / 2) - 2, Math.round(to.y + to.h / 2) - 2, 4, 4);
        }
    });
}
/** The end of the game, over the board. */
/**
 * Who won, in the page's own words, from the runner's headline.
 *
 * `mtg-runner` builds "Game over! p0 (red-green) wins!" — deliberately, so
 * a mirror match can say which seat did which (#251) — and a person who
 * opened a URL has never been told which seat they are. A narrow parse of
 * the one line whose shape the runner controls, with no headline at all
 * when it does not match, rather than a rewrite that would turn "p0 wins!"
 * into "you wins!" (issue #519).
 */
export function outcomeHeadline(state, summary) {
    const won = /^Game over!\s+p(\d+)\b/.exec(summary);
    if (won)
        return Number(won[1]) === state.view.you ? "YOU WIN" : "OPPONENT WINS";
    if (/^Game over! It's a draw!/.test(summary))
        return "A DRAW";
    return null;
}
/**
 * Whether the game-over box is drawn over the board. It dims the board and
 * sits over the phase strip, the log band and most of your own row, and the
 * runner is gone a moment after the game ends, so this frame is the last
 * view of the game a person gets; the box used to be drawn every frame with
 * no way past it (#712). The same result is printed in the panel, so once
 * put away — any click, Escape or Enter — it stays away.
 */
export function showsGameOverBox(state) {
    return !!state.gameOver && !state.gameOverDismissed;
}
export const GAME_OVER_DISMISS_HINT = "click or Esc to see the final board";
function gameOverScreen(ctx, state) {
    if (!state.gameOver || !showsGameOverBox(state))
        return;
    ctx.fillStyle = "rgba(0,0,0,0.6)";
    ctx.fillRect(0, 0, BOARD_W, H);
    const w = 360, x = (BOARD_W - w) / 2;
    const headline = outcomeHeadline(state, state.gameOver);
    const lines = engineLine(state, state.gameOver).split("\n").flatMap(l => wrap(ctx, l, w - 24, "8px Silkscreen"));
    const h = 56 + (headline ? 14 : 0) + lines.length * 11, y = (H - h) / 2;
    texturedPanel(ctx, x, y, w, h);
    text(ctx, "GAME OVER", x + w / 2, y + 10, { align: "center", font: "8px PressStart", color: "#ffe080" });
    let ly = y + 28;
    if (headline) {
        text(ctx, headline, x + w / 2, ly, { align: "center", font: "8px PressStart", color: "#ffffff" });
        ly += 14;
    }
    lines.forEach((l, i) => text(ctx, l, x + w / 2, ly + i * 11, { align: "center" }));
    text(ctx, GAME_OVER_DISMISS_HINT, x + w / 2, ly + lines.length * 11 + 4, { align: "center", font: "7px Silkscreen", color: "#a8a0b0" });
}
// --------------------------------------------------------------- panel
/**
 * The inspector's power/toughness lines: the effective box, and the printed
 * one under it when they differ.
 *
 * A star-P/T creature's printed box is filled in by a characteristic-
 * defining ability (CR 604.3), and the `0` the card data carries for it is
 * a sentinel the engine's own `prints_star_pt` says "must never be shown as
 * one". Sturmgeist with four cards in hand used to read `4/4` over
 * `(printed 0/0)`; `star_pt` was in the view the page was handed and was
 * read nowhere on it. The CLI has printed the star form here since #267
 * (issue #526).
 */
export function inspectorPt(o) {
    if (o.effective_power !== undefined && o.effective_power !== null) {
        const live = `${o.effective_power}/${o.effective_toughness}${o.damage_marked ? ` ${o.damage_marked} dmg` : ""}`;
        if (o.star_pt)
            return [live, "(printed */*)"];
        if (o.printed_power === undefined || o.printed_power === null)
            return [live];
        if (o.printed_power === o.effective_power && o.printed_toughness === o.effective_toughness)
            return [live];
        return [live, `(printed ${o.printed_power}/${o.printed_toughness})`];
    }
    // A card with no object (a name a card-name choice offers, #846) prints
    // its */* as the card does.
    if (o.star_pt)
        return ["*/*"];
    if (o.power !== undefined && o.power !== null)
        return [`${o.power}/${o.toughness}`];
    return [];
}
/**
 * Every fact the inspector states about `e`, in the order it states
 * them.
 *
 * Separated from the drawing so the contract can be read, and tested,
 * without a canvas. The reference list of what a player is entitled to
 * know about a permanent is `CliPlayer::paint_permanent_detail`; this is
 * the same list on the fourth surface.
 */
/**
 * The engine's `CounterType::label`, by the serde key the view sends. The
 * inspector printed the key itself — "2 PlusOnePlusOne counters" — which
 * is #363's Debug-named keywords again, for counters (#723).
 * `gui_protocol.rs` holds this table to the engine's labels.
 */
const COUNTER_LABEL = {
    PlusOnePlusOne: "+1/+1", MinusOneMinusOne: "-1/-1", Loyalty: "loyalty",
    Slime: "slime", Study: "study", Hatchling: "hatchling",
};
export function counterFact(kind, n) {
    return `${n} ${COUNTER_LABEL[kind] ?? kind.toLowerCase()} counter${n > 1 ? "s" : ""}`;
}
export function inspectorFacts(state, e) {
    const o = e.obj;
    const out = [];
    // Whether this is a token decides what can be done with it after it dies:
    // CR 111.7 makes it cease to exist, so no recursion ever gets it back and
    // a graveyard count that includes it is wrong. The board rows of both
    // interactive surfaces carry it and neither detail view did — the page's
    // only signal was a 2px stripe on the board card (issue #534).
    if (o.is_token)
        out.push("Token");
    else if (o.is_copy)
        out.push("Copy");
    // Whose card it is, when not its controller's: what a control effect
    // ending gives it back to (CR 611.2b) and whose graveyard it goes to (CR
    // 404.1). #722 drew a stolen card apart from its controller's own, and
    // nothing on the page said why (#740; the terminal's detail page and the
    // LLM board say it too).
    if (e.zone === "battlefield" && o.owner !== undefined && o.controller !== undefined && o.owner !== o.controller) {
        out.push(`Owner: ${playerLabel(state, o.owner)}`);
    }
    // Colour (CR 105.2) is what intimidate reads (CR 702.13a), and a
    // transformed face has no mana cost, so without this line it is
    // obtainable from nothing on screen. "Colorless" is the whole answer for
    // Galvanic Juggernaut (CR 105.2c), so it is said out loud (issue #525,
    // #357 on the fourth surface).
    if (o.colors)
        out.push(`Color: ${o.colors.length ? o.colors.join(", ") : "Colorless"}`);
    if (o.keywords && o.keywords.length)
        out.push(keywordLine(o.keywords));
    if (o.counters)
        for (const [k, n] of Object.entries(o.counters))
            if (n)
                out.push(counterFact(k, n));
    // The count, not just a badge. A shield is spent one per destruction
    // (CR 701.15a), so six of them and one of them are different boards —
    // and the board's `R` badge carries no number and is 8th of the badges
    // `drawPerm` slices to three, so it is often not on screen at all
    // (issue #525, #468 on the fourth surface).
    if (o.regeneration_shields)
        out.push(`${o.regeneration_shields} regeneration shield${o.regeneration_shields > 1 ? "s" : ""}`);
    // What on the battlefield has dealt it damage this turn, marked or since
    // regenerated away: Abattoir Ghoul's trigger reads it when it dies (#932).
    // A spell that dealt damage is gone, and is not named; a planeswalker's
    // sources are recorded too, and nothing reads them.
    const dealtBy = ((o.card_types || []).includes("Creature") ? o.damaged_by || [] : [])
        .filter(id => state.view.battlefield.some(p => p.object_id === id)).map(id => nameOf(state, id));
    if (dealtBy.length)
        out.push(`Damaged this turn by ${dealtBy.join(" and ")}`);
    // Homicidal Brute's end step reads the attack; a spent once-each-turn
    // ability is a row the menu stopped offering (#954). An attacker still in
    // combat says "Attacking" below.
    if (e.zone === "battlefield" && o.attacked_this_turn && !o.attacking)
        out.push("Attacked this turn");
    if (e.zone === "battlefield" && o.once_per_turn_used)
        out.push("Once-per-turn ability used this turn");
    if (o.attached_to !== undefined && o.attached_to !== null)
        out.push(`Attached to ${nameOf(state, o.attached_to)}`);
    // And the other direction, which is the one #83 is about: hovering the
    // Equipment said "Attached to Sturmgeist" while hovering the Sturmgeist
    // said nothing about the Equipment.
    const attachments = state.view.battlefield.filter(p => p.attached_to === o.object_id).map(p => p.name);
    if (attachments.length)
        out.push(`Equipped/enchanted with: ${attachments.join(", ")}`);
    if (o.attached_to_player !== undefined && o.attached_to_player !== null)
        out.push(`Enchants ${playerLabel(state, o.attached_to_player)}`);
    if (o.attacking === "Nothing")
        out.push("Attacking nothing, its planeswalker gone: no combat damage unblocked");
    else if (o.attacking)
        out.push("Attacking " + ("Player" in o.attacking ? playerLabel(state, o.attacking.Player) : nameOf(state, o.attacking.Planeswalker)));
    if (o.blocking && o.blocking.length)
        out.push("Blocking " + o.blocking.map(id => nameOf(state, id)).join(", "));
    else if (o.is_blocking)
        out.push("Blocking nothing: its attacker left combat, so it deals no combat damage");
    if (o.blocked_by && o.blocked_by.length)
        out.push("Blocked by " + o.blocked_by.map(id => nameOf(state, id)).join(", "));
    else if (o.attacking && o.blocked)
        out.push("Blocked: its blockers left combat, so it deals no combat damage unless it has trample");
    for (const p of o.protections || [])
        out.push(p);
    for (const r of o.restrictions || [])
        out.push(r);
    if (o.affected_by_summoning_sickness)
        out.push("Summoning sick");
    if (o.named_card)
        out.push(`Named: ${o.named_card}`);
    // Whose ability this is. A trigger is not an object, so its `object_id`
    // is a placeholder and the chip carries nothing that says which of several
    // same-named permanents it fired from (issue #555, #527 on the slot).
    if (e.zone === "stack" && o.source_id !== undefined && o.source_id !== null
        && o.source_id !== o.object_id) {
        out.push(`Source: ${nameOf(state, o.source_id)} (#${o.source_id})`);
    }
    if (o.targets && o.targets.length)
        out.push("Targets: " + o.targets.map(t => targetLabel(state, t)).join(", "));
    if (o.x_value !== undefined && o.x_value !== null)
        out.push(`X = ${o.x_value}`);
    if (e.zone !== "battlefield" && e.zone !== "hand" && e.zone !== "named")
        out.push(`In ${e.zone}`);
    return out;
}
/**
 * What the inspector is about: the thing hovered, else the thing selected.
 *
 * A stack chip is read off the slot it was drawn for rather than by id. An
 * activated ability carries its SOURCE permanent's id and a trigger carries
 * `ObjectId(0)`, so by id a chip resolves to the permanent on the
 * battlefield or to nothing at all — which is how hovering a Ghoulcaller's
 * Bell showed "Ghoulcaller's Bell ability / IN STACK" and none of the
 * permanent (issue #527).
 */
export function inspecting(state) {
    const h = state.hover;
    if (h && h.kind === "stack" && h.stackIndex !== undefined) {
        const item = state.view.stack[h.stackIndex];
        return item ? { obj: item, zone: "stack", owner: item.controller } : undefined;
    }
    const hoverId = h ? objectOfKey(h.key) : null;
    if (hoverId !== null)
        return state.index.get(hoverId);
    // A row that names a card in no zone — one of the names a card-name choice
    // offers — is read off the card the view carries for it (#846).
    const named = h && h.cardName ? (state.view.nameable_cards || {})[h.cardName] : undefined;
    if (named)
        return { obj: { object_id: 0, ...named }, zone: "named", owner: null };
    return state.selected !== null ? state.index.get(state.selected) : undefined;
}
/**
 * A double-faced card's other face (CR 712.2): the back of a front-up card,
 * the front of a transformed one. The inspector showed only the face up, so
 * hovering a Delver of Secrets said "transform this creature" and nothing of
 * what it becomes (#785). A copy of a face is keyed by its own card and has
 * none.
 */
export function otherFace(state, o) {
    // A trigger has no card of its own (`card_id` 0): Delver's upkeep trigger
    // is read off the permanent it fired from, which is what transforms.
    let card = o;
    if (!o.card_id && o.source_id !== undefined && o.source_id !== null) {
        // Wherever the source is now: a trigger stays on the stack after its
        // source dies or is exiled in response (CR 113.7a), and still has a
        // face it is not (#989).
        const src = state.view.battlefield.find(p => p.object_id === o.source_id)
            || (state.view.graveyards || []).flatMap(([, cs]) => cs).find(c => c.object_id === o.source_id)
            || (state.view.exile || []).find(c => c.object_id === o.source_id);
        if (src)
            card = src;
    }
    // A card the seat is shown in no zone of its own (a hand Night Terrors
    // reveals) comes by its name, and is seen from both sides as well (CR
    // 712.4).
    const all = state.view.double_faces || {};
    const faces = card.card_id === undefined || card.card_id === null
        ? Object.values(all).find(f => f[0].name === card.name)
        : all[String(card.card_id)];
    if (!faces)
        return null;
    // An ability on the stack belongs to the face it came from, and the view
    // sends that face's text (#989): the other face is the one whose text it
    // is not, whichever face its source shows now. Read off the source, a
    // Homicidal Brute's end-step trigger showed Civilized Scholar twice.
    const onStack = o.source_id !== undefined && o.source_id !== null;
    if (onStack && o.oracle_text) {
        if (o.oracle_text === faces[0].oracle_text)
            return faces[1];
        if (o.oracle_text === faces[1].oracle_text)
            return faces[0];
    }
    if (card.name === faces[0].name)
        return faces[1];
    if (card.name === faces[1].name)
        return faces[0];
    return null;
}
/**
 * The inspector's title for `o`: its name, without engine ids. A trigger's
 * name says which creature it is for — "Rakish Heir's triggered ability (put
 * a +1/+1 counter on Stromkirk Noble (#40))" — so that two of one watcher's
 * triggers do not read alike (#835), and the page shows no ids (#694).
 */
export function inspectorTitle(o) {
    return withoutIds(o.name);
}
function inspector(ctx, state, x, y, w) {
    const e = inspecting(state);
    if (!e) {
        text(ctx, "Hover a card to read it.", x + 4, y + 4, { color: "#7a7280" });
        return y + 16;
    }
    const o = e.obj;
    const colors = o.colors || colorsOfCost(o.cost);
    drawArt(ctx, x + 4, y + 4, ART_L.w, ART_L.h, o.name, colors, !!o.is_token);
    let ty = y + 4;
    const tx = x + 4 + ART_L.w + 4, tw = w - (ART_L.w + 12);
    for (const l of wrapCapped(ctx, inspectorTitle(o), tw, "8px PressStart", 3)) {
        text(ctx, l, tx, ty, { font: "8px PressStart", color: "#ffffff" });
        ty += 10;
    }
    if (o.cost) {
        manaDots(ctx, o.cost, tx, ty);
        ty += 10;
    }
    const typeLine = [...(o.supertypes || []), ...(o.card_types || [])].join(" ") + ((o.subtypes && o.subtypes.length) ? " — " + o.subtypes.join(" ") : "");
    for (const l of wrapCapped(ctx, typeLine, tw, "7px Silkscreen", 2)) {
        text(ctx, l, tx, ty, { font: "7px Silkscreen", color: "#b0b8c8" });
        ty += 8;
    }
    const pt = inspectorPt(o);
    // `tw`, not the canvas: these two share their row with nothing, but the
    // rule the name one line above obeys is the pane's, not the screen's.
    if (pt.length) {
        text(ctx, pt[0], tx, ty, { font: "8px PressStart", color: "#e0f0ff", maxW: tw });
        ty += 10;
    }
    if (pt.length > 1) {
        text(ctx, pt[1], tx, ty, { font: "7px Silkscreen", color: "#8a8090", maxW: tw });
        ty += 8;
    }
    ty = Math.max(ty, y + 4 + ART_L.h + 4);
    const facts = inspectorFacts(state, e);
    for (const f of facts)
        for (const l of wrapCapped(ctx, f, w - 8, "7px Silkscreen", 2)) {
            text(ctx, l, x + 4, ty, { font: "7px Silkscreen", color: "#d0c8a0" });
            ty += 8;
        }
    const oracle = [o.oracle_text || "", ...(o.granted_abilities || [])].filter(Boolean).join("\n");
    const other = otherFace(state, o);
    const maxLines = Math.max(0, Math.floor((y + 200 - ty) / 9));
    // The other face keeps a few lines of the pane: its name and the start of
    // its text, rather than being pushed out by a long face-up text.
    const ownLines = other ? Math.max(1, maxLines - 4) : maxLines;
    for (const l of wrapCapped(ctx, oracle, w - 8, "8px Silkscreen", ownLines)) {
        text(ctx, l, x + 4, ty, { color: "#e8e0d0" });
        ty += 9;
    }
    if (other) {
        const left = Math.max(0, Math.floor((y + 200 - ty) / 9));
        if (left > 0) {
            text(ctx, clip(ctx, `Other face: ${other.name}`, w - 8, "7px Silkscreen"), x + 4, ty + 1, { font: "7px Silkscreen", color: "#a0d0e0" });
            ty += 9;
            for (const l of wrapCapped(ctx, other.oracle_text, w - 8, "8px Silkscreen", left - 1)) {
                text(ctx, l, x + 4, ty, { color: "#b8c8d0" });
                ty += 9;
            }
        }
    }
    return ty;
}
/** The most lines the waiting line ("Opponent is thinking", or why the
 * opponent is not) wraps to in the prompt panel. */
export const WAITING_LINES = 6;
/** The width the prompt panel wraps its lines to. */
export const PROMPT_TEXT_W = W - PANEL_X - 4 - 4 - 8;
function promptArea(ctx, hits, state, x, y, w, h) {
    texturedPanel(ctx, x, y, w, h);
    const ui = state.ui;
    let ty = y + 6;
    x += 2;
    w -= 4;
    // The table is over (#824): said in place of everything else.
    if (state.closed) {
        // The reason is the host's or the signal's words: what room the panel has (#1034's review).
        const room = Math.max(4, Math.floor((y + h - 6 - ty) / 9));
        for (const l of wrapCapped(ctx, `The table is closed: ${state.closed}.`, w - 8, "8px Silkscreen", room)) {
            text(ctx, l, x + 4, ty, { color: "#ff9080" });
            ty += 9;
        }
        return;
    }
    if (state.gameOver) {
        const headline = outcomeHeadline(state, state.gameOver);
        if (headline) {
            text(ctx, headline, x + 4, ty, { font: "8px PressStart", color: "#ffffff" });
            ty += 11;
        }
        // Between a match's games the table's line is what to do next ("Before
        // game 2: sideboard where you drafted"): drawn here, ahead of the
        // result, because the box stays up until the next game starts (#879).
        // The longest the server sends takes four lines at this width.
        if (state.matchLine)
            for (const l of wrapCapped(ctx, state.matchLine, w - 8, "8px Silkscreen", 5)) {
                text(ctx, l, x + 4, ty, { color: "#a0d0e0" });
                ty += 9;
            }
        // The result takes what room is left in the panel, not a fixed eight
        // lines: with the table's line above it, eight ran into the log.
        const room = Math.max(1, Math.min(8, Math.floor((y + h - 6 - ty) / 9)));
        for (const l of wrapCapped(ctx, engineLine(state, state.gameOver), w - 8, "8px Silkscreen", room)) {
            text(ctx, l, x + 4, ty, { color: "#ffe080" });
            ty += 9;
        }
        return;
    }
    if (!state.decision) {
        const dots = ".".repeat(1 + Math.floor(Date.now() / 400) % 3);
        // A closed page on the other side is not an opponent thinking (#822).
        const waiting = !state.connected ? "Connecting…"
            : state.conceding === "said" ? "You concede: the game is ending."
                : state.conceding === "asked" ? "Concede the game?"
                    : state.opponentAway ?? `Opponent is thinking${dots}`;
        // A concede is taken while the opponent decides (CR 104.3a). The lines
        // above it get the room that is left, as at a question.
        const offers = state.connected && state.concede ? waitingButtons(state, state.concede) : [];
        let below = y + h - 18;
        for (const b of offers.slice().reverse()) {
            button(ctx, hits, x + 4, below, w - 8, 13, b.label, b.run);
            below -= 15;
        }
        const foot = offers.length > 0 ? below + 13 : y + h - 6;
        // Up to six lines: three were sized for "Opponent is thinking", and
        // cut the table's "<name>'s game page is closed: the game waits for
        // them to open it again" before its last word (#1035).
        for (const l of wrapCapped(ctx, waiting, w - 8, "8px Silkscreen", WAITING_LINES)) {
            text(ctx, l, x + 4, ty, { color: state.opponentAway ? "#ff9080" : "#b0a8c0" });
            ty += 9;
        }
        // Which game this is, and the score: a person back at the page could
        // not tell (#855).
        if (state.matchLine) {
            text(ctx, clip(ctx, state.matchLine, w - 8, "7px Silkscreen"), x + 4, ty, { font: "7px Silkscreen", color: "#a0d0e0" });
            ty += 9;
        }
        const standing = standingModes(state);
        if (standing) {
            text(ctx, clip(ctx, standing, w - 8, "7px Silkscreen"), x + 4, ty + 1, { font: "7px Silkscreen", color: "#ffe080" });
            ty += 9;
        }
        // A notice said while waiting ("Answered in another tab.", a key
        // pressed during the opponent's turn) was drawn nowhere until the next
        // question, then under it (#1012). It is drawn here, in what room the
        // panel has.
        if (state.notice) {
            const room = Math.max(1, Math.floor((foot - ty) / 8));
            for (const l of wrapCapped(ctx, state.notice, w - 8, "7px Silkscreen", Math.min(4, room))) {
                text(ctx, l, x + 4, ty, { font: "7px Silkscreen", color: "#ff9080" });
                ty += 8;
            }
        }
        return;
    }
    const standing = standingModes(state);
    if (standing) {
        text(ctx, clip(ctx, standing, w - 8, "7px Silkscreen"), x + 4, ty, { font: "7px Silkscreen", color: "#ffe080" });
        ty += 9;
    }
    const title = ui ? ui.title : "";
    // What is drawn here grows downwards and the buttons are anchored at the
    // foot, so the lines that can be long — the question beside a modal, the
    // X plan, the summary — get only the room left above the buttons, after
    // the hint and the notice have theirs: a tall inspector or the open log
    // shrinks the panel, and a six-line plan ran under Confirm (#938's
    // review). `floor` is the top of the highest button.
    const buttonCount = ((ui && ui.buttons) || []).length;
    const floor = y + h - 18 - 15 * Math.max(0, buttonCount - 1) - 2;
    const hintLines = ui && ui.hint ? wrapCapped(ctx, ui.hint, w - 8, "7px Silkscreen", 3) : [];
    const markRow = ui && ui.mode === "mark" ? 9 : 0;
    // The rows drawn below (none beside a modal, which has its own), so a long
    // notice leaves one row and its pager above the buttons (#973's review).
    const panelHasRows = !(ui && (ui.mode === "list" || ui.mode === "order" || ui.mode === "number"))
        && (((ui && ui.rows) || (ui && ui.looseRows) || []).length > 0);
    const noticeLines = state.notice
        ? wrapCapped(ctx, state.notice, w - 8, "7px Silkscreen", noticeLineCap(floor - ty - 8 * hintLines.length - markRow, panelHasRows))
        : [];
    const reserved = 8 * (hintLines.length + noticeLines.length) + markRow;
    const room = (lineH, want, least = 0) => panelLines(floor - ty, reserved, panelHasRows, lineH, want, least);
    // Beside a modal the panel holds no rows, so the question can have the
    // room: at half the modal's width the payment plan at its end was cut at
    // four lines (#939's review).
    const besideModal = ui && (ui.mode === "list" || ui.mode === "order" || ui.mode === "number");
    for (const l of wrapCapped(ctx, title, w - 8, "8px Silkscreen", room(9, besideModal ? 8 : 4, 1))) {
        text(ctx, l, x + 4, ty, { color: "#ffe080" });
        ty += 9;
    }
    for (const l of hintLines) {
        text(ctx, l, x + 4, ty, { font: "7px Silkscreen", color: "#a098b0" });
        ty += 8;
    }
    if (ui && ui.mode === "mark") {
        text(ctx, `Marked ${ui.marked.length} of ${ui.max}`, x + 4, ty, { color: "#c0e0a0" });
        ty += 9;
    }
    if (ui && ui.mode === "number") {
        // The typed X's plan here too, whole: the panel beside the modal showed
        // the sources and not what they would tap (#938). Half the modal's
        // width, so twice its lines, as the room allows (#938's review).
        const p = ui.preview ? ui.preview(ui.value ?? "") : null;
        if (p)
            for (const l of wrapCapped(ctx, p, w - 8, "7px Silkscreen", room(8, 2 * PREVIEW_LINES))) {
                text(ctx, l, x + 4, ty, { font: "7px Silkscreen", color: "#80e0ff" });
                ty += 8;
            }
        for (const l of noteLines(ctx, ui, w - 8).slice(0, Math.max(0, room(8, 2 * NOTE_LINES)))) {
            text(ctx, l, x + 4, ty, { font: "7px Silkscreen", color: "#ffe080" });
            ty += 8;
        }
        const summaryRoom = room(8, 4);
        if (summaryRoom > 0)
            for (const l of fitSummary(ui.summary || [], summaryRoom)) {
                text(ctx, clip(ctx, l, w - 8, "7px Silkscreen"), x + 4, ty, { font: "7px Silkscreen", color: "#c0c8d0" });
                ty += 8;
            }
    }
    for (const l of noticeLines) {
        text(ctx, l, x + 4, ty, { font: "7px Silkscreen", color: "#ff9080" });
        ty += 8;
    }
    // Rows the board cannot show, then buttons. A modal has its own rows.
    const modal = ui && (ui.mode === "list" || ui.mode === "order" || ui.mode === "number");
    const rows = modal ? [] : ((ui && ui.rows) || (ui && ui.looseRows) || []);
    let by = y + h - 18;
    const buttons = (ui && ui.buttons) || [];
    buttons.slice().reverse().forEach((b) => {
        const label = b.primary && ui && ui.buttonLabel ? ui.buttonLabel() : b.label;
        const enabled = b.enabled ? b.enabled() : true;
        button(ctx, hits, x + 4, by, w - 8, 13, label, b.run, { primary: b.primary, enabled });
        by -= 15;
    });
    let ry = ty + 2;
    // The panel's rows page. They used to be sliced from the front to
    // whatever fitted and the rest were neither drawn nor mentioned: a
    // 30-card library search drew eleven rows and the other nineteen were
    // legal answers the engine had offered that a person could not send
    // (issue #529). A library option has no second surface to fall back on
    // either — graveyard and exile options open their zone overlay, which
    // pages, and `library` is not in that branch.
    //
    // The last row's worth of space goes to the "N–M of K" line whenever
    // there is more than one page, so the pager can always reach the end.
    const fits = Math.max(0, Math.floor((by - ry) / 11));
    const paged = rows.length > fits;
    const perPage = paged ? Math.max(1, fits - 1) : fits;
    const scroll = state.rowScroll = clampRowScroll(rows.length, perPage, state.rowScroll || 0);
    const drawn = rows.slice(scroll, scroll + perPage);
    // What the panel actually drew, published the way `hits` is: the pager's
    // contract is that its last page reaches the last row, and that is not
    // checkable from the outside otherwise.
    state.rowPage = { total: rows.length, scroll, drawn: drawn.length };
    for (const r of drawn) {
        const marked = !!(ui && r.key && ui.marked.includes(r.key));
        panel(ctx, x + 4, ry, w - 8, 10, marked ? "#3a5a3a" : "#2a2430", marked ? "#60e060" : "#4a4a5a");
        text(ctx, clipKeepingTail(ctx, r.label, w - 14, "7px Silkscreen"), x + 7, ry + 1, { font: "7px Silkscreen" });
        hits.push({ x: x + 4, y: ry, w: w - 8, h: 10, kind: "row", onClick: r.run, cardName: r.cardName });
        ry += 11;
    }
    if (paged) {
        text(ctx, clip(ctx, `${scroll + 1}–${Math.min(rows.length, scroll + perPage)} of ${rows.length} (scroll)`, w - 8, "7px Silkscreen"), x + 4, ry + 1, { font: "7px Silkscreen", color: "#8a8090" });
    }
}
/** `scroll` for a panel row list, clamped so the last page is reachable. */
export function clampRowScroll(total, perPage, scroll) {
    if (perPage <= 0)
        return 0;
    return Math.max(0, Math.min(Math.max(0, total - perPage), scroll));
}
/**
 * The log, newest at the bottom, scrolled by `state.logScroll`.
 *
 * `headRoom` is pixels at the top of the box the caller has already drawn
 * something into. The drawer's heading used to be painted at the same y as
 * the first visible line — `240 + 2` and `360 - 118` are the same pixel —
 * so the oldest entry on screen came out as an unreadable two-colour mash,
 * and scrolling only moved which entry that was (issue #521). The box, and
 * the rectangle the wheel scrolls, still cover the whole drawer.
 */
function logArea(ctx, hits, state, x, y, w, h, headRoom = 0) {
    panel(ctx, x, y, w, h, "#100e14", "#3a3048");
    const lines = [];
    for (const entry of state.view.display_log.slice(-40))
        for (const l of wrap(ctx, engineLine(state, entry), w - 8, "7px Silkscreen"))
            lines.push(l);
    const top = y + 2 + headRoom;
    const fit = Math.floor((h - 4 - headRoom) / 8);
    const shown = lines.slice(Math.max(0, lines.length - fit - state.logScroll), lines.length - state.logScroll);
    shown.forEach((l, i) => text(ctx, l, x + 4, top + i * 8, { font: "7px Silkscreen", color: "#a8a0b0" }));
    hits.push({ x, y, w, h, kind: "log" });
}
// -------------------------------------------------------------- overlays
/** How many rows the modal shows at once. */
export const MODAL_ROWS = 20;
/**
 * The rows the modal will actually draw, filter applied.
 *
 * The filtering lived inside `modal()` while the wheel handler clamped
 * `ui.scroll` against `ui.rows.length` — the UNfiltered count. Scroll a
 * 30-row list to 10, then type a filter matching six, and `slice(10, 30)`
 * of six rows is nothing: the modal drew its title and an empty box, with
 * the "of 30" footer suppressed because the filtered list is shorter than a
 * page, so nothing said that scrolling up would bring the matches back
 * (issue #530). One function, so the two cannot disagree again.
 */
export function modalRows(ui) {
    const rows = ui.rows ?? (ui.order ? ui.order.map((o, pos) => ({ label: o.label, pos, key: o.key })) : []);
    if (ui.mode !== "list" || !ui.query)
        return rows;
    const q = ui.query.toLowerCase();
    return rows.filter(r => r.label.toLowerCase().includes(q));
}
/** `ui.scroll`, clamped to what `modalRows` can actually show. */
export function clampScroll(ui, scroll) {
    return Math.max(0, Math.min(Math.max(0, modalRows(ui).length - MODAL_ROWS), scroll));
}
/** How many summary lines the number modal shows before "+N more". */
const NUMBER_SUMMARY_LINES = 10;
/** The most lines a number widget's notes wrap to. */
const NOTE_LINES = 8;
/** A number widget's notes at a pane's width, each on lines of its own. */
export function noteLines(ctx, ui, maxW) {
    const lines = (ui.notes || []).flatMap(n => wrap(ctx, n, maxW, "7px Silkscreen"));
    return lines.length <= NOTE_LINES ? lines
        : [...lines.slice(0, NOTE_LINES - 1), clip(ctx, lines[NOTE_LINES - 1] + "…", maxW, "7px Silkscreen")];
}
/** The most lines the X preview wraps to; three, at the modal's width,
 *  hold every source list a board has reached (#938). */
const PREVIEW_LINES = 3;
/** The most lines a modal's question wraps to (#939). */
const TITLE_LINES = 5;
function modal(ctx, hits, state) {
    const ui = state.ui;
    if (!ui || (ui.mode !== "list" && ui.mode !== "order" && ui.mode !== "number"))
        return;
    if (!ui.keepBoard) {
        ctx.fillStyle = "rgba(0,0,0,0.55)";
        ctx.fillRect(0, 0, BOARD_W, H);
    }
    const w = 300, x = (BOARD_W - w) / 2;
    const rows = modalRows(ui);
    const rowH = 12;
    const maxRows = MODAL_ROWS;
    // Clamped here as well as in the wheel handler: typing a filter narrows
    // the list under a scroll position the wheel set legitimately.
    const scroll = clampScroll(ui, ui.scroll || 0);
    ui.scroll = scroll;
    const shown = rows.slice(scroll, scroll + maxRows);
    // The number widget's field and its summary lines, budgeted line by line:
    // a flat 30px let a fourth line sit on the modal's border (#693).
    const summary = ui.mode === "number" ? fitSummary(ui.summary || [], NUMBER_SUMMARY_LINES) : [];
    const notes = ui.mode === "number" ? noteLines(ctx, ui, w - 12) : [];
    // The preview's lines are reserved whether or not the box holds a value
    // yet, so the modal does not jump on the first keystroke: as many as the
    // largest X's plan needs, the longest, up to PREVIEW_LINES. It was one
    // line, clipped, and the tail it cut was always the creatures X taps,
    // which `order_around_demands` puts last (#938).
    const previewOf = (v) => (ui.preview ? ui.preview(v) : null);
    const previewRows = ui.mode === "number" && ui.preview
        ? Math.max(1, Math.min(PREVIEW_LINES, wrap(ctx, previewOf(String(ui.max)) || "", w - 12, "7px Silkscreen").length))
        : 0;
    // The question whole, up to TITLE_LINES: the engine puts the payment
    // plan at its end ("… countered? (Pay: tap Forest)"), and a two-line cap
    // cut it off in nearly every PayOrNot (#939). The height has room for two
    // lines; each line past them adds its own.
    const titleLines = wrapCapped(ctx, ui.title, w - 12, "8px PressStart", TITLE_LINES);
    const h = 30 + Math.max(0, titleLines.length - 2) * 10 + shown.length * rowH + (ui.mode === "number" ? 22 + (notes.length + summary.length + previewRows) * 8 : 0) + (ui.filter ? 14 : 0) + 18;
    const y = Math.max(8, (H - h) / 2);
    // The background hit goes in first, so the rows drawn on it are on top.
    hits.push({ x, y, w, h, kind: "modal" });
    texturedPanel(ctx, x, y, w, h, "#1a1620", "#c9a84a");
    let ty = y + 6;
    for (const l of titleLines) {
        text(ctx, l, x + 6, ty, { font: "8px PressStart", color: "#ffe080" });
        ty += 10;
    }
    if (ui.filter) {
        // Where the real <input> goes. The modal used to paint a field here and
        // `syncField` parked the DOM control at a fixed spot near the top of the
        // canvas, so the screen showed two filter boxes: one over the
        // opponent's life strip that took the typing, and one in the middle of
        // the modal that looked like the thing to click and never filled in
        // (issue #531). The frame is still drawn here; the input is placed over
        // it, the way hit rectangles are published for the mouse.
        panel(ctx, x + 6, ty, w - 12, 12, "#0e0c12", "#6a5a7a");
        state.fieldRect = { x: x + 6, y: ty, w: w - 12, h: 12 };
        ty += 14;
    }
    if (ui.mode === "number") {
        panel(ctx, x + 6, ty, 80, 14, "#0e0c12", "#6a5a7a");
        state.fieldRect = { x: x + 6, y: ty, w: 80, h: 14 };
        // The range the widget takes: X from 0, an amount from its own least
        // (the last blocker of a trampler starts at lethal, #637).
        text(ctx, `${ui.min ?? 0} – ${ui.max}`, x + 92, ty + 3, { color: "#b0b0c0" });
        ty += 18;
        if (previewRows) {
            const p = previewOf(ui.value ?? "");
            const lines = p ? wrapCapped(ctx, p, w - 12, "7px Silkscreen", PREVIEW_LINES) : [];
            lines.forEach((l, i) => text(ctx, l, x + 6, ty + i * 8, { font: "7px Silkscreen", color: "#80e0ff" }));
            ty += 8 * Math.max(previewRows, lines.length);
        }
        for (const l of notes) {
            text(ctx, l, x + 6, ty, { font: "7px Silkscreen", color: "#ffe080" });
            ty += 8;
        }
        for (const l of summary) {
            text(ctx, clip(ctx, l, w - 12, "7px Silkscreen"), x + 6, ty, { font: "7px Silkscreen", color: "#c0c8d0" });
            ty += 8;
        }
        ty += 4;
    }
    shown.forEach((r, i) => {
        const ry = ty + i * rowH;
        panel(ctx, x + 6, ry, w - 12, rowH - 1, "#2a2430", "#4a4a5a");
        if (ui.mode === "order") {
            // The row itself is a hover target keyed by its source, so the
            // inspector shows which permanent a row is (#786); the arrows are
            // pushed after it and sit on top.
            if (r.key)
                hits.push({ x: x + 6, y: ry, w: w - 46, h: rowH - 1, kind: "row", key: r.key });
            text(ctx, `${scroll + i + 1}.`, x + 9, ry + 2, { color: "#ffe080" });
            text(ctx, clip(ctx, r.label, w - 70, "7px Silkscreen"), x + 26, ry + 2, { font: "7px Silkscreen" });
            button(ctx, hits, x + w - 34, ry + 1, 12, rowH - 3, "▲", () => ui.move(r.pos, -1));
            button(ctx, hits, x + w - 20, ry + 1, 12, rowH - 3, "▼", () => ui.move(r.pos, 1));
        }
        else {
            text(ctx, clipKeepingTail(ctx, r.label, w - 18, "8px Silkscreen"), x + 9, ry + 2);
            hits.push({ x: x + 6, y: ry, w: w - 12, h: rowH - 1, kind: "row", onClick: r.run, cardName: r.cardName });
        }
    });
    ty += shown.length * rowH;
    // Printed whenever the list is filtered too, not only when it is longer
    // than a page: "0 of 30 matching" is the line that was missing when the
    // modal went empty (issue #530).
    if (rows.length > maxRows || (ui.mode === "list" && ui.query)) {
        const all = (ui.rows ?? []).length;
        const where = rows.length === 0 ? "no matches"
            : `${scroll + 1}–${Math.min(rows.length, scroll + maxRows)} of ${rows.length}`;
        const of = ui.mode === "list" && ui.query ? ` matching "${ui.query}" (of ${all})` : " (scroll)";
        text(ctx, clip(ctx, where + of, w - 12, "7px Silkscreen"), x + 6, ty + 2, { font: "7px Silkscreen", color: "#8a8090" });
    }
    let bx = x + w - 6;
    for (const b of (ui.buttons || []).slice().reverse()) {
        const bw = 60;
        bx -= bw + 4;
        button(ctx, hits, bx, y + h - 17, bw, 13, b.label, b.run, { primary: b.primary });
    }
}
function popover(ctx, hits, state) {
    const p = state.popover;
    if (!p)
        return;
    const items = p.items;
    ctx.font = "8px Silkscreen";
    const w = Math.min(260, Math.max(80, ...items.map(i => ctx.measureText(i.label).width + 12)));
    const h = items.length * 12 + 6;
    const x = Math.min(BOARD_W - w - 2, p.x), y = Math.min(H - h - 2, Math.max(2, p.y - h - 4 > 0 ? p.y - h - 4 : p.y + (p.h ?? CARD.h) + 4));
    hits.push({ x, y, w, h, kind: "popover" });
    panel(ctx, x, y, w, h, "#1a1620", "#c9a84a");
    items.forEach((it, i) => {
        const ry = y + 3 + i * 12;
        hits.push({ x: x + 2, y: ry, w: w - 4, h: 11, kind: "row", onClick: () => { state.popover = null; it.run(); } });
        const hov = state.hover !== null && state.hover.kind === "row" && state.hover.y === ry;
        if (hov) {
            ctx.fillStyle = "#3a3048";
            ctx.fillRect(x + 2, ry, w - 4, 11);
        }
        text(ctx, clipKeepingTail(ctx, it.label, w - 8, "8px Silkscreen"), x + 5, ry + 2, { color: "#f0e8d8" });
    });
}
function zoneOverlay(ctx, hits, state) {
    const ov = state.overlay;
    if (!ov)
        return;
    const view = state.view;
    let cards = [];
    let title = "";
    if (ov.zone === "graveyard") {
        const g = view.graveyards.find(([pid]) => pid === ov.pid);
        cards = g ? g[1] : [];
        title = `${playerLabel(state, ov.pid)}: graveyard (${cards.length})`;
    }
    else if (ov.zone === "exile") {
        cards = view.exile.filter(c => c.owner === ov.pid);
        title = `${playerLabel(state, ov.pid)}: exile (${cards.length})`;
    }
    else if (ov.zone === "library") {
        cards = ov.pid === view.you ? view.your_library_cards : [];
        title = ov.pid === view.you ? `Your library (${cards.length}, order unknown)` : "Opponent's library";
    }
    else if (ov.zone === "hand") {
        cards = view.your_hand;
        title = `Your hand (${cards.length})`;
    }
    else if (ov.zone === "stack") {
        stackOverlay(ctx, hits, state);
        return;
    }
    hits.push({ x: 0, y: 0, w: BOARD_W, h: H, kind: "overlay", onClick: () => { state.overlay = null; } });
    ctx.fillStyle = "rgba(0,0,0,0.7)";
    ctx.fillRect(0, 0, BOARD_W, H);
    text(ctx, title, 8, 6, { font: "8px PressStart", color: "#ffe080" });
    text(ctx, "click outside or press Esc to close", 8, 18, { font: "7px Silkscreen", color: "#8a8090" });
    const cols = 10, cw = 44, ch = 58;
    const perPage = ZONE_OVERLAY_PAGE;
    // Clamped, as the stack's is: a zone that shrank under an open page drew
    // an empty one (#994's review).
    const page = Math.min(ov.page || 0, Math.max(0, Math.ceil(cards.length / perPage) - 1));
    cards.slice(page * perPage, (page + 1) * perPage).forEach((c, i) => {
        const x = 8 + (i % cols) * (cw + 2), y = 32 + Math.floor(i / cols) * (ch + 2);
        const key = `o${c.object_id}`;
        const hl = highlightFor(state, key);
        const hovered = state.hover !== null && state.hover.key === key;
        ctx.fillStyle = hl ? HL[hl] : hovered ? "#d0c8e0" : "#4a4050";
        ctx.fillRect(x - 1, y - 1, cw + 2, ch + 2);
        ctx.fillStyle = "#201828";
        ctx.fillRect(x, y, cw, ch);
        drawArt(ctx, x + 6, y + 3, ART_S.w, ART_S.h, c.name, colorsOfCost(c.cost), false);
        wrapCapped(ctx, c.name, cw - 4, "6px Silkscreen", 3).forEach((l, j) => text(ctx, l, x + 2, y + 30 + j * 7, { font: "6px Silkscreen" }));
        // What the open menu offers on the card, as the hand row and the board
        // mark it and as a double-click acts on its one verb (#994's review).
        const verbs = state.ui && state.ui.mode === "menu" && state.ui.verbs ? state.ui.verbs.get(c.object_id) : undefined;
        if (verbs) {
            ctx.fillStyle = highlightColor("verb");
            ctx.fillRect(x + 2, y + 2, 6, 6);
            ctx.fillStyle = "#101010";
            ctx.fillRect(x + 3, y + 3, 4, 4);
            ctx.fillStyle = highlightColor("verb");
            ctx.fillRect(x + 4, y + 4, 2, 2);
        }
        hits.push({ x: x - 1, y: y - 1, w: cw + 2, h: ch + 2, kind: "card", key, id: c.object_id, verbs, onClick: clickFor(state, key) });
    });
    if (cards.length > perPage) {
        button(ctx, hits, 8, H - 20, 60, 13, "◀ prev", () => { ov.page = Math.max(0, page - 1); });
        button(ctx, hits, 72, H - 20, 60, 13, "next ▶", () => { ov.page = Math.min(Math.ceil(cards.length / perPage) - 1, page + 1); });
        text(ctx, `page ${page + 1} of ${Math.ceil(cards.length / perPage)}`, 140, H - 17, { font: "7px Silkscreen", color: "#8a8090" });
    }
}
/** The whole stack, top first, when the band has no room for every chip
 *  (#991). Each entry is the chip it stands for: the same key, kind and
 *  slot, so it is inspected, targeted and drawn an arrow from as the chip
 *  would be. */
function stackOverlay(ctx, hits, state) {
    const view = state.view;
    hits.push({ x: 0, y: 0, w: BOARD_W, h: H, kind: "overlay", onClick: () => { state.overlay = null; } });
    ctx.fillStyle = "rgba(0,0,0,0.7)";
    ctx.fillRect(0, 0, BOARD_W, H);
    text(ctx, `The stack (${view.stack.length}, next to resolve first)`, 8, 6, { font: "8px PressStart", color: "#ffe080" });
    text(ctx, "click outside or press Esc to close", 8, 18, { font: "7px Silkscreen", color: "#8a8090" });
    const cols = 10, cw = 44, ch = 58;
    const perPage = ZONE_OVERLAY_PAGE;
    const ov = state.overlay;
    const pages = Math.max(1, Math.ceil(view.stack.length / perPage));
    const page = Math.min(ov.page || 0, pages - 1);
    const waiting = view.stack[0]?.resolving ? 1 : 0;
    view.stack.slice(page * perPage, (page + 1) * perPage).forEach((item, j) => {
        const i = page * perPage + j;
        const x = 8 + (j % cols) * (cw + 2), y = 32 + Math.floor(j / cols) * (ch + 2);
        const key = stackChipKey(item, i);
        const hl = highlightFor(state, key);
        const hovered = state.hover !== null && state.hover.kind === "stack" && state.hover.stackIndex === i;
        ctx.fillStyle = hl ? HL[hl] : hovered ? "#d0c8e0" : item.controller === view.you ? "#6a5a8a" : "#8a5a5a";
        ctx.fillRect(x - 1, y - 1, cw + 2, ch + 2);
        ctx.fillStyle = "#201828";
        ctx.fillRect(x, y, cw, ch);
        drawArt(ctx, x + 6, y + 3, ART_S.w, ART_S.h, item.name, colorsOfCost(item.cost), false);
        text(ctx, item.resolving ? "R" : String(i + 1 - waiting), x + cw - 4, y + 3, { align: "center", font: "6px Silkscreen", color: "#ffe080" });
        wrapCapped(ctx, item.name, cw - 4, "6px Silkscreen", 3).forEach((l, k) => text(ctx, l, x + 2, y + 30 + k * 7, { font: "6px Silkscreen" }));
        hits.push({ x: x - 1, y: y - 1, w: cw + 2, h: ch + 2, kind: "stack", key, id: item.object_id, stackIndex: i, onClick: clickFor(state, key) });
    });
    if (pages > 1) {
        button(ctx, hits, 8, H - 20, 60, 13, "◀ prev", () => { ov.page = Math.max(0, page - 1); });
        button(ctx, hits, 72, H - 20, 60, 13, "next ▶", () => { ov.page = Math.min(pages - 1, page + 1); });
        text(ctx, `page ${page + 1} of ${pages}`, 140, H - 17, { font: "7px Silkscreen", color: "#8a8090" });
    }
}
// ----------------------------------------------------------------- frame
export function render(ctx, state) {
    const hits = [];
    ctx.imageSmoothingEnabled = false;
    // Table.
    const table = uiImage("table");
    const pattern = table ? ctx.createPattern(table, "repeat") : null;
    ctx.fillStyle = pattern ?? "#24202a";
    ctx.fillRect(0, 0, W, H);
    ctx.fillStyle = "rgba(0,0,0,0.5)";
    ctx.fillRect(0, 0, BOARD_W, H);
    if (!state.view) {
        // Closed before the first game was drawn: said here, as there is no
        // panel yet to say it in (#1034's review).
        if (state.closed) {
            let ty = 12;
            // The whole board is free: the reason, the host's words, is not cut.
            for (const l of wrapCapped(ctx, `The table is closed: ${state.closed}.`, BOARD_W - 24, "8px Silkscreen", Math.floor((H - 24) / 10))) {
                text(ctx, l, 12, ty, { color: "#ff9080" });
                ty += 10;
            }
            return hits;
        }
        text(ctx, state.connected ? "Waiting for the game…" : "Connecting to the runner…", 12, 12, { font: "8px PressStart", color: "#ffe080" });
        // Before a match's first game the table may need something of the
        // person first ("Before game 1: choose play or draw on your draft
        // page"), and there is no board yet to put it under (#879).
        if (state.matchLine) {
            let ty = 30;
            // Five lines, as the panel gives it: three cut the longest the server sends (#1034's review).
            for (const l of wrapCapped(ctx, state.matchLine, BOARD_W - 24, "8px Silkscreen", 5)) {
                text(ctx, l, 12, ty, { color: "#a0d0e0" });
                ty += 10;
            }
        }
        return hits;
    }
    const live = state;
    const view = live.view;
    const opp = view.opponents[0] || { id: 1 - view.you, life: 0, hand_size: 0, library_size: 0, mana_pool: { mana: {} }, mulligan_count: 0 };
    const gyCount = (pid) => { const g = view.graveyards.find(([p]) => p === pid); return g ? g[1].length : 0; };
    const exCount = (pid) => view.exile.filter(c => c.owner === pid).length;
    // Opponent.
    drawStrip(ctx, hits, live, ROWS.oppStrip, opp.id, opp.life, opp.hand_size, opp.library_size, gyCount(opp.id), exCount(opp.id), opp.mana_pool, false);
    const ob = splitBoard(live, view, opp.id);
    drawRow(ctx, hits, live, ob.groups, ROWS.oppOther);
    drawRow(ctx, hits, live, ob.creatures, ROWS.oppCreatures);
    // Middle.
    drawBand(ctx, hits, live);
    // You.
    const mb = splitBoard(live, view, view.you);
    drawRow(ctx, hits, live, mb.creatures, ROWS.myCreatures);
    drawRow(ctx, hits, live, mb.groups, ROWS.myOther);
    // Hand: your strip sits on the hand's top edge.
    const hand = view.your_hand;
    const stripY = ROWS.hand - 14;
    drawStrip(ctx, hits, live, stripY, view.you, view.your_life, hand.length, view.your_library_size, gyCount(view.you), exCount(view.you), view.your_mana_pool, true);
    const { stride, x0 } = rowLayout(hand.length, HAND_ROW.cardW, HAND_ROW.x0, HAND_ROW.width, HAND_ROW.gap);
    // What fits is drawn; the rest is counted in a "+N" slot that opens the
    // whole hand. Every card used to be drawn and pushed a hit, so from 42
    // cards the row ran under the side panel, where the cards could not be
    // seen and still answered clicks (#994, #513's shape).
    const handShown = handCardsShown(hand.length);
    const drawn = hand.slice(0, handShown);
    const hoveredIdx = drawn.findIndex(c => state.hover !== null && state.hover.key === `o${c.object_id}`);
    drawn.forEach((c, i) => { if (i !== hoveredIdx)
        drawHandCard(ctx, hits, live, c, x0 + i * stride, ROWS.hand, false); });
    if (hoveredIdx >= 0)
        drawHandCard(ctx, hits, live, drawn[hoveredIdx], x0 + hoveredIdx * stride, ROWS.hand, true);
    if (handShown < hand.length)
        drawHandMore(ctx, hits, live, hand.slice(handShown), x0 + handShown * stride, ROWS.hand);
    // Panel.
    ctx.fillStyle = "#14111a";
    ctx.fillRect(PANEL_X, 0, W - PANEL_X, H);
    ctx.strokeStyle = "#3a3048";
    ctx.beginPath();
    ctx.moveTo(PANEL_X + 0.5, 0);
    ctx.lineTo(PANEL_X + 0.5, H);
    ctx.stroke();
    const insEnd = inspector(ctx, live, PANEL_X, 0, W - PANEL_X);
    const promptY = Math.max(insEnd + 4, 150);
    const promptH = state.logOpen ? 100 : H - promptY - 4;
    promptArea(ctx, hits, live, PANEL_X + 2, promptY, W - PANEL_X - 4, promptH);
    if (state.logOpen)
        logArea(ctx, hits, live, PANEL_X + 2, promptY + promptH + 2, W - PANEL_X - 4, H - promptY - promptH - 4);
    stackLines(ctx, hits, live);
    zoneOverlay(ctx, hits, live);
    popover(ctx, hits, live);
    modal(ctx, hits, live);
    gameOverScreen(ctx, live);
    if (state.logOpen && !state.overlay) {
        // A wide log drawer over the board, for reading rather than glancing.
        ctx.fillStyle = "rgba(10,8,14,0.92)";
        ctx.fillRect(0, H - 120, BOARD_W, 120);
        // The heading gets a row of its own (issue #521); `logArea` starts
        // below it and the drawer still had spare pixels at the bottom.
        logArea(ctx, hits, live, 0, H - 120, BOARD_W, 120, 10);
        text(ctx, "LOG (l to close, wheel to scroll)", 4, H - 118, { font: "7px Silkscreen", color: "#ffe080" });
    }
    return hits;
}
/**
 * The standing line for the page's two pass modes, or null. `f` always had
 * one; `s` had only a notice the next send cleared, so a person who pressed
 * it by accident met hundreds of stops with nothing saying why (#974).
 */
export function standingModes(state) {
    if (state.autoPass)
        return "AUTO-PASS on (f to stop)";
    if (state.stopAtPass)
        return "STOPPING AT EVERY PRIORITY (s to stop)";
    return null;
}
