// A card the other player reveals is shown: hovering it reads it, and a
// double-faced one from both sides (CR 701.20a, 712.4).
//
//   node mtg-gui/tests/revealed_card.mjs
//
// Night Terrors has the other player reveal their hand, and its caster chooses
// a card from it. The cards are in no zone of the caster's view, which said
// their names alone, so the page's inspector had nothing else to show of them.

globalThis.Image ??= class { };
globalThis.document ??= { createElement: () => ({ getContext: () => null }) };
const P = await import("../dist/prompts.js");
const R = await import("../dist/render.js");

let failures = 0;
const fail = m => { console.error("FAIL: " + m); failures++; };

const delver = { name: "Delver of Secrets", cost: { symbols: [{ Colored: "Blue" }] }, supertypes: [], card_types: ["Creature"],
  subtypes: ["Human", "Wizard"], power: 1, toughness: 1, star_pt: false, oracle_text: "At the beginning of your upkeep, ..." };
const faces = [{ name: "Delver of Secrets", oracle_text: delver.oracle_text }, { name: "Insectile Aberration", oracle_text: "Flying" }];
const view = { you: 0, opponents: [{ id: 1 }], battlefield: [], stack: [], exile: [], graveyards: [], your_hand: [],
  your_library_cards: [], revealed_names: { 7: "Delver of Secrets", 8: "Walking Corpse" },
  nameable_cards: { "Delver of Secrets": delver }, double_faces: { 41: faces } };
const state = { view, index: P.indexView(view), overlay: null, hover: null, selected: null, decision: null };

for (const [id, back] of [[7, "Insectile Aberration"], [8, undefined]]) {
  state.selected = id;
  const e = R.inspecting(state);
  if (!e || e.zone !== "revealed" || e.obj.object_id !== id || e.obj.name !== view.revealed_names[id]) fail(`#${id} is what is read: ${JSON.stringify(e)}`);
  else {
    if (e.obj.oracle_text !== (back && delver.oracle_text)) fail(`its rules text: ${e.obj.oracle_text}`);
    if (back && JSON.stringify(R.inspectorPt(e.obj)) !== JSON.stringify(["1/1"])) fail(`its P/T: ${JSON.stringify(R.inspectorPt(e.obj))}`);
    const other = R.otherFace(state, e.obj);
    if ((other || {}).name !== back) fail(`its other side: ${JSON.stringify(other)}`);
  }
}

if (failures) { console.error(`${failures} failure(s)`); process.exit(1); }
console.log("ok: a revealed card reads as the card it is, from both sides");
