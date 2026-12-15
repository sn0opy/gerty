import { $, el } from "./dom.js";
import { api, run, toast } from "./api.js";
import { Editor, change } from "./editor.js";
import { button, field, grid, panel, rowsPanel } from "./form.js";
import { SortableTable } from "./sort.js";
import { ago } from "./util.js";
import * as valid from "./validate.js";

const statusCells = new Map();
let listStatus = new Map();

export const filters = new Editor($("#tab-filters"), "/api/filtering", (model, form) => [
  listsPanel(model, form),
  panel("list-filter", "Custom rules", [], grid(
    field("Allowlist", form.list({ values: model.allowlist, validate: valid.isPattern, placeholder: "example.com", set: (v) => (model.allowlist = v) }), "Never blocked, even if a list or the blocklist says so."),
    field("Blocklist", form.list({ values: model.blocklist, validate: valid.isPattern, placeholder: "ads.example.com", set: (v) => (model.blocklist = v) }), "Always blocked. A name covers its subdomains, *.name only the subdomains."),
  )),
  rewritesPanel(model, form),
  panel("sliders-horizontal", "Behaviour", [], grid(
    field("Blocked queries are answered with", form.select({ value: model.blocking_mode, options: [["null_ip", "0.0.0.0 / ::"], ["nx_domain", "NXDOMAIN"]], set: (v) => (model.blocking_mode = v) })),
    field("Blocked answers are cached for", form.number({ value: model.blocked_ttl, min: 0, max: 86400, suffix: "seconds", set: (v) => (model.blocked_ttl = v) }), "Short values let clients see unblocked names sooner."),
    field("Update lists every", form.number({ value: model.update_hours, min: 1, max: 720, suffix: "hours", set: (v) => (model.update_hours = v) })),
  )),
]);

function listsPanel(model, form) {
  const rows = el("tbody");
  const empty = el("p", { class: "hint empty" }, "No lists yet. Add one below.");
  const status = (list, key) => (list.enabled ? listStatus.get(list.url)?.[key] : null);
  const sorter = new SortableTable([null, (l) => l.name, (l) => l.url, (l) => status(l, "rules"), (l) => status(l, "updated_at"), null], {}, () => render());
  const render = () => {
    statusCells.clear();
    rows.replaceChildren(...sorter.sort(model.lists).map((list) => listRow(model, form, list, render)));
    empty.hidden = model.lists.length > 0;
    updateStatusCells();
  };

  const name = el("input", { type: "text", placeholder: "Name" });
  const url = el("input", { type: "text", placeholder: "https://example.com/list.txt", spellcheck: "false" });
  const add = () => {
    const [listName, listUrl] = [name.value.trim(), url.value.trim()];
    const urlProblem = !valid.isHttpsUrl(listUrl)
      ? "Lists are only downloaded over https://."
      : model.lists.some((l) => l.url === listUrl)
        ? "This list is already added."
        : null;
    url.classList.toggle("invalid", Boolean(urlProblem));
    name.classList.toggle("invalid", !listName);
    if (urlProblem || !listName) return toast(urlProblem ?? "Give the list a name.", true);
    model.lists.push({ name: listName, url: listUrl, enabled: true });
    name.value = url.value = "";
    render();
    form.onChange();
  };
  const addRow = el(
    "div",
    { class: "row-form" },
    field("Name", name),
    field("URL", url),
    el("div", { class: "actions" }, button("plus", "Add list", { class: "secondary", onclick: add })),
  );
  const update = button("refresh-cw", "Update now", { class: "secondary", onclick: () => run(refreshLists, "Updating lists on this node") });

  const table = el("table", {}, el("thead", {}, el("tr", {}, ...["", "Name", "URL", "Rules", "Updated", ""].map((h) => el("th", {}, h)))), rows);
  sorter.attach(table);
  render();
  return panel(
    "list",
    "Block lists",
    [update],
    table,
    empty,
    addRow,
  );
}

