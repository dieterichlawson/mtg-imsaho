// Two humans, two tabs: `--p1 gui --p2 gui`, one page per seat.
//
//   cargo build -p mtg-runner
//   NODE_PATH=$(npm root -g) node mtg-gui/tests/twoseats.js
//
// Both pages keep their opening hands, then whichever page is asked
// answers (a land if it can, else a pass) for a few dozen decisions.
// Checks: each page is asked in turn and never both at once; a page only
// ever sees its own hand. Then the page that is waiting concedes (CR 104.3a),
// which ends the game while the other holds a question. Each seat is on a
// port of the system's choosing
// (`gui:0`), opened at the URL the runner prints for it.

const { chromium } = require("playwright");
const { startRunner, finish } = require("./children.js");

function fail(msg) { console.error("FAIL: " + msg); process.exitCode = 1; }

async function main() {
  const { runner, urls, output, gone, exited } = await startRunner(
    ["--p1", "gui:0", "--p2", "gui:0", "--seed", "21", "--deck1", "red-green", "--deck2", "blue-white", "-q"]);
  const browser = await chromium.launch();
  try {
    const pages = [];
    for (const p of [urls["--p1"], urls["--p2"]]) {
      const page = await browser.newPage({ viewport: { width: 1280, height: 720 } });
      page.on("pageerror", e => fail(`page ${p}: ${e.message}`));
      await page.goto(p, { timeout: 15000 });
      pages.push(page);
    }
    const asked = async (page) => page.evaluate(() => !!(window.mtg && window.mtg.decision));
    const seatOf = async (page) => page.evaluate(() => window.mtg.view && window.mtg.view.you);
    let answered = 0;
    const answeredBy = [0, 0];
    let conceded = null;
    for (let round = 0; round < 60 && answered < 40; round++) {
      // Whichever page is asked answers; both at once is the failure.
      await Promise.race([...pages.map(p => p.waitForFunction(() => window.mtg && (window.mtg.decision || window.mtg.gameOver), null, { timeout: 30000 }).catch(() => null)), gone]);
      // A runner gone before its game ended is the failure, said as itself:
      // the loop sat out its rounds and could still end "ok" (#943's review).
      if (exited() && !(await pages[0].evaluate(() => !!window.mtg.gameOver))) {
        fail(`the runner exited (${exited().sig || exited().code}) mid-game:\n${output().slice(-1500)}`);
        break;
      }
      const flags = await Promise.all(pages.map(asked));
      if (flags[0] && flags[1]) { fail("both pages asked at once"); break; }
      const i = flags[0] ? 0 : flags[1] ? 1 : -1;
      if (i < 0) { const over = await pages[0].evaluate(() => window.mtg.gameOver); if (over) break; continue; }
      const page = pages[i];
      const seat = await seatOf(page);
      if (seat !== i) fail(`page ${i} is seat ${seat}`);
      // The other page must not know this hand.
      const hand = await page.evaluate(() => window.mtg.view.your_hand.map(c => c.name));
      const otherSees = await pages[1 - i].evaluate((names) => {
        const v = window.mtg.view; if (!v) return [];
        const text = JSON.stringify(v.your_hand);
        return names.filter(n => text.includes(n));
      }, hand);
      // Names can coincide between decks (basic lands), so only flag a
      // full match of a hand with more than lands in it.
      const nonLand = hand.filter(n => !/^(Forest|Mountain|Island|Plains|Swamp)$/.test(n));
      if (nonLand.length && nonLand.every(n => otherSees.includes(n))) fail(`page ${1 - i} sees page ${i}'s hand: ${nonLand.join(", ")}`);
      await page.evaluate(() => {
        const m = window.mtg; const ui = m.ui;
        if (!ui) return;
        if (ui.mode === "list") { const keep = ui.rows.find(r => /Keep/.test(r.label)); (keep || ui.rows[0]).run(); return; }
        if (ui.mode === "menu") {
          for (const [, verbs] of ui.verbs) { const v = verbs.find(x => x.label === "Play land"); if (v) { v.run(); return; } }
          if (ui.canPass) window.mtgSend("PassPriority"); else if (ui.rows && ui.rows[0]) ui.rows[0].run();
          return;
        }
        if (ui.onConfirm) { ui.onConfirm(); return; }
        if (ui.rows && ui.rows[0]) ui.rows[0].run();
      });
      answered++; answeredBy[i]++;
      await page.waitForTimeout(50);
    }
    // The page not asked concedes, through its own buttons; both pages then
    // say who lost and why, and the question the other page held is gone.
    if (!process.exitCode && !(await pages[0].evaluate(() => window.mtg.gameOver))) {
      await Promise.race(pages.map(p => p.waitForFunction(() => !!window.mtg.decision, null, { timeout: 30000 })));
      const waits = (await asked(pages[0])) ? 1 : 0;
      const press = async (label) => {
        await pages[waits].waitForFunction((l) => window.mtg.hits.some(h => h.kind === "button" && h.onClick && h.label === l), label, { timeout: 5000 });
        const at = await pages[waits].evaluate((l) => { const h = window.mtg.hits.find(h => h.kind === "button" && h.label === l); return [h.x + h.w / 2, h.y + h.h / 2]; }, label);
        await pages[waits].mouse.click(at[0] * 2, at[1] * 2);
        await pages[waits].waitForTimeout(600);
      };
      await press("Concede");
      await press("Yes, concede");
      for (const page of pages) {
        await page.waitForFunction(() => !!window.mtg.gameOver, null, { timeout: 15000 }).catch(() => null);
        const said = await page.evaluate(() => [window.mtg.gameOver, !!window.mtg.decision]);
        if (said[1] || !new RegExp(`Game over! p${1 - waits}\\b.* wins! \\(p${waits}\\b.* conceded`).test(said[0] || ""))
          fail(`seat ${waits} conceded while the other was asked: ${JSON.stringify(said)}`);
      }
      conceded = waits;
    }
    if (answeredBy[0] === 0 || answeredBy[1] === 0) fail(`answers by seat: ${answeredBy.join("/")}`);
    console.log(process.exitCode ? "twoseats: FAILED" : `twoseats: ok (${answeredBy[0]} + ${answeredBy[1]} decisions${conceded === null ? "" : `, then seat ${conceded} conceded while waiting,`} on ${urls["--p1"]} and ${urls["--p2"]})`);
  } finally {
    await browser.close();
    runner.kill("SIGTERM");
    if (/panicked/.test(output())) fail("runner panicked:\n" + output());
  }
}

finish(main);
