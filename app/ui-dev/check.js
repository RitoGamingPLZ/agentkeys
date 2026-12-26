"use strict";
/* Takes screenshots and drives the screens in headless Chromium. Needs
 * puppeteer-core and a Chromium, so run it in a container:
 *   NODE_PATH=<puppeteer's node_modules> SHOTS=<folder> node app/ui-dev/check.js */

const assert = require("node:assert/strict");
const puppeteer = require("puppeteer-core");
const server = require("./serve.js");

const SHOTS = process.env.SHOTS ?? "ui-shots";
const BASE = "http://127.0.0.1:8099";
const MAIN = { width: 980, height: 680 };
const ASK = { width: 460, height: 480 };
const PASSWORD = "correct horse battery";
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const problems = [];
const passed = [];
let browser;

async function open(query, { page: name = "index.html", size = MAIN, scheme = "light" } = {}) {
  const page = await browser.newPage();
  page.on("console", (m) => ["error", "warning"].includes(m.type()) && problems.push(`${query} console: ${m.text()}`));
  page.on("pageerror", (e) => problems.push(`${query} error: ${e.message}`));
  page.on("requestfailed", (r) => problems.push(`${query} failed: ${r.url()}`));
  page.on("dialog", (d) => {
    problems.push(`${query} a script ran from data: ${d.message()}`);
    d.dismiss();
  });
  await page.evaluateOnNewDocument(() => {
    document.addEventListener("securitypolicyviolation", (e) => console.error(`CSP ${e.violatedDirective} ${e.blockedURI}`));
  });
  await page.setViewport(size);
  await page.emulateMediaFeatures([{ name: "prefers-color-scheme", value: scheme }, { name: "prefers-reduced-motion", value: "reduce" }]);
  await page.goto(`${BASE}/${name}?${query}`, { waitUntil: "networkidle0" });
  await sleep(100);
  return page;
}

