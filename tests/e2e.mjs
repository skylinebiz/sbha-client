// The real client against a real TEST server (sbha-server, filled by its
// tests/simulate.mjs). Changes nothing outside the given empty folder.
// node tests/e2e.mjs <sbha program> <empty folder> <server address> <server container> [keep]
import { execFileSync, spawn } from "node:child_process";
import { readFileSync, existsSync } from "node:fs";
import { join } from "node:path";
import assert from "node:assert";
const [exe, dir, base, box, keep] = process.argv.slice(2), cfg = join(dir, "config.toml"), UI = "http://127.0.0.1:9799";
const wait = ms => new Promise(r => setTimeout(r, ms));
async function until(what, f, seconds = 100) {
  for (const end = Date.now() + seconds * 1000; Date.now() < end; await wait(500)) { const v = await f().catch(() => null); if (v) { console.log("ok  " + what); return v; } }
  throw Error("not reached: " + what + "\n" + readFileSync(join(dir, "sbha.log"), "utf8").slice(-1500));
}
const sbha = (...a) => execFileSync(exe, [...a, "--config", cfg], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
let cookie = "";
async function call(path, body) {
  const r = await fetch(base + "/page/" + path, { method: body ? "POST" : "GET", headers: { "X-SBHA": "1", cookie }, body: body && JSON.stringify(body) });
  const j = await r.json(); if (!r.ok) throw Error(`${path}: ${r.status} ${j.error}`);
  cookie = r.headers.get("set-cookie")?.split(";")[0] ?? cookie; return j;
}
const local = async () => (await fetch(UI + "/api/status")).json();
let agent; const start = () => { agent = spawn(exe, ["run", "--config", cfg], { stdio: "ignore" }); };
const stop = async () => { const gone = new Promise(r => agent.once("exit", r)); agent.kill(); await gone; };
await call("login", { email: "admin@example.com", password: "only for testing" });
const name = "E2E-" + process.pid;
sbha("configure", "--non-interactive", "--name", name, "--server-url", base, "--organization", "example  TRADERS", "--interval", "30", "--ui-bind", "127.0.0.1:9799");
start();
try {
  const w = await until("joined, waiting to be accepted", async () => { const s = await local(); return s.server.state === "waiting" && s; });
  const mine = async () => (await call("computers")).computers.find(c => c.name === name);
  const id = (await until("shown on the server with the same code", async () => { const c = await mine(); return JSON.stringify(c).includes(w.server.pair) && c; })).id;
  assert(!JSON.stringify(await call("computers/" + id)).includes("smartctl"), "nothing is stored before acceptance");
  await call(`computers/${id}/accept`, {});
  await until("accepted, everything delivered", async () => { const s = (await local()).server; return s.state === "connected" && s.queued === 0; });
  const one = await until("readings on the server", async () => { const c = await call("computers/" + id); return JSON.stringify(c).includes("free_percent") && c; });
  const text = JSON.stringify(one), key = JSON.parse(readFileSync(join(dir, "server.json"), "utf8")).key;
  assert(!text.includes(key) && !JSON.stringify(await local()).includes(key), "the key is shown nowhere");
  await call(`computers/${id}/limits`, { changes: [{ item: "", key: "cpu.warn_percent", value: "71" }, { item: "", key: "memory.enabled", value: "no" }] });
  await until("limits changed from the server", async () => /\[cpu\][^[]*warn_percent = 71/.test(readFileSync(cfg, "utf8")) && /\[memory\][^[]*enabled = false/.test(readFileSync(cfg, "utf8")));
  await until("the server knows that they were applied", async () => !((await call("computers/" + id)).computer?.changes ?? (await call("computers/" + id)).changes ?? []).some(c => /waiting|sent/.test(c.state ?? "")));
  execFileSync("docker", ["pause", box]);
  try { await until("server gone: readings are kept", async () => (await local()).server.queued >= 1, 90); await stop(); assert(existsSync(join(dir, "server-queue.jsonl"))); start(); await wait(3000); }
  finally { execFileSync("docker", ["unpause", box]); }
  await until("server back: sent after a restart of the client", async () => { const s = await local(); return s.server.queued === 0 && s.server.last?.ok; });
  if (keep) { console.log("computer " + id + " stays for looking at; stop process " + agent.pid); agent.unref(); process.exit(0); }
  await call(`computers/${id}/remove`, {});
  await until("removed on the server: the client stops sending", async () => (await local()).server.state === "removed");
} finally { if (!keep) await stop(); }
console.log("all good");
