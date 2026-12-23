#!/usr/bin/env python3
"""kani-printed-rows.py [--check]: write, from the Oracle's text, the
four files of `mtg-engine/src/proofs/through_the_stack/` no hand writes.

`oracle.rs` is the mana cost and the flashback cost the Oracle prints for
each card of the pool: what a proof gives a caster to cast a card with
(`a_spell`), so that the cost the engine asks is held against the printed
one and not against the engine's own data for the card.

`printed.rs` is, for each permanent card that is cast with no target (a
creature, an artifact, an enchantment that is no Aura, a planeswalker),
the rows of what casting it through the engine comes to: for exactly its
printed cost, by each player in their own main phase, it is on the
battlefield as its printed text says (`enters_as_printed` in
`through_the_stack.rs`); for one mana less it is not cast; and in the
other player's turn, or in its caster's upkeep, it is cast if it has
flash and not otherwise (`is_cast_only_at_its_time`).

And for each land card whose text has nothing happen as it enters: played
by each player in their own main phase it is on the battlefield as its
type line says, and its owner's land play for the turn is spent
(`is_played_as_printed`); and it is not played a second time in a turn,
in the other player's turn, or in its owner's upkeep (`is_not_played`).

And for each Aura whose text has nothing happen as it enters: cast by
each player at a creature, or at a player, of the other's, as its first
line says it enchants, it is on the battlefield as printed and attached
to what it was cast at, the creature with the power and toughness and the
keywords the Aura's text gives it where that text is "Enchanted creature
gets +A/+B", "has" a keyword, or both (`enters_attached`); cast a mana
short, or at another time than its caster's main phase, it is refused;
and so is it cast at what it does not enchant (`is_not_cast_to_enchant`).

And for each Equipment with "Equip" and a cost of mana: its equip ability
activated as the engine offers it, at a creature of its controller's, for
the Oracle's equip cost, and resolved, it is attached to that creature,
which has what the Equipment's text gives it as an Aura's rows read it;
and the ability is not activated at the other player's creature, for a
mana less, in the other player's turn or in its controller's upkeep
(`equips`).

And for each permanent whose text has one mana ability and that
"{T}: Add" so much mana of given types (a basic land's is in its reminder
text, its type line giving it): tapped for it by the action the engine
offers, in its controller's main phase and in the other player's turn,
it is tapped and the pool has that mana; and it is not tapped for mana
once tapped, nor, a creature, in the turn it arrives (`taps_for`).

And for each double-faced card whose front transforms it "At the
beginning of each upkeep, if no spells were cast last turn" and whose
back transforms it "if a player cast two or more spells last turn" (the
Werewolves): on the battlefield at the end of a turn with so many spells
cast in it, the turn ended through the engine's own steps, it has
transformed at the next upkeep or has not, as its text says, and has the
characteristics the Oracle prints for the face it is then on
(`transforms_at_an_upkeep`).

`short.rs` is, for each card with rows written by hand in
`through_the_stack.rs` (the instants and sorceries), that card cast for
one mana less than the Oracle's cost for it, and cast with flashback for
one less than its flashback cost: the engine refuses the cast and nothing
is done. A row here is a row there over again, the first of the card's
that casts it and has it resolve (and the first that does so with
flashback), under `one_mana_short!`: the same board and the same cast,
the caster a mana short. Rows that are of a refusal already, of a spell
that does nothing, or of a cast that names no target (which the engine
answers with a question before it asks for the mana) are not such rows.

`times.rs` is the same cards cast at two other times than their
caster's own main phase: the other player's first main phase, and their
own upkeep, the stack empty in each. A card the Oracle's type line has an
instant is the row over again at that time, every assertion of it
(`an_instant_at!`); one it has a sorcery is refused and nothing is done
(`a_sorcery_at!`), and so is one flashed back, which is cast when the card
could be (CR 702.34a). Left out, and said so at the foot of the file: a
card whose first row is already of a cast in the other player's turn (a
spell that counters one, cast in response; Rebuke, cast at an attacker).

What a row holds a card against is the Oracle's text for it
(`data/oracle_cache.json`, from Scryfall, which `scripts/oracle_lookup.py`
keeps), and nothing of the engine's own data for the card: its mana cost,
whether its type line has it legendary, the card types and subtypes of
that line, a creature's power and toughness, a planeswalker's loyalty, and
the keyword abilities it has. A card's own keywords are the ones on a line
of nothing but keywords ("Flying", "First strike, lifelink"), their
reminder text aside: a keyword it has only while something holds, or gives
to something else, is in a sentence and not on such a line, and Scryfall's
list of the keywords a card mentions has those too.

A card is left out, and said so at the foot of the file, when:
- the Oracle cache has no card of its name;
- its text has something happen as it enters (the word "enters"), or may
  have it enter as something else ("have this creature enter as a
  copy"): what the game looks like once it has resolved is then that
  ability's proof to say (Evil Twin's is the family `evil_twin` of
  `through_the_stack.rs`, with its own rows of a mana short and of
  another time, and none is written of it here);
- it has an additional cost other than "exile [so many] creature cards
  from your graveyard" (a card with that one is cast by
  `enters_having_exiled`, which names the cards);
- its cost has a symbol the proofs' mana does not know (X, hybrid), or it
  has none;
- its power or toughness is not a number (a creature printed */* has a
  frame without them, and its rows of not being cast, as a card whose
  text has something happen as it enters has);
- it is an Aura whose first line is not "Enchant creature" or "Enchant
  player". (An instant or a sorcery is no permanent, and is not a card
  these rows are of.)

With --check, exits 1 if the file is not what this would write: the rows
are the Oracle's, and are not edited by hand.
"""
import glob, json, os, re, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CARDS = f'{ROOT}/mtg-engine/src/cards'
OUT = f'{ROOT}/mtg-engine/src/proofs/through_the_stack/printed.rs'
COSTS = f'{ROOT}/mtg-engine/src/proofs/through_the_stack/oracle.rs'
SHORT = f'{ROOT}/mtg-engine/src/proofs/through_the_stack/short.rs'
TIMES = f'{ROOT}/mtg-engine/src/proofs/through_the_stack/times.rs'
COLOURS = f'{ROOT}/mtg-engine/src/proofs/through_the_stack/colours.rs'
# The families whose rows are of a cast in the other player's turn as written.
ALREADY_AT_ANOTHER_TIME = {'counterspell': 'cast in response to the other player\'s spell, in their turn',
                           'dissipate': 'cast in response to the other player\'s spell, in their turn',
                           'frightful_delusion': 'cast in response to the other player\'s spell, in their turn',
                           'lost_in_the_mist': 'cast in response to the other player\'s spell, in their turn',
                           'rebuke': 'cast at an attacking creature, in the declare attackers step of the other player\'s turn'}
