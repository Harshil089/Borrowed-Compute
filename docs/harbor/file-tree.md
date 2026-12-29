# HARBOR MODE — file tree

What lives where, with a one-line purpose per entry. The crate root is
`crates/bc-harbor/`.

```
harbor.example.toml                     committed config shape (operator copy is git-ignored)
docs/harbor/
  capabilities.md                       operator-facing capability list and contract
  file-tree.md                          this page
crates/bc-harbor/
  README.harbor.md                      crate doc: the PART 0–9 implementation notes
  Cargo.toml
  migrations/
    sqlite/    0001_init, 0002_part5, 0003_part8    schema per dialect
    postgres/  0001_init, 0002_part5, 0003_part8
  src/
    lib.rs                              module registry
    accounts.rs                         account pool: roles, TTL leases, session death, re-auth, drift
    adapters.rs                         bug-bounty JSON shapes (H1, Bugcrowd, Intigriti, YWH, generic)
    ai/
      llm.rs                            LLM seam: one completion per prompt, empty prompts refused
      mcp.rs                            MCP seam: the category matrix as tools
      agent.rs                          minimal agent: the model proposes, the policy disposes
    budget.rs                           rps throttle, concurrent pause, byte/request ceilings
    cas.rs                              content-addressed store (blake3) with redaction
    cassettes.rs                        replayable per-job cassettes (.jsonl)
    categories/                         the 46 category slugs + the six-part matrix
      mod.rs                            registry, trait, six parts
      data/*.toml                       one file per category
    chains.rs                           the six known composition chains
    client/
      browser.rs                        browser seam for the browser_state family
    config.rs                           harbor.toml parsing and validation
    cvss.rs                             CVSS 4.0 vector, ease-point score, severity bands
    cwe.rs                              category slug -> CWE id
    dedupe.rs                           0.85 Jaccard merge with variant counts
    error.rs                            the crate error type
    exec.rs                             run_job: probe loop, oracles, inconclusive tracking
    exploit.rs                          PoC synthesis, minimize, deterministic/statistical flavors
    finding.rs                          the Finding record (confirmations, notes, rung, chain)
    fingerprint/                        profiles.toml + fingerprint matching
    gate.rs                             HarborMode: activate, halt, resume, status
    job.rs                              Job and plan()
    ladder.rs                           Probe/Confirm/Exploit/Bound ranks
    mode.rs                             mode registry trait + ModeStatus
    oracle.rs                           the 13 oracle families, ranking, statistics
    policy.rs                           blast classes R0..R4, per-category defaults
    rawrepro.rs                         openssl/curl/ncat/headless-chrome raw forms
    report.rs                           Report build/write, FindingDetail, severity gate
    scope.rs                            scope matching and resolution
    scheduler.rs                        dispatch, concurrent cap, drain-on-halt
    store.rs                            findings persistence (sqlite + postgres)
    suppress.rs                         echo collapse, WAF/CDN/login false-positive controls
    transport/                          the transport layer: raw_h1, desync, tls, h2, h3, ws,
                                        grpc, ajp/fcgi probes, scoped decorator, replay
  tests/
    fixture/                            the seeded fixture router and transports
    harbor.rs                           test harness entry
    harbor/                             one gate file per category + accounts, common,
                                        determinism, desync_sync, pub
    mutate.rs, nonhttp.rs,              mutation gate, non-HTTP gates
    oracle_selftest.rs, selftest.rs     oracle replay cases, recall/precision gates
crates/harbor-oob/                      the OOB callback receiver used by oob_callback tests
apps/bc-cli/                            the CLI: `sidle harbor categories|probe|run|halt|resume`
```