function listRow(model, form, list, render) {
  const rules = el("td", { class: "num" });
  const updated = el("td");
  if (list.enabled) statusCells.set(list.url, { rules, updated });
  else updated.append(el("span", { class: "muted" }, "disabled"));
  const toggle = (enabled) => {
    list.enabled = enabled;
    render();
  };
  const remove = () => {
    model.lists.splice(model.lists.indexOf(list), 1);
    render();
    form.onChange();
  };
  return el(
    "tr",
    { class: list.enabled ? "" : "inactive" },
    el("td", {}, form.checkbox({ value: list.enabled, title: "Enabled", set: toggle })),
    el("td", {}, list.name),
    el("td", { class: "url", title: list.url }, list.url),
    rules,
    updated,
    el("td", {}, button("trash-2", "Remove", { class: "danger", onclick: remove })),
  );
}

function updateStatusCells() {
  const since = (secs) => `${ago(Math.max(0, Math.round(Date.now() / 1000 - secs)))} ago`;
  for (const [url, { rules, updated }] of statusCells) {
    const status = listStatus.get(url);
    rules.replaceChildren(
      status ? status.rules.toLocaleString() : "–",
      status?.unsupported
        ? el("span", {
            class: "muted",
            title: "Lines with regexes, wildcards, modifiers or cosmetic rules are skipped",
          }, ` · ${status.unsupported.toLocaleString()} skipped`)
        : "",
    );
    updated.replaceChildren(
      !status
        ? el("span", { class: "muted" }, "after saving")
        : status.error
          ? el("span", { class: "warn", title: status.error }, status.updated_at ? `${since(status.updated_at)} · update failed` : "download failed")
          : status.updated_at
            ? since(status.updated_at)
            : "pending",
    );
  }
}

export async function loadListStatus() {
  const status = await api("GET", "/api/filtering/status");
  listStatus = new Map(status.lists.map((s) => [s.url, s]));
  updateStatusCells();
  return status;
}

async function refreshLists() {
  await api("POST", "/api/filtering/refresh");
  setTimeout(() => run(loadListStatus), 3000);
}

function rewritesPanel(model, form) {
  return rowsPanel(form, {
    icon: "replace",
    title: "DNS rewrites",
    addLabel: "Add rewrite",
    hint: "Answer a name with an IP address or a CNAME target. *.name matches every subdomain; an exact name wins over a wildcard.",
    headers: ["Domain", "Answer"],
    sortKeys: [(r) => r.domain, (r) => r.answer],
    empty: "No rewrites. Use them for split-horizon names or to pin a host to an address.",
    items: model.rewrites,
    create: () => ({ domain: "", answer: "" }),
    cells: (rewrite) => [
      form.text({ value: rewrite.domain, required: true, validate: valid.isPattern, placeholder: "*.home.example.com", set: (v) => (rewrite.domain = v) }),
      form.text({ value: rewrite.answer, required: true, validate: valid.isRewriteAnswer, placeholder: "192.168.1.10 or host.example.com", set: (v) => (rewrite.answer = v) }),
    ],
  });
}

export async function quickRule(kind, name) {
  const current = await api("GET", "/api/filtering");
  const [add, drop] = kind === "allow" ? [current.allowlist, current.blocklist] : [current.blocklist, current.allowlist];
  if (!add.includes(name)) add.push(name);
  const index = drop.indexOf(name);
  if (index >= 0) drop.splice(index, 1);
  await change("PUT", "/api/filtering", current, filters);
  toast(`${name} ${kind === "allow" ? "allowed" : "blocked"} on all nodes`);
}

function renderCheck(result) {
  const source = (s) => (s.kind === "list" ? `list ${s.url}` : `your ${s.kind}`);
  switch (result.result) {
    case "rewritten":
      return el("span", {}, el("strong", {}, "Rewritten"), ` to ${result.answers.join(", ")}`);
    case "blocked":
      return el("span", { class: "warn" }, el("strong", {}, "Blocked"), ` by ${source(result.source)}${result.active ? "" : " (blocking is paused)"}`);
    case "allowed":
      return el("span", { class: "ok" }, el("strong", {}, "Allowed"), ` by ${source(result.source)}`);
    default:
      return el("span", {}, el("strong", {}, "Not filtered"), "; forwarded to the upstreams");
  }
}

$("#check-form").addEventListener("submit", (e) => {
  e.preventDefault();
  const name = $("#check-name").value.trim();
  if (!name) return;
  run(async () => {
    const result = await api("GET", `/api/dns/check?name=${encodeURIComponent(name)}`);
    $("#check-result").replaceChildren(renderCheck(result));
  });
});
