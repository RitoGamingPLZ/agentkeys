"use strict";
/* Takes screenshots and drives the screens in headless Chromium. Needs
 * puppeteer-core and a Chromium, so run it in a container:
 *   NODE_PATH=<puppeteer's node_modules> SHOTS=<folder> node app/ui-dev/check.js
 * NO_SHOTS=1 runs the checks only. It fails when a page has a script error,
 * when a check fails, or when not every check ran. */

const assert = require("node:assert/strict");

// Failed until everything has proved otherwise, whatever goes wrong.
process.exitCode = 1;
const die = (why) => {
  console.error(`CHECKS FAILED: ${why}`);
  process.exit(1);
};
process.on("unhandledRejection", (e) => die(e?.stack ?? e));
process.on("uncaughtException", (e) => die(e?.stack ?? e));
setTimeout(() => die("took more than 5 minutes"), 300000).unref();

const puppeteer = require("puppeteer-core");
const server = require("./serve.js");

const SHOTS = process.env.SHOTS ?? "ui-shots";
const BASE = "http://127.0.0.1:8099";
const MAIN = { width: 980, height: 680 };
const ASK = { width: 460, height: 560 };
const SMALL = { width: 420, height: 440 };
const PASSWORD = "correct horse battery";
/** Each lane is a browser of its own: a page in the background would get no
 *  frames, so no resize events and late timers. */
const LANES = 3;
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const problems = [];
const passed = [];
const checks = [];
const shots = [];
let taken = 0;

async function open(browser, query, { page: name = "index.html", size = MAIN, scheme = "light" } = {}) {
  const page = await browser.newPage();
  page.on("console", (m) => ["error", "warning"].includes(m.type()) && problems.push(`${name}?${query} console: ${m.text()}`));
  page.on("pageerror", (e) => problems.push(`${name}?${query} script error: ${e.message}`));
  page.on("requestfailed", (r) => problems.push(`${name}?${query} failed: ${r.url()}`));
  page.on("dialog", (d) => {
    problems.push(`${query} a script ran from data: ${d.message()}`);
    d.dismiss();
  });
  await page.evaluateOnNewDocument(() => {
    document.addEventListener("securitypolicyviolation", (e) => console.error(`CSP ${e.violatedDirective} ${e.blockedURI}`));
  });
  await page.setViewport(size);
  await page.emulateMediaFeatures([{ name: "prefers-color-scheme", value: scheme }, { name: "prefers-reduced-motion", value: "reduce" }]);
  await page.goto(`${BASE}/${name}?${query}`, { waitUntil: "load" });
  await settle(page);
  return page;
}

/** Wait until the made-up backend has nothing on the way and the page was
 *  drawn twice, so that resizes were seen. */
const settle = (page) => page.evaluate(async () => {
  let quiet = 0;
  while (quiet < 3) {
    await new Promise((done) => setTimeout(done, 10));
    await new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
    quiet = window.__mock.busy ? 0 : quiet + 1;
  }
});

/** Click the button (or other thing) with this text. */
async function click(page, text, scope = "body") {
  const found = await page.evaluate((text, scope) => {
    const el = [...document.querySelector(scope).querySelectorAll("button, summary, label")]
      .find((b) => b.textContent.trim() === text && b.checkVisibility());
    el?.click();
    return Boolean(el);
  }, text, scope);
  assert.ok(found, `nothing to click called "${text}"`);
  await settle(page);
}

/** Type into the field whose label starts with this text. */
async function type(page, label, value) {
  const field = await page.evaluateHandle((label) => [...document.querySelectorAll("label")]
    .find((l) => l.textContent.startsWith(label) && l.checkVisibility())?.querySelector("input, textarea"), label);
  assert.ok(field.asElement(), `no field "${label}"`);
  await field.asElement().evaluate((el) => {
    el.focus();
    el.select();
  });
  await field.asElement().type(value);
}

const text = (page, selector = "body") => page.$eval(selector, (el) => el.innerText);
const db = (page) => page.evaluate(() => window.__mock.db);
const values = (page) => page.evaluate(() => [...document.querySelectorAll('input[type="password"]')].map((i) => i.value));
const invoke = async (page, name, args) => {
  await page.evaluate((name, args) => window.__TAURI__.core.invoke(name, args), name, args);
  await settle(page);
};
/** Change the made-up data and tell the page. */
const change = async (page, fn, arg) => {
  await page.evaluate(fn, arg);
  await page.evaluate(() => window.__mock.emit());
  await settle(page);
};

