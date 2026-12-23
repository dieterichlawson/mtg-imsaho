//! Dividing a blocked attacker's combat damage among its blockers, proved
//! against CR 510.1c and 702.19b for every power, every number of blockers
//! and every lethal amount.
//!
//! The rules in force ask for no order: "If two or more creatures are
//! blocking it, it assigns its combat damage to those creatures divided as
//! its controller chooses among them" (CR 510.1c), any amounts, lethal or
//! not. Only trample ties the amounts to one another: nothing goes past the
//! blockers unless every one of them is assigned lethal damage (CR
//! 702.19b). The player is asked one blocker's amount at a time
//! ([`divide`]).

use vstd::prelude::*;

verus! {


/// Everything in a sequence of amounts.
pub open spec fn seq_sum(s: Seq<u32>) -> int
    decreases s.len(),
{
    if s.len() == 0 { 0 } else { seq_sum(s.drop_last()) + s.last() }
}

proof fn lemma_sum_push(s: Seq<u32>, x: u32)
    ensures seq_sum(s.push(x)) == seq_sum(s) + x,
{
    assert(s.push(x).drop_last() =~= s);
}

proof fn lemma_sum_nonneg(s: Seq<u32>)
    ensures seq_sum(s) >= 0,
    decreases s.len(),
{
    if s.len() > 0 { lemma_sum_nonneg(s.drop_last()); }
}

proof fn lemma_sum_split(s: Seq<u32>, i: int)
    requires 0 <= i <= s.len(),
    ensures seq_sum(s) == seq_sum(s.subrange(0, i)) + seq_sum(s.subrange(i, s.len() as int)),
    decreases s.len(),
{
    if i == s.len() {
        assert(s.subrange(0, i) =~= s);
        assert(s.subrange(i, s.len() as int).len() == 0);
    } else {
        let t = s.drop_last();
        lemma_sum_split(t, i);
        assert(t.subrange(0, i) =~= s.subrange(0, i));
        assert(s.subrange(i, s.len() as int).drop_last() =~= t.subrange(i, t.len() as int));
    }
}

proof fn lemma_sum_zeros(s: Seq<u32>)
    requires forall|j: int| 0 <= j < s.len() ==> s[j] == 0,
    ensures seq_sum(s) == 0,
    decreases s.len(),
{
    if s.len() > 0 { lemma_sum_zeros(s.drop_last()); }
}

/// The sum of a non-empty sequence is its first element plus the rest.
proof fn lemma_sum_first(s: Seq<u32>)
    requires s.len() > 0,
    ensures seq_sum(s) == s[0] + seq_sum(s.subrange(1, s.len() as int)),
{
    lemma_sum_split(s, 1);
    let first = s.subrange(0, 1);
    assert(first.drop_last() =~= Seq::<u32>::empty());
    assert(seq_sum(Seq::<u32>::empty()) == 0);
    assert(seq_sum(first) == seq_sum(first.drop_last()) + first.last());
}

/// The rules: `amounts` (one per blocker) and `overflow` (what tramples over
/// to what is being attacked) are a legal division of `power` among blockers
/// with the given `lethal` damage.
///
/// - Every point of damage is assigned (CR 510.1a, 510.1c), and none at all
///   when no blocker is left and the attacker has no trample (CR 510.1c: "If
///   no creatures are currently blocking it [...], it assigns no combat
///   damage"; CR 702.19d: a trampler with none assigns it all to what it is
///   attacking).
/// - Among the blockers the amounts are the controller's to choose: any, in
///   any proportion, lethal or not (CR 510.1c).
/// - Damage goes past the blockers only from a trampler, and only if every
///   blocker is assigned lethal damage (CR 702.19b).
pub open spec fn legal_division(power: u32, lethal: Seq<u32>, trample: bool, amounts: Seq<u32>, overflow: u32) -> bool {
    &&& amounts.len() == lethal.len()
    &&& seq_sum(amounts) + overflow == if lethal.len() == 0 && !trample { 0 } else { power as int }
    &&& overflow > 0 ==> trample && forall|i: int| 0 <= i < amounts.len() ==> amounts[i] >= lethal[i]
}

/// Whether some of the first `i` blockers is assigned less than lethal.
pub open spec fn some_short(lethal: Seq<u32>, amounts: Seq<u32>, i: int) -> bool {
    exists|j: int| 0 <= j < i && #[trigger] amounts[j] < lethal[j]
}

/// Three things any legal division says about blocker `i`, given what the
/// blockers before it were assigned: it gets at most what is left; the last
/// blocker gets everything left where nothing may go past it (no trample, or
/// an earlier blocker short of lethal); and where something may, it gets
/// lethal or everything left.
proof fn lemma_legal_at(power: u32, lethal: Seq<u32>, trample: bool, a: Seq<u32>, o: u32, i: int)
    requires
        legal_division(power, lethal, trample, a, o),
        0 <= i < a.len(),
    ensures
        a[i] <= power - seq_sum(a.subrange(0, i)),
        i == a.len() - 1 && (!trample || some_short(lethal, a, i)) ==> a[i] == power - seq_sum(a.subrange(0, i)),
        i == a.len() - 1 && a[i] < lethal[i] ==> a[i] == power - seq_sum(a.subrange(0, i)),
{
    let n = a.len() as int;
    let rest = a.subrange(i, n);
    lemma_sum_split(a, i);
    lemma_sum_first(rest);
    let after = rest.subrange(1, rest.len() as int);
    assert(after =~= a.subrange(i + 1, n));
    lemma_sum_nonneg(after);
    if i == n - 1 {
        assert(after.len() == 0);
    }
}

/// Every amount offered is one the rules allow: a legal division assigns the
/// first `k` blockers what they were assigned and blocker `k` this much. What
/// is left over goes to the last blocker, or past it from a trampler that
/// has assigned lethal damage to every one.
proof fn lemma_offer_is_legal(power: u32, lethal: Seq<u32>, trample: bool, before: Seq<u32>, k: int, x: u32) -> (r: (Seq<u32>, u32))
    requires
        0 <= k < lethal.len(),
        before.len() == k,
        seq_sum(before) + x <= power,
        k == lethal.len() - 1 ==> trample && !some_short(lethal, before, k) && (x >= lethal[k] || seq_sum(before) + x == power),
    ensures
        legal_division(power, lethal, trample, r.0, r.1),
        r.0.subrange(0, k) == before,
        r.0[k] == x,
{
    let n = lethal.len() as int;
    lemma_sum_nonneg(before);
    let left = (power - seq_sum(before) - x) as u32;
    if k == n - 1 {
        let a = before.push(x);
        lemma_sum_push(before, x);
        assert(a.subrange(0, k) =~= before);
        if left > 0 {
            assert forall|i: int| 0 <= i < a.len() implies a[i] >= lethal[i] by {
                if i < k {
                    assert(a[i] == before[i]);
                    assert(!(before[i] < lethal[i]));
                }
            }
        }
        (a, left)
    } else {
        let zeros = Seq::new((n - k - 2) as nat, |j: int| 0u32);
        let a = before.push(x) + zeros;
        let full = a.push(left);
        lemma_sum_push(before, x);
        lemma_sum_split(a, k + 1);
        assert(a.subrange(0, k + 1) =~= before.push(x));
        assert(a.subrange(k + 1, a.len() as int) =~= zeros);
        lemma_sum_zeros(zeros);
        lemma_sum_push(a, left);
        assert(full.subrange(0, k) =~= before);
        (full, 0)
    }
}

/// Every answer the attacker's controller has given so far is the one
/// `amounts` gives that blocker.
pub open spec fn agrees(chosen: Seq<Option<u32>>, amounts: Seq<u32>) -> bool {
    forall|i: int| 0 <= i < chosen.len() ==> (chosen[i] is None || chosen[i] == Some(amounts[i]))
}

/// Blocker `k` may be assigned `x` with the blockers before it assigned
/// `before`: some legal division does both.
pub open spec fn offered_legally(power: u32, lethal: Seq<u32>, trample: bool, before: Seq<u32>, k: int, x: u32) -> bool {
    exists|a: Seq<u32>, o: u32| #[trigger] legal_division(power, lethal, trample, a, o) && a.subrange(0, k) == before && a[k] == x
}

/// One attacker's combat damage divided among its blockers.
pub struct Division {
    /// What each blocker is assigned, in the order the blockers were given.
    pub amounts: Vec<u32>,
    /// What tramples over to what is being attacked; 0 without trample.
    pub overflow: u32,
    /// The first blocker whose amount is still its controller's to choose,
    /// by position, with the least and most it may be assigned. `amounts`
    /// gives it, and every blocker after it, the default.
    pub open: Option<(usize, u32, u32)>,
}

/// Divide `power` among blockers whose lethal damage is `lethal`, taking the
/// answers of the attacker's controller in `chosen` (one per blocker, None
/// where they have not answered) as CR 510.1c and 702.19b allow.
///
/// A blocker that is not the last may be assigned anything from none to all
/// that is left. The last takes all that is left where nothing may go past
/// it: from an attacker without trample, or once an earlier blocker was
/// assigned less than lethal. Otherwise, from a trampler that has assigned
/// every blocker before it lethal damage, it may be assigned anything from
/// lethal to all that is left, and the rest goes past. Where that is one
/// amount there is no question.
///
/// The default for an open blocker, and every one after it, is lethal, or
/// what is left if that is less, and the rest forward.
///
/// Proved, for every power, every number of blockers and every lethal
/// amount:
/// - whatever the answers, the division is legal ([`legal_division`]);
/// - a question is a choice: an open blocker has at least two amounts;
/// - every amount it offers is legal: some legal division gives the
///   blockers before it what they were assigned and it that amount;
/// - every legal division can be reached: if each answer so far agrees
///   with it, either nothing is left to ask and the division is it, or the
///   next question's range contains its amount for that blocker and
///   everything before that blocker already matches. So answering each
///   question with that division's amount arrives at exactly it.
#[must_use]
pub fn divide(power: u32, lethal: &[u32], trample: bool, chosen: &[Option<u32>]) -> (d: Division)
    requires
        chosen.len() == lethal.len(),
    ensures
        legal_division(power, lethal@, trample, d.amounts@, d.overflow),
        d.open matches Some((k, lo, hi)) ==> k < lethal.len() && chosen@[k as int] is None && lo < hi,
        d.open matches Some((k, lo, hi)) ==> forall|x: u32| lo <= x <= hi ==> #[trigger] offered_legally(power, lethal@, trample, d.amounts@.subrange(0, k as int), k as int, x),
        forall|a: Seq<u32>, o: u32| #[trigger] legal_division(power, lethal@, trample, a, o) && agrees(chosen@, a) ==>
            match d.open {
                None => d.amounts@ == a && d.overflow == o,
                Some((k, lo, hi)) => lo <= a[k as int] <= hi && d.amounts@.subrange(0, k as int) == a.subrange(0, k as int),
            },
{
    let n = lethal.len();
    let mut remaining = power;
    let mut short = false;
    let mut amounts: Vec<u32> = Vec::new();
    let mut open: Option<(usize, u32, u32)> = None;
    let mut i: usize = 0;
    while i < n
        invariant
            n == lethal.len(),
            chosen.len() == n,
            i <= n,
            amounts.len() == i,
            remaining == power - seq_sum(amounts@),
            short == some_short(lethal@, amounts@, i as int),
            i == n && n > 0 && (!trample || short) ==> remaining == 0,
            open matches Some((k, lo, hi)) ==> k < i && chosen@[k as int] is None && lo < hi,
            open matches Some((k, lo, hi)) ==> forall|x: u32| lo <= x <= hi ==> #[trigger] offered_legally(power, lethal@, trample, amounts@.subrange(0, k as int), k as int, x),
            forall|a: Seq<u32>, o: u32| #[trigger] legal_division(power, lethal@, trample, a, o) && agrees(chosen@, a) ==>
                match open {
                    None => amounts@ == a.subrange(0, i as int),
                    Some((k, lo, hi)) => lo <= a[k as int] <= hi && amounts@.subrange(0, k as int) == a.subrange(0, k as int),
                },
        decreases n - i,
    {
        let ghost before = amounts@;
        let ghost open_before = open;
        let ghost remaining_before = remaining;
        let ghost short_before = short;
        let last = i + 1 == n;
        let default = remaining.min(lethal[i]);
        // The least it may be assigned, and all that is left the most.
        let least = if !last { 0 } else if !trample || short { remaining } else { default };
        let amount = if least == remaining {
            remaining
        } else if let Some(c) = chosen[i] {
            c.clamp(least, remaining)
        } else {
            if open.is_none() {
                open = Some((i, least, remaining));
            }
            default
        };
        proof {
            lemma_sum_push(amounts@, amount);
        }
        amounts.push(amount);
        remaining -= amount;
        short = short || amount < lethal[i];
        proof {
            assert(amounts@.subrange(0, i as int) =~= before);
            assert forall|k: int| 0 <= k <= i implies #[trigger] amounts@.subrange(0, k) == before.subrange(0, k) by {
                assert(amounts@.subrange(0, k) =~= before.subrange(0, k));
            }
            assert(before.subrange(0, i as int) =~= before);
            // Whether some blocker so far is short of lethal.
            if short {
                if short_before {
                    let j = choose|j: int| 0 <= j < i && #[trigger] before[j] < lethal@[j];
                    assert(amounts@[j] < lethal@[j]);
                } else {
                    assert(amounts@[i as int] < lethal@[i as int]);
                }
            } else {
                assert forall|j: int| 0 <= j < i + 1 implies !(#[trigger] amounts@[j] < lethal@[j]) by {
                    if j < i {
                        assert(amounts@[j] == before[j]);
                    }
                }
            }
            // A question just opened offers only what the rules allow.
            if open_before is None && open is Some {
                assert(open == Some((i, least, remaining_before)));
                assert forall|x: u32| least <= x <= remaining_before implies
                    #[trigger] offered_legally(power, lethal@, trample, before, i as int, x) by {
                    let (a, o) = lemma_offer_is_legal(power, lethal@, trample, before, i as int, x);
                    assert(legal_division(power, lethal@, trample, a, o) && a.subrange(0, i as int) == before && a[i as int] == x);
                }
            }
            assert forall|a: Seq<u32>, o: u32| #[trigger] legal_division(power, lethal@, trample, a, o) && agrees(chosen@, a) implies
                (match open {
                    None => amounts@ == a.subrange(0, i + 1),
                    Some((k, lo, hi)) => lo <= a[k as int] <= hi && amounts@.subrange(0, k as int) == a.subrange(0, k as int),
                }) by {
                if open_before is None {
                    assert(before == a.subrange(0, i as int));
                    lemma_legal_at(power, lethal@, trample, a, o, i as int);
                    assert(remaining_before == power - seq_sum(before));
                    if short_before {
                        let j = choose|j: int| 0 <= j < i && #[trigger] before[j] < lethal@[j];
                        assert(a[j] == before[j]);
                        assert(some_short(lethal@, a, i as int));
                    }
                    assert(least <= a[i as int] <= remaining_before);
                    if open is None {
                        assert(amounts@ =~= a.subrange(0, i + 1));
                    }
                } else {
                    assert(open == open_before);
                    let (k, lo, hi) = open_before.unwrap();
                    assert(amounts@.subrange(0, k as int) == before.subrange(0, k as int));
                }
            }
        }
        i += 1;
    }
    proof {
        assert(amounts@.subrange(0, n as int) =~= amounts@);
        assert forall|a: Seq<u32>, o: u32| #[trigger] legal_division(power, lethal@, trample, a, o) && agrees(chosen@, a) && open is None
            implies (trample ==> remaining == o) && (!trample ==> o == 0) by {
            assert(a.subrange(0, n as int) =~= a);
        }
        if remaining > 0 && n > 0 {
            assert forall|j: int| 0 <= j < n implies amounts@[j] >= lethal@[j] by {
                assert(!(amounts@[j] < lethal@[j]));
            }
        }
    }
    let overflow = if trample { remaining } else { 0 };
    Division { amounts, overflow, open }
}

} // verus!
