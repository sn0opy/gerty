import { $, el } from "./dom.js";
import { api, run, toast } from "./api.js";
import { Editor } from "./editor.js";
import { button, compactGrid, field, grid, panel, rowsPanel } from "./form.js";
import { ServersPreview, serversField } from "./servers.js";
import { debounce, ipToInt, randomHex } from "./util.js";
import * as valid from "./validate.js";

const TOKEN_BYTES = 32;
const STRATEGIES = [
  ["fastest", "Fastest first"],
  ["round_robin", "Round robin"],
  ["in_order", "First in the list"],
  ["parallel", "All at once, first answer wins"],
];

let previews = [];

export const settings = new Editor($("#tab-settings"), "/api/settings", (model, form) => [
  panel("network", "DHCP", [], grid(
    field("Default lease time", form.duration({ value: model.lease_secs, set: (v) => (model.lease_secs = v) }), "Subnets can override it."),
  )),
  subnetsPanel(model, form),
  panel("globe", "DNS", [], grid(
    field("Local domain", form.text({ value: model.dns.domain, required: true, validate: valid.isDomain, set: (v) => (model.dns.domain = v) }), "Clients resolve as hostname.domain."),
    field("Record TTL", form.number({ value: model.dns.ttl, min: 0, max: 86400, suffix: "seconds", set: (v) => (model.dns.ttl = v) })),
    field("Upstream resolvers", form.list({ values: model.dns.upstreams, validate: valid.isUpstream, placeholder: "tls://dns.quad9.net", set: (v) => (model.dns.upstreams = v) }), "IP for plain DNS, tcp://IP, tls://host for DNS-over-TLS or an https:// URL for DNS-over-HTTPS."),
    field("Upstream strategy", form.select({ value: model.dns.upstream_strategy, options: STRATEGIES, set: (v) => (model.dns.upstream_strategy = v) }), "Upstreams that just failed are asked last."),
    field("Bootstrap servers", form.list({ values: model.dns.bootstrap, validate: valid.isIp, placeholder: "9.9.9.10", set: (v) => (model.dns.bootstrap = v) }), "Plain DNS servers that look up the hostnames of encrypted upstreams."),
    field("Cache size", form.number({ value: model.dns.cache_size_mib, min: 0, max: 1024, suffix: "MiB", set: (v) => (model.dns.cache_size_mib = v) }), "0 disables the cache."),
  )),
  forwardsPanel(model, form),
  panel("clock", "NTP", [], grid(
    field("Servers", form.list({ values: model.ntp.upstreams, validate: valid.isServer, placeholder: "time.cloudflare.com", set: (v) => (model.ntp.upstreams = v) }), "Hostname or IP, optionally with :port."),
    field("Pools", form.list({ values: model.ntp.pools, validate: valid.isServer, placeholder: "pool.ntp.org", set: (v) => (model.ntp.pools = v) }), "Up to four servers from each pool name are used, and replaced when they stop answering."),
    field("Shortest poll interval", form.duration({ value: model.ntp.poll_secs, set: (v) => (model.ntp.poll_secs = v) }), "Used at first and whenever the time moves. At least 16 seconds."),
    field("Longest poll interval", form.duration({ value: model.ntp.max_poll_secs, set: (v) => (model.ntp.max_poll_secs = v) }), "Polling slows down to this while the time is stable. At most 1 day."),
  )),
  metricsPanel(model.metrics, form),
]);

export function refreshServers() {
  return Promise.all(previews.map((preview) => preview.load()));
}

function metricsPanel(metrics, form) {
  metrics.token = metrics.token_set ? "" : randomHex(TOKEN_BYTES);
  const isToken = (value) => value.length >= 16 && !/\s/.test(value);
  const token = form.generated({
    value: metrics.token,
    required: !metrics.token_set,
    placeholder: "Set. Generate a new one to replace it.",
    validate: isToken,
    generate: () => randomHex(TOKEN_BYTES),
    title: "Generate a new token",
    set: (v) => (metrics.token = v),
  });
  return panel("activity", "Prometheus metrics", [], grid(
    field("Metrics", form.checkbox({ value: metrics.enabled, label: "Serve /metrics", set: (v) => (metrics.enabled = v) }), "Every node serves its own; scrape each of them."),
    field("Token", token, "Prometheus sends it as a bearer token. Only its hash is kept, so copy it before saving. At least 16 characters."),
  ));
}

