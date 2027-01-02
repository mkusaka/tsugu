# Private regression checks

Run these checks only on a trusted local machine. They use the release CLI and
an isolated daemon over standard input. No network, editor, keyboard driver,
running daemon, default dictionary directory or configured model is needed.
Use the built-in synthetic checks in public CI. Keep private examples, failure
notes and local reports outside version control.

## Start with six synthetic examples

From the repository root, build the tools and run the synthetic checks.

```sh
cargo +ohm build --locked --release -p tsugu-completion --bins
python3 tests/private_golden.py --self-test
```

For personal trials, create a new private directory outside the checkout.
Set the variable to an absolute filename. Initialization creates a mode-0600
starter file and refuses to overwrite an existing file.

```sh
mkdir -m 700 "$HOME/.tsugu-golden"
export TSUGU_GOLDEN="$HOME/.tsugu-golden/cases.jsonl"
python3 tests/private_golden.py --init
python3 tests/private_golden.py --private
```

Edit the file locally and repeat the last command. Use a private, unshared
directory on an encrypted local volume. The parent directory must be owned by
the current user with mode 0700. The file must be a regular single-link file
owned by the same user, mode 0400 or 0600. Links at the file or immediate
directory are refused. The script accepts 1–500 UTF-8 JSON lines up to 2 MiB
in total. No empty lines, duplicate keys, extra fields or embedded NULs.

## Case format

Every row has a `kind` and an `expected` string. Comparisons are exact,
including whitespace and Unicode representation. Empty expectations can test
cancellation or abstention. The starter contains an example of every kind.

| Kind | Input | What is checked |
|---|---|---|
| `ime` | `keys`, optional `dictionary` and `literals` | Standard input, including the final flush |
| `reconvert` | `selection`, `reading`, optional `dictionary` and `moves` | Recovered reading before navigation and exact Enter commit afterwards |
| `skk` | `keys`, optional `dictionary` | SKK capitalization, okuri and conversion |
| `typo` | `learn`, `value`, `prefix` | Learn a correct reading and surface, then correct the supplied typo |
| `text` | `prefix`, optional `suffix` and optional pair `learn`, `value` | Exact continuation returned for the text context |
| `code` | As for text, plus `language` and optional `operation` and `symbols` | Local code continuation including suffix handling |

For `reconvert`, supply the selected text verbatim (1–128 UTF-16 code units)
and its full initial reading. An optional sequence of up to 64 uppercase
letters moves left or right between clauses (`L`, `R`) or up or down
between candidates (`U`, `D`). The runner then presses Enter. A case
fails if the reading differs even when the committed text matches.
For example, the first right arrow focuses the first clause and Down
chooses the next spelling.

```json
{"kind":"reconvert","selection":"今日は日本語です","reading":"きょうはにほんごです","moves":"RD","expected":"京は日本語です"}
```

These cases use the standard session and the same optional SKK dictionary
as `ime`. They do not access the system selection or test range replacement
in a host application.

In `keys`, a space requests conversion, `\n` presses Return, `\t` presses Tab,
`\b` is Backspace and `\u001b` is Escape. The optional dictionary is inline
UTF-8 SKK data added to the sample lexicon for one row. For example:

```json
{"kind":"ime","keys":"a \n","dictionary":"あ /亜/\n","expected":"亜"}
```

An IME row may include a `literals` string containing one lowercase ASCII
word per line (1–64 letters each). For example, this row exercises the
optional literal word list alongside Japanese input.

```json
{"kind":"ime","keys":"mainに","literals":"main","expected":"mainに"}
```

For code, `operation` defaults to `complete`. Choose `preview` to check
the automatic editor request. Supply up to 32 ASCII identifiers of up
to 64 characters each, separated by single spaces. No editor provider
runs during replay. The following case checks that an identifier finishes
before an existing suffix.

```json
{"kind":"code","language":"typescriptreact","operation":"preview","prefix":"<UserProf","suffix":"Card />","symbols":"UserProfileCard UserProfileList","expected":"ile"}
```

Each case starts from a fresh profile. Seed history with a `learn` prefix and a
`value` continuation in the same row. Nothing learned by one row is available
to another. The runner clears inherited model and profile settings. Results
cover dictionary, history and deterministic fallback behavior. They cannot
certify neural model quality, actual application delivery or live adoption.

## Reading the result

Exit 0 means every supplied case matched. Exit 1 indicates one or more
mismatches. Exit 2 indicates incomplete validation or execution. Only aggregate
counts per fixed category are printed. A total of zero means untested.
To isolate a regression, replay a smaller private subset. Do not paste the
source cases or raw outputs into issue reports.

Cases pass to child processes over stdin. Output and diagnostics are captured
or discarded. Temporary profiles, including dictionary overlays and SQLite
data, are created beside the private corpus and removed on normal exit.
Interruption or a crash can leave files in that private directory. Cleanup is
ordinary deletion and does not promise secure erasure.
