# HARBOR POST — the nine dialects

Each dialect (`harbor_post::dialect`) exposes three things: a byte-exact `quote`
rule, a `wrap` frame (the nonce markers), and a wire name. The byte-exact fixtures
that pin every dialect live in `tests/harbor_post.rs`; a dialect whose quoting
drifts fails there first.

| Dialect | Wire name | Quote rule |
|---|---|---|
| `bash` | `bash` | single quotes; `'` → `'\''` |
| `sh` | `sh` | same as bash |
| `powershell` | `powershell` | single quotes; `'` → `''` (literal, no `$`/backtick expansion) |
| `cmd` | `cmd` | cmd.exe quoting (see `dialect/cmd.rs`) |
| `python` | `python` | double quotes, C-style escapes (`\\`, `\"`, `\n`, `\r`, `\t`) |
| `node` | `node` | double quotes, JS string escapes (see `dialect/node.rs`) |
| `php` | `php` | single quotes, `\'` and `\\` (see `dialect/php.rs`) |
| `ruby` | `ruby` | single quotes, `\'` and `\\` (see `dialect/ruby.rs`) |
| `perl` | `perl` | single quotes, `\'` and `\\` (see `dialect/perl.rs`) |

## Parsing

`Dialect::parse` is case-insensitive and accepts the aliases `posix`/`dash`,
`pwsh`, `cmd.exe`, `py`, `nodejs`/`js`. An unknown name is a **data error** — the
harness never guesses a dialect. The dialect a finding declares must parse or
activation fails closed.

## The frame

`wrap(text, nonce)` places the payload between the begin marker `HPRB<nonce>` and
the end marker `HPRE<nonce>`, in a form the target evaluates natively (e.g. bash:
`echo 'HPRB…'; { …; } 2>/dev/null; echo 'HPRE…'`). `frame::slice` cuts the response
back out between the markers, caps at 64 KiB, and records an anomaly when the
markers are missing or duplicated — a response the frame cannot cut is never
treated as proof.

## Eval dialects

`is_eval()` marks the five eval sinks (`python`, `node`, `php`, `ruby`, `perl`):
there the payload is an expression the sink evaluates, not a command line.