function forwardsPanel(model, form) {
  return rowsPanel(form, {
    icon: "split",
    title: "Forwarded domains",
    addLabel: "Add domain",
    hint: "Resolve a domain and its subdomains with other servers, e.g. a router's local names. The most specific domain wins.",
    headers: ["Domain", "Upstreams"],
    sortKeys: [(f) => f.domain, (f) => f.upstreams[0]],
    empty: "No forwarded domains. Every name outside the local zones goes to the upstream resolvers.",
    items: model.dns.forwards,
    create: () => ({ domain: "", upstreams: [] }),
    cells: (forward) => [
      form.text({ value: forward.domain, required: true, validate: valid.isDomain, placeholder: "fritz.box", set: (v) => (forward.domain = v.toLowerCase()) }),
      form.list({ values: forward.upstreams, validate: valid.isUpstream, placeholder: "192.168.178.1", set: (v) => (forward.upstreams = v) }),
    ],
  });
}

function newSubnet() {
  return { cidr: "", pool_start: "", pool_end: "", routers: [], dns_servers: [], ntp_servers: [], domain: null, lease_secs: null };
}

function subnetsPanel(model, form) {
  previews = [];
  const list = el("div", { class: "stack" });
  const empty = el("p", { class: "hint" }, "No subnets yet. DHCP stays idle until one is added.");
  const add = form.rows({
    items: model.subnets,
    container: list,
    empty,
    create: newSubnet,
    render: (subnet, remove) => subnetEditor(model, form, subnet, remove),
  });
  const addButton = button("plus", "Add subnet", { class: "secondary", onclick: add });
  return panel("layers", "Subnets", [addButton], empty, list);
}

function subnetEditor(model, form, subnet, remove) {
  const title = el("strong");
  const info = el("span", { class: "muted" });
  const refreshHead = () => {
    title.textContent = subnet.cidr || "New subnet";
    info.textContent = poolSummary(subnet);
  };
  const bind = (key, normalize = (v) => v) => (value) => {
    subnet[key] = normalize(value);
    refreshHead();
  };
  const orNull = (v) => (v === "" || v == null ? null : v);
  const preview = new ServersPreview(subnet);
  previews.push(preview);
  const reloadPreview = debounce(() => run(() => preview.load()), 300);
  const setCidr = (v) => {
    bind("cidr")(v);
    reloadPreview();
  };

  const node = el(
    "div",
    { class: "subcard" },
    el("div", { class: "subcard-head" }, title, info, button("trash-2", "Remove", { class: "danger", onclick: remove })),
    compactGrid(
      field("Network", form.text({ value: subnet.cidr, required: true, validate: valid.isNetwork, placeholder: "192.168.1.0/24", set: setCidr })),
      field("Pool start", form.text({ value: subnet.pool_start, required: true, validate: valid.isIpv4, placeholder: "192.168.1.100", set: bind("pool_start") })),
      field("Pool end", form.text({ value: subnet.pool_end, required: true, validate: valid.isIpv4, placeholder: "192.168.1.199", set: bind("pool_end") })),
      field("Lease time", form.duration({ value: subnet.lease_secs, optional: true, placeholder: "default", set: bind("lease_secs", orNull) }), "Empty: the default lease time."),
      field("Routers", form.list({ values: subnet.routers, validate: valid.isIpv4, placeholder: "none", set: bind("routers") }), "Empty: no default gateway."),
      serversField(form, subnet, "dns_servers", "dns", preview),
      serversField(form, subnet, "ntp_servers", "ntp", preview),
      field("Domain", form.text({ value: subnet.domain, validate: valid.isDomain, placeholder: model.dns.domain, set: bind("domain", orNull) }), "Empty: the DNS domain."),
    ),
  );
  refreshHead();
  run(() => preview.load());
  return node;
}

function poolSummary({ pool_start, pool_end }) {
  if (!valid.isIpv4(pool_start) || !valid.isIpv4(pool_end)) return "";
  const size = ipToInt(pool_end) - ipToInt(pool_start) + 1;
  return size > 0 ? `${size} addresses in pool` : "pool end is before pool start";
}

async function loadToml() {
  $("#config-text").value = await api("GET", "/api/config");
}

async function saveToml() {
  const res = await api("PUT", "/api/config", $("#config-text").value);
  await loadToml();
  toast(`Saved revision ${res.revision}`);
}

$("#toml").addEventListener("toggle", (e) => e.target.open && run(loadToml));
$("#config-save").addEventListener("click", () => run(saveToml));
$("#config-reload").addEventListener("click", () => run(loadToml));
