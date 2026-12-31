"""Assembles the static pages: each src/*.html page gets the shared head, icon sprite,
navigation and footer. Run after editing src/ or partials/; the output is committed and
served as is, so Vercel needs no build step."""
from datetime import datetime
import html
import json
import pathlib
import re
import sys
import urllib.request

HERE = pathlib.Path(__file__).parent
SITE = "https://getsidle.vercel.app"
FEED = "https://api.github.com/repos/Harshil089/Borrowed-Compute-releases/releases?per_page=100&page="
APPS = {"agent": "Mac", "client": "Windows"}
PLAIN = "Fixes and improvements."
TIMELINE_PLACEHOLDER = '<li class="timeline-empty"><span class="dot live"></span>Loading releases…</li>'
part = lambda name: (HERE / "partials" / name).read_text()


def _shown_version(v: str) -> str:
    return re.sub(r"(\d+)-(\d+)$", lambda m: f"{int(m.group(1)) - 1}.{m.group(2)}", v)


def _format_day(iso_date: str) -> str:
    dt = datetime.fromisoformat(iso_date.replace("Z", "+00:00"))
    return f"{dt.day} {dt.strftime('%b %Y')}"


def _fetch_releases() -> list[dict]:
    notes = json.loads((HERE / "api" / "notes.json").read_text())
    raw = []
    for page in range(1, 11):
        req = urllib.request.Request(
            f"{FEED}{page}",
            headers={"Accept": "application/vnd.github+json", "User-Agent": "borrowed-compute-site"},
        )
        with urllib.request.urlopen(req, timeout=15) as resp:
            some = json.loads(resp.read().decode("utf-8"))
        raw.extend(some)
        if len(some) < 100:
            break

    releases = []
    for x in raw:
        tag = x.get("tag_name", "")
        if x.get("draft") or x.get("prerelease"):
            continue
        if not re.match(r"^(agent|client)-v\d+\.\d+\.\d+(-\d+)?$", tag):
            continue
        app, version = tag.split("-v", 1)
        releases.append({
            "app": APPS[app],
            "key": app,
            "version": _shown_version(version),
            "date": x["published_at"],
            "notes": notes.get(tag) or [PLAIN],
        })
    releases.sort(key=lambda r: r["date"], reverse=True)
    return releases


def _render_timeline(releases: list[dict]) -> str:
    rows = []
    for r in releases:
        said = "\n".join(r["notes"])
        prev = rows[-1] if rows else None
        twin = next((x for x in rows if x["said"] == said and r["version"] in x["versions"]), None)
        if twin:
            if r["app"] not in twin["apps"]:
                twin["apps"].append(r["app"])
        elif prev and prev["said"] == said and said == PLAIN:
            prev["versions"].append(r["version"])
            if r["app"] not in prev["apps"]:
                prev["apps"].append(r["app"])
        else:
            rows.append({
                "said": said,
                "notes": r["notes"],
                "versions": [r["version"]],
                "apps": [r["app"]],
                "date": r["date"],
            })

    items = []
    for i, r in enumerate(rows):
        newest, oldest = r["versions"][0], r["versions"][-1]
        ver = newest if newest == oldest else f"{oldest} to {newest}"
        apps = " and ".join(sorted(r["apps"]))
        notes_html = "".join(f"<li>{html.escape(n)}</li>" for n in r["notes"])
        cls = "rel" if i else "rel latest"
        items.append(
            f'        <li class="{cls}">\n'
            f'          <div class="rel-when">{html.escape(_format_day(r["date"]))}</div>\n'
            f'          <div class="rel-body">\n'
            f'            <div class="rel-head"><b>{html.escape(ver)}</b><span>{html.escape(apps)}</span></div>\n'
            f'            <ul>{notes_html}</ul>\n'
            f'          </div>\n'
            f'        </li>'
        )
    return "\n".join(items)


def _changelog_timeline_html() -> str | None:
    try:
        releases = _fetch_releases()
        if releases:
            return _render_timeline(releases)
    except Exception as exc:
        print(f"warning: could not fetch releases ({exc}); keeping existing timeline", file=sys.stderr)

    existing = HERE / "changelog.html"
    if existing.exists():
        m = re.search(r'<ol class="timeline" id="timeline"[^>]*>\s*(.*?)\s*</ol>', existing.read_text(), re.S)
        if m and 'class="rel' in m.group(1):
            return m.group(1)
    return None


