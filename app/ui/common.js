"use strict";

const invoke = window.__TAURI__.core.invoke;
const listen = window.__TAURI__.event.listen;

/** An element. Text only ever goes in as text, never as HTML: much of it
 *  was written by an agent. */
function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k in el && k !== "list") el[k] = v;
    else el.setAttribute(k, v);
  }
  el.append(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
  return el;
}

/** What a pending call is about, for both windows. */
function callText(q) {
  return q.client ? `${q.role} (${q.client})` : q.role;
}

/** A row of answers. They work only after a moment, so that a click or key
 *  meant for something else cannot approve a call. */
const ANSWER_DELAY = 900;
function answers(q, shownAt, onDone) {
  const send = async (answer) => {
    row.querySelectorAll("button").forEach((b) => (b.disabled = true));
    const inTime = await invoke("answer", { id: q.id, answer }).catch(() => false);
    onDone(inTime);
  };
  const early = Date.now() - shownAt < ANSWER_DELAY;
  const yes = (label, answer, cls) =>
    h("button", { type: "button", className: cls, disabled: early, onclick: () => send(answer) }, label);
  const allow = [];
  if (q.window_seconds) allow.push(yes(`Allow for ${Math.round(q.window_seconds / 60)} min`, "window", ""));
  allow.push(yes("Allow once", "once", "primary"));
  const row = h(
    "div",
    { className: "row end" },
    h("button", { type: "button", onclick: () => send("deny") }, "Deny"),
    h("span", { className: "grow" }),
    ...allow,
  );
  if (early) {
    setTimeout(() => allow.forEach((b) => (b.disabled = false)), ANSWER_DELAY - (Date.now() - shownAt));
  }
  return row;
}