/** Ask, and at the very moment the answers appear try to allow. */
const clickAtOnce = (page, kind, scope) => page.evaluate((kind, scope) => new Promise((done) => {
  const find = () => document.querySelector(`${scope} [data-answer="once"]`);
  const watch = new MutationObserver(() => {
    const button = find();
    if (!button) return;
    watch.disconnect();
    const off = button.disabled;
    button.click();
    done(off);
  });
  watch.observe(document.body, { childList: true, subtree: true });
  window.__mock.ask(kind);
}), kind, scope);

const allowState = (page, scope = "body") => page.$eval(scope, (el) => ({
  off: [...el.querySelectorAll('[data-answer="once"], [data-answer="window"]')].map((b) => b.disabled),
  hint: el.querySelector(".more-below:not([hidden])")?.textContent ?? null,
}));
const enabled = (page, scope = "body") => page.waitForFunction(
  (scope) => [...document.querySelector(scope).querySelectorAll('[data-answer="once"], [data-answer="window"]')].every((b) => !b.disabled),
  { timeout: 5000 }, scope);
/** Longer than the delay before an allow button works. */
const delay = () => sleep(1100);

async function assertHeld(page, scope = "body") {
  const { off, hint } = await allowState(page, scope);
  assert.deepEqual(off, [true, true], "allow buttons must wait for the end");
  assert.match(hint ?? "", /More below\. Scroll to the end/);
}

/** Nothing but the one scrolling part hides any of the question. */
const hidden = (page, scope) => page.$eval(scope, (el) => [...el.querySelectorAll(".scroll *")]
  .filter((e) => getComputedStyle(e).overflowY !== "visible" && e.scrollHeight > e.clientHeight + 1)
  .map((e) => e.className || e.tagName));

/** The buttons are inside the window. */
const onScreen = (page) => page.evaluate(() => [...document.querySelectorAll(".sheet-foot button, .sheet-foot p")]
  .filter((e) => e.checkVisibility())
  .every((e) => {
    const r = e.getBoundingClientRect();
    return r.top >= 0 && r.left >= 0 && r.bottom <= innerHeight && r.right <= innerWidth;
  }));

async function byWheel(page) {
  const box = await (await page.$(".sheet-body")).boundingBox();
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.wheel({ deltaY: 20000 });
}
async function byKeyboard(page) {
  await page.keyboard.press("Tab");
  assert.ok(await page.evaluate(() => document.activeElement.classList.contains("scroll")), "Tab reaches the question");
  await page.keyboard.press("End");
}
/** Swipes up until the end is there, as a finger would. */
async function byTouch(page) {
  const box = await (await page.$(".sheet-body")).boundingBox();
  const x = box.x + box.width / 2;
  for (let swipe = 0; swipe < 30 && (await allowState(page)).hint; swipe++) {
    await page.touchscreen.touchStart(x, box.y + box.height - 10);
    for (let y = box.y + box.height - 30; y > box.y + 10; y -= 20) await page.touchscreen.touchMove(x, y);
    await page.touchscreen.touchEnd();
    await settle(page);
  }
}

/* ---- screenshots ---- */

function shot(file, query, steps, options = {}) {
  for (const scheme of ["light", "dark"]) {
    shots.push({ name: `${file}-${scheme}`, run: async (browser) => {
      const page = await open(browser, query, { scheme, ...options });
      if (steps) await steps(page);
      // Let the allow buttons become ready.
      if (options.page) await delay();
      const wide = await page.evaluate(() => [...document.querySelectorAll("main, .scroll, .panel-body, body")]
        .filter((el) => el.checkVisibility() && el.scrollWidth > el.clientWidth + 1).map((el) => el.className || el.tagName));
      if (wide.length) problems.push(`${file}: scrolls sideways: ${wide}`);
      await page.screenshot({ path: `${SHOTS}/${file}-${scheme}.png` });
      await page.close();
      taken++;
    } });
  }
}

const tab = (name) => (p) => click(p, name, "nav");
const row = (name) => (p) => click(p, name, "#view");

