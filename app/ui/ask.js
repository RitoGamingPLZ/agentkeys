"use strict";

const view = document.getElementById("view");
let shown = null;
let shownAt = 0;
let timer = 0;

async function render() {
  const { pending } = await invoke("overview");
  const q = pending[0];
  if (!q) {
    shown = null;
    clearInterval(timer);
    view.replaceChildren();
    return;
  }
  // Only the count can change while a question is open.
  if (shown === q.id) {
    more(pending.length - 1);
    return;
  }
  shown = q.id;
  shownAt = Date.now();
  clearInterval(timer);
  view.replaceChildren(q.kind === "call" ? call(q) : access(q), h("p", { id: "more", className: "dim" }));
  more(pending.length - 1);
}

function more(n) {
  document.getElementById("more").textContent = n > 0 ? `${n} more waiting` : "";
}

function call(q) {
  const left = h("span", { className: "dim" });
  const tick = () => {
    const s = Math.max(0, Math.round((new Date(q.expires_at) - Date.now()) / 1000));
    left.textContent = `Denied in ${s} s if you do not answer.`;
  };
  tick();
  timer = setInterval(tick, 1000);
  return h(
    "section",
    {},
    h("h2", {}, "Use ", h("b", {}, q.secret), "?"),
    h("p", {}, "Asked by ", h("b", {}, callText(q))),
    h("pre", { className: "call" }, q.summary),
    h("p", { className: "dim" }, "Search terms and data the agent sends are not shown here."),
    answers(q, shownAt, render),
    left,
  );
}

function access(q) {
  return h(
    "section",
    {},
    h("h2", {}, "Access to ", h("b", {}, q.service), "?"),
    h("p", {}, "Asked by ", h("b", {}, callText(q))),
    h("pre", { className: "call" }, q.reason),
    h(
      "div",
      { className: "row end" },
      h("button", { type: "button", onclick: () => invoke("answer", { id: q.id, answer: "deny" }) }, "Dismiss"),
      h("span", { className: "grow" }),
      h("button", { type: "button", className: "primary", onclick: () => invoke("show_main") }, "Open agentkeys"),
    ),
  );
}

listen("changed", render);
render();
