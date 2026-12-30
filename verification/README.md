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

The proof assumes serialized calls and a monotonically increasing counter.
It excludes wraparound of the native 64-bit counter and does not model
AppKit delivery. The Rust tests cover delayed cleanup and nested updates.
The State proofs workflow verifies the abstract panel and ticket models on
changes to the proof or corresponding source. Verus 0.2026.12.27 checked
six panel and five ticket obligations locally with zero errors.
