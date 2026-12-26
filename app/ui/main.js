"use strict";

const view = document.getElementById("view");
const notices = document.getElementById("notices");
const dialog = document.getElementById("dialog");
let state = null;
let tab = "secrets";
/** When each question was first shown here, for the delay on its answers. */
const seen = new Map();

/** Addresses come from this list or from the person, never from an agent:
 *  a wrong one would send the secret to someone else. */
const SERVICES = [
  ["Cloudflare", "cloudflare", "https://api.cloudflare.com/client/v4", { type: "bearer" }],
  ["DigitalOcean", "digitalocean", "https://api.digitalocean.com/v2", { type: "bearer" }],
  ["GitHub", "github", "https://api.github.com", { type: "bearer" }],
  ["GitLab", "gitlab", "https://gitlab.com/api/v4", { type: "header", name: "PRIVATE-TOKEN" }],
  ["Linear", "linear", "https://api.linear.app", { type: "header", name: "Authorization" }],
  ["Neon", "neon", "https://console.neon.tech/api/v2", { type: "bearer" }],
  ["Netlify", "netlify", "https://api.netlify.com/api/v1", { type: "bearer" }],
  ["OpenAI", "openai", "https://api.openai.com/v1", { type: "bearer" }],
  ["OpenRouter", "openrouter", "https://openrouter.ai/api/v1", { type: "bearer" }],
  ["Render", "render", "https://api.render.com/v1", { type: "bearer" }],
  ["Resend", "resend", "https://api.resend.com", { type: "bearer" }],
  ["Sentry", "sentry", "https://sentry.io/api/0", { type: "bearer" }],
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

async function refresh() {
  state = await invoke("overview");
  render();
}

function render() {
  document.querySelectorAll("nav [data-tab]").forEach((b) => {
    if (b.dataset.tab === tab) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  });
  const pause = document.getElementById("pause");
  pause.textContent = state.paused ? "Resume agents" : "Pause all agents";
  pause.disabled = !state.ready;
  renderNotices();
  if (tab === "activity") return activityTab();
  view.replaceChildren(...{ secrets: secretsTab, roles: rolesTab, settings: settingsTab }[tab]());
}

/* ---- notices ---- */

function notice(...children) {
  return h("div", { className: "notice" }, ...children);
}

function renderNotices() {
  const out = [];
  if (state.problem) {
    out.push(notice(
      h("p", {}, state.problem),
      !state.ready && h("button", { onclick: () => run(() => invoke("retry")) }, "Try again"),
    ));
  }
  if (state.paused) out.push(notice(h("p", {}, "All agents are paused. They get nothing until you resume.")));
  if (state.changed_outside) {
    out.push(notice(
      h("p", {}, h("b", {}, "Your settings file was changed outside this app.")),
      h("p", {}, "Agents get nothing until you decide. Look through Secrets and Roles below: this is what the file says now. Accept only if you made the change."),
      h("button", { onclick: () => run(() => invoke("accept_outside_change")) }, "I made this change, accept it"),
    ));
  }
  const open = new Set(state.pending.map((q) => q.id));
  for (const id of seen.keys()) if (!open.has(id)) seen.delete(id);
  for (const q of state.pending) {
    if (!seen.has(q.id)) seen.set(q.id, Date.now());
    out.push(q.kind === "call" ? callNotice(q) : accessNotice(q));
  }
  notices.replaceChildren(...out);
}

function callNotice(q) {
  return notice(
    h("p", {}, h("b", {}, callText(q)), " wants to use ", h("b", {}, q.secret), ":"),
    h("pre", {}, q.summary),
    h("p", { className: "dim" }, "Search terms and data the agent sends are not shown here."),
    answers(q, seen.get(q.id), refresh),
  );
}

function accessNotice(q) {
  const role = state.roles.find((r) => r.id === q.role);
  const dismiss = () => run(() => invoke("answer", { id: q.id, answer: "deny" }));
  return notice(
    h("p", {}, h("b", {}, callText(q)), " asks for access to ", h("b", {}, q.service), "."),
    h("pre", {}, q.reason),
    h(
      "div",
      { className: "row" },
      h("button", { onclick: () => secretDialog(null, q) }, "Add a secret"),
      role && h("button", { onclick: () => grantsDialog(role) }, "Change this role"),
      h("span", { className: "grow" }),
      h("button", { onclick: dismiss }, "Done"),
    ),
  );
}

/* ---- secrets ---- */

function secretsTab() {
  const add = h("button", { className: "primary", disabled: !state.ready, onclick: () => secretDialog(null) }, "Add secret");
  const out = [head("Secrets", "The keys your agents may use. An agent never sees the value.", add)];
  if (!state.secrets.length) {
    out.push(h("div", { className: "empty" }, h("p", {}, "No secrets yet. Add the first one, then make a role that may use it.")));
    return out;
  }
  for (const project of [null, ...projects()]) {
    const list = state.secrets.filter((s) => (s.project ?? null) === project);
    if (!list.length) continue;
    out.push(h("h3", {}, project === null ? "Global: any project" : `Only for ${project}`));
    out.push(h("div", {}, list.map(secretRow)));
  }
  return out;
}

function secretRow(s) {
  const users = state.roles.filter((r) => s.name in r.grants).map((r) => r.id);
  return h(
    "div",
    { className: "item" },
    h(
      "div",
      { className: "what" },
      h("div", {}, h("b", {}, s.name), s.description ? ` ${s.description}` : ""),
      h("div", { className: "dim" }, s.base_url),
      h("div", { className: "dim" }, users.length ? `Used by ${users.join(", ")}` : "No role may use it yet"),
    ),
    h("button", { onclick: () => secretDialog(s) }, "Edit"),
  );
}

function secretDialog(s, wanted) {
  const isNew = !s;
  const guess = wanted && SERVICES.find(([label]) => wanted.service.toLowerCase().includes(label.split(" ")[0].toLowerCase()));
  const send = s?.send ?? { type: "bearer" };
  const f = {
    name: input({ value: s?.name ?? "", disabled: !isNew, placeholder: "github" }),
    description: input({ value: s?.description ?? "", placeholder: "Issues and pull requests" }),
    base_url: input({ value: s?.base_url ?? "", placeholder: "https://api.example.com" }),
    value: input({ type: "password", autocomplete: "off", placeholder: isNew ? "" : "Leave empty to keep the stored value" }),
    project: projectInput(s?.project ?? "", "Empty: global"),
    paths: h("textarea", { value: (s?.paths ?? []).join("\n"), spellcheck: false, placeholder: "/repos/.*" }),
    always_ask: h("input", { type: "checkbox", checked: s?.always_ask ?? false }),
    how: select([["bearer", "Authorization: Bearer (most APIs)"], ["header", "Another header"], ["basic", "User name and password"], ["query", "In the address (?key=...)"]], send.type),
    how_name: input({ value: send.name ?? send.username ?? "" }),
    prefix: input({ value: send.prefix ?? "", placeholder: "Nothing" }),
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
    const [, name, url, how] = service;
    if (!f.name.value) f.name.value = freeName(name);
    f.base_url.value = url;
    f.how.value = how.type;
    f.how_name.value = how.name ?? "";
    f.prefix.value = "";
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
      },
      value: value || null,
      isNew,
    });
    f.value.value = "";
  };
  form(isNew ? "Add secret" : `Edit ${s.name}`, "Save", save, [
    wanted?.url && h("p", { className: "dim" }, `The agent gave this address: ${wanted.url}. Check it yourself before you use it: the secret will be sent there.`),
    isNew && h("label", {}, "Service", service),
    h("div", { className: "two" },
      h("label", {}, "Name", f.name),
      h("label", {}, "Project", f.project)),
    h("label", {}, "Secret value", f.value),
    h("label", {}, "API address ", h("span", { className: "dim" }, "The secret is sent only here."), f.base_url),
    h("label", {}, "What it is for ", h("span", { className: "dim" }, "Agents see this."), f.description),
    h("details", {},
      h("summary", {}, "More options"),
      h("label", {}, "How the API expects it", f.how),
      h("div", { className: "two" }, nameLabel, prefixLabel),
      h("label", {}, "Allowed paths ", h("span", { className: "dim" }, "One pattern per line. Empty: every path."), f.paths),
      h("label", { className: "check" }, f.always_ask, "Always ask me, for every role and every call")),
  ], !isNew && {
    label: "Delete secret",
    sure: "Delete it now",
    act: () => invoke("delete_secret", { name: s.name }),
  });
}

