import { api, run, toast } from "./api.js";
import { Form } from "./form.js";

const editors = [];

// A form over one JSON endpoint of the shared config, saved with optimistic concurrency.
export class Editor {
  constructor(section, endpoint, render) {
    this.endpoint = endpoint;
    this.render = render;
    this.content = section.querySelector(".editor");
    this.bar = section.querySelector(".savebar");
    this.state = this.bar.querySelector(".state");
    this.model = null;
    this.base = null;
    this.latest = null;
    this.dirty = false;
    this.form = new Form();
    this.bar.querySelector(".save").addEventListener("click", () => run(() => this.save()));
    this.bar.querySelector(".discard").addEventListener("click", () => run(() => this.load()));
    editors.push(this);
  }

  get loaded() {
    return this.model !== null;
  }

  async load() {
    this.model = await api("GET", this.endpoint);
    this.base = this.latest = this.model.revision;
    this.dirty = false;
    this.rerender();
    this.updateBar();
  }

  rerender() {
    this.form = new Form(() => this.markDirty());
    this.content.replaceChildren(...this.render(this.model, this.form, this));
  }

  markDirty() {
    this.dirty = true;
    this.updateBar();
  }

  async save() {
    this.form.assertValid();
    const res = await api("PUT", this.endpoint, { ...this.model, revision: this.base });
    noteOwnChange(res.revision);
    await this.load();
    toast(`Saved revision ${res.revision}; peers pick it up within seconds.`);
  }

  noteOwnChange(revision) {
    if (this.base !== null && revision === this.base + 1) this.base = this.model.revision = revision;
  }

  onRevision(revision) {
    this.latest = revision;
    if (!this.loaded || revision === this.base) return this.updateBar();
    const editing = this.content.contains(document.activeElement);
    if (!this.dirty && !editing) run(() => this.load());
    else this.updateBar();
  }

  updateBar() {
    const stale = this.latest !== null && this.latest !== this.base;
    this.state.classList.toggle("warn", stale);
    this.state.textContent = stale
      ? `Changed on another node (revision ${this.latest}). Discard to load it, then reapply your edits.`
      : "Unsaved changes";
    this.bar.hidden = !this.dirty;
  }
}

function noteOwnChange(revision, except) {
  for (const editor of editors) if (editor !== except) editor.noteOwnChange(revision);
}

// Changes the shared config outside the forms, e.g. a reservation, and keeps their pending edits
// saveable. `except` is a form whose content the change replaces anyway.
export async function change(method, path, body, except) {
  const res = await api(method, path, body);
  noteOwnChange(res.revision, except);
  return res;
}

export function onRevision(revision) {
  for (const editor of editors) editor.onRevision(revision);
}

export function hasUnsavedChanges() {
  return editors.some((editor) => editor.dirty);
}
