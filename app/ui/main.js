"use strict";

const shell = document.getElementById("shell");
const view = document.getElementById("view");
const notices = document.getElementById("notices");
const panel = document.getElementById("panel");
const commands = document.getElementById("commands");
const searchBox = document.getElementById("search");
let state = null;
let tab = "secrets";
/** The tab the page is built for. */
let built = null;
let query = "";
/** Long lists are drawn in pages: how many rows are wanted. */
const PAGE = 100;
let shownRows = PAGE;
/** The notices on the page by key, kept so they are not rebuilt. */
const shownNotices = new Map();
let failure = "";
/** The overview the page was last drawn from. */
let last = null;
/** Roles whose tokens an accepted outside change replaced, and those that
 *  got a new one since. */
let reconnect = [];
const reconnected = new Set();

/** Addresses come from this list or from the person, never from an agent:
 *  a wrong one would send the secret to someone else. */
const SERVICES = [
  ["Anthropic", "anthropic", "https://api.anthropic.com", { type: "header", name: "x-api-key" }, { headers: { "anthropic-version": "2026-10-21" } }],
  ["Cloudflare", "cloudflare", "https://api.cloudflare.com/client/v4", { type: "bearer" }],
  ["DigitalOcean", "digitalocean", "https://api.digitalocean.com/v2", { type: "bearer" }],
  ["GitHub", "github", "https://api.github.com", { type: "bearer" }],
  ["GitLab", "gitlab", "https://gitlab.com/api/v4", { type: "header", name: "PRIVATE-TOKEN" }],
  ["Linear", "linear", "https://api.linear.app", { type: "header", name: "Authorization" }],
  ["Neon", "neon", "https://console.neon.tech/api/v2", { type: "bearer" }],
  ["Netlify", "netlify", "https://api.netlify.com/api/v1", { type: "bearer" }],
  ["Notion", "notion", "https://api.notion.com", { type: "bearer" }, { headers: { "Notion-Version": "2026-12-01" } }],
  ["OpenAI", "openai", "https://api.openai.com/v1", { type: "bearer" }],
  ["OpenRouter", "openrouter", "https://openrouter.ai/api/v1", { type: "bearer" }],
  ["Render", "render", "https://api.render.com/v1", { type: "bearer" }],
  ["Resend", "resend", "https://api.resend.com", { type: "bearer" }],
  ["Sentry", "sentry", "https://sentry.io/api/0", { type: "bearer" }],
  ["Stripe", "stripe", "https://api.stripe.com", { type: "bearer" }, { form: true }],
  ["Supabase (management)", "supabase", "https://api.supabase.com", { type: "bearer" }],
  ["Vercel", "vercel", "https://api.vercel.com", { type: "bearer" }],
];

const LEVELS = [["off", "No"], ["ask", "Ask me"], ["allow", "Yes"]];
const KINDS = [
  ["Reader", { read: "allow", write: "off" }, "Reads freely, changes nothing"],
  ["Builder", { read: "allow", write: "ask" }, "Reads freely, asks you before each change"],
  ["Careful", { read: "ask", write: "ask" }, "Asks you for everything"],
  ["Trusted", { read: "allow", write: "allow" }, "Never asks you"],
  ["Nothing", { read: "off", write: "off" }, "No access"],
];
const STAY = [[60, "1 hour"], [480, "8 hours"], [1440, "24 hours"], [7200, "5 days"]];

const PAGES = {
  secrets: ["Secrets", "The keys your agents may use. An agent never sees a value.", secretsPage],
  roles: ["Roles", "One role for each agent job in a project. An agent gets only what its role allows.", rolesPage],
  activity: ["Activity", "The last 200 calls. Values, search terms and sent data are never recorded.", activityPage],
  settings: ["Settings", "Locking, your password and where things are.", settingsPage],
};

/* ---- the page ---- */

let asked = 0;
let expiry = 0;

async function refresh() {
  const n = ++asked;
  const next = await invoke("overview");
  if (n !== asked) return;
  state = next;
  clearTimeout(expiry);
  const left = new Date(state.unlocked_until ?? 0) - Date.now();
  if (left > 0) expiry = setTimeout(refresh, left + 500);
  const now = JSON.stringify(state);
  const same = now === last;
  last = now;
  const open = state.ready && state.vault === "unlocked";
  if (!open) {
    if (same) return;
    // Nothing typed or listed stays in the page while it is locked.
    closePanel();
    shell.hidden = true;
    view.replaceChildren();
    notices.replaceChildren();
    searchBox.replaceChildren();
    for (const key of shownNotices.keys()) dropNotice(key);
    built = null;
    query = failure = "";
    showLock(state);
    return;
  }
  hideLock();
  shell.hidden = false;
  if (!same || built !== tab) render();
  // The activity is not part of the overview.
  else if (tab === "activity") update();
}

/** What each element was last drawn from. */
const drawn = new WeakMap();
function changed(el, what) {
  const now = JSON.stringify(what);
  if (drawn.get(el) === now) return false;
  drawn.set(el, now);
  return true;
}

/** The page, built once for each tab and then only updated, so that a
 *  change does not take away what is being typed. */
let update = () => {};