BY_HAND = f'{ROOT}/mtg-engine/src/proofs/through_the_stack.rs'
# The permanent cards with a family by hand, which has its own rows of the
# card cast a mana short and at another time: no row is written of them here.
WITH_A_FAMILY_OF_ITS_OWN = {'evil_twin'}
# The rows by hand that are not of a card cast and resolved as its text says.
NOT_A_CAST = re.compile(r'is_not_cast|does_nothing|in_the_game_loop|at_no_creature')
COLORS = {'W': 'White', 'U': 'Blue', 'B': 'Black', 'R': 'Red', 'G': 'Green'}
# The engine's keywords (`types::Keyword`), by the words a card prints.
KEYWORDS = {'flying': 'Flying', 'first strike': 'FirstStrike', 'double strike': 'DoubleStrike', 'trample': 'Trample',
            'deathtouch': 'Deathtouch', 'lifelink': 'Lifelink', 'vigilance': 'Vigilance', 'flash': 'Flash', 'reach': 'Reach',
            'haste': 'Haste', 'defender': 'Defender', 'hexproof': 'Hexproof', 'intimidate': 'Intimidate', 'menace': 'Menace',
            'indestructible': 'Indestructible'}
TYPES = ('Land', 'Creature', 'Instant', 'Sorcery', 'Enchantment', 'Artifact', 'Planeswalker')


def pool():
    """Each card of the engine's pool: its module, the path of its type,
    the name its data gives it, and whether the engine has it a creature
    (asked only of a card the Oracle cache does not have)."""
    for f in sorted(glob.glob(f'{CARDS}/*.rs') + glob.glob(f'{CARDS}/isd/*.rs')):
        module = os.path.basename(f)[:-3]
        if module in ('mod', 'helpers'):
            continue
        src = open(f).read()
        struct = re.search(r'^pub struct (\w+)\s*;', src, re.M)
        name = re.search(r'name:\s*"([^"]+)"', src)
        if struct and name:
            sub = 'isd::' if '/isd/' in f else ''
            yield module, f'crate::cards::{sub}{module}::{struct.group(1)}', name.group(1), 'CardType::Creature' in src


def own_keywords(text, beside_protection=True):
    """The engine's keywords among those on lines of nothing but keywords.
    Without `beside_protection`, a line that has protection from something
    on it too is not read: for whoever asks whether the line is read
    whole."""
    found = []
    for line in text.split('\n'):
        parts = [p.strip().lower() for p in re.split(r'[,;]', re.sub(r'\([^)]*\)', '', line))]
        parts = [p for p in parts if p]
        # A keyword line may hold keywords the engine has no `Keyword` for
        # (transform's reminder): only a line every part of which is one
        # of the engine's is read here. Protection is the one such keyword
        # that shares a line with the engine's ("Defender, protection
        # from Zombies"; "Protection from Vampires, from Werewolves, and
        # from Zombies"): the engine keeps it apart from its keywords, and
        # the line's other parts are read.
        protection = lambda p: re.fullmatch(r'(and )?(protection )?from [a-z -]+', p)
        if parts and all(p in KEYWORDS or (beside_protection and protection(p)) for p in parts):
            found += [KEYWORDS[p] for p in parts if p in KEYWORDS]
    return found


def exiles_to_cast(card):
    """How many creature cards "As an additional cost to cast this spell,
    exile ... from your graveyard" asks for; None of a card with no such
    line."""
    m = re.search(r'^As an additional cost to cast this spell, exile (a|two|three) creature cards? from your graveyard\.',
                  card.get('oracle_text') or '', re.M)
    return m and {'a': 1, 'two': 2, 'three': 3}[m.group(1)]


def symbols(cost):
    """A printed cost's symbols as Rust, or the symbol that has none."""
    out = []
    for sym in re.findall(r'\{([^}]*)\}', cost or ''):
        if sym.isdigit():
            out.append(f'ManaSymbol::Generic({sym})')
        elif sym in COLORS:
            out.append(f'ManaSymbol::Colored(Color::{COLORS[sym]})')
        elif sym == 'X':
            out.append('ManaSymbol::X')
        else:
            return None, sym
    return out, None


# One part of an activated ability's cost: mana and tap symbols, or an
# action that is a cost. And a whole cost before its colon, at the start of
# a line (an ability word before it or not) or in the quotation marks of an
# ability the card gives another permanent.
COST_PART = r'(?:(?:\{[^}]*\})+|(?:Sacrifice|Discard|Exile|Mill|Remove|Tap|Pay) [^,:"]*)'
ABILITY_COST = re.compile(r'^(?:[A-Z][a-z]+ — )?(' + COST_PART + r'(?:, ' + COST_PART + r')*): ')
GRANTED_COST = re.compile(r'"(' + COST_PART + r'(?:, ' + COST_PART + r')*): ')


