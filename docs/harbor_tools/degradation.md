# HARBOR TOOLS — degradation matrix

One row per capability (`Cap`, catalog order). The completeness test in
`crates/bc-harbor/tests/harbor_tools.rs` reads this file with `include_str!` and
fails if a row goes missing or a slug drifts from `Cap::slug` — a capability can
never silently lose its documented degradation.

The contract (PART 0 §0.5): a missing tool **degrades** the harness, never breaks
it. When a tool is absent its capability is simply off: the plan routes around it,
the run report renders the **coverage degraded** banner when three or more caps
are absent, and the absence is recorded with a typed reason
(`AbsentReason`) — never a swallowed error.

| Capability | Tools that provide it | Degradation when absent |
|---|---|---|
| `subdomain_enum` | subfinder, amass | no subdomain pass: findings cover the declared hosts only; vhost-based findings are missed by construction. |
| `dns_resolve` | dnsx | hosts resolve through the OS resolver only; wildcard and CNAME chains go unnoticed in the asset list. |
| `http_probe` | httpx | no liveness/tech pass: every asset is probed as declared, dead hosts burn budget before the transport notices. |
| `content_discover` | ffuf, feroxbuster, kiterunner | no path/param discovery: probes cover known endpoints only; hidden routes stay untested. |
| `template_scan` | nuclei, sstimap | no template corpus: category probes cover the registered slugs, nothing beyond them. |
| `param_discover` | arjun | unknown query/body parameters stay undiscovered; parameter fuzzing targets known params only. |
| `js_extract` | jsluice, sourcemapper | JavaScript sources are not mined for URLs, paths or secrets; client-side endpoints may go unprobed. |
| `secret_scan` | trufflehog | artifacts are not scanned for leaked credentials; secret-on-disk findings go unreported. |
| `graphql_enum` | clairvoyance | the GraphQL schema is not enumerated; introspection-gated categories degrade to single-shot probes. |
| `sqli_probe` | sqlmap, commix | injection detection stays at the harness's own category probes; deep SQLi confirmation is skipped. |
| `deser_gadget` | ysoserial, phpggc | gadget chains are not generated; the deser channel degrades to canary probes without payloads. |
| `smb_enum` | netexec | SMB shares and sessions stay unenumerated; post-exploitation SMB stages skip their asset list. |
| `ad_enum` | GetNPUsers, GetUserSPNs, secretsdump, certipy, ldapsearch | Active Directory structure is not mapped; the identity stage reports the foothold only. |
| `cloud_enum` | aws, az, gcloud, enumerate-iam | cloud inventory stays unqueried; the cloud stage degrades to what the local environment declares. |
| `k8s_enum` | kubectl, kubeletctl | the cluster is not enumerated; Kubernetes stages run only against a declared manifest. |
| `port_scan` | naabu, nmap | ports are limited to the scope's declared ones; service discovery beyond the scope stays blind. |

## The corpus

`seclists` ships as a corpus, not a capability: it contributes wordlists to the
`content_discover` family tools rather than providing a cap of its own. When the
directory is missing, those tools fall back to their built-in defaults; nothing
degrades on its account.

## Reading the report

`report.md` renders a `## Tools` section from the run's `ToolSummary`: the present
tools, the capabilities they provide, and every absence with its typed reason.
When three or more capabilities are absent the section opens with

> **Coverage degraded** — some tools are absent; findings from the affected
> capabilities are partial by construction.

The banner is a statement about coverage, not about failure: the run completed,
the gaps are listed, and the plan's routes that needed them were skipped.