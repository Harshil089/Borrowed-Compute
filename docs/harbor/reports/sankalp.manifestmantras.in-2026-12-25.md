# Vulnerability report — sankalp.manifestmantras.in

**Date:** 2026-12-25 · **Branch:** `harbour` · **Tooling:** bc-harbor harness (43-category sweep, R0–R2 ladder) + manual deep-dive
**Target profile:** Next.js (App Router, Turbopack) on Vercel (edge `hkg1`/`iad1`). "Sankalp 2027" New Year Law-of-Attraction workshop — 9 Jan 2027, ₹1,199, live on Zoom.

## Surface map

| Route | Behaviour |
|---|---|
| `GET /` | Registration page (RSC payload, build id `crk2UNUoE-S81b4buZ3SP`) |
| `GET /privacy`, `/terms` | Static-ish pages |
| `GET /thank-you/<id>` | Generic "We are confirming your payment" page for **any** id; client polls `/api/status?id=` every 3 s × 20; no server-side PII embedding |
| `POST /api/register` | JSON registration → Razorpay live order (`rzp_live_TiiQkpIQJjdgyr`, amount 119900 paise) |
| `GET /api/status?id=` | `{"status":"pending","firstName":"…"}` for a real id; uniform `404 {"status":"unknown"}` otherwise |
| `/api/register`, `/api/status`, `/api/*` | No admin/v1/graphql surface: `/admin /login /dashboard /internal /api /api/v1 /status /health /debug /_next /.env` → 404 |

Baseline headers: HSTS `max-age=63072000`, `X-Frame-Options: DENY`, enforced CSP `frame-ancestors 'none'; base-uri 'self'; object-src 'none'`, `nosniff`, `Referrer-Policy: strict-origin-when-cross-origin`. No cookies anywhere; no `alt-svc` (HTTP/3 not offered); single-SAN certificate; source maps → 403.

## Harness sweep (43 categories)

- **Confirmed (2):** `cors_misconfig` → "Configuration (Strong) via origin-reflection" (→ F5); `tls_config` → "Network (Weak) via suite-offer" (→ F8). Both re-verified deterministic with `--port 443`.
- **Negative (38).**
- **Errors (3):** `ajp_probe`, `fcgi_probe`, `dns_rebind` — the CLI wires only the HTTP(S) transport for these; a harness/CLI limitation, not a target result.

Note: the generic probes could not reach the app-specific findings below (F1–F4); those came from the manual pass (JS-chunk reverse engineering, parameter tampering, concurrency tests).

---

## Findings

### F1 — TOCTOU: duplicate registration on `POST /api/register` (Medium · business logic) · CWE-362

The handler checks "does this phone already have a seat?" and then creates — non-atomically.

- Sequential re-POST with the same phone is **idempotent** (returns the same `id` + `orderId`, `state:"pay"`), so the check exists.
- **Two concurrent POSTs with the same fresh phone both pass the check** and create two registrations:
  - phone `9000000003` → `SKPhO0vNegDhFG` (`order_UGGgXBsiskYU9o`) *and* `SKnaVZNutHOGPw` (`order_UGGgXcQKpbperk`), both `state:"pay"`.
- Repro: fire two identical `POST /api/register` (same phone) within the same ~300 ms window; both return 200 with distinct ids.

**Impact:** duplicate seats/orders for one phone — double-booking once both orders are paid, duplicate pending rows for ops, and a path to inflate pending registrations toward the `soldout` state (seat-hold semantics unverified). No rate-limit relief: the WAF allows ~4–5 req/min/IP and both concurrent requests fit easily.

**Fix:** unique constraint on the normalized phone + upsert (or a transaction/lock around check-then-create).

### F2 — `/api/status?id=`: unauthenticated status + firstName lookup (Low · IDOR) · CWE-639/CWE-200

`GET /api/status?id=<id>` returns `{"status":"pending","firstName":"Harbor"}` — status **and the first token of the registrant's name** to anyone holding the id. Unknown ids → uniform `404 {"status":"unknown"}`: no existence oracle, no SQL differential (`'`, `"`, `1 OR 1=1`, `1;--`, arrays, 50-digit ints, `<script>` all identical), i.e. the lookup is parameterized. `id=A&id=B` → first value wins. No CORS reflection on this endpoint. `POST/PUT/DELETE` → 405.

**Mitigating factors:** the id is 14 chars of base62 (~2^84 entropy, unenumerable); it is only handed to the registrant in the `POST /api/register` response and appears in their `/thank-you/<id>` URL; the thank-you HTML itself embeds no PII server-side.

