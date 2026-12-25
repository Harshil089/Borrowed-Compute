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

- `bc harbor categories` — the registry: slug, kind, blast class, description.
- `bc harbor probe <slug> <host> --port <n>` — runs the category's probes over HTTP/1.1
  and prints the confirmations; the run's cassette lands in a scratch evidence directory.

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