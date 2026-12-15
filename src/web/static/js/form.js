import { el, icon } from "./dom.js";
import { SortableTable } from "./sort.js";

const UNITS = [
  ["days", 86400],
  ["hours", 3600],
  ["minutes", 60],
  ["seconds", 1],
];

export function field(label, control, hint) {
  return el(
    "div",
    { class: "field" },
    el("div", { class: "field-text" }, el("span", { class: "label" }, label), hint ? el("small", {}, hint) : null),
    el("div", { class: "field-control" }, control),
  );
}

// Label and hint beside the control.
export function grid(...fields) {
  return el("div", { class: "grid" }, ...fields);
}

// Label above the control, several fields per row.
export function compactGrid(...fields) {
  return el("div", { class: "grid compact" }, ...fields);
}

export function panel(iconName, title, actions, ...body) {
  return el("div", { class: "panel" }, el("div", { class: "panel-head" }, el("h2", {}, icon(iconName), title), ...actions), ...body);
}

export function button(iconName, label, attrs = {}) {
  return el("button", { type: "button", ...attrs }, icon(iconName), label);
}

export function disabledList(values) {
  return el("div", { class: "list-input disabled", "aria-disabled": "true" }, ...values.map((value) => el("span", { class: "chip" }, value)));
}

// A panel with a table of editable `items`; `cells(item)` builds the inputs of one row. Sorting
// moves the rows, so inputs keep what was typed.
export function rowsPanel(form, { icon: iconName, title, addLabel, hint, headers, sortKeys, empty, items, create, cells }) {
  const rows = el("tbody");
  const nodes = new Map();
  const sorter = new SortableTable([...sortKeys, null], {}, () => rows.append(...sorter.sort(items).map((item) => nodes.get(item))));
  const emptyHint = el("p", { class: "hint empty" }, empty);
  const add = form.rows({
    items,
    container: rows,
    empty: emptyHint,
    create,
    render: (item, remove) => {
      const node = el("tr", {}, ...cells(item).map((cell) => el("td", {}, cell)), el("td", {}, button("trash-2", "Remove", { class: "danger", onclick: remove })));
      nodes.set(item, node);
      return node;
    },
  });
  const table = el("table", { class: "inputs" }, el("thead", {}, el("tr", {}, ...headers.map((h) => el("th", {}, h)), el("th"))), rows);
  sorter.attach(table);
  return panel(
    iconName,
    title,
    [button("plus", addLabel, { class: "secondary", onclick: add })],
    el("p", { class: "hint" }, hint),
    table,
    emptyHint,
  );
}

// Builds inputs bound to a model and remembers how to validate each of them.
export class Form {
  constructor(onChange = () => {}) {
    this.onChange = onChange;
    this.checks = [];
  }

  valid() {
    this.checks = this.checks.filter(({ node }) => node.isConnected);
    const failed = this.checks.filter(({ check }) => !check());
    failed[0]?.node.focus();
    return failed.length === 0;
  }

  assertValid() {
    if (!this.valid()) throw new Error("Please fix the highlighted fields.");
  }

  register(node, check) {
    this.checks.push({ node, check });
  }

  // Editable rows of `items` in `container`. `render(item, remove)` builds one row; the returned
  // function adds a new item made by `create`.
  rows({ items, container, empty, create, render }) {
    const refreshEmpty = () => (empty.hidden = items.length > 0);
    const append = (item) => {
      const node = render(item, () => {
        items.splice(items.indexOf(item), 1);
        node.remove();
        refreshEmpty();
        this.onChange();
      });
      container.append(node);
      return node;
    };
    items.forEach(append);
    refreshEmpty();
    return () => {
      const item = create();
      items.push(item);
      const node = append(item);
      refreshEmpty();
      this.onChange();
      node.querySelector("input").focus();
    };
  }

  text({ value, set, placeholder, validate, maxlength, required = false, readonly = false, prose = false, secret = false }) {
    const input = el("input", {
      type: secret ? "password" : "text",
      value: value ?? "",
      placeholder,
      readonly,
      maxlength,
      spellcheck: prose ? null : "false",
      autocomplete: secret ? "new-password" : "off",
    });
    const check = () => {
      const text = input.value.trim();
      const ok = text === "" ? !required : !validate || validate(text);
      input.classList.toggle("invalid", !ok);
      return ok;
    };
    input.addEventListener("input", () => {
      if (input.classList.contains("invalid")) check();
      set(input.value.trim());
      this.onChange();
    });
    input.addEventListener("change", check);
    this.register(input, check);
    return input;
  }