**Impact:** low — a PII fragment (first name) and payment status on a keyable, unthrottled endpoint. The `paid`-state response fields are unverified (would require a real ₹1,199 payment); if they include the Zoom link, impact rises to medium for anyone who obtains a paid id.

**Fix:** acceptable as-is given id entropy, but prefer dropping `firstName` (the polling page only needs `status`), or gate the richer fields behind a second secret.

### F3 — Rate-limit asymmetry + WAF rules (Low)

- The Vercel WAF rate limit applies **only to `POST /api/register`**: a token bucket with burst headroom (an 8-concurrent burst passed after a quiet period; the immediately following 25-request burst was limited from its 3rd request), then `429` with `X-Vercel-Mitigated: deny`, `Cache-Control: private, no-store`, body `{"error":{"code":"429","message":"Too Many Requests"}}` — no `Retry-After`. Sustained throughput ≈ 5 req/min/IP (semantics only partially mapped). `X-Forwarded-For` does not bypass it (edge dedupes).
- `GET /api/status` and all page GETs are **unthrottled** (15 rapid status GETs → all pass). The F2 oracle can therefore be probed at line rate, and the endpoint is cheap load.
- A second WAF path rule returns **403 for any `/wp-*`** variant (`/wp-login.php`, `/wp-json`, case-insensitive, `/%77p-…`, `%20`, `//…`, `/.…` — no bypass found), while every other unknown path is a normal 404. The site is not WordPress; the rule is noise but confirms WAF scoping.

