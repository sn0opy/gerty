import { el } from "./dom.js";

// A table on wide screens and a list of cards on narrow ones; the stylesheet shows one of them.
// Every item has a name, a tag and numbers: `row(item)` gives `[name, tag, ...numbers]` and
// `card(item)` gives `[name, tag, summary]`. A `sorter` orders the items and makes the headers sort.
export function responsiveTable(container, { headers, items, row, card, empty, sorter }) {
  if (!items.length) return container.replaceChildren(el("p", { class: "hint empty" }, empty));
  if (sorter) items = sorter.sort(items);
  const cell = (content, i) => el("td", { class: i > 1 ? "num" : "" }, ...[content].flat());
  const head = el("thead", {}, el("tr", {}, ...headers.map((h, i) => el("th", { class: i > 1 ? "num" : "" }, h))));
  const rows = items.map((item) => el("tr", {}, ...row(item).map(cell)));
  const cards = items.map((item) => {
    const [name, tag, summary] = card(item);
    return el("div", { class: "uprow" }, el("div", {}, el("span", {}, ...[name].flat()), tag), el("small", {}, summary));
  });
  const table = el("table", { class: "uptable" }, head, el("tbody", {}, ...rows));
  sorter?.attach(table);
  container.replaceChildren(table, el("div", { class: "uplist" }, ...cards));
}