def ability_costs(text):
    """The mana in the cost of each activated ability a face prints, in
    the order it prints them: each as the cost's mana symbols. A loyalty
    ability has no such cost and is not among them."""
    found = []
    for line in (text or '').split('\n'):
        m = ABILITY_COST.match(line) or GRANTED_COST.search(line)
        if m:
            found.append(''.join(sym for sym in re.findall(r'\{[^}]*\}', m.group(1)) if sym not in ('{T}', '{Q}')))
    return found


def costs():
    """`oracle.rs`: each pool card's printed cost and flashback cost, and
    the mana in the cost of each of its activated abilities."""
    oracle = json.load(open(f'{ROOT}/data/oracle_cache.json'))['cards']
    cast, flashback, activated = [], [], []
    for module, _, name, _ in pool():
        card = oracle.get(name)
        if card is None:
            sys.exit(f'{module}: the Oracle cache has no card named {name!r}; scripts/oracle_lookup.py fetch it')
        for face in (card, card.get('back_face')):
            for n, mana in enumerate(ability_costs(face.get('oracle_text')) if face else []):
                syms, odd = symbols(mana)
                if syms is None:
                    sys.exit(f'{module}: an activated ability\'s cost has {{{odd}}}, which the proofs have no mana symbol for')
                activated.append(f'        ({json.dumps(face["name"])}, {n}) => &[{", ".join(syms)}],')
        syms, odd = symbols(card.get('mana_cost'))
        if syms is None:
            sys.exit(f'{module}: its cost has {{{odd}}}, which the proofs have no mana symbol for')
        cast.append(f'        {json.dumps(name)} => &[{", ".join(syms)}],')
        for line in (card.get('oracle_text') or '').split('\n'):
            m = re.match(r'Flashback ((?:\{[^}]*\})+)(?: \(|$)', line)
            if m:
                syms, odd = symbols(m.group(1))
                if syms is None:
                    sys.exit(f'{module}: its flashback cost has {{{odd}}}')
                flashback.append(f'        {json.dumps(name)} => &[{", ".join(syms)}],')
            elif line.startswith('Flashback'):
                sys.exit(f'{module}: a flashback cost that is not only mana: {line[:60]}')
    # Each permanent's frame, and each back face's by the face's own name.
    frames = []
    for module, _, name, _ in pool():
        card = oracle[name]
        row, _ = printed(card, of_a_row=False)
        if row:
            frames.append(f'        {json.dumps(name)} => {row},')
        if card.get('back_face'):
            row, _ = printed(card, card['back_face'])
            if row:
                frames.append(f'        {json.dumps(card["back_face"]["name"])} => {row},')
    return '\n'.join([
        '//! Written by `scripts/kani-printed-rows.py` from the Oracle\'s text',
        '//! (`data/oracle_cache.json`); not to be edited by hand. The mana cost',
        '//! and the flashback cost the Oracle prints for each card of the pool,',
        '//! by the card\'s name: what a proof gives a caster to cast it with.',
        '//! The mana in the cost of each activated ability it prints: what a',
        '//! proof gives a player to activate it with.',
        '//! And what the Oracle prints on the frame of each permanent card, and',
        '//! of each back face, by its name: what a proof holds the permanent to.', '',
        'use super::Printed;',
        'use crate::types::{CardType, Color, Keyword, ManaSymbol};', '',
        '/// The frame of the permanent card, or of the back face, of this name:',
        '/// its cost, its type line, its power and toughness or its loyalty, and',
        '/// the keywords on lines of their own. A creature printed */* has no',
        '/// power or toughness in its frame: the rows of what its text counts',
        '/// say what they are. A card whose cost has {X} has no frame here.',
        'pub(super) fn printed(name: &str) -> Printed {',
        '    match name {'] + frames + [
        '        _ => panic!("the Oracle\'s frames have no permanent of this name"),',
        '    }', '}', '',
        '/// The mana cost printed on the card of this name; none for a card with',
        '/// no mana cost (a land).',
        'pub(super) fn cost(name: &str) -> &\'static [ManaSymbol] {',
        '    match name {'] + cast + [
        '        _ => panic!("the Oracle\'s costs have no card of this name"),',
        '    }', '}', '',
        '/// The flashback cost printed on the card of this name.',
        'pub(super) fn flashback_cost(name: &str) -> &\'static [ManaSymbol] {',
        '    match name {'] + flashback + [
        '        _ => panic!("the Oracle prints no flashback cost for a card of this name"),',
        '    }', '}', '',
        '/// The mana in the cost of an activated ability of the card, or of the',
        '/// back face, of this name: its `n`th, counting from none, in the order',
        '/// the Oracle prints them, an ability printed in quotation marks for',
        '/// another permanent to have among them. None for a cost with no mana',
        '/// in it ("{T}", "Sacrifice this creature").',
        'pub(super) fn ability_cost(name: &str, n: usize) -> &\'static [ManaSymbol] {',
        '    match (name, n) {'] + activated + [
        '        _ => panic!("the Oracle prints no such activated ability for a card of this name"),',
        '    }', '}', '']) + '\n'


MANA = {'W': 'White', 'U': 'Blue', 'B': 'Black', 'R': 'Red', 'G': 'Green', 'C': 'Colorless'}


def mana_reads(card):
    """The one mana ability of a card whose text has one, and that
    "{T}: Add" given mana: its line, and the mana as (type, amount) pairs.
    None for a card with none such, or with another line that adds mana."""
    lines = [l.strip() for l in (card.get('oracle_text') or '').split('\n') if l.strip()]
    adds = [l for l in lines if re.search(r'\bAdd\b', l) and ':' in l]
    if len(adds) != 1:
        return None
    m = re.fullmatch(r'\(?\{T\}: Add ((?:\{[WUBRGC]\})+)\.\)?', adds[0])
    if not m:
        return None
    made = {}
    for sym in re.findall(r'\{(.)\}', m.group(1)):
        made[MANA[sym]] = made.get(MANA[sym], 0) + 1
    return adds[0], sorted(made.items())


