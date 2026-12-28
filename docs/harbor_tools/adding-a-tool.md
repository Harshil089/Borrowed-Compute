# HARBOR TOOLS — adding a tool

A tool is a TOML manifest in `crates/bc-harbor/src/harbor/tools/manifests/` plus
an entry in the `catalog()` list in `adapters.rs`. No Rust per tool: the manifest
carries the pinning, the flag map and the parser choice; the shared adapters
(`binary` for local tools, `mcp` for MCP servers) do the work.

## The manifest

```toml
id = "ffuf"                  # unique across the catalog
binary = "ffuf"              # resolved against PATH at probe time
version_range = ">=2.1,<3"   # a semver range; no "latest"
checksum = "blake3:…"        # optional pin; see below
licence = "MIT"
output_format = "ffuf"       # jsonl | lines | httpx | nuclei | ffuf | sqlmap | arjun | trufflehog | mcp
caps = ["content_discover"]  # one or more of the 16 capability slugs
probe = ["-version"]         # argv the prober runs; a version is parsed from stdout
owns_parallelism = true      # true: the tool keeps its internal concurrency

[arg_map]
target = ["-u", "{target}"]
wordlist = ["-w", "{wordlist}"]

rate_flag = ["-rate"]        # optional: fed from the budget bucket
concurrency_flag = ["-c"]    # optional
timeout_flag = ["-t"]        # optional
```

Field rules, checked by `Manifest::parse`:

- `id` and `binary` non-empty; `probe` non-empty; `version_range` parsable.
- `caps` must be known slugs. A tool with no caps is a corpus (see `seclists`).
- `arg_map` is the **only** place the tool's flags live — an upstream rename is a
  manifest edit here, nowhere else. `{target}`-style placeholders are expanded
  from the job's values at run time.

## Pinning and the checksum

- `checksum = None` — the first registration records the computed checksum as
  the first pin (printed as a note); later runs compare against it.
- `checksum = Some("blake3:<hex>")` — a mismatch marks the tool
  `Absent(ChecksumMismatch)` unless the run passes `allow_unpinned`, in which
  case the mismatch is recorded as a warning instead.

## The probe contract (PART 2.4)

At registration the prober runs `probe` argv, then:

1. parses a version from the output and checks `version_range`;
2. verifies the checksum when pinned;
3. scans the tool's `--help` for every literal flag in `arg_map` (plus the rate,
   concurrency and timeout flags). A flag that went missing marks the tool
   `Absent(MissingFlag)` — an upstream rename becomes a typed absence, never a
   silent zero-result run.

Every failure is typed (`AbsentReason::NotFound`, `VersionOutOfRange`,
`ChecksumMismatch`, `MissingFlag`, `ProbeFailed`, `BadManifest`) and recorded on
the `Registered` summary. **A probe failure is never an error**: the harness
degrades, the absence is listed in the report.

## MCP transport

Set `transport = "mcp"` for a server speaking JSON-RPC over stdio. The server
command goes in `probe`/argv like a local binary; `mcp_caps` maps each server
tool name to the capability slug it provides:

```toml
transport = "mcp"
mcp_caps = { "enum_vhosts" = "subdomain_enum" }
```

A session-id rotation mid-run is recorded as `AbsentReason::RotatedSession`.

## Checklist

1. Write `manifests/<id>.toml`; pick the `output_format` whose parser matches
   the tool's output (add one under `parse/` if none fits).
2. Add the manifest to `catalog()` in `adapters.rs`, in section order.
3. If the tool provides a capability no tool had before, add a row to
   `docs/harbor_tools/degradation.md` — the completeness test fails otherwise.
4. `cargo test -p bc-harbor --features harbor-tools` — the catalog tests check
   id uniqueness and that every capability is covered by at least one manifest.