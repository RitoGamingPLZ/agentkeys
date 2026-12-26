"use strict";

const view = document.getElementById("view");
let shown = null;
let timer = 0;
let update = () => {};
let asked = 0;

async function render() {
  const n = ++asked;
  const { pending } = await invoke("overview");
  if (n !== asked) return;
  const q = pending[0];
  if (!q) {
    shown = null;
    clearInterval(timer);
    view.replaceChildren();
    return;
  }
  const id = `${q.kind} ${q.id}`;
  // While a question is open only the count and the terminal note change, and
  // a typed password must stay.
  if (shown !== id) {
    shown = id;
    clearInterval(timer);
    update = { call, access, unlock }[q.kind](q);
  }
  update(q);
  const more = pending.length - 1;
  document.getElementById("more").textContent = more > 0 ? `${more} more waiting` : "";
}

function sheet(title, body, foot) {
  view.replaceChildren(h("main", { className: "sheet" },
    h("div", { className: "sheet-top" }, appMark(), h("span", {}, "agentkeys"),
      h("span", { className: "grow" }), h("span", { id: "more", className: "dim" })),
    h("div", { className: "sheet-body" }, h("h1", {}, ...title), ...body),
    h("div", { className: "sheet-foot" }, ...foot)));
}

function who(q) {
  return h("p", { className: "who" }, "Asked by ", h("b", {}, callText(q)));
}

function call(q) {
  const left = h("p", { className: "dim", "aria-live": "off" });
  const terminal = h("p", { className: "note" }, icon("info"), "You can also answer this in the agent's terminal.");
  sheet(["Use ", h("b", {}, q.secret), "?"], [
    who(q),
    h("h3", {}, "Request"),
    agentText(q.summary, { className: "summary", tabIndex: 0, "aria-label": "Request" }),
    ...sentData(q),
    terminal,
  ], [left, answers(q, render)]);
  timer = countdown(left, q.expires_at, "Denied");
  return (now) => (terminal.hidden = !now.in_terminal);
}

function access(q) {
  sheet(["Access to ", h("b", {}, q.service), "?"], [
    who(q),
    h("h3", {}, "The agent says why"),
    agentText(q.reason, { className: "data", tabIndex: 0 }),
    q.url && h("h3", {}, "Address the agent gave"),
    q.url && agentText(q.url, { className: "summary" }),
    q.url && h("p", { className: "dim" }, "Check this address yourself before you use it."),
  ], [
    h("div", { className: "row" },
      h("button", { type: "button", onclick: () => invoke("answer", { id: q.id, answer: "deny" }).then(render, render) }, "Dismiss"),
      h("span", { className: "grow" }),
      h("button", { type: "button", className: "primary", onclick: () => invoke("show_main") }, "Open agentkeys")),
  ]);
  return () => {};
}

function unlock(q) {
  const password = passwordInput("current-password");
  const error = h("p", { className: "bad", role: "alert" });
  const go = h("button", { className: "primary" }, "Unlock");
  const left = h("p", { className: "dim", "aria-live": "off" });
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
    who(q),
    h("p", {}, "An agent is waiting and agentkeys is locked. If your approval is needed, you are asked next."),
    form,
    h("button", { type: "button", className: "link", onclick: () => invoke("show_main") }, "Forgot password?"),
  ], [left]);
  if (q.expires_at) timer = countdown(left, q.expires_at, "Denied");
  password.focus();
  return () => {};
}

listen("changed", render);
render();