function freeName(base) {
  let name = base;
  for (let n = 2; state.secrets.some((s) => s.name === name); n++) name = `${base}-${n}`;
  return name;
}

/* ---- roles ---- */

function rolesTab() {
  const add = h("button", { className: "primary", disabled: !state.ready, onclick: () => roleDialog() }, "Add role");
  const out = [head("Roles", "One role for each agent job in a project. An agent gets exactly what its role allows.", add)];
  if (!state.roles.length) {
    out.push(h("div", { className: "empty" }, h("p", {}, "No roles yet. Example: project shop, role builder.")));
    return out;
  }
  for (const project of [...new Set(state.roles.map((r) => r.project))].sort()) {
    out.push(h("h3", {}, project), h("div", {}, state.roles.filter((r) => r.project === project).map(roleRow)));
  }
  return out;
}

function roleRow(r) {
  const words = { off: "", ask: "ask", allow: "yes" };
  const parts = Object.entries(r.grants).map(([name, g]) => {
    const bits = [words[g.read] && `read ${words[g.read]}`, words[g.write] && `change ${words[g.write]}`].filter(Boolean);
    return bits.length ? `${name} (${bits.join(", ")})` : null;
  }).filter(Boolean);
  return h(
    "div",
    { className: "item" },
    h("div", { className: "what" },
      h("div", {}, h("b", {}, r.name)),
      h("div", { className: "dim", title: parts.join("\n") }, parts.length ? parts.join(", ") : "No access")),
    h("button", { onclick: () => grantsDialog(r) }, "Access"),
    h("button", { onclick: () => tokenDialog(r) }, "Connect"),
  );
}