function render() {
  const focused = document.activeElement?.dataset?.key;
  document.querySelectorAll("nav [data-tab]").forEach((b) => {
    if (b.dataset.tab === tab) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  });
  setText(document.getElementById("until"), state.unlocked_until ? `Unlocked until ${when(state.unlocked_until)}` : "");
  if (built !== tab) {
    built = tab;
    shownRows = PAGE;
    query = failure = "";
    const [title, subtitle, page] = PAGES[tab];
    document.getElementById("title").textContent = title;
    document.getElementById("subtitle").textContent = subtitle;
    view.replaceChildren();
    drawn.delete(view);
    searchBox.replaceChildren();
    update = page();
  }
  renderCommands();
  renderNotices();
  update();
  if (focused && !panel.open && !document.activeElement?.dataset?.key) focusKey(focused);
}

function focusKey(key) {
  [...document.querySelectorAll("[data-key]")].find((el) => el.dataset.key === key)?.focus({ preventScroll: true });
}

function command(key, iconName, label, onclick, props = {}) {
  return h("button", { type: "button", className: "command", "data-key": `cmd:${key}`, onclick, ...props }, icon(iconName), label);
}

function renderCommands() {
  if (!changed(commands, [tab, state.paused])) return;
  commands.replaceChildren(...[
    tab === "secrets" && command("add", "plus", "Add secret", () => secretPanel(null)),
    tab === "roles" && command("add", "plus", "Add role", () => rolePanel()),
    tab !== "settings" && command("refresh", "refresh", "Refresh", () => run(async () => {})),
    command("pause", state.paused ? "play" : "pause", state.paused ? "Resume agents" : "Pause agents",
      () => run(() => invoke("set_paused", { paused: !state.paused }))),
    command("lock", "lock", "Lock now", () => run(() => invoke("lock"))),
  ].filter(Boolean));
}

function when(time) {
  const d = new Date(time);
  const today = d.toDateString() === new Date().toDateString();
  return d.toLocaleString([], today ? { timeStyle: "short" } : { weekday: "short", hour: "2-digit", minute: "2-digit" });
}

async function run(fn) {
  failure = "";
  try {
    await fn();
  } catch (e) {
    failure = String(e);
  }
  // Draw again even if nothing changed: a switch may have to go back.
  last = null;
  await refresh();
}

/* ---- notices ---- */

function notice(kind, ...children) {
  return h("div", { className: `notice ${kind}` }, icon(kind === "info" ? "info" : "warn"),
    h("div", { className: "notice-body" }, ...children));
}

function dropNotice(key) {
  const el = shownNotices.get(key);
  el.done?.();
  el.remove();
  shownNotices.delete(key);
}

function renderNotices() {
  const out = new Map();
  let added = false;
  const add = (key, make) => {
    let el = shownNotices.get(key);
    if (!el) {
      shownNotices.set(key, (el = make()));
      added = true;
    }
    out.set(key, el);
    return el;
  };
  const warning = (...children) => () => notice("warning", ...children);
  if (failure) add(`failure ${failure}`, () => notice("error", h("p", {}, failure)));
  if (state.problem) add(`problem ${state.problem}`, warning(h("p", {}, state.problem)));
  if (state.paused) add("paused", warning(h("p", {}, "All agents are paused. They get nothing until you resume.")));
  if (state.port_warning) add("port", portNotice);
  if (state.changed_outside) add("outside", outsideNotice);
  const again = reconnect.filter((id) => state.roles.some((r) => r.id === id));
  if (again.length) add(`again ${again.map((id) => [id, reconnected.has(id)])}`, () => reconnectNotice(again));
  for (const q of state.pending) {
    if (q.kind === "unlock") continue;
    const el = add(`q${q.id}`, () => (q.kind === "call" ? callNotice(q) : accessNotice(q)));
    el.note?.(q);
  }
  let removed = false;
  for (const key of shownNotices.keys()) {
    if (out.has(key)) continue;
    dropNotice(key);
    removed = true;
  }
  // A notice that stays is never moved out and in again: it would lose its
  // scroll position and focus.
  let at = notices.firstChild;
  for (const el of out.values()) {
    if (el === at) at = at.nextSibling;
    else notices.insertBefore(el, at);
  }
  // Answers may have moved under the pointer: make them wait again.
  if (added || removed) armAll();
}

function outsideNotice() {
  return notice("warning",
    h("p", {}, h("b", {}, "Your settings file was changed outside this app.")),
    h("p", {}, "Agents get nothing until you decide. Look through Secrets and Roles: they show what the file says now. Accept only if you made the change."),
    h("p", {}, "If you accept, every agent must be connected again."),
    h("button", { type: "button", "data-key": "accept", onclick: () => run(async () => {
      reconnected.clear();
      reconnect = (await invoke("accept_outside_change")) ?? [];
    }) }, "I made this change, accept it"));
}

function reconnectNotice(ids) {
  let making = false;
  const connect = async (id, button) => {
    // The panel gives the focus back to this button.
    button.focus();
    // A second token would stop the first: ask before that.
    if (reconnected.has(id)) return tokenPanel(id);
    if (making) return;
    making = true;
    try {
      const token = await invoke("new_role_token", { id });
      reconnected.add(id);
      connectPanel(id, token);
    } catch (e) {
      failure = String(e);
    }
    making = false;
    render();
  };
  return notice("warning",
    h("p", {}, h("b", {}, "Connect your agents again.")),
    h("p", {}, "The old tokens do not work any more."),
    h("ul", { className: "reconnect" }, ids.map((id) => h("li", {},
      h("span", {}, id, reconnected.has(id) && h("span", { className: "dim" }, " (new token made)")),
      h("button", { type: "button", "data-key": `connect:${id}`, "aria-label": `Connect ${id}`, onclick: (e) => connect(id, e.currentTarget) },
        "Connect")))),
    h("button", { type: "button", "data-key": "closelist", onclick: () => {
      reconnect = [];
      render();
    } }, "Close this list"));
}

