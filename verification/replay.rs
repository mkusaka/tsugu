// Abstract index and eligibility rules for decode_tokens and Replay::exact.
use vstd::prelude::*;
verus! {
spec fn eligible(ids: Seq<nat>, limit: nat, eos: nat, gated: bool) -> bool {
    !gated && (ids.len() >= limit || (ids.len() > 0 && ids.last() == eos))
}

// Each earlier iteration read an existing nonterminal token. In particular,
// reaching the end of a short saved path contradicts the last-token guard.
proof fn replay_index(ids: Seq<nat>, limit: nat, eos: nat, gated: bool, step: int)
    requires eligible(ids, limit, eos, gated), 0 <= step < limit,
        forall |i: int| 0 <= i < step && i < ids.len() ==> #[trigger] ids[i] != eos
    ensures step < ids.len(), !gated
{
    if ids.len() <= step {
        assert(ids[ids.len()-1] != eos);
    }
}

// The daemon accepts an edit only after checking the original bytes,
// a validated length and an exact prefix of the saved response.
proof fn exact_resume(original: Seq<u8>, edit: Seq<u8>, body: Seq<u8>, rest: Seq<u8>)
    requires edit.len() >= original.len(),
        edit.take(original.len() as int) == original,
        body == edit.skip(original.len() as int) + rest,
        rest.len() > 0
    ensures edit + rest == original + body,
        original.len() <= edit.len() < original.len() + body.len()
{
    assert(edit =~= original + edit.skip(original.len() as int));
    assert(edit + rest =~= original + body);
}

proof fn unique_continuation(body: Seq<u8>, typed: Seq<u8>, left: Seq<u8>, right: Seq<u8>)
    requires body == typed + left, body == typed + right
    ensures left == right
{
    assert((typed + left).len() == typed.len() + left.len());
    assert((typed + right).len() == typed.len() + right.len());
    assert(left.len() == right.len());
    assert forall |i: int| 0 <= i < left.len() implies left[i] == right[i] by {
        assert((typed + left)[typed.len()+i] == left[i]);
        assert((typed + right)[typed.len()+i] == right[i]);
    }
    assert(left =~= right);
}

// Number of KV positions in one layer during a partially processed tile.
// The attention half appends K/V. The feed-forward half does not.
spec fn positions(base: nat, tile: nat, layer: nat, after: bool, i: nat) -> nat {
    if i < layer || (i == layer && after) { base + tile } else { base }
}

proof fn attention_appends_once(base: nat, tile: nat, layer: nat, i: nat)
    ensures positions(base, tile, layer, true, i)
        == positions(base, tile, layer, false, i) + (if i == layer { tile } else { 0nat })
{}

proof fn feed_preserves_lengths(base: nat, tile: nat, layer: nat, i: nat)
    ensures positions(base, tile, layer, true, i)
        == positions(base, tile, layer + 1, false, i)
{}

proof fn finished_tile(base: nat, tile: nat, layers: nat, i: nat)
    requires i < layers
    ensures positions(base, tile, layers, false, i) == base + tile
{}

// A shortened prefix or a different tile must discard every partial suffix.
// Truncating cannot invent positions at layers that have not run yet.
proof fn rollback_to_prefix(base: nat, tile: nat, layer: nat, after: bool, i: nat, keep: nat)
    requires keep <= base
    ensures keep <= positions(base, tile, layer, after, i),
        positions(keep, 0, 0, false, i) == keep
{}
}
fn main() {}
