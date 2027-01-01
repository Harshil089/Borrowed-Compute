---
name: Sidle
description: Porcelain and ink by day, midnight lacquer by night; Geist type, one ink accent, motion that shows what is happening.
colors:
  bg: "#f4f4f2"
  sidebar: "#ececea"
  surface: "#ffffff"
  subtle: "#f7f7f5"
  ink: "#101116"
  ink-2: "#4a4e58"
  ink-3: "#6b707b"
  accent: "#111216"
  on-accent: "#ffffff"
  ok: "#1d7f49"
  warn: "#9a5a00"
  bad: "#b8302f"
  load-low: "#101116"
  load-mid: "#d9900f"
  load-high: "#d92d24"
  dark-bg: "#0d0e11"
  dark-sidebar: "#15161a"
  dark-surface: "#16171b"
  dark-ink: "#f2f2f4"
  dark-ink-2: "#a8acb6"
  dark-ink-3: "#8a8f9c"
  dark-accent: "#f2f2f4"
  dark-on-accent: "#0d0e11"
typography:
  body:
    fontFamily: "Geist, -apple-system, Segoe UI, system-ui, sans-serif"
    fontSize: "13.5px"
    lineHeight: 1.5
  page-title:
    fontFamily: "Geist"
    fontSize: "28px"
    fontWeight: 500
    letterSpacing: "-0.03em"
  heading:
    fontFamily: "Geist"
    fontSize: "14px"
    fontWeight: 500
  label:
    fontFamily: "Geist"
    fontSize: "12px"
    fontWeight: 500
  figure:
    fontFamily: "Geist"
    fontSize: "26px"
    fontWeight: 300
    letterSpacing: "-0.03em"
  mono:
    fontFamily: "Geist Mono, ui-monospace, SF Mono, Cascadia Mono, monospace"
    fontSize: "12.5px"
rounded:
  card: "14px"
  control: "8px"
  pill: "999px"
spacing:
  xs: "6px"
  sm: "8px"
  md: "12px"
  lg: "18px"
  xl: "22px"
  2xl: "32px"
---

# Design System: Sidle

## Overview

The owner chose a precise, quiet language (owner decision, 2026-11-05, replacing the earlier Stripe-indigo look): porcelain surfaces and black ink in light mode, midnight surfaces and near-white ink in dark mode, Geist type, and the structure of native desktop apps (a sidebar, native window frames). Light is the default; dark matches it role for role.

## Colors

Warm-grey window, white cards, ink text in three steps. The accent is ink itself: black in light mode, near-white in dark mode. It marks the primary button, the selected item, progress, switches and focus. Anything filled with the accent carries `--on-accent` for its text or knob, so it stays visible in both modes. There is no purple or indigo anywhere.

Green, amber and red appear only as status: outlined pills and banners, and the added and removed lines of a file change.

The live core grid is the one place colour carries load. Each cell's opacity is that core's measured use. The whole grid shifts from ink (light load) to a yellow gradient (medium, average over 40%) to a red gradient (heavy, over 66%), gliding between bands.

## Typography

Geist and Geist Mono, bundled in `ui/fonts/` (SIL OFL, `OFL.txt`), with the system fonts as fallbacks:

- Page titles: 28px medium, tight tracking.
- Section headings: 14px medium.
- Labels: 12px.
- Body: 13.5px.
- Measured figures (run time, CPU time, memory): large and light (300), with a small unit beside them.
- Commands, paths, output and codes: Geist Mono.

## Layout

Both apps are a sidebar and a main area.

**Sidebar:**
- **Pages:** Mesh, Agent and This device, with the lending status at the end of its row. Only what people open every day gets a row here; anything set once lives in Settings.
- **Run on:** computers to run on, each as its pixel drawing at one pixel a square, with "On this network" and the servers you started below them. A row has a button only when there is something to do (Pair, Leave).
- **Foot:** the account, which opens Settings.
- One sliding highlight marks where you are.

**Native feel:** the web view never shows. The arrow cursor everywhere but text links, the system's right-click menu only in fields and on selected text, and no page shortcuts such as reload, print or find (`motion.js`, `tauri.conf.json`).

