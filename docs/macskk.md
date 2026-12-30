# SKK behavioral comparison

The reference is [mtgto/macSKK at 660b7cd737c6ce3ee4657c207512d0495d8795b0](https://github.com/mtgto/macSKK/commit/660b7cd737c6ce3ee4657c207512d0495d8795b0).
The links below identify observations in its public Swift state-machine tests.
The [Rust replays](../crates/tsugu-input/tests/macskk.rs) use an independent
in-memory lexicon and key sequences. They require no macSKK installation,
personal dictionary, network access or desktop permissions. No upstream
code or dictionary is bundled.

Run `cargo +ohm test --locked -p tsugu-input --test macskk`. For an installed
Nextest runner use `cargo +ohm nextest run --locked -p tsugu-input --test macskk`.

## Correspondence

| Synthetic trial | Upstream test methods | Behavior checked |
| --- | --- | --- |
| Pending nasal and Space | [testHandleNormalRomajiNAndSpace][space] | Resolve the pending nasal and the following space in one commit. Katakana and idle passthrough are additional Tsugu checks. |
| Kana mode swap | [testHandleNormalRomajiNQ][toggle] | Resolve a pending nasal in the old script when switching between hiragana and katakana. |
| Two homophones | [testHandleSelectingPrev][prev], [testHandleSelectingCancel][cancel], [testHandleSelectingEnter][select] | Up and x restore the previous candidate. Cancellation restores the original reading, and Enter commits the new selection. |
| Exhausted homophones | [testHandleComposingSpaceOkurinashi][exhaust] | Advancing beyond the final candidate starts registration without a commit. |
| Interrupted verb ending | [testHandleComposingCancel][partial], [testHandleComposingOkuriari][okuri], [testHandleSelectingEnterOkuriari][enter] | Cancel an unfinished suffix while retaining the stem. Completing the suffix starts selection, and changing the candidate preserves the ending. |
| Complete verb ending | [testHandleComposingOkuriCancel][complete], [testHandleRegisteringOkuriCancel][unknown] | Cancelling a completed suffix restores the entire reading after either a hit or a miss. |
| Empty and abandoned registration | [testHandleRegisteringEnterEmpty][empty], [testHandleRegisteringCancel][abandon] | Empty Enter and cancellation of an outer registration return to the original reading without adding an entry. |
| Registered verb | [testHandleRegisteringOkuri][register] | Confirming registration commits the ending once. Tsugu additionally checks that the saved stem can be recalled. |
| Shift inside an initial syllable | [testHandleComposingEnter][late] | Shift on a vowel or intermediate consonant starts the reading with the pending letters intact. |
| Shift inside an ending | [testHandleComposingOkuriari2][vowel], [testHandleComposingOkuriari3][middle], [testHandleComposingOkuriariIncludeN][nasal] | A pending ending moves to the suffix as a unit. A single nasal at the boundary stays in the stem. |

## Scope and observations

The trials compare logical reading, candidate and commit transitions.
Uppercase initiates the reading in Tsugu, including where the reference
uses sticky Shift. Escape represents the cancel action. Space maps to
`Key::Space`. The tests assert Tsugu's own marked text and UTF-16 offsets.
They do not require identical prompt typography, mode notifications,
dictionary storage of okuri conditions or nested registration.

On the initial local run, five of eight trials passed. Three exposed
behavior differences. Enter in an empty registration passed through to
the host, cancelling a partial suffix erased the stem, and Space left a
pending nasal unresolved. The fixes consume those keys within the
relevant states. All eight replays then passed. An idle Space still belongs to the host.

A second pass added four trials. It exposed two forms of late Shift that
split a roman syllable, and a pending double n that swallowed the Space
boundary. These now pass along with a mode-switch and engine-switch control
that checks each pending unit is committed once. Double n and engine
switching are Tsugu-specific controls. All twelve trials pass locally.

This is a source-based comparison. Direct macSKK execution, InputMethodKit focus
changes, physical keyboard event mapping and candidate-window behavior
remain separate desktop checks.

[space]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L124
[toggle]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L130
[prev]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L2540
[cancel]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L2318
[select]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L2076
[exhaust]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L807
[partial]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L1251
[okuri]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L931
[enter]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L2099
[complete]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L1085
[unknown]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L1755
[empty]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L1647
[abandon]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L1742
[register]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L2023
[late]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L710
[vowel]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L946
[middle]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L963
[nasal]: https://github.com/mtgto/macSKK/blob/660b7cd737c6ce3ee4657c207512d0495d8795b0/macSKKTests/StateMachineTests.swift#L990