function portNotice() {
  return notice("warning",
    h("p", {}, "Another program used agentkeys' address. If you did not expect this, make new tokens for your roles."),
    h("div", { className: "row" },
      h("button", { type: "button", "data-key": "newtokens", onclick: () => {
        tab = "roles";
        render();
      } }, "Make new tokens"),
      h("button", { type: "button", "data-key": "dismissport", onclick: () => run(() => invoke("dismiss_port_warning")) }, "Dismiss")));
}

function callNotice(q) {
  const terminal = h("p", { className: "dim" }, "You can also answer this in the agent's terminal.");
  const left = h("p", { className: "dim" });
  const row = answers(q, refresh);
  const box = scrollBox([
    h("p", {}, h("b", {}, callText(q)), " wants to use ", h("b", {}, q.secret), ":"),
    agentText(q.summary),
    ...sentData(q),
  ], { row, label: `Question from ${q.role}` });
  const el = notice("info", box, terminal, row, left);
  const timer = countdown(left, q.expires_at, "Denied");
  el.note = (now) => terminal.toggleAttribute("hidden", !now.in_terminal);
  el.done = () => {
    clearInterval(timer);
    box.done();
  };
  return el;
}

function accessNotice(q) {
  const role = state.roles.find((r) => r.id === q.role);
  return notice("info",
    h("p", {}, h("b", {}, callText(q)), " asks for access to ", h("b", {}, q.service), "."),
    agentText(q.reason),
    h("div", { className: "row" },
      h("button", { type: "button", "data-key": `want:${q.id}`, onclick: () => secretPanel(null, q) }, "Add a secret"),
      role && h("button", { type: "button", "data-key": `change:${q.id}`, onclick: () => rolePanel(state.roles.find((r) => r.id === q.role)) }, "Change this role"),
      h("span", { className: "grow" }),
      h("button", { type: "button", "data-key": `done:${q.id}`, onclick: () => run(() => invoke("answer", { id: q.id, answer: "deny" })) }, "Done")));
}

/* ---- lists ---- */

function searchInput(label) {
  const el = input({ type: "search", placeholder: label, "aria-label": label, "data-key": "search" });
  el.addEventListener("input", () => {
    query = el.value.trim().toLowerCase();
    shownRows = PAGE;
    update();
  });
  searchBox.replaceChildren(h("div", { className: "search" }, icon("search"), el));
}

function matches(...texts) {
  return !query || texts.join(" ").toLowerCase().includes(query);
}

function empty(title, text) {
  return h("div", { className: "card empty" }, h("h2", {}, title), h("p", { className: "dim" }, text));
}

/** The button under a list of which only the first rows are drawn. */
function moreRows(all) {
  return all > shownRows && h("button", { type: "button", className: "link wide", "data-key": "more", onclick: () => {
    shownRows += PAGE;
    update();
  } }, `Show more (${all - shownRows} left)`);
}

/** A details list. Each row opens with a click anywhere on it, or with
 *  Enter on its name. Arrow keys move between rows. */
function list(label, columns, rows) {
  const el = h("table", { className: `list ${label}`, "aria-label": label },
    h("thead", {}, h("tr", {}, columns.map((c) => h("th", { scope: "col" }, c)))),
    h("tbody", {}, rows.slice(0, shownRows).map(({ key, open, name, cells }) => {
      const button = h("button", { type: "button", className: "rowname", "data-key": key, title: name[0] }, name[0]);
      return h("tr", { className: "clickable", onclick: () => open(button) },
        h("td", {}, button, name[1]),
        cells.map((c) => h("td", { title: typeof c === "string" ? c : "" }, c)));
    })));
  el.addEventListener("keydown", (e) => {
    const step = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (!step) return;
    const all = [...el.querySelectorAll(".rowname")];
    const next = all[all.indexOf(document.activeElement) + step];
    if (next) {
      e.preventDefault();
      next.focus();
    }
  });
  return h("div", { className: "card table" }, el, moreRows(rows.length));
}

function usedBy(secret) {
  return state.roles.filter((r) => secret in r.grants).map((r) => r.id);
}

function secretsPage() {
  searchInput("Search secrets");
  return () => {
    if (!changed(view, [query, shownRows, state.secrets, state.roles])) return;
    if (!state.secrets.length) {
      view.replaceChildren(empty("No secrets yet", "Start here: add a key with \"Add secret\". Then make a role in Roles and connect your agent to it."));
      return;
    }
    const found = state.secrets
      .filter((s) => matches(s.name, s.description, s.base_url, s.project ?? "global"))
      .sort((a, b) => a.name.localeCompare(b.name));
    view.replaceChildren(found.length
      ? list("Secrets", ["Name", "Scope", "Address", "Used by"], found.map((s) => ({
        key: `secret:${s.name}`,
        open: () => secretPanel(state.secrets.find((x) => x.name === s.name)),
        name: [s.name, (s.description || s.always_ask || s.has_value === false) && h("div", { className: "sub", title: s.description ?? "" },
          s.has_value === false && h("span", { className: "tag" }, "Enter value again"),
          s.always_ask && h("span", { className: "tag" }, "Always asks"), s.description)],
        cells: [s.project ?? "Global", s.base_url, usedBy(s.name).join(", ") || "No role yet"],
      })))
      : empty("Nothing found", "No secret matches your search."));
  };
}