**Main area:**
- **New run:** the page header, then the run card. The run card shows the two computers with the wire between them, the folder and the command with suggestions, then options and the Run button; a four-step progress bar appears while a run is on. Below it sits the output card, with the log on the left and the measured summary on the right.
- **Mesh:** a desk of the account's computers, always measuring while the page is on screen.
  - Each computer is a pixel drawing (`pixel.js`, 2px squares, 96 by 60) with its maker's mark: a laptop from behind, or a desktop from the front with its machine beside the screen (flat for a Mac mini, taller for a Mac Studio, a tower for a PC; an iMac is one piece). Makers without a drawn mark have their name in pixel letters. Apple lids are silver, the rest graphite.
  - **Interconnected** (the default): every computer that can help is connected. Plugs fly out one after another (420ms each, 300ms apart) along the planner's own order, each computer's layers showing as its plug lands. Computers the plan rests are joined to this one by a grey cable. It plays when the plan changes, never in a loop.
  - **Manual**: dragging a plug from one computer to another joins them, and the planner splits the model over every computer joined to this one. A click, or Enter, on a plug and then on the other computer does the same.
  - The split is one square for each layer, grouped by the computer that holds it.
- **Agent:** a work log, not a chat: no bubbles, no cards around the conversation.
  - The start page is the composer over the past conversations.
  - An open conversation fills the main area. Each request opens a turn as its heading; under it, what the agent did is a ledger of one-line steps (verb, what it worked on, what came of it, read from the result), and a step opens to its diff or output.
  - Only a step that waits for approval is raised off the page, with the whole change or command on it.
- **This device:** the lending switch, requests to approve, the current run (with the live core grid; shown while something runs and for a minute after), running servers, and recent runs with how long ago each ended.
- **Settings:** Account, Paired devices, Sharing, Appearance and App, one below the other: what each is on the left, its controls on the right, a line between them. The Agent page's Memory and servers follows the same layout.

## Components

- **Cards:** 14px corners, a layered soft shadow and a one-pixel top highlight.
- **Buttons:**
  - Quiet grey fills.
  - Primary is ink with a light top edge and a soft glow.
  - Danger is red text.
  - Buttons press in to 97%.
- **Fields:** a soft fill that turns white with an ink focus ring.
- **Badges:** outlined pills; running is a grey fill.
- **Progress:** four thin bars that fill as each step completes.
- **Switches, checkboxes and segmented controls:** follow macOS, filled with the accent.
- **Dialogs and the command palette:** frosted sheets that grow from the top.

## Hermit

Owner decision, 2026-12-31: a small crab icon in the bottom right corner of every signed-in page opens a pop-up chat. It can be dragged, or moved with the arrow keys, and stays where it was put; the chat opens toward the free side, and the icon steps off any approval or pairing control. It is the one place with chat bubbles. The bot is called Hermit (renamed from "Crab", owner decision 2027-01-01); the icon stays its own pixel drawing in one colour, on an ink circle (near-white in dark mode).

It is a typed conversation: after the opening message there are no option buttons (owner decision 2027-01-01). Hermit asks only for what it is missing, remembers what was said, and every reply restates what it took in, so a wrong reading shows and is put right by typing. Its suggestion is a list of what would change, from what to what, applied only by Apply or a typed yes, with Undo; the fields concerned get a dashed outline. Sizes and speeds it states are the planner's; what it assumes, it says.

## Motion

Short and functional. Every motion answers "what just changed?":

- **The sidebar highlight slides** to the item you picked (220ms).
- **Pages enter** with a fade, an 8px move in the direction you travelled and a slight blur (260ms). The old page fades out in 90ms.
- **The page title** shrinks into the frosted bar once you scroll under it.
- **The Run button** turns into the live run timer, or "Serving" with uptime for a server.
- **Results count up** once when a run ends.
- **Requests rise in** when they arrive. After approval they show "Paired" and fold away.
- **Core cells** fade between measured loads, and the load colour glides between bands.
- **The command palette** (⌘K or Ctrl+K) grows in when clicked.
- **Hermit waves** a claw once, under a small "Hi", when the pointer or keyboard focus comes to it. Not while it is dragged or its chat is open.

Anything started from the keyboard switches instantly. Nothing loops for attention, with one exception the owner asked for (2027-01-01): the small Hermit standing on the Agent page's message box plays one of thirty pixel animations after another, in random order, for as long as the agent is working on the open conversation. It is still when the agent is idle or waits for an approval, and under reduced motion. Reduced motion turns all of it off.
