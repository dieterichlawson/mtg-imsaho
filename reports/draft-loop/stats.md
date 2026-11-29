# Draft loop: what the nights add up to

40 night(s), 320 decks, 1186 games. Written by `scripts/draft-loop/ledger.py stats`; the data is `nights/*.json`.

## Guided against unguided seats

`guided` seats draft with `guide.md`, the guide this loop writes; `conventional` seats with `conventional.md`, a fixed guide of standard Innistrad advice; `unguided` seats with none. Odd seats are unguided. Every even seat was guided until the conventional guide came in; since, seats 0 and 4 are guided and 2 and 6 conventional.

| seats | n | matches W-L-D | match win | games W-L | game win |
| --- | ---: | ---: | ---: | ---: | ---: |
| guided | 110 | 159-171-0 | 48% | 393-417 | 49% |
| conventional | 42 | 68-58-0 | 54% | 164-139 | 54% |
| unguided | 168 | 253-251-0 | 50% | 629-630 | 50% |

### The nights with all three (21)

The same seats on the same nights, which is the fair test of the two guides.

| seats | n | matches W-L-D | match win | games W-L | game win |
| --- | ---: | ---: | ---: | ---: | ---: |
| guided | 42 | 58-68-0 | 46% | 143-163 | 47% |
| conventional | 42 | 68-58-0 | 54% | 164-139 | 54% |
| unguided | 84 | 126-126-0 | 50% | 313-318 | 50% |

## Colour pairs

A deck's colours are those with four or more of its spells (or three on five basics); a lighter colour is a splash.

| colours | decks | matches W-L-D | game win |
| --- | ---: | ---: | ---: |
| BR | 42 | 68-58-0 | 51% (313) |
| UB | 42 | 47-79-0 | 44% (318) |
| WG | 38 | 63-51-0 | 53% (280) |
| WU | 38 | 62-52-0 | 54% (283) |
| WR | 37 | 59-52-0 | 53% (267) |
| BG | 33 | 53-46-0 | 53% (240) |
| UR | 27 | 35-46-0 | 45% (199) |
| WB | 25 | 37-38-0 | 47% (184) |
| RG | 16 | 28-20-0 | 54% (123) |
| UG | 13 | 16-23-0 | 46% (98) |
| U | 3 | 4-5-0 | 48% (21) |
| G | 2 | 2-4-0 | 33% (15) |
| R | 2 | 3-3-0 | 50% (16) |
| W | 2 | 3-3-0 | 47% (15) |

## Cards in winning decks (at least 80 games in a deck)

`games` are the games the card was in the deck for, sideboarding included, and `deck game win` is how many of them its deck won; `avg pick` is its pick within a pack (1-14) when taken.

