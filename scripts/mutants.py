#!/usr/bin/env python3
"""Change the engine and the cards one way at a time, and see that a proof fails.

    scripts/mutants.py build DIR             make every change `mtg-mutate`
                                             knows in a copy of the engine under
                                             DIR, and build its tests once
    scripts/mutants.py reach DIR             which test reaches which change
    scripts/mutants.py run DIR [K/N]         turn each change on and run the
                                             tests that reach it until one fails
    scripts/mutants.py constants DIR [K/N]   the changes of constants, each
                                             built by itself
    scripts/mutants.py games DIR             play random games of the engine
                                             with no change on
    scripts/mutants.py seen DIR [K/N]        for each change no test failed
                                             for, a random game that sees it
    scripts/mutants.py show DIR ID           what that game shows otherwise
    scripts/mutants.py count DIR             what became of them
    scripts/mutants.py left DIR              those no test failed for
    scripts/mutants.py record DIR            write scripts/kani/mutants.tsv
    scripts/mutants.py --count               the numbers of what is recorded

All the changes are built into one engine; `MTG_MUTANT=ID` turns one on
(`mtg-mutate/src/main.rs` says which changes there are). So a change costs the
tests that reach it and no build. What a run finds is kept in DIR, a line for
each change, and a run goes on where the last one stopped. `MUTANTS_WORKERS`
tests run at once (2 unless it says); after `MUTANTS_MINUTES` no other change
is begun, so that what a machine with an end to its time has found is kept.
`.github/workflows/weekly-mutants.yml`, run by hand with `what: changes`,
shares the whole over 20 machines, DIR being the same path on each (the tests
have it written into them).

`games` and `seen` are to help with what is left, and nothing of theirs is
recorded: a change no test failed for is turned on in up to `MUTANTS_GAMES`
whole random games that reach it (`mtg-player/tests/random_games.rs`; 40
unless it says), and the first in which a player is shown or asked something
else, or an invariant is broken, is kept in `seen.tsv`. Such a change can be
seen by a player, and a test that says what is right is owed. That no random
game saw one says nothing.

`scripts/kani/mutants.tsv` is the record: of which sources it is, how many
changes were made and how many a test failed for, and a line for each of the
others, with the reason no game can see it, written by hand in the last column
and kept (`-` while there is none: that change is a hole in the tests). A
change is known there by its file, function, kind, and what was and is now
written, and by which of those alike it is, so that a reason stands while the
code about it moves. One the compiler would not take is no change to the game,
and is counted by itself.
"""
import collections, concurrent.futures, importlib.util, json, os, pathlib, re, resource, shutil, subprocess, sys, time

ROOT = pathlib.Path(__file__).resolve().parent.parent
RECORD = ROOT / "scripts/kani/mutants.tsv"
ENV = dict(os.environ, CARGO_PROFILE_RELEASE_DEBUG="0", RUSTFLAGS="--cap-lints allow",
           CARGO_PROFILE_RELEASE_CODEGEN_UNITS="16")
WORKERS = int(os.environ.get("MUTANTS_WORKERS", "2"))
UNTIL = time.time() + 60 * float(os.environ.get("MUTANTS_MINUTES", "inf"))


def table(d):
    keys = "id file line kind function was now state start end".split()
    rows = []
    for line in (d / "table.tsv").read_text().splitlines():
        r = dict(zip(keys, line.split("\t")))
        for k in ("id", "line", "start", "end"):
            r[k] = int(r[k])
        rows.append(r)
    return rows


def mutate(d):
    """The copy's engine as it is, with every change not dropped in it."""
    src = d / "tree/mtg-engine/src"
    shutil.rmtree(src)
    shutil.copytree(d / "plain", src)
    subprocess.run([d / "tool/release/mtg-mutate", src, d / "table.tsv", d / "dropped.txt"], check=True)


