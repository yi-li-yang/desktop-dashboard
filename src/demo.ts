// Demo mode (`npm run demo`): stands in for the Rust side so the widget renders
// in a plain browser. Every number here is invented: the usage, quota,
// spending and credits belong to no account, and the Agile prices are a
// made-up winter day, not published tariff data. Times are relative to the
// page's clock, so the widget looks live whenever it is opened.
//
// URL flags: `?theme=dark` or `?theme=light` fixes the theme. Inside an iframe
// (docs/preview/preview.html), the widget's height is posted to the parent,
// which stands in for the Tauri window.

import type { InvokeArgs } from "@tauri-apps/api/core";
import type { ClaudeUsageData, StatsPayload } from "./cards/claude-usage";
import type { AgileData, AgileSavings, AgileSlot, SavingsMonth } from "./cards/octopus-agile";
import type { SystemInfoData } from "./cards/system-info";

const MIN = 60_000;
const HOUR = 60 * MIN;
const DAY = 24 * HOUR;
const iso = (ms: number) => new Date(ms).toISOString();

function claudeUsage(now: number): ClaudeUsageData {
  const nextMonth = new Date(now);
  nextMonth.setUTCMonth(nextMonth.getUTCMonth() + 1, 1);
  nextMonth.setUTCHours(0, 0, 0, 0);
  return {
    plan: "max 5x",
    session: { utilization: 38, resets_at: iso(now + 2 * HOUR + 14 * MIN) },
    weekly: { utilization: 61, resets_at: iso(now + 3 * 24 * HOUR + 5 * HOUR) },
    weekly_sonnet: { utilization: 44, resets_at: iso(now + 3 * 24 * HOUR + 5 * HOUR) },
    weekly_opus: null,
    scoped: [
      { name: "Fable", utilization: 12, resets_at: iso(now + 3 * 24 * HOUR + 5 * HOUR), allowance_pct: 50 },
    ],
    free_resets: [
      { label: "Free limit reset", kind: "full", left: 1, usable_now: true, ends_at: iso(now + 20 * 24 * HOUR) },
      { label: "New model launch: one Fable reset", kind: "Fable", left: 2, usable_now: true, ends_at: iso(now + 90 * 24 * HOUR) },
    ],
    free_credits: [
      {
        label: "Claude Duet credit",
        left: 212.4,
        total: 300,
        utilization: 29,
        resets_at: iso(now + 4 * 24 * HOUR),
        ends_at: iso(now + 35 * 24 * HOUR),
      },
    ],
    breakdown: [
      { name: "Claude Code", percent: 74 },
      { name: "Chats", percent: 26 },
    ],
    extra_usage: {
      is_enabled: false,
      monthly_limit: null,
      used: 12.4,
      balance: null,
      utilization: null,
      spend_limit_reached: false,
      resets_at: iso(nextMonth.getTime()),
    },
    prepaid: {
      balance: 31.6,
      active_credit: 50,
      credit_seen: 50,
      credit_added: 0,
      tracking_since_ms: now - 40 * 24 * HOUR,
      paid_this_month: 45,
      paid_tracked: 0,
      auto_reload: false,
      reload_threshold: null,
      reload_to: null,
    },
  };
}

// p/kWh for each half hour from 00:00, London time: a windy night that dips
// below zero, a morning rise, a midday trough and the 16:00–19:00 peak.
const PRICES = [
  13.1, 11.8, 9.6, 7.2, 4.1, -0.8, -1.6, 1.9, 5.4, 8.8, 11.2, 13.9,
  17.4, 20.1, 23.6, 25.2, 24.8, 22.3, 20.7, 19.4, 18.1, 17.6, 16.2, 15.3,
  14.1, 13.4, 12.8, 12.2, 12.9, 13.7, 16.4, 19.8, 31.2, 34.6, 36.9, 35.1,
  32.4, 27.9, 22.6, 21.3, 20.4, 19.1, 18.2, 17.0, 16.3, 15.1, 14.4, 13.2,
];

/** Midnight in London for the day that contains `now`. */
function londonMidnight(now: number): number {
  const day = new Intl.DateTimeFormat("en-CA", { timeZone: "Europe/London" }).format(now);
  const utcMidnight = Date.parse(`${day}T00:00:00Z`);
  const hour = Number(
    new Intl.DateTimeFormat("en-GB", { timeZone: "Europe/London", hour: "2-digit", hourCycle: "h23" }).format(utcMidnight),
  );
  return utcMidnight - hour * HOUR; // British Summer Time puts midnight at 23:00 UTC
}

function octopusAgile(now: number): AgileData {
  const start = londonMidnight(now);
  const slots: AgileSlot[] = PRICES.map((p, i) => ({
    start: iso(start + i * 30 * MIN),
    end: iso(start + (i + 1) * 30 * MIN),
    p,
  }));
  return { region: "C", product: "AGILE-DEMO", slots, savings: agileSavings(now, start) };
}

