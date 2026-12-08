#!/usr/bin/env python3
"""kani-fingerprint.py [--files] [HARNESS...]: what a proof's result is a
result of.

A proof is of the code it ran on, and that code goes on being written. A
result recorded for a harness (`scripts/kani/times.txt`) therefore carries
a fingerprint of the sources the harness was built from, written beside
it by the run itself (`scripts/kani-bounded.py` computes it from the crate
it builds, as it builds). A result counts for the code as it stands only
while the fingerprint of that code is the one recorded: `current()` says
which do, and the ledgers that count what is proved count those and no
others (`scripts/kani-claims.py`, `results`).

The fingerprint of a harness is a hash of:

- every source of the engine and of the kernel under it that is no part of
  the proofs and no card's own file (`mtg-engine/src`, `mtg-kernel/src`,
  without `mtg-engine/src/proofs`), the crates' manifests and the lock
  file. A change to any line of the engine is a change to every proof's
  fingerprint: which proofs a line of the engine reaches is not something
  a script can say, and saying too many is the safe side.
- the harness's own text: its row, where a table writes it (`name: ...;`
  in a macro of the proofs that writes a harness for each, with the
  macro's name), or its function, where it is one written at the top of
  its file. Another row's text is no part of what the harness is built
  from, so a row added, changed or taken away leaves the others' results
  standing.
- the proof sources around it. Those are the file it is written in, the
  files of the modules that one is inside (`use super::*`, and the macros
  that write the rows), and, from each of those, the file of every other
  module of the proofs that a path in it names or a `use` line brings in,
  and so on until nothing is added. A path counts wherever it stands, and
  a bare first name (`cards::board`) counts as a module of the proofs
  wherever one of that name is in reach, whether or not it is that one the
  path means. Of those files, a function written at the top of one counts
  only if the harness reaches it: its own text names it, or the text of a
  function it reaches does, or anything that is no such function does
  (a macro, an `impl`, a constant: those count for every harness of the
  file, whole). A name is a word: any word that is the name of such a
  function reaches every function of that name in those files, unless it
  stands where no function is named (after a `.` or a `$`, or before a
  single colon).
- the card files it names, in its own text, in a function it reaches or
  in what counts for every harness: by a card's type or by a path through
  its module, outside a string (a card's name in a string is not its
  type), and every card file those in turn name. A harness that asks
  for every card (`with_all_cards`) is of every card's file.

What is left out of all of it: a line that is a comment and nothing else
(but the `// loop bound:` lines the driver reads), an empty line, a `mod`
line (it declares a module and takes nothing from it), a `use` line that
only brings a card's type in (what uses the type names the card), and
the opening and closing of a table that holds nothing but rows. A comment
is only left out of a file in which no string runs over a line's end, as
far as counting the quotes of each line says, and that has no raw string:
in any other file every line is kept.

A harness that is neither a row nor a function at the top of its file (one
written inside a macro's block, or in a module inside the file) is taken
to be of the whole of its file and of every function of the files around
it.

What this cannot say: that a harness reaches nothing else. A module of the
proofs brought in under another name (`use ... as`) and used by that name
alone is found at the `use`; one reached only through a macro written in
a file outside all of this would be missed, and there is none. And it is
of the sources alone: the toolchain (Kani, CBMC) and the driver's flags
are not in it, and a change to those is a reason to run everything again
that no fingerprint here gives.

With no argument, prints how many harnesses there are and how many
different fingerprints. With names, prints each harness's fingerprint, or
with --files the proof files around it, the functions of those it reaches
and the card files it is of.
"""
import glob, hashlib, importlib.util, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PROOFS = 'mtg-engine/src/proofs'


PATH = re.compile(r'\b[A-Za-z_]\w*(?:::[A-Za-z_]\w*)+')
USE = re.compile(r'\buse\s+([^;]+);')
MOD = re.compile(r'^[ \t]*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*;[ \t]*\n', re.M)
CARDS = 'mtg-engine/src/cards'
FN = re.compile(r'(?:pub(?:\([^)]*\))?\s+)?(?:(?:const|unsafe)\s+)*fn\s+(\w+)')
# A word that may name a function: not a field or a method (`.name`), not
# a macro's own variable (`$name`), not a method being written (`fn name`),
# and not what a colon follows (`name: ...`, a field given its value, a
# row's name), which a path's two colons are not.
WORD = re.compile(r'(?<![.$\w])(?<!fn\s)([A-Za-z_]\w*)(?!\w)(?!\s*:(?!:))')
QUOTED = re.compile(r'"(?:[^"\\\n]|\\.)*"')
KEPT = re.compile(r'\s*// loop bound:')
CARD_USE = re.compile(r'(?m)^[ \t]*(?:pub(?:\([^)]*\))?\s+)?use\s+crate::cards::[^;]*;[ \t]*\n')
EVERY_CARD = 'with_all_cards'


