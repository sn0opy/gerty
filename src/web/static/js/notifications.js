import { $, el } from "./dom.js";
import { api, run, toast } from "./api.js";
import { Editor } from "./editor.js";
import { button, compactGrid, field, panel } from "./form.js";
import { randomHex } from "./util.js";
import * as valid from "./validate.js";

const EVENTS = [
  ["new_device", "New device", "A device gets an address for the first time. Reserved devices are not reported."],
  ["failover", "Failover", "This node takes over DHCP, or stands by again."],
  ["peer", "Peer", "Another node stops answering, or is back."],
  ["pool_exhausted", "Pool full", "A subnet has no free address left."],
  ["address_conflict", "Address conflict", "A client finds its new address already in use."],
  ["login_blocked", "Failed logins", "Someone is locked out after several wrong passwords."],
];

// ntfy topics are at most 64 characters.
const TOPIC_BYTES = 29;

const isTopic = (value) => /^[-_A-Za-z0-9]{1,64}$/.test(value);
const isKey = (value) => /^[A-Za-z0-9]+$/.test(value);

export const notifications = new Editor($("#tab-notifications"), "/api/notifications", (model, form) => {
  if (!model.ntfy.topic) model.ntfy.topic = randomTopic();
  return [
    panel("bell", "Events", [], el("p", { class: "hint" }, "Each node reports what it notices itself, through every enabled service."), eventChoices(model, form)),
    panel(
      "send",
      "Services",
      [button("send", "Send test", { class: "secondary", onclick: () => run(() => sendTest(model, form)) })],
      ntfyCard(model.ntfy, form),
      pushoverCard(model.pushover, form),
    ),
  ];
});

function eventChoices(model, form) {
  const toggle = (kind, on) => (model.events = on ? [...model.events, kind] : model.events.filter((k) => k !== kind));
  return el(
    "div",
    { class: "choices" },
    ...EVENTS.map(([kind, label, hint]) =>
      el(
        "label",
        { class: "choice" },
        form.checkbox({ value: model.events.includes(kind), set: (on) => toggle(kind, on) }),
        el("span", {}, el("strong", {}, label), el("small", {}, hint)),
      ),
    ),
  );
}

function serviceHead(service, form, name, description) {
  return el("div", { class: "subcard-head" }, form.checkbox({ value: service.enabled, label: el("strong", {}, name), set: (v) => (service.enabled = v) }), el("span", { class: "muted" }, description));
}

function ntfyCard(ntfy, form) {
  const topic = form.generated({ value: ntfy.topic, validate: isTopic, generate: randomTopic, title: "Make up a new topic", set: (v) => (ntfy.topic = v) });
  return el(
    "div",
    { class: "subcard" },
    serviceHead(ntfy, form, "ntfy", "Push messages through ntfy.sh or your own ntfy server."),
    compactGrid(
      field("Server", form.text({ value: ntfy.server, required: true, validate: valid.isUrl, placeholder: "https://ntfy.sh", set: (v) => (ntfy.server = v) })),
      field("Access token", form.text({ value: ntfy.token, secret: true, placeholder: "optional", set: (v) => (ntfy.token = v) }), "For servers that require a login."),
      wide(field("Topic", topic, "Subscribe to it in the ntfy app. Anyone who knows the topic can read along.")),
    ),
  );
}

function pushoverCard(pushover, form) {
  return el(
    "div",
    { class: "subcard" },
    serviceHead(pushover, form, "Pushover", "Push messages through pushover.net."),
    compactGrid(
      field("User key", form.text({ value: pushover.user_key, secret: true, validate: isKey, set: (v) => (pushover.user_key = v) }), "Shown on your Pushover dashboard."),
      field("API token", form.text({ value: pushover.app_token, secret: true, validate: isKey, set: (v) => (pushover.app_token = v) }), "Of an application you create for gerty."),
    ),
  );
}

function wide(node) {
  node.classList.add("wide");
  return node;
}

function randomTopic() {
  return `gerty-${randomHex(TOPIC_BYTES)}`;
}

async function sendTest(model, form) {
  form.assertValid();
  const results = await api("POST", "/api/notifications/test", model);
  const failed = results.filter((r) => r.error);
  if (failed.length) throw new Error(failed.map((r) => `${r.service}: ${r.error}`).join(" · "));
  toast(`Test sent through ${results.map((r) => r.service).join(" and ")}`);
}
