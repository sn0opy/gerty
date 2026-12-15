import { $, el } from "./dom.js";
import { api, run } from "./api.js";
import { change } from "./editor.js";
import { button } from "./form.js";
import { SortableTable } from "./sort.js";
import { ago, ipToInt } from "./util.js";

let snapshot = { now: 0, leases: [] };
let request = 0;

// Toggling "show expired" can overlap a periodic reload; only the latest answer counts.
export async function loadLeases() {
  const id = ++request;
  const leases = await api("GET", $("#lease-all").checked ? "/api/leases?all=true" : "/api/leases");
  if (id !== request) return;
  snapshot = leases;
  renderLeases();
}

function stateOf(lease) {
  if (isActive(lease)) return "active";
  return lease.state === "active" ? "expired" : lease.state;
}

const table = new SortableTable(
  [(l) => ipToInt(l.ip), (l) => l.mac, (l) => l.hostname, stateOf, (l) => l.expires_at, null],
  { column: 0 },
  () => renderLeases(),
).attach($("#lease-rows").closest("table"));

function isActive(lease) {
  return lease.state === "active" && lease.expires_at > snapshot.now;
}

function matches(lease, filter) {
  return !filter || [lease.ip, lease.mac, lease.hostname || ""].some((v) => v.toLowerCase().includes(filter));
}

export function renderLeases() {
  const filter = $("#lease-filter").value.trim().toLowerCase();
  const rows = table
    .sort(snapshot.leases.filter((l) => matches(l, filter)))
    .map((l) => {
      const active = isActive(l);
      const remaining = l.expires_at - snapshot.now;
      return el(
        "tr",
        { class: active ? "" : "inactive" },
        el("td", { class: "mono" }, l.ip),
        el("td", { class: "mono" }, l.mac),
        el("td", {}, l.hostname || ""),
        el("td", {}, stateOf(l)),
        el("td", {}, remaining > 0 ? `in ${ago(remaining)}` : `${ago(-remaining)} ago`),
        el(
          "td",
          {},
          button("bookmark-plus", "Reserve", { class: "secondary", onclick: () => reserve(l) }),
          active ? button("unlink", "Release", { class: "danger", onclick: () => release(l) }) : null,
        ),
      );
    });
  $("#lease-rows").replaceChildren(...rows);
  $("#lease-empty").hidden = rows.length > 0;
}

function reserve(lease) {
  run(async () => {
    await change("POST", `/api/leases/${lease.ip}/reserve`);
  }, `Reserved ${lease.ip} for ${lease.mac}`);
}

function release(lease) {
  if (!confirm(`Release ${lease.ip} (${lease.hostname || lease.mac})?`)) return;
  run(async () => {
    await api("DELETE", `/api/leases/${lease.ip}`);
    await loadLeases();
  }, `Released ${lease.ip}`);
}
