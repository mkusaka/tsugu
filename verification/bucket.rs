// Cost order in a single right-ID bucket of the conversion lattice.
// Indices also encode discovery order for ties.
use vstd::prelude::*;
verus! {
spec fn sorted(cost: Seq<int>) -> bool {
    forall |i: int, j: int| #![trigger cost[i], cost[j]]
        0 <= i <= j < cost.len() ==> cost[i] <= cost[j]
}

// A common transition and word cost preserves predecessor order. After
// the cutoff every later candidate would also lose, including exact ties.
proof fn cutoff(src: Seq<int>, dst: Seq<int>, p: int, delta: int)
    requires sorted(src), sorted(dst), dst.len() > 0, 0 <= p < src.len(),
        dst[dst.len()-1] <= src[p] + delta
    ensures forall |i: int, j: int| #![trigger src[i], dst[j]]
        p <= i < src.len() && 0 <= j < dst.len() ==> dst[j] <= src[i] + delta
{
    assert forall |i: int, j: int| #![trigger src[i], dst[j]]
        p <= i < src.len() && 0 <= j < dst.len() implies dst[j] <= src[i] + delta by {
        assert(src[p] <= src[i]);
        assert(dst[j] <= dst[dst.len()-1]);
    }
}

spec fn partition(s: Seq<int>, score: int, k: int) -> bool {
    &&& 0 <= k <= s.len()
    &&& forall |i: int| 0 <= i < k ==> #[trigger] s[i] <= score
    &&& forall |i: int| k <= i < s.len() ==> score < #[trigger] s[i]
}

spec fn place(s: Seq<int>, score: int, k: int, i: int) -> int {
    if i < k { s[i] } else if i == k { score } else { s[i-1] }
}

proof fn fits(s: Seq<int>, score: int, k: int, n: int)
    requires 0 < n, s.len() <= n, partition(s, score, k),
        s.len() == n ==> score < s[n-1]
    ensures 0 <= k < n,
        s.len() == n ==> k <= s.len()-1
{
    if s.len() == n && k == n {
        assert(s[n-1] <= score);
    }
}

// Relate pop-then-insert to the prefix of insert-then-truncate.
// All retained older entries keep their order and stay ahead of new ties.
proof fn evict(s: Seq<int>, score: int, k: int, i: int)
    requires sorted(s), partition(s, score, k), k < s.len(), 0 <= i < s.len()
    ensures place(s.drop_last(), score, k, i) == place(s, score, k, i),
        place(s, score, k, i) <= s[s.len()-1],
        s[i] == score ==> i < k && place(s, score, k, i) == s[i]
{
    assert(score < s[s.len()-1]);
    assert(s[i] <= s[s.len()-1]);
    if i < k { assert(s.drop_last()[i] == s[i]); }
    if i > k {
        assert(s.drop_last()[i-1] == s[i-1]);
        assert(s[i-1] <= s[s.len()-1]);
    }
}

proof fn ordered_after_insertion(s: Seq<int>, score: int, k: int, i: int, j: int)
    requires sorted(s), partition(s, score, k), 0 <= i <= j <= s.len()
    ensures place(s, score, k, i) <= place(s, score, k, j)
{
    if i < k && j > k {
        assert(s[i] <= score);
        assert(score < s[j-1]);
    }
}

// A slot is local to its row. Nodes here stand for immutable path records.
// The remap is built on first use, in traversal order.
spec fn preserved(old: Seq<int>, live: Seq<int>, slots: Map<int, int>) -> bool {
    forall |k: int| #[trigger] slots.contains_key(k) ==> (
        0 <= k < old.len()
        && 0 <= slots[k] < live.len()
        && live[slots[k]] == old[k])
}

proof fn first_reference(old: Seq<int>, live: Seq<int>, slots: Map<int, int>, p: int)
    requires preserved(old, live, slots), 0 <= p < old.len(), !slots.contains_key(p)
    ensures preserved(old, live.push(old[p]), slots.insert(p, live.len() as int)),
        live.push(old[p])[live.len() as int] == old[p]
{
    let fresh = slots.insert(p, live.len() as int);
    let after = live.push(old[p]);
    assert forall |k: int| #[trigger] fresh.contains_key(k) implies (
        0 <= k < old.len()
        && 0 <= fresh[k] < after.len()
        && after[fresh[k]] == old[k]) by {
        if k != p {
            assert(fresh[k] == slots[k]);
            assert(live[slots[k]] == old[k]);
            assert(after[fresh[k]] == live[slots[k]]);
        }
    }
}

proof fn repeated_reference(old: Seq<int>, live: Seq<int>, slots: Map<int, int>, p: int)
    requires preserved(old, live, slots), slots.contains_key(p)
    ensures 0 <= slots[p] < live.len(), live[slots[p]] == old[p] {}

proof fn index_widths(start: int, end: int, buckets: int, n: int, slot: int)
    requires 0 <= start < end <= 4096, 1 <= buckets <= 65536,
        1 <= n <= 64, 0 <= slot < buckets * n
    ensures end <= u16::MAX, start <= u16::MAX, slot < u32::MAX
{
    assert(buckets * n <= 65536 * 64) by(nonlinear_arith)
        requires 1 <= buckets <= 65536, 1 <= n <= 64;
}
}
fn main() {}
