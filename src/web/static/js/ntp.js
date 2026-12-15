import { $, badge, el } from "./dom.js";
import { SortableTable } from "./sort.js";
import { responsiveTable } from "./table.js";
import { ago } from "./util.js";

const STATES = {
  in_use: ["in use", "ok"],
  agrees: ["agrees", ""],
  disagrees: ["disagrees", "warn"],
  candidate: ["no majority", "warn"],
  pending: ["waiting", ""],
  unreachable: ["unreachable", "bad"],
  rate_limited: ["rate limited", "warn"],
  refused: ["refused", "bad"],
};

let lastSources = [];
const sorter = new SortableTable(
  [(s) => s.address ?? s.name, null, (s) => s.stratum, (s) => (s.offset_ms == null ? null : Math.abs(s.offset_ms)), (s) => s.delay_ms, (s) => s.poll_secs, (s) => (s.polled ? s.answered / s.polled : null), (s) => s.last_reply_secs],
  {},
  () => renderSources(lastSources),
);

export function renderNtp(ntp, sources) {
  renderSummary(ntp, sources);
  renderSources(sources);
}

function renderSummary(ntp, sources) {
  const rows = ntp
    ? [
        ["Status", "synchronised"],
        ["Upstream", ntp.source],
        ["Upstream stratum", ntp.stratum],
        ["Served stratum", ntp.stratum + 1],
        ["Offset", ms(ntp.offset_ms)],
        ["Delay", ms(ntp.delay_ms)],
        ["Root delay", ms(ntp.root_delay * 1000)],
        ["Root dispersion", ms(ntp.root_dispersion * 1000)],
      ]
    : [["Status", sources.some((s) => s.state === "candidate") ? "the sources disagree; clients are told to ignore this server" : "not synchronised yet; clients are told to ignore this server"]];
  $("#ntp").replaceChildren(...rows.flatMap(([k, v]) => [el("dt", {}, k), el("dd", {}, String(v))]));
}

function renderSources(sources) {
  lastSources = sources;
  const optional = (value, format) => (value == null ? "–" : format(value));
  responsiveTable($("#ntp-sources"), {
    headers: ["Server", "", "Stratum", "Offset", "Delay", "Polls every", "Answered", "Last reply"],
    items: sources,
    row: (s) => [name(s), tag(s), s.stratum ?? "–", optional(s.offset_ms, ms), optional(s.delay_ms, ms), optional(s.poll_secs, interval), answered(s), lastReply(s)],
    card: (s) => [
      name(s),
      tag(s),
      [s.offset_ms == null ? null : `offset ${ms(s.offset_ms)}`, s.poll_secs == null ? null : `every ${interval(s.poll_secs)}`, `${answered(s)} answered`, `last reply ${lastReply(s)}`].filter(Boolean).join(" · "),
    ],
    empty: "No servers or pools configured.",
    sorter,
  });
}

function name(s) {
  const label = [el("span", { class: "mono" }, s.address ?? s.name)];
  if (s.address && s.pool) label.push(el("span", { class: "muted" }, ` from ${s.name}`));
  else if (s.address && s.address !== s.name && !s.address.startsWith(`${s.name}:`)) label.push(el("span", { class: "muted" }, ` ${s.name}`));
  if (s.error && s.state !== "in_use" && s.state !== "agrees") label.push(el("div", { class: "hint" }, s.error));
  return label;
}

function tag(s) {
  const [text, kind] = STATES[s.state] ?? [s.state, ""];
  return badge(text, kind);
}

function answered(s) {
  return s.polled ? `${s.answered}/${s.polled}` : "–";
}

function lastReply(s) {
  return s.last_reply_secs == null ? "never" : `${ago(s.last_reply_secs)} ago`;
}

function ms(value) {
  return `${value.toFixed(3)} ms`;
}

function interval(secs) {
  if (secs < 60) return `${secs} s`;
  if (secs < 3600) return `${Math.round(secs / 60)} min`;
  return `${Math.round(secs / 360) / 10} h`;
}
