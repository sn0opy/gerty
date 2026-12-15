import { el } from "./dom.js";

// `keys[i]` gives an item's sort value for column i, or is null if the column doesn't sort.
// Without a `column`, items keep their order until a header is clicked.
export class SortableTable {
  constructor(keys, { column = null, descending = false } = {}, onChange = () => {}) {
    this.keys = keys;
    this.column = column;
    this.descending = descending;
    this.onChange = onChange;
    this.headers = [];
  }

  attach(table) {
    this.headers = [...table.querySelectorAll("thead th")];
    this.headers.forEach((th, i) => {
      if (!this.keys[i]) return;
      const toggle = el("button", { type: "button", class: "sort" }, th.textContent, el("span", { class: "arrow", "aria-hidden": "true" }));
      toggle.addEventListener("click", () => {
        this.descending = i === this.column ? !this.descending : false;
        this.column = i;
        this.update();
        this.onChange();
      });
      th.replaceChildren(toggle);
    });
    this.update();
    return this;
  }

  update() {
    this.headers.forEach((th, i) => {
      if (!this.keys[i]) return;
      const active = i === this.column;
      th.setAttribute("aria-sort", active ? (this.descending ? "descending" : "ascending") : "none");
      th.querySelector(".arrow").textContent = active ? (this.descending ? "▼" : "▲") : "";
    });
  }

  sort(items) {
    if (this.column == null) return [...items];
    const key = this.keys[this.column];
    const direction = this.descending ? -1 : 1;
    return [...items].sort((a, b) => compare(key(a), key(b), direction));
  }
}

// Empty values go last either way.
function compare(a, b, direction) {
  const emptyA = a == null || a === "";
  const emptyB = b == null || b === "";
  if (emptyA || emptyB) return emptyA - emptyB;
  const order = typeof a === "number" && typeof b === "number" ? a - b : String(a).localeCompare(String(b), undefined, { numeric: true });
  return order * direction;
}
