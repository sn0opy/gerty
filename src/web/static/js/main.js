import { $, setIcons } from "./dom.js";
import { api, run, toast } from "./api.js";
import { loadDevices, renderDevices } from "./devices.js";
import { hasUnsavedChanges, onRevision } from "./editor.js";
import { filters, loadListStatus } from "./filters.js";
import { loadLeases, renderLeases } from "./leases.js";
import { loadCluster, renderNodes } from "./cluster.js";
import { nodeDirty } from "./node.js";
import { notifications } from "./notifications.js";
import { loadQueries } from "./queries.js";
import { loadReservations, renderEditor } from "./reservations.js";
import { refreshServers, settings } from "./settings.js";
import { loadStatus } from "./status.js";
import { debounce } from "./util.js";

const tabs = {
  leases: { open: loadLeases, refresh: loadLeases },
  devices: { open: loadDevices, refresh: loadDevices },
  reservations: { open: loadReservations, onRevision: loadReservations },
  dns: { open: loadQueries, refresh: loadQueries },
  filters: { open: () => Promise.all([filters.loaded || filters.load(), loadListStatus()]), refresh: loadListStatus },
  notifications: { open: () => notifications.loaded || notifications.load() },
  cluster: { open: loadCluster, status: renderNodes },
  settings: { open: () => settings.loaded || settings.load(), refresh: refreshServers },
  time: {},
};

let current = tabFromPath();
let lastRevision = null;
let refreshing = false;

function tabFromPath() {
  const name = location.pathname.slice(1);
  return Object.hasOwn(tabs, name) ? name : "dns";
}

function openTab(name) {
  current = name;
  showMenu(false);
  for (const link of document.querySelectorAll("nav a")) link.classList.toggle("active", link.dataset.tab === name);
  document.title = `gerty · ${$(`nav a[data-tab="${name}"]`).textContent}`;
  for (const section of document.querySelectorAll("main > section")) section.hidden = section.id !== `tab-${name}`;
  const open = tabs[name].open;
  if (open) run(open);
}

function showMenu(open) {
  document.body.classList.toggle("menu-open", open);
  $("#menu").setAttribute("aria-expanded", String(open));
}

$("#menu").addEventListener("click", () => showMenu(!document.body.classList.contains("menu-open")));

for (const link of document.querySelectorAll("nav a")) {
  link.addEventListener("click", (e) => {
    if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    if (link.dataset.tab !== current) history.pushState(null, "", link.href);
    openTab(link.dataset.tab);
  });
}

window.addEventListener("popstate", () => openTab(tabFromPath()));

$("#logout").addEventListener("click", () => run(async () => {
  await api("POST", "/api/logout");
  location.replace("/login");
}));

$("#lease-filter").addEventListener("input", debounce(renderLeases));
$("#lease-all").addEventListener("change", () => run(loadLeases));
$("#device-filter").addEventListener("input", debounce(renderDevices));
$("#device-offline").addEventListener("change", renderDevices);
window.addEventListener("beforeunload", (e) => (hasUnsavedChanges() || nodeDirty()) && e.preventDefault());

// The open tab reloads only when asked to, so it isn't fetched twice right after opening.
async function refresh(reloadTab = true) {
  if (refreshing) return;
  refreshing = true;
  try {
    const status = await loadStatus();
    const revision = status.config.revision;
    const changed = lastRevision !== null && revision !== lastRevision;
    lastRevision = revision;
    onRevision(revision);
    const tab = tabs[current];
    if (changed && tab.onRevision) await tab.onRevision();
    if (tab.status) tab.status(status);
    if (reloadTab && tab.refresh) await tab.refresh();
  } catch (e) {
    toast(e.message, true);
  } finally {
    refreshing = false;
  }
}

setIcons();
renderEditor();
history.replaceState(null, "", `/${current}`);
openTab(current);
refresh(false);
setInterval(() => document.hidden || refresh(), 5000);
document.addEventListener("visibilitychange", () => document.hidden || refresh());
