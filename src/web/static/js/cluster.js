import { $, badge, el } from "./dom.js";
import { api, run, toast } from "./api.js";
import { button } from "./form.js";
import { envPeers, loadNode, pinned } from "./node.js";
import { SortableTable } from "./sort.js";
import { loadStatus } from "./status.js";
import { responsiveTable } from "./table.js";
import { ago } from "./util.js";
import { isHttpsUrl } from "./validate.js";

let last = null;
const sorter = new SortableTable(
  [(n) => n.name || n.url, null, (n) => n.role, (n) => (n.serving ? 0 : 1), (n) => (n.self ? null : n.last_seen_secs ?? Infinity), null],
  {},
  () => renderNodes(last),
);

export async function loadCluster() {
  const [status] = await Promise.all([loadStatus(), loadNode()]);
  renderNodes(status);
}

export function renderNodes(status) {
  last = status;
  const self = { self: true, name: status.node, role: status.role, serving: status.serving };
  responsiveTable($("#cluster-nodes"), {
    headers: ["Node", "", "Role", "DHCP", "Last seen", ""],
    items: [self, ...status.peers],
    row: (n) => [name(n), state(n), n.role ?? "–", dhcp(n), lastSeen(n), actions(n)],
    card: (n) => [[name(n), actions(n)], state(n), [n.role, dhcp(n), n.self ? null : `seen ${lastSeen(n)}`].filter(Boolean).join(" · ")],
    empty: "",
    sorter,
  });
}

function name(n) {
  const parts = [el("strong", {}, n.name || n.url)];
  if (!n.self) parts.push(el("div", { class: "hint" }, n.name ? `${n.url} · ${source(n)}` : source(n)));
  if (n.last_error && !n.reachable) parts.push(el("div", { class: "hint bad" }, n.last_error));
  const clock = clockOffset(n);
  if (clock) parts.push(el("div", { class: "hint" }, clock));
  return parts;
}

function clockOffset(n) {
  const secs = Math.round(Math.abs(n.clock_offset_ms ?? 0) / 1000);
  if (secs === 0) return null;
  return `clock ${ago(secs)} ${n.clock_offset_ms > 0 ? "ahead" : "behind"}`;
}

function source(n) {
  if (!n.configured) return "discovered";
  return envPeers().includes(n.url) ? "from GERTY_PEERS" : "configured";
}

function state(n) {
  if (n.self) return badge("this node");
  if (!n.reachable) return badge("unreachable", "bad");
  return n.in_sync ? badge("in sync", "ok") : badge("syncing", "warn");
}

function dhcp(n) {
  return n.serving ? "serving" : "standing by";
}

function lastSeen(n) {
  if (n.self) return "–";
  return n.last_seen_secs == null ? "never" : `${ago(n.last_seen_secs)} ago`;
}

function actions(n) {
  if (n.self) return [];
  // Peer URLs come from other nodes: only ever link https ones.
  const open = isHttpsUrl(n.url) ? el("a", { class: "button secondary", href: `${n.url}/`, target: "_blank", rel: "noopener" }, "Open") : null;
  if (n.configured) return [el("div", { class: "actions" }, open)];
  const pin = button("bookmark-plus", "Pin", {
    class: "secondary",
    title: "Keep this peer in the config",
    onclick: () => run(async () => {
      pinned(n.url, await api("POST", "/api/node/pin", { url: n.url }));
      toast(`${n.name || n.url} is now a configured peer`);
    }),
  });
  return [el("div", { class: "actions" }, pin, open)];
}
