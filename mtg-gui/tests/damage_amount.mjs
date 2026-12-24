// The combat damage division widget says where the rest goes (#720), which
// amounts are lethal, and what trample needs (CR 510.1c, 702.19b).
//
//   node mtg-gui/tests/damage_amount.mjs
//
// The engine's ~150-character description says it only at its end, which
// the modal's two title lines cut off, and the option labels — each of which
// says it — were never drawn. "p1" was never put in the page's words.

globalThis.Image ??= class { };
globalThis.document ??= { createElement: () => ({ getContext: () => null }) };
const P = await import("../dist/prompts.js");

let failures = 0;
const fail = m => { console.error("FAIL: " + m); failures++; };

const view = { you: 0, opponents: [{ id: 1 }], battlefield: [
    { object_id: 40, name: "Kessig Wolf Run Boar", controller: 0 }, { object_id: 62, name: "Grizzly Bears", controller: 1 }],
  your_hand: [], stack: [], exile: [], graveyards: [], your_library_cards: [], revealed_names: {} };
const state = { view, index: P.indexView(view), overlay: null };
const desc = "Combat damage from Kessig Wolf Run Boar (#40) (5 power, CR 510.1c): how much of the 5 left goes to Grizzly Bears (#62)? At least 2 (lethal), at most 5; the rest goes on to p1";
const rp = { description: desc, attacker: 40, blocker: 62, min: 2, max: 5, lethal: 2,
  options: ["2 to Grizzly Bears (#62) (lethal), 3 on to p1", "3 to Grizzly Bears (#62) (lethal), 2 on to p1",
            "4 to Grizzly Bears (#62) (lethal), 1 on to p1", "5 to Grizzly Bears (#62) (lethal), 0 on to p1"] };
const ui = { mode: "menu", title: "", hint: "", buttons: [], marked: [] };
P.beginDamageAmount(state, ui, rp, desc, () => {});