function accessSummary(r) {
  const words = { off: "", ask: "ask", allow: "yes" };
  return Object.entries(r.grants).map(([name, g]) => {
    const bits = [words[g.read] && `read ${words[g.read]}`, words[g.write] && `change ${words[g.write]}`].filter(Boolean);
    return bits.length ? `${name} (${bits.join(", ")})` : null;
  }).filter(Boolean).join(", ") || "No access";
}

function rolesPage() {
  searchInput("Search roles");
  return () => {
    if (!changed(view, [query, shownRows, state.roles])) return;
    if (!state.roles.length) {
      view.replaceChildren(empty("No roles yet", "A role says which keys an agent may use. Example: project shop, role builder."));
      return;
    }
    const found = state.roles
      .filter((r) => matches(r.id, accessSummary(r)))
      .sort((a, b) => a.id.localeCompare(b.id));
    view.replaceChildren(found.length
      ? list("Roles", ["Name", "Project", "Access", "Terminal answers"], found.map((r) => ({
        key: `role:${r.id}`,
        open: () => rolePanel(state.roles.find((x) => x.id === r.id)),
        name: [r.name],
        cells: [r.project, accessSummary(r), r.terminal ? "On" : "Off"],
      })))
      : empty("Nothing found", "No role matches your search."));
  };
}

/* ---- activity ---- */

const DECISIONS = {
  approved: "You allowed it", auto: "Allowed by role", windowed: "Within your 15 min",
  denied: "You denied it", timeout: "No answer", refused: "Not allowed", failed: "Could not ask",
};
const ANSWERED_IN = { app: " in the app", terminal: " in the terminal" };

function decisionText(e) {
  const where = ["approved", "denied"].includes(e.decision) ? (ANSWERED_IN[e.answered_in] ?? "") : "";
  return (DECISIONS[e.decision] ?? "Waiting") + where;
}

/** At most three lines; the rest shows on hover. */
function clamped(text) {
  return h("div", { className: "clamp", title: text }, text);
}

function activityPage() {
  return async () => {
    const events = await invoke("activity").catch(() => []);
    if (tab !== "activity" || state.vault !== "unlocked" || !changed(view, [shownRows, events])) return;
    view.replaceChildren(events.length
      ? h("div", { className: "card table" }, h("table", { className: "list Activity", "aria-label": "Activity" },
        h("thead", {}, h("tr", {}, ["Time", "Role", "Secret", "Call", "Decision"].map((t) => h("th", { scope: "col" }, t)))),
        h("tbody", {}, events.slice(0, shownRows).map((e) => h("tr", {},
          h("td", {}, new Date(e.created_at).toLocaleString([], { dateStyle: "short", timeStyle: "short" })),
          h("td", {}, clamped(e.session ?? ""), h("div", { className: "sub", title: e.client ?? "" }, e.client ?? "")),
          h("td", {}, clamped(e.preset)),
          h("td", {}, clamped(e.summary)),
          h("td", {}, decisionText(e)))))), moreRows(events.length))
      : empty("Nothing yet", "No agent has used a secret."));
  };
}

/* ---- settings ---- */

function section(title, ...children) {
  return h("section", { className: "card section" }, h("h2", {}, title), ...children);
}

function settingsPage() {
  const until = h("p", { className: "dim" });
  const stay = STAY.map(([minutes, label]) => {
    const radio = h("input", { type: "radio", name: "stay", value: String(minutes), "data-key": `stay:${minutes}`,
      onchange: () => run(() => invoke("set_unlock_minutes", { minutes })) });
    return h("label", { className: "check" }, radio, label);
  });
  const current = passwordInput("current-password");
  const next = passwordInput("new-password");
  const again = passwordInput("new-password");
  const message = h("p", { role: "status" });
  const change = h("button", { "data-key": "change" }, "Change password");
  const password = h("form", { onsubmit: async (e) => {
    e.preventDefault();
    const [old, fresh, repeat] = [current.value, next.value, again.value];
    const say = (text, bad) => {
      message.textContent = text;
      message.className = bad ? "bad" : "good";
    };
    if ([...fresh].length < 10) return say("Use at least 10 characters for the new password.", true);
    if (fresh !== repeat) return say("The two new passwords are not the same.", true);
    current.value = next.value = again.value = "";
    change.disabled = true;
    say("Changing...");
    try {
      await invoke("change_password", { current: old, new: fresh });
      say("Password changed.");
    } catch (err) {
      say(String(err), true);
    }
    change.disabled = false;
  } },
  h("label", {}, "Current password", current),
  h("label", {}, "New password ", h("span", { className: "dim" }, "At least 10 characters, not a common one"), next),
  h("label", {}, "Type the new password again", again),
  message, change);
  const auto = h("input", { type: "checkbox", role: "switch", className: "switch", "data-key": "auto",
    onchange: () => run(() => invoke("set_autostart", { on: auto.checked })) });
  const folder = h("code");
  const url = h("code");
  const version = h("p", { className: "dim" });
  view.replaceChildren(
    section("Lock",
      h("fieldset", {}, h("legend", {}, "Stay unlocked for"), h("div", { className: "choices" }, stay)),
      h("p", { className: "dim" }, "Counted from when you unlock. Closing and starting agentkeys again locks it."),
      until,
      h("button", { type: "button", "data-key": "locknow", onclick: () => run(() => invoke("lock")) }, icon("lock"), "Lock now")),
    section("Password", password),
    section("Start",
      h("label", { className: "check" }, auto, "Start agentkeys when I log in"),
      h("p", { className: "dim" }, "Agents can use your secrets only while agentkeys runs. Closing the window keeps it running in the tray.")),
    section("Where things are",
      h("p", {}, "Secret values: encrypted, in this computer's credential store, under the name agentkeys."),
      h("p", {}, "Roles and activity: ", folder),
      h("p", {}, "Agents connect to: ", url),
      version));
  return () => {
    setText(until, state.unlocked_until ? `Unlocked until ${when(state.unlocked_until)}.` : "");
    for (const label of stay) {
      const radio = label.querySelector("input");
      radio.checked = Number(radio.value) === state.unlock_minutes;
    }
    auto.checked = state.autostart;
    setText(folder, state.folder);
    setText(url, state.url);
    setText(version, `agentkeys ${state.version}, built on mcp-warden (Apache-2.0)`);
  };
}