/** Click the button (or other thing) with this text. */
async function click(page, text, scope = "body") {
  const found = await page.evaluate((text, scope) => {
    const el = [...document.querySelector(scope).querySelectorAll("button, summary, label")]
      .find((b) => b.textContent.trim() === text && b.checkVisibility());
    el?.click();
    return Boolean(el);
  }, text, scope);
  assert.ok(found, `nothing to click called "${text}"`);
  await sleep(120);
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

async function shots() {
  for (const scheme of ["light", "dark"]) {
    const shot = async (file, query, steps, options = {}) => {
      const page = await open(query, { scheme, ...options });
      if (steps) await steps(page);
      // Let the allow buttons become ready.
      await sleep(options.size === ASK ? 1000 : 100);
      const wide = await page.evaluate(() => [...document.querySelectorAll("main, .sheet-body, .panel-body, body")]
        .filter((el) => el.checkVisibility() && el.scrollWidth > el.clientWidth + 1).map((el) => el.className || el.tagName));
      if (wide.length) problems.push(`${file}: scrolls sideways: ${wide}`);
      await page.screenshot({ path: `${SHOTS}/${file}-${scheme}.png` });
      await page.close();
    };
    const tab = (name) => (p) => click(p, name, "nav");
    const row = (name) => async (p) => {
      await click(p, name, "#view");
    };
    await shot("01-first-start", "s=new");
    await shot("02-locked", "s=locked&q=unlock");
    await shot("03-wrong-password", "s=locked", async (p) => {
      await type(p, "Password", "not the password");
      await click(p, "Unlock");
    });
    await shot("04-reset-1", "s=locked", (p) => click(p, "Forgot password?"));
    await shot("05-reset-2", "s=locked", async (p) => {
      await click(p, "Forgot password?");
      await click(p, "Continue");
    });
    await shot("06-secrets-empty", "s=empty");
    await shot("07-secrets", "s=filled");
    await shot("08-secret-panel", "s=filled", row("cloudflare"));
    await shot("09-add-secret", "s=filled", (p) => click(p, "Add secret"));
    await shot("10-roles", "s=filled", tab("Roles"));
    await shot("11-role-panel", "s=filled", async (p) => {
      await tab("Roles")(p);
      await row("builder")(p);
    });
    await shot("12-connect", "s=filled", async (p) => {
      await tab("Roles")(p);
      await row("builder")(p);
      await click(p, "Connect an agent");
      await click(p, "Make a new token");
    });
    await shot("13-activity", "s=filled", tab("Activity"));
    await shot("14-settings", "s=filled", tab("Settings"));
    await shot("15-notices", "s=filled&q=call,access&outside=1");
    await shot("16-long-secrets", "s=long");
    await shot("17-long-panel", "s=long", (p) => p.evaluate(() => document.querySelector("tbody tr").click()));
    await shot("18-long-roles", "s=long", tab("Roles"));
    await shot("19-long-activity", "s=long", tab("Activity"));
    await shot("20-problem", "s=filled&broken=1");
    for (const kind of ["call", "terminal", "cut", "long", "access", "unlock"]) {
      await shot(`21-ask-${kind}`, `s=${kind === "unlock" ? "locked" : "filled"}&q=${kind}`, null, { page: "ask.html", size: ASK });
    }
  }
}

async function check(name, fn) {
  try {
    await fn();
    passed.push(name);
  } catch (e) {
    problems.push(`CHECK ${name}: ${e.message}`);
  }
}

async function flows() {
  const page = await open("s=new");

  await check("create password: too short and different are refused", async () => {
    await type(page, "Password", "short");
    await type(page, "Type it again", "short");
    await click(page, "Create password");
    assert.match(await text(page), /at least 10 characters\./);
    await type(page, "Password", PASSWORD);
    await type(page, "Type it again", `${PASSWORD}x`);
    await click(page, "Create password");
    assert.match(await text(page), /not the same/);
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
    await sleep(100);
    assert.ok(await page.evaluate(() => document.querySelector("#panel").contains(document.activeElement)));
    await page.keyboard.press("Escape");
    await sleep(150);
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
    await sleep(120);
    assert.equal((await db(page)).roles[0].terminal, false);
    await click(page, "Save access", "#panel");
    assert.deepEqual((await db(page)).roles[0].grants.github, { read: "allow", write: "allow" });
    assert.match(await text(page, "#view"), /change yes[\s\S]*Off/);
  });
  await check("a secret without a value says so in the list, also with no description", async () => {
    const filled = await open("s=filled");
    assert.match(await text(filled, "#view"), /linear[\s\S]*Enter value again/);
    await filled.close();
  });
  await check("search keeps its text and focus when data changes", async () => {
    await page.type('[data-key="search"]', "zzz");
    await page.evaluate(() => window.__mock.emit());
    await sleep(100);
    assert.match(await text(page, "#view"), /Nothing found/);
    assert.equal(await page.evaluate(() => document.activeElement.value), "zzz");
  });
  await check("settings: stay time, change password, auto start", async () => {
    await click(page, "Settings", "nav");
    await click(page, "5 days");
    assert.equal((await db(page)).unlock_minutes, 7200);
    await type(page, "Current password", "wrong password here");
    await type(page, "New password", "another long one");
    await type(page, "Type the new password again", "another long one");
    await click(page, "Change password");
    assert.match(await text(page), /Wrong password/);
    assert.deepEqual(await values(page), ["", "", ""]);
    await type(page, "Current password", PASSWORD);
    await type(page, "New password", "another long one");
    await type(page, "Type the new password again", "another long one");
    await click(page, "Change password");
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
    await page.evaluate(() => window.__TAURI__.core.invoke("lock"));
    await sleep(150);
    assert.equal(await page.$eval("#panel", (p) => p.open || p.childElementCount), 0);
    await type(page, "Password", "another long one");
    await click(page, "Unlock");
  });
  await check("approve: a click before the delay does nothing, after it approves", async () => {
    await page.evaluate(() => window.__mock.ask("call"));
    await sleep(100);
    await page.click('#notices [data-answer="once"]');
    await sleep(100);
    assert.equal((await db(page)).answered.length, 0);
    await sleep(900);
    await page.click('#notices [data-answer="once"]');
    await sleep(100);
    assert.equal((await db(page)).answered[0].answer, "once");
  });
  await check("the next question in the main window waits again", async () => {
    await page.evaluate(() => (window.__mock.ask("call"), window.__mock.ask("call")));
    await sleep(1100);
    await page.click('#notices [data-answer="once"]');
    await sleep(120);
    assert.equal(await page.$eval('#notices [data-answer="once"]', (b) => b.disabled), true);
    await sleep(1000);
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
  await page.close();

  const access = await open("s=filled&q=access");
  await check("access: the service is guessed, the agent's address is not filled in", async () => {
    await click(access, "Add a secret", "#notices");
    const address = await access.$eval('#panel input[placeholder="https://api.example.com"]', (i) => i.value);
    assert.equal(address, "https://api.vercel.com");
    await click(access, "Cancel", "#panel");
  });
  await access.close();

  const ask = await open("s=locked&q=unlock", { page: "ask.html", size: ASK });
  await check("ask window: unlock, then the next question; early click ignored; then allowed", async () => {
    assert.equal(await ask.evaluate(() => document.activeElement.type), "password");
    await ask.keyboard.type("nope");
    await ask.keyboard.press("Enter");
    await sleep(150);
    assert.match(await text(ask), /Wrong password/);
    assert.deepEqual(await values(ask), [""]);
    await ask.keyboard.type(PASSWORD);
    await ask.keyboard.press("Enter");
    await sleep(150);
    assert.match(await text(ask), /Use github\?/);
    assert.ok(await ask.evaluate(() => !document.activeElement.dataset.answer));
    await ask.click('[data-answer="once"]');
    await sleep(100);
    assert.equal((await db(ask)).answered.length, 0);
    await sleep(900);
    await ask.click('[data-answer="window"]');
    await sleep(100);
    assert.equal((await db(ask)).answered[0].answer, "window");
    assert.equal(await text(ask), "");
  });
  await check("ask window: the next question waits again; data stays text", async () => {
    await ask.evaluate(() => (window.__mock.ask("call"), window.__mock.ask("terminal")));
    await sleep(1100);
    assert.match(await text(ask), /1 more waiting/);
    await ask.click('[data-answer="once"]');
    await sleep(100);
    assert.equal(await ask.$eval('[data-answer="once"]', (b) => b.disabled), true);
    assert.match(await text(ask), /in the agent's terminal/);
    assert.equal(await ask.$("#view img"), null);
    assert.match(await text(ask, "pre.data"), /onerror/);
  });
  await ask.close();
}

(async () => {
  await new Promise((done) => server.listen(8099, "127.0.0.1", done));
  browser = await puppeteer.launch({ executablePath: process.env.CHROMIUM ?? "/usr/bin/chromium", args: ["--no-sandbox"] });
  await browser.defaultBrowserContext().overridePermissions(BASE, ["clipboard-read", "clipboard-sanitized-write"]);
  if (!process.env.NO_SHOTS) await shots();
  await flows();
  await browser.close();
  server.close();
  console.log(`passed ${passed.length}:\n  ${passed.join("\n  ")}`);
  console.log(problems.length ? `PROBLEMS:\n  ${problems.join("\n  ")}` : "no problems");
  process.exit(problems.length ? 1 : 0);
})();
