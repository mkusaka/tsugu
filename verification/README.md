# Verification boundaries

## Offsets

From `crates/tsugu-input/verification`, run `cargo kani --output-format terse`.
The 64 harnesses instantiate every length-three combination of four representative
scalars (ASCII, two-byte Latin, three-byte kana and a supplementary character).
For every u8 offset, either conversion that returns Some must round-trip.
This covers offsets inside surrogate pairs and UTF-8 continuations.
It does not quantify over every scalar, arbitrary lengths or OS APIs.

The initial symbolic heap-allocated string and a second symbolic table-index
form exceeded local solver memory. Splitting by width pattern keeps the same
domain with a lower peak cost. To smoke test one difficult case use
`cargo kani --harness widths_444 --output-format terse`.

## Cancellation

Run `verus verification/ticket.rs` from the root. Verus checked five obligations
for the abstract transition rules. The model does not prove implementation
refinement or OS callbacks. Run `cargo +ohm nextest run -p tsugu-ime` for Loom
and adapter tests. Cancellation uses an acquire-release swap to close the
ticket. The weaker release-only operation failed a modeled interleaving.

## Test sensitivity

```sh
cargo +ohm mutants -p tsugu-input -F 'utf16_to_byte|byte_to_utf16' --test-tool nextest
```

On the initial 16-mutant sample, 14 were detected. Deleting either the
handled flag or the UTF-16 caret in a reordered result escaped detection.
The dedicated reorder test now checks these fields, rejects injected text,
and verifies that a committed session cannot consume the result twice.
Repeating the same sample caught 16 of 16. This is a targeted regression
experiment, not a project-wide mutation score.

## Observed run

Kani 0.69.0 with CBMC 6.11.0 completed all 64 width-pattern harnesses
with zero failures. Each harness used an unwind bound of 14. The test
quantifies over every 8-bit offset for the fixed three-scalar string.
Verus 0.2026.12.27 checked the ticket model with zero errors. These are
local runs. Neither proves the macOS client API or the whole input engine.

## Shared candidate panel

Run `verus verification/panel.rs` from the repository root. The model
uses a map from controller identity to its latest presentation. A fresh
claim supersedes every older presentation, including one produced by the
same controller. A delayed release cannot hide the current owner's panel
or restore an older owner's right to show or select candidates.

For Tab, the current presenter can retain the ticket across its own hide
while rereading client context. A nested presentation invalidates the ticket
even if the nested panel is already gone at insertion time. Inline previews
also capture the activation count. A new activation invalidates acceptance
even when the panel ticket, document and caret stay the same. The model
checks both counters across a potentially reentrant host read.

The proof assumes serialized calls and monotonically increasing counters.
It excludes wraparound of either native 64-bit counter and does not model
AppKit delivery or the accuracy of host geometry. The Rust tests cover delayed cleanup and nested updates.
The State proofs workflow verifies the abstract panel and ticket models on
changes to the proof or corresponding source. Verus 0.2026.12.27 checked
thirteen panel and five ticket obligations locally with zero errors.

## Conversion lattice

Run `verus verification/bucket.rs`. Four obligations cover the local
N-best update in a single right-ID bucket. A common edge delta preserves
the predecessor cost ordering, so a full bucket may skip the rest of a
source bucket once a candidate ties or loses to the worst entry. When
the score improves, the stable partition index fits after removing the
last entry. Inserting there preserves sorted order, older ties and the
same prefix as inserting first and truncating afterwards.

Four more lemmas cover the previous insertion algorithm. The first source bucket can
seed an empty destination in one pass. Its length fits the limit and every
entry has the same rank as a stable append to the preceding prefix. Within
each later source bucket, the next score cannot decrease. After insertion
at rank k, all entries through k are at most the next score, even if the
worst entry was evicted. Adding k + 1 to the partition index in the
remaining suffix gives a valid upper bound for the full bucket. The search
restarts at zero for each new source context.

The current backward merge has five further lemmas. Start with the
entire old group and as many new paths as fit. If any new paths remain,
the old prefix is nonempty because each group fits the same limit.
Trade the last retained old path for the next new path only on strict
improvement. At termination no excluded path beats a retained one,
including the older-first rule across groups. When filling the result
from the back, writing the newer path on equality preserves that rule.
The destination stays beyond all unread old entries until the new
prefix is exhausted. This assumes distinct node slots for each index.

Two further lemmas cover skipping and replacing whole buckets. At a given
boundary and left context, the cached minimum must lower-bound the first
cost plus the connection cost in every source bucket. If adding the word
cost still ties or exceeds the last cost in a full destination, all older
entries win. Conversely, a full source can replace a full destination
when its adjusted worst cost is strictly better than the best destination
cost. Equality in this second comparison requires the stable merge.
The proofs assume the cache tag and lower bound are valid.

The strict comparison also applies before merging. A full group of N
paths with adjusted worst cost below another group's best cost supplies
N better paths for the same word, even if the second group is shorter.
The two groups can have different connection costs. Adding the common
word cost preserves this comparison. The lemma assumes the competing
paths all enter the same destination and count separately toward N.

