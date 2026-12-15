import { $ } from "./dom.js";

export async function api(method, path, body) {
  const options = { method, headers: {} };
  if (typeof body === "string") {
    options.body = body;
    options.headers["Content-Type"] = "text/plain";
  } else if (body !== undefined) {
    options.body = JSON.stringify(body);
    options.headers["Content-Type"] = "application/json";
  }
  const res = await fetch(path, options);
  if (res.status === 401) {
    location.replace(`/login?next=${encodeURIComponent(location.pathname)}`);
    throw new Error("Logged out");
  }
  const text = await res.text();
  if (!res.ok) throw new Error(text || res.statusText);
  const type = res.headers.get("Content-Type") || "";
  return type.includes("json") ? JSON.parse(text) : text;
}

export function toast(message, error = false) {
  const node = $("#toast");
  node.textContent = message;
  node.className = error ? "error" : "";
  node.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => (node.hidden = true), error ? 6000 : 2500);
}

export async function run(action, success) {
  try {
    await action();
    if (success) toast(success);
  } catch (e) {
    toast(e.message, true);
  }
}
