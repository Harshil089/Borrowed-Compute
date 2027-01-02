use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use bc_auth::{cloud_url_for, default_device_name, save_session, CloudClient};
use bc_cli::flows::{
    append_timing, client_home, default_mac, key_path, load_spec, mac_net, resolve_mac,
    set_default_mac, wait_for_pairing,
};
use bc_cli::pack::pack;
use bc_cli::route::RouteMemory;
use bc_cli::run::{attach_service, list_services, run_on_mac, stop_service, Exit};
use bc_net::load_or_create_key;
use bc_proto::cloud::{DeviceKind, PairingStatus, Provider};
use clap::{Parser, Subcommand};

/// Run code jobs on a paired Mac.
#[derive(Parser)]
#[command(name = "sidle", version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Sign in with GitHub and register this device.
    Login {
        /// Name for this device. Defaults to the computer name.
        #[arg(long)]
        name: Option<String>,
        /// Sign in with Google instead of GitHub. Both reach the same account when they
        /// share a verified email address.
        #[arg(long)]
        google: bool,
    },
    /// Sign out on this device.
    Logout,
    /// List the devices on your account.
    Devices,
    /// Ask a Mac for permission to send it jobs, then wait for approval on the Mac.
    Pair { mac: String },
    /// Show the cloud address, or set it (your Mac's code from Sidle, or a web address).
    /// An empty address returns to the default.
    Cloud { url: Option<String> },
    /// Print this device's id.
    Id,
    /// Set the Mac that `sidle run` uses by default (name or device id).
    Use { mac: String },
    /// Join a Mac someone shared with you, using their invite. Needs no sign-in.
    Join {
        /// The invite, starting with bc-invite:
        invite: String,
        /// Name the Mac's owner sees for this device. Defaults to the computer name.
        #[arg(long)]
        name: Option<String>,
    },
    /// List the Macs shared with this device.
    Shared,
    /// Forget a shared Mac on this device.
    Leave { mac: String },
    /// Run a job on the Mac, for example `sidle run -- cargo test`.
    Run {
        /// Mac name or device id. Defaults to the one set with `sidle use`.
        #[arg(long)]
        to: Option<String>,
        /// Job spec file. Defaults to `bc.toml` in the current directory, if present.
        #[arg(long)]
        spec: Option<PathBuf>,
        /// Disable direct paths and send all traffic through the relay.
        #[arg(long)]
        relay_only: bool,
        /// Print phase timings when the job ends.
        #[arg(long)]
        timings: bool,
        /// Run as a service, such as a dev server: no timeout, and it keeps running on
        /// the Mac (which stays awake) after Ctrl+C or a disconnect, until `sidle stop`.
        #[arg(long)]
        service: bool,
        /// Program and arguments. Overrides `job.argv` in the spec.
        #[arg(last = true)]
        argv: Vec<String>,
    },
    /// List the services this device started on the Mac.
    Services {
        #[arg(long)]
        to: Option<String>,
    },
    /// Watch a running service's output. Ctrl+C stops watching, not the service.
    Attach {
        id: String,
        #[arg(long)]
        to: Option<String>,
    },
    /// Forward your services' ports on the Mac to this computer's localhost until Ctrl+C.
    Forward {
        #[arg(long)]
        to: Option<String>,
    },
    /// Stop a running service.
    Stop {
        id: String,
        #[arg(long)]
        to: Option<String>,
    },
    /// Use several paired devices at once: measure them, and plan a model across them.
    Mesh {
        #[command(subcommand)]
        action: MeshAction,
    },
    /// The desktop app's Agent page: its conversations and what happened in each.
    Agent {
        #[command(subcommand)]
        action: AgentAction,
    },
    /// HARBOR MODE: scoped, budgeted adversarial testing of your own web assets.
    /// Requires the `harbor` feature.
    #[cfg(feature = "harbor")]
    Harbor {
        #[command(subcommand)]
        action: HarborAction,
    },
}

