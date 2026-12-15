import { $, badge, el, icon } from "./dom.js";
import { api, run } from "./api.js";
import { hourlyChart } from "./chart.js";
import { change } from "./editor.js";
import { quickRule } from "./filters.js";
import { SortableTable } from "./sort.js";
import { responsiveTable } from "./table.js";
import { ago } from "./util.js";

const PAUSES = [
  [30, "30 seconds"],
  [60, "1 minute"],
  [300, "5 minutes"],
  [1800, "30 minutes"],
  [3600, "1 hour"],
];

let lastHours = "";
let lastStats = null;
const upstreamSorter = new SortableTable(
  [(u) => u.address, null, (u) => u.avg_ms, (u) => u.answered, (u) => u.failed],
  {},
  () => renderUpstreams(lastStats),
);
let chart = null;

export async function loadQueries() {
  const [stats, status] = await Promise.all([api("GET", "/api/dns/stats"), api("GET", "/api/filtering/status")]);
  renderProtection(status);
  renderTiles(stats);
  const hoursKey = JSON.stringify(stats.hours);
  if (hoursKey !== lastHours) {
    lastHours = hoursKey;
    if (chart) chart.update(stats.hours);
    else $("#dns-chart").replaceChildren((chart = hourlyChart(stats.hours)));
  }
  renderUpstreams(stats);
  $("#top-domains").replaceChildren(topTable(stats.top_domains.map((d) => [d.name, d.count, actionButton("ban", "Block", "danger", () => quickRule("block", d.name))])));
  $("#top-blocked").replaceChildren(topTable(stats.top_blocked.map((d) => [d.name, d.count, actionButton("circle-check", "Allow", "secondary", () => quickRule("allow", d.name))])));
  $("#top-clients").replaceChildren(topTable(stats.top_clients.map((c) => [clientName(c), c.count, null])));
}

let protectionKey = "";

// Rebuilt only when the state changes, so an open pause menu survives the periodic refresh.
function renderProtection(status) {
  const now = Date.now() / 1000;
  const [kind, word, detail] = status.paused_until
    ? ["warn", "paused", `, resumes in ${ago(Math.max(0, Math.round(status.paused_until - now)))}`]
    : status.enabled
      ? ["ok", "on", " for all nodes"]
      : ["bad", "off", " for all nodes"];
  const actions = status.blocking
    ? [pauseMenu(), actionButton("power", "Turn off", "danger", () => protect({ enabled: false }))]
    : status.paused_until
      ? [actionButton("play", "Resume", "secondary", () => protect({ enabled: true })), actionButton("power", "Turn off", "danger", () => protect({ enabled: false }))]
      : [actionButton("play", "Turn on", "", () => protect({ enabled: true }))];
  const state = el("span", { class: "state" }, "Blocking ", el("strong", { class: kind }, word), detail);
  const key = `${word}:${status.blocking}`;
  if (key === protectionKey) return $("#protection .state").replaceWith(state);
  protectionKey = key;
  $("#protection").replaceChildren(state, ...actions);
}

document.addEventListener("click", (e) => {
  for (const menu of document.querySelectorAll("details.dropdown[open]")) if (!menu.contains(e.target)) menu.open = false;
});

function pauseMenu() {
  return el(
    "details",
    { class: "dropdown" },
    el("summary", { class: "button secondary" }, icon("pause"), "Pause", icon("chevron-down")),
    el("div", { class: "dropdown-menu" }, ...PAUSES.map(([secs, label]) => actionButton(null, label, "", () => protect({ enabled: false, pause_secs: secs })))),
  );
}

async function protect(body) {
  await change("POST", "/api/filtering/protection", body);
}

function tile(iconName, label, value, detail) {
  return el("div", { class: "tile" }, el("span", { class: "label" }, icon(iconName), label), el("span", { class: "value" }, value), el("small", {}, detail ?? ""));
}

function percent(part, total) {
  return total ? `${((part / total) * 100).toFixed(1)} %` : "–";
}

