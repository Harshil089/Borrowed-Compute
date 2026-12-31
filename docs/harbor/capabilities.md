# HARBOR MODE — capabilities

The operator-facing list of what the harness does, what it needs and what it promises.
Implementation detail lives in `crates/bc-harbor/README.harbor.md`; this page is the
contract.

## What it does

Scoped, budgeted adversarial testing of web assets you own. Every request passes four
layers before it leaves the machine:

1. **Scope** — the host must resolve inside the declared `include` list and outside
   `exclude`. Enforcement is at egress: the transport decorator drops before dial.
2. **Policy** — the blast ceiling (`R0` read-only … `R4` unbounded) and the read-only
   host list cap what a category may do. A profile may only lower the defaults.
3. **Budget** — requests per second per host, a concurrent cap, a daily byte ceiling
   and a per-run request ceiling. Throttle → pause → alert (`tracing::warn!`), never a
   silent truncate.
4. **Gate** — the HALTED file. `halt()` drains within one job and persists across
   restarts; `resume` lifts it.

## Command surface

```
sidle harbor categories                       # list the category matrix
sidle harbor probe <slug> --host <host>       # run one category against a host
sidle harbor run --scope <path> --evidence <dir>
             [--read-only h1,h2] [--blast-ceiling R0..R4] [--allow-out-of-scope]
sidle harbor halt   --evidence <dir>          # kill switch: drain within one job
sidle harbor resume --evidence <dir>          # lift the kill switch
```

`--read-only` merges extra hosts into the scope file's list; a read-only host caps at
`R0` (GET/HEAD/OPTIONS only). `--allow-out-of-scope` is explicit: every out-of-scope
pass logs a warning and lands as a note on the finding (persisted with the row).

## Private desktop build

Public `bc-desktop` releases do not include Harbor. For a local private desktop build
that exposes the `harbor` tool in the Agent page, pass `--features harbor-tools`:

```
cargo run -p bc-desktop --features harbor-tools
```

Or from `apps/bc-desktop` for a bundled build:

```
npx @tauri-apps/cli@2.12.4 build --features harbor-tools
```

## Configuration

`harbor.example.toml` (repo root) is the committed shape; copy to `harbor.toml`
(git-ignored) and edit. Fail-closed: a missing, malformed or empty scope file refuses
activation. Budget defaults: `rps = 5`, `concurrent = 10`, `bytes_per_day = 200MB`,
`requests_per_run = 250000`.

## Categories and oracles

46 category slugs across injection, access control, exposure, transport and client-side
families; each carries the six-part matrix body (surface, primitives, oracle, fp_control,
escalation, evidence). Oracle families rank: strong (`execution_canary`, `oob_callback`,
`state_invariant`, `access_delta`), medium (`content_signature`, `boolean_pair`,
`error_signature`, `browser_state`), weak (`timing_delta`, `length_delta`,
`status_delta`, `header_delta` — always need a second family). A finding needs two
distinct families with at least one non-weak confirmation.

## Evidence and reporting

Every exchange lands in a content-addressed store (blake3, redacted by default) and a
replayable cassette. The report carries CVSS 4.0 vectors, CWE ids, numbered reproduction
steps and adapter shapes for the five major bug-bounty platforms. The severity gate
holds the line: above medium requires the bound rung, critical additionally requires a
composed chain.

## Determinism and replay

Two runs of the same profile agree exactly (confirmations and artifact hashes). A
recorded cassette replays byte-exact with the network down: `sidle harbor replay` re-executes
from the cassette, and any divergence fails loudly.

## Ops checklist

- [ ] Scope file exists, parses, and carries a non-empty `include`.
- [ ] Blast ceiling set to what the engagement allows (a profile may only lower).
- [ ] Accounts (if any) live in `tests/harbor/accounts.toml` with role labels and TTLs.
- [ ] Evidence root is durable and excluded from version control.
- [ ] `halt` rehearsed once per engagement; `resume` verified.