def driver():
    spec = importlib.util.spec_from_file_location('kb', f'{ROOT}/scripts/kani-bounded.py')
    kb = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(kb)
    return kb


class Sources:
    """The sources under `base` (a checkout, or a copy of its crates) and
    the fingerprints they give."""

    def __init__(self, base=ROOT):
        self.base = base
        self.kb = driver()
        rs = [os.path.relpath(f, base) for crate in ('mtg-engine', 'mtg-kernel')
              for f in glob.glob(f'{base}/{crate}/src/**/*.rs', recursive=True)]
        self.raw = {}
        self.proofs = {f: self.module_of(f) for f in rs if f.startswith(PROOFS + '/') or f == PROOFS + '.rs'}
        # A card's file: one under the cards that gives a card its
        # behaviour. The files there that do not (the registry, the helpers
        # the cards share, a set's list of its cards) are the engine's.
        self.cards = {f: self.module_of(f)[-1] for f in rs
                      if f.startswith(CARDS + '/') and not f.endswith('/mod.rs') and 'impl CardBehavior for' in self.read(f)}
        other = [f for f in ('Cargo.toml', 'Cargo.lock', 'mtg-engine/Cargo.toml', 'mtg-kernel/Cargo.toml')
                 if os.path.exists(f'{base}/{f}')]
        self.hashes = {}
        self.engine = self.digest([f for f in rs if f not in self.proofs and f not in self.cards] + other)
        self.by_module = {m: f for f, m in self.proofs.items()}
        self.tables = self.kb.TABLES | self.kb.FORMS | set(self.kb.SUFFIXED) | self.kb.proof_macros(f'{base}/mtg-engine/src')
        # How a card is named where it is used: by its type, or by a path
        # through its module.
        types = {}
        for f in self.cards:
            for name in re.findall(r'\bpub(?:\([^)]*\))?\s+struct\s+(\w+)', self.read(f)):
                types.setdefault(name, set()).add(f)
        self.card_types = types
        self.card_modules = {}
        for f, m in self.cards.items():
            self.card_modules.setdefault(m, set()).add(f)
        self.card_named = re.compile(r'\b(?:(' + '|'.join(sorted(map(re.escape, types), key=len, reverse=True)) + r')\b|('
                                     + '|'.join(sorted(map(re.escape, self.card_modules), key=len, reverse=True)) + r')::)')
        self.named, self.reached, self.split_, self.card_reach, self.sure_, self.settings = {}, {}, {}, {}, {}, {}
        self.all_sure = None

    def read(self, rel):
        if rel not in self.raw:
            with open(f'{self.base}/{rel}', 'rb') as f:
                self.raw[rel] = f.read().decode(errors='replace')
        return self.raw[rel]

    @staticmethod
    def said(text):
        return hashlib.sha256(text.encode()).hexdigest()

    def digest(self, files):
        h = hashlib.sha256()
        for rel in sorted(files):
            if rel not in self.hashes:
                self.hashes[rel] = self.said(self.read(rel))
            h.update(f'{rel} {self.hashes[rel]}\n'.encode())
        return h.hexdigest()

    @staticmethod
    def module_of(rel):
        """`proofs::cards::auras` for `.../proofs/cards/auras.rs`, and
        `proofs::cards` for `.../proofs/cards/mod.rs` or `.../proofs/cards.rs`."""
        m = rel[len('mtg-engine/src/'):-len('.rs')]
        if m.endswith('/mod'):
            m = m[:-len('/mod')]
        return tuple(m.split('/'))

    def longest(self, path):
        """The module of the proofs that the longest beginning of `path`
        names, or None."""
        for i in range(len(path), 0, -1):
            if path[:i] in self.by_module:
                return path[:i]
        return None

    def meant(self, module, segments, globbed):
        """The modules of the proofs a path written in `module`'s file may
        name. `crate::proofs::...` names one from the top; `super::` and
        `self::` name one from the module or from one it is inside (a path
        in a module written inside the file is one `super` nearer than it
        looks, so both are taken); and a bare first name is taken as a
        module wherever one of that name is in reach: under the module,
        under any it is inside, or under one whose every name was brought
        in (`use x::*`)."""
        if segments[0] == 'crate':
            return {self.longest(segments[1:])} if segments[1:2] == ('proofs',) else set()
        if segments[0] in ('super', 'self'):
            k = 0
            while k < len(segments) and segments[k] == 'super':
                k += 1
            rest = segments[k + (segments[k:k + 1] == ('self',)):]
            return {self.longest(module[:len(module) - j] + rest) for j in range(k + 1) if j <= len(module)}
        bases = [module[:i] for i in range(1, len(module) + 1)] + sorted(globbed)
        return {self.longest(b + segments) for b in bases if b + segments[:1] in self.by_module}

    def names(self, rel):
        """The files of the modules of the proofs that the file `rel`
        names, by any path in it and by what its `use` lines bring in."""
        if rel in self.named:
            return self.named[rel]
        module = self.proofs[rel]
        text = self.read(rel)
        found, globbed = set(), set()
        # What `use` brings in first: a later bare path may be through it.
        for use in USE.findall(text):
            first = PATH.match(use.strip()) or re.match(r'[A-Za-z_]\w*', use.strip())
            if not first:
                continue
            for m in self.meant(module, tuple(first.group(0).split('::')), globbed):
                if m is None:
                    continue
                found.add(m)
                words = set(re.findall(r'[A-Za-z_]\w*', use))
                under = [n for n in self.by_module if n[:len(m)] == m and all(part in words for part in n[len(m):])]
                found.update(under)
                if '*' in use:
                    globbed.update(under)
        for path in PATH.findall(text):
            found.update(m for m in self.meant(module, tuple(path.split('::')), globbed) if m is not None)
        self.named[rel] = {self.by_module[m] for m in found}
        return self.named[rel]

    def within(self, module):
        """The files of the modules `module` is inside, and its own."""
        return {self.by_module[module[:i]] for i in range(1, len(module) + 1) if module[:i] in self.by_module}

    def files(self, rel):
        """Every proof source the file `rel` is built from."""
        if rel in self.reached:
            return self.reached[rel]
        found, todo = set(), [rel]
        while todo:
            f = todo.pop()
            if f in found:
                continue
            found.add(f)
            todo.extend((self.names(f) | self.within(self.proofs[f])) - found)
        self.reached[rel] = found
        return found

    def sure(self, rel):
        """Whether a line of the file that starts `//` is a comment for
        certain: no string of the file runs over a line's end, as far as
        counting each line's quotes says, and the file has no raw string
        (whose quotes are not counted so)."""
        if rel not in self.sure_:
            text = self.read(rel)
            ok = not re.search(r'\br#*"', text)
            for line in text.split('\n') if ok else []:
                line = line.strip()
                if line.startswith('//'):
                    continue
                if line.replace('\\\\', '').replace('\\"', '').replace("'\"'", '').count('"') % 2:
                    ok = False
                    break
            self.sure_[rel] = ok
        return self.sure_[rel]

    def code(self, rel, text):
        """A text of the file `rel` without its comment lines (but the
        ones the driver reads) and its empty lines, where a comment line
        is one for certain; the text as it is otherwise."""
        if not self.sure(rel):
            return text
        return ''.join(l + '\n' for l in text.split('\n') if l.strip() and (not l.lstrip().startswith('//') or KEPT.match(l)))

    def unquoted(self, text):
        """A text of the proofs with what its strings hold taken out: a
        word in a string names no function and no card (the Oracle's table
        of costs has every card's name in one). Only where every proof
        file's strings are read for certain (`sure`); the text as it is
        otherwise."""
        if self.all_sure is None:
            self.all_sure = all(self.sure(f) for f in self.proofs)
        if not self.all_sure:
            return text
        return QUOTED.sub('""', text.replace("'\"'", "' '").replace("'\\\"'", "' '"))

    def split(self, rel):
        """A proof file as its rows, the functions written at its top, and
        the rest of it. A row is an entry of a table that writes one
        harness for each (`name: ...;` in a macro of the proofs that does,
        as `scripts/kani-bounded.py` finds them), kept with the table's
        name. A function at the top is one whose `fn` starts a line, with
        the attributes straight above it, down to the `}` that starts a
        line; one that is not read so stays in the rest. The rest is the
        file with those taken out, and the `mod` lines, the `use` lines
        that only bring a card's type in, and the opening and closing of
        each table that holds nothing but rows."""
        if rel in self.split_:
            return self.split_[rel]
        raw = self.read(rel)
        # With comments blanked in place, so that a bracket in one does not
        # end a table and what is found is where it is in the file.
        t = re.sub(r'//[^\n]*', lambda m: ' ' * len(m.group(0)), raw)
        spans, rows = [], {}
        for name in sorted(self.tables):
            for m in re.finditer(r'(?<!macro_rules! )\b' + name + r'!\s*[{(]', t):
                last = self.kb.block(t, m.end() - 1)
                starts = [(m.end() - 1 + e.start(), e.group(1)) for e in re.finditer(r'(?m)^\s{4}(\w+):', t[m.end() - 1:last])]
                for (at, row), until in zip(starts, [a for a, _ in starts[1:]] + [last]):
                    spans.append((at, until))
                    rows[row] = rows.get(row, '') + f'{name}! ' + self.code(rel, raw[at:until])
                if starts and not t[m.end():starts[0][0]].strip() and (m.start() == 0 or t[m.start() - 1] == '\n'):
                    end = last + 1 + (t[last + 1:last + 2] == ';')
                    spans.append((m.start(), end + (t[end:end + 1] == '\n')))
        rest, at = [], 0
        for a, b in sorted(spans, key=lambda span: (span[0], -span[1])):
            if a >= at:
                rest.append(raw[at:a])
                at = b
        rest.append(raw[at:])
        text = MOD.sub('', ''.join(rest))
        text = CARD_USE.sub(lambda m: m.group(0) if ' as ' in m.group(0) else '', text)
        items, other, held, inside = {}, [], [], None

        def close():
            items[inside[0]] = items.get(inside[0], '') + self.code(rel, '\n'.join(inside[1]))

        for line in text.split('\n'):
            if inside:
                if line[:1] in ('', ' ', '\t') or line.startswith(('}', ')', '{', 'where')):
                    inside[1].append(line)
                    if line.startswith('}'):
                        close()
                        inside = None
                    continue
                # Not the end this looks for: what was read is the
                # function's, and the line is read as the top's.
                close()
                inside = None
            m = FN.match(line)
            if m:
                inside, held = (m.group(1), held + [line]), []
                if line.count('{') and line.count('{') == line.count('}') and line.rstrip().endswith('}'):
                    close()
                    inside = None
            elif line.startswith(('#[', '//')):
                held.append(line)
            else:
                other += held + [line]
                held = []
        if inside:
            close()
        self.split_[rel] = rows, items, self.code(rel, '\n'.join(other + held))
        return self.split_[rel]

    def cards_named(self, text):
        """The card files a text names: by a card's type, or by a path
        through its module. A `use` line that brings a card's type in names
        nothing by itself (what uses the type does), unless it gives it
        another name."""
        text = re.sub(r'\buse\s+crate::cards::[^;]*;', lambda m: m.group(0) if ' as ' in m.group(0) else ' ', text)
        if EVERY_CARD in text:
            return set(self.cards)
        found = set()
        for by_type, by_module in self.card_named.findall(text):
            found |= self.card_types.get(by_type, set()) | self.card_modules.get(by_module, set())
        return found

    def cards_reached(self, files):
        """Those card files, and every card file they in turn name."""
        found, todo = set(), list(files)
        while todo:
            f = todo.pop()
            if f in found:
                continue
            found.add(f)
            if f not in self.card_reach:
                self.card_reach[f] = self.cards_named(self.read(f)) - {f}
            todo.extend(self.card_reach[f] - found)
        return found

    def file_of(self, harness):
        """The file a harness is written in: that of the longest part of
        its path that is a module with a file."""
        module = self.longest(tuple(harness.split('::'))[:-1])
        return self.by_module[module] if module else None

    def setting(self, rel):
        """What a harness of the file `rel` may be built from, the engine
        and its own text apart: the proof files, their functions by name
        with the functions each names, and what counts for every harness
        (the rest of each file, as one hash, the functions that names and
        the cards it names)."""
        if rel in self.settings:
            return self.settings[rel]
        files, items, rest, outside = self.files(rel), {}, hashlib.sha256(), []
        for f in sorted(files):
            _, its, other = self.split(f)
            for name, text in its.items():
                items[name] = items.get(name, '') + text
            rest.update(f'{f} {self.said(other)}\n'.encode())
            outside.append(other)
        found = {'files': files, 'items': items, 'rest': rest.hexdigest(),
                 'names': {name: set(WORD.findall(self.unquoted(text))) & items.keys() for name, text in items.items()},
                 'said': {name: self.said(text) for name, text in items.items()},
                 'cards': {}, 'rest_cards': self.cards_named(self.unquoted('\n'.join(outside)))}
        found['base'] = self.functions(found, set(WORD.findall(self.unquoted('\n'.join(outside)))) & items.keys())
        self.settings[rel] = found
        return found

    @staticmethod
    def functions(setting, names):
        """Those functions and every function they in turn name."""
        found, todo = set(), list(names)
        while todo:
            name = todo.pop()
            if name not in found:
                found.add(name)
                todo.extend(setting['names'][name] - found)
        return found

    def parts(self, harness):
        """What the harness is built from, the engine apart: its own text,
        the proof files around it, the functions of those it reaches, and
        the card files."""
        rel = self.file_of(harness)
        if rel is None:
            return None
        setting = self.setting(rel)
        rows, items, _ = self.split(rel)
        path = harness.split('::')[len(self.proofs[rel]):]
        if path[0] in rows:
            own = rows[path[0]]
            reached = self.functions(setting, set(WORD.findall(self.unquoted(own))) & setting['items'].keys()) | setting['base']
        elif len(path) == 1 and path[0] in items:
            own = ''
            reached = self.functions(setting, {path[0]}) | setting['base']
        else:
            own = self.code(rel, self.read(rel))
            reached = set(setting['items'])
        cards = self.cards_named(self.unquoted(own)) | setting['rest_cards']
        for name in reached:
            if name not in setting['cards']:
                setting['cards'][name] = self.cards_named(self.unquoted(setting['items'][name]))
            cards |= setting['cards'][name]
        return own, setting['files'], reached, self.cards_reached(cards)

    def of(self, harness):
        """The harness's fingerprint: twelve hex digits, or `-` for a name
        that is in no module of the proofs."""
        parts = self.parts(harness)
        if parts is None:
            return '-'
        own, _, reached, cards = parts
        setting = self.setting(self.file_of(harness))
        functions = self.said(''.join(f'{name} {setting["said"][name]}\n' for name in sorted(reached)))
        return self.said(f'{self.engine}\n{self.said(own)}\n{setting["rest"]}\n{functions}\n{self.digest(cards)}\n')[:12]