| card | colours | rarity | decks | games | deck game win | avg pick | taken / seen |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Slayer of the Wicked | W | uncommon | 40 | 289 | 61% | 1.7 | 46/80 |
| Sever the Bloodline | B | rare | 14 | 99 | 60% | 1.2 | 17/21 |
| Midnight Haunting | W | uncommon | 38 | 281 | 59% | 3.3 | 46/154 |
| Mentor of the Meek | W | rare | 16 | 119 | 58% | 3.7 | 17/63 |
| Moldgraf Monstrosity | G | rare | 12 | 85 | 58% | 4.4 | 15/66 |
| Desperate Ravings | R | uncommon | 11 | 82 | 57% | 9.9 | 50/495 |
| Kruin Outlaw | R | rare | 15 | 111 | 57% | 2.4 | 18/44 |
| Stromkirk Noble | R | rare | 15 | 111 | 57% | 4.5 | 17/77 |
| Disciple of Griselbrand | B | uncommon | 22 | 161 | 57% | 9.3 | 52/482 |
| Into the Maw of Hell | R | uncommon | 42 | 315 | 56% | 3.3 | 52/169 |
| Elite Inquisitor | W | rare | 15 | 111 | 56% | 2.6 | 17/45 |
| Bonds of Faith | W | common | 64 | 470 | 56% | 3.8 | 83/316 |
| Angel of Flight Alabaster | W | rare | 11 | 81 | 56% | 1.8 | 14/25 |
| Furor of the Bitten | R | common | 29 | 211 | 55% | 9.9 | 93/912 |
| Avacynian Priest | W | common | 67 | 488 | 55% | 5.5 | 86/477 |
| Galvanic Juggernaut | C | uncommon | 49 | 368 | 55% | 1.2 | 49/61 |
| Villagers of Estwald | G | common | 51 | 379 | 54% | 4.5 | 102/456 |
| Lumberknot | G | uncommon | 36 | 269 | 54% | 4.3 | 44/189 |
| Cloistered Youth | W | uncommon | 26 | 186 | 54% | 5.7 | 43/247 |
| Bloodgift Demon | B | rare | 13 | 94 | 54% | 1.1 | 13/14 |
| Avacyn's Pilgrim | G | common | 31 | 229 | 54% | 8.6 | 90/776 |
| Thraben Sentry | W | common | 43 | 320 | 54% | 7.7 | 75/574 |
| Doomed Traveler | W | common | 65 | 476 | 54% | 6.9 | 87/600 |
| Rage Thrower | R | uncommon | 28 | 206 | 54% | 9.2 | 61/563 |
| Hanweir Watchkeep | R | uncommon | 22 | 167 | 54% | 6.0 | 41/247 |
| Riot Devils | R | common | 52 | 389 | 54% | 7.7 | 87/671 |
| Ashmouth Hound | R | common | 56 | 414 | 53% | 3.6 | 84/303 |
| Voiceless Spirit | W | common | 72 | 528 | 53% | 3.5 | 85/299 |
| Manor Gargoyle | C | rare | 20 | 148 | 53% | 2.4 | 20/47 |
| Dearly Departed | W | rare | 13 | 94 | 53% | 2.1 | 18/37 |
| Unruly Mob | W | common | 56 | 407 | 53% | 9.0 | 83/743 |
| Morkrut Banshee | B | uncommon | 34 | 255 | 53% | 1.8 | 45/81 |
| Gatstaf Shepherd | G | uncommon | 39 | 288 | 53% | 5.2 | 58/301 |
| Spider Spawning | G | uncommon | 27 | 198 | 53% | 4.4 | 48/212 |
| Grave Bramble | G | common | 42 | 316 | 53% | 8.7 | 87/756 |
| Rebuke | W | common | 61 | 452 | 52% | 2.3 | 89/209 |
| Silverchase Fox | W | common | 63 | 460 | 52% | 7.2 | 85/615 |
| Woodland Sleuth | G | common | 52 | 382 | 52% | 6.7 | 89/594 |
| Thraben Purebloods | W | common | 60 | 439 | 52% | 9.6 | 93/890 |
| Crossway Vampire | R | common | 57 | 426 | 52% | 5.3 | 83/444 |

## Taken earliest (picked at least 3 times)

| card | colours | rarity | avg pick | picked | decks |
| --- | --- | --- | ---: | ---: | ---: |
| Garruk Relentless | G | mythic | 1.0 | 9 | 5 |
| Angelic Overseer | W | mythic | 1.1 | 7 | 5 |
| Mikaeus, the Lunarch | W | mythic | 1.1 | 7 | 4 |
| Bloodline Keeper | B | rare | 1.1 | 13 | 9 |
| Bloodgift Demon | B | rare | 1.1 | 13 | 13 |
| Reaper from the Abyss | B | mythic | 1.1 | 7 | 7 |
| Olivia Voldaren | BR | mythic | 1.1 | 8 | 3 |
| Galvanic Juggernaut | C | uncommon | 1.2 | 49 | 49 |
| Sever the Bloodline | B | rare | 1.2 | 17 | 14 |
| Balefire Dragon | R | mythic | 1.2 | 9 | 6 |
| Fiend Hunter | W | uncommon | 1.5 | 53 | 43 |
| Geist-Honored Monk | W | rare | 1.5 | 14 | 10 |
| Victim of Night | B | common | 1.5 | 86 | 60 |
| Grimgrin, Corpse-Born | UB | mythic | 1.6 | 7 | 5 |
| Devil's Play | R | rare | 1.6 | 14 | 10 |
| Slayer of the Wicked | W | uncommon | 1.7 | 46 | 40 |
| Falkenrath Noble | B | uncommon | 1.8 | 48 | 37 |
| Dead Weight | B | common | 1.8 | 88 | 58 |
| Morkrut Banshee | B | uncommon | 1.8 | 45 | 34 |
| Angel of Flight Alabaster | W | rare | 1.8 | 14 | 11 |
| Brimstone Volley | R | common | 1.9 | 81 | 55 |
| Skaab Ruinator | U | mythic | 1.9 | 9 | 6 |
| Claustrophobia | U | common | 2.0 | 85 | 60 |
| Chapel Geist | W | common | 2.0 | 71 | 52 |
| Murder of Crows | U | uncommon | 2.1 | 45 | 36 |
| Falkenrath Marauders | R | rare | 2.1 | 15 | 13 |
| Dearly Departed | W | rare | 2.1 | 18 | 13 |
| Liliana of the Veil | B | mythic | 2.2 | 4 | 4 |
| Kessig Cagebreakers | G | rare | 2.2 | 19 | 12 |
| Rebuke | W | common | 2.3 | 89 | 61 |
