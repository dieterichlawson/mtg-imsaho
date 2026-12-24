// A person can concede while the other player decides (CR 104.3a: "A player
// can concede the game at any time").
//
//   node mtg-gui/tests/concede_waiting.mjs
//
// The page had a Concede only at a question of its own. The buttons it draws
// while it waits are `waitingButtons`: Concede, then a second asking, where
// "No" stands where "Concede" stood, so a double-click does not concede.
// `twoseats.js` plays it through the seats and the engine.

const { waitingButtons } = await import("../dist/prompts.js");

let failures = 0;
const eq = (got, want, what) => {
  if (JSON.stringify(got) === JSON.stringify(want)) return;
  console.error(`FAIL: ${what}: ${JSON.stringify(got)}, want ${JSON.stringify(want)}`); failures++;
};

let sent = 0;
const state = {};
const now = () => waitingButtons(state, () => { sent++; });
const press = (label) => now().find(b => b.label === label).run();

eq(now().map(b => b.label), ["Concede"], "waiting");
press("Concede");
eq([now().map(b => b.label), sent], [["Yes, concede", "No"], 0], "asked whether they mean it, and nothing sent");
press("No");
eq([now().map(b => b.label), sent], [["Concede"], 0], "taken back");
press("Concede");
press("Yes, concede");
eq([now().map(b => b.label), sent], [[], 1], "said once, and not to be said again");

if (failures) { console.error(`${failures} failure(s)`); process.exit(1); }
console.log("ok: a concede is offered, asked again and sent while the other player decides");