**Impact:** low. The unthrottled status endpoint mainly enables enumeration pressure (bounded by F2's id entropy) and cheap DoS.

**Fix:** optional modest limit on `/api/status`; remove/keep the WP rule as preferred.

### F4 — Unvalidated free-text fields stored verbatim (Low · input validation) · CWE-20

From validator fuzzing on the 422 path (no state created):

| Field | Validation observed |
|---|---|
| `name` | strict: letters (English + Devanagari), spaces, `'`, `-`, `.` only; 2–60 chars (60 ok, 61 rejected); **no digits** |
| `email` | loose regex: arbitrary TLD (`.invalid` ok), `a@b..c` accepted, `a@b` rejected, `+`-tag ok |
| `state` | strict enum (36 Indian states/UTs); `xyz`, `Mumbai` rejected |
| `phone` | bare 10-digit or `+91`-prefixed (normalized); `0091…` rejected |
| `consent` | must be boolean `true` (`1`, `"true"`, `"yes"` rejected) |
| **`city`** | **unvalidated** — 300 emoji, `<img src=x onerror=alert(1)>`, `A"B`, `semi;pipe\|dollar$amp&` all accepted |
| **`utm_source/medium/campaign/content`** | **unvalidated** — `'--`, `<script>alert(1)</script>` accepted |
| **`outsideIndia`** | **no type check** — string, `1`, boolean all accepted |

**Impact:** stored payloads reach the database and whatever downstream views the business uses (admin sheet / WhatsApp templates) — no public web view of `city`/`utm` was found on this host, so **no confirmed XSS vector here**; the strict `name` validator blocks the obvious `<script>`/`'`-breakout path for the one field that *is* rendered (firstName). WhatsApp template breakage via special characters is possible but unverified (needs a real send).

**Fix:** length caps + charset allowlist on `city`/`utm_*`; coerce `outsideIndia` to boolean server-side.

### F5 — Inconsistent `Access-Control-Allow-Origin: *` (Info/Low)

Harness-confirmed ("Configuration (Strong) via origin-reflection"). Observed matrix:

| Path | ACAO:* |
|---|---|
| `/` | absent (even with `Origin` header) |
| `/privacy`, `/terms` (± query) | **present** |
| `/thank-you/<id>` | absent |
| static assets (`/img/*.avif`, `/og.jpg`) | present (platform default) |
| every 404 | present |

No `Vary: Origin`, no `Access-Control-Allow-Credentials` → wildcard only, no credentialed reads. All affected content is public, so impact is low; the inconsistency suggests a per-route header config (or platform default) with uneven coverage.

**Fix:** remove it entirely (nothing cross-origin needs it) or apply uniformly.

### F6 — Vercel build-path / project-id leak (Info) · CWE-200

- Path-as-is traversal: `GET /_next/static/immutable/chunks/../../../package.json` → **301** whose `location` header and body leak `/vercel-build-outputs/prj_mMcRKqf4LKpiiwCghcBflRysM1Rk/immutable_static_assets/production/_next/package.json` — Vercel **project id** `prj_mMcRKqf4LKpiiwCghcBflRysM1Rk` and internal build layout. The target itself 404s.
- Build id `crk2UNUoE-S81b4buZ3SP` is present in every RSC payload; `/_next/data/<buildId>/*` → 404 (cleanUrls); source maps → 403.

**Impact:** informational (project id aids targeted attacks against the Vercel API/CDN).

### F7 — Enforced CSP is frame-only (Info) · CWE-693

Enforced CSP: `frame-ancestors 'none'; base-uri 'self'; object-src 'none'` — **no `default-src`, `script-src`, or `style-src`**. Those exist only in `Content-Security-Policy-Report-Only` (which contains `'unsafe-inline'` and the Razorpay hosts). An injected script would not be constrained by the enforced policy. Mitigated in practice by F4's strict `name` validator and the absence of a public render path for the unvalidated fields.

**Fix:** promote the report-only policy to enforced once `'unsafe-inline'`/Razorpay hosts are confirmed working.

### F8 — TLS posture (harness-confirmed, Info)

`tls_config` → "Network (Weak) via suite-offer". Manual handshake bisect (canonical ML-KEM ClientHello, FIPS 203 packing):

- Negotiates TLS 1.3 (+1.2 fallback); HSTS present; ALPN h2 only (no h3/alt-svc).
- Groups: server advertises `x25519` (+ P-256/P-384) but **not** `X25519MLKEM768` (0x6399): an offer of 0x6399 alone yields an HRR selecting `x25519`, and 0x6399 + an X25519 key share yields `alert(unsupported_group)` — i.e. **no post-quantum key agreement** despite the platform's edge generally supporting it.
- Certificate: single SAN.

**Impact:** informational — modern baseline, no downgrade or legacy-suite exposure identified.

---

## State left on the target (disclosure)

Test registrations, all **pending/unpaid**, email `harbor-probe@harbor.invalid`:

| Phone | Name | id | orderId |
|---|---|---|---|
| 9000000001 | Harbor Probe | `SKnHBss52VlJVc` | `order_UGGfEp7KJHioog` |
| 9000000002 | Harbor Email | `SKhaykjFWI5g5j` | `order_UGGgWBRWlRgldz` |
| 9000000003 | Harbor Race Alpha | `SKPhO0vNegDhFG` | `order_UGGgXBsiskYU9o` |
| 9000000003 | Harbor Race Beta | `SKnaVZNutHOGPw` | `order_UGGgXcQKpbperk` |

(The 9000000003 pair is the F1 race evidence.) No delete API was found (`/api/register/1`, `/api/admin` → 404); remove via the ops database. Each POST probe also briefly opened a WAF 429 window (~1 min, harmless).

## Verified negatives worth recording

- No SQLi on `/api/status?id=` (uniform 404, parameterized) and none reachable via `name` (no digits allowed) — `sqli`/`nosql_injection` harness negatives corroborated.
- No reflected XSS on any tested path; no open redirect; no cache poisoning via `X-Forwarded-Host`; no cookie flags issue (no cookies); clickjacking well covered (`DENY` + `frame-ancestors 'none'`).
- Razorpay: `GET api.razorpay.com/v1/orders/<id>` → 401 with the public key id alone (with and without password) — **order read requires the key secret**; `rzp_live_TiiQkpIQJjdgyr` is the public key id by design, and `amount`/`currency` are echoed to the registrant intentionally.
- Method matrix: `TRACE` to `/api/register` → 405 `Method not allowed NOT_ALLOWED`; `OPTIONS` → 204 `allow: OPTIONS, POST` (no ACAO); `POST /privacy` → 200 (Next.js default); `HEAD /` → 200.
- Identity model: seat is keyed by **phone**, not email — same email + different phone creates a new registration (`SKhaykjFWI5g5j`); email uniqueness is not enforced.

## Untested / unknown (honest gaps)

1. `/api/status` response fields in the **paid** state (Zoom link exposure?) — needs a real ₹1,199 payment.
2. The `already` state (post-payment duplicate) and the `soldout`/`closed` states (capacity) — unreachable without paying/filling.
3. Whether pending orders hold seats (the `soldout`-DoS theory behind F1's inflation claim).
4. WhatsApp/Zoom downstream rendering of the unvalidated fields (F4) — needs real deliveries.
5. The ops dashboard (`admin.razorpay.com` notes / internal sheet) — where F4 payloads would surface.