def recorded(path=f'{ROOT}/scripts/kani/times.txt'):
    """The fingerprint recorded beside each harness's last result (`-`
    for a result recorded before there were fingerprints)."""
    on = {}
    for line in open(path, errors='replace'):
        p = line.split()
        if len(p) > 2 and not line.startswith('#'):
            on[p[2]] = p[3][len('on:'):] if len(p) > 3 and p[3].startswith('on:') else '-'
    return on


def current(base=ROOT):
    """The harnesses whose recorded result is of the sources as they
    stand."""
    sources = Sources(base)
    return {h for h, was in recorded().items() if was != '-' and was == sources.of(h)}


def main():
    args = [a for a in sys.argv[1:] if a != '--files']
    sources = Sources()
    if not args:
        every = sources.kb.list_harnesses(f'{ROOT}/mtg-engine/src')
        prints = {sources.of(h) for h in every}
        now = current()
        print(f'{len(every)} harnesses, {len(prints)} fingerprints; {len(now)} recorded results are of the sources as they stand')
        return
    for h in args:
        if '--files' in sys.argv:
            print(h)
            parts = sources.parts(h)
            if parts:
                print(''.join(f'    {f}\n' for f in sorted(parts[1])) + '    reaching: ' + ' '.join(sorted(parts[2])))
                print(''.join(f'    {f}\n' for f in sorted(parts[3])), end='')
        else:
            print(sources.of(h), h)


if __name__ == '__main__':
    main()