  number({ value, set, min, max, suffix, placeholder }) {
    const input = el("input", { type: "number", value: value ?? "", min, max, placeholder });
    const check = () => {
      const ok = input.value !== "" && input.checkValidity();
      input.classList.toggle("invalid", !ok);
      return ok;
    };
    input.addEventListener("input", () => {
      check();
      set(Number(input.value));
      this.onChange();
    });
    this.register(input, check);
    return suffix ? el("div", { class: "joined" }, input, el("span", { class: "suffix" }, suffix)) : input;
  }

  duration({ value, set, optional = false, placeholder }) {
    const [unitName, factor] = value ? UNITS.find(([, f]) => value % f === 0) : ["hours", 3600];
    const amount = el("input", { type: "number", min: 1, value: value ? value / factor : "", placeholder });
    const unit = el("select", {}, ...UNITS.map(([name, f]) => el("option", { value: f, selected: name === unitName }, name)));
    const seconds = () => (amount.value === "" ? null : Math.round(Number(amount.value) * Number(unit.value)));
    const check = () => {
      const ok = amount.value === "" ? optional : amount.checkValidity() && Number(amount.value) > 0;
      amount.classList.toggle("invalid", !ok);
      return ok;
    };
    const update = () => {
      check();
      set(seconds());
      this.onChange();
    };
    amount.addEventListener("input", update);
    unit.addEventListener("change", update);
    this.register(amount, check);
    return el("div", { class: "joined" }, amount, unit);
  }

  // A text input with a button that fills in `generate()`.
  generated({ value, set, generate, validate, title, placeholder, required = true }) {
    const input = this.text({ value, set, validate, placeholder, required });
    const renew = button("refresh-cw", "New", {
      class: "secondary",
      title,
      onclick: () => {
        input.value = generate();
        input.dispatchEvent(new Event("input"));
      },
    });
    return el("div", { class: "joined" }, input, renew);
  }

  checkbox({ value, set, label, title }) {
    const input = el("input", { type: "checkbox", checked: value, title });
    input.addEventListener("change", () => {
      set(input.checked);
      this.onChange();
    });
    return label ? el("label", { class: "check" }, input, label) : input;
  }

  select({ value, set, options }) {
    const select = el("select", {}, ...options.map(([v, label]) => el("option", { value: v, selected: v === value }, label)));
    select.addEventListener("change", () => {
      set(select.value);
      this.onChange();
    });
    return select;
  }

  list({ values, set, validate, placeholder }) {
    const items = [...values];
    const input = el("input", { type: "text", spellcheck: "false", autocomplete: "off" });
    const box = el("div", { class: "list-input" }, input);
    box.addEventListener("click", (e) => e.target === box && input.focus());

    const render = () => {
      for (const chip of box.querySelectorAll(".chip")) chip.remove();
      items.forEach((item, i) => {
        const remove = el("button", { type: "button", title: `Remove ${item}`, "aria-label": `Remove ${item}` }, icon("x"));
        remove.addEventListener("click", () => {
          items.splice(i, 1);
          changed();
        });
        box.insertBefore(el("span", { class: "chip" }, item, remove), input);
      });
      input.placeholder = items.length ? "" : placeholder ?? "";
    };
    const changed = () => {
      render();
      set([...items]);
      this.onChange();
    };
    const commit = () => {
      const parts = input.value.split(/[\s,]+/).filter(Boolean);
      const rejected = parts.filter((p) => validate && !validate(p));
      const accepted = parts.filter((p) => !rejected.includes(p) && !items.includes(p));
      input.value = rejected.join(" ");
      box.classList.toggle("invalid", rejected.length > 0);
      if (accepted.length) {
        items.push(...accepted);
        changed();
      }
      return rejected.length === 0;
    };

    input.addEventListener("keydown", (e) => {
      if (["Enter", ",", " "].includes(e.key)) {
        e.preventDefault();
        commit();
      } else if (e.key === "Backspace" && input.value === "" && items.length) {
        items.pop();
        changed();
      }
    });
    input.addEventListener("blur", commit);
    input.addEventListener("input", () => box.classList.remove("invalid"));
    this.register(input, commit);
    render();
    return box;
  }
}
