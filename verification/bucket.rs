// Cost order in a single right-ID bucket of the conversion lattice.
// Indices also encode discovery order for ties.
use vstd::prelude::*;
verus! {
// The row stores an exclusive byte end for each surface. Empty
// surfaces are allowed, and their adjacent offsets are equal.
spec fn begin(ends: Seq<int>, i: int) -> int {
    if i == 0 { 0 } else { ends[i - 1] }
}

spec fn packed(data: Seq<u8>, ends: Seq<int>) -> bool {
    &&& begin(ends, ends.len() as int) == data.len()
    &&& forall |i: int| 0 <= i < ends.len() ==>
        0 <= begin(ends, i) <= #[trigger] ends[i] <= data.len()
}

spec fn surface(data: Seq<u8>, ends: Seq<int>, i: int) -> Seq<u8> {
    data.subrange(begin(ends, i), ends[i])
}

proof fn append_surface(data: Seq<u8>, ends: Seq<int>, bytes: Seq<u8>)
    requires packed(data, ends)
    ensures
        packed(data + bytes, ends.push((data + bytes).len() as int)),
        surface(data + bytes, ends.push((data + bytes).len() as int), ends.len() as int) == bytes,
        forall |i: int| 0 <= i < ends.len() ==>
            #[trigger] surface(data + bytes, ends.push((data + bytes).len() as int), i)
                == surface(data, ends, i)
{
    let buf = data + bytes;
    let next = ends.push(buf.len() as int);
    assert(begin(next, ends.len() as int) == data.len());
    assert forall |i: int| 0 <= i < next.len() implies
        0 <= begin(next, i) <= #[trigger] next[i] <= buf.len() by {
        if i < ends.len() { assert(next[i] == ends[i]); }
    }
    assert(surface(buf, next, ends.len() as int) =~= bytes);
    assert forall |i: int| 0 <= i < ends.len() implies
        #[trigger] surface(buf, next, i) == surface(data, ends, i) by {
        assert(surface(buf, next, i) =~= surface(data, ends, i));
    }
}

// Only record areas at most 2^26 bytes carry a continuation tag.
// Every valid record position is strictly below that bound.
proof fn tagged_position(pos: u32, tag: u32)
    requires pos < 0x04000000u32, tag < 64u32
    ensures ((pos | (tag << 26)) & 0x03ffffffu32) == pos,
            ((pos | (tag << 26)) >> 26) == tag
{
    assert(((pos | (tag << 26)) & 0x03ffffffu32) == pos) by(bit_vector)
        requires pos < 0x04000000u32;
    assert(((pos | (tag << 26)) >> 26) == tag) by(bit_vector)
        requires pos < 0x04000000u32, tag < 64u32;
}

// A bare kanji and every requested continuation survive adding more
// bits to the query mask. The surface still needs exact comparison.
proof fn continuation_bit(tag: u32, others: u64)
    requires tag < 64u32
    ensures ((1u64 | (1u64 << tag) | others) & (1u64 << tag)) != 0,
            ((1u64 | (1u64 << tag) | others) & 1u64) != 0
{
    assert(((1u64 | (1u64 << tag) | others) & (1u64 << tag)) != 0) by(bit_vector)
        requires tag < 64u32;
    assert(((1u64 | (1u64 << tag) | others) & 1u64) != 0) by(bit_vector);
}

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

// Use only a matching cache tag. The minimum is computed across all
// predecessor buckets at this boundary, before adding the word cost.
proof fn dominated_word(src: Seq<int>, dst: Seq<int>, edge: int, word: int,
                        minimum: int, n: int)
    requires sorted(src), sorted(dst), src.len() > 0, dst.len() == n, n > 0,
        minimum <= src[0] + edge, dst[n - 1] <= minimum + word
    ensures forall |i: int, j: int| #![trigger src[i], dst[j]]
        0 <= i < src.len() && 0 <= j < n ==> dst[j] <= src[i] + edge + word
{
    cutoff(src, dst, 0, edge + word);
}

// A full predecessor group supplies n strictly better paths for this
// word. The discarded group can be shorter and have another edge cost.
// Equality is insufficient since the discarded group may be older.
proof fn dominated_group(full: Seq<int>, other: Seq<int>, edge: int,
                         other_edge: int, word: int, n: int)
    requires sorted(full), sorted(other), full.len() == n, other.len() > 0,
        n > 0, full[n - 1] + edge < other[0] + other_edge
    ensures forall |i: int, j: int| #![trigger full[i], other[j]]
        0 <= i < n && 0 <= j < other.len() ==>
            full[i] + edge + word < other[j] + other_edge + word
{
    assert forall |i: int, j: int| #![trigger full[i], other[j]]
        0 <= i < n && 0 <= j < other.len() implies
            full[i] + edge + word < other[j] + other_edge + word by {
        assert(full[i] <= full[n - 1]);
        assert(other[0] <= other[j]);
    }
}

