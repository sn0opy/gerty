import { $, el, icon } from "./dom.js";
import { api } from "./api.js";
import { renderNtp } from "./ntp.js";
import { ago } from "./util.js";

export async function loadStatus() {
  const status = await api("GET", "/api/status");
  $("#node").textContent = `${status.node} · ${status.role}`;
  $("#badges").replaceChildren(
    el("span", {}, `config r${status.config.revision}`),
    el("span", {}, `${status.leases_active} active leases`),
  );
  const self = sideItem(status.serving ? "ok" : "warn", status.node, status.serving ? "serving DHCP" : "standing by");
  $("#peers").replaceChildren(self, ...status.peers.map(peerItem));
  renderNtp(status.ntp, status.ntp_sources);
  renderAlerts(status);
  return status;
}

const RESTART_LABELS = {
  discovery: "discovery",
  web_listen: "web UI address",
  tls: "TLS certificate",
};

function renderAlerts(status) {
  const alerts = status.problems.map((p) => alert("bad", "triangle-alert", `${p.source}: ${p.message}`));
  if (status.restart_pending.length) {
    const pending = status.restart_pending.map((name) => RESTART_LABELS[name] ?? name).join(", ");
    alerts.push(alert("", "rotate-ccw", `Saved but not in use yet: ${pending}. Restart gerty on ${status.node} to apply.`));
  }
  $("#alerts").replaceChildren(...alerts);
  $("#alerts").hidden = alerts.length === 0;
}

function alert(kind, iconName, text) {
  return el("p", { class: `notice ${kind}`, role: "alert" }, icon(iconName), el("span", {}, text));
}

function peerItem(peer) {
  const [state, label] = !peer.reachable ? ["bad", "unreachable"] : peer.in_sync ? ["ok", "in sync"] : ["warn", "syncing"];
  const detail = [peer.url, peer.role, peer.serving ? "serving" : null, peer.last_seen_secs != null ? `seen ${ago(peer.last_seen_secs)} ago` : null, peer.last_error]
    .filter(Boolean)
    .join(" · ");
  return sideItem(state, peer.name || peer.url, label, detail);
}

function sideItem(state, name, label, title) {
  return el("span", { title }, el("i", { class: `dot ${state}` }), el("span", {}, `${name} · ${label}`));
}