def errors(d):
    """Where the compiler stops, as (file under src, start, end, what it says)."""
    run = subprocess.run(["cargo", "check", "--release", "-p", "mtg-engine", "--lib", "--message-format=json"],
                         cwd=d / "tree", env=dict(ENV, CARGO_TARGET_DIR=str(d / "target")), capture_output=True, text=True)
    found = []
    for line in run.stdout.splitlines():
        m = json.loads(line)
        if m.get("reason") != "compiler-message" or m["message"]["level"] != "error":
            continue
        for s in m["message"]["spans"]:
            if not s["is_primary"]:
                continue
            while s.get("expansion") and not s["file_name"].startswith("mtg-engine/src/"):
                s = s["expansion"]["span"]
            if s["file_name"].startswith("mtg-engine/src/"):
                found.append((s["file_name"][len("mtg-engine/src/"):], s["byte_start"], s["byte_end"], m["message"]["message"]))
    return run.returncode, found, run.stderr


def at_fault(rows, found):
    """The change each error is of: {id: what the compiler says}."""
    by_file = collections.defaultdict(list)
    for r in rows:
        if r["state"] == "built":
            by_file[r["file"]].append(r)
    drop = {}
    for file, start, end, says in found:
        # A block that no longer leaves where it did, for the statement that
        # left it is only done if the change is off.
        leaving = [r for r in by_file[file] if start <= r["start"] and r["end"] <= end and r["now"] == "not done"
                   and r["was"].startswith(("return", "break", "continue"))]
        # A name given away on a path that left, and may now go on.
        goes_on = [r for r in by_file[file] if 0 <= r["start"] - end < 600 and r["now"] == "not done"
                   and r["was"].startswith(("return", "break", "continue"))] if re.search("borrow|move", says) else []
        near = [r for r in by_file[file] if r["start"] <= end and start <= r["end"]]
        holds = [r for r in near if r["start"] <= start and end <= r["end"]]
        if leaving:
            r = max(leaving, key=lambda r: r["end"])
        elif goes_on:
            r = min(goes_on, key=lambda r: r["start"])
        elif holds or near:
            r = min(holds or near, key=lambda r: (r["end"] - r["start"], r["id"]))
        else:
            # A name moved, borrowed or not yet given: what went before it
            # and may now not be done, the nearest first.
            before = [r for r in by_file[file] if r["end"] <= start and r["kind"] == "left out"]
            if not before:
                continue
            r = max(before, key=lambda r: (r["now"] == "not done" and start - r["end"] < 3000, r["end"]))
        drop.setdefault(r["id"], says)
    return drop