// Replacing a full destination with a full predecessor is safe only
// under strict separation. Older equal-cost entries retain priority.
proof fn replace_full_bucket(src: Seq<int>, dst: Seq<int>, delta: int, n: int)
    requires sorted(src), sorted(dst), src.len() == n, dst.len() == n,
        n > 0, src[n - 1] + delta < dst[0]
    ensures forall |i: int, j: int| #![trigger src[i], dst[j]]
        0 <= i < n && 0 <= j < n ==> src[i] + delta < dst[j]
{
    dominated_group(src, dst, delta, 0, 0, n);
}

// A is the older bucket. B already includes the common transition cost.
// Keep prefixes of lengths k and m. Each exchange drops the worst
// retained A in favor of a strictly cheaper B.
spec fn cut(a: Seq<int>, b: Seq<int>, n: int, k: int, m: int) -> bool {
    &&& 0 <= k <= a.len() <= n && 0 <= m <= b.len()
    &&& k + m <= n
    &&& k + m == n || (k == a.len() && m == b.len())
    &&& k < a.len() && m > 0 ==> b[m-1] < a[k]
}

proof fn initial_cut(a: Seq<int>, b: Seq<int>, n: int)
    requires 0 <= a.len() <= n
    ensures cut(a, b, n, a.len() as int,
        if a.len() + b.len() <= n { b.len() as int } else { n - a.len() })
{}

proof fn cut_index(a: Seq<int>, b: Seq<int>, n: int, k: int, m: int)
    requires cut(a,b,n,k,m), m < b.len() <= n
    ensures 0 <= k-1 < a.len(), 0 <= m < b.len()
{}

proof fn advance_cut(a: Seq<int>, b: Seq<int>, n: int, k: int, m: int)
    requires cut(a,b,n,k,m), k > 0, m < b.len(), b[m] < a[k-1]
    ensures cut(a,b,n,k-1,m+1), k-1 < k
{}

// Prefix sorting already handles same-source pairs. Across sources,
// an older retained tie wins. A newer winner needs a strict advantage.
proof fn finish_cut(a: Seq<int>, b: Seq<int>, n: int, k: int, m: int)
    requires sorted(a), sorted(b), cut(a,b,n,k,m),
        k == 0 || m == b.len() || a[k-1] <= b[m]
    ensures
        forall |i: int, j: int| #![trigger a[i], b[j]]
            0 <= i < k && m <= j < b.len() ==> a[i] <= b[j],
        forall |i: int, j: int| #![trigger a[i], b[j]]
            k <= i < a.len() && 0 <= j < m ==> b[j] < a[i]
{
    assert forall |i: int, j: int| #![trigger a[i], b[j]]
        0 <= i < k && m <= j < b.len() implies a[i] <= b[j] by {
        assert(a[i] <= a[k-1]);
        assert(b[m] <= b[j]);
    }
    assert forall |i: int, j: int| #![trigger a[i], b[j]]
        k <= i < a.len() && 0 <= j < m implies b[j] < a[i] by {
        assert(a[k] <= a[i]);
        assert(b[j] <= b[m-1]);
    }
}

// Filling from the back puts B last on ties. While B remains, the
// output slot is beyond every unread A, including the one just compared.
proof fn merge_tail(a: Seq<int>, b: Seq<int>, k: int, m: int)
    requires sorted(a), sorted(b), 0 < k <= a.len(), 0 < m <= b.len()
    ensures k + m - 1 >= k,
        a[k-1] > b[m-1] ==> forall |j: int| 0 <= j < m ==> #[trigger] b[j] < a[k-1],
        a[k-1] <= b[m-1] ==> forall |i: int| 0 <= i < k ==> #[trigger] a[i] <= b[m-1]
{}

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

// An empty destination can take the entire first predecessor bucket in
// discovery order. At each rank this agrees with individual stable appends.
spec fn seed(src: Seq<int>, delta: int) -> Seq<int> {
    Seq::new(src.len(), |i: int| src[i] + delta)
}

proof fn seed_order(src: Seq<int>, delta: int, n: int)
    requires sorted(src), src.len() <= n
    ensures sorted(seed(src, delta)), seed(src, delta).len() == src.len(),
        seed(src, delta).len() <= n,
        forall |i: int| 0 <= i < src.len() ==> #[trigger] seed(src, delta)[i] == src[i] + delta
{
    let dst = seed(src, delta);
    assert forall |i: int, j: int| #![trigger dst[i], dst[j]]
        0 <= i <= j < dst.len() implies dst[i] <= dst[j] by {
        assert(src[i] <= src[j]);
    }
}

