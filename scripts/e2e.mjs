// Runs two copies of the built app on this PC, connects one to the other and
// checks picture, delay, mouse and typing. Usage: node scripts/e2e.mjs [keys]
// Moves the real pointer and clicks and types in its own small window at the
// left edge of the screen for a few seconds. Leave the mouse alone meanwhile.
import { spawn, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, openSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

const exe = resolve("target/release/MLV Share.exe");
// "keys" tests the system shortcuts instead of mouse and typing.
const keysOnly = process.argv[2] === "keys";
const out = resolve("e2e-out");
mkdirSync(out, { recursive: true });
const base = mkdtempSync(join(tmpdir(), "mlvshare-e2e-"));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const kids = [];
let target;

function start(name, port) {
  const dir = join(base, name);
  mkdirSync(dir);
  const log = openSync(join(out, `${name}.log`), "w");
  const p = spawn(exe, [], {
    env: { ...process.env, NO_COLOR: "1", ...(keysOnly && name === "host" && { MLVSHARE_DRY: "1" }), MLVSHARE_DATA: dir, MLVSHARE_PORT: name === "host" ? "47797" : "47798", WEBVIEW2_USER_DATA_FOLDER: join(dir, "web"), WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}` },
    stdio: ["ignore", log, log],
  });
  kids.push(p);
}

async function until(what, f, ms = 15000) {
  const end = Date.now() + ms;
  for (;;) {
    const v = await f().catch(() => null);
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out: ${what}`);
    await sleep(100);
  }
}

class Page {
  static async open(port, test) {
    const t = await until(`page on ${port}`, async () => {
      for (const t of await (await fetch(`http://127.0.0.1:${port}/json`)).json()) {
        if (t.type !== "page") continue;
        const p = new Page();
        await p.attach(t.webSocketDebuggerUrl);
        if (await p.eval(`!!document.querySelector("#root")?.children.length && (${test})`)) return p;
        p.ws.close();
      }
    });
    return t;
  }
  attach(url) {
    this.ws = new WebSocket(url);
    this.n = 0;
    this.wait = new Map();
    this.ws.onmessage = (e) => {
      const m = JSON.parse(e.data);
      this.wait.get(m.id)?.(m);
      this.wait.delete(m.id);
    };
    return new Promise((r, j) => ((this.ws.onopen = r), (this.ws.onerror = j)));
  }
  cmd(method, params = {}) {
    const id = ++this.n;
    this.ws.send(JSON.stringify({ id, method, params }));
    return new Promise((r, j) => this.wait.set(id, (m) => (m.error ? j(new Error(m.error.message)) : r(m.result))));
  }
  async eval(expression) {
    const r = await this.cmd("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  }
  click(text) {
    return until(`button ${text}`, () => this.eval(`(() => { const b = [...document.querySelectorAll("button")].find((b) => (b.innerText || b.ariaLabel || "").trim().startsWith(${JSON.stringify(text)}) && !b.disabled); b?.click(); return !!b; })()`), 5000);
  }
  async type(selector, text) {
    await this.eval(`document.querySelector(${JSON.stringify(selector)}).focus()`);
    await this.cmd("Input.insertText", { text });
  }
  async shot(name) {
    const r = await this.cmd("Page.captureScreenshot", { format: "png" });
    writeFileSync(join(out, `${name}.png`), Buffer.from(r.data, "base64"));
  }
}

const ps = (s) => execFileSync("powershell", ["-NoProfile", "-Command", s], { encoding: "utf8" }).trim();
const results = {};
try {
  start("host", 9331);
  const host = await Page.open(9331, "document.body.innerText.includes('Connect to a PC')");
  await sleep(1500);
  start("viewer", 9332);
  const viewer = await Page.open(9332, "document.body.innerText.includes('Connect to a PC')");
  await sleep(1500);
  await viewer.shot("1-connect");
  await host.click("Settings");
  await sleep(300);
  await host.shot("2-settings");
  await host.click("This PC");
  await sleep(300);
  await host.shot("3-this-pc");
  const password = await host.eval(`document.querySelector(".font-mono").innerText`);

  results.foundOnNetwork = await viewer.eval(`document.body.innerText.includes("·")`);
  await viewer.type("form input", "127.0.0.1:47797");
  await viewer.eval(`document.querySelector("form").requestSubmit()`);
  await sleep(300);
  await viewer.type("#pw", "wrong-one");
  await viewer.shot("4-login");
  await viewer.eval(`document.querySelector("[role=dialog] form").requestSubmit()`);
  results.wrongPassword = await until("refusal", () => viewer.eval(`document.querySelector("[role=alert]")?.innerText`));
  await viewer.eval(`document.querySelector("#pw").select()`);
  await viewer.type("#pw", password);
  const t = Date.now();
  await viewer.eval(`document.querySelector("[role=dialog] form").requestSubmit()`);
  const s = await Page.open(9332, `!!document.querySelector("canvas")`);
  await until("picture", () => s.eval(`document.querySelector("canvas").offsetWidth > 100`));
  results.msToPicture = Date.now() - t;
  await sleep(6000);
  results.stats = await s.eval(`document.querySelector("header span[title]")?.title + " | " + document.querySelector("header span[title]")?.innerText`);
  if (keysOnly) {
    results.front = execFileSync("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", resolve("scripts/press.ps1"), String(kids[1].pid), process.argv[3] ?? ""], { encoding: "utf8" }).trim();
    await sleep(300);
    results.notes = await s.eval(`document.querySelector("[aria-live]").innerText`);
    results.keys = readFileSync(join(out, "host.log"), "utf8").split("\n").filter((l) => l.includes("dry key")).map((l) => l.split("dry key ")[1].trim()).join(", ");
    throw "done";
  }
  results.cursor = await s.eval(`getComputedStyle(document.querySelector("canvas")).cursor.slice(0, 40)`);
  // Shows whatever is on this desktop, so only on request.
  if (process.env.SHOT_SESSION) await s.shot("5-session");
  await (await Page.open(9331, `document.body.innerText.includes("controlling this PC")`)).shot("6-hostbar");

  // One twentieth in, because the pointer must not land on the session window:
  // that would count as moving it again. It has to be the same part of the
  // captured display.
  const before = ps(`Add-Type -A System.Windows.Forms; $p=[Windows.Forms.Cursor]::Position; "$($p.X),$($p.Y)"`);
  const [x, y] = await s.eval(`(() => { const r = document.querySelector("canvas").getBoundingClientRect(); return [r.left + r.width / 20, r.top + r.height / 20]; })()`);
  await s.cmd("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
  await sleep(150);
  results.pointer = ps(`Add-Type -A System.Windows.Forms; Add-Type -Name D -Namespace W -M '[DllImport("user32.dll")] public static extern bool SetProcessDPIAware();'; [void][W.D]::SetProcessDPIAware(); $p=[Windows.Forms.Cursor]::Position; $b=[Windows.Forms.Screen]::PrimaryScreen.Bounds; "at $($p.X),$($p.Y) on $($b.Width)x$($b.Height), want one twentieth"; [Windows.Forms.Cursor]::Position=New-Object Drawing.Point(${before})`);

  // Use an ordinary program: click, right-click, double-click, drag, scroll, type.
  const seen = join(out, "target.log");
  rmSync(seen, { force: true });
  target = spawn("powershell", ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", resolve("scripts/target.ps1"), seen], { stdio: "ignore" });
  const log = () => (existsSync(seen) ? readFileSync(seen, "utf8").split("\n").filter(Boolean) : []);
  const [, bx, by, sw, sh] = (await until("test window", async () => log().find((l) => l.startsWith("ready")))).split(" ").map(Number);
  await sleep(300);
  const rect = await s.eval(`(() => { const r = document.querySelector("canvas").getBoundingClientRect(); return [r.left, r.top, r.width, r.height]; })()`);
  // px, py: offset in screen pixels from the test window's button.
  let bits = 0;
  const mouse = (type, px, py, button = "none", clickCount = 0) => {
    const bit = { none: 0, left: 1, right: 2, middle: 4 }[button];
    bits = type === "mousePressed" ? bits | bit : type === "mouseReleased" ? bits & ~bit : bits;
    return s.cmd("Input.dispatchMouseEvent", { type, x: rect[0] + ((bx + px + 0.5) / sw) * rect[2], y: rect[1] + ((by + py + 0.5) / sh) * rect[3], button, buttons: bits, clickCount });
  };
  const click = async (px, py, button = "left", n = 1) => {
    await mouse("mouseMoved", px, py);
    for (let i = 1; i <= n; i++) {
      await mouse("mousePressed", px, py, button, i);
      await mouse("mouseReleased", px, py, button, i);
    }
    await sleep(250);
  };
  await click(100, 20);
  await click(100, 150);
  await click(100, 150, "right");
  await sleep(500);
  await click(60, 200, "left", 2);
  await mouse("mouseMoved", 20, 120);
  await mouse("mousePressed", 20, 120, "left", 1);
  for (let i = 1; i <= 10; i++) (await mouse("mouseMoved", 20 + i * 15, 120 + i * 10), await sleep(16));
  await mouse("mouseReleased", 170, 220, "left", 1);
  await sleep(250);
  await s.cmd("Input.dispatchMouseEvent", { type: "mouseWheel", x: rect[0] + ((bx + 100) / sw) * rect[2], y: rect[1] + ((by + 150) / sh) * rect[3], deltaX: 0, deltaY: -120 });
  await click(100, 60);
  const key = async (code, name, vk, mod = 0) => {
    await s.cmd("Input.dispatchKeyEvent", { type: "rawKeyDown", code, key: name, windowsVirtualKeyCode: vk, modifiers: mod });
    await s.cmd("Input.dispatchKeyEvent", { type: "keyUp", code, key: name, windowsVirtualKeyCode: vk, modifiers: mod });
  };
  for (const c of "MLV") await key(`Key${c}`, c.toLowerCase(), c.charCodeAt(0));
  await sleep(400);
  results.used = log().slice(1);
  results.heldAfter = ps(`Add-Type -A System.Windows.Forms; [Windows.Forms.Control]::MouseButtons`);
  target.kill();
  ps(`Add-Type -A System.Windows.Forms; [Windows.Forms.Cursor]::Position=New-Object Drawing.Point(${before})`);

  await (await Page.open(9331, `document.body.innerText.includes("controlling this PC")`)).click("Disconnect");
  results.afterKick = await until("end message", () => s.eval(`document.body.innerText.match(/The person at.*session\\./)?.[0]`));
  await s.click("Close");

  // Approval instead of a password.
  await viewer.eval(`document.querySelector("form").requestSubmit()`);
  await viewer.click("Ask for approval");
  const code = await until("code", () => viewer.eval(`document.body.innerText.match(/\\d{3} \\d{3}(?=\\n)/)?.[0]`));
  const ask = await Page.open(9331, `document.body.innerText.includes("wants to connect")`);
  results.sameCode = (await ask.eval(`document.body.innerText`)).includes(code);
  await sleep(1000);
  await ask.shot("7-approve");
  await ask.click("Decline");
  results.declined = await until("declined", () => viewer.eval(`document.querySelector("[role=alert]")?.innerText`));
} catch (e) {
  if (e !== "done") results.failed = String(e);
} finally {
  target?.kill();
  // Viewer first, so the host releases whatever is still held down.
  for (const k of kids.reverse()) (k.kill(), await sleep(700));
  await sleep(1500);
  try { rmSync(base, { recursive: true, force: true }); } catch {}
}
console.log(JSON.stringify(results, null, 2));
process.exit(results.failed ? 1 : 0);