def equipment_reads(card):
    """What an Equipment's text says, as far as these rows read it: its
    equip cost as Rust (None if its equip is not "Equip" and a cost of
    mana), the line that is, and of the rest what `aura_reads` reads of
    an Aura's, with whether every line of it was read (a line of what the
    creature has "as long as" it is a Human aside: the rows' creature is
    none)."""
    lines = [l.strip() for l in (card.get('oracle_text') or '').split('\n') if l.strip()]
    equip = next((l for l in lines if re.match(r'Equip ((?:\{[^}]*\})+)(?: \(|$)', l)), None)
    cost = symbols(re.match(r'Equip ((?:\{[^}]*\})+)', equip).group(1))[0] if equip else None
    rest = [l for l in lines if not re.match(r'Equip(?!ped)', l)]
    human = [l for l in rest if re.match(r'As long as equipped creature is a Human\b', l)]
    _, gets, has, whole = aura_reads({'oracle_text': '\n'.join(['Enchant creature'] + [l for l in rest if l not in human])}, 'Equipped creature')
    return cost, equip, gets, has, whole[1:], len(whole) - 1 == len(rest) - len(human)


def aura_reads(card, creature='Enchanted creature'):
    """What an Aura's text says, as far as these rows read it: what it
    enchants (`creature` or `player`, from its first line, or None), the
    power and toughness it gives the creature (none if no line speaks of
    any, and None if a line gives some that is not read outright: it
    depends on something), the engine's keywords it gives it, and the
    lines read whole: the first, and each that is "Enchanted creature
    gets +A/+B", "has" a keyword, or both, and no more."""
    lines = [l.strip() for l in (card.get('oracle_text') or '').split('\n') if l.strip()]
    enchants = {'Enchant creature': 'creature', 'Enchant player': 'player'}.get(lines[0] if lines else '')
    gets, has, whole = (0, 0), [], lines[:1] if enchants else []
    for line in lines[1:]:
        bare = re.sub(r'\s*\([^)]*\)\s*$', '', line).replace('\u2212', '-').replace(creature, 'Enchanted creature')
        m = re.match(r'Enchanted creature gets ([+-]\d+)/([+-]\d+)(?: and has ([a-z ]+))?\.$', bare)
        k = re.match(r'Enchanted creature has ([a-z ]+)\.$', bare)
        if m and (m.group(3) is None or m.group(3) in KEYWORDS):
            gets = (int(m.group(1)), int(m.group(2)))
            has += [KEYWORDS[m.group(3)]] if m.group(3) else []
            whole.append(line)
        elif k and k.group(1) in KEYWORDS:
            has.append(KEYWORDS[k.group(1)])
            whole.append(line)
        else:
            # A line with more in it than these rows read: the power and
            # toughness it gives outright are still what the creature has.
            m = re.match(r'Enchanted creature gets ([+-]\d+)/([+-]\d+) and ', bare)
            if m:
                gets = (int(m.group(1)), int(m.group(2)))
            elif re.search(r'\bgets?\b', bare):
                gets = None
    return enchants, gets, has, whole


DAY = r'At the beginning of each upkeep, if no spells were cast last turn, transform (this creature|[A-Z][^.]*)\.'
NIGHT = r'At the beginning of each upkeep, if a player cast two or more spells last turn, transform (this creature|[A-Z][^.]*)\.'


def werewolf_reads(card):
    """The two lines of a card whose faces transform it at an upkeep by
    the spells cast the turn before, its front's and its back's, or None."""
    back = card.get('back_face')
    if not back:
        return None
    day = [l.strip() for l in (card.get('oracle_text') or '').split('\n') if re.fullmatch(DAY, l.strip())]
    night = [l.strip() for l in (back.get('oracle_text') or '').split('\n') if re.fullmatch(NIGHT, l.strip())]
    return (day[0], night[0]) if len(day) == 1 and len(night) == 1 else None


AS_IT_ENTERS = 'its text has something happen as it enters'
STAR = 'its power and toughness are */*'


