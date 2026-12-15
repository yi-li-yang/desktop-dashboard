import { escapeHtml, type StatsPayload } from "./claude-usage";
import { tipHtml, tipRows } from "../tooltip";

export interface AgileSlot {
  start: string;
  end: string;
  p: number; // p/kWh inc VAT
}

/** Meter readings priced both ways, for one London month or all of them. Pence inc VAT. */
export interface SavingsMonth {
  month: string; // YYYY-MM, or "all" for the total
  days: number;
  kwh: number;
  actual_p: number;
  flexible_p: number;
  standing_actual_p: number;
  standing_flexible_p: number;
  saved_p: number;
  skipped_slots: number;
}

/** What your tariff saved against Flexible Octopus (octopus_account.rs). */
export interface AgileSavings {
  status: "ok" | "no_key" | "error";
  message?: string;
  /** Set when the last read failed and older totals are shown. */
  stale?: string;
  tariff?: string | null;
  flexible?: string;
  /** First and last priced reading. */
  since?: string | null;
  through?: string | null;
  /** Every reading since you left Flexible. */
  total?: SavingsMonth;
  /** The same per month, oldest first. */
  months?: SavingsMonth[];
}

export interface AgileData {
  region: string;
  product: string;
  slots: AgileSlot[];
  savings?: AgileSavings;
}

interface DayView {
  slots: AgileSlot[];
  avg: number;
  low: AgileSlot;
  high: AgileSlot;
}

export interface AgileAnalysis {
  current: AgileSlot | null;
  today: DayView | null;
  tomorrow: DayView | null;
}

const TZ = "Europe/London";

const dayFmt = new Intl.DateTimeFormat("en-CA", { timeZone: TZ });
const timeFmt = new Intl.DateTimeFormat("en-GB", {
  timeZone: TZ,
  hour: "2-digit",
  minute: "2-digit",
  hour12: false,
});

const dayKey = (ms: number) => dayFmt.format(ms);
const clock = (ms: number) => timeFmt.format(ms);
const mean = (xs: AgileSlot[]) => xs.reduce((s, x) => s + x.p, 0) / xs.length;

function dayView(slots: AgileSlot[]): DayView | null {
  if (!slots.length) return null;
  // The first of equal prices wins, so ties name the earliest half hour.
  const low = slots.reduce((a, b) => (b.p < a.p ? b : a));
  const high = slots.reduce((a, b) => (b.p > a.p ? b : a));
  return { slots, avg: mean(slots), low, high };
}

/** Pure: derives everything the card shows from the raw slots and a clock. */
export function analyze(slots: AgileSlot[], now: number): AgileAnalysis {
  const todayKey = dayKey(now);
  const todaySlots: AgileSlot[] = [];
  const laterSlots: AgileSlot[] = [];
  for (const s of slots) {
    const k = dayKey(Date.parse(s.start));
    if (k === todayKey) todaySlots.push(s);
    else if (k > todayKey) laterSlots.push(s);
  }
  // Only the first later day (tomorrow) is ever published.
  const tomorrowKey = laterSlots.length ? dayKey(Date.parse(laterSlots[0].start)) : null;
  const tomorrowSlots = laterSlots.filter((s) => dayKey(Date.parse(s.start)) === tomorrowKey);

  const today = dayView(todaySlots);
  const tomorrow = dayView(tomorrowSlots);
  const current =
    slots.find((s) => Date.parse(s.start) <= now && now < Date.parse(s.end)) ?? null;

  return { current, today, tomorrow };
}

const fmtP = (p: number) => `${p.toFixed(2)}p`;
const fmtP1 = (p: number) => `${p.toFixed(1)}p`;
const slotTime = (s: AgileSlot) => clock(Date.parse(s.start));
const slotSpan = (s: AgileSlot) => `${slotTime(s)}–${clock(Date.parse(s.end))}`;