/* ---- the side panel ---- */

/** Where the focus goes when the panel closes. */
let returnTo = null;

function openPanel(title, { body, footer, onSubmit }) {
  if (!panel.open) {
    const from = document.activeElement;
    returnTo = { el: from, key: from?.dataset?.key };
  }
  const close = h("button", { type: "button", className: "icononly", "aria-label": "Close", onclick: closePanel }, icon("close"));
  const form = h("form", { onsubmit: (e) => {
    e.preventDefault();
    onSubmit?.();
  } },
  h("div", { className: "panel-head" }, h("h2", { id: "panel-title" }, title), close),
  h("div", { className: "panel-body" }, ...body.filter(Boolean)),
  footer && h("div", { className: "panel-foot" }, ...footer.filter(Boolean)));
  panel.replaceChildren(form);
  panel.setAttribute("aria-labelledby", "panel-title");
  if (!panel.open) panel.showModal();
  const first = panel.querySelector(".panel-body :is(input, select, textarea):not(:disabled)");
  (first ?? close).focus();
}

function closePanel() {
  if (panel.open) panel.close();
  // Nothing typed or shown in a panel stays behind.
  panel.replaceChildren();
}

panel.addEventListener("close", () => {
  if (panel.open) return;
  panel.replaceChildren();
  if (returnTo?.el?.isConnected) returnTo.el.focus();
  else if (returnTo?.key) focusKey(returnTo.key);
});

/** A panel with one main action and, maybe, a delete that asks once more. */
function editPanel(title, { action, act, body, remove }) {
  const error = h("p", { className: "bad", role: "alert" });
  const attempt = async (button, fn) => {
    error.textContent = "";
    button.disabled = true;
    try {
      const next = await fn();
      if (!panel.contains(button)) return;
      if (typeof next === "function") {
        await refresh();
        next();
      } else {
        closePanel();
        await refresh();
        focusKey(returnTo?.key);
        // What was opened may be gone now.
        if (document.activeElement === document.body) focusKey("cmd:add");
      }
    } catch (e) {
      error.textContent = String(e);
      button.disabled = false;
      error.scrollIntoView({ block: "nearest" });
    }
  };
  const go = h("button", { className: "primary" }, action);
  const cancel = h("button", { type: "button", onclick: closePanel }, "Cancel");
  const del = remove && h("button", { type: "button", className: "danger", onclick: () => {
    normal.hidden = true;
    confirm.hidden = false;
    keep.focus();
  } }, remove.label);
  const normal = h("div", { className: "row" }, go, cancel, h("span", { className: "grow" }), del);
  const keep = h("button", { type: "button", onclick: () => {
    confirm.hidden = true;
    normal.hidden = false;
    del.focus();
  } }, "Keep it");
  const yes = h("button", { type: "button", className: "destroy", onclick: () => attempt(yes, remove.act) }, "Delete it now");
  const confirm = remove && h("div", { className: "confirm", hidden: true },
    h("p", {}, remove.warning), h("div", { className: "row" }, yes, keep));
  openPanel(title, {
    body: [...body, error],
    footer: [normal, confirm],
    onSubmit: () => attempt(go, act),
  });
}

const headerLines = (headers) => Object.entries(headers ?? {}).map(([name, value]) => `${name}: ${value}`).join("\n");

/** The broker checks the names and values when the secret is saved. */
function parseHeaders(text) {
  const headers = {};
  for (const line of text.split("\n").filter((l) => l.trim())) {
    const at = line.indexOf(":");
    const name = line.slice(0, at).trim();
    if (at < 0 || Object.hasOwn(headers, name)) throw "Write each header as Name: value, each name once.";
    headers[name] = line.slice(at + 1).trim();
  }
  return headers;
}