/** The access table of a role: one line for each secret it could have. */
function grantsTable(project, grants) {
  const box = h("div");
  const now = structuredClone(grants);
  const draw = (projectName) => {
    const list = state.secrets.filter((s) => !s.project || s.project === projectName);
    for (const name of Object.keys(now)) if (!list.some((s) => s.name === name)) delete now[name];
    if (!list.length) {
      box.replaceChildren(h("p", { className: "dim" }, "There is no secret for this project yet. You can set access later."));
      return;
    }
    const level = (name, what) => {
      const el = select(LEVELS, now[name]?.[what] ?? "off");
      el.setAttribute("aria-label", `${name}: ${what}`);
      el.addEventListener("change", () => {
        now[name] = { read: "off", write: "off", ...now[name], [what]: el.value };
      });
      return el;
    };
    box.replaceChildren(
      h("div", { className: "row" }, h("span", { className: "dim" }, "Set all:"),
        KINDS.map(([label, g, title]) => h("button", { type: "button", className: "link", title, onclick: () => {
          for (const s of list) now[s.name] = { ...g };
          draw(projectName);
        } }, label))),
      h("table", {},
        h("thead", {}, h("tr", {}, h("th", {}, "Secret"), h("th", {}, "Read"), h("th", {}, "Change"))),
        h("tbody", {}, list.map((s) => h("tr", {},
          h("td", {}, s.name, s.always_ask && h("div", { className: "dim" }, "Always asks you")),
          h("td", {}, level(s.name, "read")),
          h("td", {}, level(s.name, "write")))))),
      h("p", { className: "dim" }, "Read: look things up (GET). Change: create, edit and delete (POST, PUT, PATCH, DELETE)."),
    );
  };
  draw(project);
  const result = () => Object.fromEntries(Object.entries(now).filter(([, g]) => g.read !== "off" || g.write !== "off"));
  return { box, draw, result };
}

