# HARBOR POST — architecture

Post-exploitation over a *declared execution primitive*, not a stager. The mode
activates on a confirmed finding that carries a `Primitive` (finding.rs), negotiates
what the primitive can do, climbs a rung ladder of bounded probe stages, and closes
with a cleanup manifest and a chain-of-custody walk over its own records.

```text
findings.json ──activate──> Activation ──bind(primitive wire)──> PostMode
PostMode ──session()──> Session ──climb(rung)──> records + cleanup.json + post.json
```

## Placement

Everything lives under `bc_harbor::harbor_post` (feature `harbor-post`):

| Module | Role |
|---|---|
| `channel` | the `Channel` trait, the `Primitive` bridge, the decorator stack |
| `dialect` | the nine command dialects: quote, wrap, wire names |
| `frame` | nonce framing (`HPRB`/`HPRE`), slicing, `ExecutionProof` |
| `pe` | safety classes PE0–PE4, allowlist, never list, command budget |
| `negotiate` | the capability probes and the `Caps` they fill |
| `idempotency` | tagged-command replay |
| `stage` | the twelve stages G-01…G-12 |
| `ephemeral` | host classification (serverless/pod/container/VM/bare) |
| `cleanup` | the cleanup manifest |
| `impact` | impact derivation and bounded DNS exfil (RFC 4648 base32) |
| `pivot`, `cloud` | reach classification, cloud metadata probes |
| `wire` | `LocalWire`: the reference primitive (local shell) |

## Activation is fail-closed

`activate(finding_id, scope, evidence, opts)` resolves the finding from
`<evidence>/findings.json`. A finding without a primitive, or with a dialect the
harness does not know, refuses to activate — it never degrades to a weaker mode.

## The ladder

Rungs P0–P7 admit leading prefixes of the twelve stages (0/3/5/7/9/10/11/12). Each
rung *adds* stages; a climb never loses the records below it. P0 is negotiation only
(a conservative choice, recorded: it touches the host not at all).

## Evidence

Under the evidence root: `post.json` (the records), `cleanup.json`/`cleanup.md`
(the manifest), `post-audit.jsonl` (one line per command), `cas/` (the framed
commands and raw responses, redacted before storage). Every record carries
`origin` (the activating finding id) and `prev` (the previous record index);
`verify_chain` walks the DAG from the last record to the head.