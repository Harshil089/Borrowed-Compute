# bc-harbor

HARBOR MODE: scoped, budgeted adversarial testing of the operator's own web assets.
Scope file in, evidence DAG out. See the master prompt (PART 0–4) for the design.

## Gates

The harness tests itself, so a category regression is a build failure:

- `make harbor-selftest` — every HTTP category (the 40 whose probes are HTTP paths) runs
  unmodified against two loopback fixtures: the seeded router (one bug per category, the
  `seeded-*` needles the oracles watch for) and the control router (clean body, hardened
  headers everywhere). Gates: recall ≥ 0.85 against the seed, precision ≥ 0.90 against
  control; misses and false positives are listed, not hidden.
- `make harbor-mutate` — the cassette regression net: a recorded run replays byte-exact,
  a mutated environment fails replay loudly ("diverged"), and a mutated script flips the
  oracle verdict to quiet. Evidence that does not replay does not count.

## CLI

With the `harbor` feature (`cargo build -p bc-cli --features harbor`):

- `sidle harbor categories` — the registry: slug, kind, blast class, description.
- `sidle harbor probe <slug> <host> --port <n>` — runs the category's probes over HTTP/1.1
  and prints the confirmations; the run's cassette lands in a scratch evidence directory.

## Desktop (private build)

Public `bc-desktop` releases compile without Harbor (`default = []`). To build the
desktop app locally with Harbor enabled in the Agent page:

- Run in dev: `cargo run -p bc-desktop --features harbor-tools`
- Release binary: `cargo build -p bc-desktop --release --features harbor-tools`
- Tauri bundle (inside `apps/bc-desktop`): `npx @tauri-apps/cli@2.12.4 build --features harbor-tools`

## PART 3 — transport layer

Every category rides the `Transport` trait (`name` / `round_trip`); `run_job` propagates
the asset's port to each request, so a transport's own default (80 HTTP, 53 DNS, 8009 AJP,
9000 `FastCGI`, 443 TLS) only applies when the asset leaves the port unset.

- `transport/raw_h1.rs` — raw HTTP/1.1 on a deadline-controlled socket: `dial`, `send`,
  `recv_exact`, `recv_until`.
- `transport/tls.rs` — a hand-rolled `ClientHello` builder (no rustls opinion): version,
  cipher list, extension list and order, GREASE injection, SNI, ALPN, session tickets,
  key-share groups including the X25519MLKEM768 hybrid (0x6399), certificate
  compression. `TlsProbe` never completes the handshake: it sends one `ClientHello`,
  parses the single `ServerHello` record, and the body is the parsed `summary()` line —
  printable extension payloads render as `ext(N)="text"` so needles in server-chosen
  extensions reach the oracle.
- `transport/desync.rs` — the request-splitting engine: prelude variants (CRLF, bogus
  method, incomplete header, Content-Length mismatch, chunk-size mismatch, TE case
  variance), H1 / H2 / H2-downgrade modes, canary requests, and a verdict that reports
  the order shift (canary before victim marker) or a two-hop (canary on conn2).
  `detect` and `stacked` (multi-round) use a half-close so fixtures see EOF.
- `transport/h3_quinn.rs` — HTTP/3 over **quinn** (not iroh): ALPN advertisement and
  the h3 probe path.
- `crates/harbor-oob` — the out-of-band correlator: three loopback sinks (HTTP, DNS,
  TLS-SNI) with nonce-tagged hits, `subdomain(nonce)`, and a bounded `wait`. Standalone
  deps: tokio + thiserror.

`tests/nonhttp.rs` runs the four non-HTTP categories (`ajp_probe`, `fcgi_probe`,
`dns_rebind`, `tls_config`) through the real `run_job` path against hand-built protocol
fixtures, so a confirmation means transport → oracle → finding works against a live socket.

## PART 4 — the category matrix

Forty-four categories (C-01..C-44), each a closed registry entry: a per-slug module under
`src/categories/<slug>.rs` and its payload data under `src/categories/data/<slug>.toml`.
The module registers slug, kind, blast and description; the data file carries the probes
and the six-part matrix body — surface, primitives, oracle, FP control, escalation,
evidence. All six parts must be present and non-empty; `Category::parts` is a data error
otherwise, never a silent default. `categories::MATRIX` records how each C-number maps
onto the registry slugs (overlapping surfaces share a slug).