The model assumes ordered inputs, a correct upper-bound partition and
mathematical integer costs. It does not establish end-to-end conversion
optimality, overflow freedom or memory ownership. The current implementation uses
row-local slots and overwrites only unexpanded destinations. Tests exercise tied eviction,
incremental reuse and agreement against the unoptimized corpus.

The surface buffer lemma treats each string as a sequence of bytes.
Appending a string and its exclusive end preserves every previous slice,
recovers the new string exactly and keeps even empty slices in bounds.
This assumes a valid row before appending. Rust strings provide UTF-8
validity. The proof omits allocation and machine-size limits.

Three further lemmas cover row compaction. On first reference, appending
the referenced immutable record and recording its new index preserves every
previous mapping. Repeated references resolve to the same record. Given
the reader's 4096-byte limit, 16-bit right IDs and at most 64 entries per
bucket, the byte offsets fit in u16 and every row index fits below the
reserved u32 sentinel. This assumes all references are visited before
retiring a row. Counting Verus obligations, the bucket file now verifies
32 checks locally, including the remapping invariant's well-formedness.

The reverse index can pack a six-bit continuation tag into a record
offset when the byte area fits in 64 MiB. Two lemmas with four bit-vector
checks prove recovery of both fields and retention of the bare kanji
and requested continuation when combining masks. They assume an in-range
offset and tag. Collisions require a final surface comparison. Tests
exercise that comparison and the large-dictionary untagged path.

Five of these checks cover the mapped dictionary's short-reading index.
The model uses integer scalar offsets from U+3041 and an end sentinel
below other scalars. It bounds both group offsets, proves monotone group
order, and proves that a one- or two-hiragana key sorts first in its group.
The lower-bound property assumes the table partitions rows correctly.
The model leaves UTF-8 decoding and table construction to implementation
tests. Run `cargo test -p tsugu-input direct_reading_offsets` to exercise
the Rust mapping across all hiragana pairs and adjacent classes.

## Replay limits and exact continuations

Run `verus verification/replay.rs` to check the abstract properties below.
An ungated greedy replay may be shorter than the requested limit only
when the last token is EOS. Assuming earlier iterations consumed existing
nonterminal tokens, the next access stays inside the saved sequence.
The eligibility condition excludes confidence-gated offers.

For editor replay, assume that the document still starts with the original
bytes and the typed extension is a prefix of the stored answer. Appending
the remaining nonempty bytes yields exactly the original document plus
the answer. The remaining bytes are unique. These proofs use mathematical
sequences. Scope checks, expiration, UTF-8 boundaries, model scores and
correspondence to the Rust implementation still require independent tests.

Four additional lemmas model the layer lengths in an interrupted prompt
tile. Only attention appends positions. Crossing the feed-forward boundary
preserves all lengths, completing the final layer yields a uniform length
and rollback to a shorter committed prefix never needs to extend a layer.
The model assumes matching token IDs and uses unbounded natural numbers.
Check residual contents, changes of scope and numerical consistency with
the inference checkpoint tests. The replay file now verifies eighteen checks.

The three stage lemmas distinguish entry, attention output, the residual
before activation and the dense activation before down-projection. Only
the first transition adds positions. Both the dense completion and the
sparse path through its separate routing checkpoint leave the same lengths
for the next layer. With fixed key or value width, shortening the prompt
only truncates existing elements. The proofs assume correct stage labels
and do not establish floating-point equivalence or allocation bounds.

For speculative dictionary input, the draft lemma assumes a deterministic
greedy decision per prefix and that the projected rows give those decisions.
If every consumed draft token matches and none is the end marker, the
retained prefix equals the first token followed by all but the final
verified prediction. The last prediction may differ from the draft or end
the sequence. It stays outside the retained prefix. This checks the rewind
index, assuming separately verified model outputs.

For a single candidate with no remaining branches, a batch of up to
eight tokens projects one row per token. The batch lemma checks that
the inner rows address the same next tokens as serial scoring and the
last row uses the end marker exactly at the end of the candidate.
It assumes the given candidate and row count, and models token indices
only. Numerical comparisons use the real model fixtures.

For interrupted ranking, three lemmas cover restoring a depth-first
traversal. Assuming pending depths never increase in visit order, rows
at the same depth form a contiguous group. Rewinding to a sibling with
a shared prefix leaves exactly the prompt and that prefix. Removing a
nonempty group from the end of matching sorted paths preserves each
token sequence at its saved index. These results assume the stack order
and prefix agreement. Rust tests check the traversal and floating-point
scores independently.

For sparse feed-forward layers, three further lemmas check the pending
expert order. A reversed route list starts at position zero. Removing
its last entry consumes precisely the next route and preserves the order
of every remaining route. Exhaustion coincides with the end of the
original list. The model assumes cancellation leaves uncommitted routes
intact. It does not model the router, tensor contents or numerical sums.
