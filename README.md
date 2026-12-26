# desktop-dashboard

![desktop-dashboard preview: the widget in its dark and light themes, with Claude usage (session and weekly quota bars, extra spending, prepaid credits) above Octopus Agile (current price, half-hourly bar chart, below-average windows) and System (GPU, VRAM, CPU and RAM bars, GPU power, ping, busiest program). All data is invented.](docs/preview.webp)

A small desktop widget (Tauri v2) made of independent sections: live Claude Code usage
(session, weekly and model-scoped quota such as Fable, with reset countdowns; free limit resets and free credits; spending and prepaid credits), today's Octopus Agile electricity prices, and how hard this machine is working.

## How it works

- Reads the OAuth token Claude Code stores in `~/.claude/.credentials.json` (login with `claude` first).
- Polls the same endpoint that powers Claude Code's `/usage` (`GET https://api.anthropic.com/api/oauth/usage`) every minute, with exponential backoff on rate limits (the endpoint is undocumented and strict about polling). The prepaid balance is read every 5 minutes.
- Asks that endpoint with `?cedar_ember=1` and the Claude Code CLI user agent; without both, it leaves out the free limit resets. The plan badge (for example `max 5x`) comes from the account profile, because the plan stored in the credentials file can be out of date after an upgrade.
- Also shows today's (and, once published, tomorrow's) Octopus Agile half-hourly prices for region C (London; `REGION` in `octopus_agile.rs`) from the public Octopus API (no key): the current price (in the colour of its own column in the chart), each day's lowest and highest half hour, and a "Paid to use" label with an edged section when the price is negative. With your own Octopus API key it also shows what your tariff has saved against Flexible Octopus since you left it (see below).
- Hover over a row in the Claude box to see what it counts (which models and which apps), when it resets, and what happens at the limit.
- The Claude box's **Extra Spending** row shows this month's usage credit spend, also while credits are off, and opens claude.ai's usage settings (see below).
- Every block is its own section with a title row. **Click the title to collapse** the box to just its title (click again to expand), and **drag the title up or down to reorder** the boxes. Order and collapsed state are saved in `settings.json` and restored on launch.
- Frameless window on a matte surface at 96% opacity; drag it anywhere by the header — position is remembered. Dark by default; light follows the system setting.

## Agile against Flexible

The last line of the Agile box says how much your tariff has saved against Flexible
Octopus, the standard variable tariff, over every meter reading since you left
Flexible. A negative amount means Flexible would have been cheaper. One month says
little, because Agile tends to win in summer and lose in winter, so the line shows the
whole span. Hover over it for the kWh, both costs and a chart of each month's result.

- It prices your own half-hourly meter readings both ways: at the rates of the tariff
  you were on in each half hour, and at the Flexible rates in force then (Flexible
  changes every quarter). Both sides include the daily standing charge, inc VAT, paid by
  direct debit. Time you spent on Flexible itself is left out.
- Readings reach the Octopus API a day or two late, so the totals run to the last
  reading.
- The region comes from your tariff code, and the account is read every 6 hours.
- Only single-rate tariffs are compared. Half hours on an Economy 7 or other
  time-of-use tariff are left out and counted as gaps.

It needs your API key (Octopus account → Personal details → API access) and account
number in `%APPDATA%\com.yili.desktop-dashboard\octopus.json`, next to `settings.json`:

```json
{ "api_key": "sk_live_…", "account": "A-1234ABCD" }
```

The file is read on every price poll (30 minutes) and never leaves your machine. Without
it the line says "add API key" and the prices work as before. The widget only reads
the account.

## The System box

Says whether the machine keeps up with a game, a training run or a build. It reads every 3 seconds:

- **GPU** (NVIDIA): how busy it is and its core temperature, marked "hot" from 80°C. The temperature is also the badge on the title row, so it shows while the box is collapsed.
- **VRAM** and **RAM**: used of total. The bars go ochre from 70% and rust from 90%.
- **CPU**: average use of all cores, and the busiest core (one core near 100% can hold a game back while the average stays low).
- **GPU power** and fan speed.
- **Ping**: the time of one TCP handshake with `1.1.1.1:443` (`PING_TARGET` in `system_info.rs`). ICMP needs administrator rights on Windows; a handshake takes the same round trip.
- **Busiest**: the program that used the most CPU over the last 30 seconds, all its processes together.

There is no CPU temperature: Windows gives it only to programs with a kernel driver, and the value it does give without one is a motherboard zone, not the processor.

The box is built to cost nothing you can notice: no child processes, no driver, no administrator rights. CPU and memory come from `sysinfo`, the GPU from the NVIDIA driver's own library (`nvml-wrapper`; without an NVIDIA driver the GPU rows are left out). The process list is the one costly reading, so it runs every 30 seconds. Measured on a release build, the readings use about 0.5% of one core.

## Publishing the usage figures

A session that cannot reach this machine (a cloud agent, a phone) cannot see the
widget. The widget can send the Claude usage figures to an address of yours that
keeps the latest copy, where such a session reads them. It needs
`publish.json` in `%APPDATA%\com.yili.desktop-dashboard`, next to `settings.json`:

```json
{ "url": "https://example.workers.dev/live/claude-usage.md", "token": "..." }
```