shot("01-first-start", "s=new");
shot("02-locked", "s=locked&q=unlock");
shot("03-wrong-password", "s=locked", async (p) => {
  await type(p, "Password", "not the password");
  await click(p, "Unlock");
});
shot("03b-weak-password", "s=new", async (p) => {
  await type(p, "Password", "passwordpassword");
  await type(p, "Type it again", "passwordpassword");
  await click(p, "Create password");
});
shot("04-reset-1", "s=locked", (p) => click(p, "Forgot password?"));
shot("05-reset-2", "s=locked", async (p) => {
  await click(p, "Forgot password?");
  await click(p, "Continue");
});
shot("06-secrets-empty", "s=empty");
shot("06b-roles-empty", "s=empty", tab("Roles"));
shot("07-secrets", "s=filled");
shot("08-secret-panel", "s=filled", row("cloudflare"));
shot("09-add-secret", "s=filled", (p) => click(p, "Add secret"));
shot("10-roles", "s=filled", tab("Roles"));
shot("11-role-panel", "s=filled", async (p) => {
  await tab("Roles")(p);
  await row("builder")(p);
});
shot("12-connect", "s=filled", async (p) => {
  await tab("Roles")(p);
  await row("builder")(p);
  await click(p, "Connect an agent");
  await click(p, "Make a new token");
});
shot("13-activity", "s=filled", tab("Activity"));
shot("14-settings", "s=filled", tab("Settings"));
shot("15-notices", "s=filled&q=call,access&outside=1");
shot("15b-reconnect", "s=filled&outside=1", (p) => click(p, "I made this change, accept it"));
shot("15c-port", "s=filled&port=1");
shot("15d-question", "s=filled&q=cut");
shot("16-long-secrets", "s=long");
shot("17-long-panel", "s=long", async (p) => {
  await p.evaluate(() => document.querySelector("tbody tr").click());
  await settle(p);
});
shot("18-long-roles", "s=long", tab("Roles"));
shot("19-long-activity", "s=long", tab("Activity"));
shot("20-problem", "s=filled&broken=1");
for (const kind of ["call", "read", "tiny", "terminal", "cut", "long", "access", "unlock"]) {
  const query = `s=${kind === "unlock" ? "locked" : "filled"}&q=${kind}`;
  shot(`21-ask-${kind}`, query, null, { page: "ask.html", size: ASK });
  shot(`22-ask-small-${kind}`, query, null, { page: "ask.html", size: SMALL });
}

/* ---- checks ---- */

/** One or more checks that share a page of their own. */
function group(name, query, options, fn) {
  checks.push({ name, run: async (browser) => {
    const page = await open(browser, query, options);
    await fn(page);
    await page.close();
  } });
}
function single(name, query, options, fn) {
  declared++;
  group(name, query, options, (page) => check(name, () => fn(page)));
}

/** Every check declared: all of them must pass. */
let declared = 0;
async function check(name, fn) {
  try {
    await fn();
    passed.push(name);
  } catch (e) {
    problems.push(`CHECK ${name}: ${e.message}`);
  }
}

