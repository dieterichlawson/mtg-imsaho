#!/usr/bin/env python3
"""Change the engine and the cards one way at a time, and see that a proof fails.

    scripts/mutants.py build DIR             make every change `mtg-mutate`
                                             knows in a copy of the engine under
                                             DIR, and build its tests once
    scripts/mutants.py reach DIR             which test reaches which change
    scripts/mutants.py run DIR [K/N]         turn each change on and run the
                                             tests that reach it until one fails
    scripts/mutants.py count DIR             what became of them
    scripts/mutants.py left DIR              those no test failed for

All the changes are built into one engine; `MTG_MUTANT=ID` turns one on
(`mtg-mutate/src/main.rs` says which changes there are). So a change costs the
tests that reach it and no build. What a run finds is kept in DIR, a line for
each change, and a run goes on where the last one stopped. `MUTANTS_WORKERS`
tests run at once (2 unless it says); after `MUTANTS_MINUTES` no other change
is begun, so that what a machine with an end to its time has found is kept.
`.github/workflows/weekly-mutants.yml`, run by hand with `what: changes`,
shares the whole over 20 machines, DIR being the same path on each (the tests
have it written into them).
"""
import collections, concurrent.futures, json, os, pathlib, re, resource, shutil, subprocess, sys, time

ROOT = pathlib.Path(__file__).resolve().parent.parent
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


def tests(d):
    """The tests built of the changed engine: {binary's name: its path}."""
    run = subprocess.run(["cargo", "test", "--release", "-p", "mtg-engine", "--no-run", "--message-format=json"],
                         cwd=d / "tree", env=dict(ENV, CARGO_TARGET_DIR=str(d / "target")), stdout=subprocess.PIPE, text=True)
    if run.returncode:
        sys.exit("the tests did not build")
    found = {}
    for line in run.stdout.splitlines():
        m = json.loads(line)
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
    print(f"built and tried: {len(became)}; built and {sum(r['state'] == 'built' and r['id'] not in became for r in rows.values())} not tried")


def left(d):
    """The changes no test failed for, and those that could not be built."""
    became = results(d)
    for r in table(d):
        what = became.get(r["id"], ("not tried",))[0] if r["state"] == "built" else r["state"]
        if what != "caught":
            print("\t".join(str(x) for x in (r["id"], what, f"{r['file']}:{r['line']}", r["kind"], r["function"], r["was"], r["now"])))


def main():
    args = sys.argv[1:]
    if len(args) < 2 or args[0] not in ("build", "reach", "run", "count", "left"):
        sys.exit(__doc__)
    d = pathlib.Path(args[1]).resolve()
    if args[0] == "run":
        run(d, args[2] if len(args) > 2 else "0/1")
    else:
        {"build": build, "reach": reach, "count": count, "left": left}[args[0]](d)


if __name__ == "__main__":
    main()