- While it runs, the widget sends the text as one `PUT` to `url`, with `token` as a
  bearer token: every 5 minutes from 08:00 to midnight London time, once an hour at
  night. That is 200 sends a day, because a small receiver may allow only so many
  writes a day (the numbers are at the top of `src-tauri/src/publish.rs`). The receiver
  overwrites its one copy, so nothing piles up.
- Each send carries a `Next-Write-Seconds` header: how long until the next one at the
  latest. A receiver can call the text stale when that promise is broken.
- The text holds the plan, each limit's percentage used and reset time, the free limit
  resets left with their end dates, the share of each free credit used, and whether
  paid use past a limit is on, under a "Read at" line. It holds no amount of money and
  nothing of the Claude sign-in.
- `url` must be https, so the token never travels in the clear. Do not type the token:
  let the receiver's own setup script make it and write this file. `publish.json` is
  read at every usage poll, so adding, changing or deleting it takes effect within
  minutes, with no restart.
- The receiver I use is a small Cloudflare Worker that agents read through a connector.
  Any address that takes such a `PUT` works.
- Without a usable `publish.json` nothing is sent, and the Claude usage box says
  "Usage figures are not being sent" with the reason. Sending also stops when the
  widget stops. Two things once stopped it for three days: the widget had been started
  from inside the Claude desktop app, so it ended when that app updated; and
  `publish.json` had been written from inside that app, which gives its child
  processes a private copy of `%APPDATA%` that a widget started by Windows does not
  see. So have Windows start the widget (below), and write `publish.json` from an
  ordinary terminal.

## Keeping usage credits off

Keep usage credits **off** by default: past the plan's session or weekly limit,
Claude waits for the reset instead of spending the balance, on every surface
(claude.ai, the Claude apps, Claude Duet, Claude Code). When a run is worth
pushing through, read this month's spend in the Extra Spending row, then click
**Change limit** (or the limit itself, or "Extra Usage: Off"; a pencil marks
what can be changed). claude.ai's usage page opens in your browser: switch
credits on and type the monthly limit you want under Adjust limit (for example
this month's spend plus the most you'll allow). Anthropic stops the spend at
that limit. The box reads the account again when you come back. The dashboard
only reads the account and never changes it, because there is no public
interface for that.

## Develop

```sh
npm install
npm run tauri dev
```

Rust unit tests: `cd src-tauri && cargo test`

### Demo mode

```sh
npm run demo
```

Serves the frontend at `http://localhost:1430` with invented data in place of the
Tauri IPC calls (`src/demo.ts`), so the UI renders in a plain browser. Open
`/docs/preview/preview.html` for both themes side by side, or `/?theme=light` for
one. The normal build leaves the demo code out.

The README image is made from that page by
[auto-generate-preview-image](https://github.com/yi-li-yang/auto-generate-preview-image):
run `auto-generate-preview-image capture` (spec in `preview.json`).

## Design

The look follows Yili Yang's visual system 1.0.0 (`DESIGN.md`; the token and font
files are copied into `src/vp/`). The accent is lichen and marks the one action,
**Change limit**. Data colours mark data only: quota bars go sky, ochre from 70%,
rust from 90%; cheap Agile half hours and money saved against Flexible are spruce, money lost rust.

## Build

```sh
npm run tauri build
```

The widget runs from `src-tauri/target/release/desktop-dashboard.exe`. To put a
new version in place, run `npm run update` (Windows): it closes the running
widget, builds, and opens the new exe. Windows will not overwrite an exe that is
running, so a plain build fails with "Access is denied" while the widget is open.
Settings, window position and `octopus.json` stay in
`%APPDATA%\com.yili.desktop-dashboard`.

To have Windows start it, run `scripts\start-at-sign-in.ps1` once. It registers a
scheduled task that opens the widget when you sign in; `npm run update` then opens
the new exe through that task. Nothing restarts a widget that stops later: sign in
again or open the exe. `-Remove` takes the task away.

## Adding a new stat card

Each stat is a provider (Rust) + card renderer (TS):

1. Add `src-tauri/src/providers/<name>.rs` implementing `StatProvider` (id, poll interval, `fetch()` returning normalized JSON), and register it in `providers::all()`.
2. Add `src/cards/<name>.ts` exporting a render function `(body, payload) => void`, and register it in the `CARDS` map in `src/main.ts` with a `title`, and optionally `meta` (small badge on the right of the title row, e.g. the plan or region) and `tick` (re-evaluate time-dependent text between polls).

Every card is drawn inside its own section by `src/card-frame.ts`, so unrelated blocks stay isolated and get collapse + drag-to-reorder for free. The section style is `.card` in `src/styles.css`. Your renderer only fills the body: don't add an outer border, background or title row, and put state classes meant for the whole box (like `negative-price`) on `body.closest(".card")`. A new card appears at the end until the user moves it; the default order is `CARDS` order.

The Rust side polls each provider on its own schedule and emits `stats://<id>` events; the frontend renders whatever cards are registered. Frontend code reaches Rust only through `src/ipc.ts`; give a new command a demo answer in `src/demo.ts`.

## Deferred ideas

- **Remaining API funds** — blocked on Anthropic exposing a credit-balance endpoint ([feature request](https://github.com/anthropics/claude-code/issues/47574)); could be approximated with manual balance entry minus Admin API cost report.
- Autostart with Windows (`tauri-plugin-autostart`).
- Pin-to-desktop layer (behind other windows, Rainmeter-style).
