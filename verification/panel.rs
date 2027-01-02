// Abstract model of native/panel.rs. Zero denotes no presentation.
// Model one main-thread panel up to, but excluding, counter wraparound.
use vstd::prelude::*;
verus! {
struct Panel {
    latest: nat,
    local: Map<nat, nat>,
}

spec fn valid(p: Panel) -> bool {
    &&& forall |i: nat| p.local.contains_key(i) ==> #[trigger] p.local[i] <= p.latest
    &&& forall |i: nat, j: nat| #![trigger p.local[i], p.local[j]] p.local.contains_key(i) && p.local.contains_key(j)
        && p.local[i] > 0 && p.local[i] == p.local[j] ==> i == j
}

spec fn owns(p: Panel, i: nat) -> bool {
    p.local.contains_key(i) && p.latest > 0 && p.local[i] == p.latest
}

spec fn claim(p: Panel, i: nat) -> Panel {
    Panel { latest: p.latest + 1, local: p.local.insert(i, p.latest + 1) }
}

spec fn release(p: Panel, i: nat) -> Panel {
    Panel { latest: p.latest, local: p.local.insert(i, 0) }
}

proof fn initial()
    ensures valid(Panel { latest: 0, local: Map::empty() }) {}

proof fn fresh_claim(p: Panel, i: nat, j: nat)
    requires valid(p)
    ensures valid(claim(p, i)), owns(claim(p, i), i),
        i != j ==> !owns(claim(p, i), j),
        claim(p, i).latest != p.latest {}

proof fn only_one_owner(p: Panel, i: nat, j: nat)
    requires valid(p), owns(p, i), owns(p, j)
    ensures i == j {}

proof fn delayed_release(p: Panel, old: nat, active: nat)
    requires valid(p), old != active, owns(p, active)
    ensures !owns(p, old), valid(release(p, old)), owns(release(p, old), active) {}

proof fn release_cannot_restore_previous_owner(p: Panel, i: nat, j: nat)
    requires valid(p), owns(p, i)
    ensures valid(release(p, i)), !owns(release(p, i), j) {}

// Tab takes the active ticket, hides its panel, then asks the host for
// context. A nested show, even if followed by hide, must veto insertion.
spec fn can_finish(after: Panel, saved: nat) -> bool {
    saved > 0 && after.latest == saved
}

proof fn tab_after_hide(p: Panel, i: nat, saved: nat)
    requires valid(p), owns(p, i), saved == p.local[i]
    ensures can_finish(release(p, i), saved), !owns(release(p, i), i) {}

proof fn nested_show_during_tab(p: Panel, i: nat, j: nat, saved: nat)
    requires valid(p), owns(p, i), saved == p.local[i]
    ensures !can_finish(claim(release(p, i), j), saved),
        !can_finish(release(claim(release(p, i), j), j), saved) {}

proof fn stale_tab_stays_stale(p: Panel, i: nat, saved: nat)
    requires saved < p.latest
    ensures !can_finish(p, saved), saved < release(p, i).latest,
        saved < claim(p, i).latest {}

proof fn callback_after_reentry(p: Panel, i: nat, j: nat, saved: nat)
    requires valid(p), owns(p, i), saved == p.latest
    ensures !(owns(claim(p, j), i) && claim(p, j).latest == saved) {}

// Generation::capture records both counters, even when an inline ghost
// has no panel ticket. A release does not advance either counter.
struct Generation {
    latest: nat,
    activation: nat,
}

spec fn live(p: Panel, activation: nat, saved: Generation) -> bool {
    p.latest == saved.latest && activation == saved.activation
}

proof fn ghost_after_activation(p: Panel, a: nat, saved: Generation)
    requires live(p, a, saved)
    ensures !live(p, a + 1, saved) {}

proof fn ghost_after_nested_show(p: Panel, a: nat, i: nat, saved: Generation)
    requires live(p, a, saved)
    ensures !live(claim(p, i), a, saved),
        !live(release(claim(p, i), i), a, saved) {}

// A valid ticket still permits displaying ordinary conversion candidates
// after reactivation, but it no longer authorizes a Tab completion.
proof fn reactivated_panel(p: Panel, a: nat, i: nat, saved: Generation)
    requires owns(p, i), live(p, a, saved)
    ensures can_finish(p, saved.latest), !live(p, a + 1, saved),
        live(release(p, i), a, saved) {}

// The two checks straddle a potentially reentrant geometry or text read.
// Equality at the end excludes any intervening claim or activation.
proof fn unchanged_across_read(p: Panel, mid: Panel, end: Panel,
                                a: nat, b: nat, c: nat, saved: Generation)
    requires live(p, a, saved), p.latest <= mid.latest <= end.latest,
        a <= b <= c, live(end, c, saved)
    ensures live(mid, b, saved) {}

}
fn main() {}