function chart(day: DayView, scale: { min: number; max: number }, now: number, label: string): string {
  const { min, max } = scale;
  const H = 100;
  const span = max - min || 1;
  const y0 = (max / span) * H; // zero line
  const n = day.slots.length;

  const bars = day.slots
    .map((s, i) => {
      const t0 = Date.parse(s.start);
      const t1 = Date.parse(s.end);
      const h = (Math.abs(s.p) / span) * H;
      const y = s.p >= 0 ? y0 - h : y0;
      const cls = [
        "agile-bar",
        s.p < 0 ? "bar-neg" : s.p < day.avg ? "bar-low" : "bar-high",
        t1 <= now ? "bar-past" : "",
      ].join(" ");
      const now_ = t0 <= now && now < t1;
      const hl = now_ ? `<rect class="agile-now-col" x="${i}" y="0" width="1" height="${H}"/>` : "";
      return `${hl}<rect class="${cls}" x="${i + 0.1}" y="${y.toFixed(2)}" width="0.8" height="${Math.max(h, 0.8).toFixed(2)}"><title>${clock(t0)} · ${fmtP(s.p)}</title></rect>`;
    })
    .join("");

  const zero = min < 0 ? `<line class="agile-zero" x1="0" x2="${n}" y1="${y0}" y2="${y0}"/>` : "";
  const tip = tipHtml(label, [
    ["Low", `${fmtP(day.low.p)} at ${slotSpan(day.low)}`],
    ["Avg", fmtP(day.avg)],
    ["High", `${fmtP(day.high.p)} at ${slotSpan(day.high)}`],
  ]);
  return `
    <div class="agile-chart-label">${label}<span>avg ${fmtP(day.avg)}</span></div>
    <svg class="agile-chart" viewBox="0 0 ${n} ${H}" preserveAspectRatio="none">${zero}${bars}</svg>
    <div class="agile-extremes" data-tip="${escapeHtml(tip)}">
      <span>↓ ${fmtP(day.low.p)} ${slotTime(day.low)}</span>
      <span>↑ ${fmtP(day.high.p)} ${slotTime(day.high)}</span>
    </div>`;
}

function build(data: AgileData, now: number): { html: string; negative: boolean } {
  const a = analyze(data.slots, now);
  const cur = a.current;
  const negative = !!cur && cur.p < 0;

  if (!a.today && !a.tomorrow) {
    return { html: `<div class="card-error">No Agile prices available</div>`, negative: false };
  }

  const ref = a.today?.avg ?? a.tomorrow!.avg;
  let nowHtml: string;
  if (cur) {
    const below = cur.p < ref;
    const cue = negative
      ? `<span class="agile-badge badge-paid">Paid to use</span>`
      : `<span class="agile-cue ${below ? "cue-low" : "cue-high"}">${below ? "▼ below average" : "▲ above average"}</span>`;
    nowHtml = `
      <div class="agile-now">
        <span class="agile-price ${negative ? "neg" : below ? "low" : "high"}">${fmtP(cur.p)}<small>/kWh</small></span>
        ${cue}
      </div>
      <div class="agile-until">until ${clock(Date.parse(cur.end))}</div>`;
  } else {
    nowHtml = `<div class="agile-now"><span class="agile-price">—</span></div>`;
  }

  const days = [a.today, a.tomorrow].filter((d): d is DayView => d !== null);
  const all = days.flatMap((d) => d.slots.map((s) => s.p));
  const scale = { min: Math.min(0, ...all), max: Math.max(0, ...all) };

  const charts =
    (a.today ? chart(a.today, scale, now, "Today") : "") +
    (a.tomorrow ? chart(a.tomorrow, scale, now, "Tomorrow") : "");

  const html = `
    ${nowHtml}
    ${charts}
    ${savingsLine(data.savings)}`;
  return { html, negative };
}

// ---- Savings against Flexible Octopus

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const dateFmt = new Intl.DateTimeFormat("en-GB", { timeZone: TZ, day: "numeric", month: "short" });

const monthName = (ym: string) => MONTHS[Number(ym.slice(5, 7)) - 1] ?? ym;
const pounds = (pence: number) => `£${(Math.abs(pence) / 100).toFixed(2)}`;
const signedPounds = (pence: number) => `${pence < 0 ? "−" : ""}${pounds(pence)}`;

