import { $, badge, el } from "./dom.js";
import { api, run } from "./api.js";
import { loadStatus } from "./status.js";
import { Form, disabledList, field, grid, panel } from "./form.js";
import * as valid from "./validate.js";

const ROLES = [
  ["primary", "Primary"],
  ["standby", "Standby"],
];
const MODES = [
  ["auto", "Automatic", "Every interface with an address in one of the subnets."],
  ["selected", "Only these interfaces", null],
  ["off", "Off", "This node does not serve DHCP."],
];
const SECRET = {
  env: "Set by GERTY_PEER_SECRET, which overrides the config file.",
  file: "Set in the config file.",
  unset: "Not set: this node runs on its own.",
};
const AFTER_RESTART = "Applies after a restart.";

const section = $("#tab-cluster");
const bar = $(".savebar", section);
let model = null;
let form = new Form();
let dirty = false;

bar.querySelector(".save").addEventListener("click", () => run(save, "Saved for this node"));
bar.querySelector(".discard").addEventListener("click", () => run(loadNode));

export async function loadNode() {
  show(await api("GET", "/api/node"));
}

export function envPeers() {
  return model?.env_peers ?? [];
}

export function nodeDirty() {
  return dirty;
}

// Adds the pinned peer to pending edits instead of discarding them.
export function pinned(url, settings) {
  if (!dirty) return show(settings);
  if (!model.peers.includes(url)) model.peers.push(url);
  render();
}

async function save() {
  form.assertValid();
  if (Boolean(model.tls_cert) !== Boolean(model.tls_key)) throw new Error("Set both the certificate and the key, or neither.");
  if (model.interfaces?.length === 0 && model.mode === "selected") throw new Error("Pick at least one interface, or turn DHCP off.");
  const { role, interfaces, peers, discovery, heartbeat_secs, failover_secs, web_listen, dns_listen, ntp_listen, tls_cert, tls_key } = model;
  show(await api("PUT", "/api/node", { role, interfaces, peers, discovery, heartbeat_secs, failover_secs, web_listen, dns_listen, ntp_listen, tls_cert, tls_key }));
  await loadStatus();
}

function show(settings) {
  model = settings;
  model.mode = modeOf(model.interfaces);
  dirty = false;
  bar.hidden = true;
  render();
}

function markDirty() {
  dirty = true;
  bar.hidden = false;
}

function render() {
  form = new Form(markDirty);
  $("#node-settings").replaceChildren(...[nodePanel(), peersPanel(), interfacesPanel(), listenPanel(), tlsPanel()].filter(Boolean));
}

function readonly(text, mono = false) {
  return el("span", { class: mono ? "mono" : "" }, text);
}

function nodePanel() {
  return panel("server", `This node: ${model.name}`, [], grid(
    field("Role", form.select({ value: model.role, options: ROLES, set: (v) => (model.role = v) }), "The primary serves DHCP; a standby takes over when no primary answers."),
    field("Name", readonly(model.name, true), "Set in the config file. Nodes are told apart and ordered for failover by name."),
    field("Peer secret", readonly(SECRET[model.peer_secret]), "Every node needs the same one. Change it where gerty is started."),
    field("State directory", readonly(model.state_dir, true), "Leases, devices and the generated certificate. Set in the config file."),
  ));
}

function peersPanel() {
  const env = model.env_peers.length
    ? field("From GERTY_PEERS", disabledList(model.env_peers), "Set in the environment and added to the peers above. Change it where gerty is started.")
    : null;
  return panel("list", "Peers", [], grid(
    field("Peers", form.list({ values: model.peers, validate: valid.isHttpsUrl, placeholder: "https://192.168.1.2:8067", set: (v) => (model.peers = v) }), "Nodes that discovery cannot reach, e.g. behind a router. One is enough; it passes on the rest."),
    env,
    field("Discovery", form.checkbox({ value: model.discovery, label: "Find nodes on the local network", set: (v) => (model.discovery = v) }), `Multicast on UDP 8067. ${AFTER_RESTART}`),
    field("Heartbeat", form.number({ value: model.heartbeat_secs, min: 1, max: 3600, suffix: "seconds", set: (v) => (model.heartbeat_secs = v) }), "How often peers are checked."),
    field("Failover after", form.number({ value: model.failover_secs, min: 2, max: 86400, suffix: "seconds", set: (v) => (model.failover_secs = v) }), "A standby serves DHCP once no primary answered for this long. Longer than the heartbeat."),
  ));
}