def printed(card, face=None, of_a_row=True):
    """`card`'s row data as Rust, or why it has no row; with `face`, that
    face's, whatever the card's text has happen as it enters. Without
    `of_a_row`, what the card prints whether or not a row is written from
    it: its frame, for the table of them."""
    if face is not None:
        return printed({**face, 'is_a_back_face': True, 'mana_cost': '{0}', 'type_line': face['type_line'], 'oracle_text': re.sub(r'\benters\b', 'ENTERS', face.get('oracle_text') or '')})
    front = (card.get('type_line') or '').split('//')[0]
    types, _, subtypes = front.partition('—')
    creature, land = 'Creature' in types.split(), 'Land' in types.split()
    if not {'Creature', 'Artifact', 'Enchantment', 'Planeswalker', 'Land'} & set(types.split()):
        return None, None
    text = card.get('oracle_text') or ''
    if of_a_row:
        if 'Aura' in subtypes.split() and aura_reads(card)[0] is None:
            return None, 'it is an Aura, and its first line is not "Enchant creature" or "Enchant player"'
        if re.search(r'\benters\b', text):
            return None, AS_IT_ENTERS
        if re.search(r'\bhave this \w+ enter\b', text):
            return None, 'its text may have it enter as something else (its rows are a family by hand)'
        if 'additional cost' in text and not exiles_to_cast(card):
            return None, 'it has an additional cost these rows do not pay'
    cost, odd = symbols(card.get('mana_cost'))
    if cost is None or 'ManaSymbol::X' in cost:
        return None, f'its cost has {{{odd or "X"}}}'
    if bool(cost) == land:
        return None, 'it is a land with a mana cost' if land else 'it has no mana cost'
    power, toughness, loyalty = 'None', 'None', 'None'
    if creature:
        power, toughness = str(card.get('power')), str(card.get('toughness'))
        if power == toughness == '*':
            # What its text counts is no number to print. Its frame has
            # neither, and its rows of entering are by hand: they say
            # what is counted.
            if of_a_row:
                return None, STAR
            power, toughness = 'None', 'None'
        elif not re.fullmatch(r'-?\d+', power) or not re.fullmatch(r'-?\d+', toughness):
            return None, f'its power and toughness are {power}/{toughness}'
        else:
            power, toughness = f'Some({power})', f'Some({toughness})'
    elif card.get('power') is not None:
        return None, 'it has a power and is no creature'
    if 'Planeswalker' in types.split():
        # A back face may print no loyalty: Garruk, the Veil-Cursed has the
        # counters Garruk Relentless had.
        if card.get('loyalty') is None and card.get('is_a_back_face'):
            loyalty = 'None'
        elif not re.fullmatch(r'\d+', str(card.get('loyalty'))):
            return None, f'its loyalty is {card.get("loyalty")}'
        else:
            loyalty = f'Some({card["loyalty"]})'
    keywords = own_keywords(text)
    # A keyword the face gives every creature of a kind its controller
    # has, itself being of that kind ("Werewolves you control have
    # menace", on a Werewolf): it has it.
    for line in text.split('\n'):
        m = re.match(r'([A-Z][a-z]+) you control have ([a-z ]+)\.', line)
        kind = m and {'Werewolves': 'Werewolf'}.get(m.group(1), m.group(1).rstrip('s'))
        if m and kind in subtypes.split() and m.group(2) in KEYWORDS:
            keywords.append(KEYWORDS[m.group(2)])
    unknown = set(types.split()) - set(TYPES) - {'Legendary', 'Basic'}
    if unknown:
        return None, f'its type line has {" ".join(sorted(unknown))}'
    # What its text gives the card itself on the boards of these rows:
    # power and toughness for each creature of the other player's, and a
    # keyword as long as it has one it prints.
    each = re.search(r'^This creature gets \+(\d+)/\+(\d+) for each creature your opponents control\.', text, re.M)
    with_its_own = [KEYWORDS[m.group(1)] for m in re.finditer(r'^This creature has ([a-z ]+) as long as it has ([a-z ]+)\.', text, re.M)
                    if m.group(1) in KEYWORDS and KEYWORDS.get(m.group(2)) in keywords]
    return ('Printed { cost: &[%s], basic: %s, legendary: %s, types: &[%s], subtypes: &[%s], power: %s, toughness: %s, loyalty: %s, keywords: &[%s], '
            'for_each_opposing_creature: (%s, %s), with_its_own: &[%s] }' % (
        ', '.join(cost), 'true' if 'Basic' in types.split() else 'false', 'true' if 'Legendary' in types.split() else 'false',
        ', '.join(f'CardType::{t}' for t in TYPES if t in types.split()),
        ', '.join(json.dumps(s) for s in subtypes.split()), power, toughness, loyalty,
        ', '.join(f'Keyword::{k}' for k in keywords), each.group(1) if each else 0, each.group(2) if each else 0,
        ', '.join(f'Keyword::{k}' for k in with_its_own))), None