/** "Agile" for any Agile product code, else the code itself. */
const tariffName = (code: string | null | undefined) =>
  !code ? "your tariff" : code.startsWith("AGILE-") ? "Agile" : code;

const KEY_HELP =
  "Put your Octopus API key and account number in octopus.json in " +
  "%APPDATA%\\com.yili.desktop-dashboard, as " +
  '{"api_key": "sk_live_…", "account": "A-…"}. The key is under Personal details → ' +
  "API access in your Octopus account. The widget only reads the account. " +
  "It picks the file up on the next price poll (30 min) or at restart.";

function savingsRow(label: string, value: string, valueCls: string, tip: string): string {
  return `
    <div class="agile-savings" data-tip="${escapeHtml(tip)}">
      <span class="agile-savings-label">${label}</span>
      <span class="agile-savings-value ${valueCls}">${value}</span>
    </div>`;
}

function monthRows(m: SavingsMonth, name: string): [string, string][] {
  const unit = (total: number, standing: number) =>
    m.kwh > 0 ? ` · ${fmtP1((total - standing) / m.kwh)}/kWh` : "";
  return [
    ["Used", `${m.kwh.toFixed(1)} kWh over ${m.days} day${m.days === 1 ? "" : "s"}`],
    [name.slice(0, 6), `${pounds(m.actual_p)}${unit(m.actual_p, m.standing_actual_p)}`],
    ["Flex", `${pounds(m.flexible_p)}${unit(m.flexible_p, m.standing_flexible_p)}`],
  ];
}

function savingsLine(sv: AgileSavings | undefined): string {
  if (!sv) return "";
  if (sv.status === "no_key") {
    return savingsRow("Saved vs Flexible", "add API key", "muted", tipHtml("Savings vs Flexible Octopus", [["How", escapeHtml(KEY_HELP)]]));
  }
  if (sv.status !== "ok" || !sv.total || !sv.months) {
    return savingsRow(
      "Saved vs Flexible",
      "unavailable",
      "muted",
      tipHtml("Savings vs Flexible Octopus", [["Error", escapeHtml(sv.message ?? "Unknown error")]]),
    );
  }

  const m = sv.total;
  if (m.days === 0 || !sv.since) {
    return savingsRow("Saved vs Flexible", "no readings yet", "muted", tipHtml("Savings vs Flexible Octopus", [["Note", "No meter readings since you left Flexible yet."]]));
  }

  // A single month says little (Agile tends to win in summer and lose in
  // winter), so the row shows everything since you left Flexible.
  const name = tariffName(sv.tariff);
  const sinceMs = Date.parse(sv.since);
  const thisYear = londonYm(Date.now()).slice(0, 4);
  const sinceYm = londonYm(sinceMs);
  // The year only when it is not this one.
  const yearSuffix = sinceYm.slice(0, 4) === thisYear ? "" : ` ${sinceYm.slice(0, 4)}`;
  const label = `Saved vs Flexible since ${monthName(sinceYm)}${yearSuffix}`;
  const cls = m.saved_p < 0 ? "saved-neg" : "saved-pos";

  const notes: [string, string][] = [
    ["Note", "Both include the daily standing charge. Readings arrive a day or two late."],
  ];
  if (m.skipped_slots > 0) notes.push(["Gaps", `${m.skipped_slots} half hours had no rate and are left out`]);
  if (sv.stale) notes.push(["Stale", escapeHtml(`Last read failed: ${sv.stale}`)]);
  const to = sv.through ? dateFmt.format(Date.parse(sv.through) - 1000) : "now";
  const title = `${name} vs Flexible Octopus, ${dateFmt.format(sinceMs)}${yearSuffix} – ${to}`;

  const tip = tipHtml(escapeHtml(title), monthRows(m, name)) + monthChart(sv.months) + tipRows(notes);
  return savingsRow(label, signedPounds(m.saved_p), cls, tip);
}

/** Whole pounds with a sign, for labels on the month chart. */
const roundPounds = (pence: number) => `${pence < 0 ? "−" : ""}£${Math.round(Math.abs(pence) / 100)}`;