function roleDialog() {
  const project = projectInput("", "shop");
  const name = input({ placeholder: "builder" });
  const table = grantsTable("", {});
  project.addEventListener("input", () => table.draw(project.value.trim()));
  form("Add role", "Add role", async () => {
    const [p, n] = [project.value.trim(), name.value.trim()];
    const token = await invoke("add_role", { project: p, name: n, grants: table.result() });
    return () => connectDialog(`${p}/${n}`, token);
  }, [
    h("div", { className: "two" }, h("label", {}, "Project", project), h("label", {}, "Role", name)),
    h("label", {}, "Access"),
    table.box,
  ]);
}

function grantsDialog(r) {
  const table = grantsTable(r.project, r.grants);
  form(`Access of ${r.id}`, "Save", () => invoke("set_grants", { id: r.id, grants: table.result() }), [
    h("p", { className: "dim" }, "Changes work at once, also for agents that are already connected."),
    table.box,
  ], { label: "Delete role", sure: "Delete it now", act: () => invoke("delete_role", { id: r.id }) });
}

function tokenDialog(r) {
  form(`Connect an agent as ${r.id}`, "Make a new token", async () => {
    const token = await invoke("new_role_token", { id: r.id });
    return () => connectDialog(r.id, token);
  }, [
    h("p", {}, "A role's token is shown only once. To connect another agent, make a new token."),
    h("p", {}, "The old token stops working at once, so every agent that uses this role must be connected again."),
  ]);
}

function connectDialog(id, token) {
  const url = state.url;
  const auth = `Bearer ${token}`;
  const json = (o) => JSON.stringify(o, null, 2);
  const ways = [
    ["Claude Code (also inside T3 Code)", "Run this in the project folder:",
      `claude mcp add --transport http agentkeys ${url} --header "Authorization: ${auth}"`],
    ["Codex (also inside T3 Code)", "Put this in .codex/config.toml in the project folder. Codex must trust the project.",
      `[mcp_servers.agentkeys]\nurl = "${url}"\nhttp_headers = { Authorization = "${auth}" }\ntool_timeout_sec = 150`],
    ["OpenCode", "Put this in opencode.json in the project folder:",
      json({ mcp: { agentkeys: { type: "remote", url, oauth: false, headers: { Authorization: auth }, timeout: 150000 } } })],
    ["Antigravity", "Put this in .agents/mcp_config.json in the project folder:",
      json({ mcpServers: { agentkeys: { serverUrl: url, headers: { Authorization: auth } } } })],
    ["Kimi", "Run this. Kimi then uses this role in every project:",
      `kimi mcp add --transport http --header "Authorization:${auth}" agentkeys ${url}`],
    ["Another agent", "Most agents take this MCP setting:",
      json({ mcpServers: { agentkeys: { type: "http", url, headers: { Authorization: auth } } } })],
  ];
  const text = h("pre");
  const how = h("p");
  const git = h("p", { className: "dim" }, "Add this file to .gitignore: it contains the role's token.");
  const pick = select(ways.map(([label], i) => [String(i), label]), "0");
  const show = () => {
    const [label, hint, code] = ways[pick.value];
    how.textContent = hint;
    text.textContent = code;
    git.hidden = !/config|json/.test(hint);
    copy.textContent = "Copy";
    text.setAttribute("aria-label", label);
  };
  const copy = h("button", { type: "button", onclick: async () => {
    try {
      await navigator.clipboard.writeText(text.textContent);
      copy.textContent = "Copied";
    } catch {
      getSelection().selectAllChildren(text);
      copy.textContent = "Selected: press Ctrl+C";
    }
  } }, "Copy");
  pick.addEventListener("change", show);
  show();
  form(`Connect an agent as ${id}`, "Done", async () => {}, [
    h("p", {}, "Copy this now. The token is shown only once."),
    h("label", {}, "Agent", pick),
    how, text, h("div", { className: "row" }, copy), git,
  ], null, false);
}

/* ---- activity ---- */

const DECISIONS = {
  approved: "You allowed it", auto: "Allowed by role", windowed: "Within your 15 min",
  denied: "You denied it", timeout: "No answer", refused: "Not allowed", failed: "Could not ask",
};