/** Invented Agile unit prices by month (p/kWh, use-weighted): cheap in summer, dear in winter. */
const DEMO_AGILE_P = [31, 28, 23, 19, 16, 15, 15, 16, 19, 23, 28, 31];

/** An invented household: about 9 kWh a day, on Agile against a flat 24.5p Flexible. */
function demoMonth(month: string, days: number, agileP: number): SavingsMonth {
  const kwh = Math.round(days * 9.4 * 10) / 10;
  const r = (x: number) => Math.round(x * 100) / 100;
  const standing_actual_p = r(days * 37.65);
  const standing_flexible_p = r(days * 41.39);
  const actual_p = r(kwh * agileP + standing_actual_p);
  const flexible_p = r(kwh * 24.5 + standing_flexible_p);
  return {
    month, days, kwh, actual_p, flexible_p, standing_actual_p, standing_flexible_p,
    saved_p: r(flexible_p - actual_p), skipped_slots: 0,
  };
}

/** On Agile since 5 April of the current year (or last year, early in the year). */
function agileSavings(now: number, todayStart: number): AgileSavings {
  const [y, m, d] = new Intl.DateTimeFormat("en-CA", { timeZone: "Europe/London" }).format(now).split("-").map(Number);
  const startYear = m >= 5 ? y : y - 1;
  const months: SavingsMonth[] = [];
  for (let yy = startYear, mm = 4; yy < y || (yy === y && mm <= m); mm === 12 ? (yy++, (mm = 1)) : mm++) {
    const inMonth = new Date(Date.UTC(yy, mm, 0)).getUTCDate();
    const days =
      yy === y && mm === m ? Math.max(0, d - 2) // readings run two days behind
      : yy === startYear && mm === 4 ? inMonth - 4
      : inMonth;
    if (days > 0) months.push(demoMonth(`${yy}-${String(mm).padStart(2, "0")}`, days, DEMO_AGILE_P[mm - 1]));
  }
  const sum = (k: keyof SavingsMonth) => Math.round(months.reduce((s, x) => s + (x[k] as number), 0) * 100) / 100;
  const total: SavingsMonth = {
    month: "all",
    days: sum("days"),
    kwh: sum("kwh"),
    actual_p: sum("actual_p"),
    flexible_p: sum("flexible_p"),
    standing_actual_p: sum("standing_actual_p"),
    standing_flexible_p: sum("standing_flexible_p"),
    saved_p: sum("saved_p"),
    skipped_slots: 0,
  };
  return {
    status: "ok",
    tariff: "AGILE-DEMO",
    flexible: "VAR-DEMO",
    since: iso(Date.UTC(startYear, 3, 4, 23)), // 00:00 on 5 April in London
    through: iso(todayStart - DAY),
    total,
    months,
  };
}

// An invented machine in the middle of a game: no real hardware was read.
function systemInfo(): SystemInfoData {
  return {
    cpu: { usage: 31, busiest_core: 88, cores: 16 },
    memory: { used_gb: 18.6, total_gb: 32, percent: 58.1 },
    gpu: {
      name: "Demo GPU",
      usage: 94,
      temp_c: 68,
      vram_used_gb: 9.4,
      vram_total_gb: 16,
      vram_percent: 58.8,
      power_w: 212,
      fan_pct: 47,
    },
    ping_ms: 14,
    top: { name: "game.exe", cpu: 22, mem_gb: 7.3 },
  };
}

function payload<T>(data: T): StatsPayload<T> {
  return { ok: true, data, fetched_at: Date.now() - MIN, next_poll_secs: 300 };
}

function postHeight(height: number): void {
  if (window.parent !== window) window.parent.postMessage({ demoHeight: height, theme: themeFlag }, "*");
}

const themeFlag = new URLSearchParams(location.search).get("theme");

/** Applies the URL flags. Called once, only in demo mode. */
export function setup(): void {
  if (themeFlag === "dark" || themeFlag === "light") document.documentElement.dataset.theme = themeFlag;
  if (window.parent === window) {
    // Opened on its own: give the page the stone ground a desktop would provide.
    document.documentElement.style.background = "var(--ground)";
    document.body.style.cssText = "width:340px;margin:48px auto;overflow:visible";
  }
}

export async function invoke<T>(cmd: string, args?: InvokeArgs): Promise<T> {
  const now = Date.now();
  const a = (args ?? {}) as Record<string, unknown>;
  const answers: Record<string, () => unknown> = {
    get_layout: () => ({ order: [], collapsed: [] }),
    get_budget: () => null,
    claude_activity: () => now - 40_000,
    get_stats: () =>
      a.providerId === "claude-usage"
        ? payload(claudeUsage(now))
        : a.providerId === "octopus-agile"
          ? payload(octopusAgile(now))
          : a.providerId === "system-info"
            ? payload(systemInfo())
            : null,
    resize_window: () => postHeight(Number(a.height)),
  };
  return (answers[cmd]?.() ?? null) as T;
}

// No events in demo mode: every card is drawn once from get_stats.
export async function listen(): Promise<() => void> {
  return () => {};
}

export async function emit(): Promise<void> {}
