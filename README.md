<p align="center">
  <img src="design/icon.svg" width="128" alt="Sidle's icon: a hermit crab whose shell is a processor">
</p>

<h1 align="center">Sidle</h1>

<p align="center">
  <b>Use your other computers as if they were this one.</b><br>
  Run code on any of your Macs and PCs, run AI models across all of them at once,<br>
  and give those models an agent that works in your folders.<br>
  No cloud, no VPN, no server to rent.
</p>

<p align="center">
  <a href="https://github.com/Harshil089/Borrowed-Compute-releases/releases/latest"><img src="https://img.shields.io/github/v/release/Harshil089/Borrowed-Compute-releases?label=release&color=111111" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/macOS-Apple%20Silicon-111111" alt="macOS">
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-111111" alt="Windows">
  <img src="https://img.shields.io/badge/Rust-1.91-111111" alt="Rust 1.91">
</p>

<p align="center">
  <a href="https://github.com/Harshil089/Borrowed-Compute-releases/releases/latest/download/BorrowedComputeAgent.dmg"><b>Download for Mac</b></a>
  &nbsp;·&nbsp;
  <a href="https://github.com/Harshil089/Borrowed-Compute-releases/releases/latest/download/BorrowedCompute-setup.exe"><b>Download for Windows</b></a>
  &nbsp;·&nbsp;
  <a href="https://borrowed-compute.vercel.app">Website</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="website/img/mesh-dark.webp">
    <img src="website/img/mesh-light.webp" width="820" alt="The Mesh page, with example computers: a model's layers split over three of them, joined by cables">
  </picture>
</p>

A hermit crab lives in a shell it borrowed. Your code does the same: it moves into your
other computer, works there, and leaves the place empty. To *sidle* is to move sideways,
which is where the work goes: not up to a cloud, just across.

> Sidle was called **Borrowed Compute** until December 2026. Installed copies become Sidle
> through an ordinary update. The download files, the releases repository and `bc.toml`
> keep their earlier names.

```
   This computer                                         Your other computer
  ┌──────────────────────┐   encrypted, direct      ┌──────────────────────────┐
  │  project folder      │ ───────────────────────▶ │  sandboxed job           │
  │  live output         │   (relay as fallback)    │  its own toolchains      │
  │  localhost:5173      │ ◀─────────────────────── │  its CPU, GPU and RAM    │
  └──────────────────────┘                          └──────────────────────────┘
```

Pick a project folder, type a command, and it runs on another of your computers: builds,
tests, scripts, dev servers. Output streams back live, and dev servers open in this
computer's browser at `localhost`. It works in any direction (Windows to Mac, Mac to
Windows, Mac to Mac, PC to PC), on any network, and nothing from your project stays on the
other computer once the job ends.

## Contents