function secretPanel(s, wanted) {
  const isNew = !s;
  const guess = wanted && SERVICES.find(([label]) => wanted.service.toLowerCase().includes(label.split(" ")[0].toLowerCase()));
  const send = s?.send ?? { type: "bearer" };
  const f = {
    name: input({ value: s?.name ?? "", disabled: !isNew, placeholder: "github", required: true }),
    description: input({ value: s?.description ?? "", placeholder: "Issues and pull requests" }),
    base_url: input({ value: s?.base_url ?? "", placeholder: "https://api.example.com", required: true }),
    value: input({ type: "password", autocomplete: "off", required: isNew || s.has_value === false, placeholder: isNew ? "" : s.has_value === false ? "Enter the value again" : "Leave empty to keep the stored value" }),
    project: projectInput(s?.project ?? "", "Empty: global"),
    paths: h("textarea", { value: (s?.paths ?? []).join("\n"), spellcheck: false, placeholder: "/repos/.*" }),
    always_ask: h("input", { type: "checkbox", checked: s?.always_ask ?? false }),
    how: select([["bearer", "Authorization: Bearer (most APIs)"], ["header", "Another header"], ["basic", "User name and password"], ["query", "In the address (?key=...)"]], send.type),
    how_name: input({ value: send.name ?? send.username ?? "" }),
    prefix: input({ value: send.prefix ?? "", placeholder: "Nothing" }),
    headers: h("textarea", { value: headerLines(s?.headers), spellcheck: false, placeholder: "anthropic-version: 2026-10-21" }),
    form: h("input", { type: "checkbox", checked: s?.form ?? false }),
  };
  const howName = h("span");
  const nameLabel = h("label", {}, howName, f.how_name);
  const prefixLabel = h("label", {}, "Text before the secret", f.prefix);
  const showHow = () => {
    nameLabel.hidden = f.how.value === "bearer";
    prefixLabel.hidden = f.how.value !== "header";
    howName.textContent = { header: "Header name", basic: "User name", query: "Parameter name" }[f.how.value] ?? "";
  };
  f.how.addEventListener("change", showHow);
  showHow();

  const use = (i) => {
    const service = SERVICES[i];
    if (!service) return;
    const [, name, url, how, extra] = service;
    if (!f.name.value) f.name.value = freeName(name);
    f.base_url.value = url;
    f.how.value = how.type;
    f.how_name.value = how.name ?? "";
    f.prefix.value = "";
    f.headers.value = headerLines(extra?.headers);
    f.form.checked = extra?.form ?? false;
    showHow();
  };
  const service = select([["", "Something else"], ...SERVICES.map(([label], i) => [String(i), label])], "");
  service.addEventListener("change", () => use(service.value));
  if (guess) {
    service.value = String(SERVICES.indexOf(guess));
    use(service.value);
  }

  const save = async () => {
    const type = f.how.value;
    const how = { type };
    if (type === "header") Object.assign(how, { name: f.how_name.value.trim(), prefix: f.prefix.value || null });
    if (type === "basic") how.username = f.how_name.value.trim();
    if (type === "query") how.name = f.how_name.value.trim();
    const value = f.value.value;
    await invoke("save_secret", {
      entry: {
        name: f.name.value.trim(),
        description: f.description.value.trim(),
        project: f.project.value.trim() || null,
        base_url: f.base_url.value.trim(),
        paths: f.paths.value.split("\n").map((p) => p.trim()).filter(Boolean),
        always_ask: f.always_ask.checked,
        send: how,
        headers: parseHeaders(f.headers.value),
        form: f.form.checked,
      },
      value: value || null,
      isNew,
    });
    f.value.value = "";
  };

  const users = isNew ? [] : usedBy(s.name);
  editPanel(isNew ? "Add secret" : s.name, {
    action: "Save",
    act: save,
    body: [
      wanted && h("div", { className: "notice info" }, icon("info"), h("div", { className: "notice-body" },
        h("p", {}, `${callText(wanted)} asks for ${wanted.service}.`),
        wanted.url && h("p", {}, "The agent gave this address. Check it yourself before you use it: the secret will be sent there."),
        wanted.url && agentText(wanted.url))),
      isNew && h("label", {}, "Service", service),
      h("div", { className: "two" },
        h("label", {}, "Name", f.name),
        h("label", {}, "Project ", f.project)),
      h("label", {}, "Secret value", f.value),
      h("label", {}, "API address ", h("span", { className: "dim" }, "The secret is sent only here."), f.base_url),
      h("label", {}, "What it is for ", h("span", { className: "dim" }, "Agents see this."), f.description),
      h("label", { className: "check" }, f.always_ask, "Always ask me, for every role and every call"),
      h("p", { className: "dim indent" }, "These questions are asked only in this app, never in a terminal."),
      h("details", {},
        h("summary", {}, "More options"),
        h("label", {}, "How the API expects it", f.how),
        h("div", { className: "two" }, nameLabel, prefixLabel),
        h("label", {}, "Allowed paths ", h("span", { className: "dim" }, "One pattern per line. Empty: every path."), f.paths)),
      h("details", { open: !!(f.headers.value || f.form.checked) },
        h("summary", {}, "Advanced"),
        h("label", {}, "Extra headers ", h("span", { className: "dim" }, "One per line, Name: value. Not encrypted and shown in questions: never put a secret here."), f.headers),
        h("label", { className: "check" }, f.form, "Send request bodies as form data (not JSON)")),
      !isNew && h("h3", {}, "Used by"),
      !isNew && (users.length
        ? h("ul", { className: "plain" }, users.map((id) => h("li", {},
          h("button", { type: "button", className: "link", onclick: () => rolePanel(state.roles.find((r) => r.id === id)) }, id))))
        : h("p", { className: "dim" }, "No role may use it yet.")),
    ],
    remove: !isNew && {
      label: "Delete secret",
      warning: "This deletes the stored value. No role can use it after that.",
      act: () => invoke("delete_secret", { name: s.name }),
    },
  });
}

function freeName(base) {
  let name = base;
  for (let n = 2; state.secrets.some((s) => s.name === name); n++) name = `${base}-${n}`;
  return name;
}

/* ---- roles ---- */

