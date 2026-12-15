import { $, el } from "./dom.js";
import { ipToInt } from "./util.js";
import { api, run } from "./api.js";
import { Form, button, field } from "./form.js";
import { change } from "./editor.js";
import { SortableTable } from "./sort.js";
import * as valid from "./validate.js";

let reservations = [];

const table = new SortableTable(
  [(r) => ipToInt(r.ip), (r) => r.mac, (r) => r.hostname, (r) => r.comment, null],
  { column: 0 },
  () => renderReservations(),
).attach($("#res-rows").closest("table"));

export async function loadReservations() {
  reservations = await api("GET", "/api/reservations");
  renderReservations();
}

function renderReservations() {
  const rows = table
    .sort(reservations)
    .map((r) =>
      el(
        "tr",
        {},
        el("td", { class: "mono" }, r.ip),
        el("td", { class: "mono" }, r.mac),
        el("td", {}, r.hostname || ""),
        el("td", { class: "wrap" }, r.comment || ""),
        el(
          "td",
          {},
          button("pencil", "Edit", { class: "secondary", onclick: () => renderEditor(r) }),
          button("trash-2", "Delete", { class: "danger", onclick: () => remove(r) }),
        ),
      ),
    );
  $("#res-rows").replaceChildren(...rows);
  $("#res-empty").hidden = rows.length > 0;
}

export function renderEditor(reservation) {
  const editing = Boolean(reservation);
  const draft = { mac: reservation?.mac ?? "", ip: reservation?.ip ?? "", hostname: reservation?.hostname ?? "", comment: reservation?.comment ?? "" };
  const form = new Form();
  const node = el(
    "form",
    { class: "row-form" },
    field("MAC address", form.text({ value: draft.mac, required: true, readonly: editing, validate: valid.isMac, placeholder: "aa:bb:cc:dd:ee:ff", set: (v) => (draft.mac = v) })),
    field("IP address", form.text({ value: draft.ip, required: true, validate: valid.isIpv4, placeholder: "192.168.1.10", set: (v) => (draft.ip = v) })),
    field("Hostname", form.text({ value: draft.hostname, validate: valid.isHostname, placeholder: "optional", set: (v) => (draft.hostname = v) })),
    field("Comment", form.text({ value: draft.comment, maxlength: 200, prose: true, placeholder: "optional, e.g. Anna's laptop", set: (v) => (draft.comment = v) })),
    el(
      "div",
      { class: "actions" },
      editing ? button("check", "Update", { type: "submit" }) : button("plus", "Add reservation", { type: "submit" }),
      editing ? button("x", "Cancel", { class: "secondary", onclick: () => renderEditor() }) : null,
    ),
  );
  node.addEventListener("submit", (e) => {
    e.preventDefault();
    run(async () => {
      form.assertValid();
      const body = { mac: draft.mac, ip: draft.ip };
      if (draft.hostname) body.hostname = draft.hostname.toLowerCase();
      if (draft.comment) body.comment = draft.comment;
      await change("PUT", "/api/reservations", body);
      renderEditor();
      await loadReservations();
    }, editing ? "Reservation updated" : "Reservation added");
  });
  $("#res-editor").replaceChildren(node);
  if (editing) node.querySelectorAll("input")[1].focus();
}

function remove(r) {
  if (!confirm(`Delete reservation ${r.ip} → ${r.mac}?`)) return;
  run(async () => {
    await change("DELETE", `/api/reservations/${encodeURIComponent(r.mac)}`);
    await loadReservations();
  }, "Reservation deleted");
}