Every data file now carries, alongside its category probes:

- a **control probe** (`role = "control"`, no oracles) — the clean run the FP control
  compares against; the executor records its artifacts and never confirms on it;
- a **matrix probe** keyed on the seeded fixture's needles, so the per-slug gate can
  assert recall; the differential categories (`idor`, `bfla`) additionally carry a
  baseline probe and a diff-oracle differential.

The per-category gates live under `tests/harbor/` — one file per slug, wired into the
`harbor` test binary via `tests/harbor.rs`:

- `six_part_body_is_complete` — all six parts parse and are non-empty;
- `fires_on_seed_and_stays_quiet_on_control` (the 40 HTTP categories) — the probes fire
  against the seeded router and confirm nothing against the control router;
- `control_probe_carries_no_oracles` (the four non-HTTP categories) — the control probe
  is present exactly once and carries no oracles.

Gates: `cargo test -p bc-harbor` (lib, harbor, mutate, nonhttp, selftest),
`make harbor-test`, `cargo check --workspace --exclude bc-desktop`,
`cargo build -p bc-cli --features harbor`.
## PART 5 — oracles

The oracle layer turns exchanges into verdicts. `src/oracle.rs` carries twenty-seven
families, each ranked:

- **Strong** — `execution_canary`, `oob_callback`, `state_invariant`, `access_delta`;
- **Medium** — `content_signature`, `boolean_pair`, `error_signature`, `browser_state`,
  `cross_site`, `configuration`, `information_disclosure`, `request_routing`, `protocol`,
  `resource`, `integrity`, `logic`;
- **Weak** (always need a second family) — `timing_delta`, `length_delta`, `status_delta`,
  `header_delta`, `cache_state`, `timing`, `network`, `diff`.

`OracleSpec` carries the expectation, the sample count (default 5), the baseline and
control refs, the tolerance and the significance level; `OracleSpec::validate` refuses a
delta family without both refs and at least three samples. The helpers
`median`, `mad`, `coefficient_of_variation`, `needs_resample`, `timing_verdict` and
`delta_verdict` implement the statistics: a timing delta fires when the median of the
sample series beats the baseline median by the significance margin; a length delta
carries a default tolerance of 0.05 times the baseline median; fewer than three
baselines or five samples is inconclusive, never a quiet.

The confirmation ladder (`src/ladder.rs`) ranks every finding: `Probe`, `Confirm`,
`Exploit`, `Bound` — `reportable()` is `Confirm` and above, and `severity_cap` caps the
reported band per rung. `src/suppress.rs` holds the false-positive controls: echo
collapsing (`collapse_key`, `Collapser`), `waf_blocked`, `cdn_error`, `login_redirect`
and the echo-kind verdicts — a raw echo is quiet, a divergent one can fire.
`tests/oracle_selftest.rs` replays four cassettes through the scripted transport: a
positive, a negative, a marginal (noise) and an inconclusive case.

## PART 6 — exploit synthesis

`src/exploit.rs` builds the proof of concept: `PoC` with steps, preconditions, expected
and observed behaviour, the reproduction, the artifact list, and the flavor —
`Deterministic` (three of three must fire) or `Statistical` (at least five reproductions
with a stated rate). `minimize` drops steps while the PoC still fires, capped at twenty
iterations. `src/rawrepro.rs` renders the raw forms: the openssl s-client command, the
HTTP/2 curl frame dump, the `ncat` printf script and the headless-chrome browser HTML.
`src/chains.rs` records the six known composition chains (open redirect to auth bypass,
SSRF to exposed env, upload extension to path traversal, cache poisoning to stored XSS,
IDOR to GraphQL introspection, SSTI to SSRF) and `bump` lifts a severity one band per
link, capped at critical.

## PART 7 — evidence and reporting

`src/cvss.rs` carries the CVSS 4.0 vector and its approximate ease-point score with the
report's severity bands; `src/cwe.rs` maps every category slug to its CWE id, falling
back to the generic 200. `src/dedupe.rs` merges finding keys at a 0.85 Jaccard threshold
with variant counts; identical keys always merge. `src/adapters.rs` renders the
bug-bounty JSON shapes — HackerOne, Bugcrowd, Intigriti, YesWeHack and a generic shape —
and `validate_before_upload` refuses anything the ladder has not earned. `src/vault.rs`
seals artifacts under a local blake3 keystream key (`vault.key`, mode 0600), so the
evidence directory can leave the machine sealed.

