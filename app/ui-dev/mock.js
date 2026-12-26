"use strict";
/* A made-up backend, so that the screens in app/ui run in a browser. Never
 * shipped. The page's address picks what it starts with:
 *   ?s=new|locked|empty|filled|long   &q=call,terminal,cut,access,unlock,long,read,tiny
 *   &outside=1 (settings changed outside)   &port=1 (port warning) */

(() => {
  const params = new URLSearchParams(location.search);
  const scene = params.get("s") ?? "filled";
  const listeners = [];
  const later = (ms) => new Date(Date.now() + ms).toISOString();
  const bearer = { type: "bearer" };
  const LONG = "a-very-long-name-that-goes-on-and-on-without-any-space-".repeat(3);

  const db = {
    vault: scene === "new" || scene === "locked" ? scene : "unlocked",
    password: "correct horse battery",
    unlock_minutes: 1440,
    unlocked_until: null,
    paused: false,
    changed_outside: params.has("outside"),
    port_warning: params.has("port"),
    autostart: true,
    secrets: [],
    roles: [],
    pending: [],
    events: [],
    calls: [],
    answered: [],
    next: 1,
  };
  if (db.vault === "new") db.password = null;
  if (db.vault === "unlocked") db.unlocked_until = later(1440 * 60000);

  if (scene !== "new" && scene !== "empty") {
    db.secrets = [
      { name: "github", description: "Issues and pull requests", base_url: "https://api.github.com", paths: [], always_ask: false, send: bearer },
      { name: "cloudflare", description: "DNS records of the shop", project: "shop", base_url: "https://api.cloudflare.com/client/v4", paths: ["/zones/.*"], always_ask: true, send: bearer },
      { name: "linear", description: "", has_value: false, base_url: "https://api.linear.app", paths: [], always_ask: false, send: { type: "header", name: "Authorization" } },
    ];
    db.roles = [
      { id: "shop/builder", project: "shop", name: "builder", terminal: true, grants: { github: { read: "allow", write: "ask" }, cloudflare: { read: "ask", write: "ask" } } },
      { id: "shop/reader", project: "shop", name: "reader", terminal: false, grants: { github: { read: "allow", write: "off" } } },
      { id: "blog/writer", project: "blog", name: "writer", terminal: true, grants: {} },
    ];
    const event = (min, session, preset, summary, decision, answered_in = null) =>
      ({ id: min, created_at: later(-min * 60000), session, client: "claude-code 3.1.0", preset, action: "http", summary, decision, outcome: null, answered_in });
    db.events = [
      event(2, "shop/builder", "github", "POST https://api.github.com/repos/me/shop/issues", "approved", "terminal"),
      event(5, "shop/builder", "github", "POST https://api.github.com/repos/me/shop/pulls", "approved", "app"),
      event(7, "shop/builder", "github", "DELETE https://api.github.com/repos/me/shop", "denied", "terminal"),
      event(9, "shop/builder", "cloudflare", "GET https://api.cloudflare.com/client/v4/zones", "windowed"),
      event(31, "shop/reader", "github", "GET https://api.github.com/repos/me/shop/pulls", "auto"),
      event(64, "blog/writer", "github", "DELETE https://api.github.com/repos/me/blog", "refused"),
      event(120, "shop/builder", "github", "PATCH https://api.github.com/repos/me/shop/issues/4", "timeout"),
    ];
  }
  if (scene === "long") {
    db.secrets.push({ name: LONG, description: LONG, project: LONG, base_url: `https://${LONG}.example.com/${LONG}`, paths: [], always_ask: true, send: bearer });
    db.roles.push({ id: `${LONG}/${LONG}`, project: LONG, name: LONG, terminal: true, grants: { [LONG]: { read: "allow", write: "allow" }, github: { read: "ask", write: "ask" } } });
    db.events.unshift({ id: 1000, created_at: later(0), session: `${LONG}/${LONG}`, client: LONG, preset: LONG, summary: `GET https://${LONG}.example.com/${LONG}`, decision: "denied" });
  }

  function question(kind) {
    const base = { id: db.next++, role: "shop/builder", client: "claude-code 3.1.0", asked_at: later(0) };
    const call = {
      ...base, kind: "call", secret: "github",
      summary: "POST https://api.github.com/repos/me/shop/issues",
      data: JSON.stringify({ title: "Checkout fails for guests", body: "Steps:\n1. Add an item\n2. Pay as guest\n\n<img src=x onerror=alert(1)>", labels: ["bug"] }, null, 2),
      data_cut: false, window_seconds: 900, window_scope: "change", expires_at: later(120000), in_terminal: false,
    };
    return {
      call,
      terminal: { ...call, in_terminal: true },
      read: { ...call, summary: "GET https://api.github.com/repos/me/shop/issues?state=open", window_scope: "read",
        data: Array.from({ length: 14 }, (_, i) => `label-${i}`).join("\n") },
      tiny: { ...call, data: null },
      cut: { ...call, data: `{"rows":[${'{"id":1,"note":"text"},'.repeat(200)}`, data_cut: true },
      long: {
        ...call, role: `${LONG}/${LONG}`, client: LONG, secret: LONG, data: LONG.repeat(12), data_cut: true, in_terminal: true,
        summary: `DELETE https://${LONG}.example.com/${LONG.repeat(3)}?q=${LONG}`,
      },
      access: { ...base, kind: "access", service: "Vercel", reason: "I need to read the build logs of the last deploy.", url: "https://api.vercel.example.net" },
      unlock: { ...base, kind: "unlock", expires_at: later(120000) },
    }[kind];
  }
  for (const kind of (params.get("q") ?? "").split(",").filter(Boolean)) db.pending.push(question(kind));

  /** Calls and events on their way; the checks wait for none. */
  let busy = 0;
  const emit = () => {
    busy++;
    setTimeout(() => {
      busy--;
      listeners.forEach((fn) => fn({}));
    }, 0);
  };
  const copy = (x) => JSON.parse(JSON.stringify(x));
  const open = () => {
    if (db.vault !== "unlocked") throw "Unlock agentkeys first";
  };
  const role = (id) => db.roles.find((r) => r.id === id) ?? fail("There is no such role");
  const fail = (text) => {
    throw text;
  };
  const unlockNow = () => {
    db.vault = "unlocked";
    db.unlocked_until = later(db.unlock_minutes * 60000);
    // The waiting agent goes on, and its call is asked next.
    if (db.pending.some((q) => q.kind === "unlock")) {
      db.pending = db.pending.filter((q) => q.kind !== "unlock");
      db.pending.push(question("call"));
    }
  };
  const newToken = () => "ak_" + Array.from(crypto.getRandomValues(new Uint8Array(24)), (b) => b.toString(16).padStart(2, "0")).join("");
  const strong = (p) => {
    if ([...p].length < 10) fail("Use at least 10 characters");
    if (/^(.)\1*$/.test(p) || ["passwordpassword", "1234567890"].includes(p)) fail("This password is too easy to guess. Choose another one.");
    return p;
  };
  const RANK = { unlock: 0, call: 1, access: 2 };
  /** The core's order: unlock, calls, access; oldest first. */
  const inOrder = (list) => [...list].sort((a, b) => RANK[a.kind] - RANK[b.kind] || a.id - b.id);

  const commands = {
    overview: () => {
      const unlocked = db.vault === "unlocked";
      return {
        ready: !params.has("broken"),
        problem: params.has("broken") ? "The credential store did not answer." : null,
        paused: db.paused, changed_outside: db.changed_outside, autostart: db.autostart,
        url: "http://127.0.0.1:47321/mcp",
        folder: "C:\\Users\\you\\AppData\\Roaming\\agentkeys",
        version: "0.2.0",
        vault: db.vault, unlocked_until: unlocked ? db.unlocked_until : null, unlock_minutes: db.unlock_minutes,
        secrets: unlocked ? db.secrets : [], roles: unlocked ? db.roles : [],
        port_warning: db.port_warning,
        pending: inOrder(unlocked ? db.pending : db.pending.filter((q) => q.kind !== "call")),
      };
    },
    activity: () => (open(), db.events),
    create_vault: ({ password }) => {
      if (db.vault !== "new") fail("There is a password already");
      db.password = strong(password);
      unlockNow();
    },
    unlock: ({ password }) => {
      if (password !== db.password) fail("Wrong password");
      unlockNow();
    },
    lock: () => {
      db.vault = "locked";
      db.unlocked_until = null;
    },
    change_password: ({ current, new: next }) => {
      open();
      if (current !== db.password) fail("Wrong password");
      db.password = strong(next);
    },
    set_unlock_minutes: ({ minutes }) => {
      open();
      db.unlock_minutes = minutes;
      db.unlocked_until = later(minutes * 60000);
    },
    reset_vault: () => {
      db.vault = "new";
      db.password = null;
      return db.roles.map((r) => r.id);
    },
    pending: () => commands.overview().pending,
    save_secret: ({ entry, value, isNew }) => {
      open();
      if (!/^[a-z0-9._-]+$/i.test(entry.name)) fail("A name has letters, numbers, - . and _ only");
      if (!entry.base_url.startsWith("https://")) fail("The address must start with https://");
      const at = db.secrets.findIndex((s) => s.name === entry.name);
      if (isNew && at >= 0) fail("There is a secret with this name already");
      if (isNew && !value) fail("Enter the secret value");
      if (at < 0) db.secrets.push(entry);
      else db.secrets[at] = entry;
    },
    delete_secret: ({ name }) => {
      open();
      db.secrets = db.secrets.filter((s) => s.name !== name);
      db.roles.forEach((r) => delete r.grants[name]);
    },
    add_role: ({ project, name, grants }) => {
      open();
      if (!project || !name) fail("Enter a project and a role");
      const id = `${project}/${name}`;
      if (db.roles.some((r) => r.id === id)) fail("There is a role with this name already");
      db.roles.push({ id, project, name, grants, terminal: true });
      return newToken();
    },
    set_grants: ({ id, grants }) => {
      open();
      role(id).grants = grants;
    },
    new_role_token: ({ id }) => (open(), role(id), newToken()),
    delete_role: ({ id }) => {
      open();
      db.roles = db.roles.filter((r) => r.id !== id);
    },
    set_role_terminal: ({ id, on }) => {
      open();
      role(id).terminal = on;
    },
    answer: ({ id, answer }) => {
      const q = db.pending.find((x) => x.id === id);
      if (!q) return false;
      if (q.kind === "call") open();
      db.answered.push({ id, kind: q.kind, answer });
      db.pending = db.pending.filter((x) => x.id !== id);
      return true;
    },
    set_paused: ({ paused }) => {
      open();
      db.paused = paused;
    },
    set_autostart: ({ on }) => {
      open();
      db.autostart = on;
    },
    accept_outside_change: () => {
      open();
      db.changed_outside = false;
      return db.roles.map((r) => r.id);
    },
    dismiss_port_warning: () => {
      db.port_warning = false;
    },
    retry: () => {},
    show_main: () => {},
  };
  const silent = new Set(["overview", "pending", "activity", "show_main"]);

  window.__TAURI__ = {
    core: {
      invoke: (_call, { cmd: name, args = {} }) => new Promise((done, failed) => busy++ >= 0 && setTimeout(() => {
        busy--;
        db.calls.push(name);
        try {
          const result = commands[name] ? commands[name](copy(args)) : fail(`No command ${name}`);
          if (!silent.has(name)) emit();
          done(result === undefined ? null : copy(result));
        } catch (e) {
          failed(String(e));
        }
      }, 5)),
    },
    event: {
      listen: (name, fn) => {
        if (name === "changed") listeners.push(fn);
        return Promise.resolve(() => {});
      },
    },
  };
  window.__mock = {
    db,
    emit,
    get busy() {
      return busy;
    },
    ask: (kind) => {
      db.pending.push(question(kind));
      emit();
    },
  };
})();