def render():
    oracle = json.load(open(f'{ROOT}/data/oracle_cache.json'))['cards']
    rows, left, lands, auras, whole, refused = [], [], 0, 0, 0, 0
    # An Aura's rows cast a mana short and at another time are its own
    # row over again under the macros that make a cast one to be refused.
    short, at_time = [], {1: [], 2: []}
    equips, unequipped, taps, wolves = [], [], [], []
    for module, path, name, creature in pool():
        card = oracle.get(name)
        if card is None:
            if creature:
                left.append((module, 'the Oracle cache has no card of its name'))
            continue
        # What a permanent taps for is its own rows, whatever else its
        # text has happen.
        tap = mana_reads(card)
        if tap:
            made = ', '.join(f'(ManaType::{t}, {n})' for t, n in tap[1])
            hows = [('taps_for_its_mana', 'ForItsMana'), ('taps_for_its_mana_in_the_other_players_turn', 'ForItsManaInTheOtherPlayersTurn'),
                    ('does_not_tap_for_mana_when_tapped', 'NotWhenTapped')]
            if 'Creature' in card['type_line'].split('—')[0].split():
                hows.append(('does_not_tap_for_mana_the_turn_it_arrives', 'NotTheTurnItArrives'))
            for row, how in hows:
                taps.append(f'    {module}_{row}: taps_for((Box::new({path}), &[{made}], Tap::{how}));')
        if werewolf_reads(card):
            faces = [printed(card, {**card, 'back_face': None}), printed(card, card['back_face'])]
            if faces[0][0] is None or faces[1][0] is None:
                sys.exit(f'{module}: a face these rows cannot read: {faces[0][1] or faces[1][1]}')
            front, back = faces[0][0], faces[1][0]
            call = lambda whose, on_back, spells, turns, after: f'transforms_at_an_upkeep((Box::new({path}), {whose}, {on_back}, {spells}, {turns}, {after}))'
            wolves.append(f'    {module}_transforms_at_an_upkeep_after_a_turn_with_no_spell: {call(0, "false", "(0, 0)", "true", back)};')
            wolves.append(f'    {module}_transforms_at_the_other_players_upkeep_too: {call(1, "false", "(0, 0)", "true", back)};')
            wolves.append(f'    {module}_does_not_transform_after_a_turn_with_a_spell: {call(0, "false", "(0, 1)", "false", front)};')
            wolves.append(f'    {module}_transforms_back_after_a_turn_with_two_spells_by_one_player: {call(0, "true", "(0, 2)", "true", front)};')
            wolves.append(f'    {module}_does_not_transform_back_after_a_turn_with_one_spell: {call(0, "true", "(1, 0)", "false", back)};')
            wolves.append(f'    {module}_does_not_transform_back_after_a_turn_with_a_spell_by_each_player: {call(0, "true", "(1, 1)", "false", back)};')
        data, why = printed(card)
        if data is None:
            # A card with something happening as it enters, or with a
            # power and toughness its text counts, has its rows of
            # entering by hand. When it is not cast or played is nothing
            # of that, and is written here from its frame as any card's.
            frame = printed(card, of_a_row=False)[0] if why in (AS_IT_ENTERS, STAR) else None
            if frame is None or 'Keyword::Flash' in frame:
                if why:
                    left.append((module, why))
                continue
            left.append((module, why + ': only its rows of not being cast or played are here'))
            refused += 1
            if 'CardType::Land' in frame:
                for when, no in (('a_second_time_in_a_turn', 'ASecondThisTurn'), ('in_the_other_players_turn', 'InTheOtherPlayersTurn'), ('in_its_owners_upkeep', 'InItsOwnersUpkeep')):
                    rows.append(f'    {module}_is_not_played_{when}: is_not_played((Box::new({path}), NoLand::{no}));')
            elif '"Aura"' in frame:
                enchants, gets, has, _ = aura_reads(card)
                if enchants is None:
                    sys.exit(f'{module}: an Aura whose first line these rows do not read')
                what = 'Enchants::Player' if enchants == 'player' else 'Enchants::Creature { gets: %s, has: &[%s] }' % (
                    f'Some(({gets[0]}, {gets[1]}))' if gets else 'None', ', '.join(f'Keyword::{k}' for k in has))
                call = f'enters_attached((Box::new({path}), {frame}, FIRST, {what}))'
                rows.append(f'    {module}_is_not_cast_at_what_it_does_not_enchant: is_not_cast_to_enchant((Box::new({path}), {what}));')
                short.append(f'    {module}_is_not_cast_for_one_mana_less: {call};')
                at_time[1].append(f'    {module}_is_not_cast_in_the_other_players_turn: {call};')
                at_time[2].append(f'    {module}_is_not_cast_in_its_casters_upkeep: {call};')
            else:
                rows.append(f'    {module}_is_not_cast_for_one_mana_less: is_not_cast_for_one_mana_less((Box::new({path}), {frame}));')
                for when, at in (('in_the_other_players_turn', 'At::TheOtherPlayersTurn'), ('in_its_casters_upkeep', 'At::ItsCastersUpkeep')):
                    rows.append(f'    {module}_is_not_cast_{when}: is_cast_only_at_its_time((Box::new({path}), {frame}, {at}));')
            continue
        whole += 1
        if 'CardType::Land' in data:
            lands += 1
            for who, by in (('first', 0), ('second', 1)):
                rows.append(f'    {module}_played_by_the_{who}_player_is_there_as_printed: is_played_as_printed((Box::new({path}), {data}, {by}));')
            for when, no in (('a_second_time_in_a_turn', 'ASecondThisTurn'), ('in_the_other_players_turn', 'InTheOtherPlayersTurn'), ('in_its_owners_upkeep', 'InItsOwnersUpkeep')):
                rows.append(f'    {module}_is_not_played_{when}: is_not_played((Box::new({path}), NoLand::{no}));')
            continue
        if '"Equipment"' in data:
            cost, _, gets, has, _, every = equipment_reads(card)
            if cost is None:
                unequipped.append(module)
            else:
                reads = '%s, &[%s], %s' % (f'Some(({gets[0]}, {gets[1]}))' if gets else 'None', ', '.join(f'Keyword::{k}' for k in has), 'true' if every else 'false')
                for row, how in (('is_equipped_to_its_controllers_creature', 'ToItsControllersCreature'),
                                 ('is_not_equipped_to_the_other_players_creature', 'NotToTheOtherPlayersCreature'),
                                 ('is_not_equipped_for_one_mana_less', 'NotForOneManaLess'),
                                 ('is_not_equipped_in_the_other_players_turn', 'NotInTheOtherPlayersTurn'),
                                 ('is_not_equipped_in_its_controllers_upkeep', 'NotInItsControllersUpkeep')):
                    equips.append(f'    {module}_{row}: equips((Box::new({path}), &[{", ".join(cost)}], {reads}, Equip::{how}));')
        if '"Aura"' in data:
            auras += 1
            enchants, gets, has, _ = aura_reads(card)
            what = 'Enchants::Player' if enchants == 'player' else 'Enchants::Creature { gets: %s, has: &[%s] }' % (
                f'Some(({gets[0]}, {gets[1]}))' if gets else 'None', ', '.join(f'Keyword::{k}' for k in has))
            call = f'enters_attached((Box::new({path}), {data}, FIRST, {what}))'
            rows.append(f'    {module}_cast_by_the_first_player_enters_attached_as_printed: {call};')
            rows.append(f'    {module}_cast_by_the_second_player_enters_attached_as_printed: {call.replace(", FIRST, ", ", SECOND, ")};')
            rows.append(f'    {module}_is_not_cast_at_what_it_does_not_enchant: is_not_cast_to_enchant((Box::new({path}), {what}));')
            short.append(f'    {module}_is_not_cast_for_one_mana_less: {call};')
            at_time[1].append(f'    {module}_is_not_cast_in_the_other_players_turn: {call};')
            at_time[2].append(f'    {module}_is_not_cast_in_its_casters_upkeep: {call};')
            continue
        exiles = exiles_to_cast(card)
        if exiles:
            call = lambda how: f'enters_having_exiled((Box::new({path}), {data}, {exiles}, Exiling::{how}))'
            rows.append(f'    {module}_cast_by_the_first_player_enters_as_printed: {call("TheCards(0)")};')
            rows.append(f'    {module}_cast_by_the_second_player_enters_as_printed: {call("TheCards(1)")};')
            rows.append(f'    {module}_is_not_cast_for_one_mana_less: {call("ForOneManaLess")};')
            rows.append(f'    {module}_is_not_cast_in_the_other_players_turn: {call("InTheOtherPlayersTurn")};')
            rows.append(f'    {module}_is_not_cast_in_its_casters_upkeep: {call("InItsCastersUpkeep")};')
            rows.append(f'    {module}_is_not_cast_with_a_creature_card_too_few_to_exile: {call("ACreatureCardTooFew")};')
            rows.append(f'    {module}_is_not_cast_exiling_a_card_that_is_no_creature_card: {call("ACardThatIsNoCreatureCard")};')
            continue
        for who, cast in (('first', 'FIRST'), ('second', 'SECOND')):
            rows.append(f'    {module}_cast_by_the_{who}_player_enters_as_printed: enters_as_printed((Box::new({path}), {data}, {cast}));')
        rows.append(f'    {module}_is_not_cast_for_one_mana_less: is_not_cast_for_one_mana_less((Box::new({path}), {data}));')
        flash = 'Keyword::Flash' in data
        for when, at in (('in_the_other_players_turn', 'At::TheOtherPlayersTurn'), ('in_its_casters_upkeep', 'At::ItsCastersUpkeep')):
            rows.append(f'    {module}_{"is" if flash else "is_not"}_cast_{when}: is_cast_only_at_its_time((Box::new({path}), {data}, {at}));')
    out = ['//! Written by `scripts/kani-printed-rows.py` from the Oracle\'s text',
           '//! (`data/oracle_cache.json`); not to be edited by hand. Each permanent',
           '//! card of the pool that is cast with no target and whose text has',
           '//! nothing happen as it enters, cast by each player for its printed',
           '//! cost, is on the battlefield as printed (`enters_as_printed`); each',
           '//! such land, played (`is_played_as_printed`); and each such Aura, cast',
           '//! at what it enchants (`enters_attached`).', '',
           'use super::*;', 'use crate::types::Color;', '',
           'through_the_stack! {'] + rows + ['}', '',
           '// Each Aura cast for one mana less than its cost, at what it enchants.',
           'one_mana_short! {'] + short + ['}', '',
           '// Each Aura cast in the other player\'s first main phase (1) and in its',
           '// caster\'s own upkeep (2), at what it enchants.',
           'a_sorcery_at! { 1'] + at_time[1] + ['}', '', 'a_sorcery_at! { 2'] + at_time[2] + ['}', '',
           '// Each Equipment with "Equip" and a cost of mana, equipped and not.',
           'through_the_stack! {'] + equips + ['}', '',
           f'// {len(equips)} rows of equipping for {len(equips) // 5} Equipment. With none, their equip being no cost of mana: {", ".join(unequipped) or "none"}.',
           '', '// Each permanent with one mana ability that taps for given mana, tapped for it and not.',
           'through_the_stack! {'] + taps + ['}', '', f'// {len(taps)} rows of tapping for mana.',
           '', '// Each card whose faces transform it at an upkeep by the spells cast the turn before.',
           'through_the_stack! {'] + wolves + ['}', '', f'// {len(wolves)} rows of transforming at an upkeep, for {len(wolves) // 6} cards.']
    count = len(rows) + len(short) + len(at_time[1]) + len(at_time[2])
    out += [f'// {count} rows of being cast or played and not, for {whole} cards, {lands} of them lands and {auras} Auras, and of not being cast or played alone for {refused} more.',
            '// Permanent cards with no row of entering here, and why:']
    out += [f'// - {module}: {why}' for module, why in left]
    return '\n'.join(out) + '\n'