/** The access table of a role: one line for each secret it could have. */
function grantsTable(project, grants) {
  const box = h("div");
  const now = structuredClone(grants);
  const draw = (projectName) => {
    const secrets = state.secrets.filter((s) => !s.project || s.project === projectName);
    for (const name of Object.keys(now)) if (!secrets.some((s) => s.name === name)) delete now[name];
    if (!secrets.length) {
      box.replaceChildren(h("p", { className: "dim" }, "There is no secret for this project yet. You can set access later."));
      return;
    }
    const level = (name, what) => {
      const el = select(LEVELS, now[name]?.[what] ?? "off");
      el.setAttribute("aria-label", `${name}: ${what === "read" ? "read" : "change"}`);
      el.dataset.grant = `${name}:${what}`;
      el.addEventListener("change", () => {
        now[name] = { read: "off", write: "off", ...now[name], [what]: el.value };
      });
      return el;
    };
    box.replaceChildren(
      h("div", { className: "quick", role: "group", "aria-label": "Set all secrets to" }, h("span", { className: "dim" }, "Set all:"),
        KINDS.map(([label, g, title]) => h("button", { type: "button", title, onclick: (e) => {
          for (const s of secrets) now[s.name] = { ...g };
          draw(projectName);
          [...box.querySelectorAll(".quick button")].find((b) => b.textContent === e.target.textContent)?.focus();
        } }, label))),
      h("table", { className: "grants" },
        h("thead", {}, h("tr", {}, ["Secret", "Read", "Change"].map((t) => h("th", { scope: "col" }, t)))),
        h("tbody", {}, secrets.map((s) => h("tr", {},
          h("td", {}, s.name, s.always_ask && h("div", { className: "sub" }, "Always asks you")),
          h("td", {}, level(s.name, "read")),
          h("td", {}, level(s.name, "write")))))),
      h("p", { className: "dim" }, "Read: look things up (GET). Change: create, edit and delete (POST, PUT, PATCH, DELETE)."),
    );
  };
  draw(project);
  const result = () => Object.fromEntries(Object.entries(now).filter(([, g]) => g.read !== "off" || g.write !== "off"));
  return { box, draw, result };
}

function terminalSwitch(on, onChange) {
  const el = h("input", { type: "checkbox", role: "switch", className: "switch", checked: on, id: "terminal" });
  if (onChange) el.addEventListener("change", () => onChange(el));
  const box = h("div", { className: "setting" },
    h("label", { className: "check" }, el, "Answer in the agent's terminal"),
    h("p", { className: "dim" }, "When a role must ask you, you can also answer where the agent runs."),
    h("p", { className: "dim" }, "Asking only in the app is stricter: an agent that controls its own terminal cannot answer there."));
  return { el, box };
}

/** Without a role: add one. */
function rolePanel(r) {
  if (!r) return addRolePanel();
  const table = grantsTable(r.project, r.grants);
  const status = h("p", { className: "dim", role: "status" });
  const terminal = terminalSwitch(r.terminal, async (el) => {
    const on = el.checked;
    el.disabled = true;
    try {
      await invoke("set_role_terminal", { id: r.id, on });
      status.textContent = "Saved.";
      await refresh();
    } catch (e) {
      el.checked = !on;
      status.textContent = String(e);
    }
    el.disabled = false;
  });
  editPanel(r.id, {
    action: "Save access",
    act: () => invoke("set_grants", { id: r.id, grants: table.result() }),
    body: [
      h("button", { type: "button", onclick: () => tokenPanel(r.id) }, icon("key"), "Connect an agent"),
      terminal.box, status,
      h("h3", {}, "Access"),
      h("p", { className: "dim" }, "Changes work at once, also for agents that are already connected."),
      table.box,
    ],
    remove: {
      label: "Delete role",
      warning: "Agents that use this role get nothing after that.",
      act: () => invoke("delete_role", { id: r.id }),
    },
  });
}

function addRolePanel() {
  const project = projectInput("", "shop");
  const name = input({ placeholder: "builder", required: true });
  project.required = true;
  const table = grantsTable("", {});
  const terminal = terminalSwitch(true);
  project.addEventListener("input", () => table.draw(project.value.trim()));
  editPanel("Add role", {
    action: "Add role",
    act: async () => {
      const [p, n] = [project.value.trim(), name.value.trim()];
      const token = await invoke("add_role", { project: p, name: n, grants: table.result() });
      const id = `${p}/${n}`;
      let warning = "";
      if (!terminal.el.checked) {
        // The token is shown only once, so it must appear whatever happens here.
        await invoke("set_role_terminal", { id, on: false }).catch((e) => {
          warning = `Terminal answers are still on: ${e}`;
        });
      }
      return () => connectPanel(id, token, warning);
    },
    body: [
      h("div", { className: "two" }, h("label", {}, "Project", project), h("label", {}, "Role", name)),
      terminal.box,
      h("h3", {}, "Access"),
      table.box,
    ],
  });
}

function tokenPanel(id) {
  editPanel(`Connect an agent as ${id}`, {
    action: "Make a new token",
    act: async () => {
      const token = await invoke("new_role_token", { id });
      return () => connectPanel(id, token);
    },
    body: [
      h("p", {}, "A role's token is shown only once. To connect another agent, make a new token."),
      h("p", {}, "The old token stops working at once, so every agent that uses this role must be connected again."),
    ],
  });
}

