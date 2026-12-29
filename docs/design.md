# Tsugu — Your words, continued.

One person's input system for Apple Silicon. Judge changes by editing effort during real work. Keep private examples out of this repository. Prefer deleting unused behavior to accumulating compatibility flags.

## Decisions

1. Keep key handling and dictionary conversion in process. A stopped or saturated model worker must never prevent typing. Standard conversion and SKK own their transitions and share primitives.
2. Frontends own document identity and mutation. A completion is a suggestion until explicit acceptance. Discard results after focus, revision or selection changes. Send only bounded context over a local socket, never to a network service. Do not train automatically on surrounding text.
3. Prefer safe Rust. Confine platform calls to the adapter. Use the platform linker on Darwin and mold on Linux. Use Ohm for local iterations and upstream Cargo in CI.
4. Start dogfooding as soon as marked kana works. Then write sentences, try ordinary work, record corrections, and only then evaluate neural ranking against the same inputs. A command-line replay cannot certify a Mac application.
5. Keep models and dictionaries external and record origin, version, license and checksum privately before importing. Do not assume the code license covers training data.

## Context and ownership

The native controller owns composition state and correlates asynchronous results
with its current revision. It checks that the foreground bundle matches the IMK
client and rejects secure input before collecting context. Permissions apply to
the whole app. Leave a bundle disabled if any of its documents must remain
outside that permission. A secure-input flag cannot identify every sensitive
field. See the [input contract](personal-input-spec.md) for separate permissions
for conversion, context, generation, learning and completion.

An editor request uses a random per-open-document scope. Paths stay out of the
daemon payload. Changing windows or workspace folders cancels outstanding work.
The extension can ask installed language providers for identifiers only after
separate opt-ins. Those providers control their own data handling. Keep both
lookups disabled unless their offline behavior has been verified.

## Latency and fallback

Show dictionary results immediately. The IME gives a ranking job 50 ms and the
daemon budgets 40 ms from receipt for the worker. A late response leaves the
local candidates available. A prompt fallback does not establish neural quality.
Measure the fraction of completed model evaluations and the effect on candidate
order separately from response time.

When an app explicitly enables generation, use the separate `offer_async`
operation. It permits 500 ms of background computation after displaying
the dictionary. A live panel may append one suggestion for up to 520 ms
from submission. After 50 ms it must never change the selection or rewrite
marked text. An edit, a new conversion or a reset invalidates the pending
work. This budget is independent of the 50 ms neural conversion target.
Retain `offer` for the original 40 ms diagnostic comparison.

The 100–200 ms target for first useful model output includes prompt processing
and presentation. The editor's 55 ms debounce, optional provider waits and socket
deadline are separate costs. A cached continuation and a cold prompt need
separate measurements. Record hardware, input length, backend and cache state
in the [performance ledger](performance.md). Check actual application latency,
idle residency and power through [desktop trials](../frontends/macos/TRIALS.md).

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

## Daemon resource boundaries

Bound local connection setup to the smaller of the request budget and a
10 ms cancellation interval. A saturated listener cannot make the single
adapter worker wait for the daemon to accept more connections. Check the
same absolute deadline during writes and reads, including partial frames.

On Apple Silicon a dispatch source listens for warning and critical memory
pressure. Invalidate neural work and cached answers, drop both resident
weight references, and suppress new loads for 30 seconds. The cooldown
survives idle eviction and explicit unload. In-flight owners may retain
weights until their operation exits. A loader that finishes after eviction
discards the old generation. Continue serving local dictionary and history
requests during the cooldown. No timer reloads the models automatically.
