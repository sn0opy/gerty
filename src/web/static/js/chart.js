import { el } from "./dom.js";

const SVG = "http://www.w3.org/2000/svg";
const HEIGHT = 180;
const PAD = { top: 8, right: 8, bottom: 22, left: 44 };
const compact = new Intl.NumberFormat(undefined, { notation: "compact", maximumFractionDigits: 1 });
const GAP = 2;
const RADIUS = 2;

function svg(tag, attrs = {}) {
  const node = document.createElementNS(SVG, tag);
  for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, v);
  return node;
}

function niceMax(value) {
  if (value <= 4) return 4;
  const magnitude = 10 ** Math.floor(Math.log10(value));
  const step = [1, 2, 2.5, 5, 10].map((m) => m * magnitude).find((s) => s * 4 >= value);
  return step * 4;
}

/** A bar anchored to the baseline; only the top corners are rounded. */
function barPath(x, y, w, h, roundTop) {
  if (h <= 0) return "";
  const r = roundTop ? Math.min(RADIUS, h, w / 2) : 0;
  return `M${x},${y + h}V${y + r}q0,${-r} ${r},${-r}H${x + w - r}q${r},0 ${r},${r}V${y + h}Z`;
}

const hourLabel = (hour) => new Date(hour * 3600 * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/**
 * Stacked hourly bars: blocked at the base, everything else above it. `update(hours)` redraws in
 * place, so the page keeps its height and scroll position.
 */
export function hourlyChart(hours) {
  const root = el("div", { class: "chart" });
  const tooltip = el("div", { class: "tooltip", hidden: true });
  const legend = el(
    "div",
    { class: "legend" },
    el("span", {}, el("i", { class: "swatch allowed" }), "Allowed"),
    el("span", {}, el("i", { class: "swatch blocked" }), "Blocked"),
  );
  root.append(legend);

  const draw = () => {
    const width = Math.max(root.clientWidth, 320);
    const plotW = width - PAD.left - PAD.right;
    const plotH = HEIGHT - PAD.top - PAD.bottom;
    const max = niceMax(Math.max(0, ...hours.map((h) => h.total)));
    const y = (v) => PAD.top + plotH - (v / max) * plotH;
    const slot = plotW / hours.length;
    const barW = Math.max(2, slot * 0.66);
    const chart = svg("svg", { width, height: HEIGHT, role: "img", "aria-label": "Queries per hour over the last 24 hours" });

    for (let i = 0; i <= 4; i++) {
      const value = (max / 4) * i;
      chart.append(
        svg("line", { x1: PAD.left, x2: width - PAD.right, y1: y(value), y2: y(value), class: i === 0 ? "axis" : "gridline" }),
        Object.assign(svg("text", { x: PAD.left - 6, y: y(value) + 4, "text-anchor": "end", class: "tick" }), { textContent: compact.format(value) }),
      );
    }

    hours.forEach((h, i) => {
      const x = PAD.left + i * slot + (slot - barW) / 2;
      const blockedTop = y(h.blocked);
      const allowed = h.total - h.blocked;
      const group = svg("g", { class: "bar" });
      if (h.blocked > 0) {
        group.append(svg("path", { d: barPath(x, blockedTop, barW, y(0) - blockedTop, allowed === 0), class: "blocked" }));
      }
      if (allowed > 0) {
        const top = y(h.total);
        const bottom = h.blocked > 0 ? blockedTop - GAP : y(0);
        group.append(svg("path", { d: barPath(x, top, barW, bottom - top, true), class: "allowed" }));
      }
      const hit = svg("rect", { x: PAD.left + i * slot, y: PAD.top, width: slot, height: plotH, class: "hit" });
      hit.addEventListener("mouseenter", () => {
        tooltip.replaceChildren(
          el("strong", {}, `${hourLabel(h.hour)} – ${hourLabel(h.hour + 1)}`),
          el("div", {}, `${h.total.toLocaleString()} queries`),
          el("div", {}, `${h.blocked.toLocaleString()} blocked`),
        );
        tooltip.hidden = false;
        const left = Math.min(x + barW + 8, width - tooltip.offsetWidth - 4);
        tooltip.style.left = `${left}px`;
        tooltip.style.top = `${PAD.top + legend.offsetHeight}px`;
        group.classList.add("hover");
      });
      hit.addEventListener("mouseleave", () => {
        tooltip.hidden = true;
        group.classList.remove("hover");
      });
      group.append(hit);
      chart.append(group);
      if (i % 6 === 0) {
        chart.append(Object.assign(svg("text", { x: x + barW / 2, y: HEIGHT - 6, "text-anchor": "middle", class: "tick" }), { textContent: hourLabel(h.hour) }));
      }
    });
    const previous = root.querySelector("svg");
    if (previous) previous.replaceWith(chart);
    else root.insertBefore(chart, tooltip);
  };

  root.append(tooltip);
  root.update = (next) => {
    hours = next;
    tooltip.hidden = true;
    draw();
  };
  new ResizeObserver(() => draw()).observe(root);
  return root;
}
