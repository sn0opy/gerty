import { $, setIcons } from "./dom.js";
import { PAGES } from "./pages.js";

setIcons();

const form = $("#login");
// Only our own pages: anything else could send the user to another site after logging in.
const next = new URLSearchParams(location.search).get("next");
const target = PAGES.includes(next) ? next : "/";
const error = $("#login-error");

form.addEventListener("submit", async (e) => {
  e.preventDefault();
  const button = $("button", form);
  button.disabled = true;
  error.hidden = true;
  try {
    const res = await fetch("/api/login", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ user: form.user.value, password: form.password.value }),
    });
    if (res.ok) return location.replace(target);
    error.textContent = (await res.text()) || res.statusText;
  } catch (e) {
    error.textContent = e.message;
  }
  error.hidden = false;
  button.disabled = false;
  form.password.select();
});