function modeOf(interfaces) {
  if (interfaces === null) return "auto";
  return interfaces.length ? "selected" : "off";
}

function interfacesPanel() {
  const chosen = new Set(model.interfaces ?? model.dhcp_listening_on);
  const names = [...new Set([...model.available.map((i) => i.name), ...chosen])].sort();
  const apply = () => {
    list.hidden = model.mode !== "selected";
    model.interfaces = { auto: null, off: [], selected: names.filter((n) => chosen.has(n)) }[model.mode];
    markDirty();
  };

  const radios = MODES.map(([value, label, hint]) =>
    el(
      "label",
      { class: "choice" },
      el("input", { type: "radio", name: "dhcp-mode", value, checked: value === model.mode, onchange: () => ((model.mode = value), apply()) }),
      el("span", {}, el("strong", {}, label), hint ? el("small", {}, hint) : null),
    ),
  );
  const list = el(
    "div",
    { class: "interfaces" },
    ...names.map((name) => {
      const info = model.available.find((i) => i.name === name);
      const box = el("input", { type: "checkbox", checked: chosen.has(name), onchange: (e) => (e.target.checked ? chosen.add(name) : chosen.delete(name), apply()) });
      return el(
        "label",
        { class: "choice" },
        box,
        el("span", { class: "mono" }, name),
        el("span", { class: "muted" }, info ? info.addresses.join(", ") : "not present"),
        info?.in_subnet ? badge("in a subnet", "ok") : null,
      );
    }),
  );
  list.hidden = model.mode !== "selected";

  const listening = model.dhcp_listening_on.length ? model.dhcp_listening_on.join(", ") : "no interface";
  return panel(
    "network",
    "DHCP interfaces",
    [],
    el("p", { class: "hint" }, "In use now: ", el("strong", {}, listening), "."),
    el("div", { class: "choices" }, ...radios),
    list,
  );
}

function listenPanel() {
  return panel("sliders-horizontal", "Listening", [], grid(
    field("Web UI and peers", form.text({ value: model.web_listen, required: true, validate: valid.isSocketAddr, placeholder: "0.0.0.0:8067", set: (v) => (model.web_listen = v) }), `HTTPS for the web UI, the API, metrics and the other nodes. ${AFTER_RESTART}`),
    field("DNS", service("dns_listen", "DNS", "0.0.0.0:53"), "Clients get this node as DNS server only while it is on."),
    field("NTP", service("ntp_listen", "NTP", "0.0.0.0:123"), "Clients get this node as NTP server only while it is on."),
  ));
}

function service(key, name, fallback) {
  let on = model[key].length > 0;
  let addresses = on ? model[key] : [fallback];
  const list = form.list({
    values: addresses,
    validate: valid.isSocketAddr,
    placeholder: fallback,
    set: (v) => {
      addresses = v;
      if (on) model[key] = v;
    },
  });
  list.hidden = !on;
  form.register(list.querySelector("input"), () => {
    const ok = !on || addresses.length > 0;
    list.classList.toggle("invalid", !ok);
    return ok;
  });
  const toggle = form.checkbox({
    value: on,
    label: `Serve ${name} on this node`,
    set: (v) => {
      on = v;
      model[key] = on ? addresses : [];
      list.hidden = !on;
    },
  });
  return el("div", { class: "service" }, toggle, list);
}

function tlsPanel() {
  const orNull = (v) => v || null;
  const generated = model.tls_cert
    ? null
    : field("In use now", el("div", { class: "in-use" }, badge("generated"), el("span", { class: "mono" }, model.generated_cert)), "What browsers, scripts and Prometheus get until you set your own below. Peers always use the generated certificate.");
  return panel("shield", "TLS certificate", [], grid(
    generated,
    field("Certificate", form.text({ value: model.tls_cert, placeholder: "Empty: the generated certificate", set: (v) => (model.tls_cert = orNull(v)) }), "Path to your own PEM certificate chain, e.g. /etc/gerty/fullchain.pem."),
    field("Key", form.text({ value: model.tls_key, placeholder: "Empty: the generated certificate", set: (v) => (model.tls_key = orNull(v)) }), `Path to its PEM private key, e.g. /etc/gerty/privkey.pem. New paths apply after a restart; renewed files at the same paths within a minute.`),
  ));
}