async function activityTab() {
  const events = await invoke("activity").catch(() => []);
  if (tab !== "activity") return;
  view.replaceChildren(
    head("Activity", "The last 200 calls. Values, search terms and sent data are never recorded."),
    events.length
      ? h("table", {},
        h("thead", {}, h("tr", {}, ["Time", "Role", "Secret", "Call", "Decision"].map((t) => h("th", {}, t)))),
        h("tbody", {}, events.map((e) => h("tr", {},
          h("td", {}, new Date(e.created_at).toLocaleString([], { dateStyle: "short", timeStyle: "short" })),
          h("td", {}, e.session ?? "", h("div", { className: "dim" }, e.client ?? "")),
          h("td", {}, e.preset),
          h("td", { className: "wrap" }, e.summary),
          h("td", {}, DECISIONS[e.decision] ?? "Waiting")))))
      : h("div", { className: "empty" }, h("p", {}, "No agent has used a secret yet.")),
  );
}

/* ---- settings ---- */

function settingsTab() {
  const auto = h("input", { type: "checkbox", checked: state.autostart, onchange: () => run(() => invoke("set_autostart", { on: auto.checked })) });
  return [
    head("Settings"),
    h("label", { className: "check" }, auto, "Start agentkeys when I log in"),
    h("p", { className: "dim" }, "Agents can use your secrets only while agentkeys runs. Closing this window keeps it running in the tray."),
    h("h3", {}, "Where things are"),
    h("p", {}, "Secret values: in this computer's credential store, under the name agentkeys."),
    h("p", {}, "Roles and activity: ", h("code", {}, state.folder)),
    h("p", {}, "Agents connect to: ", h("code", {}, state.url)),
    h("p", { className: "dim" }, `agentkeys ${state.version}, built on mcp-warden (Apache-2.0)`),
  ];
}

/* ---- pieces ---- */

function head(title, text, action) {
  return h("div", { className: "row" },
    h("div", { className: "grow" }, h("h2", {}, title), text && h("p", { className: "dim" }, text)), action);
}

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
  let list = document.getElementById("projects");
  if (!list) document.body.append((list = h("datalist", { id: "projects" })));
  list.replaceChildren(...projects().map((p) => h("option", { value: p })));
  return el;
}

/** A dialog with one main action. `act` may return what to open next.
 *  `remove` adds a delete button that asks once more. */
function form(title, action, act, body, remove, cancel = true) {
  const error = h("p", { className: "bad", role: "alert" });
  const go = h("button", { className: "primary" }, action);
  const attempt = async (button, fn) => {
    error.textContent = "";
    button.disabled = true;
    try {
      const next = await fn();
      dialog.close();
      await refresh();
      if (typeof next === "function") next();
    } catch (e) {
      error.textContent = String(e);
      button.disabled = false;
    }
  };
  let sure = false;
  const del = remove && h("button", { type: "button", className: "danger", onclick: () => {
    if (sure) return attempt(del, remove.act);
    sure = true;
    del.textContent = remove.sure;
  } }, remove.label);
  dialog.replaceChildren(h("form", { onsubmit: (e) => {
    e.preventDefault();
    attempt(go, act);
  } },
  h("h2", {}, title), ...body.filter(Boolean), error,
  h("div", { className: "row end" }, del, h("span", { className: "grow" }),
    cancel && h("button", { type: "button", onclick: () => dialog.close() }, "Cancel"), go)));
  if (!dialog.open) dialog.showModal();
}

async function run(fn) {
  try {
    await fn();
  } catch (e) {
    notices.prepend(notice(h("p", { className: "bad" }, String(e))));
    return;
  }
  await refresh();
}

/** Nothing typed or shown in a dialog stays behind after it closes. */
dialog.addEventListener("close", () => dialog.replaceChildren());

document.querySelectorAll("nav [data-tab]").forEach((b) => b.addEventListener("click", () => {
  tab = b.dataset.tab;
  render();
}));
document.getElementById("pause").addEventListener("click", () => run(() => invoke("set_paused", { paused: !state.paused })));
listen("changed", refresh);
refresh();