The CAS redaction now strips bearer tokens, JWT-shaped tokens and AWS access key ids
before an artifact lands; `sidle harbor probe` gains `--no-redact` for the operator who
wants the evidence as sent. `Report::build_full` attaches `FindingDetail` sections —
title, severity with the CVSS vector and score, CWE, asset, endpoint template,
precondition, numbered steps, expected versus observed, impact, remediation,
reproduction commands, artifacts, first and last seen, run id — and `severity_gate`
holds the line: a band above medium requires the bound rung, critical additionally
requires a composed chain.

## PART 8 — safety, scope, ops

Five blast classes: `R0` read-only, `R1` idempotent write, `R2` creates state, `R3`
destructive, `R4` unbounded. The policy table carries the per-category defaults and a
profile may only lower them; `Policy::configure` takes the ceiling and the read-only
host list, and `sidle harbor run --blast-ceiling R0..R4` lowers further at activation.

The kill switch is a file: `halt()` writes `evidence/HALTED`, the scheduler checks it
before each dispatch and drains within one job — the in-flight job completes, nothing
new starts. The file persists across restarts, so a restart never resumes a halted
host; `resume` removes it, idempotently. `sidle harbor halt/resume --evidence <dir>` drive
the same file.

The account pool (`src/accounts.rs`) loads `tests/harbor/accounts.toml`: role labels
(`anonymous`, `user`, `admin`), TTL leases that hand an entry to exactly one holder,
session-death detection (`session_dead` marks an entry dead and re-leases it),
re-auth, and a drift alert when the file's state disagrees with the pool's memory.
A lease for a missing role or an exhausted pool errors — it never silently falls back.

Scope enforcement sits at egress: the `ScopedTransport` decorator resolves, checks
`matches_addr` and drops before dial, so an out-of-scope name never reaches the
network. `--allow-out-of-scope` is explicit: each pass logs a warning and lands as a
note on the evidence trail (`ScopedTransport::out_of_scope_notes`, persisted with the
finding under migration `0003`). The budget layer throttles at `rps`, pauses the host
at the concurrent cap and alerts on the daily byte and per-run request ceilings —
`tracing::warn!`, never a silent truncate.

## PART 9 — integration

`src/mode.rs` defines the mode registry contract: `trait Mode { name, status }` with
`ModeStatus::{Active, Halted, Unavailable}`; `HarborMode` implements it and the
registry lists `["harbor"]`. `src/config.rs` parses `harbor.toml` — the committed shape
lives in `harbor.example.toml` at the repo root, the operator's copy is git-ignored —
with strict blast-ceiling parsing and validation. `sidle harbor run --scope <path>
--evidence <dir> [--read-only h1,h2] [--blast-ceiling R0..R4] [--allow-out-of-scope]`
activates the gate and reports the activation; `sidle harbor halt/resume` drive the kill
switch. The CLI subcommands are the mode surface: `--mode harbor` selects this crate,
and the subcommands run within it.

Determinism is gated: `tests/harbor/determinism.rs` runs the same fixture profile twice
and requires identical confirmations and identical content-addressed artifact hashes,
then replays a recorded cassette through the `ReplayTransport` with the network down —
a dead port refuses the live path, the replay reproduces the run byte-exact. The
desync gate (`tests/harbor/desync_sync.rs`) runs the four smuggling preludes against
the honest fixture stack: distinct prelude bytes, no order shift, no two-hop leak.

Two further seams keep the integration surface honest: `src/client/browser.rs` holds the
browser slot for the `browser_state` family — a scripted `Browser` serves prepared
renderings and errors loudly when the script runs out — and `src/ai/` holds the model
side: `llm.rs` (one completion per prompt, empty prompts refused), `mcp.rs` (the category
matrix exposed as tools) and `agent.rs` (a proposing agent: the model suggests, the
policy and the scheduler dispose).

See `docs/harbor/capabilities.md` for the operator-facing capability list.