#[cfg(feature = "harbor")]
#[derive(Subcommand)]
enum HarborAction {
    /// List the registered categories: slug, kind, blast class and description.
    Categories,
    /// Run one category's probes against a host and print the confirmations.
    /// Evidence lands in a scratch directory; the cassette replays byte-exact.
    Probe {
        /// The category slug (see `sidle harbor categories`).
        slug: String,
        /// The host to probe.
        host: String,
        /// The port; 80 for http.
        #[arg(long, default_value_t = 80)]
        port: u16,
        /// Keep the evidence unredacted: bearer tokens, cookies and secrets land in the
        /// CAS as sent. Off by default; the run's own artifacts then carry secrets.
        #[arg(long)]
        no_redact: bool,
    },
    /// Activate the gate from a scope file and report the activation: scope, evidence
    /// root, blast ceiling, read-only hosts and the out-of-scope policy.
    Run {
        /// The scope file; fail-closed on a missing, malformed or empty include list.
        #[arg(long)]
        scope: PathBuf,
        /// The evidence root: CAS, cassettes, the HALTED file and the report land here.
        #[arg(long)]
        evidence: PathBuf,
        /// Extra read-only hosts, comma-separated; merged with the scope file's list.
        #[arg(long, value_delimiter = ',')]
        read_only: Vec<String>,
        /// The blast ceiling: R0, R1, R2, R3 or R4. Only lowers the category defaults.
        #[arg(long)]
        blast_ceiling: Option<String>,
        /// Allow out-of-scope hosts: each pass is logged and noted, never silent.
        #[arg(long)]
        allow_out_of_scope: bool,
    },
    /// Halt: creates the HALTED file; the scheduler drains within one job and nothing
    /// new dispatches until `resume`.
    Halt {
        /// The evidence root holding the HALTED file.
        #[arg(long)]
        evidence: PathBuf,
    },
    /// Resume: removes the HALTED file. Idempotent.
    Resume {
        /// The evidence root holding the HALTED file.
        #[arg(long)]
        evidence: PathBuf,
    },
    /// Post-exploitation over a confirmed finding that declares an execution primitive:
    /// activates the post mode, climbs the rung ladder and writes the cleanup manifest.
    /// Requires the `harbor-post` feature.
    #[cfg(feature = "harbor-post")]
    Post {
        /// The finding id to activate on; resolved from `<evidence>/findings.json`.
        #[arg(long)]
        finding: String,
        /// The harbor scope file the finding belongs to (recorded, not re-gated).
        #[arg(long)]
        scope: PathBuf,
        /// The evidence root: findings.json, post.json, cleanup.* and the CAS live here.
        #[arg(long)]
        evidence: PathBuf,
        /// The ladder rung to climb: P0..P7. Default P1.
        #[arg(long, default_value = "P1")]
        rung: String,
        /// The PE ceiling: PE0..PE4. Default PE1.
        #[arg(long)]
        pe_ceiling: Option<String>,
        /// Lift the ceiling to PE2: local writes admitted.
        #[arg(long)]
        allow_write: bool,
        /// Lift the ceiling to PE3: direct egress admitted.
        #[arg(long)]
        allow_direct_egress: bool,
        /// Lift the ceiling to PE4 and admit unlisted verbs.
        #[arg(long)]
        allow_arbitrary: bool,
        /// The command budget for the session.
        #[arg(long, default_value_t = 200)]
        commands: u32,
        /// The domain declared for bounded DNS exfil; G-10 stays idle without it.
        #[arg(long)]
        dns_domain: Option<String>,
    },
    /// Register the tool catalog (HARBOR TOOLS): probe every manifest and print the
    /// resolved capabilities, the present tools and each absence with its typed
    /// reason. Requires the `harbor-tools` feature.
    #[cfg(feature = "harbor-tools")]
    Tools {
        /// Accept binaries whose checksum misses the pin: the mismatch is recorded as
        /// a warning instead of marking the tool absent.
        #[arg(long)]
        allow_unpinned: bool,
    },
}

#[derive(Subcommand)]
enum AgentAction {
    /// List the saved conversations, newest first.
    List,
    /// Show a conversation's run step by step: messages, model answers, calls and results.
    Log { conversation: String },
    /// Run a file of cases (docs/agent-evals/cases.json) against a model on an
    /// OpenAI-compatible server and report what passed. Calls that change files or run
    /// commands are denied, except file edits in a case that grades them, which works
    /// on a throwaway copy of its folder.
    Eval {
        cases: std::path::PathBuf,
        /// A model server, such as http://127.0.0.1:11434/v1 (with --model).
        #[arg(long)]
        url: Option<String>,
        /// The server's name for the model.
        #[arg(long)]
        model: Option<String>,
        /// Or a catalog model run by Sidle's own engine on this computer, its
        /// weights fetched into memory only, such as qwen3-0.6b.
        #[arg(long, conflicts_with = "url")]
        mesh: Option<String>,
        /// The server model's context in tokens; 0 takes what the server says.
        #[arg(long, default_value_t = 0)]
        context: usize,
        /// Run the decision step too, to measure what it adds.
        #[arg(long)]
        decision: bool,
        /// Print every answer, not only the failed ones: made-up facts pass word checks.
        #[arg(long)]
        answers: bool,
    },
}