proof fn seed_append(src: Seq<int>, delta: int, p: int)
    requires sorted(src), 0 <= p < src.len()
    ensures partition(seed(src, delta).take(p), src[p] + delta, p)
{
    let prefix = seed(src, delta).take(p);
    assert forall |i: int| 0 <= i < p implies #[trigger] prefix[i] <= src[p] + delta by {
        assert(prefix[i] == seed(src, delta)[i]);
        assert(src[i] <= src[p]);
    }
}

// The next candidate from the same predecessor context has a score at
// least as large. Its search can begin after the previous insertion,
// including when the destination was full and its last slot was evicted.
spec fn inserted(s: Seq<int>, score: int, k: int, n: int) -> Seq<int> {
    Seq::new(if s.len() < n { s.len() + 1 } else { s.len() },
        |i: int| place(s, score, k, i))
}

proof fn advance_lower(src: Seq<int>, p: int, delta: int, s: Seq<int>, k: int, n: int)
    requires sorted(src), 0 <= p, p + 1 < src.len(), sorted(s), 0 < n,
        s.len() <= n, partition(s, src[p] + delta, k),
        s.len() == n ==> src[p] + delta < s[n-1]
    ensures ({
        let dst = inserted(s, src[p] + delta, k, n);
        &&& sorted(dst)
        &&& 0 < k + 1 <= dst.len() <= n
        &&& dst[k] == src[p] + delta
        &&& forall |i: int| 0 <= i < k + 1 ==> #[trigger] dst[i] <= src[p+1] + delta
    })
{
    let score = src[p] + delta;
    fits(s, score, k, n);
    let dst = inserted(s, score, k, n);
    assert forall |i: int, j: int| #![trigger dst[i], dst[j]]
        0 <= i <= j < dst.len() implies dst[i] <= dst[j] by {
        ordered_after_insertion(s, score, k, i, j);
    }
    assert(src[p] <= src[p+1]);
    assert forall |i: int| 0 <= i < k + 1 implies #[trigger] dst[i] <= src[p+1] + delta by {
        assert(dst[i] <= dst[k]);
    }
}

// At the start of another predecessor context lower resets to zero, so
// the skipped-prefix precondition is vacuous there.
proof fn suffix_partition(s: Seq<int>, score: int, lower: int, offset: int)
    requires 0 <= lower <= s.len(),
        forall |i: int| 0 <= i < lower ==> #[trigger] s[i] <= score,
        partition(s.skip(lower), score, offset)
    ensures partition(s, score, lower + offset)
{
    let suffix = s.skip(lower);
    assert forall |i: int| 0 <= i < lower + offset implies #[trigger] s[i] <= score by {
        if i >= lower {
            assert(suffix[i-lower] == s[i]);
            assert(suffix[i-lower] <= score);
        }
    }
    assert forall |i: int| lower + offset <= i < s.len() implies score < #[trigger] s[i] by {
        assert(suffix[i-lower] == s[i]);
        assert(score < suffix[i-lower]);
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

// Offset scalars relative to U+3041. Values below zero at the
// first position include the empty key. At position two use -2
// for absence and -1 for a smaller character. Higher scalars can
// be collapsed to 86. The final bit distinguishes a longer suffix.
spec fn group(a: int, b: int) -> int {
    if a < 0 { 0 }
    else if a >= 86 { 7569 }
    else { 1 + 88*a + if b < 0 { 0 } else if b >= 86 { 87 } else { 1+b } }
}

spec fn direct(a: int, b: int, more: bool) -> bool {
    0 <= a < 86 && !more && (b == -2 || 0 <= b < 86)
}

proof fn group_offsets(a: int, b: int)
    ensures 0 <= group(a,b) < 7570, group(a,b)+1 < 7571 {}

proof fn ordered_groups(a: int, b: int, c: int, d: int)
    requires a < c || (a == c && b <= d)
    ensures group(a,b) <= group(c,d) {}

proof fn direct_minimum(a: int, b: int, more: bool, c: int, d: int)
    requires direct(a,b,more), d >= -2, group(a,b) == group(c,d)
    ensures a == c && b <= d && !more {}

// A row before a directly indexed key must belong to an earlier group.
proof fn earlier_key(a: int, b: int, more: bool, c: int, d: int)
    requires direct(a,b,more), d >= -2, c < a || (a == c && d < b)
    ensures group(c,d) < group(a,b) {
    ordered_groups(c,d,a,b);
    if group(c,d) == group(a,b) {
        direct_minimum(a,b,more,c,d);
    }
}

// The lower bound of a group also handles missing groups.
proof fn first_offset(groups: Seq<int>, g: int, lo: int, i: int)
    requires 0 <= lo <= groups.len(), 0 <= i < groups.len(),
        forall |k: int| 0 <= k < lo ==> #[trigger] groups[k] < g,
        forall |k: int| lo <= k < groups.len() ==> #[trigger] groups[k] >= g
    ensures (i < lo) == (groups[i] < g) {}
}
fn main() {}
