# HARBOR POST — the cleanup manifest

## What it is

Every session closes with a cleanup manifest (`cleanup.rs`): one JSON entry per
command the session sent, written to `<evidence>/cleanup.json` plus a human-readable
`<evidence>/cleanup.md`. The manifest is the operator's checklist for what the
session touched and how to unwind it.

## The undo rules

- A **read-only session** (every command at PE1 or below) leaves the manifest with
  an empty entry list and a note saying exactly that — nothing to undo.
- A **PE2+ write** must name its undo: the entry records the write and the inverse
  (e.g. the `tee` and the removal of the file it created). A write that cannot name
  an undo is a gap the manifest shows rather than hides.
- The manifest **never deletes on its own**: unwinding is the operator's action,
  recorded against the entry.

## The audit trail

Alongside the manifest, `post-audit.jsonl` holds one line per command — the framed
payload, the redacted response and the verdict — and the CAS keeps the full framed
command and raw response under `<evidence>/cas/`. The manifest entries and the
audit lines share the same `sent`/`received` hashes, so any entry can be traced
back to the exact wire exchange behind it.

## Chain of custody

`verify_chain` walks the record DAG from the last record to the head: every record
must cite its predecessor (`prev`) and the activating finding (`origin`). A record
that cites a foreign origin or points forward fails the walk — the manifest, the
audit trail and the records agree, or the session says so.