def first_rows():
    """For each card with rows by hand, the first of them that casts it
    from a hand and has it resolve, and the first that does so with
    flashback: each as (the row's name, its family's call)."""
    modules = sorted((module for module, _, _, _ in pool()), key=len, reverse=True)
    first, flashed = {}, {}
    for name, call in re.findall(r'^    ([a-z0-9_]+): ([a-z_]+\(.*\));$', open(BY_HAND).read(), re.M):
        module = next((m for m in modules if name.startswith(m + '_')), None)
        if module is None:
            sys.exit(f'{name}: a row of through_the_stack.rs that is of no card of the pool')
        if module in WITH_A_FAMILY_OF_ITS_OWN:
            continue
        if not NOT_A_CAST.search(name):
            (flashed if 'flashed_back' in name else first).setdefault(module, (name, call))
    for module in flashed:
        if module not in first:
            sys.exit(f'{module}: no row of through_the_stack.rs casts it from a hand and has it resolve')
    return first, flashed


def times():
    """`times.rs`: each card with rows by hand, cast at another time."""
    oracle = json.load(open(f'{ROOT}/data/oracle_cache.json'))['cards']
    names = {module: name for module, _, name, _ in pool()}
    first, flashed = first_rows()
    tables = {(kind, when): [] for kind in ('an_instant_at', 'a_sorcery_at') for when in (1, 2)}
    left = []
    for module in sorted(first):
        if module in ALREADY_AT_ANOTHER_TIME:
            left.append((module, ALREADY_AT_ANOTHER_TIME[module]))
            continue
        types = oracle[names[module]]['type_line'].split('—')[0].split()
        if ('Instant' in types) == ('Sorcery' in types):
            sys.exit(f'{module}: a card with rows by hand that is not an instant or a sorcery, or is both')
        instant = 'Instant' in types
        for when, time in ((1, 'in_the_other_players_turn'), (2, 'in_its_casters_upkeep')):
            table = tables['an_instant_at' if instant else 'a_sorcery_at', when]
            table.append(f'    // {first[module][0]}\n    {module}_{"is" if instant else "is_not"}_cast_{time}: {first[module][1]};')
            if module in flashed:
                table.append(f'    // {flashed[module][0]}\n    {module}_{"is" if instant else "is_not"}_flashed_back_{time}: {flashed[module][1]};')
    out = ['//! Written by `scripts/kani-printed-rows.py` from the rows of',
           '//! `through_the_stack.rs` and the Oracle\'s type lines; not to be edited',
           '//! by hand. Each card with rows there, cast in the other player\'s first',
           '//! main phase (1) and in its caster\'s own upkeep (2): an instant is the',
           '//! row named above it over again at that time, and a sorcery is refused',
           '//! and nothing is done.', '', 'use super::*;']
    for (kind, when), rows in tables.items():
        out += ['', f'{kind}! {{ {when}'] + rows + ['}']
    count = sum(len(rows) for rows in tables.values())
    out += ['', f'// {count} rows for {len(first) - len(left)} cards. Cards with rows by hand and none here, and why:']
    out += [f'// - {module}: {why}' for module, why in left]
    return '\n'.join(out) + '\n'