- [Features](#features)
- [Get started](#get-started)
- [Run AI models across your devices](#run-ai-models-across-your-devices)
- [An agent on your own model](#an-agent-on-your-own-model)
- [Share a computer with someone](#share-a-computer-with-someone)
- [Security](#security)
- [Command line](#command-line)
- [Develop](#develop)

## Features

| | |
|---|---|
| **Run any command** | `cargo test`, `npm run build`, `python train.py`, a shell script. The project is packed, sent, run in a fresh workspace and deleted after. Projects up to 20 GB. |
| **Live output and timings** | Connect, upload, first output and total time, direct or relay, plus what the job used: CPU time, cores, peak memory. |
| **Knows your project** | Recognizes Node, Python, Rust, Go, plain HTML and more, and suggests the right commands for the other computer's system. A `bc.toml` in the folder always wins. |
| **Fixes first-run failures** | `node_modules`, `.venv` and build output are not uploaded, so it installs and builds first when a command needs it. After a failure (a missing module, command or build file) it fixes the cause and runs once more. |
| **Servers that keep running** | Tick *Keep running* (it ticks itself for `dev`, `start` and `serve` scripts) and the server stays up, with the computer kept awake, until you press Stop. |
| **Port forwarding** | A server on the other computer's port 5173 opens at `http://localhost:5173` here, and reconnects quietly over flaky networks. |
| **AI models across devices** | One language model split over several of your computers, this one included, served at an OpenAI-compatible address. GPUs used automatically. [More below.](#run-ai-models-across-your-devices) |
| **An agent** | A conversation with your Mesh model that edits files in a folder, runs commands in the sandbox, reads the web and remembers. Four approval modes. [More below.](#an-agent-on-your-own-model) |
| **One app, both roles** | The same app uses other computers and lends this one. Lending is one switch. |
| **Updates itself** | Moves to the latest signed release when it starts; dropped downloads are retried. |

## Get started

1. **Install the app** on each computer:
   [Mac](https://github.com/Harshil089/Borrowed-Compute-releases/releases/latest/download/BorrowedComputeAgent.dmg) ·
   [Windows](https://github.com/Harshil089/Borrowed-Compute-releases/releases/latest/download/BorrowedCompute-setup.exe).
   > The Mac app is not notarized yet: the first time, open **System Settings › Privacy & Security** and click **Open Anyway**. On Windows, SmartScreen may warn; choose **More info › Run anyway**.
2. **On your first computer**, sign in with GitHub and choose **Keep the account on this device**.
3. **On each other computer**, the app asks *Where does your account live?* Pick your first computer from the network list, or paste its code (shown in **Settings**, under **Paired devices**), and sign in with the same account.
4. **Pair once.** Click **Pair** next to the computer you want to use. It shows a code; type that code into the request on the other computer.
5. **Run.** Choose a project folder, pick or type a command, and press **Run**.

Computers find each other by code alone. They connect directly when the network allows and
through a relay when it does not (a VPN, a strict Wi-Fi), end-to-end encrypted either way.

## Run AI models across your devices

The **Mesh** page (or `sidle mesh`) runs one language model on several of your paired
computers at once, with no cloud. Each computer holds only its share of the model.

```
   coordinator ──tokens──▶ ┌─────────┐ ──hidden state──▶ ┌─────────┐ ──▶ ┌─────────┐
   (this computer)         │ layers  │                   │ layers  │     │ layers  │
        ▲                  │  0–9    │                   │ 10–25   │     │ 26–31   │
        └──── next token ──┤  GPU    │                   │  CPU    │     │  GPU    │
                           └─────────┘                   └─────────┘     └─────────┘
```

- **Your models, your hardware.** Llama 3, Qwen2.5, Qwen3, Qwen3.5 and Qwen3.6 in GGUF,
  mixtures of experts such as Qwen3.6-35B-A3B included, from Qwen2.5 0.5B up to Hermes 3
  405B split across files, run by Sidle's own engine. Connect Hugging Face and type a
  name to search it, or paste the link of a model's page or of one `.gguf` file; any
  other https `.gguf` address works too.
- **This computer counts.** The computer you ask from holds the first layers itself, so a
  model that fits here never touches the network, and two laptops with a few GB free each
  run a model neither could hold alone.
- **GPUs first.** Metal on a Mac, CUDA on an NVIDIA card, used automatically and checked
  against the CPU at startup. A card takes the layers that fit; RAM takes the rest.
- **Exact.** Data between devices crosses as exact values, so a split model writes exactly
  what the whole model writes.
- **Weights in memory only.** Each computer downloads only its own layers, straight into
  RAM, never to disk, and drops them two minutes after the model stops.
- **Balanced live.** The planner measures every device and link, puts layers where they
  cost least, and moves them when a device gets busy.
- **Context that fits.** A conversation's context is capped at what the devices can hold;
  the GPU keeps its key/value cache in f16.
- **Faster with more devices.** A small draft model guesses ahead, and batches of guesses
  keep every device busy at once; the coordinator measures whether guessing pays and turns
  it off where it does not.

```bash
sidle mesh probe                          # measure your devices
sidle mesh plan llama-3.1-8b              # see where each layer would run
sidle mesh run  llama-3.1-8b "Hello"      # answer one prompt
sidle mesh serve llama-3.1-8b             # OpenAI-compatible API at http://127.0.0.1:8484/v1
```

A computer someone shared with you joins your Mesh only if its owner turns on **Let guests
use this device in their Mesh**: the computers in a pipeline see the conversation.

The design, the math and the research behind it are in [`docs/mesh.md`](docs/mesh.md).

## An agent on your own model

The **Agent** page is a conversation with the Mesh model that can use tools. Everything it
keeps (conversations, run logs, notes, skills, settings) stays on the computer that runs it.

| Tool | What it does |
|---|---|
| **Files** | Read, search and edit inside the folder you attach, and nowhere else. |
| **Run** | Commands on a packed copy, in this computer's job sandbox or on a paired computer. |
| **Web** | Search, and read public https pages only, never this computer or your network. |
| **Reminders** | "Remind me at 5" becomes a notification. |
| **Memory** | Past conversations come back when you refer to them; notes when you ask it to keep one. |
| **Yours** | MCP servers (stdio and Streamable HTTP), skills, and helper sub-agents. |

**Modes**, like Claude Code's: *Manual* asks before anything but reading, *Accept edits*
runs file edits, *Auto* runs everything, *Plan* only reads and answers with a numbered plan.

**Built for small models.** Every message goes through the same steps: shortcuts for what
the words plainly ask, otherwise the tools ranked against the message and the model's pick
held to valid choices; calls filled in and checked against each tool's schema; exact
answers (times, sums) from code; and each answer checked against what the tools returned,
then written again or marked unconfirmed. With a model server set, it writes the answer
when the checks still fail. The research behind each step is in
[`docs/harness.md`](docs/harness.md).

```bash
sidle agent list                     # conversations, newest first
sidle agent log <conversation>       # a run step by step
sidle agent eval docs/agent-evals/cases.json --mesh qwen3-0.6b
```

## Share a computer with someone

People on other accounts can use your computer only if you invite them; nobody can find it
otherwise.

1. In **Settings**, under **Sharing**, turn on **Share this device**, type the person's name and click
   **Invite**. Send them the message it shows. The invite works once, within 7 days.
2. They choose **Use a shared device** and paste the invite. They need no account. Their
   computer shows a code.
3. They read you the code; you type it into the request on your computer.

Turning sharing off, or removing them, stops their jobs and servers. Guests never join AI
model pipelines. From the command line a guest joins with `sidle join <invite>`.

## Security

Jobs are code from another computer plus every package they install, so the lender treats
them as untrusted.

| | |
|---|---|
| **Sandboxed jobs** | A Seatbelt sandbox on macOS, an AppContainer inside a Job Object on Windows. A job reads and writes only its own workspace and reads your toolchains; it cannot read the rest of your home folder (`~/Documents`, `~/.ssh`, `~/.aws`), the keychain or other apps' data. |
| **Nothing stays** | The workspace, including every downloaded dependency, is deleted when the job ends. Each run starts from empty caches. |
| **Pairing** | Only devices on your own account can ask, and only with a code you type on the other computer. Three wrong codes delete the request. |
| **One owner** | The built-in cloud accepts only its owner's account; anyone else with the code is refused at sign-in. |
| **Guests by invite only** | Single use, 7 days, still needs your approval. Only a hash of it is stored. |
| **Encrypted transport** | iroh QUIC with per-device keys. Relays forward traffic they cannot read. |
| **Secrets** | Sessions and device keys live in the system keychain. GitHub tokens are used once at sign-in and dropped. |
| **Signed updates** | Each app installs only packages signed with the project's update key. |

**Known limits:** jobs run as your own user (a separate job user is planned), the Mac app
is ad-hoc signed and not notarized, and the Windows installer is not code-signed.

## Command line

`sidle` sends jobs and runs models as the app does. It is not in the download yet; build it
from this repository with `cargo install --path apps/bc-cli`.

```bash
sidle login
sidle pair studio                    # shows a code; type it on the other computer
sidle use studio                     # default computer for sidle run
sidle join <invite>                  # use a computer someone shared with you

sidle run -- cargo test              # run a command; --timings, --relay-only
sidle run --service -- npm run dev   # keep a server running and forward its ports
sidle services                       # servers this device started
sidle attach <id>                    # watch one; Ctrl+C stops watching only
sidle forward                        # forward their ports to localhost
sidle stop <id>

sidle mesh probe | plan | run | serve
sidle agent list | log | eval
```

## Develop

| Path | What it is |
|---|---|
| `crates/bc-proto` | Job spec (`bc.toml`), device-to-device wire messages, cloud API bodies |
| `crates/bc-net` | iroh endpoints, device keys, framed messages, nearby devices, the cloud over iroh |
| `crates/bc-auth` | Cloud API client and session storage |
| `crates/bc-secrets` | Keychain storage for keys and sessions |
| `crates/bc-infer` | The inference engine: GGUF, quantized kernels, Llama/Qwen, tokenizers, Metal and CUDA |
| `crates/bc-mesh` | Several devices as one: probing, planning, pipelines, speculative decoding |
| `apps/bc-agent` | Lending: job runner, sandboxes, services, port forwarding, guests |
| `apps/bc-cli` | `sidle`: packing, running, detection, auto-fix, forwarding, mesh, OpenAI endpoint, the agent |
| `apps/bc-cloud` | Cloud API: sign-in, devices, pairing, presence (axum; SQLite or Postgres) |
| `apps/bc-desktop` | The app "Sidle" for Mac and Windows (Tauri 2, plain HTML/CSS/JS) |
| `docs/` | `mesh.md` (the Mesh design), `harness.md` (the agent), `frontier.md` (faster decoding), agent evals |
| `website/` | [borrowed-compute.vercel.app](https://borrowed-compute.vercel.app): static pages, `python3 website/build.py`, `vercel deploy --prod` |

```bash
cargo test --workspace
cargo clippy --workspace --all-targets
cd apps/bc-desktop && npx @tauri-apps/cli@2.12.4 build
```

<details>
<summary><b>More: tests, releases, a cloud on a server</b></summary>

- Rust 1.91 is pinned in `rust-toolchain.toml` (iroh needs it).
- Cloud tests run against SQLite with a fake GitHub and Google; set
  `BC_TEST_DATABASE_URL=postgres://…/postgres` to run them against Postgres too.
- `cargo run -p bc-agent --example sandbox_check` runs real projects inside the job
  sandbox (needs network).
- `BC_TEST_MODEL=<model.gguf> cargo test -p bc-mesh --release --test llm real_model -- --ignored --nocapture`
  runs a real model over three stages and checks it against the unsplit model.
- After editing the GPU kernels, run `crates/bc-infer/src/gpu/build-ptx.sh` (needs
  Homebrew's `llvm`); a test fails until you do.
- The Windows build must run on Windows (`ring` needs the Windows SDK); the `windows`
  workflow builds and tests it on every pull request.

**Releases.** Every merge to `main` runs the `release` workflow, which releases only the
builds whose files changed. The Mac build (`agent-v…`) and the Windows build (`client-v…`)
are versioned separately and published, signed, to
[Borrowed-Compute-releases](https://github.com/Harshil089/Borrowed-Compute-releases).

**A cloud on a server** instead of on one of your computers (a GitHub OAuth app with Device
Flow enabled; only the client id is used):

```bash
BC_DATABASE_URL=postgres://user@host/db BC_GITHUB_CLIENT_ID=<client id> cargo run -p bc-cloud
```

Devices then use its web address instead of a computer's code. `BC_SINGLE_OWNER=1` locks
it to one account, and `BC_RELAY_URL` advertises a relay of your own.

</details>

<p align="center"><sub><code>CLAUDE.md</code> holds the design rules and decisions behind all of this.</sub></p>