/**
 * Saved (up, spruce) or lost (down, rust) in each month, from one zero line.
 * The tip takes no pointer, so the best and worst months carry their values.
 */
function monthChart(all: SavingsMonth[]): string {
  const months = all.slice(-12);
  if (!months.length) return "";
  const BAND = 24, COL = 14, PLOT = 56, LABEL = 12, MONTH = 16, R = 4;
  const vals = months.map((mo) => mo.saved_p);
  const up = Math.max(0, ...vals);
  const down = Math.max(0, ...vals.map((v) => -v));
  const top = up > 0 ? LABEL : 2;
  const y0 = top + (PLOT * up) / (up + down || 1);
  const bottom = top + PLOT + (down > 0 ? LABEL : 2);
  const W = months.length * BAND;
  const H = bottom + MONTH;
  const best = up > 0 ? vals.indexOf(up) : -1;
  const worst = down > 0 ? vals.indexOf(-down) : -1;

  const cols = months
    .map((mo, i) => {
      const v = mo.saved_p;
      const h = (PLOT * Math.abs(v)) / (up + down || 1);
      const x = i * BAND + (BAND - COL) / 2;
      const cx = i * BAND + BAND / 2;
      const r = Math.min(R, h, COL / 2);
      // Square at the zero line, rounded at the far end.
      const tip = v >= 0 ? y0 - h : y0 + h;
      const s = v >= 0 ? 1 : -1;
      const path = h < 0.5 ? "" : `<path class="${v >= 0 ? "col-pos" : "col-neg"}" d="M${x},${y0} V${tip + s * r} Q${x},${tip} ${x + r},${tip} H${x + COL - r} Q${x + COL},${tip} ${x + COL},${tip + s * r} V${y0} Z"/>`;
      const label =
        i === best ? `<text class="val" x="${cx}" y="${tip - 3}" text-anchor="middle">${roundPounds(v)}</text>`
        : i === worst ? `<text class="val" x="${cx}" y="${tip + 10}" text-anchor="middle">${roundPounds(v)}</text>`
        : "";
      const month = `<text x="${cx}" y="${H - 2}" text-anchor="middle">${monthName(mo.month)}</text>`;
      return path + label + month;
    })
    .join("");
  const zero = `<line class="zero" x1="0" x2="${W}" y1="${y0}" y2="${y0}"/>`;
  const aria = months.map((mo) => `${monthName(mo.month)} ${mo.saved_p < 0 ? "lost" : "saved"} ${pounds(mo.saved_p)}`).join(", ");
  const caption = all.length > 12 ? "Last 12 months" : "By month";
  return `<div class="tip-key">${caption}</div>
    <svg class="tip-chart" width="${W}" height="${H}" viewBox="0 0 ${W} ${H}" role="img" aria-label="${escapeHtml(aria)}">${zero}${cols}</svg>`;
}

const ymFmt = new Intl.DateTimeFormat("en-CA", { timeZone: TZ, year: "numeric", month: "2-digit" });
/** London "YYYY-MM" at an instant. */
const londonYm = (ms: number) => ymFmt.format(ms).slice(0, 7);

const cache = new WeakMap<HTMLElement, AgileData>();
const shown = new WeakMap<HTMLElement, string>();

function paint(container: HTMLElement, data: AgileData): void {
  const { html, negative } = build(data, Date.now());
  // The glow belongs on the whole box, not just the body.
  container.closest(".card")?.classList.toggle("negative-price", negative);
  // Skip identical markup so the 30s tick doesn't restart CSS animations.
  if (shown.get(container) === html) return;
  shown.set(container, html);
  container.innerHTML = html;
}

export function renderOctopusAgile(container: HTMLElement, payload: StatsPayload<AgileData>): void {
  if (!payload.ok) {
    if (!cache.has(container)) {
      container.innerHTML = `<div class="card-error">${payload.error?.message ?? "Unknown error"}</div>`;
    }
    return;
  }
  cache.set(container, payload.data!);
  paint(container, payload.data!);
}

/** Re-evaluates the current slot from cached prices without a new fetch. */
export function tickAgile(container: HTMLElement): void {
  const data = cache.get(container);
  if (data) paint(container, data);
}
