"use strict";

const view = document.getElementById("view");
let shown = null;
let update = () => {};
/** Stops what the question on screen runs. */
let leave = () => {};
let asked = 0;

async function render() {
  const n = ++asked;
  const { pending } = await invoke("overview");
  if (n !== asked) return;
  // The core puts them in order: an unlock first.
  const q = pending[0];
  // While a question is open only the count and the terminal note change, and
  // a typed password must stay, also when another agent's unlock takes over.
  const id = q && (q.kind === "unlock" ? "unlock" : `${q.kind} ${q.id}`);
  if (shown !== id) {
    shown = id;
    leave();
    leave = () => {};
    view.querySelectorAll("input").forEach((i) => (i.value = ""));
    view.replaceChildren();
    update = q ? { call, access, unlock }[q.kind](q) : () => {};
  }
  if (!q) return;
  update(q);
  const more = pending.length - 1;
  setText(document.getElementById("more"), more > 0 ? `${more} more waiting` : "");
}

function sheet(title, body, foot, { row, label }) {
  const box = scrollBox([h("h1", {}, ...title), ...body], { row, label, className: "sheet-body" });
  view.replaceChildren(h("main", { className: "sheet" },
    h("div", { className: "sheet-top" }, appMark(), h("span", {}, "agentkeys"),
      h("span", { className: "grow" }), h("span", { id: "more", className: "dim" })),
    box,
    h("div", { className: "sheet-foot" }, ...foot)));
  leave = box.done;
  return box;
}

function who(q) {
  return h("p", { className: "who" }, "Asked by ", h("b", {}, callText(q)));
}

/** Runs the countdown for as long as the question is on screen. */
function timed(el, expiresAt) {
  const timer = expiresAt && countdown(el, expiresAt, "Denied");
  const before = leave;
  leave = () => {
    clearInterval(timer);
    before();
  };
}

function call(q) {
  const left = h("p", { className: "dim", "aria-live": "off" });
  const terminal = h("p", { className: "note" }, icon("info"), "You can also answer this in the agent's terminal.");
  const row = answers(q, render);
  sheet(["Use ", h("b", {}, q.secret), "?"], [
    who(q),
    h("h3", {}, "Request"),
    agentText(q.summary, { className: "summary" }),
    ...sentData(q),
  ], [terminal, left, row], { row, label: "The question" });
  timed(left, q.expires_at);
  return (now) => terminal.toggleAttribute("hidden", !now.in_terminal);
}

function access(q) {
  sheet(["Access to ", h("b", {}, q.service), "?"], [
    who(q),
    h("h3", {}, "The agent says why"),
    agentText(q.reason, { className: "data" }),
    q.url && h("h3", {}, "Address the agent gave"),
    q.url && agentText(q.url, { className: "summary" }),
    q.url && h("p", { className: "dim" }, "Check this address yourself before you use it."),
  ], [
    h("div", { className: "row" },
      h("button", { type: "button", onclick: () => invoke("answer", { id: q.id, answer: "deny" }).then(render, render) }, "Dismiss"),
      h("span", { className: "grow" }),
      h("button", { type: "button", className: "primary", onclick: () => invoke("show_main") }, "Open agentkeys")),
  ], { label: "The question" });
  return () => {};
}

function unlock(first) {
  let q = first;
  const password = passwordInput("current-password");
  const error = h("p", { className: "bad", role: "alert" });
  const go = h("button", { className: "primary" }, "Unlock");
  const left = h("p", { className: "dim", "aria-live": "off" });
  const asker = who(q);
  let timer = 0;
  let until = null;
  const form = h("form", { onsubmit: async (e) => {
    e.preventDefault();
    const value = password.value;
    password.value = "";
    error.textContent = "";
    go.disabled = true;
    try {
      await invoke("unlock", { password: value });
      await render();
    } catch (err) {
      error.textContent = String(err);
      password.focus();
    }
    go.disabled = false;
  } },
  h("label", {}, "Password", password), error,
  h("div", { className: "row" },
    h("button", { type: "button", onclick: () => invoke("answer", { id: q.id, answer: "deny" }).then(render, (err) => (error.textContent = String(err))) }, "Deny"),
    h("span", { className: "grow" }), go));
  sheet(["Unlock agentkeys"], [
    asker,
    h("p", {}, "agentkeys is locked and an agent is waiting. If it needs your OK, you are asked next."),
    form,
    h("button", { type: "button", className: "link", onclick: () => invoke("show_main") }, "Forgot password?"),
  ], [left], { label: "Unlock" });
  const before = leave;
  leave = () => {
    clearInterval(timer);
    before();
  };
  password.focus();
  return (now) => {
    q = now;
    setText(asker.querySelector("b"), callText(q));
    if (q.expires_at === until) return;
    until = q.expires_at;
    clearInterval(timer);
    if (until) timer = countdown(left, until, "Denied");
  };
}

// A window that comes forward is ready for the password.
window.addEventListener("focus", () => {
  if (document.activeElement === document.body) view.querySelector('input[type="password"]')?.focus();
});
listen("changed", render);
render();