function renderTiles({ counts, avg_upstream_ms }) {
  $("#dns-tiles").replaceChildren(
    tile("activity", "Queries", counts.total.toLocaleString(), "last 24 hours"),
    tile("shield-x", "Blocked", counts.blocked.toLocaleString(), percent(counts.blocked, counts.total)),
    tile("replace", "Rewritten", counts.rewritten.toLocaleString(), percent(counts.rewritten, counts.total)),
    tile("house", "Local names", counts.local.toLocaleString(), "answered from DHCP"),
    tile("gauge", "Upstream latency", avg_upstream_ms == null ? "–" : `${avg_upstream_ms.toFixed(1)} ms`, `${percent(counts.cached, counts.cached + counts.forwarded)} from cache`),
    tile("triangle-alert", "Failed", counts.failed.toLocaleString(), `${counts.refused.toLocaleString()} refused`),
  );
}

function size(bytes) {
  return bytes < 1048576 ? `${Math.ceil(bytes / 1024)} KiB` : `${(bytes / 1048576).toFixed(1)} MiB`;
}

function renderUpstreams(stats) {
  lastStats = stats;
  const { upstreams, cache } = stats;
  $("#cache-status").textContent = cache.capacity_bytes
    ? `Cache: ${cache.entries.toLocaleString()} answers, ${size(cache.used_bytes)} of ${size(cache.capacity_bytes)}, ${percent(cache.hits, cache.hits + cache.misses)} hits`
    : "Cache disabled";
  const address = (u) => [el("span", { class: "mono" }, u.address), u.domain ? el("span", { class: "muted" }, ` for ${u.domain}`) : null];
  const tag = (u) => (u.preferred ? badge("preferred", "ok") : u.healthy ? null : badge("failing", "bad"));
  const latency = (u) => (u.avg_ms == null ? "–" : `${u.avg_ms.toFixed(1)} ms`);
  responsiveTable($("#upstreams"), {
    headers: ["Upstream", "", "Avg latency", "Answered", "Failed"],
    items: upstreams,
    row: (u) => [address(u), tag(u), latency(u), u.answered.toLocaleString(), u.failed.toLocaleString()],
    card: (u) => [address(u), tag(u), `${latency(u)} · ${u.answered.toLocaleString()} answered · ${u.failed.toLocaleString()} failed`],
    empty: "No upstreams configured; names outside the local zones are refused.",
    sorter: upstreamSorter,
  });
}

// Clients whose IP is shown instead of their name; kept across refreshes.
const revealed = new Set();

function clientName(client) {
  const { ip, name } = client;
  if (!name) return ip;
  const shown = revealed.has(ip);
  const onclick = (e) => {
    if (!revealed.delete(ip)) revealed.add(ip);
    e.currentTarget.replaceWith(clientName(client));
  };
  return el("button", { type: "button", class: "reveal", title: shown ? name : ip, onclick }, shown ? ip : name);
}

function topTable(rows) {
  if (!rows.length) return el("p", { class: "hint empty" }, "Nothing yet.");
  const max = Math.max(...rows.map(([, count]) => count));
  return el(
    "table",
    { class: "top" },
    el(
      "tbody",
      {},
      ...rows.map(([name, count, action]) =>
        el(
          "tr",
          {},
          el("td", { class: "name" }, el("span", {}, name), shareBar(count / max)),
          el("td", { class: "num" }, count.toLocaleString()),
          el("td", {}, action),
        ),
      ),
    ),
  );
}

function actionButton(iconName, label, kind, action) {
  const onclick = () => run(async () => {
    await action();
    await loadQueries();
  });
  return el("button", { type: "button", class: kind, onclick }, iconName ? icon(iconName) : null, label);
}

// Set through the CSSOM: the Content-Security-Policy blocks style attributes.
function shareBar(fraction) {
  const bar = el("i", { class: "share" });
  bar.style.width = `${fraction * 100}%`;
  return bar;
}
