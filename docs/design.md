# Tsugu — Your words, continued.

One person's input system for Apple Silicon. Judge changes by editing effort during real work. Keep private examples out of this repository. Prefer deleting unused behavior to accumulating compatibility flags.

## Decisions

1. Keep key handling and dictionary conversion in process. A stopped or saturated model worker must never prevent typing. Standard conversion and SKK own their transitions and share primitives.
2. Frontends own document identity and mutation. A completion is a suggestion until explicit acceptance. Discard results after focus, revision or selection changes. Send only bounded context over a local socket, never to a network service. Do not train automatically on surrounding text.
3. Prefer safe Rust. Confine platform calls to the adapter. Use the platform linker on Darwin and mold on Linux. Use Ohm for local iterations and upstream Cargo in CI.
4. Start dogfooding as soon as marked kana works. Then write sentences, try ordinary work, record corrections, and only then evaluate neural ranking against the same inputs. A command-line replay cannot certify a Mac application.
5. Keep models and dictionaries external and record origin, version, license and checksum privately before importing. Do not assume the code license covers training data.

## Acceptance sequence

| Stage | Evidence required before sign-off |
|---|---|
| M0 | Reproducible build, reference comparison, synthetic baseline |
| M1–3 | Type kana in multiple apps, mid-string edits, large dictionary lookup |
| M4–5 | Write complete sentences, adjust boundaries and use at work |
| M6–7 | Personal corrections and SKK including registration survive restart |
| M8–9 | Compare logits and ranked results with a pinned zenz reference |
| M10–11 | Accept, partially accept and dismiss prose and FIM completions |
| M12–14 | Regression corpus, verification, fault tests, latency and energy on target hardware |
| M15–16 | Recovery rehearsal, daily use across apps, clean CI and no critical defects |

Track implementation and observed results separately. Never promote a stage on compilation alone.