#[derive(Subcommand)]
enum MeshAction {
    /// Measure every paired device at once: path, round trip, upload rate, memory.
    Probe,
    /// Show where each part of a model would run on your paired devices, and how fast.
    Plan {
        /// A Hugging Face link, or a model name; run without one to list the names.
        model: Option<String>,
        /// Serve many requests at once instead of one conversation as fast as possible.
        #[arg(long)]
        throughput: bool,
        /// Tokens accepted per pipeline pass with speculative decoding (1 = off).
        #[arg(long, default_value_t = 1.0)]
        speculate: f64,
    },
    /// Run a model across your paired devices and answer one prompt.
    Run {
        /// A Hugging Face link (a model's page or a .gguf file), any other https address
        /// of a .gguf file, or a model name from `sidle mesh plan`.
        model: String,
        prompt: String,
        #[arg(long, default_value_t = 256)]
        max_tokens: usize,
        #[arg(long, default_value_t = 0.0)]
        temperature: f32,
        /// A small model of the same family on this computer for speculative decoding:
        /// a name, an address or a file. `none` turns it off.
        #[arg(long)]
        draft: Option<String>,
        #[arg(long)]
        throughput: bool,
    },
    /// Run a model across your paired devices behind an OpenAI-compatible endpoint on
    /// this computer, until Ctrl+C.
    Serve {
        /// A Hugging Face link, a .gguf address or a model name, as for `sidle mesh run`.
        model: String,
        #[arg(long, default_value_t = 8484)]
        port: u16,
        #[arg(long)]
        draft: Option<String>,
        /// Plan for many requests at once (replicas, balanced stages).
        #[arg(long)]
        throughput: bool,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    // Keys and the session token belong in the OS keychain, not in files.
    bc_net::use_keychain();
    let cli = Cli::parse();
    let home = client_home()?;
    let key_path = key_path(&home);
    let mut cloud = CloudClient::from_home(cloud_url_for(&home), &home);

    match cli.command {
        Command::Login { name, google } => {
            let key = load_or_create_key(&key_path)?;
            let provider = if google { Provider::Google } else { Provider::Github };
            let (token, login) = cloud
                .login_with(provider, |s| {
                    println!("Open {} and enter code {}", s.verification_uri, s.user_code);
                })
                .await?;
            save_session(&home, &token)?;
            let name = name.unwrap_or_else(default_device_name);
            let device = cloud.register(&key, &name, DeviceKind::current()).await?;
            println!("Signed in as {login}. This device is registered as {:?}.", device.name);
        }
        Command::Logout => {
            if cloud.token().is_some() {
                let _ = cloud.logout().await;
            }
            bc_auth::clear_session(&home);
            println!("Signed out.");
        }
        Command::Devices => {
            let me = load_or_create_key(&key_path)?.public().to_string();
            for d in signed_in(&cloud)?.devices().await? {
                let state = match (d.online, d.last_seen_secs_ago) {
                    (true, _) => "online".to_string(),
                    (false, Some(s)) => format!("last seen {}", ago(s)),
                    (false, None) => "never seen".to_string(),
                };
                let this = if d.endpoint_id == me { "  (this device)" } else { "" };
                println!("{:<20} {:<8} {:<20}{this}", d.name, d.kind.as_str(), state);
            }
        }
        Command::Pair { mac } => {
            let me = load_or_create_key(&key_path)?.public().to_string();
            let cloud = signed_in(&cloud)?;
            let request = cloud.request_pairing(&me, &mac).await?;
            if request.status == PairingStatus::Approved {
                println!("Already paired with {:?}.", request.mac_name);
                return Ok(());
            }
            println!(
                "Pairing code: {}\nOn the Mac {:?}, type this code into Sidle, or run:  bc-agent approve {}",
                request.code.as_deref().unwrap_or("?"),
                request.mac_name,
                request.code.as_deref().unwrap_or("<code>")
            );
            print!("Waiting for approval");
            std::io::stdout().flush()?;
            let expires = Duration::from_secs(request.expires_in_secs.unwrap_or(600).max(0) as u64);
            let approved = wait_for_pairing(cloud, &me, request.id, expires, || {
                print!(".");
                let _ = std::io::stdout().flush();
            })
            .await?;
            if !approved {
                bail!("\nthe pairing code expired; run `sidle pair {mac}` again");
            }
            println!("\nPaired with {:?}.", request.mac_name);
        }
        Command::Cloud { url } => match url {
            None => println!("{}", cloud.base()),
            Some(url) => {
                let url = bc_auth::save_cloud_url(&home, &url)?;
                CloudClient::new(&url, None)
                    .health()
                    .await
                    .with_context(|| format!("saved {url}, but it does not answer yet"))?;
                println!("Using the cloud at {url}. Sign in there with `sidle login`.");
            }
        },
        Command::Id => {
            let key = load_or_create_key(&key_path)?;
            println!("{}", key.public());
        }
        Command::Join { invite, name } => {
            let key = load_or_create_key(&key_path)?;
            let name = name.unwrap_or_else(default_device_name);
            println!("Asking the Mac to let this device in…");
            let mac = bc_cli::shared::join(&home, key, mac_net(&cloud, false).await, &invite, &name, |code| {
                println!("Code: {code}\nRead this code to the Mac's owner; they type it into Sidle.");
                print!("Waiting for approval");
                let _ = std::io::stdout().flush();
            })
            .await?;
            if default_mac(&home).is_none() {
                set_default_mac(&home, &mac.name)?;
            }
            println!("\nYou can now run jobs on {:?}: sidle run --to {:?} -- <command>", mac.name, mac.name);
        }
        Command::Shared => {
            let macs = bc_cli::shared::list(&home);
            if macs.is_empty() {
                println!("No shared Macs. Join one with `sidle join <invite>`.");
            }
            for m in macs {
                println!("{:<24} {}", m.name, m.id);
            }
        }
        Command::Leave { mac } => {
            if !bc_cli::shared::remove(&home, &mac)? {
                bail!("no shared Mac called {mac:?}; see `sidle shared`");
            }
            println!("Forgot {mac:?} on this device.");
        }
        Command::Use { mac } => {
            set_default_mac(&home, &mac)?;
            println!("sidle run will use {mac}");
        }
        Command::Services { to } => {
            let (_, mac) = target_mac(&home, &cloud, to).await?;
            let key = load_or_create_key(&key_path)?;
            let list = list_services(&key, mac_net(&cloud, false).await, mac.addr, &RouteMemory::at(&home)).await?;
            if list.is_empty() {
                println!("No services running.");
            }
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs() as i64;
            for s in list {
                println!("{:<28} up {:<10} {}", s.job_id, ago(now - s.started_at as i64).trim_end_matches(" ago"), s.argv.join(" "));
            }
        }
        Command::Attach { id, to } => {
            let (_, mac) = target_mac(&home, &cloud, to).await?;
            let key = load_or_create_key(&key_path)?;
            let cancel = async {
                let _ = tokio::signal::ctrl_c().await;
            };
            let outcome = attach_service(
                &key,
                mac_net(&cloud, false).await,
                mac.addr,
                &RouteMemory::at(&home),
                &id,
                &mut std::io::stdout(),
                &mut std::io::stderr(),
                cancel,
            )
            .await?;
            report_end(&outcome.job_id, &outcome.exit);
            std::process::exit(outcome.exit.status());
        }
        Command::Forward { to } => {
            let (_, mac) = target_mac(&home, &cloud, to).await?;
            let key = load_or_create_key(&key_path)?;
            eprintln!("sidle: forwarding your services' ports; Ctrl+C to stop");
            bc_cli::forward::forward_services(&key, mac_net(&cloud, false).await, mac.addr, &RouteMemory::at(&home), print_forward, async {
                let _ = tokio::signal::ctrl_c().await;
            })
            .await?;
        }
        Command::Stop { id, to } => {
            let (_, mac) = target_mac(&home, &cloud, to).await?;
            let key = load_or_create_key(&key_path)?;
            stop_service(&key, mac_net(&cloud, false).await, mac.addr, &RouteMemory::at(&home), &id).await?;
            println!("Stopped {id}.");
        }
        Command::Run { to, spec, relay_only, timings, mut service, mut argv } => {
            let (target, mac) = target_mac(&home, &cloud, to).await?;
            let root = std::env::current_dir()?;
            // With no command and no bc.toml, run what the project looks like it wants.
            if argv.is_empty() && spec.is_none() && !root.join("bc.toml").exists() {
                if let Some(found) = bc_cli::detect::detect(&root, bc_cli::detect::Os::of(mac.kind)) {
                    argv = found.suggestions[0].argv.clone();
                    service |= found.suggestions[0].service;
                    eprintln!("sidle: {} project ({}); running: {}", found.kind, found.reason, argv.join(" "));
                }
            }
            let mut spec = load_spec(&root, spec, argv)?;
            spec.job.service |= service;
            let archive = pack(&root, &spec.files.exclude)?;

            let key = load_or_create_key(&key_path)?;
            let cancel = async {
                let _ = tokio::signal::ctrl_c().await;
            };
            let net = mac_net(&cloud, relay_only).await;
            let memory = RouteMemory::at(&home);
            // A service's ports reach this computer's localhost while it is watched.
            let forwarding = async {
                if spec.job.service {
                    let _ = bc_cli::forward::forward_services(&key, net.clone(), mac.addr.clone(), &memory, print_forward, std::future::pending()).await;
                }
                std::future::pending::<()>().await
            };
            let (mut stdout, mut stderr) = (std::io::stdout(), std::io::stderr());
            let run = run_on_mac(
                &key,
                net.clone(),
                mac.addr.clone(),
                &spec,
                archive,
                &mut stdout,
                &mut stderr,
                cancel,
                Some(&root),
                bc_cli::detect::Os::of(mac.kind),
                &memory,
                |text| eprintln!("sidle: {text}"),
            );
            let outcome = tokio::select! {
                outcome = run => outcome?,
                () = forwarding => unreachable!(),
            };

            let line = outcome.timings.to_json(&outcome.job_id, &outcome.exit, outcome.usage.as_ref());
            append_timing(&home, &line);
            if timings {
                eprintln!("sidle: {line}");
                if let Some(usage) = &outcome.usage {
                    eprintln!("sidle: {}", usage.summary());
                }
            }
            match &outcome.exit {
                Exit::Rejected(reason) => {
                    eprintln!("sidle: the Mac rejected the job: {reason}");
                    eprintln!("sidle: if you have not paired yet, run `sidle pair {target}`");
                }
                Exit::Failed(reason) => eprintln!("sidle: job failed on the Mac: {reason}"),
                Exit::TimedOut => eprintln!("sidle: job timed out"),
                exit => report_end(&outcome.job_id, exit),
            }
            std::process::exit(outcome.exit.status());
        }
        Command::Mesh { action } => mesh(&cloud, &key_path, action).await?,
        Command::Agent { action } => agent(action).await?,
        #[cfg(feature = "harbor")]
        Command::Harbor { action } => harbor(action).await?,
    }
    Ok(())
}

/// Applies `--port` to requests whose port was left unset: probes carry only the host,
/// and `Request::port == 0` means the scheme default (80), which is rarely the target.
#[cfg(feature = "harbor")]
struct Ported {
    inner: Box<dyn bc_harbor::transport::Transport>,
    port: u16,
}

#[cfg(feature = "harbor")]
#[async_trait::async_trait]
impl bc_harbor::transport::Transport for Ported {
    fn name(&self) -> String {
        self.inner.name()
    }

