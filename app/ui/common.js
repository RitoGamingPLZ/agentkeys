"use strict";

/** The window has one command: the core does the rest. */
const invoke = (cmd, args = {}) => window.__TAURI__.core.invoke("call", { cmd, args });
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

/* Our own simple line icons, drawn on a 20 x 20 grid. */
const ICONS = {
  key: "M10 13a3.500 3.500 0 1 1-7 0 3.500 3.500 0 0 1 7 0ZM9 10.500 17 2.500M14.500 5 17 7.500M12 7.500l2 2",
  people: "M7.500 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM2.500 17c0-3 2.200-5 5-5s5 2 5 5M13 3.500a3 3 0 0 1 0 5.400M14.500 12.300c1.900.6 3 2.400 3 4.700",
  activity: "M2 10.500h3.500l2.500-6 4 11 2.500-5H18",
  settings: "M3 5.500h8m4 0h2M3 14.500h2m4 0h8M13 3.500v4M7 12.500v4",
  plus: "M10 4v12M4 10h12",
  refresh: "M16 10a6 6 0 1 1-1.800-4.300M16 3v3.500h-3.500",
  lock: "M5 9h10v8H5zM7 9V6.500a3 3 0 0 1 6 0V9M10 12v2",
  pause: "M7 4.500v11M13 4.500v11",
  play: "M6.500 4.500 15.500 10l-9 5.500Z",
  search: "M8.500 14a5.500 5.500 0 1 0 0-11 5.500 5.500 0 0 0 0 11ZM12.500 12.500 17 17",
  close: "m5 5 10 10M15 5 5 15",
  info: "M10 17.500a7.500 7.500 0 1 0 0-15 7.500 7.500 0 0 0 0 15ZM10 9v4.500M10 6.500v.1",
  warn: "M10 3 18 17H2ZM10 8.500v4M10 14.800v.1",
};

function icon(name) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  const path = document.createElementNS(ns, "path");
  for (const [k, v] of Object.entries({ viewBox: "0 0 20 20", class: "icon", "aria-hidden": "true", focusable: "false" })) {
    svg.setAttribute(k, v);
  }
  path.setAttribute("d", ICONS[name]);
  svg.append(path);
  return svg;
}

function appMark() {
  return h("span", { className: "mark" }, icon("key"));
}

/** Who asks. */
function callText(q) {
  return q.client ? `${q.role} (${q.client})` : q.role;
}

/** Text from an agent, shown in the order it was written: hidden
 *  direction marks cannot turn it around. */
function agentText(text, props = {}) {
  return h("pre", { ...props, className: `agent ${props.className ?? ""}` }, text);
}

/** What the agent sends with a call. */
function sentData(q) {
  if (q.data === null || q.data === undefined) return [h("p", { className: "dim" }, "No data is sent with this call.")];
  return [
    h("h3", {}, "Data being sent"),
    // Above the data, where it is seen without scrolling.
    q.data_cut && h("p", { className: "cut" }, icon("warn"), "Only the first part is shown here. All of it is sent."),
    agentText(q.data, { className: "data" }),
  ];
}

/** Keeps a countdown line up to date. Returns the timer. */
function countdown(el, expiresAt, what) {
  const tick = () => {
    const s = Math.max(0, Math.round((new Date(expiresAt) - Date.now()) / 1000));
    el.textContent = `${what} in ${s} s if you do not answer.`;
  };
  tick();
  return setInterval(tick, 1000);
}

/** A row of answers. The allow buttons work only after a moment, so that a
 *  click or key meant for something else cannot approve a call, and only when
 *  the whole question was on screen (`seen()`, see scrollBox). `arm()` starts
 *  the wait again. */
const ANSWER_DELAY = 900;
function answers(q, onDone) {
  let timer = 0;
  let sent = false;
  let ready = false;
  let shownAll = false;
  const send = async (answer) => {
    sent = true;
    row.querySelectorAll("button").forEach((b) => (b.disabled = true));
    const inTime = await invoke("answer", { id: q.id, answer }).catch(() => false);
    onDone(inTime);
  };
  const yes = (label, answer, className) =>
    h("button", { type: "button", className, disabled: true, "data-answer": answer, onclick: () => send(answer) }, label);
  const allow = [];
  const minutes = Math.round(q.window_seconds / 60);
  if (q.window_seconds) allow.push(yes(`Allow for ${minutes} min`, "window", ""));
  allow.push(yes("Allow once", "once", "primary"));
  const covers = { read: "reading with ", change: "changing with " }[q.window_scope] ?? "";
  const row = h(
    "div",
    { className: "row answers" },
    h("button", { type: "button", "data-answer": "deny", onclick: () => send("deny") }, "Deny"),
    h("span", { className: "grow" }),
    ...allow,
    q.window_seconds && h("p", { className: "dim scope" }, `${minutes} min covers ${covers}${q.secret}, in this agent session only.`),
  );
  const set = () => allow.forEach((b) => (b.disabled = sent || !ready || !shownAll));
  row.arm = () => {
    clearTimeout(timer);
    ready = false;
    set();
    timer = setTimeout(() => {
      ready = true;
      set();
    }, ANSWER_DELAY);
  };
  row.seen = (all) => {
    shownAll = all;
    set();
  };
  row.arm();
  return row;
}

/** A part that scrolls, with a hint while there is more below. With `row`
 *  (the answers), its allow buttons stay off until the end was on screen.
 *  Whenever the size of anything changes, it has to be seen again. */
function scrollBox(content, { row, label, className = "" }) {
  const inner = h("div", { className: "scroll-inner" }, ...content);
  const scroller = h("div", { className: `scroll ${className}`, tabIndex: 0, role: "group", "aria-label": label }, inner);
  const hint = h("p", { className: "more-below", role: "status", hidden: true });
  let size = "";
  let seen = false;
  const check = () => {
    const now = `${scroller.scrollHeight} ${scroller.clientHeight} ${scroller.clientWidth}`;
    if (now !== size) {
      size = now;
      seen = false;
    }
    // Not on screen at all counts as not seen.
    const shown = scroller.clientHeight > 0;
    const end = shown && scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= 2;
    seen ||= end;
    hint.toggleAttribute("hidden", end || !shown);
    setText(hint, row && !seen ? "More below. Scroll to the end to allow." : "More below");
    row?.seen(seen);
  };
  scroller.addEventListener("scroll", check);
  const watch = new ResizeObserver(check);
  watch.observe(scroller);
  watch.observe(inner);
  const box = h("div", { className: "scrollbox" }, scroller, hint);
  box.done = () => watch.disconnect();
  return box;
}

/** Writes only what is new. */
function setText(el, text) {
  if (el.textContent !== text) el.textContent = text;
}

/** A click that brings the window forward must not approve anything. */
function armAll() {
  document.querySelectorAll(".answers").forEach((row) => row.arm?.());
}
window.addEventListener("focus", armAll);
document.addEventListener("visibilitychange", armAll);

/** A password field. The value is cleared by whoever reads it. */
function passwordInput(autocomplete) {
  return h("input", { type: "password", autocomplete, spellcheck: false, required: true });
}
