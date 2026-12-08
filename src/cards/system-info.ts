// The System box: is this machine keeping up with a game, a training run or a
// build? Draws what src-tauri/src/providers/system_info.rs reads every 3 s.

import { barColor, escapeHtml, type StatsPayload } from "./claude-usage";
import { tipHtml } from "../tooltip";

export interface SystemInfoData {
  cpu: { usage: number; busiest_core: number; cores: number };
  memory: { used_gb: number; total_gb: number; percent: number };
  gpu: {
    name: string;
    usage: number | null;
    temp_c: number | null;
    vram_used_gb: number | null;
    vram_total_gb: number | null;
    vram_percent: number | null;
    power_w: number | null;
    fan_pct: number | null;
  } | null;
  ping_ms: number | null;
  top: { name: string; cpu: number; mem_gb: number } | null;
}

/** From here the GPU is close to where it slows itself down to cool off. */
export const GPU_HOT_C = 80;
/** A round trip this long is felt in an online game. */
const PING_SLOW_MS = 100;

const BUSY = "var(--data-sky)";

// Numbers are set in the mono face here, not by num.ts: a program name such as
// "python3.exe" has digits that must stay in the text face.
const num = (s: string) => `<span class="num">${s}</span>`;
const pct = (x: number) => num(`${Math.round(x)}%`);
const gb = (x: number) => x.toFixed(1);

function row(name: string, value: string, fill: number, color: string, tip: string): string {
  const width = Math.max(0, Math.min(100, fill));
  return `
    <div class="usage-row" data-tip="${escapeHtml(tip)}">
      <div class="usage-labels">
        <span class="usage-name">${name}</span>
        <span class="usage-remaining">${value}</span>
      </div>
      <div class="usage-bar"><div class="usage-fill" style="width:${width}%;--fill:${color}"></div></div>
    </div>`;
}

function line(label: string, value: string, tip: string): string {
  return `
    <div class="kv-line" data-tip="${escapeHtml(tip)}">
      <span class="kv-label">${label}</span>
      <span class="kv-value">${value}</span>
    </div>`;
}

function gpuRows(g: NonNullable<SystemInfoData["gpu"]>): string {
  let html = "";
  if (g.usage !== null) {
    const hot = g.temp_c !== null && g.temp_c >= GPU_HOT_C;
    const temp =
      g.temp_c === null ? "" : ` · <b class="${hot ? "sys-warn" : ""}">${num(`${g.temp_c}°C`)}${hot ? " hot" : ""}</b>`;
    html += row(
      "GPU",
      `<b>${pct(g.usage)}</b>${temp}`,
      g.usage,
      hot ? "var(--data-rust)" : BUSY,
      tipHtml(escapeHtml(g.name), [
        ["Counts", "How busy the graphics card was over the last second, and its core temperature."],
        ["Hot", `From ${GPU_HOT_C}°C the card is close to slowing itself down to cool off.`],
      ]),
    );
  }
  if (g.vram_used_gb !== null && g.vram_total_gb !== null && g.vram_percent !== null) {
    html += row(
      "VRAM",
      `<b>${num(gb(g.vram_used_gb))}</b> / ${num(gb(g.vram_total_gb))} GB`,
      g.vram_percent,
      barColor(g.vram_percent),
      tipHtml("Graphics memory", [
        ["Counts", "Memory on the graphics card in use by all programs."],
        ["When full", "A game stutters; a training run stops with an out-of-memory error."],
      ]),
    );
  }
  return html;
}

function gpuLine(g: NonNullable<SystemInfoData["gpu"]>): string {
  const parts = [
    g.power_w !== null ? `${num(String(g.power_w))} W` : "",
    g.fan_pct !== null ? `fan ${pct(g.fan_pct)}` : "",
  ].filter(Boolean);
  if (!parts.length) return "";
  return line(
    "GPU power",
    parts.join(" · "),
    tipHtml("GPU power and fan", [
      ["Counts", "Power the graphics card draws now, and its fan speed as a share of full speed."],
    ]),
  );
}

function build(d: SystemInfoData): string {
  const cpu = row(
    "CPU",
    `<b>${pct(d.cpu.usage)}</b> · busiest core ${pct(d.cpu.busiest_core)}`,
    d.cpu.usage,
    BUSY,
    tipHtml("Processor", [
      ["Counts", `Average use of all ${d.cpu.cores} logical cores over the last 3 seconds.`],
      ["Busiest core", "One core near 100% can hold a game back while the average stays low."],
      ["Temperature", "Not shown: Windows gives it only to programs with a kernel driver."],
    ]),
  );
  const ram = row(
    "RAM",
    `<b>${num(gb(d.memory.used_gb))}</b> / ${num(gb(d.memory.total_gb))} GB`,
    d.memory.percent,
    barColor(d.memory.percent),
    tipHtml("Memory", [
      ["Counts", "Memory in use by all programs."],
      ["When full", "Windows moves memory to disk and everything slows down."],
    ]),
  );
  const slow = d.ping_ms !== null && d.ping_ms >= PING_SLOW_MS;
  const ping = line(
    "Ping",
    d.ping_ms === null
      ? `<b class="sys-warn">timed out</b>`
      : `<b class="${slow ? "sys-warn" : ""}">${num(String(d.ping_ms))}</b> ms`,
    tipHtml("Network round trip", [
      ["Counts", "Time to open a connection to 1.1.1.1 (Cloudflare) and hear back, every 3 seconds."],
      ["Timed out", "No answer within 1 second."],
    ]),
  );
  const top = d.top
    ? line(
        `Busiest · ${escapeHtml(d.top.name)}`,
        `${pct(d.top.cpu)} · ${num(gb(d.top.mem_gb))} GB`,
        tipHtml("Busiest program", [
          ["Counts", "The program that used the most CPU over the last 30 seconds, all its processes together, and its memory."],
        ]),
      )
    : "";

  return `
    ${d.gpu ? gpuRows(d.gpu) : ""}
    ${cpu}
    ${ram}
    <div class="sys-lines">
      ${d.gpu ? gpuLine(d.gpu) : ""}
      ${ping}
      ${top}
    </div>`;
}

const shown = new WeakMap<HTMLElement, string>();

export function renderSystemInfo(container: HTMLElement, payload: StatsPayload<SystemInfoData>): void {
  if (!payload.ok || !payload.data) {
    if (!shown.has(container)) {
      container.innerHTML = `<div class="card-error">${escapeHtml(payload.error?.message ?? "Unknown error")}</div>`;
    }
    return;
  }
  const html = build(payload.data);
  // Drawn every 3 s: leave the DOM alone when no number moved.
  if (shown.get(container) === html) return;
  shown.set(container, html);
  container.innerHTML = html;
}

/** The title-row badge: GPU temperature, readable while the box is collapsed. */
export function systemMeta(d: SystemInfoData | undefined): string {
  return d?.gpu?.temp_c != null ? `${d.gpu.temp_c}°C` : "";
}