    async fn round_trip(&self, req: &bc_harbor::transport::Request) -> bc_harbor::error::Result<bc_harbor::transport::Response> {
        let mut req = req.clone();
        if req.port == 0 {
            req.port = self.port;
        }
        self.inner.round_trip(&req).await
    }
}

/// HARBOR MODE dispatch: `categories` lists the registry, `probe` runs one category
/// against a host over plain HTTP/1.1 and reports what the oracles confirmed.
#[cfg(feature = "harbor")]
async fn harbor(action: HarborAction) -> Result<()> {
    use bc_harbor::cas::Cas;
    use bc_harbor::categories;
    use bc_harbor::exec::{self, Exec};
    use bc_harbor::job::{AssetRef, Budget, Job};
    use bc_harbor::transport::hyper_default::HyperTransport;
    use std::sync::Arc;

    match action {
        HarborAction::Categories => {
            for cat in categories::all() {
                println!("{:<22} {:<18} {:<3} {}", cat.slug(), cat.kind().slug(), cat.blast().slug(), cat.description());
            }
        }
        HarborAction::Run { scope, evidence, read_only, blast_ceiling, allow_out_of_scope } => {
            use bc_harbor::gate::HarborMode;
            use bc_harbor::mode::Mode;
            use bc_harbor::policy::Blast;
            let ceiling = match blast_ceiling.as_deref() {
                None => None,
                Some("R0") => Some(Blast::R0),
                Some("R1") => Some(Blast::R1),
                Some("R2") => Some(Blast::R2),
                Some("R3") => Some(Blast::R3),
                Some("R4") => Some(Blast::R4),
                Some(s) => bail!("unknown blast ceiling {s:?}; expected R0..R4"),
            };
            let mode = HarborMode::activate_with_ceiling(&scope, &evidence, ceiling)?.with_read_only(read_only);
            println!("mode      {}", mode.name());
            println!("status    {}", Mode::status(&mode).as_str());
            println!("scope     {}", scope.display());
            println!("evidence  {}", evidence.display());
            println!("read_only {}", if mode.policy().read_only.is_empty() { "-".into() } else { mode.policy().read_only.join(",") });
            println!("out_of_scope {}", if allow_out_of_scope { "allowed (noted)" } else { "dropped" });
        }
        HarborAction::Halt { evidence } => {
            let halted = evidence.join("HALTED");
            std::fs::write(&halted, "halted\n").with_context(|| format!("writing {}", halted.display()))?;
            println!("halted: {} (the scheduler drains within one job)", halted.display());
        }
        HarborAction::Resume { evidence } => {
            let halted = evidence.join("HALTED");
            match std::fs::remove_file(&halted) {
                Ok(()) => println!("resumed: removed {}", halted.display()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => println!("already active: no {}", halted.display()),
                Err(e) => bail!("removing {}: {e}", halted.display()),
            }
        }
        #[cfg(feature = "harbor-tools")]
        HarborAction::Tools { allow_unpinned } => {
            use bc_harbor::harbor::tools::{register, RegisterOptions};
            let registry = register(&RegisterOptions { allow_unpinned, manifests: None }).await.with_context(|| "registering the tool catalog")?;
            println!("bwrap    {}", if registry.bwrap() { "yes" } else { "no (sandbox degrades: temp dir + scrubbed env + rlimits)" });
            let caps: Vec<String> = registry.capabilities().enabled().map(|c| c.slug().to_string()).collect();
            println!("caps     {}", if caps.is_empty() { "-".into() } else { caps.join(", ") });
            println!("present  {}", registry.ids().collect::<Vec<_>>().join(", "));
            for (id, reason) in registry.absent() {
                println!("absent   {id}: {reason}");
            }
            if registry.capabilities().is_degraded() {
                println!("note     coverage degraded — see `sidle harbor tools` output and docs/harbor_tools/degradation.md");
            }
        }
        #[cfg(feature = "harbor-post")]
        HarborAction::Post { finding, scope, evidence, rung, pe_ceiling, allow_write, allow_direct_egress, allow_arbitrary, commands, dns_domain } => {
            use bc_harbor::harbor_post::pe::PeClass;
            use bc_harbor::harbor_post::{self, PostOptions, PostRung};
            let rung = PostRung::parse(&rung).with_context(|| format!("parsing rung {rung:?}"))?;
            let mut opts = PostOptions::default();
            if let Some(s) = pe_ceiling.as_deref() {
                opts.ceiling = PeClass::parse(s).with_context(|| format!("parsing ceiling {s:?}"))?;
            }
            if allow_write {
                opts.allow_write = true;
                opts.ceiling = opts.ceiling.max(PeClass::Pe2);
            }
            if allow_direct_egress {
                opts.allow_direct_egress = true;
                opts.ceiling = opts.ceiling.max(PeClass::Pe3);
            }
            if allow_arbitrary {
                opts.allow_arbitrary = true;
                opts.ceiling = opts.ceiling.max(PeClass::Pe4);
            }
            opts.commands = commands;
            opts.dns_domain = dns_domain;
            let activation = harbor_post::activate(&finding, &scope, &evidence, opts).with_context(|| format!("activating on {finding:?}"))?;
            let mut mode = activation.bind(std::sync::Arc::new(harbor_post::LocalWire))?;
            let report = mode.climb(rung).await?;
            println!("sidle: post session over `{finding}` — rung {}, {} stage(s), {} command(s), {} record(s) verified", report.rung.slug(), report.stages.len(), report.commands_used, report.verified);
            for s in &report.stages {
                println!("  stage {s}");
            }
            for i in &report.impacts {
                println!("  impact: {} [{}]", i.claim, i.evidence.join(", "));
            }
            println!("  cleanup: {} ({} entries) — {}", evidence.join("cleanup.md").display(), report.manifest.entries.len(), report.manifest.note);
        }
        HarborAction::Probe { slug, host, port, no_redact } => {
            let cat = categories::by_slug(&slug).with_context(|| format!("no category {slug:?}; `sidle harbor categories` lists them"))?;
            let probes = cat.probes()?;
            // Evidence is scratch for a one-shot probe; the cassette is the run's script.
            let scratch = tempfile::tempdir()?;
            let cas = Arc::new(Cas::open(scratch.path())?);
            let job = Job::plan(
                cat.kind(),
                &slug,
                &AssetRef::new(if port == 443 { "https" } else { "http" }, &host, port),
                ciborium::Value::Null,
                vec![],
                Budget::default(),
                cat.blast(),
                (2020, 2026),
                None,
            );
            let exec = Exec { cas, cassettes_dir: scratch.path().join("cassettes"), profile: "chrome".to_string(), redact: !no_redact };
            // Kind decides the transport: a TLS suite-offer probe speaks raw TLS,
            // port 443 speaks HTTPS, the rest keep the plain-HTTP control transport.
            let inner: Box<dyn bc_harbor::transport::Transport> = if cat.kind() == bc_harbor::job::JobKind::TlsProbe {
                Box::new(bc_harbor::transport::tls::TlsProbe::new(bc_harbor::transport::tls::ClientHelloSpec::modern(&host)))
            } else if port == 443 {
                Box::new(bc_harbor::transport::https::HyperHttps::default())
            } else {
                Box::new(HyperTransport::default())
            };
            let transport = Ported { inner, port };
            let run = exec::run_job(&transport, &job, &probes, &exec).await?;
            if run.confirmations.is_empty() {
                println!("sidle: {} exchanges, nothing confirmed for {slug} against {host}:{port}", run.exchanges);
            }
            for c in &run.confirmations {
                println!("sidle: {:?} ({:?}) via {} — {} evidence artifacts", c.family, c.strength, c.probe, c.evidence.len());
            }
        }
    }
    Ok(())
}

async fn agent(action: AgentAction) -> Result<()> {
    // The desktop app's home: on a Mac where the old Mac app kept it, elsewhere the CLI's.
    let home = if cfg!(target_os = "macos") { bc_net::home_dir()?.join("agent") } else { bc_cli::flows::client_home()? };
    let memory = bc_cli::agent::memory::Memory::at(&home);
    match action {
        AgentAction::List => {
            for c in memory.list() {
                println!("{}  {}  {}", c.id, bc_cli::agent::memory::day_of(c.updated), c.title);
            }
        }
        AgentAction::Log { conversation } => {
            let events = memory.run_log(&conversation).read();
            if events.is_empty() {
                bail!("no run log for {conversation}; `sidle agent list` shows the conversations");
            }
            println!("{}", bc_cli::agent::log::describe(&events).trim_start());
        }
        AgentAction::Eval { cases, url, model, mesh, context, decision, answers } => {
            use bc_cli::agent::http::{HttpBrain, ModelServer};
            use bc_cli::agent::Brain;
            let list: Vec<bc_cli::agent::eval::Case> = serde_json::from_slice(&std::fs::read(&cases).with_context(|| format!("cannot read {}", cases.display()))?)?;
            // Kept until the end: dropping the session stops the model.
            let mut session = None;
            let brain: std::sync::Arc<dyn Brain> = match (mesh, url, model) {
                (Some(name), _, _) => {
                    let endpoint = bc_net::bind(iroh::SecretKey::generate(), bc_net::NetConfig::default()).await?;
                    let s = bc_cli::mesh::Session::start(endpoint, Vec::new(), &name, bc_mesh::plan::Goal::Latency, Some("none"), Vec::new(), |s| eprint!("\r\x1b[Kbc: {s}")).await?;
                    eprintln!();
                    let llm = s.llm.clone();
                    eprintln!("sidle: {name} with a context of {} tokens", llm.cfg.context);
                    session = Some(s);
                    llm
                }
                (None, Some(url), Some(model)) => std::sync::Arc::new(HttpBrain::new(ModelServer { url, model, context })?),
                _ => bail!("give --mesh <model>, or --url and --model for a model server"),
            };
            let scratch = tempfile::tempdir()?;
            let base = cases.parent().unwrap_or(std::path::Path::new("."));
            let settings = bc_cli::agent::Settings { decision, ..Default::default() };
            let started = std::time::Instant::now();
            let out = bc_cli::agent::eval::run(brain, &list, base, scratch.path(), settings).await?;
            drop(session);
            eprintln!("({:.0} s)", started.elapsed().as_secs_f64());
            for o in &out {
                let checks = if o.checks.is_empty() { String::new() } else { format!("; checks: {}", o.checks.join(", ")) };
                println!("{} {}  [{}{}{checks}; {} tokens, {} copies]", if o.pass { "pass" } else { "FAIL" }, o.message, o.route, if o.tools.is_empty() { String::new() } else { format!("; {}", o.tools.join(", ")) }, o.written, o.copies);
                if !o.changed.is_empty() {
                    println!("       changed: {}", o.changed.join(", "));
                }
                for m in &o.misses {
                    println!("       {m} ({})", o.kind);
                }
                if !o.pass || answers {
                    println!("       answer: {}", bc_cli::agent::format::clip(&o.answer.replace('\n', " "), 300));
                }
            }
            let passed = out.iter().filter(|o| o.pass).count();
            println!("\n{passed} of {} passed", out.len());
            let mut kinds: Vec<(String, usize)> = Vec::new();
            for o in out.iter().filter(|o| !o.pass) {
                match kinds.iter_mut().find(|(k, _)| *k == o.kind) {
                    Some(k) => k.1 += 1,
                    None => kinds.push((o.kind.clone(), 1)),
                }
            }
            if !kinds.is_empty() {
                println!("failures: {}", kinds.iter().map(|(k, n)| format!("{n} {k}")).collect::<Vec<_>>().join(", "));
            }
            let fixed = out.iter().filter(|o| o.pass && !o.checks.is_empty()).count();
            println!("written: {} tokens, {} texts copied word for word", out.iter().map(|o| o.written).sum::<usize>(), out.iter().map(|o| o.copies).sum::<usize>());
            println!("answers a check sent back and that then passed: {fixed}");
        }
    }
    Ok(())
}

async fn mesh(cloud: &CloudClient, key_path: &std::path::Path, action: MeshAction) -> Result<()> {
    use bc_mesh::plan::Goal;
    if let MeshAction::Run { .. } | MeshAction::Serve { .. } = action {
        return mesh_run(cloud, key_path, action).await;
    }
    let model = match &action {
        MeshAction::Plan { model: None, .. } => {
            for m in bc_mesh::plan::catalog() {
                let gb = (m.layer_bytes * m.layers as u64 + m.extra_bytes) as f64 / (1u64 << 30) as f64;
                println!("{:<16} {:>4} layers  {gb:>6.1} GB (4-bit)", m.name, m.layers);
            }
            return Ok(());
        }
        MeshAction::Plan { model: Some(name), .. } => {
            Some(bc_cli::mesh::model_for(name).await?)
        }
        MeshAction::Probe => None,
        MeshAction::Run { .. } | MeshAction::Serve { .. } => unreachable!(),
    };
    let key = load_or_create_key(key_path)?;
    let me = key.public().to_string();
    let targets = bc_cli::mesh::mesh_targets(cloud, &me, &bc_cli::flows::client_home()?).await?;
    if targets.is_empty() {
        bail!("this device is not paired with any device yet; pair with `sidle pair <device>`, or join a shared one with `sidle join`");
    }
    let endpoint = bc_net::bind(key, mac_net(cloud, false).await).await?;
    println!("Measuring {} devices at once…", targets.len());
    let devices = bc_cli::mesh::probe_all(&endpoint, targets).await;
    bc_net::release(endpoint).await;
    let gb = |b: u64| b as f64 / (1u64 << 30) as f64;
    for d in &devices {
        match &d.report {
            Ok(r) => println!(
                "{:<20} {:<6} {:>7.1} ms  {:>8.1} Mbit/s up  {:>5.1}/{:<5.1} GB free  {:>5.1} GB/s memory  {}  {}",
                d.name,
                if r.via_relay { "relay" } else { "direct" },
                r.rtt_ms,
                r.up_bytes_s * 8.0 / 1e6,
                gb(r.device.mem_available),
                gb(r.device.mem_total),
                r.device.mem_bw / 1e9,
                r.device.os,
                r.device.gpu.as_ref().map_or("CPU only".to_string(), |g| format!("GPU {} at {:.0} GB/s", g.name, g.bw / 1e9)),
            ),
            Err(e) => println!("{:<20} unreachable: {e}", d.name),
        }
    }
    let (Some(model), MeshAction::Plan { throughput, speculate, .. }) = (model, action) else { return Ok(()) };
    let goal = if throughput { Goal::Throughput } else { Goal::Latency };
    let (plan, usable) = bc_cli::mesh::plan_for(&model, &devices, goal, speculate);
    if plan.pipelines.is_empty() {
        bail!("{} does not fit in the free memory of these devices together", model.name);
    }
    println!();
    for (i, p) in plan.pipelines.iter().enumerate() {
        println!("Pipeline {}:", i + 1);
        for s in &p.stages {
            println!("  {:<20} layers {:>3}..{:<3}", usable[s.device].name, s.layers.start, s.layers.end);
        }
        println!(
            "  {:.0} ms a token for one conversation ({:.0} ms of it network), {:.1} tokens/s with every stage busy, {:.0} ms network per 1000 prompt tokens",
            p.token_ms, p.network_ms, p.tokens_per_s, p.prefill_net_ms_per_1k
        );
    }
    if plan.pipelines.len() > 1 {
        println!("{:.1} tokens/s across {} replicas", plan.tokens_per_s(), plan.pipelines.len());
    }
    for &d in &plan.unused {
        println!("Not needed: {}", usable[d].name);
    }
    Ok(())
}

/// The Mac named by `--to`, else the one set with `sidle use`.
async fn target_mac(home: &std::path::Path, cloud: &CloudClient, to: Option<String>) -> Result<(String, bc_cli::flows::ResolvedMac)> {
    let target = match to {
        Some(mac) => mac,
        None => default_mac(home).context("no Mac chosen; pass --to <name> or run `sidle use <name>`")?,
    };
    let mac = resolve_mac(cloud, home, &target).await?;
    if let Some(warning) = &mac.offline_warning {
        eprintln!("sidle: warning: {warning}");
    }
    Ok((target, mac))
}

fn print_forward(event: bc_cli::forward::ForwardEvent) {
    use bc_cli::forward::ForwardEvent;
    match event {
        ForwardEvent::Opened(f) if f.local == f.remote => eprintln!("sidle: http://localhost:{} now reaches the service on the Mac", f.local),
        ForwardEvent::Opened(f) => eprintln!("sidle: http://localhost:{} now reaches port {} on the Mac (port {} is taken here)", f.local, f.remote, f.remote),
        ForwardEvent::Closed { job_id } => eprintln!("sidle: stopped forwarding {job_id}"),
        ForwardEvent::Services(_) => {}
    }
}

fn report_end(job_id: &str, exit: &Exit) {
    if *exit == Exit::Detached {
        eprintln!("sidle: service {job_id} keeps running on the Mac. Watch it with `sidle attach {job_id}`, reach its ports with `sidle forward`, stop it with `sidle stop {job_id}`.");
    }
}

fn signed_in(cloud: &CloudClient) -> Result<&CloudClient> {
    if cloud.token().is_none() {
        bail!("not signed in; run `sidle login`");
    }
    Ok(cloud)
}

fn ago(secs: i64) -> String {
    match secs {
        s if s < 120 => format!("{s}s ago"),
        s if s < 7200 => format!("{}m ago", s / 60),
        s if s < 172_800 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

async fn mesh_run(cloud: &CloudClient, key_path: &std::path::Path, action: MeshAction) -> Result<()> {
    use bc_mesh::plan::Goal;
    let key = load_or_create_key(key_path)?;
    let me = key.public().to_string();
    let signed = cloud.clone();
    let targets = bc_cli::mesh::mesh_targets(&signed, &me, &bc_cli::flows::client_home()?).await?;
    if targets.is_empty() {
        bail!("this device is not paired with any device yet; pair with `sidle pair <device>`, or join a shared one with `sidle join`");
    }
    let endpoint = bc_net::bind(key, mac_net(cloud, false).await).await?;
    let (model, draft, throughput) = match &action {
        MeshAction::Run { model, draft, throughput, .. } | MeshAction::Serve { model, draft, throughput, .. } => (model.clone(), draft.clone(), *throughput),
        _ => unreachable!(),
    };
    let goal = if throughput { Goal::Throughput } else { Goal::Latency };
    let session = std::sync::Arc::new(
        // One line that updates in place, so download progress does not scroll.
        bc_cli::mesh::Session::start(endpoint.clone(), targets, &model, goal, draft.as_deref(), Vec::new(), |s| eprint!("\r\x1b[Kbc: {s}")).await?,
    );
    eprintln!();
    for (i, p) in session.layout().await.iter().enumerate() {
        let stages: Vec<String> = p.iter().map(|(n, l)| format!("{n} {}..{}", l.start, l.end)).collect();
        eprintln!("sidle: pipeline {}: {}", i + 1, stages.join(" → "));
    }
    match action {
        MeshAction::Run { prompt, max_tokens, temperature, .. } => {
            let llm = session.llm.clone();
            let ids = llm.tokenizer.encode(&llm.tokenizer.chat_prompt(&[("user".into(), prompt)]));
            let sampling = bc_infer::Sampling { temperature, top_p: 0.95, seed: rand_seed(), allow: None };
            let (_, stats) = llm
                .generate(&ids, max_tokens, sampling, |t| {
                    print!("{t}");
                    let _ = std::io::stdout().flush();
                })
                .await?;
            println!();
            let decode_s = (stats.total_ms - stats.first_token_ms).max(1.0) / 1000.0;
            eprintln!(
                "sidle: {} prompt tokens, first token after {:.0} ms; {} tokens in {} passes, {:.1} tokens/s",
                stats.prompt_tokens, stats.first_token_ms, stats.generated, stats.passes, stats.generated.saturating_sub(1) as f64 / decode_s
            );
        }
        MeshAction::Serve { port, .. } => {
            let (cloud_c, me_c) = (signed.clone(), me.clone());
            let served = std::sync::Arc::new(bc_cli::serve::Served::new(
                session.clone(),
                std::sync::Arc::new(move || {
                    let (c, m) = (cloud_c.clone(), me_c.clone());
                    Box::pin(async move { bc_cli::mesh::mesh_targets(&c, &m, &bc_cli::flows::client_home()?).await })
                }),
            ));
            let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.with_context(|| format!("port {port} is taken"))?;
            eprintln!("sidle: serving {} at http://127.0.0.1:{port}/v1 (OpenAI-compatible). Ctrl+C stops it.", session.name);
            let balancer = session.clone();
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    match balancer.rebalance().await {
                        Ok(true) => eprintln!("sidle: moved layers to match how busy each device is"),
                        Ok(false) => {}
                        Err(e) => eprintln!("sidle: rebalancing failed: {e:#}"),
                    }
                }
            });
            axum::serve(listener, bc_cli::serve::router(served))
                .with_graceful_shutdown(async {
                    let _ = tokio::signal::ctrl_c().await;
                })
                .await?;
        }
        _ => unreachable!(),
    }
    bc_net::release(endpoint).await;
    Ok(())
}

fn rand_seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7)
}
