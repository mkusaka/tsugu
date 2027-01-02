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

// Dense checkpoints, in execution order. Phase 0 starts the layer,
// 1 holds attention output, 2 the attention residual and 3 the activated
// feed-forward rows. Only a transition from phase 0 may grow KV storage.
spec fn saved_len(base: nat, tile: nat, layer: nat, phase: nat, i: nat) -> nat {
    positions(base, tile, layer, phase != 0, i)
}

proof fn resume_one_stage(base: nat, tile: nat, layer: nat, phase: nat, i: nat)
    requires phase < 3
    ensures saved_len(base, tile, layer, phase + 1, i)
        == saved_len(base, tile, layer, phase, i)
            + (if phase == 0 && i == layer { tile } else { 0nat })
{}

proof fn resume_next_layer(base: nat, tile: nat, layer: nat, phase: nat, i: nat)
    requires phase == 2 || phase == 3
    ensures saved_len(base, tile, layer + 1, 0, i)
        == saved_len(base, tile, layer, phase, i)
{}

// A shorter prompt keeps no unfinished keys. Multiplying by a layer's
// fixed key or value width converts the positions into element counts.
proof fn truncate_partial_rows(base: nat, tile: nat, layer: nat, phase: nat, i: nat,
                               keep: nat, width: nat)
    requires phase <= 3, keep <= base
    ensures keep * width <= saved_len(base, tile, layer, phase, i) * width
{
    assert(keep <= saved_len(base, tile, layer, phase, i));
    vstd::arithmetic::mul::lemma_mul_inequality(keep as int,
        saved_len(base, tile, layer, phase, i) as int, width as int);
}

// A shortened prefix or a different tile must discard every partial suffix.
// Truncating cannot invent positions at layers that have not run yet.
proof fn rollback_to_prefix(base: nat, tile: nat, layer: nat, after: bool, i: nat, keep: nat)
    requires keep <= base
    ensures keep <= positions(base, tile, layer, after, i),
        positions(keep, 0, 0, false, i) == keep
{}

// A suspended ranking traversal flattens its stack in visit order.
// The first token is already greedy. Each draft token consumed after
// it must match the preceding prediction. The final prediction need not
// match anything in the draft, and is not yet in the retained cache.
proof fn checked_draft(draft: Seq<nat>, rows: Seq<nat>, used: int,
                       greedy: spec_fn(Seq<nat>) -> nat, eos: nat)
    requires
        0 < used <= draft.len(), rows.len() == draft.len(),
        draft[0] == greedy(Seq::empty()), draft[0] != eos,
        forall |i: int| 0 <= i < used ==> #[trigger] rows[i] == greedy(draft.take(i+1)),
        forall |i: int| 0 <= i < used - 1 ==>
            #[trigger] rows[i] == draft[i+1] && rows[i] != eos
    ensures
        draft.take(used) == seq![draft[0]] + rows.take(used-1),
        forall |i: int| 0 <= i < used ==> #[trigger] draft[i] == greedy(draft.take(i))
            && draft[i] != eos,
        rows[used-1] == greedy(draft.take(used))
{
    assert(draft.take(used) =~= seq![draft[0]] + rows.take(used-1));
    assert forall |i: int| 0 <= i < used implies
        #[trigger] draft[i] == greedy(draft.take(i)) && draft[i] != eos by {
        if i == 0 {
            assert(draft.take(0) =~= Seq::<nat>::empty());
        } else {
            assert(rows[i-1] == draft[i]);
        }
    }
}

// A nonbranching batch consumes a contiguous part of one spelling.
// Each projected row predicts the following token. Only the last row
// can predict EOS, and only if the batch exhausts the spelling.
proof fn batch_targets(path: Seq<nat>, depth: int, steps: int, eos: nat)
    requires 0 <= depth, 1 <= steps <= 8, depth + steps <= path.len()
    ensures
        path.subrange(depth, depth + steps).len() == steps,
        forall |i: int| 0 <= i < steps - 1 ==>
            #[trigger] path.skip(depth + 1)[i] == path.push(eos)[depth + 1 + i],
        path.push(eos)[depth + steps] ==
            (if depth + steps == path.len() { eos } else { path[depth + steps] })
{
    assert forall |i: int| 0 <= i < steps - 1 implies
        #[trigger] path.skip(depth + 1)[i] == path.push(eos)[depth + 1 + i] by {
        assert(path.skip(depth + 1)[i] == path[depth + 1 + i]);
    }
}

// Each pending sibling is at a shallower depth than the current branch.
proof fn depth_group_is_contiguous(depths: Seq<nat>, a: int, b: int, c: int)
    requires 0 <= a <= b <= c < depths.len(),
        forall |i: int, j: int| 0 <= i <= j < depths.len() ==>
            #[trigger] depths[i] >= #[trigger] depths[j],
        depths[a] == depths[c]
    ensures depths[a] == depths[b], depths[b] == depths[c]
{}

// The parent prefix of a pending sibling must still be present after
// descending into the current branch. No keys from the next token survive.
proof fn rewind_to_sibling(prompt: Seq<nat>, active: Seq<nat>, sibling: Seq<nat>,
                           saved: int, depth: int)
    requires 0 <= depth <= saved <= active.len(), depth < sibling.len(),
        active.take(depth) == sibling.take(depth)
    ensures (prompt + active.take(saved)).take(prompt.len() + depth)
        == prompt + sibling.take(depth)
{
    assert((prompt + active.take(saved)).take(prompt.len() + depth)
        =~= prompt + active.take(depth));
}

// Restore one group from the back. A reordered dictionary is acceptable
// only when sorted, unfinished token paths are identical.
proof fn restore_rank_group(saved: Seq<Seq<nat>>, fresh: Seq<Seq<nat>>,
                            end: int, count: int, i: int)
    requires saved == fresh, 0 < count <= end <= saved.len(), 0 <= i < count
    ensures 0 <= end - count < end,
        fresh.subrange(end - count, end)[i] == saved[end - count + i]
{}

// A sparse feed-forward checkpoint stores unconsumed routes in reverse
// order so the next expert is at the end. Index routes by position, not ID.
spec fn remaining(order: Seq<nat>, done: int, stack: Seq<nat>) -> bool {
    0 <= done <= order.len() && done + stack.len() == order.len()
    && forall |i: int| 0 <= i < stack.len() ==>
        #[trigger] stack[i] == order[order.len() - 1 - i]
}

proof fn start_routes(order: Seq<nat>)
    ensures remaining(order, 0, order.reverse())
{
    assert forall |i: int| 0 <= i < order.reverse().len() implies
        #[trigger] order.reverse()[i] == order[order.len()-1-i] by {}
}

// A cancellation before the down projection commits leaves both arguments
// untouched. A completed projection pops exactly the route just consumed.
proof fn commit_route(order: Seq<nat>, done: int, stack: Seq<nat>)
    requires remaining(order, done, stack), stack.len() > 0
    ensures done < order.len(), stack.last() == order[done],
        remaining(order, done+1, stack.drop_last())
{
    assert(stack[stack.len() - 1] == order[done]);
    assert forall |i: int| 0 <= i < stack.drop_last().len() implies
        #[trigger] stack.drop_last()[i] == order[order.len()-1-i] by {
        assert(stack.drop_last()[i] == stack[i]);
    }
}

proof fn finish_routes(order: Seq<nat>, done: int, stack: Seq<nat>)
    requires remaining(order, done, stack)
    ensures (stack.len() == 0) == (done == order.len())
{}
}
fn main() {}