declared += 14;
group("the main flow", "s=new", {}, async (page) => {
  await check("create password: too short, different and too easy are refused", async () => {
    await type(page, "Password", "short");
    await type(page, "Type it again", "short");
    await click(page, "Create password");
    assert.match(await text(page), /at least 10 characters\./);
    await type(page, "Password", PASSWORD);
    await type(page, "Type it again", `${PASSWORD}x`);
    await click(page, "Create password");
    assert.match(await text(page), /not the same/);
    await type(page, "Password", "passwordpassword");
    await type(page, "Type it again", "passwordpassword");
    await click(page, "Create password");
    assert.match(await text(page), /too easy to guess/);
    assert.deepEqual(await values(page), ["", ""]);
  });
  await check("create password opens the app, fields leave the page", async () => {
    await type(page, "Password", PASSWORD);
    await type(page, "Type it again", PASSWORD);
    await click(page, "Create password");
    assert.match(await text(page), /No secrets yet/);
    assert.deepEqual(await values(page), []);
  });
  await check("add secret", async () => {
    await click(page, "Add secret");
    await page.select("#panel select", "2");
    await type(page, "Secret value", "ghp_test_value");
    await click(page, "Save", "#panel");
    assert.equal((await db(page)).secrets[0].base_url, "https://api.github.com");
    assert.match(await text(page, "#view"), /github/);
    assert.equal(await page.$eval("#panel", (p) => p.open || p.childElementCount), 0);
  });
  await check("panel: focus moves in, Escape closes, focus returns, password removed", async () => {
    await page.focus('[data-key="secret:github"]');
    await page.keyboard.press("Enter");
    await settle(page);
    assert.ok(await page.evaluate(() => document.querySelector("#panel").contains(document.activeElement)));
    await page.keyboard.press("Escape");
    await settle(page);
    assert.equal(await page.evaluate(() => document.activeElement.dataset.key), "secret:github");
    assert.deepEqual(await values(page), []);
  });
  await check("add role shows the token once", async () => {
    await click(page, "Roles", "nav");
    await click(page, "Add role");
    await type(page, "Project", "shop");
    await type(page, "Role", "builder");
    await click(page, "Builder", "#panel");
    await click(page, "Add role", "#panel .panel-foot");
    assert.match(await text(page, "#panel pre"), /Authorization: Bearer ak_[0-9a-f]{48}/);
  });
  await check("copy instructions", async () => {
    await click(page, "Copy", "#panel");
    assert.match(await text(page, "#panel"), /Copied/);
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), await page.$eval("#panel pre", (p) => p.textContent));
    await page.select("#panel select", "1");
    assert.match(await text(page, "#panel pre"), /mcp_servers\.agentkeys/);
    await click(page, "Done", "#panel");
    assert.doesNotMatch(await page.evaluate(() => document.body.innerHTML), /ak_[0-9a-f]{20}/);
  });
  await check("change access and the terminal switch", async () => {
    await click(page, "builder", "#view");
    await page.select('[data-grant="github:write"]', "allow");
    await page.click("#terminal");
    await settle(page);
    assert.equal((await db(page)).roles[0].terminal, false);
    await click(page, "Save access", "#panel");
    assert.deepEqual((await db(page)).roles[0].grants.github, { read: "allow", write: "allow" });
    assert.match(await text(page, "#view"), /change yes[\s\S]*Off/);
  });
  await check("settings: stay time, change password, auto start", async () => {
    await click(page, "Settings", "nav");
    await click(page, "5 days");
    assert.equal((await db(page)).unlock_minutes, 7200);
    const changeTo = async (current, next) => {
      await type(page, "Current password", current);
      await type(page, "New password", next);
      await type(page, "Type the new password again", next);
      await click(page, "Change password");
    };
    await changeTo("wrong password here", "another long one");
    assert.match(await text(page), /Wrong password/);
    assert.deepEqual(await values(page), ["", "", ""]);
    await changeTo(PASSWORD, "aaaaaaaaaaaa");
    assert.match(await text(page), /too easy to guess/);
    await changeTo(PASSWORD, "another long one");
    assert.match(await text(page), /Password changed/);
    await click(page, "Start agentkeys when I log in");
    assert.equal((await db(page)).autostart, false);
  });
  await check("lock removes the lists, wrong and right password", async () => {
    await click(page, "Lock now", ".commandbar");
    assert.match(await text(page), /agentkeys is locked/);
    assert.doesNotMatch(await page.evaluate(() => document.body.textContent), /github|builder/);
    await type(page, "Password", PASSWORD);
    await click(page, "Unlock");
    assert.match(await text(page), /Wrong password/);
    assert.deepEqual(await values(page), [""]);
    await type(page, "Password", "another long one");
    await click(page, "Unlock");
    assert.match(await text(page), /Lock now/);
  });
  await check("locking closes an open panel", async () => {
    await click(page, "Secrets", "nav");
    await click(page, "github", "#view");
    await invoke(page, "lock");
    assert.equal(await page.$eval("#panel", (p) => p.open || p.childElementCount), 0);
    await type(page, "Password", "another long one");
    await click(page, "Unlock");
  });
  await check("approve: a click before the delay does nothing, after it approves", async () => {
    assert.equal(await clickAtOnce(page, "tiny", "#notices"), true);
    await settle(page);
    assert.equal((await db(page)).answered.length, 0);
    await enabled(page, "#notices");
    await page.click('#notices [data-answer="once"]');
    await settle(page);
    assert.equal((await db(page)).answered[0].answer, "once");
  });
  await check("the next question in the main window waits again", async () => {
    await page.evaluate(() => window.__mock.ask("tiny"));
    await settle(page);
    await enabled(page, "#notices");
    // A new one arrives: what is under the pointer waits again.
    assert.equal(await page.evaluate(() => new Promise((done) => {
      const watch = new MutationObserver(() => {
        if (document.querySelectorAll("#notices .answers").length < 2) return;
        watch.disconnect();
        done(document.querySelector('#notices [data-answer="once"]').disabled);
      });
      watch.observe(document.getElementById("notices"), { childList: true });
      window.__mock.ask("tiny");
    })), true);
    await click(page, "Deny", "#notices");
    await click(page, "Deny", "#notices");
  });
  await check("delete role and secret ask once more", async () => {
    await click(page, "Roles", "nav");
    await click(page, "builder", "#view");
    await click(page, "Delete role", "#panel");
    assert.equal((await db(page)).roles.length, 1);
    await click(page, "Delete it now", "#panel");
    assert.equal((await db(page)).roles.length, 0);
    await click(page, "Secrets", "nav");
    await click(page, "github", "#view");
    await click(page, "Delete secret", "#panel");
    await click(page, "Delete it now", "#panel");
    assert.equal((await db(page)).secrets.length, 0);
  });
  await check("reset takes two steps", async () => {
    await click(page, "Lock now", ".commandbar");
    await click(page, "Forgot password?");
    await click(page, "Continue");
    assert.equal(await page.evaluate(() => [...document.querySelectorAll("button")].find((b) => b.textContent.startsWith("Delete and")).disabled), true);
    await click(page, "I understand that all stored key values are deleted");
    await click(page, "Delete and reset");
    assert.match(await text(page), /Create your password/);
  });
});