def build(d):
    d.mkdir(parents=True, exist_ok=True)
    subprocess.run(["cargo", "build", "--release", "--quiet"], cwd=ROOT / "mtg-mutate",
                   env=dict(os.environ, CARGO_TARGET_DIR=str(d / "tool")), check=True)
    for old in ("tree", "plain"):
        shutil.rmtree(d / old, ignore_errors=True)
    (d / "tree").mkdir()
    commit = subprocess.run(["git", "rev-parse", "HEAD"], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()
    archive = subprocess.run(["git", "archive", commit], cwd=ROOT, capture_output=True, check=True).stdout
    subprocess.run(["tar", "-x", "-C", d / "tree"], input=archive, check=True)
    shutil.copytree(d / "tree/mtg-engine/src", d / "plain")
    (d / "commit.txt").write_text(commit + "\n")
    (d / "dropped.txt").touch()
    why = {}
    if "MUTANTS_AGAIN" in os.environ:
        # The changes dropped of the same sources by a build that stopped.
        why = {int(i): "dropped before" for i in (d / "dropped.txt").read_text().split()}
    (d / "dropped.txt").write_text("".join(f"{i}\n" for i in sorted(why)))
    while True:
        mutate(d)
        code, found, err = errors(d)
        if code == 0:
            break
        drop = at_fault(table(d), found)
        if not drop:
            sys.exit(f"the compiler stops where no change stands:\n{found[:5]}\n{err[-3000:]}")
        why.update(drop)
        with (d / "dropped.txt").open("a") as f:
            f.writelines(f"{i}\n" for i in sorted(drop))
        print(f"{len(found)} errors, {len(drop)} changes dropped, {len(why)} in all", flush=True)
    # One error may have cost its place more than the change at fault: each
    # change dropped is tried again, one of each function at a time.
    again, good = sorted(why), set()
    while again:
        rows = {r["id"]: r for r in table(d)}
        places, later = {}, []
        for i in again:
            place = (rows[i]["file"], rows[i]["function"])
            later.append(i) if place in places else places.update({place: i})
        tried = set(places.values())
        while True:
            (d / "dropped.txt").write_text("".join(f"{i}\n" for i in sorted(set(why) - good - tried)))
            mutate(d)
            code, found, err = errors(d)
            if code == 0:
                break
            rows = table(d)
            spans = collections.defaultdict(list)
            for r in rows:
                if r["id"] in tried:
                    spans[r["file"]].append(r)
            bad = set()
            for file, start, end, says in found:
                for r in sorted(spans[file], key=lambda r: abs(r["start"] - start))[:1]:
                    bad.add(r["id"])
            if not bad:
                sys.exit(f"the compiler stops where no change was tried again:\n{found[:5]}\n{err[-3000:]}")
            tried -= bad
        good |= tried
        print(f"{len(places)} tried again, {len(tried)} of them built after all", flush=True)
        again = later
    for i in good:
        del why[i]
    (d / "dropped-why.tsv").write_text("".join(f"{i}\t{w}\n" for i, w in sorted(why.items())))
    states = collections.Counter(r["state"] for r in table(d))
    print(", ".join(f"{n} {s}" for s, n in states.most_common()))


def tests(d, *which):
    """The tests built of the changed engine: {binary's name: its path}."""
    run = subprocess.run(["cargo", "test", "--release", *(which or ("-p", "mtg-engine")), "--no-run", "--message-format=json"],
                         cwd=d / "tree", env=dict(ENV, CARGO_TARGET_DIR=str(d / "target")), stdout=subprocess.PIPE, text=True)
    messages = [json.loads(line) for line in run.stdout.splitlines()]
    if run.returncode:
        said = [m["message"]["rendered"] for m in messages if m.get("reason") == "compiler-message" and m["message"]["level"] == "error"]
        sys.exit("\n".join(["the tests did not build:", *said]))
    found = {}
    for m in messages:
        if m.get("reason") == "compiler-artifact" and m.get("executable") and m["profile"]["test"]:
            found[m["target"]["name"]] = m["executable"]
    return found


def limits():
    resource.setrlimit(resource.RLIMIT_AS, (4 << 30, 4 << 30))


def play(d, binary, names, env, wait):
    """Those tests of that binary, by themselves; None if they never ended."""
    try:
        run = subprocess.run([binary, "--exact", "--test-threads=1", *names], cwd=d / "tree/mtg-engine",
                             env=dict(os.environ, RUST_BACKTRACE="0", **env), stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, text=True, errors="replace", timeout=wait, preexec_fn=limits)
        return run.returncode, run.stdout
    except subprocess.TimeoutExpired:
        return None, ""


def reach(d):
    """`reach.tsv`: for each test, the seconds it takes and what it reaches."""
    binaries = tests(d)
    (d / "binaries.json").write_text(json.dumps(binaries, indent=1))
    jobs = []
    for name, binary in sorted(binaries.items()):
        listed = subprocess.run([binary, "--list", "--format", "terse"], capture_output=True, text=True, check=True).stdout
        jobs += [(name, line[:-len(": test")]) for line in listed.splitlines() if line.endswith(": test")]
    print(f"{len(jobs)} tests in {len(binaries)} binaries", flush=True)
    traces = d / "traces"
    shutil.rmtree(traces, ignore_errors=True)
    traces.mkdir()

    def one(job):
        i, (name, test) = job
        trace = traces / str(i)
        began = time.time()
        code, out = play(d, binaries[name], [test], {"MTG_MUTANT_TRACE": str(trace)}, 1800)
        took = time.time() - began
        ids = trace.read_text().split() if trace.exists() else []
        trace.unlink(missing_ok=True)
        ok = code == 0 and "1 passed" in out
        return f"{name}\t{test}\t{'ok' if ok else 'FAILED'}\t{took:.3f}\t{' '.join(ids)}\n"

    with concurrent.futures.ThreadPoolExecutor(WORKERS) as pool, (d / "reach.tsv").open("w") as f:
        for line in pool.map(one, enumerate(jobs)):
            f.write(line)
            if "\tFAILED\t" in line:
                print(line[:200].split("\t")[:3], flush=True)


# The tests a change is first tried on: the games of the proofs, the reader of
# card text, the rules in force; then every other test the engine has.
def rank(name, test):
    if name == "mtg_engine":
        return 0 if test.startswith("proofs::") else 3
    return 2 if name == "card_semantics" else 1 if name.startswith("rules_in_force") else 3


def run(d, shard):
    k, n = map(int, shard.split("/"))
    binaries = json.loads((d / "binaries.json").read_text())
    of = collections.defaultdict(list)
    seconds = {}
    for line in (d / "reach.tsv").read_text().splitlines():
        name, test, state, took, ids = line.split("\t")
        if state == "ok":
            seconds[name, test] = float(took)
            for i in ids.split():
                of[int(i)].append((name, test))
    file = d / "results.tsv"
    done = {int(line.split("\t")[0]) for line in file.read_text().splitlines()} if file.exists() else set()
    todo = [r for r in table(d) if r["state"] == "built" and r["id"] not in done and r["id"] % n == k]
    # How many changes each test reaches: a test of few is a test of those.
    broad = collections.Counter(t for ts in of.values() for t in ts)

    def one(r):
        if time.time() > UNTIL:
            return ""
        reached = sorted(of[r["id"]], key=lambda t: (rank(*t), seconds[t] > 2, broad[t], t))
        began, tried = time.time(), 0
        while tried < len(reached):
            name = reached[tried][0]
            size = 8 if tried == 0 else 64
            batch = [reached[tried]]
            while len(batch) < size and tried + len(batch) < len(reached) and reached[tried + len(batch)][0] == name \
                    and sum(seconds[t] for t in batch) < 5:
                batch.append(reached[tried + len(batch)])
            expected = sum(seconds[t] for t in batch)
            code, out = play(d, binaries[name], [t for _, t in batch], {"MTG_MUTANT": str(r["id"])}, 20 + 10 * expected)
            if code != 0:
                failed = [line.split()[1] for line in out.splitlines() if line.startswith("test ") and line.endswith("FAILED")]
                how = "no end" if code is None else "fails" if failed else "crash"
                by = failed[0] if failed else batch[0][1]
                return f"{r['id']}\tcaught\t{how}\t{name}::{by}\t{tried + len(batch)}\t{time.time() - began:.2f}\n"
            tried += len(batch)
        return f"{r['id']}\t{'survived' if reached else 'not reached'}\t\t\t{tried}\t{time.time() - began:.2f}\n"

    print(f"{len(todo)} changes to try, {len(done)} done", flush=True)
    with concurrent.futures.ThreadPoolExecutor(WORKERS) as pool, file.open("a") as f:
        for i, line in enumerate(pool.map(one, todo), 1):
            f.write(line)
            f.flush()
            if i % 500 == 0:
                print(f"{i} tried", flush=True)
    count(d)


def constants(d, shard):
    """The changes no switch can stand for, one build each: the change is
    written into the engine that has all the others, none of them on."""
    k, n = map(int, shard.split("/"))
    file = d / "results.tsv"
    done = {int(line.split("\t")[0]) for line in file.read_text().splitlines()} if file.exists() else set()
    todo = [r for i, r in enumerate(r for r in table(d) if r["state"] == "constant") if i % n == k and r["id"] not in done]
    first = ["--lib"] + [a for f in sorted((d / "tree/mtg-engine/tests").glob("rules_in_force_*.rs")) for a in ("--test", f.stem)]
    for r in todo:
        if time.time() > UNTIL:
            break
        source, began = d / "tree/mtg-engine/src" / r["file"], time.time()
        was = source.read_bytes()
        assert was[r["start"]:r["end"]].decode() == r["was"], r
        source.write_bytes(was[:r["start"]] + r["now"].encode() + was[r["end"]:])
        line = f"{r['id']}\tsurvived\t\t\t0"
        try:
            for which in (first, ["--tests", "--no-fail-fast"]):
                run = subprocess.run(["cargo", "test", "--release", "-p", "mtg-engine", *which], cwd=d / "tree",
                                     env=dict(ENV, CARGO_TARGET_DIR=str(d / "alone")), stdout=subprocess.PIPE,
                                     stderr=subprocess.STDOUT, text=True, errors="replace")
                failed = re.search(r"(?m)^test (\S+) \.\.\. FAILED$", run.stdout)
                if run.returncode and not failed:
                    line = f"{r['id']}\tdoes not build\t\t\t0"
                    print(run.stdout[-1500:], flush=True)
                if run.returncode:
                    if failed:
                        line = f"{r['id']}\tcaught\tfails\t{failed.group(1)}\t0"
                    break
        finally:
            source.write_bytes(was)
        with file.open("a") as f:
            f.write(f"{line}\t{time.time() - began:.2f}\n")
        print(line, f"{time.time() - began:.0f} s", flush=True)


def random_game(d, binary, game, trace, **env):
    """That random game: (whether it ended as it should, what it printed, a
    number for each decision, made of all that was shown and asked)."""
    code, out = play(d, binary, ["one_game", "--nocapture"], dict(env, RANDOM_GAME=game, RANDOM_GAME_TRACE=str(trace)), 120)
    told = trace.read_text().split() if trace.exists() else []
    trace.unlink(missing_ok=True)
    return code, out, told


def games(d):
    """`games.tsv`: each random game with no change on, the seconds it takes,
    the changes it reaches and its decisions: every two of the coverage decks,
    and of the doubles decks, under `MUTANTS_SEEDS` seeds (4 unless it says)."""
    binary = tests(d, "-p", "mtg-player", "--test", "random_games")["random_games"]
    (d / "random_games.txt").write_text(binary + "\n")
    decks = sorted(f"coverage/{f.name}" for f in (d / "tree/decks/coverage").glob("*.txt"))
    doubles = sorted(f"fuzz/{f.name}" for f in (d / "tree/decks/fuzz").glob("*.txt"))
    pairs = [(a, b) for some in (decks, doubles) for i, a in enumerate(some) for b in some[i:]]
    todo = [f"{a} {b} {seed}" for seed in range(1, 1 + int(os.environ.get("MUTANTS_SEEDS", "4"))) for a, b in pairs]
    (d / "traces").mkdir(exist_ok=True)

    def one(job):
        i, game = job
        reached, began = d / f"traces/reach-{i}", time.time()
        code, out, told = random_game(d, binary, game, d / f"traces/game-{i}", MTG_MUTANT_TRACE=str(reached))
        took = time.time() - began
        ids = reached.read_text().split() if reached.exists() else []
        reached.unlink(missing_ok=True)
        if code != 0:
            sys.exit(f"{game}: with no change on\n{out[-2000:]}")
        if random_game(d, binary, game, d / f"traces/game-{i}")[2] != told:
            sys.exit(f"{game}: played twice, it is not the same game")
        return f"{game}\t{took:.2f}\t{' '.join(ids)}\t{' '.join(told)}\n"

    with concurrent.futures.ThreadPoolExecutor(WORKERS) as pool:
        lines = list(pool.map(one, enumerate(todo)))
    (d / "games.tsv").write_text("".join(lines))
    print(f"{len(lines)} games, {sum(len(l.split(chr(9))[3].split()) for l in lines)} decisions, "
          f"{len({i for l in lines for i in l.split(chr(9))[2].split()})} changes reached")


def seen(d, shard):
    k, n = map(int, shard.split("/"))
    binary = (d / "random_games.txt").read_text().strip()
    of, plain = collections.defaultdict(list), {}
    for line in (d / "games.tsv").read_text().splitlines():
        game, took, ids, told = line.split("\t")
        plain[game] = told.split()
        for i in ids.split():
            of[int(i)].append((float(took), game))
    file = d / "seen.tsv"
    done = {int(line.split("\t")[0]) for line in file.read_text().splitlines()} if file.exists() else set()
    left = {i for i, (what, _, _) in results(d).items() if what in ("survived", "not reached")}
    todo = [r["id"] for r in table(d) if r["state"] == "built" and r["id"] in left - done and r["id"] % n == k]
    most = int(os.environ.get("MUTANTS_GAMES", "40"))
    (d / "traces").mkdir(exist_ok=True)

    def one(i):
        if time.time() > UNTIL:
            return ""
        reached = [game for _, game in sorted(of[i])][:most]
        for tried, game in enumerate(reached, 1):
            code, out, told = random_game(d, binary, game, d / f"traces/seen-{i}", MTG_MUTANT=str(i))
            other = next((at for at, (a, b) in enumerate(zip(plain[game], told), 1) if a != b), None)
            if code != 0:
                says = re.search(r"(?m)panicked at .*\n(.*)", out)
                how = "no end" if code is None else "broken"
                return f"{i}\t{how}\t{game}\t{other or len(told)}\t{tried}\t{says.group(1)[:300] if says else ''}\n"
            if other or len(told) != len(plain[game]):
                return f"{i}\tother\t{game}\t{other or min(len(told), len(plain[game]))}\t{tried}\t\n"
        return f"{i}\t{'same' if reached else 'not reached'}\t\t\t{len(reached)}\t\n"

    print(f"{len(todo)} changes to play, {len(done)} done", flush=True)
    with concurrent.futures.ThreadPoolExecutor(WORKERS) as pool, file.open("a") as f:
        for line in pool.map(one, todo):
            f.write(line)
            f.flush()
    print(collections.Counter(line.split("\t")[1] for line in file.read_text().splitlines()))


def show(d, change):
    """What a player is shown or asked otherwise with that change on, at the
    first decision of the game `seen` found."""
    row = next(line.split("\t") for line in (d / "seen.tsv").read_text().splitlines() if line.split("\t")[0] == change)
    print("\t".join(row))
    if not row[2]:
        return
    binary, both = (d / "random_games.txt").read_text().strip(), []
    for env in ({}, {"MTG_MUTANT": change}):
        out = random_game(d, binary, row[2], d / f"traces/show-{change}", RANDOM_GAME_SHOW=row[3], **env)[1]
        both.append(next((json.loads(line.split("decision: ", 1)[1]) for line in out.splitlines() if "decision: {" in line), None))
    if None in both:
        return print("one of the two games does not come to that decision")

    def differ(a, b, at):
        if isinstance(a, dict) and isinstance(b, dict):
            for key in sorted(a.keys() | b.keys()):
                yield from differ(a.get(key), b.get(key), f"{at}.{key}")
        elif isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
            for i, (x, y) in enumerate(zip(a, b)):
                yield from differ(x, y, f"{at}[{i}]")
        elif isinstance(a, list) and isinstance(b, list):
            for x in [x for x in a if x not in b]:
                yield f"{at} has no more {json.dumps(x)[:400]}"
            for y in [y for y in b if y not in a]:
                yield f"{at} has now {json.dumps(y)[:400]}"
        elif a != b:
            yield f"{at}: {json.dumps(a)[:400]}  =>  {json.dumps(b)[:400]}"

    print("the log before it: " + " / ".join(both[0]["log"][-6:]))
    for line in list(differ(*both, ""))[:25]:
        print(line)


def results(d):
    """What became of each change tried: {id: (what, how, by which test)}."""
    found = {}
    for line in (d / "results.tsv").read_text().splitlines():
        i, what, how, by, *_ = line.split("\t")
        found[int(i)] = what, how, by
    return found


def count(d):
    rows = {r["id"]: r for r in table(d)}
    states = collections.Counter(r["state"] for r in rows.values())
    print(f"{len(rows)} changes: " + ", ".join(f"{n} {s}" for s, n in states.most_common()))
    became, tally = results(d), collections.defaultdict(collections.Counter)
    for i, (what, _, _) in became.items():
        tally["cards" if rows[i]["file"].startswith("cards/") else "engine"][what] += 1
    for where, c in sorted(tally.items()):
        print(f"{where}: " + ", ".join(f"{n} {s}" for s, n in c.most_common()))
    waits = sum(r["state"] != "dropped" and i not in became for i, r in rows.items())
    print(f"built and tried: {len(became)}; built and {waits} not tried")


def left(d):
    """The changes no test failed for, and those that could not be built."""
    became = results(d)
    for r in table(d):
        what = "dropped" if r["state"] == "dropped" else became.get(r["id"], ("not tried",))[0]
        if what != "caught":
            print("\t".join(str(x) for x in (r["id"], what, f"{r['file']}:{r['line']}", r["kind"], r["function"], r["was"], r["now"])))


def sources():
    """What the changes were made to: the engine's sources and the cards'."""
    spec = importlib.util.spec_from_file_location("fingerprint", ROOT / "scripts/kani-fingerprint.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    of = module.Sources()
    return of.said(f"{of.engine} {of.digest(of.cards)}")[:len(of.engine)]


def recorded():
    """The record: (its first line's fields, {a change: its reason})."""
    lines = RECORD.read_text().splitlines()
    head = dict(re.findall(r"(\w+):(\S+)", next(line for line in lines if line.startswith("# of:"))))
    rows = [line.split("\t") for line in lines if line and not line.startswith("#")]
    return head, {tuple(r[:6]): (r[6], r[7]) for r in rows}


def record(d):
    commit = (d / "commit.txt").read_text().strip()
    if subprocess.run(["git", "diff", "--quiet", commit, "--", "mtg-engine/src", "mtg-kernel/src", ":!mtg-engine/src/proofs"], cwd=ROOT).returncode:
        sys.exit(f"the engine is another than the one the changes were made to ({commit})")
    became, rows = results(d), table(d)
    reasons = {key: why for key, (_, why) in recorded()[1].items()} if RECORD.exists() else {}
    alike, lines, tally = collections.Counter(), [], collections.Counter()
    for r in rows:
        key = tuple(str(r[k]) for k in ("file", "function", "kind", "was", "now"))
        alike[key] += 1
        key += (str(alike[key]),)
        what = "dropped" if r["state"] == "dropped" else became.get(r["id"], ("not tried",))[0]
        what = "does not build" if what == "dropped" else what
        tally[what] += 1
        if what not in ("caught", "does not build"):
            lines.append("\t".join((*key, what, reasons.get(key, "-"))))
    made = len(rows) - tally["does not build"]
    RECORD.write_text("# Written by scripts/mutants.py record; the last column is kept.\n"
                      f"# of:{sources()} made:{made} caught:{tally['caught']} unbuilt:{tally['does not build']}\n"
                      "# file\tfunction\tkind\twas\tnow\twhich\twhat became of it\twhy no game sees it\n"
                      + "".join(f"{line}\n" for line in lines))
    print("made %d, caught %d, listed with a reason %d, of the sources as they stand: %s" % numbers())


def numbers():
    """How many changes were made, how many a test failed for, how many are
    listed with a reason, and whether that is of the sources as they stand."""
    head, rows = recorded()
    listed = sum(1 for what, why in rows.values() if why != "-" and what in ("survived", "not reached"))
    return int(head["made"]), int(head["caught"]), listed, head["of"] == sources()


def main():
    args = sys.argv[1:]
    if args == ["--count"]:
        return print("made %d, caught %d, listed with a reason %d, of the sources as they stand: %s" % numbers())
    if len(args) < 2 + (args[:1] == ["show"]) or args[0] not in ("build", "reach", "run", "constants", "games", "seen", "show", "count", "left", "record"):
        sys.exit(__doc__)
    d = pathlib.Path(args[1]).resolve()
    if args[0] in ("run", "constants", "seen"):
        {"run": run, "constants": constants, "seen": seen}[args[0]](d, args[2] if len(args) > 2 else "0/1")
    elif args[0] == "show":
        show(d, args[2])
    else:
        {"build": build, "reach": reach, "games": games, "count": count, "left": left, "record": record}[args[0]](d)


if __name__ == "__main__":
    main()
