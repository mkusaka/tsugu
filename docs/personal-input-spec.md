# Personal input contract

These are provisional bindings pending daily use. Keep fixtures synthetic.
Record a private replay for every input loss, stale result or surprising conversion.

| Intent | Starting behavior |
|---|---|
| Enter standard / SKK | Control Shift J / Control Shift S |
| Hiragana / katakana / ASCII | Kana or F6 / F7 / Eisu or F10 |
| Convert / cycle | Space, then Space, Down or Up |
| Change standard segment | Left / Right during conversion |
| Resize | Shift Left / Right |
| Partial commit | Control Return |
| Predict during standard composition | Tab before candidate selection |
| Accept a visible prose suggestion | Tab for all, Shift Tab for one extended grapheme cluster |
| Reconvert selected text | Control Shift R, then Return to replace or Escape, Backspace or forward Delete to preserve the selection |
| Dismiss / confirm | Escape / Return |
| Start SKK conversion | Uppercase initial, uppercase okuri boundary |
| Preserve application bindings | Pass through Command, Option and unknown shortcuts |

Preserve manually chosen spaces around Latin tokens. Do not normalize identifiers in
committed code. Keep dictionary-only conversion available while models load.
Do not automatically persist raw application context. Learn phrases explicitly
and scope them to the application and language.

## Native permissions

Start with empty allowlists in the private state directory. Each entry is an
exact application bundle ID. Restart the IME after changes. Permissions cover
every document in that application. Keep sensitive apps out of these lists.

| File | What the entry enables |
|---|---|
| `conversion.allow` | Request local ranking for a conversion reading. Keep dictionary candidates usable while waiting. |
| `conversion-context.allow` | With `conversion.allow`, include up to 40 committed UTF-16 units immediately before the marked range. Exclude marked and following text. |
| `generation.allow` | With `conversion.allow`, allow at most one generated candidate at the end of the list. It stays unselected until the user chooses it. |
| `precompute.allow` | With conversion and generation permission, warm local inference after 90 ms of idle hiragana composition. No speculative result is displayed. |
| `learning.allow` | Store confirmed reading and candidate pairs under the bundle ID and language `kana`. Enable conversion ranking to use preferences. |
| `reconversion.allow` | Explicitly reconvert a selection of 1–128 UTF-16 units. Recheck the app, range and text before replacing. |
| `completion.allow` | For a collapsed caret, read at most 128 UTF-16 units before and 64 after it for prose completion. |
| `ghost.allow` | With `completion.allow`, permit an inline preview where geometry allows it. Otherwise use the candidate panel. |

Conversion context and candidate generation are independent additions to
ranking. Neither enables prose completion or learning. Explicit SKK dictionary
registration is a separate action shared across clients.

Dismiss a prose preview on focus or context changes. Recheck the bounded window
while the suggestion is visible and before acceptance. Reject acceptance after
five seconds even if the timer is late. With no active composition or valid
suggestion, leave Tab to the host.

## Editor completion

Enable `tsugu.enabled` only for trusted local work. Use the editor's inline
acceptance commands. To prevent competing Tab actions, leave the editor bundle
out of the IME's `completion.allow` when using the extension. The focused file
must have one empty selection. Requests contain up to 4,096 UTF-16 units before
and 1,024 after the caret. Filename exclusions cannot protect secrets embedded
in ordinary source code.

The optional `tsugu.symbols` and `tsugu.definitions` lookups accept ASCII
identifiers of up to 64 characters. Definition lookups use already open files
in the same workspace folder. See the [editor guide](../frontends/vscode/README.md)
for provider privacy and session statistics.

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

## Literal words in standard composition

Put one lowercase ASCII word per line in the optional private
`literal-words.txt` beside the user dictionary. Restart the session with a
freshly loaded profile. For example, a line containing `main` keeps
`mainに` intact while `mainichi` still becomes まいにち. The rule applies
to an entire token. SKK keeps its streaming romanization. Only regular
UTF-8 files up to 64 KiB are read. Blank lines and entries outside 1–64
lowercase ASCII letters are ignored. Snapshots include this file.

Paths with a filename extension and identifiers such as UTF-8 keep
internal slashes and hyphens. Simple lowercase input still uses a slash
for ・ and a hyphen for ー.
