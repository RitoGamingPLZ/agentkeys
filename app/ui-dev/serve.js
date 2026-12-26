"use strict";
/* Serves app/ui with the mock in front of it, under the app's content
 * security policy:  node app/ui-dev/serve.js  then open
 * http://127.0.0.1:8080/index.html?s=filled  (see mock.js for more). */

const http = require("node:http");
const fs = require("node:fs");
const path = require("node:path");

const UI = path.join(__dirname, "..", "ui");
const CSP = JSON.parse(fs.readFileSync(path.join(__dirname, "..", "tauri.conf.json"), "utf8")).app.security.csp;
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".css": "text/css", ".woff2": "font/woff2" };

const server = http.createServer((request, response) => {
  const name = path.basename(new URL(request.url, "http://x").pathname) || "index.html";
  if (name === "favicon.ico") return response.writeHead(204).end();
  const file = name === "mock.js" ? path.join(__dirname, name) : path.join(UI, name.endsWith(".woff2") ? "fonts" : "", name);
  fs.readFile(file, (error, data) => {
    if (error) return response.writeHead(404).end();
    let body = data;
    if (name.endsWith(".html")) {
      body = String(data).replace('<script src="common.js">', '<script src="mock.js"></script>\n<script src="common.js">');
    }
    response.writeHead(200, { "content-type": `${TYPES[path.extname(name)]}; charset=utf-8`, "content-security-policy": CSP });
    response.end(body);
  });
});

const port = Number(process.env.PORT ?? 8080);
if (require.main === module) server.listen(port, "127.0.0.1", () => console.log(`http://127.0.0.1:${port}/index.html`));
module.exports = server;
