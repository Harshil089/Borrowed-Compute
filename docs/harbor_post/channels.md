# HARBOR POST — channels

## The contract

One trait, `Channel` (channel/mod.rs): `dialect()`, `negotiate()` and
`exec(&Command) -> ExecResult`. The bottom of the stack is a `Framed` bridge over a
`Primitive` — the raw wire: send one payload, get one response. Seven named
implementations sit on that bridge, each declaring its dialect and native caps:

`SstiExec`, `DeserExec`, `CmdInjectExec`, `UploadExec`, `SsrfToService`,
`FileWriteExec`, `EvalExec` — built by `channel_for(&Primitive, wire)`; an unknown
dialect fails closed.

## The decorator stack

Outermost → inner:

```text
PeGate → BudgetGate → NonceFramer → IdempotencyGuard → RedactingAudit → Framed(wire)
```

- **PeGate** refuses a command past the ceiling, an unlisted verb above PE1, or a
  never-by-default verb (see `safety.md`).
- **BudgetGate** reserves one command per send; breach refuses, never queues.
- **NonceFramer** wraps the command between fresh nonce markers and slices the
  response back out, capping at 64 KiB and recording framing anomalies.
- **IdempotencyGuard** replays a tagged command from the first send, so a retried
  stage cites the original wire instead of re-sending.
- **RedactingAudit** stores the framed command and the raw response in the CAS,
  redacts the response before it travels further, appends one JSON line per command
  to `post-audit.jsonl`, and keeps the entry in the shared `RecorderState`.

`stack(inner, StackConfig, budget)` builds the whole stack and returns it with the
recorder state.

## The reference wire

`LocalWire` (wire.rs) executes each framed payload through `sh -c` (Unix) or
`cmd /C` (Windows). It is the primitive `sidle harbor post` binds and the wire the
tests use to exercise the full stack without a network. A production transport
implements `Primitive` the same way and takes its place beneath the bridge.

## Negotiation

`negotiate()` probes every axis (`Axis::ALL`) with dialect-aware probes and fills
`Caps` from what the primitive *proved* — an axis the probe did not prove stays
`false`. If the echo probe fails, negotiation errors: a channel that cannot echo is
down.