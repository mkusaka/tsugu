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

proof fn callback_after_reentry(p: Panel, i: nat, j: nat, saved: nat)
    requires valid(p), owns(p, i), saved == p.latest
    ensures !(owns(claim(p, j), i) && claim(p, j).latest == saved) {}
}
fn main() {}