function connectPanel(id, token, warning) {
  const url = state.url;
  const auth = `Bearer ${token}`;
  const json = (o) => JSON.stringify(o, null, 2);
  const headers = { Authorization: auth };
  // For the two agents whose config can read the token from an .env file.
  const variable = `AGENTKEYS_TOKEN=${token}`;
  const inProject = true, ownFile = false;
  // Name, where the text goes, the text, whether to say "gitignore" and the
  // .env file that takes the token, for the configs that do not hold it.
  const ways = [
    ["Claude Code (also inside T3 Code)", "Run this in the project folder:",
      `claude mcp add --transport http agentkeys ${url} --header "Authorization: ${auth}"`, ownFile],
    ["Codex (also inside T3 Code)", "Put this in .codex/config.toml in the project folder. Codex must trust the project.",
      `[mcp_servers.agentkeys]\nurl = "${url}"\nhttp_headers = { Authorization = "${auth}" }\ntool_timeout_sec = 150`, inProject],
    ["VS Code (Copilot)", "Save as ~/.copilot/mcp-config.json. This file of yours keeps the token, so all your projects act as this role.",
      json({ mcpServers: { agentkeys: { type: "http", url, headers, tools: ["*"] } } }), ownFile],
    ["Zed", "Run \"zed: open settings file\" and merge this in. Your settings keep the token, so all your projects act as this role.",
      json({ context_servers: { agentkeys: { url, headers } } }), ownFile],
    ["Continue", "Save as .continue/mcpServers/agentkeys.yaml in the project folder:",
      ["name: agentkeys", "version: 0.0.1", "schema: v1", "mcpServers:", "  - name: agentkeys", "    type: streamable-http",
        `    url: ${url}`, "    requestOptions:", "      headers:", "        Authorization: \"Bearer ${{ secrets.AGENTKEYS_TOKEN }}\""].join("\n"),
      ownFile, ".continue/.env"],
    ["Roo Code", "Save as .roo/mcp.json in the project folder:",
      json({ mcpServers: { agentkeys: { type: "streamable-http", url, headers } } }), inProject],
    ["Gemini CLI", "Save as .gemini/settings.json in the project folder:",
      json({ mcpServers: { agentkeys: { httpUrl: url, headers: { Authorization: "Bearer ${AGENTKEYS_TOKEN}" } } } }),
      ownFile, ".gemini/.env"],
    ["OpenCode", "Put this in opencode.json in the project folder:",
      json({ mcp: { agentkeys: { type: "remote", url, oauth: false, headers, timeout: 150000 } } }), inProject],
    ["Antigravity", "Put this in .agents/mcp_config.json in the project folder:",
      json({ mcpServers: { agentkeys: { serverUrl: url, headers } } }), inProject],
    ["Kimi Code", "Put this in .kimi-code/mcp.json in the project folder:",
      json({ mcpServers: { agentkeys: { url, headers } } }), inProject],
    ["Another agent", "Most agents take this MCP setting:",
      json({ mcpServers: { agentkeys: { type: "http", url, headers } } }), inProject],
  ];
  const block = () => h("pre", { tabIndex: 0, className: "code" });
  const copyButton = (source, props) => {
    const button = h("button", { type: "button", ...props, onclick: async () => {
      try {
        await navigator.clipboard.writeText(source.textContent);
        button.textContent = "Copied";
      } catch {
        getSelection().selectAllChildren(source);
        button.textContent = "Selected: press Ctrl+C";
      }
    } });
    return button;
  };
  const text = block();
  const line = block();
  const how = h("p");
  const where = h("p");
  const git = h("p", { className: "dim" }, "Add this file to .gitignore: it contains the role's token.");
  const pick = select(ways.map(([label], i) => [String(i), label]), "0");
  const copy = copyButton(text, { className: "primary" });
  const copyLine = copyButton(line, {});
  const env = h("div", {}, where, line, h("div", { className: "row" }, copyLine));
  const show = () => {
    const [label, hint, code, inFile, envFile] = ways[pick.value];
    how.textContent = hint;
    text.textContent = code;
    git.hidden = !inFile;
    env.hidden = !envFile;
    where.textContent = envFile ? `Then put the token in ${envFile} and keep that file out of git:` : "";
    line.textContent = envFile ? variable : "";
    copy.textContent = "Copy";
    copyLine.textContent = "Copy token line";
    text.setAttribute("aria-label", `Instructions for ${label}`);
    line.setAttribute("aria-label", `Token line for ${label}`);
  };
  pick.addEventListener("change", show);
  show();
  openPanel(`Connect an agent as ${id}`, {
    body: [
      h("div", { className: "notice warning" }, icon("warn"), h("div", { className: "notice-body" },
        h("p", {}, "Copy this now. The token is shown only once."))),
      warning && h("p", { className: "bad", role: "alert" }, warning),
      h("label", {}, "Agent", pick),
      how, text, h("div", { className: "row" }, copy), git, env,
    ],
    footer: [h("div", { className: "row" }, h("button", { type: "button", onclick: closePanel }, "Done"))],
  });
}

/* ---- pieces ---- */

function input(props) {
  return h("input", { type: "text", spellcheck: false, autocapitalize: "off", ...props });
}

function select(options, value) {
  const el = h("select", {}, options.map(([v, label]) => h("option", { value: v }, label)));
  el.value = value;
  return el;
}

function projects() {
  return [...new Set([...state.roles, ...state.secrets].map((x) => x.project).filter(Boolean))].sort();
}

function projectInput(value, placeholder) {
  const el = input({ value, placeholder });
  el.setAttribute("list", "projects");
  let options = document.getElementById("projects");
  if (!options) document.body.append((options = h("datalist", { id: "projects" })));
  options.replaceChildren(...projects().map((p) => h("option", { value: p })));
  return el;
}

document.getElementById("brand-mark").replaceWith(appMark());
document.querySelectorAll("nav [data-tab]").forEach((b) => {
  b.prepend(icon(b.dataset.icon));
  b.addEventListener("click", () => {
    tab = b.dataset.tab;
    render();
  });
});
listen("changed", refresh);
// A computer that slept may have passed the lock time.
window.addEventListener("focus", () => {
  if (state?.unlocked_until && new Date(state.unlocked_until) <= Date.now()) refresh();
});
refresh();
