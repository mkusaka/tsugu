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
}
fn main() {}
