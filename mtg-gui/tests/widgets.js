// Every widget renders and answers: synthetic prompts over a real view.
//
//   cargo build -p mtg-runner
//   NODE_PATH=$(npm root -g) node mtg-gui/tests/widgets.js [--shots DIR]
//
// A runner provides a real board (so ids, names and zones are genuine);
// the test then stages one decision per prompt kind through the page's
// debug hook, checks the widget the page chose, drives it to an answer,
// and checks the Action it would send. The seat never sees these answers:
// the socket is closed first. An unknown prompt kind must fall back to a
// list of the offered actions.

const { chromium } = require("playwright");
const { startRunner, finish } = require("./children.js");
const path = require("path");
const fs = require("fs");

const root = path.resolve(__dirname, "..", "..");
const shotsDir = require("./children.js").parseArgs({ "--shots": { kind: "string", def: null } })["--shots"];
let failures = 0;
function fail(msg) { console.error("FAIL: " + msg); failures++; }
function ok(msg) { console.log("ok: " + msg); }

async function main() {
  const { runner, urls } = await startRunner(
    ["--p1", "gui:0", "--p2", "random", "--seed", "11", "--deck1", "red-green", "--deck2", "white-black", "-q"]);
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
    const errors = [];
    page.on("pageerror", e => errors.push("pageerror: " + e.message));
    page.on("console", m => { if (m.type() === "error" && !/404/.test(m.text())) errors.push("console: " + m.text()); });
    await page.goto(urls["--p1"], { timeout: 15000 });
    await page.waitForFunction(() => window.mtg && window.mtg.decision, null, { timeout: 30000 });
    // Keep, play through to a board with lands and a creature or two, then cut the socket.
    await page.evaluate(() => window.mtgSend("MulliganKeep"));
    await page.waitForFunction(() => window.mtg && window.mtg.decision && window.mtg.ui.mode === "menu", null, { timeout: 30000 });
    for (let i = 0; i < 12; i++) {
      const done = await page.evaluate(() => {
        const m = window.mtg;
        if (!m.decision) return false;
        const you = m.view.you;
        const mine = m.view.battlefield.filter(p => p.controller === you);
        if (mine.filter(p => p.card_types.includes("Creature")).length >= 1 && mine.length >= 3) return true;
        // Play a land or cast a creature when offered, else pass.
        for (const [id, verbs] of m.ui.verbs || []) {
          const v = verbs.find(v => v.label === "Play land" || v.label.startsWith("Cast"));
          if (v) { v.run(); return false; }
        }
        window.mtgSend("PassPriority");
        return false;
      });
      if (done) break;
      await page.waitForFunction(() => window.mtg && window.mtg.decision, null, { timeout: 30000 }).catch(() => {});
    }
    await page.evaluate(() => { const m = window.mtg; m.ws.onclose = () => {}; m.ws.close(); });
    // A row's name can quote what was typed ('x-accepts "  3  "'); the
    // artifact upload refuses " : < > | * ? and line breaks in a path.
    const shot = async (name) => { if (shotsDir) { fs.mkdirSync(shotsDir, { recursive: true }); await page.screenshot({ path: path.join(shotsDir, name.replace(/[":<>|*?\r\n\\]/g, "_")) }); } };

    // Ids to build prompts from.
    const ids = await page.evaluate(() => {
      const m = window.mtg; const you = m.view.you;
      const mine = m.view.battlefield.filter(p => p.controller === you).map(p => p.object_id);
      const theirs = m.view.battlefield.filter(p => p.controller !== you).map(p => p.object_id);
      const creatures = m.view.battlefield.filter(p => p.card_types.includes("Creature")).map(p => p.object_id);
      return { you, opp: m.view.opponents[0].id, mine, theirs, creatures, hand: m.view.your_hand.map(c => c.object_id),
        library: m.view.your_library_cards.slice(0, 6).map(c => c.object_id),
        libraryMany: m.view.your_library_cards.slice(0, 40).map(c => c.object_id),
        names: m.view.your_library_cards.slice(0, 30).map(c => c.name) };
    });
    if (ids.mine.length < 2 || ids.hand.length < 2) fail(`board too small to test with: ${JSON.stringify(ids)}`);

    const legal = (extra) => ({ actions: [], combat_prompt: null, castable_spells: [], activatable_abilities: [], context: "TEST", resolution_prompt: null, set_prompt: null, ...extra });
    const rc = (choice) => ({ ResolveChoice: { choice } });
    let seq = 100;
    const stage = async (name, legalObj, combat, expectMode) => {
      seq++;
      const res = await page.evaluate(({ seq, legalObj, combat }) => {
        try { window.mtgDebug.stage({ seq, legal: legalObj, combat }); return { mode: window.mtg.ui && window.mtg.ui.mode, hits: window.mtg.hits.length }; }
        catch (e) { return { error: e.message + "\n" + e.stack }; }
      }, { seq, legalObj, combat });
      if (res.error) { fail(`${name}: threw ${res.error}`); return false; }
      if (res.mode !== expectMode) { fail(`${name}: widget ${res.mode}, expected ${expectMode}`); return false; }
      await shot(`${name}.png`);
      return true;
    };
    const lastSent = () => page.evaluate(() => { const s = window.mtgDebug.sent; return s.length ? s[s.length - 1] : null; });
    const clickHit = async (pred) => {
      const box = await page.evaluate((src) => {
        const f = new Function("h", "m", `return (${src})(h, m)`);
        window.mtgDebug.render();
        const h = window.mtg.hits.slice().reverse().find(h => f(h, window.mtg));
        return h ? [h.x + h.w / 2, h.y + h.h / 2] : null;
      }, pred);
      if (!box) throw new Error("nothing to click for " + pred);
      await page.mouse.move(box[0] * 2, box[1] * 2); await page.waitForTimeout(30);
      await page.mouse.click(box[0] * 2, box[1] * 2); await page.waitForTimeout(80);
    };
    const expectSent = async (name, pred) => {
      const s = await lastSent();
      if (!s || s.seq !== seq) { fail(`${name}: nothing sent for seq ${seq} (last: ${JSON.stringify(s)})`); return; }
      if (!pred(s.action)) fail(`${name}: sent ${JSON.stringify(s.action)}`); else ok(`${name} → ${JSON.stringify(s.action).slice(0, 90)}`);
    };

    // 1. ChooseTarget: a board pick over two permanents and a player, plus a decline.
    {
      const opts = [{ Object: ids.mine[0] }, { Object: ids.theirs[0] || ids.mine[1] }, { Player: ids.opp }];
      const actions = [...opts.map(t => rc({ ChosenTarget: t })), rc({ ChosenTarget: null })];
      if (await stage("choose-target", legal({ actions, resolution_prompt: { ChooseTarget: { description: "Deal 3 damage to any target", options: opts, optional: true, effect: "Destroy" } } }), null, "pick")) {
        await clickHit(`(h) => h.kind === 'player' && h.pid === ${ids.opp}`);
        await expectSent("choose-target", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenTarget && a.ResolveChoice.choice.ChosenTarget.Player === ids.opp);
      }
    }
    // 2. ChooseCardFromHand: pick a hand card on the board.
    {
      const actions = ids.hand.map(id => rc({ ChosenCard: id }));
      if (await stage("choose-from-hand", legal({ actions, resolution_prompt: { ChooseCardFromHand: { description: "Discard a card", player: ids.you, cards: ids.hand, discard_immediately: true, remaining: 1 } } }), null, "pick")) {
        await clickHit(`(h) => h.kind === 'hand' && h.id === ${ids.hand[1]}`);
        await expectSent("choose-from-hand", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenCard === ids.hand[1]);
      }
    }
    // 3. ChooseFromLibrary: cards not on the board become rows in the panel.
    {
      const actions = [...ids.library.map(id => rc({ ChosenCard: id })), rc({ ChosenTarget: null })];
      if (await stage("choose-from-library", legal({ actions, resolution_prompt: { ChooseFromLibrary: { description: "Search for a card", options: ids.library, searcher: ids.you, source_id: ids.mine[0], destination: "Hand", tapped: false } } }), null, "pick")) {
        const rows = await page.evaluate(() => window.mtg.ui.rows.length);
        if (rows !== ids.library.length) fail(`choose-from-library: ${rows} rows for ${ids.library.length} library cards`);
        await clickHit("(h, m) => h.kind === 'row' && h.y === Math.min(...m.hits.filter(x => x.kind === 'row').map(x => x.y))");
        await expectSent("choose-from-library", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenCard === ids.library[0]);
      }
    }
    // 4. ChooseCardName: a long list with a filter.
    {
      const names = [...new Set(ids.names)];
      const actions = names.map((n, i) => rc({ ChosenIndex: [i, n] }));
      if (await stage("choose-card-name", legal({ actions, resolution_prompt: { ChooseCardName: { description: "Name a card", options: names, source_id: ids.mine[0] } } }), null, "list")) {
        await page.keyboard.type(names[names.length - 1].slice(0, 5));
        await page.waitForTimeout(100);
        await clickHit("(h, m) => h.kind === 'row'");
        await expectSent("choose-card-name", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenIndex && names[a.ResolveChoice.choice.ChosenIndex[0]].startsWith(names[names.length - 1].slice(0, 5)));
      }
    }
    // 5. ChooseTriggerOrder: reorder, then confirm as one ChosenOrder.
    {
      const options = ["Doomed Traveler's trigger", "Mausoleum Guard's trigger", "Elder Cathar's trigger"];
      const actions = options.map((o, i) => rc({ ChosenIndex: [i, o] }));
      if (await stage("choose-trigger-order", legal({ actions, resolution_prompt: { ChooseTriggerOrder: { description: "Order the triggers", options, ap_queue: true, indices: [0, 1, 2], details: [] } } }), null, "order")) {
        await clickHit("(h, m) => h.kind === 'button' && h.label === '▼' && h.y === Math.min(...m.hits.filter(x => x.kind === 'button' && x.label === '▼').map(x => x.y))"); // first row down
        await clickHit("(h) => h.kind === 'button' && h.label === 'Confirm'");
        await expectSent("choose-trigger-order", a => a.ResolveChoice && JSON.stringify(a.ResolveChoice.choice.ChosenOrder) === "[1,0,2]");
      }
    }
    // 6. ChooseTargetSet: mark up to two, confirm; then cancel.
    {
      const opts = ids.creatures.slice(0, 3).map(id => ({ Object: id }));
      if (opts.length >= 2 && await stage("choose-target-set", legal({ resolution_prompt: { ChooseTargetSet: { description: "Up to two target creatures", options: opts, min: 0, max: 2, source_id: ids.hand[0], fixed: [] } } }), null, "mark")) {
        await clickHit(`(h) => h.id === ${opts[0].Object} && h.onClick`);
        await clickHit(`(h) => h.id === ${opts[1].Object} && h.onClick`);
        await clickHit("(h) => h.kind === 'button' && h.label === 'Confirm'");
        await expectSent("choose-target-set", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenTargetSet && a.ResolveChoice.choice.ChosenTargetSet.length === 2);
        seq++;
        await page.evaluate(({ seq, opts }) => window.mtgDebug.stage({ seq, legal: { actions: [], combat_prompt: null, castable_spells: [], activatable_abilities: [], context: "T", resolution_prompt: { ChooseTargetSet: { description: "d", options: opts, min: 0, max: 2, source_id: 1, fixed: [] } }, set_prompt: null }, combat: null }), { seq, opts });
        await page.keyboard.press("Escape");
        await expectSent("choose-target-set cancel", a => a.ResolveChoice && a.ResolveChoice.choice === "CancelCast");
      }
    }
    // 7. ChooseExileFromGraveyard with an empty board zone: rows in the panel, exact count.
    {
      const gy = ids.library.slice(0, 3); // stand-ins: the page only needs ids it can name
      if (await stage("choose-exile", legal({ resolution_prompt: { ChooseExileFromGraveyard: { description: "Exile two creature cards", options: gy, min: 2, max: 2, source_id: ids.hand[0] } } }), null, "mark")) {
        const disabled = await page.evaluate(() => { const b = window.mtg.hits.find(h => h.kind === 'button' && h.label === 'Confirm'); return b && !b.onClick; });
        if (!disabled) fail("choose-exile: Confirm enabled with nothing marked");
        await clickHit("(h, m) => h.kind === 'row' && h.y === Math.min(...m.hits.filter(x => x.kind === 'row').map(x => x.y))");
        await clickHit("(h, m) => h.kind === 'row' && h.y === Math.max(...m.hits.filter(x => x.kind === 'row').map(x => x.y))");
        await clickHit("(h) => h.kind === 'button' && h.label === 'Confirm'");
        await expectSent("choose-exile", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenExileSet && a.ResolveChoice.choice.ChosenExileSet.length === 2);
      }
    }
    // 7b. ChooseObjectSet as an activation's cost (#670): the creatures
    //     Skirsdag High Priest taps. Nothing is paid yet, so it can be backed
    //     out of; a plain object set (an effect resolving) cannot.
    {
      const cost = () => legal({ resolution_prompt: { ChooseObjectSet: { description: "Skirsdag High Priest: choose 2 untapped creatures you control to tap — part of the ability's cost", options: ids.mine.slice(0, 3), min: 2, max: 2, effect: { PayActivationTaps: { source_id: ids.mine[0] } } } } });
      if (await stage("object-set-cost", cost(), null, "mark")) {
        await clickHit("(h) => h.kind === 'button' && h.label === 'Cancel activation'");
        await expectSent("object-set-cost cancel", a => a.ResolveChoice && a.ResolveChoice.choice === "CancelCast");
      }
      const effect = () => legal({ resolution_prompt: { ChooseObjectSet: { description: "Exile two cards", options: ids.mine.slice(0, 3), min: 2, max: 2, effect: { CardEffect: { source_id: ids.mine[0], key: "k" } } } } });
      if (await stage("object-set-effect", effect(), null, "mark")) {
        const hasCancel = await page.evaluate(() => window.mtg.hits.some(h => h.kind === 'button' && /^Cancel/.test(h.label)));
        if (hasCancel) fail("object-set-effect: an effect resolving offered a cancel");
        else ok("object-set-effect → no cancel");
      }
    }
    // 8. ChooseXFunding: X = 2 from two single-mana sources.
    {
      const options = { pool: { Red: 1 }, groups: [{ name: "Forest", category: "BasicLand", source_ids: [ids.mine[0], ids.mine[1]], mana_per_tap: 1, mana_type: "Green" }], max_x: 3, x_discount: 0 };
      if (await stage("choose-x", legal({ resolution_prompt: { ChooseXFunding: { description: "Choose X for Devil's Play", options, source_id: ids.hand[0], is_ability: false } } }), null, "number")) {
        await page.keyboard.type("2");
        // What X = 2 spends is on screen before Enter commits it (#845).
        const drawn = await page.evaluate(() => {
          const orig = CanvasRenderingContext2D.prototype.fillText;
          const out = [];
          try {
            CanvasRenderingContext2D.prototype.fillText = function (s) { out.push(String(s)); return orig.apply(this, arguments); };
            window.mtgDebug.render();
          } finally { CanvasRenderingContext2D.prototype.fillText = orig; }
          return out;
        });
        if (!drawn.includes("X = 2: for X, 1 Red from the pool, tap Forest")) fail(`choose-x: the typed X's plan is not drawn: ${JSON.stringify(drawn.filter(s => s.startsWith("X")))}`);
        else ok("choose-x → plan drawn before Enter");
        await page.keyboard.press("Enter");
        await expectSent("choose-x", a => { const f = a.ResolveChoice && a.ResolveChoice.choice.XFunding; return f && f.pool.Red === 1 && f.taps.Forest === 1; });
      }
      // #995's review: six kinds floating are written in letters, so the
      // side panel draws every kind rather than "Pool: 2 White, 2 Blue, …".
      {
        const six = { ...options, pool: { White: 2, Blue: 2, Black: 2, Red: 3, Green: 2, Colorless: 2 }, max_x: 15 };
        if (await stage("choose-x-pool", legal({ resolution_prompt: { ChooseXFunding: { description: "Choose X for Devil's Play", options: six, source_id: ids.hand[0], is_ability: false } } }), null, "number")) {
          const drawn = await page.evaluate(() => {
            const orig = CanvasRenderingContext2D.prototype.fillText;
            const out = [];
            try {
              CanvasRenderingContext2D.prototype.fillText = function (s) { out.push(String(s)); return orig.apply(this, arguments); };
              window.mtgDebug.render();
            } finally { CanvasRenderingContext2D.prototype.fillText = orig; }
            return out;
          });
          if (!drawn.includes("Pool: 2W 2U 2B 3R 2G 2C")) fail(`choose-x-pool: ${JSON.stringify(drawn.filter(s => s.startsWith("Pool")))}`);
          else ok("choose-x-pool → every kind drawn");
        }
      }
      // #979: under a cost reduction on X the sources sum to less than the
      // largest X, and the modal says why, and the plan says what it pays.
      const reduced = { pool: {}, groups: [{ name: "Island", category: "BasicLand", source_ids: [ids.mine[0], ids.mine[1]], mana_per_tap: 1, mana_type: "Blue" }], max_x: 2, x_discount: 2 };
      if (await stage("choose-x-reduced", legal({ resolution_prompt: { ChooseXFunding: { description: "Choose X for Mikaeus, the Lunarch", options: reduced, source_id: ids.hand[0], is_ability: false } } }), null, "number")) {
        await page.keyboard.type("2");
        const drawn = await page.evaluate(() => {
          const orig = CanvasRenderingContext2D.prototype.fillText;
          const out = [];
          try {
            CanvasRenderingContext2D.prototype.fillText = function (s) { out.push(String(s)); return orig.apply(this, arguments); };
            window.mtgDebug.render();
          } finally { CanvasRenderingContext2D.prototype.fillText = orig; }
          return out;
        });
        if (!drawn.some(t => t.includes("A cost reduction pays the first 2 of X"))) fail(`choose-x-reduced: the reduction is not said: ${JSON.stringify(drawn.filter(s => /X|reduction/.test(s)))}`);
        else if (!drawn.some(t => t.includes("X = 2: nothing for X (the cost reduction pays 2)"))) fail(`choose-x-reduced: the plan does not say what the reduction pays: ${JSON.stringify(drawn.filter(s => s.startsWith("X")))}`);
        else ok("choose-x-reduced → the reduction's share of X is said");
        await page.keyboard.press("Enter");
        await expectSent("choose-x-reduced", a => { const f = a.ResolveChoice && a.ResolveChoice.choice.XFunding; return f && !f.taps.Island && f.x === 2; });
      }
      // #938: a long plan was one clipped line, and the cut fell on the
      // creatures the allocator spends last. It wraps, whole, in the modal
      // and in the panel beside it.
      const src = (name, category, n) => ({ name, category, source_ids: Array.from({ length: n }, (_, i) => ids.mine[i % ids.mine.length]), mana_per_tap: 1, mana_type: "Red" });
      const many = { pool: {}, groups: [src("Mountain", "BasicLand", 4), src("Forest", "BasicLand", 1), src("Shimmering Grotto", "NonbasicLand", 2), src("Avacyn's Pilgrim", "Creature", 2)], max_x: 9, x_discount: 0 };
      if (await stage("choose-x-long", legal({ resolution_prompt: { ChooseXFunding: { description: "Choose X for Devil's Play", options: many, source_id: ids.hand[0], is_ability: false } } }), null, "number")) {
        await page.keyboard.type("9");
        const drawn = await page.evaluate(() => {
          const orig = CanvasRenderingContext2D.prototype.fillText;
          const out = [];
          try {
            CanvasRenderingContext2D.prototype.fillText = function (s) { out.push(String(s)); return orig.apply(this, arguments); };
            window.mtgDebug.render();
          } finally { CanvasRenderingContext2D.prototype.fillText = orig; }
          return out;
        });
        const pilgrims = drawn.filter(t => t.includes("2x Avacyn's Pilgrim"));
        if (pilgrims.length < 2) fail(`choose-x-long: the creatures X taps are not drawn in the modal and the panel: ${JSON.stringify(drawn.filter(t => /X = 9|Pilgrim|Grotto/.test(t)))}`);
        else if (drawn.some(t => /Grot…|Avacyn.*…/.test(t))) fail(`choose-x-long: the plan is still clipped: ${JSON.stringify(drawn.filter(t => t.includes("…")))}`);
        else ok("choose-x-long → the whole plan is drawn, creatures included");
        // And the panel's text stays above its buttons, with the log open
        // (a 100px panel) and a refusal notice too (#938's review).
        for (const logOpen of [false, true]) {
          const clash = await page.evaluate((logOpen) => {
            window.mtg.logOpen = logOpen;
            window.mtg.notice = "X = 8 is not payable: the sources pay 0-7 and 9.";
            const orig = CanvasRenderingContext2D.prototype.fillText;
            const at = [];
            try {
              CanvasRenderingContext2D.prototype.fillText = function (s, x, y) { at.push({ s: String(s), x, y }); return orig.apply(this, arguments); };
              window.mtgDebug.render();
            } finally { CanvasRenderingContext2D.prototype.fillText = orig; }
            const buttons = window.mtg.hits.filter(h => h.kind === "button" && h.x >= 480);
            const top = Math.min(...buttons.map(b => b.y));
            const labels = new Set(buttons.map(b => b.label));
            const over = at.filter(t => t.x >= 480 && !labels.has(t.s) && t.y + 7 > top && t.y < top + 30);
            window.mtg.logOpen = false; window.mtg.notice = null;
            return { top, over: over.map(t => `${t.s}@${t.y}`) };
          }, logOpen);
          if (clash.over.length) fail(`choose-x-long${logOpen ? " (log open)" : ""}: panel text under the buttons at ${clash.top}: ${JSON.stringify(clash.over)}`);
          else ok(`choose-x-long${logOpen ? " (log open)" : ""} → the panel's text ends above its buttons`);
        }
      }
    }
    // 8a. AssignCombatDamage (#637): the amount is one number, none to
    //     everything left, answered as the prompt's index (amount - min).
    //     Enter alone is lethal, the engine's own default; out of range is
    //     refused with a notice and nothing sent.
    {
      const amount = () => legal({ actions: [], resolution_prompt: { AssignCombatDamage: {
        description: "Combat damage from Boar (5 power, CR 510.1c), divided among its blockers as you choose: how much of the 5 left goes to Bear? Any amount from 0 to 5, 2 or more is lethal; the rest goes on to Cub (lethal: 3), then p1 by trample, only if every blocker is assigned lethal damage (CR 702.19b)",
        attacker: ids.mine[0], blocker: ids.theirs[0] || ids.mine[1], min: 0, max: 5, lethal: 2,
        options: ["0 to Bear", "1 to Bear", "2 to Bear (lethal)", "3 to Bear (lethal)", "4 to Bear (lethal)", "5 to Bear (lethal)"], first_strike_only: false } } });
      if (await stage("assign-damage", amount(), null, "number")) {
        await page.keyboard.type("4");
        await page.keyboard.press("Enter");
        await expectSent("assign-damage", a => { const c = a.ResolveChoice && a.ResolveChoice.choice.ChosenIndex; return c && c[0] === 4 && c[1] === "4 to Bear (lethal)"; });
      }
      // No blocker comes before another: none of it is an answer (CR 510.1c).
      if (await stage("assign-damage-none", amount(), null, "number")) {
        await page.keyboard.type("0");
        await page.keyboard.press("Enter");
        await expectSent("assign-damage-none", a => { const c = a.ResolveChoice && a.ResolveChoice.choice.ChosenIndex; return c && c[0] === 0; });
      }
      if (await stage("assign-damage-enter", amount(), null, "number")) {
        await page.keyboard.press("Enter");
        await expectSent("assign-damage-enter", a => { const c = a.ResolveChoice && a.ResolveChoice.choice.ChosenIndex; return c && c[0] === 2; });
      }
      // A trampler's last blocker, from what is lethal to it (CR 702.19b):
      // the option's place in the list is not the amount.
      const last = legal({ actions: [], resolution_prompt: { AssignCombatDamage: {
        description: "Combat damage from Boar (5 power, CR 510.1c): how much of the 5 left goes to Bear? At least 2 (lethal), at most 5; the rest goes on to p1",
        attacker: ids.mine[0], blocker: ids.theirs[0] || ids.mine[1], min: 2, max: 5, lethal: 2,
        options: ["2 to Bear (lethal), 3 on to p1", "3 to Bear (lethal), 2 on to p1", "4 to Bear (lethal), 1 on to p1", "5 to Bear (lethal), 0 on to p1"], first_strike_only: false } } });
      if (await stage("assign-damage-last", last, null, "number")) {
        await page.keyboard.type("4");
        await page.keyboard.press("Enter");
        await expectSent("assign-damage-last", a => { const c = a.ResolveChoice && a.ResolveChoice.choice.ChosenIndex; return c && c[0] === 2 && c[1] === "4 to Bear (lethal), 1 on to p1"; });
      }
      if (await stage("assign-damage-refused", amount(), null, "number")) {
        const before = await page.evaluate(() => window.mtgDebug.sent.length);
        await page.keyboard.type("9");
        await page.keyboard.press("Enter");
        await page.waitForTimeout(60);
        const after = await page.evaluate(() => ({ sent: window.mtgDebug.sent.length, notice: window.mtg.notice }));
        if (after.sent !== before) fail("assign-damage-refused: 9 of at most 5 was sent");
        else if (!after.notice || !after.notice.includes("at most 5")) fail(`assign-damage-refused: notice ${JSON.stringify(after.notice)}`);
        else ok("assign-damage-refused → " + after.notice);
      }
    }
    // 8b. The X box reads what the terminal reads (#561). `Number("")` is
    //     0 and `Number.isInteger(0)` is true, so a bare Enter at an empty
    //     box used to announce X = 0 and complete the cast — #123's exact
    //     hazard, on the one prompt where the idle key commits instead of
    //     declining, whose fix went into cli.rs and never reached here.
    //     `Number` also took `0x2`, `0b11`, `2.0`, `1e1` and `-0`, none of
    //     which `str::parse::<u32>()` takes.
    {
      const options = { pool: { Red: 1 }, groups: [{ name: "Forest", category: "BasicLand", source_ids: [ids.mine[0], ids.mine[1]], mana_per_tap: 1, mana_type: "Green" }], max_x: 3, x_discount: 0 };
      const xPrompt = () => legal({ resolution_prompt: { ChooseXFunding: { description: "Choose X for Devil's Play", options, source_id: ids.hand[0], is_ability: false } } });
      // Every one of these the terminal refuses; so must the page.
      for (const token of ["", " ", "-0", "0x2", "0b11", "2.0", "1e1", "1_0", "2abc", "  "]) {
        if (!await stage(`x-refuses-${JSON.stringify(token)}`, xPrompt(), null, "number")) continue;
        if (token !== "") await page.keyboard.type(token);
        await page.keyboard.press("Enter");
        await page.waitForTimeout(60);
        const s = await lastSent();
        if (s && s.seq === seq) {
          fail(`x-refuses: ${JSON.stringify(token)} was ACCEPTED as ${JSON.stringify(s.action)}`);
        } else {
          const notice = await page.evaluate(() => window.mtg.notice || null);
          if (!notice) fail(`x-refuses: ${JSON.stringify(token)} refused with no message`);
          else ok(`x-refuses ${JSON.stringify(token)} → ${JSON.stringify(notice)}`);
        }
      }
      // Right-click backs out of the unpaid cast, as the Cancel button does (#802).
      const rightClick = () => page.evaluate(() => { const c = document.querySelector("canvas"); c.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })); });
      if (await stage("x-right-click", xPrompt(), null, "number")) {
        await rightClick();
        await expectSent("x-right-click", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenTarget === null);
      }
      // And out of the Concede question, back to the prompt it was asked over.
      if (await stage("concede-right-click", legal({ context: "MAIN PHASE 1", actions: ["PassPriority", "Concede"] }), null, "menu")) {
        const sent0 = await page.evaluate(() => window.mtgDebug.sent.length);
        await clickHit("(h) => h.kind === 'button' && h.label === 'Concede'");
        const asked = await page.evaluate(() => window.mtg.ui.title);
        await rightClick();
        await page.waitForTimeout(40);
        const back = await page.evaluate(() => ({ mode: window.mtg.ui.mode, sent: window.mtgDebug.sent.length }));
        if (!/concede/i.test(asked)) fail(`concede-right-click: the Concede button asked ${JSON.stringify(asked)}`);
        else if (back.mode !== "menu" || back.sent !== sent0) fail(`concede-right-click: ${JSON.stringify(back)}`);
        else ok("concede-right-click → back at the menu");
      }
      // And the forms it does take, which `str::parse::<u32>()` takes too.
      for (const [token, funded] of [["2", 2], ["+2", 2], ["002", 2], ["  3  ", 3], ["0", 0]]) {
        if (!await stage(`x-accepts-${JSON.stringify(token)}`, xPrompt(), null, "number")) continue;
        await page.keyboard.type(token);
        await page.keyboard.press("Enter");
        await expectSent(`x-accepts ${JSON.stringify(token)}`, a => {
          const f = a.ResolveChoice && a.ResolveChoice.choice.XFunding;
          if (!f) return false;
          const total = Object.values(f.pool || {}).reduce((n, v) => n + v, 0)
            + Object.values(f.taps || {}).reduce((n, v) => n + v, 0);
          return total === funded;
        });
      }
    }
    // 8c. #594: the page funded a smaller X than the player typed and said
    //     nothing at all — the terminal's "could not allocate" line was
    //     never ported here, so `notice` was null, the popover closed and
    //     the card was spent. On a board whose only source taps for two
    //     mana, X = 1 is payable by no allocation; X = 2 is, and #593 is
    //     that the page's greedy loop funded 1 for it.
    {
      const options = { pool: {}, groups: [
        { name: "Mountain", category: "Lands", source_ids: [ids.mine[0]], mana_per_tap: 1, colors_produced: ["Red"] },
        { name: "Sol Ring", category: "Rocks", source_ids: [ids.mine[1]], mana_per_tap: 2, colors_produced: [] },
      ], max_x: 3, x_discount: 0 };
      const xPrompt = () => legal({ resolution_prompt: { ChooseXFunding: { description: "Choose X for Devil's Play", options, source_id: ids.hand[0], is_ability: false } } });

      // Every value here is payable, so the prompt must not claim otherwise.
      if (await stage("x-payable-line", xPrompt(), null, "number")) {
        const summary = await page.evaluate(() => (window.mtg.ui.summary || []).join(" | "));
        if (/Payable X/.test(summary)) fail(`x-payable-line: 0-3 are all payable here, but the prompt said ${JSON.stringify(summary)}`);
        else ok("x-payable-line: no payable-set line when the whole range is payable");
        // And 2 is funded to the point rather than greedily to 1.
        await page.keyboard.type("2");
        await page.keyboard.press("Enter");
        await expectSent("x-exact-2", a => {
          const f = a.ResolveChoice && a.ResolveChoice.choice.XFunding;
          return f && (f.taps["Sol Ring"] || 0) === 2 && !f.taps.Mountain;
        });
      }

      // One 2/tap source and nothing else: payable X is 0 and 2.
      const only = { pool: {}, groups: [
        { name: "Sol Ring", category: "Rocks", source_ids: [ids.mine[1]], mana_per_tap: 2, colors_produced: [] },
      ], max_x: 2, x_discount: 0 };
      const onlyPrompt = () => legal({ resolution_prompt: { ChooseXFunding: { description: "Choose X for Devil's Play", options: only, source_id: ids.hand[0], is_ability: false } } });
      if (await stage("x-unpayable", onlyPrompt(), null, "number")) {
        const summary = await page.evaluate(() => (window.mtg.ui.summary || []).join(" | "));
        if (!/Payable X: 0, 2/.test(summary)) fail(`x-unpayable: the payable set is not stated: ${JSON.stringify(summary)}`);
        else ok("x-unpayable: the prompt states 'Payable X: 0, 2'");
        await page.keyboard.type("1");
        await page.keyboard.press("Enter");
        await page.waitForTimeout(60);
        const s = await lastSent();
        if (s && s.seq === seq) {
          fail(`x-unpayable: X = 1 was ACCEPTED as ${JSON.stringify(s.action)} — the card is spent for 0`);
        } else {
          const notice = await page.evaluate(() => window.mtg.notice || null);
          if (!notice || !/not payable/.test(notice)) fail(`x-unpayable: refused with no message (notice ${JSON.stringify(notice)})`);
          else ok(`x-unpayable: X = 1 → ${JSON.stringify(notice)}`);
        }
        // Still being asked, and the payable value goes through.
        await page.keyboard.type("2");
        await page.keyboard.press("Enter");
        await expectSent("x-unpayable-then-2", a => {
          const f = a.ResolveChoice && a.ResolveChoice.choice.XFunding;
          return f && (f.taps["Sol Ring"] || 0) === 2;
        });
      }
    }
    // 9. PayOrNot: the two offered actions as a list.
    {
      const actions = [rc({ PayDecision: true }), rc({ PayDecision: false })];
      if (await stage("pay-or-not", legal({ actions, resolution_prompt: { PayOrNot: { description: "Pay {1}?", spell_id: 1, source_spell_id: 2, cost: { symbols: [{ Generic: 1 }] } } } }), null, "list")) {
        await clickHit("(h, m) => h.kind === 'row' && h.y === Math.max(...m.hits.filter(x => x.kind === 'row').map(x => x.y))");
        await expectSent("pay-or-not", a => a.ResolveChoice && a.ResolveChoice.choice.PayDecision === false);
      }
      // #939: the engine puts the payment plan at the question's end, and a
      // two-line cap on the modal's title cut it off in nearly every one.
      const long = "Pay {1} to prevent Grizzly Bears from being countered? (Pay: tap Forest, Swamp, 3x Mountain, Shimmering Grotto)";
      if (await stage("pay-or-not-long", legal({ actions, resolution_prompt: { PayOrNot: { description: long, spell_id: 1, source_spell_id: 2, cost: { symbols: [{ Generic: 1 }] } } } }), null, "list")) {
        const drawn = await page.evaluate(() => {
          const orig = CanvasRenderingContext2D.prototype.fillText;
          const out = [];
          try {
            CanvasRenderingContext2D.prototype.fillText = function (s) { out.push(String(s)); return orig.apply(this, arguments); };
            window.mtgDebug.render();
          } finally { CanvasRenderingContext2D.prototype.fillText = orig; }
          return out;
        });
        const said = drawn.join(" ");
        // In the modal and in the panel beside it (#939's review).
        if (drawn.filter(t => /Grotto\)$/i.test(t)).length < 2 || drawn.some(t => t.endsWith("…"))) fail(`pay-or-not-long: the plan at the question's end is cut: ${JSON.stringify(drawn.filter(t => /Pay|Grotto|countered/.test(t)))}`);
        else ok("pay-or-not-long → the whole question, plan included");
        const fits = await page.evaluate(() => { const m = window.mtg.hits.find(h => h.kind === "modal"); return m && m.y >= 0 && m.y + m.h <= 360; });
        if (!fits) fail("pay-or-not-long: the modal runs off the board");
      }
    }
    // 10. A set prompt: bottom one of the hand.
    {
      if (await stage("bottom", legal({ context: "BOTTOM 1", set_prompt: { kind: "BottomAfterMulligan", player: ids.you, options: ids.hand, min: 1, max: 1 } }), null, "mark")) {
        await clickHit(`(h) => h.kind === 'hand' && h.id === ${ids.hand[0]}`);
        await clickHit("(h) => h.kind === 'button' && h.label === 'Confirm'");
        await expectSent("bottom", a => a.BottomCards && a.BottomCards.cards[0] === ids.hand[0]);
      }
    }
    // 10b. Concede at every prompt (#676): a combat declaration, a set
    //      prompt and a resolution prompt all carry the button; "No" puts the
    //      question back as it was, "Yes, concede" sends Concede.
    {
      const mineCreatures = ids.creatures.filter(id => ids.mine.includes(id));
      const cases = [
        ["concede-combat", legal({ context: "DECLARE ATTACKERS" }), { ChooseAttackers: { eligible: mineCreatures.length ? mineCreatures : ids.mine.slice(0, 1), must_attack: [], defending_player: ids.opp, defending_planeswalkers: [] } }, "attackers"],
        ["concede-set", legal({ context: "BOTTOM 1", set_prompt: { kind: "BottomAfterMulligan", player: ids.you, options: ids.hand, min: 1, max: 1 } }), null, "mark"],
        ["concede-resolution", legal({ resolution_prompt: { AssignCombatDamage: { description: "Combat damage", attacker: ids.mine[0], blocker: ids.mine[1], min: 2, max: 3, lethal: 2, options: ["2", "3"], first_strike_only: false } } }), null, "number"],
      ];
      for (const [name, l, combat, mode] of cases) {
        if (!(await stage(name, l, combat, mode))) continue;
        await clickHit("(h) => h.kind === 'button' && h.label === 'Concede'");
        // The confirmation lists "Yes, concede" above "No".
        await clickHit("(h, m) => h.kind === 'row' && h.y === Math.max(...m.hits.filter(x => x.kind === 'row').map(x => x.y))");
        const back = await page.evaluate(() => window.mtg.ui && window.mtg.ui.mode);
        if (back !== mode) fail(`${name}: "No" left the ${back} widget, not the ${mode} one`);
        await clickHit("(h) => h.kind === 'button' && h.label === 'Concede'");
        await clickHit("(h, m) => h.kind === 'row' && h.y === Math.min(...m.hits.filter(x => x.kind === 'row').map(x => x.y))");
        await expectSent(name, a => a === "Concede");
      }
    }
    // 11. Combat: attackers with a planeswalker to choose, and blockers with menace.
    {
      const mineCreatures = ids.creatures.filter(id => ids.mine.includes(id));
      const theirCreatures = ids.creatures.filter(id => ids.theirs.includes(id));
      if (mineCreatures.length) {
        const combat = { ChooseAttackers: { eligible: mineCreatures, must_attack: [], defending_player: ids.opp, defending_planeswalkers: [ids.theirs[0]].filter(Boolean) } };
        if (await stage("attackers", legal({ context: "DECLARE ATTACKERS" }), combat, "attackers")) {
          await clickHit(`(h) => h.id === ${mineCreatures[0]} && h.onClick`);
          if (ids.theirs[0]) {
            await clickHit(`(h) => h.id === ${mineCreatures[0]} && h.onClick`); // cycle to the planeswalker
            await clickHit("(h) => h.kind === 'button' && h.label.startsWith('Attack')");
            await expectSent("attackers", a => a.DeclareAttackers && a.DeclareAttackers.planeswalker_attacks.length === 1 && a.DeclareAttackers.attackers.length === 0);
          } else {
            await clickHit("(h) => h.kind === 'button' && h.label.startsWith('Attack')");
            await expectSent("attackers", a => a.DeclareAttackers && a.DeclareAttackers.attackers.length === 1);
          }
        }
        // "All" is the CLI's `all`: every eligible creature in one click (#643).
        if (await stage("attack-all", legal({ context: "DECLARE ATTACKERS" }), { ChooseAttackers: { eligible: mineCreatures, must_attack: [], defending_player: ids.opp, defending_planeswalkers: [] } }, "attackers")) {
          await clickHit("(h) => h.kind === 'button' && h.label === 'All'");
          await clickHit("(h) => h.kind === 'button' && h.label.startsWith('Attack')");
          await expectSent("attack-all", a => a.DeclareAttackers && a.DeclareAttackers.attackers.length === mineCreatures.length);
        }
        const attackers = theirCreatures.length ? theirCreatures : [ids.theirs[0]].filter(Boolean);
        if (attackers.length) {
          const legalBlocks = {}; for (const b of mineCreatures) legalBlocks[b] = attackers;
          const combatB = { ChooseBlockers: { eligible_blockers: mineCreatures, attackers, legal_blocks: legalBlocks, min_blockers: { [attackers[0]]: 2 } } };
          if (await stage("blockers", legal({ context: "DECLARE BLOCKERS" }), combatB, "blockers")) {
            await clickHit(`(h) => h.id === ${mineCreatures[0]} && h.onClick`);
            await clickHit(`(h) => h.id === ${attackers[0]} && h.onClick`);
            const blocked = await page.evaluate(() => window.mtg.ui.assignments.size);
            if (blocked !== 1) fail(`blockers: ${blocked} assignments after pairing`);
            // One blocker on a menace attacker: Confirm is refused.
            const disabled = await page.evaluate(() => { window.mtgDebug.render(); const b = window.mtg.hits.find(h => h.kind === 'button' && h.label.startsWith('Block')); return b && !b.onClick; });
            if (!disabled) fail("blockers: a single blocker on a menace attacker was confirmable");
            await clickHit(`(h) => h.id === ${mineCreatures[0]} && h.onClick`); // unassign
            // A selected blocker is a block half made (#805): Enter does not
            // throw it away as "No blocks", and Escape and right-click put it down.
            const blockState = () => page.evaluate(() => ({ sent: window.mtgDebug.sent.length, sel: window.mtg.ui.selectedBlocker, notice: window.mtg.notice }));
            await clickHit(`(h) => h.id === ${mineCreatures[0]} && h.onClick`);
            const before = await blockState();
            await page.keyboard.press("Enter");
            await page.waitForTimeout(60);
            const afterEnter = await blockState();
            if (!before.sel) fail("blockers-selected: a click did not select the blocker");
            else if (afterEnter.sent !== before.sent) fail("blockers-selected: Enter sent an answer over a selected blocker");
            else if (afterEnter.sel !== before.sel || !(afterEnter.notice || "").includes("blocks nothing")) fail(`blockers-selected: Enter → ${JSON.stringify(afterEnter)}`);
            else ok("blockers-selected Enter → " + afterEnter.notice);
            await page.keyboard.press("Escape");
            await page.waitForTimeout(60);
            if ((await blockState()).sel !== null) fail("blockers-selected: Escape did not put the blocker down");
            await clickHit(`(h) => h.id === ${mineCreatures[0]} && h.onClick`);
            await page.evaluate(() => { const c = document.querySelector("canvas"); c.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })); });
            await page.waitForTimeout(60);
            if ((await blockState()).sel !== null) fail("blockers-selected: right-click did not put the blocker down");
            await clickHit(`(h) => h.id === ${attackers[0]} && h.onClick`);
            const lone = await blockState();
            if (!(lone.notice || "").includes("Click one of your creatures first")) fail(`blockers: an attacker clicked with nothing selected said ${JSON.stringify(lone.notice)}`);
            await clickHit("(h) => h.kind === 'button' && h.label.startsWith('No block')");
            await expectSent("blockers", a => a.DeclareBlockers && a.DeclareBlockers.assignments.length === 0);
          }
        }
      } else ok("no creature of ours yet; combat widgets skipped");
    }
    // 11b. Two same-named sources (#786): a prompt the engine tagged
    // "[source 2/2, #id]" points at that permanent — the inspector shows it
    // and the board outlines it — and the ordering rows are each keyed by
    // their source, so hovering one shows which it is.
    {
      const yn = (v) => rc({ YesNoDecision: v });
      const seen = [];
      for (const id of ids.mine.slice(0, 2)) {
        const ctx = `Transform Thraben Sentry into Thraben Militia? [source 2/2, #${id}]`;
        if (!await stage(`source-tag-${id}`, legal({ actions: [yn(true), yn(false)], context: ctx, resolution_prompt: { YesNo: { description: "Transform Thraben Sentry into Thraben Militia?", source_card: id } } }), null, "list")) continue;
        seen.push(await page.evaluate((id) => { window.mtgDebug.render(); const m = window.mtg; const lit = m.hits.filter(h => h.kind === "perm" && h.key === `o${id}`).length;
          return { selected: m.selected, source: m.ui.source, keepBoard: m.ui.keepBoard, hint: m.ui.hint, lit }; }, id));
      }
      if (seen.length === 2) {
        const [a, b] = seen;
        if (a.selected !== ids.mine[0] || b.selected !== ids.mine[1]) fail(`source-tag: the inspector shows ${a.selected} and ${b.selected}, not the two sources`);
        else if (a.source === b.source || !a.keepBoard) fail(`source-tag: ${JSON.stringify(seen)}`);
        else if (!/outlined on the board/.test(a.hint)) fail(`source-tag: the hint says ${JSON.stringify(a.hint)}`);
        else ok("source-tag → " + a.hint);
      }
      const opts = ids.mine.slice(0, 2).map(id => `Thraben Sentry trigger (may transform Thraben Sentry) [source 2/2, #${id}]`);
      if (opts.length === 2 && await stage("source-tag-order", legal({ actions: [rc({ ChosenOrder: [0, 1] })], context: "Order", resolution_prompt: { ChooseTriggerOrder: { description: "Order", options: opts, ap_queue: true, indices: [0, 1], details: [] } } }), null, "order")) {
        const keys = await page.evaluate(() => { window.mtgDebug.render(); return window.mtg.hits.filter(h => h.kind === "row" && h.key).map(h => h.key); });
        if (JSON.stringify(keys) !== JSON.stringify(ids.mine.slice(0, 2).map(id => `o${id}`))) fail(`source-tag-order: row keys ${JSON.stringify(keys)}`);
        else ok("source-tag-order rows keyed " + keys.join(", "));
      }
    }
    // 12. An unknown prompt kind: the offered actions as a list, never nothing.
    {
      const actions = [rc({ ChosenIndex: [0, "Left"] }), rc({ ChosenIndex: [1, "Right"] })];
      if (await stage("unknown-kind", legal({ actions, resolution_prompt: { ChooseSomethingNew: { description: "A prompt from the future", options: ["Left", "Right"] } } }), null, "list")) {
        // Right-click where it cannot back out says so, as Escape does (#803).
        await page.evaluate(() => { const c = document.querySelector("canvas"); c.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })); });
        await page.waitForTimeout(40);
        const said = await page.evaluate(() => window.mtg.notice);
        if (!(said || "").startsWith("Right-click does not answer this")) fail(`right-click at a list said ${JSON.stringify(said)}`);
        else ok("right-click at a list → " + said);
        await clickHit("(h, m) => h.kind === 'row' && h.y === Math.max(...m.hits.filter(x => x.kind === 'row').map(x => x.y))");
        await expectSent("unknown-kind", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenIndex[1] === "Right");
      }
    }
    // 13. The priority menu with a cast that needs a target, and an ability with a sacrifice.
    {
      const target = ids.theirs[0] || ids.mine[1];
      const cs = { object_id: ids.hand[0], name: "Test Bolt", is_flashback: false, target_spec: { SingleTarget: [{ Object: target }, { Player: ids.opp }] }, tap_plan: [[ids.mine[0], 0]], exile_x_from_gy_max: null, sacrifice_options: [], additional_cost_label: null, alternative_cost: null, from_graveyard: false };
      const actions = ["PassPriority", "Concede", { CastSpell: { object_id: ids.hand[0], targets: [{ Object: target }], sacrifice: null, exile_count: null, exile_ids: [], alternative_cost: null, tap_plan: [[ids.mine[0], 0]] } }];
      if (await stage("menu-cast", legal({ context: "MAIN PHASE 1", actions, castable_spells: [cs] }), null, "menu")) {
        await clickHit(`(h) => h.kind === 'hand' && h.id === ${ids.hand[0]}`);
        await clickHit("(h, m) => h.kind === 'row' && m.popover");
        const mode = await page.evaluate(() => window.mtg.ui.mode);
        if (mode !== "pick") fail(`menu-cast: after choosing Cast the widget is ${mode}, expected pick`);
        await clickHit(`(h) => h.kind === 'player' && h.pid === ${ids.opp}`);
        await expectSent("menu-cast", a => a.CastSpell && a.CastSpell.targets[0].Player === ids.opp && a.CastSpell.tap_plan.length === 1);
      }
      // A refusal does not outlive the prompt it refused (#804): Enter at the
      // target pick is refused, Escape backs out to the menu, and the menu
      // does not carry "Enter does not answer this … or press Cancel".
      if (await stage("menu-cast-back", legal({ context: "MAIN PHASE 1", actions, castable_spells: [cs] }), null, "menu")) {
        await clickHit(`(h) => h.kind === 'hand' && h.id === ${ids.hand[0]}`);
        await clickHit("(h, m) => h.kind === 'row' && m.popover");
        await page.keyboard.press("Enter");
        await page.waitForTimeout(40);
        const refused = await page.evaluate(() => window.mtg.notice);
        await page.keyboard.press("Escape");
        await page.waitForTimeout(40);
        const back = await page.evaluate(() => ({ mode: window.mtg.ui.mode, notice: window.mtg.notice }));
        if (!(refused || "").startsWith("Enter does not answer this")) fail(`menu-cast-back: Enter at the pick said ${JSON.stringify(refused)}`);
        else if (back.mode !== "menu" || back.notice) fail(`menu-cast-back: after Escape ${JSON.stringify(back)}`);
        else ok("menu-cast-back: the refusal went with the pick");
      }
      const ab = { object_id: ids.mine[0], ability_index: 0, source_card_id: null, name: "Sac outlet", description: "Sacrifice a creature: draw a card", target_options: [], tap_plan: [],
        option_combos: [{ targets: [], sacrifice: ids.mine[0] }, { targets: [], sacrifice: ids.mine[1] }] };
      const actions2 = ["PassPriority", { ActivateAbility: { object_id: ids.mine[0], ability_index: 0, targets: [], tap_plan: [], sacrifice: ids.mine[0], x_value: null, source_card_id: null } }];
      if (await stage("menu-ability", legal({ context: "MAIN PHASE 1", actions: actions2, activatable_abilities: [ab] }), null, "menu")) {
        await clickHit(`(h) => h.kind === 'perm' && h.id === ${ids.mine[0]}`);
        await clickHit("(h, m) => h.kind === 'row' && m.popover");
        // Two identical untapped basics stack on the board, so the pick
        // may show only one of the two; any highlighted permanent will do.
        await clickHit("(h, m) => h.kind === 'perm' && h.onClick && m.ui.mode === 'pick'");
        await expectSent("menu-ability", a => a.ActivateAbility && [ids.mine[0], ids.mine[1]].includes(a.ActivateAbility.sacrifice));
      }
      // Enter passes.
      if (await stage("menu-pass", legal({ context: "MAIN PHASE 1", actions: ["PassPriority", "Concede"] }), null, "menu")) {
        await page.keyboard.press("Enter");
        await expectSent("menu-pass", a => a === "PassPriority");
      }
      // `f` says what engaging passed up, on the frame after it (#795), and
      // counts one spell however many targets it was offered at (#797).
      if (ids.hand.length) {
        const castAt = (t) => ({ CastSpell: { object_id: ids.hand[0], targets: [{ Player: t }], sacrifice: null, exile_count: null, exile_ids: [], alternative_cost: null, tap_plan: [] } });
        if (await stage("f-notice", legal({ context: "MAIN PHASE 1", actions: ["PassPriority", "Concede", castAt(ids.you), castAt(ids.opp)] }), null, "menu")) {
          await page.evaluate(() => { const v = window.mtg.view; v.stack = []; });
          await page.keyboard.press("f");
          await page.waitForTimeout(60);
          const after = await page.evaluate(() => ({ notice: window.mtg.notice, autoPass: window.mtg.autoPass }));
          if (!after.autoPass) ok(`f-notice: auto-pass not engaged here (${after.notice}); skipped`);
          else if (!(after.notice || "").includes("declined 1 spell/ability/land play")) fail(`f-notice: ${JSON.stringify(after)}`);
          else ok("f-notice → " + after.notice);
          // And it outlasts the passes auto-pass answers unseen after it.
          if (after.autoPass) {
            const kept = await page.evaluate((seq) => {
              window.mtgDebug.message({ type: "decision", seq, view: window.mtg.view, combat: null,
                legal: { actions: ["PassPriority", "Concede"], combat_prompt: null, castable_spells: [], activatable_abilities: [], context: "UPKEEP", resolution_prompt: null, set_prompt: null } });
              return window.mtg.notice;
            }, seq + 500);
            if (kept !== after.notice) fail(`f-notice: the next unseen pass replaced it with ${JSON.stringify(kept)}`);
          }
          // The seat's echo of the setting keeps the count (#796).
          if (after.autoPass) {
            await page.evaluate((t) => window.mtgDebug.message({ type: "settings", stop_at_pass: false, auto_pass_since_turn: t }), after.autoPass.sinceTurn);
            const kept = await page.evaluate(() => window.mtg.autoPass);
            if (!kept || kept.declined !== 1) fail(`f-notice: the settings echo left ${JSON.stringify(kept)}`);
            await page.evaluate(() => window.mtgDebug.message({ type: "settings", stop_at_pass: false, auto_pass_since_turn: null }));
          }
        }
      }
      // A pass-only Main Phase 1 is answered unseen, and auto-pass ran on
      // past it into the next turn, passing what it would have shown (#972).
      // The next priority it is shown ends it, on the opponent's turn too.
      {
        const res = await page.evaluate((seq) => {
          const m = window.mtg, v = m.view;
          const was = { turn: v.turn_number, step: v.step, active: v.active_player, stack: v.stack };
          m.stopAtPass = false;
          m.autoPass = { sinceTurn: was.turn, declined: 0 };
          const menu = (actions, context) => ({ actions, combat_prompt: null, castable_spells: [], activatable_abilities: [], context, resolution_prompt: null, set_prompt: null });
          const n0 = window.mtgDebug.sent.length;
          Object.assign(v, { turn_number: was.turn + 1, step: "PrecombatMain", active_player: v.you, stack: [] });
          window.mtgDebug.message({ type: "decision", seq, view: v, combat: null, legal: menu(["PassPriority", "Concede"], null) });
          const afterMain = { autoPass: m.autoPass, sent: window.mtgDebug.sent.length - n0 };
          const cast = { CastSpell: { object_id: m.view.your_hand.length ? m.view.your_hand[0].object_id : 1, targets: [], sacrifice: null, exile_count: null, exile_ids: [], alternative_cost: null, tap_plan: [] } };
          Object.assign(v, { turn_number: was.turn + 2, step: "EndStep", active_player: 1 - v.you });
          window.mtgDebug.message({ type: "decision", seq: seq + 1, view: v, combat: null, legal: menu(["PassPriority", "Concede", cast], "END STEP") });
          const out = { afterMain, autoPass: m.autoPass, notice: m.notice, mode: m.ui && m.ui.mode };
          Object.assign(v, { turn_number: was.turn, step: was.step, active_player: was.active, stack: was.stack });
          m.autoPass = null;
          return out;
        }, seq + 550);
        if (res.afterMain.sent !== 1) fail(`f-main-went-by: the pass-only main was not passed unseen (${JSON.stringify(res)})`);
        else if (res.autoPass) fail(`f-main-went-by: auto-pass still on the turn after (${JSON.stringify(res)})`);
        else if (!(res.notice || "").startsWith("Auto-pass off: your main phase went by.")) fail(`f-main-went-by: notice ${JSON.stringify(res.notice)}`);
        else if (res.mode !== "menu") fail(`f-main-went-by: the priority is not shown (${JSON.stringify(res)})`);
        else ok("f-main-went-by → " + res.notice);
      }
      // A double-click on Pass that straddles the next decision passes once
      // (#806): the second click would answer a question nobody saw drawn.
      const passMenu = legal({ context: "MAIN PHASE 1", actions: ["PassPriority", "Concede"] });
      if (await stage("double-pass", passMenu, null, "menu")) {
        const box = await page.evaluate(() => { window.mtgDebug.render(); const h = window.mtg.hits.find(h => h.kind === "button" && /pass/i.test(h.label)); return h ? [h.x + h.w / 2, h.y + h.h / 2] : null; });
        if (!box) fail("double-pass: no Pass button");
        else {
          const sent0 = await page.evaluate(() => window.mtgDebug.sent.length);
          await page.mouse.move(box[0] * 2, box[1] * 2);
          await page.mouse.down({ clickCount: 1 }); await page.mouse.up({ clickCount: 1 });
          await stage("double-pass-next", legal({ context: "BEGIN COMBAT", actions: ["PassPriority", "Concede"] }), null, "menu");
          await page.mouse.down({ clickCount: 2 }); await page.mouse.up({ clickCount: 2 });
          await page.waitForTimeout(60);
          const after = await page.evaluate(() => ({ sent: window.mtgDebug.sent.length, notice: window.mtg.notice, mode: window.mtg.ui && window.mtg.ui.mode }));
          if (after.sent !== sent0 + 1) fail(`double-pass: ${after.sent - sent0} passes sent for one double-click`);
          else if (after.mode !== "menu" || !(after.notice || "").includes("new question")) fail(`double-pass: ${JSON.stringify(after)}`);
          else ok("double-pass → " + after.notice);
          // A deliberate click on the new decision goes through.
          await page.mouse.down({ clickCount: 1 }); await page.mouse.up({ clickCount: 1 });
          await expectSent("double-pass-then-click", a => a === "PassPriority");
        }
      }
      // A held Enter is the keyboard's double-click: its repeats do not answer
      // a question in its first moments on screen (#806's review).
      if (ids.hand.length) {
        const res = await page.evaluate((seq) => {
          const m = window.mtg; m.autoPass = null;
          const cast = { CastSpell: { object_id: m.view.your_hand[0].object_id, targets: [], sacrifice: null, exile_count: null, exile_ids: [], alternative_cost: null, tap_plan: [] } };
          window.mtgDebug.message({ type: "decision", seq, view: m.view, combat: null,
            legal: { actions: ["PassPriority", "Concede", cast], combat_prompt: null, castable_spells: [], activatable_abilities: [], context: "MAIN PHASE 1", resolution_prompt: null, set_prompt: null } });
          const n0 = window.mtgDebug.sent.length;
          window.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", repeat: true, bubbles: true, cancelable: true }));
          const afterRepeat = window.mtgDebug.sent.length - n0;
          window.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
          return { afterRepeat, afterPress: window.mtgDebug.sent.length - n0 };
        }, seq + 600);
        if (res.afterRepeat !== 0) fail(`held-enter: a repeat answered a question just drawn (${JSON.stringify(res)})`);
        else if (res.afterPress !== 1) fail(`held-enter: a fresh Enter did not pass (${JSON.stringify(res)})`);
        else ok("held-enter: a repeat waits, a press passes");
      }
      // Nor do a held Escape's: they cancelled the next question the moment
      // it was drawn, a "Cancel cast" nobody saw (#852's review).
      if (ids.hand.length) {
        const esc = await page.evaluate((seq) => {
          const m = window.mtg; m.autoPass = null;
          const opts = m.view.your_hand.map(c => c.object_id);
          window.mtgDebug.message({ type: "decision", seq, view: m.view, combat: null,
            legal: { actions: [], combat_prompt: null, castable_spells: [], activatable_abilities: [], context: "T",
              resolution_prompt: { ChooseExileFromGraveyard: { description: "Exile a card", options: opts, min: 1, max: 1, source_id: opts[0] } }, set_prompt: null } });
          const n0 = window.mtgDebug.sent.length;
          window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", repeat: true, bubbles: true, cancelable: true }));
          const afterRepeat = window.mtgDebug.sent.length - n0;
          window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
          return { afterRepeat, afterPress: window.mtgDebug.sent.length - n0 };
        }, seq + 601);
        if (esc.afterRepeat !== 0) fail(`held-escape: a repeat cancelled a question just drawn (${JSON.stringify(esc)})`);
        else if (esc.afterPress !== 1) fail(`held-escape: a fresh Escape did not cancel (${JSON.stringify(esc)})`);
        else ok("held-escape: a repeat waits, a press cancels");
      }
    }
    // 14. Enter at a mark prompt: refuses out loud below the minimum, and
    // never commits an empty answer nobody chose. Enter is the idle key —
    // in menu mode it passes priority — so landing on an "up to N" mark
    // with that habit used to throw the whole optional effect away in one
    // keystroke, and below the minimum it did nothing and said nothing
    // (issues #518, #520, #524).
    const notice = () => page.evaluate(() => window.mtg.notice);
    const expectNothingSent = async (name) => {
      const s = await lastSent();
      if (s && s.seq === seq) fail(`${name}: sent ${JSON.stringify(s.action)} — the prompt should have refused`);
      else ok(`${name}: nothing sent`);
    };
    {
      // (a) below the minimum — the DISCARD 1 CARD dead end.
      if (await stage("mark-enter-below-min", legal({ context: "DISCARD 1 CARD", set_prompt: { kind: "DiscardToHandSize", player: ids.you, options: ids.hand, min: 1, max: 1 } }), null, "mark")) {
        for (let i = 0; i < 3; i++) await page.keyboard.press("Enter");
        await page.waitForTimeout(60);
        await expectNothingSent("mark-enter-below-min");
        const n = await notice();
        if (!n || !/mark exactly 1 card/.test(n)) fail(`mark-enter-below-min: notice was ${JSON.stringify(n)}`);
        else ok(`mark-enter-below-min: said "${n}"`);
        // And it is still answerable by marking one.
        await clickHit(`(h) => h.kind === 'hand' && h.id === ${ids.hand[0]}`);
        await clickHit("(h) => h.kind === 'button' && h.label === 'Confirm'");
        await expectSent("mark-enter-below-min recovers", a => a.DiscardCards && a.DiscardCards.cards.length === 1);
      }
      // (b) min 0 — the idle key must not be an answer (#262's rule).
      const gy = ids.library.slice(0, 3);
      if (await stage("mark-enter-at-min-zero", legal({ resolution_prompt: { ChooseExileFromGraveyard: { description: "Exile up to three cards", options: gy, min: 0, max: 3, source_id: ids.hand[0] } } }), null, "mark")) {
        await page.keyboard.press("Enter");
        await page.waitForTimeout(60);
        await expectNothingSent("mark-enter-at-min-zero");
        const n = await notice();
        if (!n || !/nothing marked/.test(n)) fail(`mark-enter-at-min-zero: notice was ${JSON.stringify(n)}`);
        else ok(`mark-enter-at-min-zero: said "${n}"`);
        // Saying none on purpose still works, and says so on a button.
        await clickHit("(h) => h.kind === 'button' && h.label === 'Confirm none'");
        await expectSent("mark-confirm-none", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenExileSet && a.ResolveChoice.choice.ChosenExileSet.length === 0);
      }
      // (c) once the player has marked something and unmarked it again,
      // the empty answer IS theirs, and Enter takes it.
      if (await stage("mark-enter-after-touching", legal({ resolution_prompt: { ChooseExileFromGraveyard: { description: "Exile up to three cards", options: gy, min: 0, max: 3, source_id: ids.hand[0] } } }), null, "mark")) {
        await clickHit("(h, m) => h.kind === 'row' && h.y === Math.min(...m.hits.filter(x => x.kind === 'row').map(x => x.y))");
        await clickHit("(h, m) => h.kind === 'row' && h.y === Math.min(...m.hits.filter(x => x.kind === 'row').map(x => x.y))");
        await page.keyboard.press("Enter");
        await page.waitForTimeout(60);
        await expectSent("mark-enter-after-touching", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenExileSet && a.ResolveChoice.choice.ChosenExileSet.length === 0);
      }
      // (d) the order widget: every arrangement is legal, so Enter answers.
      {
        const options = ["Doomed Traveler's trigger", "Mausoleum Guard's trigger"];
        const actions = options.map((o, i) => rc({ ChosenIndex: [i, o] }));
        if (await stage("order-enter", legal({ actions, resolution_prompt: { ChooseTriggerOrder: { description: "Order the triggers", options, ap_queue: true, indices: [0, 1], details: [] } } }), null, "order")) {
          await page.keyboard.press("Enter");
          await page.waitForTimeout(60);
          await expectSent("order-enter", a => a.ResolveChoice && JSON.stringify(a.ResolveChoice.choice.ChosenOrder) === "[0,1]");
        }
      }
    }
    // 15. The inspector: what it is about, and what it says.
    //
    // The facts and the P/T lines are read back through the page's own
    // `mtgDebug.inspect`, which resolves the hovered thing exactly as the
    // renderer does. The view is edited in place first, so a board these
    // seeds do not reach can still be asked about.
    {
      const perm = ids.mine[0];
      // (a) an activated ability on the stack carries its SOURCE
      // permanent's id (view.rs), and the page indexed the stack last, so
      // the ability replaced the permanent: hovering the Ghoulcaller's Bell
      // on the battlefield showed the ability and none of the permanent.
      const both = await page.evaluate((perm) => {
        const m = window.mtg;
        const p = m.view.battlefield.find(x => x.object_id === perm);
        m.view.stack = [{ object_id: perm, card_id: 1, name: `${p.name} ability`, controller: m.view.you, targets: [], x_value: null }];
        const chip = window.mtgDebug.inspect("s0", "stack");
        const board = window.mtgDebug.inspect(`o${perm}`, "perm");
        // The chip is not the source permanent to a click (#807): keyed by
        // its slot, never `o<source>`.
        window.mtgDebug.render();
        const chipKeys = m.hits.filter(h => h.kind === "stack").map(h => h.key);
        m.view.stack = [];
        return { chip, board, permName: p.name, chipKeys };
      }, perm);
      if (JSON.stringify(both.chipKeys) !== JSON.stringify(["s0"])) fail(`stack-chip-key: an ability's chip is keyed ${JSON.stringify(both.chipKeys)}`);
      // And a click on it does not select the source permanent (#807).
      if (await stage("stack-chip-click", legal({ context: "MAIN PHASE 1", actions: ["PassPriority", "Concede"] }), null, "menu")) {
        await page.evaluate((perm) => { const m = window.mtg; const p = m.view.battlefield.find(x => x.object_id === perm);
          m.view.stack = [{ object_id: perm, card_id: 1, name: `${p.name} ability`, controller: m.view.you, targets: [], x_value: null }]; m.selected = null; }, perm);
        await clickHit("(h) => h.kind === 'stack'");
        const sel = await page.evaluate(() => { const s = window.mtg.selected; window.mtg.view.stack = []; window.mtgDebug.render(); return s; });
        if (sel !== null) fail(`stack-chip-click: a click on an ability's chip selected object ${sel}`);
        else ok("stack-chip-click: the chip selects nothing");
      }
      if (!both.chip || both.chip.zone !== "stack" || !/ ability$/.test(both.chip.name))
        fail(`stack-chip-inspect: ${JSON.stringify(both.chip)}`);
      else ok(`stack-chip-inspect → ${both.chip.name} (${both.chip.zone})`);
      if (!both.board || both.board.zone !== "battlefield" || both.board.name !== both.permName)
        fail(`source-permanent-inspect: an ability on the stack overwrote its source — ${JSON.stringify(both.board)}`);
      else ok(`source-permanent-inspect → ${both.board.name} (${both.board.zone})`);

      // (b) two triggers at once are two different things, though the view
      // gives them both ObjectId(0).
      const triggers = await page.evaluate(() => {
        const m = window.mtg;
        m.view.stack = [
          { object_id: 0, card_id: 0, name: "Doomed Traveler's dies trigger (a)", controller: m.view.you, targets: [], x_value: null },
          { object_id: 0, card_id: 0, name: "Elder Cathar's dies trigger (b)", controller: m.view.you, targets: [], x_value: null },
        ];
        window.mtgDebug.render();
        const chips = window.mtg.hits.filter(h => h.kind === "stack");
        const out = chips.map(h => { const was = m.hover; m.hover = h; const r = window.mtgDebug.inspectHover(); m.hover = was; return r && r.name; });
        m.view.stack = [];
        return out;
      });
      if (triggers.length !== 2 || triggers[0] === triggers[1])
        fail(`two-triggers-inspect: both chips resolved to ${JSON.stringify(triggers)}`);
      else ok(`two-triggers-inspect → ${JSON.stringify(triggers)}`);

      // (b2) #991: a deep stack's chips stop short of the turn line, a "+N"
      // chip counts the rest, and it opens every entry as a chip would be.
      const deep = await page.evaluate(() => {
        const m = window.mtg;
        const out = [];
        for (const n of [5, 6, 12, 60]) {
          m.view.stack = Array.from({ length: n }, (_, i) => ({ object_id: 0, card_id: 0, name: `Trigger ${i}`,
            controller: i % 2, targets: [], x_value: null }));
          m.overlay = null;
          window.mtgDebug.render();
          const chips = m.hits.filter(h => h.kind === "stack");
          const more = m.hits.find(h => h.kind === "zone" && h.zone === "stack");
          const right = Math.max(...chips.map(h => h.x + h.w), more ? more.x + more.w : 0);
          let listed = null, pages = null;
          if (more) {
            more.onClick(); window.mtgDebug.render();
            const seen = new Set();
            for (let p = 0; p < 10; p++) {
              m.overlay.page = p; window.mtgDebug.render();
              m.hits.filter(h => h.kind === "stack").forEach(h => seen.add(h.stackIndex));
            }
            listed = seen.size;
            m.overlay = null;
          }
          out.push({ n, chips: chips.length, more: !!more, right, listed });
        }
        m.view.stack = [];
        window.mtgDebug.render();
        return out;
      });
      const bandX = 330;
      const bad = deep.filter(d => d.right > bandX - 2 || (d.n <= 5 ? d.chips !== d.n || d.more : !d.more || d.chips + 1 > 5 || d.listed !== d.n));
      if (bad.length) fail(`deep-stack: ${JSON.stringify(bad)}`);
      else ok(`deep-stack → ${JSON.stringify(deep.map(d => [d.n, d.chips, d.listed]))}`);

      // (b3) #991's review: a target behind the "+N" chip is brought to the
      // person — the stack opens for it — and is answered from there; `k`
      // opens and closes the stack as `g` does a graveyard.
      await page.evaluate(() => {
        const m = window.mtg;
        m.view.stack = Array.from({ length: 9 }, (_, i) => ({ object_id: 950 + i, card_id: 1, name: `Brimstone Volley ${i}`,
          controller: 1 - m.view.you, targets: [], x_value: null, cost: null, card_types: ["Instant"] }));
        m.overlay = null;
      });
      const buried = { Object: 958 };
      if (await stage("hidden-stack-target", legal({ actions: [rc({ ChosenTarget: buried }), rc({ ChosenTarget: null })],
        resolution_prompt: { ChooseTarget: { description: "Counter target spell", options: [buried], optional: true, effect: "Counter" } } }), null, "pick")) {
        const opened = await page.evaluate(() => { window.mtgDebug.render(); const m = window.mtg;
          return { zone: m.overlay && m.overlay.zone, chip: m.hits.some(h => h.kind === "stack" && h.key === "o958") }; });
        if (opened.zone !== "stack" || !opened.chip) fail(`hidden-stack-target: the buried target is not shown: ${JSON.stringify(opened)}`);
        else {
          await clickHit("(h) => h.kind === 'stack' && h.key === 'o958'");
          await expectSent("hidden-stack-target", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenTarget && a.ResolveChoice.choice.ChosenTarget.Object === 958);
        }
      }
      if (await stage("stack-key", legal({ context: "MAIN PHASE 1", actions: ["PassPriority", "Concede"] }), null, "menu")) {
        await page.evaluate(() => { window.mtg.overlay = null; });
        await page.keyboard.press("k");
        const a = await page.evaluate(() => window.mtg.overlay && window.mtg.overlay.zone);
        await page.keyboard.press("k");
        const b = await page.evaluate(() => window.mtg.overlay);
        if (a !== "stack" || b !== null) fail(`stack-key: k opened ${a} and left ${JSON.stringify(b)}`);
        else ok("stack-key: k opens and closes the whole stack");
      }
      // A stack option past the overlay's first page opens at its page.
      await page.evaluate(() => {
        const m = window.mtg;
        m.view.stack = Array.from({ length: 60 }, (_, i) => ({ object_id: 950 + i, card_id: 1, name: `Brimstone Volley ${i}`,
          controller: 1 - m.view.you, targets: [], x_value: null, cost: null, card_types: ["Instant"] }));
      });
      const deepTarget = { Object: 1005 };
      if (await stage("deep-stack-page", legal({ actions: [rc({ ChosenTarget: deepTarget }), rc({ ChosenTarget: null })],
        resolution_prompt: { ChooseTarget: { description: "Counter target spell", options: [deepTarget], optional: true, effect: "Counter" } } }), null, "pick")) {
        const o = await page.evaluate(() => { window.mtgDebug.render(); const m = window.mtg;
          return { zone: m.overlay && m.overlay.zone, page: m.overlay && m.overlay.page, chip: m.hits.some(h => h.kind === "stack" && h.key === "o1005") }; });
        if (o.zone !== "stack" || o.page !== 1 || !o.chip) fail(`deep-stack-page: entry 56 is not shown: ${JSON.stringify(o)}`);
        else ok("deep-stack-page: the stack opens at the page holding its option");
      }
      await page.evaluate(() => { window.mtg.view.stack = []; window.mtg.overlay = null; window.mtgDebug.render(); });

      // (b4) #994: the hand row has the battlefield's fit contract. From 42
      // cards the row ran under the side panel at x=480, where cards could
      // not be seen and still answered clicks. What fits is drawn; a "+N"
      // slot counts the rest and opens the whole hand, and a question whose
      // option is behind it opens the hand for it.
      const savedHand = await page.evaluate(() => JSON.stringify(window.mtg.view.your_hand));
      const handFit = await page.evaluate(() => {
        const m = window.mtg; const base = JSON.parse(JSON.stringify(m.view.your_hand));
        const out = [];
        for (const n of [7, 40, 42, 45, 60]) {
          m.view.your_hand = Array.from({ length: n }, (_, i) => ({ ...base[i % base.length], object_id: 9000 + i }));
          window.mtgDebug.stage(window.mtg.decision);
          const hs = m.hits.filter(h => h.kind === "hand");
          const more = m.hits.find(h => h.kind === "zone" && h.zone === "hand" && h.more);
          const right = Math.max(...hs.map(h => h.x + h.w), more ? more.x + more.w : 0);
          out.push({ n, drawn: hs.length, more: !!more, right });
        }
        return out;
      });
      const badFit = handFit.filter(d => d.right > 480 || (d.n <= 40 ? d.drawn !== d.n || d.more : !d.more || d.drawn >= d.n));
      if (badFit.length) fail(`hand-fit: ${JSON.stringify(badFit)}`);
      else ok(`hand-fit → ${JSON.stringify(handFit.map(d => [d.n, d.drawn, d.more]))}`);
      await page.evaluate(() => { window.mtg.overlay = null; });
      try {
        await clickHit("(h) => h.kind === 'zone' && h.zone === 'hand' && h.more");
        const opened = await page.evaluate(() => { window.mtgDebug.render(); const m = window.mtg;
          return { zone: m.overlay && m.overlay.zone, cards: m.hits.filter(h => h.kind === "card").length }; });
        if (opened.zone !== "hand" || opened.cards !== 50) fail(`hand-more: the "+N" slot opened ${JSON.stringify(opened)}`);
        else ok("hand-more: the \"+N\" slot opens the whole hand");
      } catch (e) { fail(`hand-more: ${e.message}`); }
      const hiddenCard = { Object: 9055 };
      if (await stage("hidden-hand-option", legal({ actions: [rc({ ChosenTarget: hiddenCard }), rc({ ChosenTarget: null })],
        resolution_prompt: { ChooseTarget: { description: "Choose a card in your hand", options: [hiddenCard], optional: true, effect: "Discard" } } }), null, "pick")) {
        const opened = await page.evaluate(() => { window.mtgDebug.render(); const m = window.mtg;
          return { zone: m.overlay && m.overlay.zone, page: m.overlay && m.overlay.page };
        });
        // Card 55 is on the overlay's second page, which is the one opened.
        if (opened.zone !== "hand" || opened.page !== 1) fail(`hidden-hand-option: the hand did not open at it: ${JSON.stringify(opened)}`);
        else {
          await clickHit("(h) => h.kind === 'card' && h.key === 'o9055'");
          await expectSent("hidden-hand-option", a => a.ResolveChoice && a.ResolveChoice.choice.ChosenTarget && a.ResolveChoice.choice.ChosenTarget.Object === 9055);
        }
      }
      if (await stage("hand-key", legal({ context: "MAIN PHASE 1", actions: ["PassPriority", "Concede"] }), null, "menu")) {
        await page.keyboard.press("h");
        const a = await page.evaluate(() => window.mtg.overlay && window.mtg.overlay.zone);
        await page.keyboard.press("h");
        const b = await page.evaluate(() => window.mtg.overlay);
        if (a !== "hand" || b !== null) fail(`hand-key: h opened ${a} and left ${JSON.stringify(b)}`);
        else ok("hand-key: h opens and closes the whole hand");
        // Your strip's hand count opens it too, as GY and Lib open theirs.
        try {
          await clickHit("(h) => h.kind === 'zone' && h.zone === 'hand' && !h.more");
          const c = await page.evaluate(() => window.mtg.overlay && window.mtg.overlay.zone);
          if (c !== "hand") fail(`hand-count: the strip's Hand count opened ${c}`);
          else ok("hand-count: the strip's Hand count opens the whole hand");
        } catch (e) { fail(`hand-count: ${e.message}`); }
        await page.evaluate(() => { window.mtg.overlay = null; });
      }
      // A stack target behind the "+N" slot is drawn to from the slot, not
      // to your strip's "Hand N" that opens the same zone (#994's review).
      const arrow = await page.evaluate(() => {
        const m = window.mtg;
        m.view.stack = [{ object_id: 990, card_id: 1, name: "Brimstone Volley", controller: 1 - m.view.you,
          targets: [{ Object: 9055 }], x_value: null, cost: null, card_types: ["Instant"] }];
        const orig = CanvasRenderingContext2D.prototype.lineTo; const pts = [];
        try {
          CanvasRenderingContext2D.prototype.lineTo = function (x, y) { pts.push([x, y]); return orig.apply(this, arguments); };
          window.mtgDebug.render();
        } finally { CanvasRenderingContext2D.prototype.lineTo = orig; }
        const slot = m.hits.find(h => h.kind === "zone" && h.zone === "hand" && h.more);
        m.view.stack = []; window.mtgDebug.render();
        return { slot, hit: !!slot && pts.some(([x, y]) => x >= slot.x && x <= slot.x + slot.w && y >= slot.y && y <= slot.y + slot.h) };
      });
      if (!arrow.hit) fail(`hand-arrow: no arrow ends in the "+N" slot ${JSON.stringify(arrow.slot)}`);
      else ok("hand-arrow: a target behind the slot is drawn to the slot");
      await page.evaluate((h) => { window.mtg.view.your_hand = JSON.parse(h); window.mtg.overlay = null; window.mtgDebug.stage(window.mtg.lastDecision); }, savedHand);

      // (b5) #995: the opponent's strip with six kinds floating beside
      // double-digit zones kept "Pool 2W 2U 2B 3R 2…", in the real font.
      const strip = await page.evaluate(() => {
        const m = window.mtg; const v = m.view; const opp = v.opponents[0];
        const saved = JSON.stringify({ pool: opp.mana_pool, hand: opp.hand_size, cast: v.spells_cast_this_turn, gys: v.graveyards, exile: v.exile });
        opp.mana_pool = { mana: { White: 2, Blue: 2, Black: 2, Red: 3, Green: 2, Colorless: 2 } };
        opp.hand_size = 9; v.spells_cast_this_turn = [[opp.id, 4]];
        v.graveyards = v.graveyards.map(([p]) => [p, Array.from({ length: 22 }, (_, i) => ({ ...v.your_hand[0], object_id: 9000 + i + 100 * p, owner: p }))]);
        v.exile = Array.from({ length: 12 }, (_, i) => ({ ...v.your_hand[0], object_id: 9500 + i, owner: opp.id }));
        const ctx = document.querySelector("canvas").getContext("2d");
        const orig = ctx.fillText; const drawn = [];
        ctx.fillText = function (s, x, y, ...rest) { if (y < 14 && x >= 150 && x < 480) drawn.push({ s, x, w: this.measureText(s).width }); return orig.call(this, s, x, y, ...rest); };
        window.mtgDebug.render();
        // An own property would shadow the prototype that later tests wrap.
        delete ctx.fillText;
        const r = JSON.parse(saved);
        Object.assign(opp, { mana_pool: r.pool, hand_size: r.hand }); Object.assign(v, { spells_cast_this_turn: r.cast, graveyards: r.gys, exile: r.exile });
        window.mtgDebug.stage(window.mtg.lastDecision);
        return drawn;
      });
      const stripText = strip.map(d => d.s).join(" ");
      const stripRight = Math.max(...strip.map(d => d.x + d.w));
      if (!/2W ?2U ?2B ?3R ?2G ?2C/.test(stripText) || stripText.includes("…") || stripRight > 480) fail(`strip-pool: drew ${JSON.stringify(stripText)} to x=${stripRight}`);
      else ok(`strip-pool → ${JSON.stringify(stripText)}`);

      // (c) the facts the CLI's detail page carries and the panel dropped.
      const facts = await page.evaluate((perm) => {
        const m = window.mtg;
        const p = m.view.battlefield.find(x => x.object_id === perm);
        const saved = JSON.stringify(p);
        Object.assign(p, { is_token: true, colors: ["Blue"], regeneration_shields: 6,
          star_pt: true, printed_power: 0, printed_toughness: 0,
          effective_power: 4, effective_toughness: 4, card_types: ["Creature"] });
        const aura = JSON.parse(JSON.stringify(p));
        Object.assign(aura, { object_id: 99001, name: "Cobbled Wings", attached_to: perm,
          is_token: false, regeneration_shields: 0, star_pt: false, card_types: ["Artifact"] });
        m.view.battlefield.push(aura);
        const r = window.mtgDebug.inspect(`o${perm}`, "perm");
        const colorless = (() => { p.colors = []; const x = window.mtgDebug.inspect(`o${perm}`, "perm"); return x && x.facts; })();
        m.view.battlefield.pop();
        Object.assign(p, JSON.parse(saved));
        return { r, colorless };
      }, perm);
      const want = [
        ["Token", /^Token$/],
        ["Color", /^Color: Blue$/],
        ["regeneration shields", /^6 regeneration shields$/],
        ["attachments", /^Equipped\/enchanted with: Cobbled Wings$/],
      ];
      for (const [what, re] of want) {
        if (!facts.r || !facts.r.facts.some(f => re.test(f))) fail(`inspector-${what}: facts were ${JSON.stringify(facts.r && facts.r.facts)}`);
        else ok(`inspector-${what}`);
      }
      if (!facts.colorless || !facts.colorless.some(f => f === "Color: Colorless")) fail(`inspector-colorless: ${JSON.stringify(facts.colorless)}`);
      else ok("inspector-colorless");
      // The star-P/T sentinel is never shown as a printed value.
      if (!facts.r || facts.r.pt[1] !== "(printed */*)") fail(`inspector-star-pt: pt was ${JSON.stringify(facts.r && facts.r.pt)}`);
      else ok(`inspector-star-pt → ${JSON.stringify(facts.r.pt)}`);
    }
    // 16. A stack item's art is its source's. The engine names a stack item
    // for a person — "<card> ability", "<source>'s <phrase> (<desc>)" — and
    // the lookup used to strip at the FIRST "'s ", so every activated
    // ability and every possessive card missed (issue #528).
    {
      const cases = await page.evaluate(() => {
        const probe = (n) => window.mtgDebug.artNames(n);
        return {
          ability: probe("Ghoulcaller's Bell ability"),
          plain: probe("Cobbled Wings ability"),
          possessiveTrigger: probe("Geistcatcher's Rig's enters-the-battlefield trigger (deal 4 damage)"),
          simpleTrigger: probe("Doomed Traveler's dies trigger (create a 1/1 white Spirit token with flying)"),
          possessiveAbility: probe("Ludevic's Test Subject ability"),
          spell: probe("Ghoulcaller's Bell"),
          withId: probe("Unruly Mob (#34)'s triggered ability"),
          token: probe("Spirit Token"),
          tokenTrigger: probe("Homunculus Token (#40)'s dies trigger"),
        };
      });
      const expect = [
        ["ability", "Ghoulcaller's Bell"],
        ["plain", "Cobbled Wings"],
        ["possessiveTrigger", "Geistcatcher's Rig"],
        ["simpleTrigger", "Doomed Traveler"],
        ["possessiveAbility", "Ludevic's Test Subject"],
        ["spell", "Ghoulcaller's Bell"],
        ["withId", "Unruly Mob"],
        ["token", "Spirit"],
        ["tokenTrigger", "Homunculus"],
      ];
      for (const [k, want] of expect) {
        if (!cases[k] || !cases[k].includes(want)) fail(`artNames ${k}: ${JSON.stringify(cases[k])} does not offer ${JSON.stringify(want)}`);
        else ok(`artNames ${k} → ${want}`);
      }
    }
    // 17. Everything printed fits. `docs/playtest/README.md`: "A row wider
    // than its pane is wrapped or clipped deliberately, never printed over
    // the border into the next pane." Swept over the whole card pool and
    // every turn/step line the band can produce, because the failures were
    // found one card and one step at a time (#522, #532).
    {
      const names = Object.keys(JSON.parse(fs.readFileSync(path.join(root, "data", "oracle_cache.json"), "utf8")).cards);
      // The twelve steps, and the words the band prints for them. The words
      // are duplicated here on purpose: the primary assertion measures what
      // `bandLine` actually returns, and these are only used to show the
      // sweep is exercising a line that really is too wide untreated.
      const steps = [["Untap", "untap"], ["Upkeep", "upkeep"], ["Draw", "draw"], ["PrecombatMain", "main phase 1"],
        ["BeginCombat", "begin combat"], ["DeclareAttackers", "declare attackers"], ["DeclareBlockers", "declare blockers"],
        ["CombatDamage", "combat damage"], ["EndCombat", "end of combat"], ["PostcombatMain", "main phase 2"],
        ["EndStep", "end step"], ["Cleanup", "cleanup"]];
      const bad = await page.evaluate(({ names, steps }) => {
        const f = window.mtgDebug.fit;
        const out = { inspector: [], hand: [], band: [], unmarked: [] };
        // The inspector's name block: panel 160 wide, art 64, padding 12.
        const tw = 160 - (64 + 12);
        for (const n of names) {
          for (const l of f.wrapCapped(n, tw, "8px PressStart", 3)) {
            if (f.width(l, "8px PressStart") > tw) out.inspector.push([n, l, f.width(l, "8px PressStart")]);
          }
          const hand = f.wrapCapped(n, 66 - 6, "8px Silkscreen", 2);
          for (const l of hand) {
            if (f.width(l, "8px Silkscreen") > 66 - 6) out.hand.push([n, l, f.width(l, "8px Silkscreen")]);
          }
          // A name that needed more lines than it got says so.
          if (f.wrap(n, 66 - 6, "8px Silkscreen").length > 2 && !hand[hand.length - 1].endsWith("…")) out.unmarked.push([n, hand]);
        }
        // The band's turn/step line, as the renderer builds it.
        const bandW = f.bandW;
        let everOver = 0;
        for (const mine of [true, false]) for (const [st, words] of steps) {
          const drawn = f.bandLine(mine, st);
          if (f.width(drawn, "7px Silkscreen") > bandW) out.band.push([mine, st, drawn, f.width(drawn, "7px Silkscreen")]);
          const raw = `${mine ? "YOUR TURN" : "OPPONENT'S TURN"} · ${words}`;
          if (f.width(raw, "7px Silkscreen") > bandW) everOver++;
        }
        // The sweep has to be exercising something: at least one step's
        // untreated line really is wider than the block.
        out.bandLive = everOver;
        // The battlefield's own badge strip. It is drawn on a 40px card
        // with a 1px gutter to the next one, so a strip wider than the room
        // is ink on the neighbouring permanent (#603) — and the old cap of
        // three did not fit even at its mildest.
        const room = f.badgeRoom;
        const perm = (extra) => Object.assign({ object_id: 1, name: "Probe", card_types: ["Creature"],
          colors: [], keywords: [], counters: {}, damage_marked: 0, regeneration_shields: 0,
          attached_to: null, attacking: null, blocking: null, summoning_sick: false, tapped: false }, extra);
        let badgeLive = 0, badgeCases = 0, marked = 0;
        for (const attacking of [null, { Player: 1 }])
          for (const blocking of [null, [1]])
            for (const summoning_sick of [false, true])
              for (const PlusOnePlusOne of [0, 1, 3, 10, 99])
                for (const damage_marked of [0, 1, 9, 12, 99])
                  for (const regeneration_shields of [0, 1])
                    for (const attached_to of [null, 7]) {
                      const p = perm({ attacking, blocking, summoning_sick, damage_marked,
                        regeneration_shields, attached_to, counters: PlusOnePlusOne ? { PlusOnePlusOne } : {} });
                      const all = f.badges(p);
                      const strip = f.badgeStrip(all, room);
                      badgeCases++;
                      const last = strip[strip.length - 1];
                      const end = last ? last.x + last.w : 0;
                      if (end > room) out.badges = (out.badges || []).concat([[all.map(b => b.t), end, room]]);
                      // Untreated, the same strip: boxes plus a 1px stride.
                      const untreated = all.reduce((w, b) => w + f.width(b.t, "7px Silkscreen") + 3, -1);
                      if (untreated > room) badgeLive++;
                      // What was dropped is counted on the card, not lost.
                      const hasMarker = !!last && /^\u2026\d+$/.test(last.t);
                      const dropped = all.length - (strip.length - (hasMarker ? 1 : 0));
                      const saysRight = dropped === 0 ? !hasMarker : (hasMarker && last.t === `\u2026${dropped}`);
                      if (saysRight) marked++;
                      else out.badgeCount = (out.badgeCount || []).concat([[all.map(b => b.t), strip.map(b => b.t)]]);
                    }
        out.badgeLive = badgeLive; out.badgeCases = badgeCases; out.badgeMarked = marked;
        return out;
      }, { names, steps });
      const live = bad.bandLive; delete bad.bandLive;
      const badgeLive = bad.badgeLive, badgeCases = bad.badgeCases, badgeMarked = bad.badgeMarked;
      delete bad.badgeLive; delete bad.badgeCases; delete bad.badgeMarked;
      for (const [what, rows] of Object.entries(bad)) {
        if (rows.length) fail(`fit-${what}: ${rows.length} over the pane, e.g. ${JSON.stringify(rows.slice(0, 3))}`);
        else ok(`fit-${what}: all ${what === "band" ? 24 : names.length} fit`);
      }
      if (!bad.badges) ok(`fit-badges: all ${badgeCases} badge strips fit the card`);
      if (!live) fail("fit-band-live: no untreated line is over the block — the sweep proves nothing");
      else ok(`fit-band-live: ${live} of 24 untreated lines really are over the block`);
      if (!badgeLive) fail("fit-badges-live: no untreated badge strip is over the card — the sweep proves nothing");
      else ok(`fit-badges-live: ${badgeLive} of ${badgeCases} untreated strips really are over the card`);
      if (badgeMarked !== badgeCases) fail(`fit-badges-marked: ${badgeCases - badgeMarked} strips do not say how many badges they dropped`);
      else ok(`fit-badges-marked: every strip says how many badges are only in the inspector`);
    }
    // 18. The log drawer's heading is not printed over by the log.
    //
    // A differential check rather than a colour one: if the heading and the
    // log's first visible line share a row, the heading's row of pixels
    // changes when the log's contents change. It must not (issue #521).
    {
      const same = await page.evaluate(() => {
        const m = window.mtg;
        const c = document.getElementById("game").getContext("2d");
        const saved = m.view.display_log.slice();
        const wasOpen = m.logOpen, wasScroll = m.logScroll;
        m.logOpen = true; m.logScroll = 0;
        const headingRow = () => {
          window.mtgDebug.render();
          return Array.from(c.getImageData(0, 360 - 119, 480, 9).data).join(",");
        };
        m.view.display_log = ["Game started (p1 on the play)"];
        const withLog = headingRow();
        m.view.display_log = [];
        const empty = headingRow();
        m.view.display_log = saved; m.logOpen = wasOpen; m.logScroll = wasScroll;
        window.mtgDebug.render();
        return { same: withLog === empty, len: withLog.length };
      });
      if (!same.same) fail("log-drawer-heading: the heading's row changes with the log's contents — they are drawn over each other");
      else ok("log-drawer-heading: the heading has a row of its own");
    }
    // 19. A long list can be reached to its end, and says where you are.
    //
    // A 30-card library search drew eleven rows in the panel and neither
    // drew nor mentioned the other nineteen — legal answers the engine had
    // offered that a person could not send (issue #529).
    {
      // Distinct ids: the picker keys its options by id, so repeats collapse.
      const thirty = ids.libraryMany.slice(0, 30);
      const actions = thirty.map(id => rc({ ChosenCard: id }));
      actions.push(rc({ ChosenTarget: null }));
      if (await stage("library-pager", legal({ actions, resolution_prompt: { ChooseFromLibrary: { description: "Search your library for a card", options: thirty, searcher: ids.you, source_id: ids.mine[0], destination: "Hand", tapped: false } } }), null, "pick")) {
        const page1 = await page.evaluate(() => {
          window.mtgDebug.render();
          return { rows: window.mtg.ui.rows.length, drawn: window.mtg.hits.filter(h => h.kind === "row").length, scroll: window.mtg.rowScroll || 0 };
        });
        if (page1.rows <= page1.drawn) fail(`library-pager: the list fits (${page1.rows} rows, ${page1.drawn} drawn) — nothing to page`);
        else ok(`library-pager: ${page1.drawn} of ${page1.rows} drawn on the first page`);
        // Wheel to the end. The renderer clamps, so overshooting is safe and
        // the last row must be reachable.
        const last = await page.evaluate(() => {
          const m = window.mtg;
          m.rowScroll = 9999;
          window.mtgDebug.render();
          return m.rowPage;
        });
        if (!last) fail("library-pager: the panel published no page");
        else if (last.scroll + last.drawn !== last.total)
          fail(`library-pager: the last page stops at ${last.scroll + last.drawn} of ${last.total}`);
        else ok(`library-pager: the last page reaches row ${last.total} of ${last.total}`);
        // And the wheel over the panel is what moves it.
        await page.mouse.move(560 * 2, 300 * 2);
        await page.mouse.wheel(0, -600);
        await page.waitForTimeout(80);
        const backUp = await page.evaluate(() => window.mtg.rowScroll || 0);
        if (!last || backUp >= last.scroll) fail(`library-pager: wheeling up over the panel left scroll at ${backUp}`);
        else ok(`library-pager: the wheel over the panel scrolls the rows (${last.scroll} → ${backUp})`);
      }
    }
    // 20. Filtering a scrolled list does not empty it, and the footer says
    // what is on screen (issue #530); and the input is where the modal
    // painted its box (issue #531).
    {
      // Duplicates are fine here: a ChooseCardName row is one per index.
      const names = ids.names;
      if (names.length >= 25) {
        const actions = names.map((n, i) => rc({ ChosenIndex: [i, n] }));
        if (await stage("filter-after-scroll", legal({ actions, resolution_prompt: { ChooseCardName: { description: "Choose a card name", options: names, source_id: ids.mine[0] } } }), null, "list")) {
          // A query that matches something, chosen from the rows themselves.
          const q = names[names.length - 1].slice(0, 4);
          const res = await page.evaluate((q) => {
            const m = window.mtg;
            m.ui.scroll = 10;                   // as the wheel would leave it
            m.ui.query = q;                     // then a filter narrows the list
            window.mtgDebug.render();
            const matches = m.ui.rows.filter(r => r.label.toLowerCase().includes(q.toLowerCase())).length;
            return { drawn: m.hits.filter(h => h.kind === "row").length, matches, scroll: m.ui.scroll };
          }, q);
          if (res.matches === 0) fail(`filter-after-scroll: the probe filter "${q}" matched nothing`);
          else if (res.drawn === 0) fail(`filter-after-scroll: ${res.matches} rows match "${q}" and none was drawn (scroll ${res.scroll})`);
          else ok(`filter-after-scroll: ${res.drawn} of ${res.matches} matching rows drawn, scroll clamped to ${res.scroll}`);

          // The DOM input sits over the box the modal painted, not at the
          // top of the canvas over the opponent's life strip.
          const field = await page.evaluate(() => {
            const m = window.mtg;
            const el = document.querySelector("input");
            const r = document.getElementById("game").getBoundingClientRect();
            const b = el.getBoundingClientRect();
            return { field: [(b.left - r.left) / m.scale, (b.top - r.top) / m.scale],
                     painted: m.fieldRect ? [m.fieldRect.x, m.fieldRect.y] : null };
          });
          if (!field.painted) fail("filter-box: the modal published no field rectangle");
          else if (Math.abs(field.field[0] - field.painted[0]) > 2 || Math.abs(field.field[1] - field.painted[1]) > 2)
            fail(`filter-box: the input is at ${JSON.stringify(field.field)} and the painted box at ${JSON.stringify(field.painted)}`);
          else ok(`filter-box: the input is over the painted box at ${JSON.stringify(field.painted)}`);
        }
      } else fail(`only ${names.length} library rows to build a pageable list from`);
    }
    // 21. The engine's p0/p1 in the page's vocabulary, and an outcome line
    // a person who only ever saw the browser can read (issue #519).
    {
      const r = await page.evaluate(() => {
        const you = window.mtg.view.you, opp = window.mtg.view.opponents[0].id;
        const w = window.mtgDebug.words;
        return {
          you, opp,
          started: w(`Game started (p${opp} on the play)`),
          drew: w(`p${you} drew 7 cards`),
          banner: w(`\u2500\u2500 Turn 5 (p${opp}) \u2500\u2500`),
          attack: w(`p${opp} declared attackers: Walking Corpse (#66) -> p${you}`),
          stranger: w("p7 did something"),
          card: w("Doom Blade (#75) resolved"),
          win: window.mtgDebug.outcome(`Game over! p${you} (red-green) wins! (p${opp} (white-black) lost the game: life total was 0 or less (CR 704.5a))`),
          lose: window.mtgDebug.outcome(`Game over! p${opp} (white-black) wins! (p${you} (red-green) conceded)`),
          draw: window.mtgDebug.outcome("Game over! It's a draw! (both players lost)"),
          odd: window.mtgDebug.outcome("Game ended without a result."),
        };
      });
      const want = [
        ["started", `Game started (opp on the play)`],
        ["drew", "you drew 7 cards"],
        ["banner", "\u2500\u2500 Turn 5 (opp) \u2500\u2500"],
        ["attack", "opp declared attackers: Walking Corpse -> you"],
        ["stranger", "p7 did something"],
        ["card", "Doom Blade resolved"],
        ["win", "YOU WIN"],
        ["lose", "OPPONENT WINS"],
        ["draw", "A DRAW"],
        ["odd", null],
      ];
      for (const [k, v] of want) {
        if (r[k] !== v) fail(`seat-vocabulary ${k}: got ${JSON.stringify(r[k])}, expected ${JSON.stringify(v)}`);
        else ok(`seat-vocabulary ${k} → ${JSON.stringify(r[k])}`);
      }
    }
    // 22. The band reports what happened since the page last stopped for
    // the player, not the last two lines of the log (issue #523), and
    // leads with what the opponent did to you (issue #847).
    {
      const r = await page.evaluate(() => {
        const m = window.mtg;
        const saved = m.view.display_log.slice();
        const since = m.logSince, seen = m.logSeen;
        const out = {};
        const at = (log, from) => { m.view.display_log = log; m.logSince = from; return window.mtgDebug.band(); };
        // The Bears are a card of yours from the live view; the opponent's
        // objects are ids the view does not hold.
        const card = m.view.your_hand[0] || m.view.battlefield.find(p => p.owner === m.view.you);
        out.yours = !!card;
        const bears = card ? card.object_id : 9027;
        const eight = ["\u2500\u2500 Turn 5 (p1) \u2500\u2500", "p1 tapped Swamp (#9051) for mana", "p1 tapped Plains (#9041) for mana",
          `p1 cast Doom Blade (#9075) targeting Grizzly Bears (#${bears})`, "Doom Blade (#9075) resolved",
          `Grizzly Bears (#${bears}) died`, "p1 drew a card", "p1 declared attackers: Walking Corpse (#9066) -> p0"];
        out.wholeTurn = at(["older", "lines"].concat(eight), 2);
        out.two = at(["older"].concat(eight.slice(-2)), 1);
        out.one = at(["older"].concat(eight.slice(-1)), 1);
        out.none = at(["older"].concat(eight.slice(-2)), 3);
        m.view.display_log = saved; m.logSince = since; m.logSeen = seen;
        return out;
      });
      // Eight new lines in two rows: the Doom Blade that killed your Bears
      // (or, with no card of yours to name, where the interval began), how
      // much else there was, and where it ended.
      const lead = r.yours ? /Doom Blade .*targeting Grizzly Bears/ : /Turn 5/;
      if (r.wholeTurn.length !== 2 || !lead.test(r.wholeTurn[0]) || !/^\+6 · /.test(r.wholeTurn[1]) || !/declared attackers/.test(r.wholeTurn[1]))
        fail(`band-recap wholeTurn: ${JSON.stringify(r.wholeTurn)}`);
      else ok(`band-recap wholeTurn → ${JSON.stringify(r.wholeTurn)}`);
      if (r.two.length !== 2 || /^\+/.test(r.two[1])) fail(`band-recap two: ${JSON.stringify(r.two)}`);
      else ok(`band-recap two: both shown, uncounted`);
      if (r.one.length !== 1) fail(`band-recap one: ${JSON.stringify(r.one)}`);
      else ok("band-recap one: the single new line");
      // Nothing new since the last stop: the band is not left blank.
      if (r.none.length === 0) fail("band-recap none: the band went blank while sitting at a prompt");
      else ok(`band-recap none: falls back to the last lines (${r.none.length})`);
    }
    // 23. The battlefield row has a fit contract: identical permanents
    // collapse, the row never reaches past the pane, and nothing off the
    // pane answers a click (issue #513).
    {
      const sweep = await page.evaluate(() => {
        const m = window.mtg, you = m.view.you;
        const proto = m.view.battlefield.find(p => p.controller === you && p.card_types.includes("Creature"));
        if (!proto) return null;
        const others = m.view.battlefield.filter(p => p !== proto);
        const rows = [];
        for (const distinct of [false, true]) {
          for (const n of [1, 12, 30, 44, 45, 46, 60, 108]) {
            const clones = [];
            for (let i = 0; i < n; i++) clones.push(Object.assign({}, proto, {
              object_id: 90000 + i, name: distinct ? `Creature ${i}` : proto.name }));
            m.view.battlefield = others.concat(clones);
            window.mtgDebug.render();
            const perms = m.hits.filter(h => h.kind === "perm" && h.id >= 90000);
            const maxRight = perms.length ? Math.max(...perms.map(h => h.x + h.w)) : 0;
            rows.push({ distinct, n, drawn: perms.length, maxRight,
                        offPane: perms.filter(h => h.x + h.w > 480).length });
          }
        }
        m.view.battlefield = others.concat([proto]);
        window.mtgDebug.render();
        return rows;
      });
      if (!sweep) fail("board-fit: no creature on the board to clone");
      else {
        const over = sweep.filter(r => r.maxRight > 480);
        if (over.length) fail(`board-fit: the row reaches past the pane: ${JSON.stringify(over.slice(0, 3))}`);
        else ok(`board-fit: every row of up to 108 ends inside the pane (widest ${Math.max(...sweep.map(r => r.maxRight))})`);
        const clickable = sweep.filter(r => r.offPane);
        if (clickable.length) fail(`board-fit: ${JSON.stringify(clickable.slice(0, 3))} answer clicks from under the panel`);
        else ok("board-fit: nothing off the pane answers a click");
        const same = sweep.filter(r => !r.distinct);
        if (same.some(r => r.drawn !== 1)) fail(`board-fit: identical permanents did not collapse: ${JSON.stringify(same)}`);
        else ok("board-fit: 108 identical tokens are one stack");
        // And distinct permanents are still drawn, not collapsed away.
        const twelve = sweep.find(r => r.distinct && r.n === 12);
        if (!twelve || twelve.drawn !== 12) fail(`board-fit: 12 distinct creatures drew ${twelve && twelve.drawn}`);
        else ok("board-fit: 12 distinct creatures are 12 cards");
      }
    }
    // 24. Nothing the inspector paints leaves the canvas or its own pane.
    //
    // `fillText` does not clip, so an over-long string is simply painted
    // over — and past x=640 there is no canvas, so the glyphs do not exist.
    // The inspector's P/T line bypassed the `wrap` -> `clip` rule #532 put
    // in, and a 13/13 with two digits of damage read "13/13 10 dm" with the
    // "g" at x=640..648 (issue #568). Ludevic's Abomination is a printed
    // 13/13 with 13 toughness, so 10-12 damage marked is reachable.
    {
      const drawn = await page.evaluate(() => {
        const m = window.mtg, you = m.view.you;
        const p = m.view.battlefield.find(x => x.controller === you);
        if (!p) return null;
        const keep = JSON.parse(JSON.stringify(p));
        const orig = CanvasRenderingContext2D.prototype.fillText;
        const out = [];
        // Every P/T the inspector can be handed for a real card, with and
        // without damage, plus a pumped one so the "(printed N/N)" line is
        // drawn too.
        const cases = [[2, 2, 0], [13, 13, 5], [13, 13, 10], [13, 13, 12], [100, 100, 20]];
        try {
          CanvasRenderingContext2D.prototype.fillText = function (s, x, y) {
            const w = this.measureText(String(s)).width;
            const left = this.textAlign === "center" ? x - w / 2 : this.textAlign === "right" ? x - w : x;
            out.push({ s: String(s), left, right: left + w, font: this.font });
            return orig.apply(this, arguments);
          };
          for (const [pw, th, dmg] of cases) {
            Object.assign(p, { name: "Ludevic's Abomination", effective_power: pw, effective_toughness: th,
              power: pw, toughness: th, printed_power: pw === 13 ? 13 : 5, printed_toughness: th === 13 ? 13 : 5,
              damage_marked: dmg });
            window.mtgDebug.inspect("o" + p.object_id);
            m.hover = m.hits.slice().reverse().find(x => x.key === "o" + p.object_id && x.kind === "perm") || m.hover;
            window.mtgDebug.render();
          }
        } finally {
          CanvasRenderingContext2D.prototype.fillText = orig;
          Object.assign(p, keep);
          window.mtgDebug.render();
        }
        return out;
      });
      if (!drawn) fail("inspector-fit: no permanent on the board to inspect");
      else {
        const off = drawn.filter(d => d.right > 640 || d.left < 0);
        if (off.length) fail(`inspector-fit: painted past the canvas edge: ${JSON.stringify(off.slice(0, 3))}`);
        else ok(`inspector-fit: all ${drawn.length} strings stay on the canvas`);
        // The P/T line shares the name's text box, which starts at x=552
        // and is 84px wide. The name ellipsizes there; the P/T did not.
        const inBox = drawn.filter(d => d.left >= 552 && d.left < 640);
        const spill = inBox.filter(d => d.right > 552 + 84);
        if (spill.length) fail(`inspector-fit: past the 84px text box: ${JSON.stringify(spill.slice(0, 3))}`);
        else ok(`inspector-fit: all ${inBox.length} lines in the inspector's text box stay in it`);
      }
    }
    // 24c. An effect in force for the rest of the turn is named in the band
    // by its source, beside "creature died" and short of the stack (#953),
    // with "first strike" on too: both flags left it no room at all (#993).
    {
      const drawn = await page.evaluate(() => {
        const m = window.mtg;
        const keep = JSON.parse(JSON.stringify([m.view.creature_died_this_turn, m.view.first_strike_damage_step, m.view.turn_effects || []]));
        const orig = CanvasRenderingContext2D.prototype.fillText;
        const out = [];
        try {
          CanvasRenderingContext2D.prototype.fillText = function (s, x) {
            const w = this.measureText(String(s)).width;
            const left = this.textAlign === "center" ? x - w / 2 : this.textAlign === "right" ? x - w : x;
            out.push({ s: String(s), left, right: left + w });
            return orig.apply(this, arguments);
          };
          m.view.creature_died_this_turn = true;
          m.view.first_strike_damage_step = true;
          m.view.turn_effects = ["Moonmist: combat damage that would be dealt this turn by creatures other than Wolves or Werewolves is prevented"];
          window.mtgDebug.render();
        } finally {
          CanvasRenderingContext2D.prototype.fillText = orig;
          [m.view.creature_died_this_turn, m.view.first_strike_damage_step, m.view.turn_effects] = keep;
          window.mtgDebug.render();
        }
        return out;
      });
      const died = drawn.find(d => d.left >= 40 && d.left < 180 && /died$/.test(d.s));
      const moon = drawn.find(d => d.s.startsWith("Moon"));
      if (!moon) fail(`turn-effects: the band does not name Moonmist: ${JSON.stringify(drawn.filter(d => d.left < 180 && d.left >= 40).slice(0, 6))}`);
      else if (moon.right > 180) fail(`turn-effects: it runs into the stack: ${JSON.stringify(moon)}`);
      else if (died && moon.left < died.right) fail(`turn-effects: drawn over "creature died": ${JSON.stringify([died, moon])}`);
      else ok("turn-effects: the band names the effect in force");
    }
    // 24b. What this turn has done that no zone shows is on the board
    // (#832): "creature died" in the band for morbid, short of the stack
    // at x=180, and each player's "Cast N" in their strip for werewolves,
    // inside the board.
    {
      const drawn = await page.evaluate(() => {
        const m = window.mtg, you = m.view.you, opp = m.view.opponents[0].id;
        const keep = JSON.parse(JSON.stringify([m.view.creature_died_this_turn, m.view.spells_cast_this_turn,
          m.view.first_strike_damage_step, m.view.your_mana_pool]));
        const orig = CanvasRenderingContext2D.prototype.fillText;
        const out = [];
        try {
          CanvasRenderingContext2D.prototype.fillText = function (s, x) {
            const w = this.measureText(String(s)).width;
            const left = this.textAlign === "center" ? x - w / 2 : this.textAlign === "right" ? x - w : x;
            out.push({ s: String(s), left, right: left + w });
            return orig.apply(this, arguments);
          };
          // Both band flags at once — first-strike damage that killed
          // something — and the widest strip: a pool of every colour.
          m.view.creature_died_this_turn = true;
          m.view.first_strike_damage_step = true;
          m.view.spells_cast_this_turn = [[you, 2], [opp, 1]];
          m.view.your_mana_pool = { mana: { White: 19, Blue: 19, Black: 19, Red: 19, Green: 19, Colorless: 19 } };
          m.view.turn_effects = ["Moonmist: combat damage that would be dealt this turn by creatures other than Wolves or Werewolves is prevented"];
          window.mtgDebug.render();
        } finally {
          CanvasRenderingContext2D.prototype.fillText = orig;
          [m.view.creature_died_this_turn, m.view.spells_cast_this_turn,
            m.view.first_strike_damage_step, m.view.your_mana_pool] = keep;
          m.view.turn_effects = [];
          window.mtgDebug.render();
        }
        return out;
      });
      // With first strike and an effect in force beside it, the flags may be
      // shortened ("1st str", "died") so the effect keeps its name (#993).
      const died = drawn.find(d => d.left >= 40 && d.left < 180 && (d.s === "creature died" || d.s === "died"));
      const fs = d => d.s === "first strike" || d.s === "1st str";
      if (!died) fail("turn-facts: no \"creature died\" in the band");
      else if (died.right > 180) fail(`turn-facts: "creature died" runs into the stack: ${JSON.stringify(died)}`);
      else if (drawn.some(d => fs(d) && d.right > died.left))
        fail(`turn-facts: "creature died" is drawn over "first strike": ${JSON.stringify(drawn.filter(d => fs(d) || d === died))}`);
      else if (!drawn.some(fs)) fail("turn-facts: first strike is not said");
      else if (!drawn.some(d => d.s.startsWith("Moonmist") && d.left >= died.right && d.right <= 180))
        fail(`turn-facts: both flags on, the effect in force is not named (#993): ${JSON.stringify(drawn.filter(d => d.left >= 40 && d.left < 180 && d.s.length > 1))}`);
      else ok("turn-facts: the band says a creature died, and names the effect beside both flags");
      // Where the band has no readable room left, the effect is not drawn
      // as a letter and an ellipsis over the stack (#953).
      if (drawn.some(d => d.s.startsWith("Moon") && d.right > 180)) fail(`turn-facts: the effect runs into the stack: ${JSON.stringify(drawn.filter(d => d.s.startsWith("Moon")))}`);
      // A strip too full for its labels shortens them before it clips (#995).
      const casts = drawn.filter(d => /^Cast ?[12]$/.test(d.s));
      if (casts.length !== 2) fail(`turn-facts: each strip says its spells cast, got ${JSON.stringify(casts)}`);
      else if (casts.some(d => d.right > 480)) fail(`turn-facts: a strip's cast count leaves the board: ${JSON.stringify(casts)}`);
      else ok("turn-facts: both strips carry their cast counts");
      const pool = drawn.filter(d => d.s.startsWith("Pool"));
      if (!pool.length) fail("turn-facts: the pool is not drawn at all");
      else if (!pool[0].s.includes("19U") || !pool[0].s.includes("19B"))
        fail(`turn-facts: blue and black are written apart in the pool (#808): ${pool[0].s}`);
      else if (!["W", "U", "B", "R", "G", "C"].every(k => pool[0].s.includes(`19${k}`)) || pool[0].s.includes("…"))
        fail(`turn-facts: the pool is cut, not every kind is drawn (#995): ${pool[0].s}`);
      else if (pool.some(d => d.right > 480)) fail(`turn-facts: a strip runs past the board: ${JSON.stringify(pool)}`);
      else ok("turn-facts: a full pool after the cast count stays on the board");
    }
    // 24c. A double-faced card's inspector names its other face (#785):
    // the back of a front-up card, the front of a transformed one, and the
    // other face's text is drawn.
    {
      const got = await page.evaluate(() => {
        const m = window.mtg, card = m.view.your_hand[0];
        const keep = JSON.parse(JSON.stringify(m.view.double_faces || {}));
        const orig = CanvasRenderingContext2D.prototype.fillText;
        const drawn = [];
        try {
          m.view.double_faces = { [String(card.card_id)]: [
            { name: card.name, oracle_text: "the front's text" },
            { name: "Test Back Face", oracle_text: "the back's own words" },
          ] };
          CanvasRenderingContext2D.prototype.fillText = function (s) { drawn.push(String(s)); return orig.apply(this, arguments); };
          const front = window.mtgDebug.inspect("o" + card.object_id);
          // The same card as a permanent with its trigger on the stack.
          const perm = { ...JSON.parse(JSON.stringify(m.view.battlefield[0] || {})), object_id: 9901, card_id: card.card_id, name: card.name };
          const trig = { object_id: 0, name: card.name + " ability", controller: m.view.you, targets: [], source_id: 9901, card_id: 0 };
          const keepB = m.view.battlefield, keepS = m.view.stack;
          m.view.battlefield = keepB.concat([perm]); m.view.stack = keepS.concat([trig]);
          let trigger = null, flipped = null, activated = null, gone = null;
          try {
            m.hover = { key: "stack0", kind: "stack", stackIndex: m.view.stack.length - 1 };
            const t = window.mtgDebug.inspectHover();
            trigger = t && t.otherFace;
            // The front's trigger with its source flipped in response: the
            // item carries the front's text, so its other face is the back,
            // not the front read off the source now (#989).
            m.view.battlefield = keepB.concat([{ ...perm, name: "Test Back Face" }]);
            m.view.stack = keepS.concat([{ ...trig, oracle_text: "the front's text" }]);
            const f = window.mtgDebug.inspectHover();
            flipped = f && f.otherFace;
            // A back face's activated ability: keyed by its own card, named
            // "X ability", carrying the back's text. Its other face is the
            // front, whichever face the source shows (#989).
            m.view.stack = keepS.concat([{ ...trig, card_id: card.card_id, name: "Test Back Face ability",
              oracle_text: "the back's own words" }]);
            const a = window.mtgDebug.inspectHover();
            activated = a && a.otherFace;
            // A trigger whose source has left the battlefield: found in the
            // graveyard, its other face still named.
            m.view.battlefield = keepB;
            const keepG = m.view.graveyards;
            m.view.graveyards = [[m.view.you, [{ ...perm, name: card.name }]]].concat(keepG || []);
            m.view.stack = keepS.concat([{ ...trig, oracle_text: "the back's own words" }]);
            try {
              const g = window.mtgDebug.inspectHover();
              gone = g && g.otherFace;
            } finally { m.view.graveyards = keepG; }
          } finally { m.view.battlefield = keepB; m.view.stack = keepS; m.hover = null; }
          const was = [m.selected, m.hover];
          m.selected = card.object_id; m.hover = null;
          window.mtgDebug.render();
          [m.selected, m.hover] = was;
          return { front: front && front.otherFace, frontName: card.name, trigger, flipped, activated, gone, drawn };
        } finally {
          CanvasRenderingContext2D.prototype.fillText = orig;
          m.view.double_faces = keep;
          window.mtgDebug.render();
        }
      });
      if (got.front !== "Test Back Face") fail(`double-faced: the inspector's other face is ${JSON.stringify(got.front)}`);
      else if (got.trigger !== "Test Back Face") fail(`double-faced: a trigger from the permanent names no other face: ${JSON.stringify(got.trigger)}`);
      else if (got.flipped !== "Test Back Face") fail(`double-faced: a front trigger whose source flipped names ${JSON.stringify(got.flipped)} as its other face (#989)`);
      else if (got.activated !== got.frontName) fail(`double-faced: a back face's activated ability names ${JSON.stringify(got.activated)} as its other face (#989)`);
      else if (got.gone !== got.frontName) fail(`double-faced: a back-face trigger whose source left names ${JSON.stringify(got.gone)} as its other face (#989)`);
      else ok("double-faced: the inspector names the other face");
      if (!got.drawn.some(t => t.includes("Other face: Test Back Face")) || !got.drawn.some(t => t.includes("back's own words")))
        fail(`double-faced: the other face is not drawn: ${JSON.stringify(got.drawn.filter(t => /face|back/i.test(t)))}`);
      else ok("double-faced: the other face and its text are drawn");
    }
    // 25. A key that cannot answer says so. Enter walks three chances and
    // Escape three more; `pick` and `list` set none of them, so the key was
    // consumed, an identical frame was drawn and nothing was said — on
    // every "choose a target", every library search, and the mulligan, the
    // first decision of every game (issue #570). Doing nothing is right
    // here; doing it silently is the #76/#42 hang-lookalike.
    {
      const opts = [{ Object: ids.mine[0] }, { Player: ids.opp }];
      const cases = [
        ["pick", legal({ actions: [...opts.map(t => rc({ ChosenTarget: t })), rc({ ChosenTarget: null })],
          resolution_prompt: { ChooseTarget: { description: "Deal 3 damage to any target", options: opts, optional: true, effect: "Destroy" } } })],
        ["list", legal({ actions: ["MulliganKeep", "MulliganMull"], context: "MULLIGAN DECISION (mulligans taken: 0)" })],
      ];
      for (const [want, legalObj] of cases) {
        seq++;
        const staged = await page.evaluate(({ seq, legalObj }) => {
          window.mtgDebug.stage({ seq, legal: legalObj, combat: null });
          window.mtg.notice = null;
          return { mode: window.mtg.ui && window.mtg.ui.mode, sent: window.mtgDebug.sent.length };
        }, { seq, legalObj });
        if (staged.mode !== want) { fail(`silent-key ${want}: widget is ${staged.mode}`); continue; }
        for (const key of ["Enter", "Escape"]) {
          await page.evaluate(() => { window.mtg.notice = null; });
          await page.keyboard.press(key);
          await page.waitForTimeout(60);
          const after = await page.evaluate(() => ({ notice: window.mtg.notice, sent: window.mtgDebug.sent.length }));
          if (after.sent !== staged.sent) fail(`silent-key ${want}: ${key} answered the prompt (#520: there is no safe default here)`);
          else if (!after.notice) fail(`silent-key ${want}: ${key} did nothing and said nothing`);
          else ok(`silent-key ${want}: ${key} → "${after.notice}"`);
        }
      }
    }
    // 26. A window smaller than the canvas is shrunk, not cropped. The
    // scale was floored at 1, so below 640x360 the canvas stayed full size
    // and `overflow: hidden` cut the overflow off both sides — and the half
    // that goes first holds the prompt and every button (issue #569).
    {
      seq++;
      await page.evaluate(({ seq, legalObj }) => window.mtgDebug.stage({ seq, legal: legalObj, combat: null }),
        { seq, legalObj: legal({ actions: ["PassPriority", "Concede"], context: "MAIN PHASE 1" }) });
      for (const [name, width, height] of [[ "desktop", 1280, 720 ], [ "exact", 640, 360 ], [ "laptop half", 620, 700 ],
                                           [ "wide and short", 1600, 300 ], [ "phone portrait", 390, 844 ], [ "tiny", 320, 240 ]]) {
        await page.setViewportSize({ width, height });
        await page.waitForTimeout(80);
        const r = await page.evaluate(() => {
          const m = window.mtg;
          window.mtgDebug.render();
          const box = document.getElementById("game").getBoundingClientRect();
          // The prompt panel is x=480..640 in canvas coordinates.
          const panel = (Math.min(innerWidth, box.left + 640 * m.scale) - Math.max(0, box.left + 480 * m.scale)) / m.scale;
          return {
            scale: m.scale,
            panel: Math.max(0, panel),
            buttons: m.hits.filter(h => h.kind === "button").length,
            offscreen: m.hits.filter(h => h.kind === "button").filter(h => {
              const px = box.left + (h.x + h.w / 2) * m.scale, py = box.top + (h.y + h.h / 2) * m.scale;
              return !(px >= 0 && px < innerWidth && py >= 0 && py < innerHeight);
            }).map(h => h.label),
          };
        });
        if (!r.buttons) fail(`small-window ${name}: no buttons on the prompt to check`);
        else if (r.offscreen.length) fail(`small-window ${name} (${width}x${height}): ${JSON.stringify(r.offscreen)} off screen at scale ${r.scale}`);
        else if (r.panel < 159.5) fail(`small-window ${name} (${width}x${height}): only ${r.panel.toFixed(1)} of the 160px prompt panel on screen`);
        else ok(`small-window ${name} (${width}x${height}): scale ${r.scale.toFixed(3)}, whole panel and every button reachable`);
      }
      await page.setViewportSize({ width: 1280, height: 720 });
      await page.waitForTimeout(80);
    }
    // 27. Two copies of a land in hand both play a land. The engine offers
    // PlayLand for one object id per name — the CLI menu and the LLM schema
    // want one row — so the page owes the copies it draws a marker and a
    // click that works (issue #572, the 2026-09-17 night's G13).
    {
      const r = await page.evaluate(() => {
        const m = window.mtg;
        const land = m.view.your_hand.find(c => c.card_types.includes("Land"));
        if (!land) return null;
        const twin = { ...land, object_id: 9001 };
        m.view.your_hand.push(twin);
        return { land: land.object_id, twin: twin.object_id };
      });
      if (!r) fail("land-copies: no land in hand to copy");
      else if (await stage("land-copies", legal({ context: "MAIN PHASE 1", actions: ["PassPriority", "Concede", { PlayLand: { object_id: r.land } }] }), null, "menu")) {
        const verbs = await page.evaluate((twin) => {
          window.mtgDebug.render();
          const h = window.mtg.hits.find(h => h.kind === "hand" && h.id === twin);
          return h && h.verbs ? h.verbs.map(v => v.label) : [];
        }, r.twin);
        if (!verbs.includes("Play land")) fail(`land-copies: the second copy offers ${JSON.stringify(verbs)}, not "Play land"`);
        await clickHit(`(h) => h.kind === 'hand' && h.id === ${r.twin}`);
        await clickHit("(h, m) => h.kind === 'row' && m.popover");
        await expectSent("land-copies", a => a.PlayLand && a.PlayLand.object_id === r.land);
        await page.evaluate((twin) => { const h = window.mtg.view.your_hand; h.splice(h.findIndex(c => c.object_id === twin), 1); }, r.twin);
      }
    }
    // 28. Two identical creatures draw as one "x2" stack. Declaring
    // attackers reaches both, one click each, each shows its own ATK, and
    // each can be withdrawn on its own (issue #573).
    {
      const r = await page.evaluate(() => {
        const m = window.mtg; const you = m.view.you;
        const c = m.view.battlefield.find(p => p.controller === you && p.card_types.includes("Creature"));
        if (!c) return null;
        const twin = { ...c, object_id: 9002 };
        m.view.battlefield.push(twin);
        return { c: c.object_id, twin: twin.object_id };
      });
      const pair = r ? [r.c, r.twin] : [];
      const stacks = () => page.evaluate((pair) => {
        window.mtgDebug.render();
        return window.mtg.hits.filter(h => h.kind === "perm" && pair.includes(h.id)).map(h => (h.group || [h.id]).length);
      }, pair);
      const combat = r && { ChooseAttackers: { eligible: pair, must_attack: [], defending_player: ids.opp, defending_planeswalkers: [] } };
      if (!r) fail("attack-stack: no creature of ours to copy");
      else if (await stage("attack-stack", legal({ context: "DECLARE ATTACKERS" }), combat, "attackers")) {
        const before = await stacks();
        if (before.length !== 1 || before[0] !== 2) fail(`attack-stack: expected one stack of two before any click, drew ${JSON.stringify(before)}`);
        await clickHit(`(h) => h.kind === 'perm' && [${pair}].includes(h.id) && h.onClick`);
        const after = await stacks();
        if (after.length !== 2) fail(`attack-stack: after one click expected the marked copy on its own, drew ${JSON.stringify(after)}`);
        await clickHit(`(h, m) => h.kind === 'perm' && [${pair}].includes(h.id) && h.onClick && !m.ui.marked.includes(h.key)`);
        const marked = await page.evaluate(() => window.mtg.ui.marked.slice());
        if (marked.length !== 2) fail(`attack-stack: ${JSON.stringify(marked)} marked after clicking both copies`);
        await shot("attack-stack-both.png");
        await clickHit(`(h) => h.kind === 'perm' && h.id === ${r.twin} && h.onClick`);
        const left = await page.evaluate(() => window.mtg.ui.marked.slice());
        if (left.length !== 1 || left[0] !== `o${r.c}`) fail(`attack-stack: after withdrawing the second copy, marked is ${JSON.stringify(left)}`);
        await clickHit("(h) => h.kind === 'button' && h.label.startsWith('Attack')");
        await expectSent("attack-stack", a => a.DeclareAttackers && a.DeclareAttackers.attackers.length === 1 && a.DeclareAttackers.attackers[0][0] === r.c);
        // Blockers: the same stack, a blocker placed from it, the other still offered.
        const foe = ids.theirs[0];
        if (foe) {
          const combatB = { ChooseBlockers: { eligible_blockers: pair, attackers: [foe], legal_blocks: { [r.c]: [foe], [r.twin]: [foe] }, min_blockers: {} } };
          if (await stage("block-stack", legal({ context: "DECLARE BLOCKERS" }), combatB, "blockers")) {
            await clickHit(`(h) => h.kind === 'perm' && [${pair}].includes(h.id) && h.onClick`);
            await clickHit(`(h) => h.id === ${foe} && h.onClick`);
            const rest = await page.evaluate((pair) => {
              window.mtgDebug.render();
              return window.mtg.hits.filter(h => h.kind === "perm" && pair.includes(h.id) && !window.mtg.ui.assignments.has(h.key)).length;
            }, pair);
            if (rest !== 1) fail(`block-stack: after placing one blocker, ${rest} unassigned copies drawn, expected 1`);
            await clickHit(`(h, m) => h.kind === 'perm' && [${pair}].includes(h.id) && h.onClick && !m.ui.assignments.has(h.key)`);
            await clickHit(`(h) => h.id === ${foe} && h.onClick`);
            const n = await page.evaluate(() => window.mtg.ui.assignments.size);
            if (n !== 2) fail(`block-stack: ${n} assignments after placing both copies`);
            await clickHit("(h) => h.kind === 'button' && h.label.startsWith('Block')");
            await expectSent("block-stack", a => a.DeclareBlockers && a.DeclareBlockers.assignments.length === 2);
          }
        }
        await page.evaluate((twin) => { const b = window.mtg.view.battlefield; b.splice(b.findIndex(p => p.object_id === twin), 1); }, r.twin);
      }
    }
    // 28b. Two identical creatures, only one of them offered an ability —
    // a spent once-a-turn pump on the other, whose P/T has not changed yet.
    // The stack drew the spent one and the offered pump was on no card a
    // person could click (#748): a member offered something is its own card.
    {
      const r = await page.evaluate(() => {
        const m = window.mtg; const you = m.view.you;
        const c = m.view.battlefield.find(p => p.controller === you && p.card_types.includes("Creature"));
        if (!c) return null;
        const twin = { ...c, object_id: 9003 };
        m.view.battlefield.push(twin);
        return { c: c.object_id, twin: twin.object_id };
      });
      const pump = r && { object_id: r.twin, ability_index: 0, source_card_id: null, name: "Twin", description: "{2}{G}: +2/+2 until end of turn",
        target_options: [], tap_plan: [], option_combos: [{ targets: [], sacrifice: null }], sorcery_speed: false };
      if (!r) fail("offer-split: no creature of ours to copy");
      else if (await stage("offer-split", legal({ context: "MAIN PHASE 1", actions: ["PassPriority", "Concede",
          { ActivateAbility: { object_id: r.twin, ability_index: 0, targets: [], tap_plan: [], sacrifice: null, x_value: null, source_card_id: null } }],
          activatable_abilities: [pump] }), null, "menu")) {
        const drawn = await page.evaluate((pair) => {
          window.mtgDebug.render();
          return window.mtg.hits.filter(h => h.kind === "perm" && pair.includes(h.id)).map(h => ({ id: h.id, verbs: h.verbs ? h.verbs.map(v => v.label) : [] }));
        }, [r.c, r.twin]);
        const offered = drawn.find(d => d.id === r.twin);
        if (!offered || !offered.verbs.includes(pump.description)) fail(`offer-split: the copy offered a pump drew as ${JSON.stringify(drawn)}`);
        else {
          ok(`offer-split: ${drawn.length} cards, the pump on #${r.twin}`);
          await clickHit(`(h) => h.kind === 'perm' && h.id === ${r.twin}`);
          await clickHit("(h, m) => h.kind === 'row' && m.popover");
          await expectSent("offer-split", a => a.ActivateAbility && a.ActivateAbility.object_id === r.twin);
        }
        await page.evaluate((twin) => { const b = window.mtg.view.battlefield; b.splice(b.findIndex(p => p.object_id === twin), 1); }, r.twin);
      }
    }
    // 29. The typing box does not own the whole keyboard. While a filtered
    // `list` or the X box is up, `syncField` focuses the DOM input on every
    // frame and the keydown handler returned before the switch, so all seven
    // documented keys (l g G e d s f) were typed into the box and neither
    // Enter nor Escape did anything or said anything — at exactly the two
    // prompts that ask you about cards (#601), which is #570's silence in the
    // one branch #570's fix could not reach (#606). Escape is the way back.
    {
      const names29 = [...new Set(ids.names)];
      const xOptions = { pool: { Red: 1 }, groups: [{ name: "Forest", category: "BasicLand", source_ids: [ids.mine[0], ids.mine[1]], mana_per_tap: 1, mana_type: "Green" }], max_x: 3, x_discount: 0 };
      const cases = [
        ["list", legal({ actions: names29.map((n, i) => rc({ ChosenIndex: [i, n] })),
          resolution_prompt: { ChooseCardName: { description: "Name a card", options: names29, source_id: ids.mine[0] } } })],
        ["number", legal({ resolution_prompt: { ChooseXFunding: { description: "Choose X for Devil's Play", options: xOptions, source_id: ids.hand[0], is_ability: false } } })],
      ];
      const peek = () => page.evaluate(() => {
        const m = window.mtg, f = document.querySelector("input");
        return { mode: m.ui && m.ui.mode, logOpen: !!m.logOpen, overlay: m.overlay ? m.overlay.zone : null,
          stopAtPass: !!m.stopAtPass, typed: m.ui && (m.ui.mode === "number" ? m.ui.value : m.ui.query),
          notice: m.notice, focused: document.activeElement === f, sent: window.mtgDebug.sent.length };
      });
      for (const [want, legalObj] of cases) {
        if (!(await stage(`keys-${want}`, legalObj, null, want))) continue;
        // The box does take the typing — that is the point of a filter.
        await page.keyboard.type("lg");
        await page.waitForTimeout(80);
        let st = await peek();
        if (!st.focused) { fail(`keys-${want}: the box is not focused, so this prompt is not the case under test`); continue; }
        if (st.typed !== "lg") fail(`keys-${want}: typing went somewhere else (${JSON.stringify(st.typed)})`);
        else ok(`keys-${want}: the box still takes the typing`);
        // Enter is not silent any more: it either answers or explains.
        await page.evaluate(() => { window.mtg.notice = null; });
        const before = st.sent;
        await page.keyboard.press("Enter");
        await page.waitForTimeout(80);
        st = await peek();
        if (st.sent === before && !st.notice) fail(`keys-${want}: Enter did nothing and said nothing (#606)`);
        else ok(`keys-${want}: Enter → ${st.sent !== before ? "answered" : JSON.stringify(st.notice)}`);
        if (st.sent !== before) { if (!(await stage(`keys-${want}-again`, legalObj, null, want))) continue; await page.keyboard.type("lg"); await page.waitForTimeout(80); }
        // Escape empties the box, hands the keyboard back and says so.
        await page.keyboard.press("Escape");
        await page.waitForTimeout(80);
        st = await peek();
        if (st.focused) fail(`keys-${want}: Escape left the box holding the keyboard (#601)`);
        else if (st.typed) fail(`keys-${want}: Escape left ${JSON.stringify(st.typed)} in the box with no way to clear it`);
        else if (!st.notice) fail(`keys-${want}: Escape gave the keyboard back in silence`);
        else ok(`keys-${want}: Escape → ${JSON.stringify(st.notice)}`);
        // And now the documented keys reach the page.
        const reached = [];
        for (const [key, read] of [["l", s => s.logOpen], ["g", s => s.overlay === "graveyard"], ["s", s => s.stopAtPass]]) {
          await page.keyboard.press(key);
          await page.waitForTimeout(80);
          const now = await peek();
          if (read(now)) reached.push(key);
          else fail(`keys-${want}: '${key}' still does nothing after Escape`);
          await page.keyboard.press(key);   // put it back
          await page.waitForTimeout(60);
        }
        if (reached.length === 3) ok(`keys-${want}: l, g and s reach the page again`);
      }
    }
    // #1035: the table's line for an opponent's closed page, with a long
    // name, is drawn whole: three lines cut "again" off a 7-letter name.
    {
      const fit = await page.evaluate(() => {
        const f = window.mtgDebug.fit;
        const line = "Bartholomew Fitzgerald (seat 7)'s game page is closed: the game waits for them to open it again";
        return { lines: f.wrap(line, f.promptW, "8px Silkscreen").length, cap: f.waitingLines };
      });
      if (fit.lines > fit.cap) fail(`waiting line: ${fit.lines} lines, drawn ${fit.cap} (#1035)`);
      else ok(`waiting line: ${fit.lines} lines of ${fit.cap}`);
    }
    // #1034: once the table is closed no question is drawn: the mulligan
    // modal and its buttons stayed up beside "The table is closed".
    if (await stage("closed-modal", legal({ actions: ["MulliganKeep", "MulliganMull"], context: "MULLIGAN DECISION (mulligans taken: 0)" }), null, "list")) {
      const after = await page.evaluate(() => {
        window.mtgDebug.message({ type: "closed", reason: "the host quit" });
        window.mtgDebug.render();
        const m = window.mtg;
        return { decision: m.decision, ui: m.ui, rowHits: m.hits.filter(h => h.kind === "row" || h.kind === "button" || h.kind === "modal").length };
      });
      if (after.decision || after.ui || after.rowHits) fail(`closed table still draws its question: ${JSON.stringify(after)} (#1034)`);
      else ok("closed table: no question drawn");
    }
    if (errors.length) fail("page errors:\n" + errors.join("\n"));
  } finally {
    await browser.close();
    runner.kill("SIGTERM");
  }
  console.log(failures ? `widgets: ${failures} FAILED` : "widgets: ok");
  process.exitCode = failures ? 1 : 0;
}

finish(main);
