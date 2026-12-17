import { el } from "./dom.js";
import { api } from "./api.js";
import * as valid from "./validate.js";

const MODES = [
  ["answering", "Answering node"],
  ["cluster", "Cluster"],
  ["custom", "Custom"],
];

const SERVICES = {
  dns: { name: "DNS", port: 53 },
  ntp: { name: "NTP", port: 123 },
};

const REASONS = {
  offered: () => "offered",
  off: ({ name }) => `${name} off`,
  unreachable: () => "unreachable",
  ipv6: () => "IPv6, not in DHCPv4",
  other_subnet: () => "other subnet",
  other_port: ({ port }) => `not on :${port}`,
  duplicate: () => "offered already",
  over_limit: () => "too many",
};

export class ServersPreview {
  constructor(subnet) {
    this.subnet = subnet;
    this.data = null;
    this.views = [];
    this.loads = 0;
  }

  async load() {
    const load = ++this.loads;
    const { cidr } = this.subnet;
    const data = valid.isNetwork(cidr) ? await api("GET", `/api/dhcp/servers?cidr=${encodeURIComponent(cidr)}`) : null;
    if (load !== this.loads) return;
    this.data = data;
    for (const view of this.views) view();
  }
}

// `subnet[key]` is "cluster", a list of addresses, or empty for the answering node.
export function serversField(form, subnet, key, service, preview) {
  const spec = SERVICES[service];
  const value = subnet[key];
  let mode = value === "cluster" ? "cluster" : value.length ? "custom" : "answering";
  let custom = Array.isArray(value) ? value : [];

  const list = form.list({
    values: custom,
    validate: valid.isIpv4,
    placeholder: "192.168.1.1",
    set: (v) => {
      custom = v;
      subnet[key] = v;
    },
  });
  form.register(list.querySelector("input"), () => {
    if (custom.length === 0) list.classList.add("invalid");
    return custom.length > 0;
  });
  const select = form.select({
    value: mode,
    options: MODES,
    set: (v) => {
      mode = v;
      subnet[key] = { cluster: "cluster", custom, answering: [] }[v];
      draw();
    },
  });
  select.classList.add("mode");
  select.setAttribute("aria-label", `How clients get ${spec.name} servers`);

  const control = el("div", { class: "field-control" });
  const hint = el("small");
  const node = el("div", { class: "field" }, el("div", { class: "field-head" }, el("span", { class: "label" }, `${spec.name} servers`), select), control, hint);

  // Redrawing moves focus away from the inputs, so only what changed is redrawn.
  let shown = null;
  const draw = () => {
    const data = mode === "custom" ? null : preview.data;
    const key = JSON.stringify([mode, data?.answering, data?.[service], valid.isNetwork(subnet.cidr)]);
    if (key === shown) return;
    shown = key;
    const open = control.querySelector("details")?.open ?? false;
    const [box, text, fallback = false] = view(mode, list, preview, service);
    control.replaceChildren(box);
    box.querySelector("details")?.toggleAttribute("open", open);
    hint.textContent = text;
    hint.classList.toggle("warn", fallback);
    node.classList.toggle("fallback", fallback);
  };
  preview.views.push(draw);
  draw();
  return node;
}

function view(mode, list, preview, service) {
  const spec = SERVICES[service];
  const { data } = preview;
  if (mode === "custom") return [list, "Offered in this order."];
  if (mode === "answering") return [derived(answering(data, service)), "Whichever node answers offers itself."];
  if (!data) return [derived([valid.isNetwork(preview.subnet.cidr) ? "Loading…" : "Needs a valid network."]), ""];
  const { cluster } = data[service];
  const offered = cluster.filter((c) => c.verdict === "offered");
  const details = reasons(cluster, spec, offered.length);
  if (offered.length === 0) {
    return [derived(answering(data, service), details), "No node qualifies; the answering node is used.", true];
  }
  const chips = offered.map((c) => el("span", { class: "chip", title: c.node }, hostOf(c.addr)));
  return [el("div", { class: "list-input derived" }, ...chips, details), `Every node serving ${spec.name} on :${spec.port} in this subnet.`];
}

function answering(data, service) {
  if (!data) return ["the node that answers"];
  const { answering_serves: serves, answering_addr: addr } = data[service];
  if (!serves) return [`none: ${data.answering} doesn't serve ${SERVICES[service].name}`];
  return addr ? [el("span", { class: "mono" }, addr), ` · ${data.answering} now`] : [`${data.answering}'s own address`];
}

function derived(text, details) {
  return el("div", { class: "list-input derived" }, el("span", { class: "placeholder" }, ...text), details);
}

function reasons(cluster, spec, offered) {
  const skipped = cluster.length - offered;
  const label = offered === 0 ? "why?" : skipped ? `+${skipped} not offered` : "details";
  const rows = cluster.map((c) =>
    el("tr", { class: c.verdict === "offered" ? "offered" : null },
      el("td", {}, c.node),
      el("td", { class: "mono" }, c.addr ?? "—"),
      el("td", {}, REASONS[c.verdict](spec)),
    ),
  );
  return el("details", { class: "dropdown why" },
    el("summary", {}, label),
    el("div", { class: "dropdown-menu pop" }, el("h3", {}, `${spec.name} on the cluster's nodes`), el("table", {}, el("tbody", {}, ...rows))),
  );
}

function hostOf(addr) {
  return addr.slice(0, addr.lastIndexOf(":"));
}
