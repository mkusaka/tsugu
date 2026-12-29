# Personal input contract

These are provisional bindings pending daily use. Keep fixtures synthetic.
Record a private replay for every input loss, stale result or surprising conversion.

| Intent | Starting behavior |
|---|---|
| Enter standard / SKK | Control Shift J / Control Shift S |
| Hiragana / katakana / ASCII | Kana or F6 / F7 / Eisu or F10 |
| Convert / cycle | Space, then Space or arrows |
| Change standard segment | Left / Right during conversion |
| Resize | Shift Left / Right |
| Partial commit | Control Return |
| Predict during composition | Tab |
| Dismiss / confirm | Escape / Return |
| Start SKK conversion | Uppercase initial, uppercase okuri boundary |
| Preserve application bindings | Pass through Command, Option and unknown shortcuts |

Preserve manually chosen spaces around Latin tokens. Do not normalize identifiers in
committed code. Keep dictionary-only conversion available while models load.
Do not automatically persist raw application context. Learn phrases explicitly
and scope them to the application and language.

## Daily trials

1. Type a short kana sentence, insert a correction before a supplementary character,
   switch clients, and check both marked ranges.
2. Write a mixed Japanese and English review, including a symbol and abbreviation.
   Count keystrokes and replacements with the previous IME and Tsugu.
3. Repeat with SKK. Test registration, a daemon restart, an unknown word and an
   inflected verb. Revert on any missing or double commit.
4. Test prose and code completion with rapid edits, a switched tab, a moved cursor,
   cancellation, no model and an unresponsive daemon. No stale edit may be applied.

Outstanding personal decisions include keyboard layout, punctuation preferences,
unused romaji aliases and the set of applications eligible for completion.