def structured_data(slug: str, meta: dict[str, str], body: str, url: str) -> str:
    """Return a <script type="application/ld+json"> block for pages with Schema.org metadata."""
    org_id = f"{SITE}/#organization"
    org = {
        "@type": "Organization",
        "@id": org_id,
        "name": "Sidle",
        "url": SITE,
        "logo": f"{SITE}/img/icon.png",
        "sameAs": ["https://github.com/Harshil089/Sidle"],
    }
    if slug == "index":
        payload = {
            "@context": "https://schema.org",
            "@graph": [
                org,
                {
                    "@type": "SoftwareApplication",
                    "name": "Sidle",
                    "url": SITE,
                    "description": meta["description"],
                    "applicationCategory": "DeveloperApplication",
                    "operatingSystem": "macOS (Apple Silicon), Windows 10, Windows 11",
                    "downloadUrl": f"{SITE}/download",
                    "softwareHelp": {"@type": "CreativeWork", "url": f"{SITE}/how-it-works"},
                    "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"},
                    "publisher": {"@id": org_id},
                },
            ],
        }
    elif slug == "pricing":
        faqs = re.findall(r"<details><summary>(.*?)</summary><p>(.*?)</p></details>", body, re.S)
        payload = {
            "@context": "https://schema.org",
            "@type": "FAQPage",
            "mainEntity": [
                {
                    "@type": "Question",
                    "name": q.strip(),
                    "acceptedAnswer": {"@type": "Answer", "text": a.strip()},
                }
                for q, a in faqs
            ],
        }
    elif slug == "how-it-works":
        payload = {
            "@context": "https://schema.org",
            "@type": "TechArticle",
            "headline": meta["title"],
            "description": meta["description"],
            "url": url,
            "image": f"{SITE}/img/card.png",
            "mainEntityOfPage": {"@type": "WebPage", "@id": url},
            "publisher": org,
        }
    else:
        return ""
    raw = json.dumps(payload, ensure_ascii=False, indent=2).replace("</", "<\\/")
    indented = "\n".join("  " + line if line else "" for line in raw.splitlines())
    return f'  <script type="application/ld+json">\n{indented}\n  </script>\n'


for src in sorted((HERE / "src").glob("*.html")):
    text = src.read_text()
    meta = dict(re.findall(r"^(\w+): (.*)$", text.split("-->")[0], re.M))
    body = text.split("-->", 1)[1].strip().replace("{{crab}}", part("crab.html").strip())
    slug = src.stem
    if slug == "changelog":
        rendered = _changelog_timeline_html()
        if rendered:
            body = body.replace(TIMELINE_PLACEHOLDER, rendered, 1)
    url = SITE + ("/" if slug == "index" else f"/{slug}")
    header = part("header.html").replace(f'data-nav="{meta["nav"]}"', 'aria-current="page"')
    robots = '  <meta name="robots" content="noindex">\n' if slug == "404" else ""
    canonical = "" if slug == "404" else f'  <link rel="canonical" href="{url}">\n'
    json_ld = structured_data(slug, meta, body, url)
    page = f"""<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{meta["title"]}</title>
  <meta name="description" content="{meta["description"]}">
{robots}{canonical}  <meta name="theme-color" content="#f4f4f2" media="(prefers-color-scheme: light)">
  <meta name="theme-color" content="#0d0e11" media="(prefers-color-scheme: dark)">
  <meta property="og:type" content="website">
  <meta property="og:title" content="{meta["title"]}">
  <meta property="og:description" content="{meta["description"]}">
  <meta property="og:url" content="{url}">
  <meta property="og:image" content="{SITE}/img/card.png">
  <meta name="twitter:card" content="summary_large_image">
{json_ld}  <link rel="icon" href="/favicon.svg" type="image/svg+xml">
  <link rel="apple-touch-icon" href="/img/icon.png">
  <link rel="preload" href="/fonts/Geist-Variable.woff2" as="font" type="font/woff2" crossorigin>
  <script src="/theme.js"></script>
  <link rel="stylesheet" href="/styles.css">
  <script src="/site.js" defer></script>
</head>
<body>
{part("sprite.html")}
{header}
{part("mesh-bg.html").strip()}
{body}
{part("footer.html")}
</body>
</html>
"""
    (HERE / f"{slug}.html").write_text(page)
    print("built", slug)
