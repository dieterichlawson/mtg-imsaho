// Which trigger is which on the ordering screen (CR 603.3b: the controller
// puts their triggers on the stack "in any order they choose").
//
//   node mtg-gui/tests/order_rows.mjs
//
// The page takes ids out of the engine's words, so a hover says which row is
// which: the source of each (#786), and of two triggers of one ability of one
// source, what each is about. The engine asks about those too, since what a
// Rakish Heir does first can be seen.

const { orderRows } = await import("../dist/prompts.js");

let failures = 0;
const eq = (got, want, what) => {
  if (JSON.stringify(got) === JSON.stringify(want)) return;
  console.error(`FAIL: ${what}: ${JSON.stringify(got)}, want ${JSON.stringify(want)}`); failures++;
};
const rows = (options, causes, drawn = () => true) =>
  orderRows(options, causes.map(cause => ({ cause })), drawn).map(r => [r.label, r.key]);

eq(rows(["Doomed Traveler trigger", "Elder Cathar trigger"], ["it died", "it died"]),
  [["Doomed Traveler trigger", undefined], ["Elder Cathar trigger", undefined]], "told apart by their words");
eq(rows([2, 3].map(id => `Thraben Sentry trigger [source 2/2, #${id}]`), ["Bears (#9) died", "Bears (#9) died"]),
  [2, 3].map(id => ["Thraben Sentry trigger [source 2/2]", `o${id}`]), "two sources");

const heir = [5, 6].map(id => `Rakish Heir triggered ability (put a +1/+1 counter on Vampire Interloper (#${id})) [source 2/2, #2]`);
const dealt = [5, 6].map(id => `Vampire Interloper (#${id}) dealt 2 combat damage to p1`);
const words = "Rakish Heir triggered ability (put a +1/+1 counter on Vampire Interloper) [source 2/2]";
eq(rows(heir, dealt), [[words, "o5"], [words, "o6"]], "one source, two Vampires");
// The words alone do not say it: what set each off does.
eq(rows([1, 2].map(() => "Creepy Doll trigger [source 5/5, #2]"), [7, 8].map(id => `it dealt 5 combat damage to Bears (#${id})`)),
  [["Creepy Doll trigger [source 5/5]", "o7"], ["Creepy Doll trigger [source 5/5]", "o8"]], "told by the cause");
eq(rows(heir, dealt, id => id === 5), [[words, "o5"], [`${words} (#6)`, "o6"]], "one that no zone of the page shows keeps its id");
// Two sources and two Vampires: no two of the four are the same row.
const four = [2, 3].flatMap(s => [5, 6].map(id => heir[id - 5].replace("#2]", `#${s}]`)));
const keyed = rows(four, [...dealt, ...dealt]);
eq(keyed, [2, 3].flatMap(s => [5, 6].map(id => [`${words} (#${s})`, `o${id}`])), "each source's two");

if (failures) { console.error(`${failures} failure(s)`); process.exit(1); }
console.log("ok: the rows of an ordering are told apart");