if (ui.title !== "Damage from Kessig Wolf Run Boar to Grizzly Bears") fail(`a short title: ${ui.title}`);
const s = [...ui.notes, ...ui.summary].join("\n");
if (JSON.stringify(ui.notes) !== JSON.stringify(["At least 2 (lethal), at most 5", "the rest goes on to opp"])) fail(`says where the rest goes: ${JSON.stringify(ui.notes)}`);
if (ui.summary.length !== 4 || ui.summary[0] !== "2 to Grizzly Bears (lethal), 3 on to opp") fail(`every option, in our words: ${JSON.stringify(ui.summary)}`);
if (/p1|#\d/.test(s + ui.title)) fail(`no engine words: ${s}`);

// #1017: what the refusal names is what was typed. 21 or more digits went
// through Number() and were refused as "1e+21 is more than is left".
const BIG = "9".repeat(25);
for (const [typed, says] of [[BIG, `'${BIG}' is more than is left`], ["9", "9 is more than is left"],
                             ["+9", "'+9' is more than is left"], ["1", "1 is less than lethal"]]) {
  const st = { ...state, notice: null };
  const u = { mode: "menu", title: "", hint: "", buttons: [], marked: [] };
  P.beginDamageAmount(st, u, rp, desc, () => {});
  u.value = typed; u.submit();
  if (!(st.notice || "").startsWith(says)) fail(`${typed}: the refusal names it as typed: ${st.notice}`);
  if (/e\+/.test(st.notice || "")) fail(`${typed}: no number the player never typed: ${st.notice}`);
}

// What is sent is the option's place in the list, which is not the amount
// where the least is above none: a trampler's last blocker, asked about from
// what is lethal to it (CR 702.19b).
for (const [typed, index] of [["", 0], ["2", 0], ["4", 2], ["5", 3]]) {
  const sent = [];
  const u = { mode: "menu", title: "", hint: "", buttons: [], marked: [] };
  P.beginDamageAmount({ ...state, notice: null }, u, rp, desc, a => sent.push(a));
  u.value = typed; u.submit();
  const got = sent[0]?.ResolveChoice?.choice?.ChosenIndex;
  if (!got || got[0] !== index || got[1] !== rp.options[index]) fail(`from 2, "${typed}" sends ${JSON.stringify(sent)}, want the option ${index}`);
}

// A blocker with another after it: any amount, none of it included, and
// Enter is lethal, or all that is left where lethal is more than that.
const two = "Combat damage from Kessig Wolf Run Boar (#40) (5 power, CR 510.1c), divided among its blockers as you choose: how much of the 5 left goes to Grizzly Bears (#62)? Any amount from 0 to 5, 2 or more is lethal; the rest goes on to Elite Vanguard (#63) (lethal: 1), then p1 by trample, only if every blocker is assigned lethal damage (CR 702.19b)";
for (const [lethal, typed, sends, button, hint] of [
  [2, "", 2, "Lethal (2)", "Enter alone assigns 2, lethal."], [2, "0", 0, "Lethal (2)", "2, lethal"], [2, "5", 5, "Lethal (2)", "2, lethal"],
  [7, "", 5, "All left (5)", "Enter alone assigns 5, all that is left."], [0, "", 0, "Lethal (0)", "0, lethal"]]) {
  const sent = [];
  const u = { mode: "menu", title: "", hint: "", buttons: [], marked: [] };
  P.beginDamageAmount({ ...state, notice: null }, u, { description: two, attacker: 40, blocker: 62, min: 0, max: 5, lethal,
    options: [0, 1, 2, 3, 4, 5].map(a => `${a} to Grizzly Bears (#62)`) }, two, a => sent.push(a));
  u.value = typed; u.submit();
  const got = sent[0]?.ResolveChoice?.choice?.ChosenIndex;
  if (!got || got[0] !== sends) fail(`lethal ${lethal}, "${typed}" sends ${JSON.stringify(sent)}, want ${sends}`);
  if (!u.buttons.some(b => b.label === button)) fail(`lethal ${lethal}: buttons ${u.buttons.map(b => b.label)}, want ${button}`);
  if (!u.hint.includes(hint)) fail(`lethal ${lethal}: hint ${u.hint}`);
  if (u.notes.length !== 2 || !/Any amount from 0 to 5, 2 or more is lethal/.test(u.notes[0])
      || !/on to Elite Vanguard \(lethal: 1\), then opp by trample, only if every blocker is assigned lethal/.test(u.notes[1])) {
    fail(`the notes say what the choice means: ${JSON.stringify(u.notes)}`);
  }
}

// Two blockers of one name: which of them the amount is for is pointed at,
// and what it is said, as the terminal's and the model's "(#62)" does. The
// question replaced one whose rows pointed at the blockers, and said only
// "Damage from Kessig Wolf Run Boar to Grizzly Bears", twice over.
{
  const R = await import("../dist/render.js");
  const bears = [{ object_id: 62, name: "Grizzly Bears", controller: 1, effective_power: 2, effective_toughness: 2 },
                 { object_id: 63, name: "Grizzly Bears", controller: 1, effective_power: 4, effective_toughness: 2 }];
  const board = { ...view, battlefield: [view.battlefield[0], ...bears] };
  for (const [blocker, pt] of [[62, "2/2"], [63, "4/2"]]) {
    const text = `Combat damage from Kessig Wolf Run Boar (#40) (3 power, CR 510.1c), divided among its blockers as you choose: how much of the 3 left goes to Grizzly Bears (#${blocker})? Any amount from 0 to 3, 2 or more is lethal`;
    const legal = { context: text, actions: [], resolution_prompt: { AssignCombatDamage: {
      description: text, attacker: 40, blocker, min: 0, max: 3, lethal: 2, first_strike_only: false,
      options: [0, 1, 2, 3].map(a => `${a} to Grizzly Bears (#${blocker})`) } } };
    const st = { view: board, index: P.indexView(board), overlay: null, notice: null, decision: { view: board, legal } };
    const ui = P.beginDecision(st, () => {});
    const outlined = [40, 62, 63].filter(id => R.highlightFor({ ...st, ui }, `o${id}`) !== null);
    if (JSON.stringify(outlined) !== JSON.stringify([blocker])) fail(`#${blocker} asked about, outlined: ${JSON.stringify(outlined)}`);
    if (st.selected !== blocker) fail(`#${blocker} asked about, the inspector shows ${st.selected}`);
    if (!ui.keepBoard) fail("the board it is outlined on is left undimmed");
    if (!ui.hint.includes(`Grizzly Bears (${pt})`) || !ui.hint.includes("Type an amount (0-3)")) fail(`which one, and what to do: ${ui.hint}`);
  }
}

if (failures) { console.error(`${failures} failure(s)`); process.exit(1); }
console.log("ok: the damage division says where the rest goes");