def short():
    """`short.rs`: each card with rows by hand, cast a mana short."""
    first, flashed = first_rows()
    rows = []
    for module in sorted(first):
        rows.append(f'    // {first[module][0]}\n    {module}_is_not_cast_for_one_mana_less: {first[module][1]};')
        if module in flashed:
            rows.append(f'    // {flashed[module][0]}\n    {module}_is_not_flashed_back_for_one_mana_less: {flashed[module][1]};')
    return '\n'.join([
        '//! Written by `scripts/kani-printed-rows.py` from the rows of',
        '//! `through_the_stack.rs`; not to be edited by hand. Each card with rows',
        '//! there, cast for one mana less than the Oracle prints for it, and cast',
        '//! with flashback for one less than its flashback cost: the cast is',
        '//! refused and nothing is done. Each row is the row named above it, the',
        '//! caster a mana short (`one_mana_short!`).', '',
        'use super::*;', '',
        'one_mana_short! {'] + rows + ['}', '',
        f'// {len(rows)} rows for {len(first)} cards, {len(flashed)} of them with a flashback row.']) + '\n'


def colours(*written):
    """`colours.rs`: each row those files have of a card not cast for one
    mana less, once for each colour of the cost it is of, a colour short."""
    oracle = json.load(open(f'{ROOT}/data/oracle_cache.json'))['cards']
    names = {module: name for module, _, name, _ in pool()}
    modules = sorted(names, key=len, reverse=True)
    tables = {(kind, colour): [] for kind in ('a_colour_short', 'a_colour_short_of_the_card') for colour in COLORS.values()}
    no_colour = []
    for text in written:
        for macro, body in re.findall(r'(?ms)^(\w+)! \{\n(.*?)^\}', text):
            for name, call in re.findall(r'(?m)^    (\w+_for_one_mana_less): (.*);$', body):
                if '_is_not_equipped_' in name:
                    continue
                module = next(m for m in modules if name.startswith(m + '_'))
                card = oracle[names[module]]
                mana = card['mana_cost']
                if '_flashed_back_' in name:
                    mana = re.search(r'(?m)^Flashback ((?:\{[^}]*\})+)', card['oracle_text']).group(1)
                pips = [c for c in COLORS if '{%s}' % c in mana]
                if not pips:
                    no_colour.append(name[:-len('_for_one_mana_less')])
                for c in pips:
                    kind = 'a_colour_short_of_the_card' if macro == 'one_mana_short' else 'a_colour_short'
                    tables[kind, COLORS[c]].append(f'    {name[:-len("_for_one_mana_less")]}_with_colourless_for_its_{COLORS[c].lower()}: {call};')
    out = ['//! Written by `scripts/kani-printed-rows.py` from the rows of',
           '//! `printed.rs` and `short.rs`; not to be edited by hand. Each row there',
           '//! of a card not cast for one mana less, once more for each colour of its',
           '//! cost: all the mana the cost asks for, one mana of that colour as',
           '//! colourless instead (`a_colour_short!`).', '',
           'use super::*;', 'use crate::types::Color;']
    for (kind, colour), rows in tables.items():
        if rows:
            out += ['', f'{kind}! {{ {colour}'] + rows + ['}']
    out += ['', f'// {sum(len(rows) for rows in tables.values())} rows. With no colour in its cost, and none here: {", ".join(no_colour)}.']
    return '\n'.join(out) + '\n'


def main():
    files = {OUT: render(), COSTS: costs(), SHORT: short(), TIMES: times()}
    files[COLOURS] = colours(files[OUT], files[SHORT])
    if sys.argv[1:] == ['--check']:
        for path, text in files.items():
            if not os.path.exists(path) or open(path).read() != text:
                sys.exit(f'{os.path.relpath(path, ROOT)} is not what scripts/kani-printed-rows.py writes: run it')
        return
    os.makedirs(os.path.dirname(OUT), exist_ok=True)
    for path, text in files.items():
        with open(path, 'w') as f:
            f.write(text)
    print(f'{len(re.findall(r"(?m)^    [a-z0-9_]+: ", files[OUT]))} rows written to {os.path.relpath(OUT, ROOT)}, '
          f'{files[COSTS].count(" => &[")} costs to {os.path.relpath(COSTS, ROOT)}, '
          f'{len(re.findall(r"(?m)^    [a-z0-9_]+: ", files[SHORT]))} rows to {os.path.relpath(SHORT, ROOT)}, '
          f'{len(re.findall(r"(?m)^    [a-z0-9_]+: ", files[TIMES]))} rows to {os.path.relpath(TIMES, ROOT)}, '
          f'{len(re.findall(r"(?m)^    [a-z0-9_]+: ", files[COLOURS]))} rows to {os.path.relpath(COLOURS, ROOT)}')


if __name__ == '__main__':
    main()