single("a secret without a value says so in the list, also with no description", "s=filled", {}, async (page) => {
  assert.match(await text(page, "#view"), /linear[\s\S]*Enter value again/);
});

single("access: the service is guessed, the agent's address is not filled in", "s=filled&q=access", {}, async (page) => {
  await click(page, "Add a secret", "#notices");
  const address = await page.$eval('#panel input[placeholder="https://api.example.com"]', (i) => i.value);
  assert.equal(address, "https://api.vercel.com");
});

declared += 2;
group("ask window", "s=locked&q=unlock", { page: "ask.html", size: ASK }, async (page) => {
  await check("ask window: unlock, then the next question; early click ignored; then allowed", async () => {
    assert.equal(await page.evaluate(() => document.activeElement.type), "password");
    await page.keyboard.type("nope");
    await page.keyboard.press("Enter");
    await settle(page);
    assert.match(await text(page), /Wrong password/);
    assert.deepEqual(await values(page), [""]);
    await page.keyboard.type(PASSWORD);
    await page.keyboard.press("Enter");
    await settle(page);
    assert.match(await text(page), /Use github\?/);
    assert.ok(await page.evaluate(() => !document.activeElement.dataset.answer));
    await byWheel(page);
    await enabled(page);
    await page.click('[data-answer="window"]');
    await settle(page);
    assert.equal((await db(page)).answered[0].answer, "window");
    assert.equal(await text(page), "");
  });
  await check("ask window: the next question waits again; data stays text", async () => {
    assert.equal(await clickAtOnce(page, "tiny", "#view"), true);
    await settle(page);
    assert.equal((await db(page)).answered.length, 1);
    await page.evaluate(() => window.__mock.ask("terminal"));
    await settle(page);
    assert.match(await text(page), /1 more waiting/);
    await click(page, "Deny");
    assert.match(await text(page), /in the agent's terminal/);
    assert.equal(await page.$("#view img"), null);
    assert.match(await text(page, "pre.data"), /onerror/);
  });
});

/* D: what does not fit must be scrolled through first. */
for (const [size, sizeName] of [[SMALL, "420x440"], [ASK, "460x560"]]) {
  for (const [way, scroll] of [["wheel", byWheel], ["keyboard", byKeyboard], ["touch", byTouch]]) {
    single(`ask ${sizeName}: allow waits until scrolled to the end by ${way}`, "s=filled&q=cut",
      { page: "ask.html", size: { ...size, hasTouch: way === "touch" } }, async (page) => {
        await delay();
        await assertHeld(page);
        assert.ok(await onScreen(page), "the answers are on screen");
        assert.deepEqual(await hidden(page, "#view"), []);
        await page.$eval(".sheet-body", (el) => (el.scrollTop = 40));
        await settle(page);
        await assertHeld(page);
        await page.$eval(".sheet-body", (el) => (el.scrollTop = 0));
        await scroll(page);
        await enabled(page);
        assert.equal((await allowState(page)).hint, null);
      });
  }
  single(`ask ${sizeName}: long names hide nothing and the answers stay on screen`, "s=filled&q=long", { page: "ask.html", size }, async (page) => {
    await delay();
    await assertHeld(page);
    assert.ok(await onScreen(page));
    assert.deepEqual(await hidden(page, "#view"), []);
    await byWheel(page);
    await enabled(page);
  });
  single(`ask ${sizeName}: what fits needs no scrolling`, "s=filled&q=tiny", { page: "ask.html", size }, async (page) => {
    await enabled(page);
    assert.equal((await allowState(page)).hint, null);
  });
}

single("scrolling to the end does not skip the delay", "s=filled", { page: "ask.html", size: SMALL }, async (page) => {
  const off = await page.evaluate(() => new Promise((done) => {
    const watch = new MutationObserver(() => {
      const scroller = document.querySelector(".scroll");
      if (!scroller) return;
      watch.disconnect();
      requestAnimationFrame(() => {
        scroller.scrollTop = scroller.scrollHeight;
        scroller.addEventListener("scroll", () => done(document.querySelector('[data-answer="once"]').disabled), { once: true });
      });
    });
    watch.observe(document.body, { childList: true, subtree: true });
    window.__mock.ask("cut");
  }));
  assert.equal(off, true);
});

single("ask: a resize makes it wait again for the end", "s=filled&q=read", { page: "ask.html", size: { width: 460, height: 900 } }, async (page) => {
  await enabled(page);
  await page.setViewport(SMALL);
  await settle(page);
  await assertHeld(page);
  await byWheel(page);
  await enabled(page);
  await page.setViewport({ width: 460, height: 900 });
  await settle(page);
  await enabled(page);
});

single("main window: a long question must be scrolled to the end, also after a resize", "s=filled&q=cut", {}, async (page) => {
  await delay();
  await assertHeld(page, "#notices");
  assert.deepEqual(await hidden(page, "#notices"), []);
  await page.focus("#notices .scroll");
  await page.keyboard.press("End");
  await enabled(page, "#notices");
  await page.setViewport({ width: 800, height: 520 });
  await settle(page);
  await delay();
  await assertHeld(page, "#notices");
});

single("main window: a short question needs no scrolling", "s=filled&q=tiny", {}, async (page) => {
  await enabled(page, "#notices");
  assert.equal((await allowState(page, "#notices")).hint, null);
});

/* C: the order comes from the core, and an unlock shows at once. */
single("the unlock form replaces a question at once; a typed password stays", "s=filled&q=call,access", { page: "ask.html", size: ASK }, async (page) => {
  assert.match(await text(page), /Use github\?/);
  await page.evaluate(() => (window.__mock.ask("unlock"), window.__TAURI__.core.invoke("lock")));
  await settle(page);
  assert.equal(await page.evaluate(() => document.activeElement.type), "password");
  await page.keyboard.type("half typed");
  await change(page, () => window.__mock.ask("access"));
  assert.match(await text(page), /2 more waiting/);
  // Another agent's unlock takes the place of the first.
  await change(page, () => {
    const q = window.__mock.db.pending.find((x) => x.kind === "unlock");
    q.id = 900;
    q.role = "blog/writer";
  });
  assert.match(await text(page), /blog\/writer/);
  assert.deepEqual(await values(page), ["half typed"]);
  await click(page, "Deny");
  assert.equal((await db(page)).answered.at(-1).id, 900);
  assert.deepEqual(await values(page), []);
});

/* A */
for (const [kind, line] of [["read", "15 min covers reading with github, in this agent session only."], ["call", "15 min covers changing with github, in this agent session only."]]) {
  single(`the window button says what it covers: ${kind}`, `s=filled&q=${kind}`, { page: "ask.html", size: ASK }, async (page) => {
    assert.equal(await page.$eval('[data-answer="window"]', (b) => b.textContent), "Allow for 15 min");
    assert.equal(await page.$eval(".scope", (p) => p.textContent), line);
  });
}

/* E */
single("activity says where an answer came from", "s=filled", {}, async (page) => {
  await click(page, "Activity", "nav");
  const shown = await text(page, "#view");
  assert.match(shown, /You allowed it in the terminal/);
  assert.match(shown, /You allowed it in the app/);
  assert.match(shown, /You denied it in the terminal/);
});

/* J */
single("after a reset every role is listed to connect again", "s=locked", {}, async (page) => {
  await click(page, "Forgot password?");
  assert.match(await text(page), /their old tokens stop working/i);
  await click(page, "Continue");
  await click(page, "I understand that all stored key values are deleted");
  await click(page, "Delete and reset");
  await type(page, "Password", PASSWORD);
  await type(page, "Type it again", PASSWORD);
  await click(page, "Create password");
  assert.deepEqual(await page.$$eval("ul.reconnect li button", (b) => b.map((x) => x.getAttribute("aria-label"))),
    ["Connect shop/builder", "Connect shop/reader", "Connect blog/writer"]);
});

/* H */
single("accepting an outside change lists the roles to connect again", "s=filled&outside=1", {}, async (page) => {
  assert.match(await text(page, "#notices"), /every agent must be connected again/);
  await click(page, "I made this change, accept it");
  assert.deepEqual(await page.$$eval("ul.reconnect li button", (b) => b.map((x) => x.getAttribute("aria-label"))),
    ["Connect shop/builder", "Connect shop/reader", "Connect blog/writer"]);
  await click(page, "Connect", "ul.reconnect");
  assert.match(await text(page, "#panel pre"), /Bearer ak_[0-9a-f]{48}/);
  await click(page, "Done", "#panel");
  assert.equal(await page.evaluate(() => document.activeElement.dataset.key), "connect:shop/builder");
  assert.match(await text(page, "ul.reconnect"), /shop\/builder \(new token made\)/);
  // A second token would stop the first: it asks before that.
  await click(page, "Connect", "ul.reconnect");
  assert.equal(await page.$("#panel pre"), null);
  assert.match(await text(page, "#panel"), /old token stops working/);
  await click(page, "Cancel", "#panel");
  await click(page, "Close this list");
  assert.equal(await page.$("ul.reconnect"), null);
});

/* I */
single("port warning: make new tokens goes to Roles, Dismiss removes it", "s=filled&port=1", {}, async (page) => {
  assert.match(await text(page, "#notices"), /Another program used agentkeys' address\. If you did not expect this, make new tokens for your roles\./);
  await click(page, "Make new tokens");
  assert.equal(await text(page, "#title"), "Roles");
  assert.match(await text(page, "#notices"), /Another program/);
  await click(page, "Dismiss");
  assert.equal((await db(page)).port_warning, false);
  assert.doesNotMatch(await text(page), /Another program/);
});

/** Counts what is written into the page, the countdown aside. */
const writes = (page) => page.evaluate(async () => {
  const seen = [];
  const watch = new MutationObserver((list) => {
    for (const m of list) {
      const el = m.target.nodeType === 1 ? m.target : m.target.parentElement;
      if (!el.textContent.endsWith("if you do not answer.")) seen.push(`${m.type} ${el.tagName} ${el.id || el.className} ${m.attributeName ?? ""}`);
    }
  });
  watch.observe(document.body, { subtree: true, childList: true, attributes: true, characterData: true });
  for (let i = 0; i < 3; i++) {
    window.__mock.emit();
    await new Promise((done) => setTimeout(done, 80));
  }
  watch.disconnect();
  return seen;
});

single("nothing is drawn again when nothing changed: main window", "s=filled&q=cut,access&port=1", {}, async (page) => {
  // The delay before allow and the scroll hint have run.
  await delay();
  for (const name of ["Secrets", "Roles", "Activity", "Settings"]) {
    await click(page, name, "nav");
    assert.deepEqual(await writes(page), [], name);
  }
});

single("nothing is drawn again when nothing changed: ask window and lock screen", "s=filled&q=terminal", { page: "ask.html", size: ASK }, async (page) => {
  await delay();
  assert.deepEqual(await writes(page), []);
  await page.goto(`${BASE}/index.html?s=locked&q=unlock`, { waitUntil: "load" });
  await settle(page);
  assert.deepEqual(await writes(page), []);
});

single("new data keeps the open panel, scroll position, search text and focus", "s=filled", { size: { width: 980, height: 360 } }, async (page) => {
  await change(page, () => {
    const { secrets } = window.__mock.db;
    for (let i = 0; i < 30; i++) secrets.push({ ...secrets[0], name: `more-${String(i).padStart(2, "0")}` });
  });
  await page.type('[data-key="search"]', "more");
  await page.focus('[data-key="secret:more-20"]');
  const at = await page.$eval("main", (m) => m.scrollTop);
  assert.ok(at > 0);
  const add = (name) => change(page, (name) => window.__mock.db.secrets.push({ ...window.__mock.db.secrets[0], name }), name);
  await add("more-99");
  const state = () => page.evaluate(() => [document.querySelector("main").scrollTop, document.querySelector('[data-key="search"]').value, document.activeElement.dataset.key]);
  assert.deepEqual(await state(), [at, "more", "secret:more-20"]);
  await page.keyboard.press("Enter");
  await settle(page);
  await type(page, "What it is for", "half typed");
  await add("more-98");
  assert.equal(await page.evaluate(() => [document.querySelector("#panel").open, document.activeElement.value].join()), "true,half typed");
  await page.keyboard.press("Escape");
  await settle(page);
  assert.deepEqual(await state(), [at, "more", "secret:more-20"]);
  // Data changes on the activity page are not part of the overview.
  await click(page, "Activity", "nav");
  await change(page, () => window.__mock.db.events.unshift({ id: 5000, created_at: new Date().toISOString(), session: "new/event", preset: "github", summary: "GET x", decision: "auto" }));
  assert.match(await text(page, "#view"), /new\/event/);
});

single("another question keeps the scroll position and focus of the first", "s=filled&q=cut", {}, async (page) => {
  await page.focus("#notices .scroll");
  await page.$eval("#notices .scroll", (el) => (el.scrollTop = 57));
  await change(page, () => window.__mock.ask("access"));
  await change(page, () => (window.__mock.db.paused = true));
  assert.deepEqual(await page.evaluate(() => [document.querySelector("#notices .scroll").scrollTop, document.activeElement.className]), [57, "scroll "]);
});

/* ---- run ---- */

async function lane(jobs) {
  const browser = await launch();
  await browser.defaultBrowserContext().overridePermissions(BASE, ["clipboard-read", "clipboard-sanitized-write"]);
  for (let job = jobs.shift(); job; job = jobs.shift()) {
    try {
      await job.run(browser);
    } catch (e) {
      problems.push(`${job.name}: ${e.message}`);
    }
  }
  await browser.close();
}

/** A page that cannot even start would leave the checks waiting: stop here. */
async function preflight() {
  const browser = await launch();
  for (const name of ["index.html", "ask.html"]) {
    const page = await open(browser, "s=filled&q=tiny", { page: name });
    const drawn = await page.$('[data-answer="once"]');
    if (!drawn) problems.push(`${name}: the question is not on the page`);
    await page.close();
  }
  await browser.close();
  if (problems.length) die([...new Set(problems)].join("\n  "));
}

const launch = () => puppeteer.launch({ executablePath: process.env.CHROMIUM ?? "/usr/bin/chromium", args: ["--no-sandbox", "--disable-gpu"] });

(async () => {
  const started = Date.now();
  await new Promise((done) => server.listen(8099, "127.0.0.1", done));
  await preflight();
  const wanted = process.env.NO_SHOTS ? 0 : shots.length;
  const jobs = [...checks, ...(process.env.NO_SHOTS ? [] : shots)];
  await Promise.all(Array.from({ length: LANES }, () => lane(jobs)));
  server.close();
  // single() declares one check; the groups declare theirs here.
  const all = declared;
  if (!passed.length || passed.length !== all) problems.push(`${passed.length} of ${all} checks passed`);
  if (taken !== wanted) problems.push(`${taken} of ${wanted} screenshots taken`);
  console.log(`passed ${passed.length}:\n  ${passed.sort().join("\n  ")}`);
  const seconds = Math.round((Date.now() - started) / 1000);
  console.log(`${taken} screenshots, ${seconds} s`);
  console.log(problems.length ? `PROBLEMS:\n  ${[...new Set(problems)].join("\n  ")}` : "no problems");
  process.exit(problems.length ? 1 : 0);
})();
