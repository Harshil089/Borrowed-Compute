# HARBOR TOOLS — sandbox

Third-party binaries run with less privilege than the harness itself. The sandbox
layer (`crates/bc-harbor/src/harbor/tools/sandbox.rs`) applies the same shape to
every tool run, degrading stepwise when the host lacks the pieces — a degraded
sandbox is recorded (`sandboxed: false` on the `Registered` record), never
silently assumed.

## The chain, strongest first

1. **bubblewrap (`bwrap`)** — when the binary is found on `PATH` at probe time,
   every run is wrapped: `bwrap --unshare-net`-style isolation with a fresh
   temporary working directory, the scrubbed environment and the rlimits below.
   `Registered::bwrap` records whether it was found; the report notes the mode.
2. **Fallback: temp dir + scrubbed env + rlimits** — without bwrap the run
   still gets:
   - a **temporary cwd** created for the run and removed after it, so a tool
     cannot read the harness's evidence root by walking up the tree;
   - a **scrubbed environment**: `PATH`, `HOME` (the temp dir), `TMPDIR` and the
     locale variables only — operator secrets in the ambient env do not leak into
     the child;
   - **rlimits** via `bc_harbor_sys::apply_rlimits`: `RLIMIT_FSIZE` capped at
     64 MiB (a runaway writer cannot fill the disk) and `RLIMIT_NOFILE` capped at
     1024. POSIX only: Windows inherits no rlimits, so the run there is bounded
     by the reader caps and the deadline instead.
3. **Egress (`apply_egress`)** — when nftables is available, an ephemeral rule
   file (`harbor-egress-<ulid>.nft`) restricts what the child may dial and is
   torn down with the run. Without nftables, egress is unrestricted and the run
   records it; the transport-layer scope decorator remains the hard boundary for
   the harness's own requests.

## Cancellation and partial ingest (PART 2.6)

A run is cancelled by deadline, by budget, or by the HALTED file. Cancellation is
deliberately stepped:

1. `SIGTERM` to the child;
2. two seconds to exit;
3. `SIGKILL` if it ignores the term.

On Windows there are no signals: step 1 is a no-op (`bc_harbor_sys::sigterm`)
and the caller's Windows `terminate` variant kills the child directly
(`start_kill`, TerminateProcess) — no grace window.

Either way the output read **before** the kill is still parsed and ingested: a
killed run contributes its partial `Observation`s rather than discarding an hour
of scanning. The `ToolOutcome` records whether the run finished or was cancelled,
so the caller can tell "no findings" from "no findings yet".

## What the sandbox does *not* cover

- **Filesystem isolation without bwrap** — the fallback constrains cwd and
  limits, not the whole tree. Treat a degraded host as "trusted binaries,
  untrusted inputs".
- **Network isolation without bwrap/nftables** — the child may dial. The scope
  decorator governs the harness's own requests; a tool's egress is bounded by
  its argv, not by the sandbox.
- **Resource accounting beyond rlimits** — CPU time and memory are the OS's
  problem; the deadline is the harness's.

## VERIFY

bubblewrap detection is a probe-time check, not a guarantee: `bwrap` may exist
but refuse to run inside a container. A failing wrapper degrades to the fallback
chain at run time and the run proceeds — the `sandboxed` flag on the record is
the source of truth for what the run actually had.

On hosts where the kernel cannot create namespaces at all (a container under a
seccomp profile, no `CAP_SYS_ADMIN`), the wrapped branch still runs under test:
`tests/bin/bwrap` is a fixture that unwraps a `wrap_argv`-shaped argv and execs
the inner command, and the wrapped-path test re-execs itself with that fixture
first on `PATH` when the host has no bwrap. Only the kernel's namespace creation
itself is stubbed; the probe, the wrap, the spawn, the `sandboxed` flag and the
output parsing run for real. To exercise the suite against the fixture directly:

```sh
PATH="$PWD/crates/bc-harbor/tests/bin:$PATH" cargo test -p bc-harbor --features harbor-tools
```

When the wrapped branch must be verified against real kernel namespace
creation rather than the fixture, run `scripts/bwrap-vm-check.sh`: it builds
the test binary, downloads the QEMU + bubblewrap + kernel closure, assembles
an initramfs, boots a TCG micro-VM and asserts `TEST-EXIT=0` on the console
log — no sudo, ~2 GB of workdir. Recorded result (2026-12-25, on a container
where `unshare -Ur` itself fails): **12/12 `harbor_tools` tests pass inside
the VM** — `bwrap_available()` true, zero fixture re-execs, real
user/mount/pid namespaces under an unprivileged uid. Re-verified through the
script end-to-end on 2026-12-27; the first scripted pass exposed a
cancel/write race in test 5 under slow emulation (the test now waits for a
ready marker in the run's sandbox dir before cancelling).
