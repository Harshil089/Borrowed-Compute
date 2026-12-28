# HARBOR POST — safety

## The five safety classes

Every command names the PE class it needs (`pe.rs`); the gate checks
`needed <= ceiling` before the command travels:

| Class | Meaning |
|---|---|
| PE0 | nothing on the target (negotiation, local) |
| PE1 | read-only probes |
| PE2 | local writes |
| PE3 | direct egress |
| PE4 | arbitrary execution |

The default ceiling is **PE1**. Above PE1 every verb must be on the allowlist
(`pe::ALLOWLIST`, 31 verbs) unless `allow_arbitrary` lifts that requirement — but
the never list still applies.

## The never list

`rm`, `systemctl`, `apt`, `crontab`, `docker`, `kubectl` refuse without
`allow_arbitrary`, even at a PE4 ceiling: they are the verbs an operator most wants
and most regrets.

## The budget

`PostBudget` defaults to 200 commands per session. The budget gate reserves one
command per send *before* the wire; a breach refuses rather than queues, so an
unbounded stage cannot keep spending after the ceiling.

## Verdicts

A response is proof only when the framed body differs from the echoed command
(`frame::execution_proof`): identical → **Inconclusive**, no markers →
**Failed**. A stage that cannot prove never lifts its claim into `Caps` or into the
impact derivation.

## Fail-closed activation

A finding without a primitive, or with an unknown dialect, refuses to activate.
An echo probe that fails during negotiation is "down", not "weaker".

## Conservative choices recorded

- P0 negotiates only — no host contact beyond the echo probe.
- G-10 (bounded DNS exfil) stays idle without a declared `dns_domain`.
- The cleanup manifest never deletes: PE2+ writes name their undo, and the
  read-only session says so.