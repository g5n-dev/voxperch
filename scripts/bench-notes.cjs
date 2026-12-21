// From the project root: node scripts/bench-notes.cjs [project] [rounds] [filled|empty|portable]
// Runs only the supplied local TS sources. Both native bridges and all writes are simulated.
process.env.NODE_ENV = "production";
const fs = require("node:fs"),
  path = require("node:path"),
  assert = require("node:assert/strict");
const need = require("node:module").createRequire(path.join(process.cwd(), "package.json"));
const { performance } = require("node:perf_hooks");
const ts = need("typescript"),
  vue = need("vue");
const { effectScope, nextTick } = vue;
const root = path.resolve(process.argv[2] || ".", "src/notes");
let portable = false;
const status = async (cmd) => {
  assert.equal(cmd, "notes_status");
  return { available: false, engine: "", hint: "" };
};
const modules = {
  vue: vue,
  "@/ports/bridge": { invoke: status },
  "@/ports/native": {
    get portable() {
      return portable;
    },
    call: status,
  },
};
function req(k) {
  if (k in modules) return modules[k];
  if (!k.startsWith("./")) throw Error(k);
  const value = (modules[k] = {});
  const code = ts.transpileModule(fs.readFileSync(path.join(root, k + ".ts"), "utf8"), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
  }).outputText;
  new Function("exports", "require", code)(value, req);
  return value;
}
const { useMinutes } = req("./useMinutes");
const { appointments, excerpt } = req("./extract");
let cache, writes, bytes;
global.window = {
  localStorage: {
    getItem(k) {
      return cache.get(k) || null;
    },
    setItem(k, v) {
      ++writes;
      bytes += v.length;
      cache.set(k, v);
    },
    removeItem(k) {
      cache.delete(k);
    },
  },
};
const n = 5000,
  anchor = Date.now() - n * 1000;
const storageKey = "live.notes.1";
const history = Array.from({ length: 30 }, (_, i) => ({
  id: "prev_" + i,
  time: anchor - i * 86400000,
  count: n,
  source: "live",
  engine: "fixture",
  pending: false,
  warning: "",
  summary: "A meeting regarding the launch and feedback from internal testing " + i,
  digest: "产品发布进度符合预期，团队成员对界面交互进行了深入讨论。".repeat(10),
  points: Array.from({ length: 8 }, (_, k) => "决策 " + k + "： 已经完成内部测试，下一步安排交互展示。"),
  tasks: Array.from({ length: 8 }, (_, k) => "反馈 " + k + "： 请录入产品测试反馈表并提交给小林。"),
  done: [],
  marks: Array.from(
    { length: 80 },
    (_, k) => "标记内容 " + k + "： 需要了解用户需求、测试范围、产品目标和下一步计划。",
  ),
  events: Array.from({ length: 6 }, (_, k) => ({
    title: "项目" + k + "评审会",
    clock: "15:00",
    date: "2027-01-05",
    evidence: "明天下午三点开项目" + k + "评审会。",
    duration: 30,
    confirmed: false,
  })),
}));
const data = JSON.stringify(history);
const rows = Array.from({ length: n }, (_, i) => ({
  id: String(i),
  ts: new Date(anchor + i * 1000).toISOString(),
  sourceText:
    i % 401 === 0
      ? "我们明天下午三点开项目" + i + "评审会。"
      : i % 10 === 0
        ? "Please send feedback about version " + i + "."
        : "This version includes a change to how we handle the data in the product " + i + ".",
}));
const cn = rows.map((row, i) => ({
  ...row,
  translatedText:
    i % 401 === 0
      ? row.sourceText
      : i % 10 === 0
        ? "请小林提交版本" + i + "的反馈。"
        : "版本 " + i + " 已调整了处理产品资料的方式，接下来将讨论其他细节。",
}));
const test = async (filled) => {
  cache = new Map([[storageKey, filled ? data : "[]"]]);
  writes = bytes = 0;
  let t = performance.now();
  const scope = effectScope();
  const notes = scope.run(() => useMinutes());
  const out = {};
  const tap = (key) => {
    out[key] = +(performance.now() - t).toFixed(3);
    t = performance.now();
  };
  tap("init");
  notes.arm(false);
  for (let i = 0; i < n; i++) {
    notes.line(rows[i]);
    if (i % 20 === 0) notes.toggleMark();
    void notes.liveEvents;
    void notes.liveTasks;
    void notes.marks;
  }
  tap("capture5000");
  for (let i = 0; i < n; i++) {
    notes.translated(rows[i].id, cn[i].translatedText);
    void notes.liveEvents;
    void notes.liveTasks;
    void notes.marks;
  }
  tap("translate5000");
  assert.equal(writes, 0);
  const run = notes.manual();
  tap("syncGenerate");
  await run;
  await nextTick();
  tap("postGenerate");
  out.persistWrites = writes;
  assert.equal(notes.current.count, n);
  assert.equal(notes.current.events.length, 13);
  assert.equal(notes.current.marks.length, 250);
  let timings = [];
  for (let i = 0; i < 100; i++) {
    const at = performance.now();
    notes.translated(String(i * 20), "收到补充反馈，需要跟进，对应编号 " + i + "。");
    void notes.liveEvents;
    void notes.liveTasks;
    void notes.marks;
    await nextTick();
    timings.push(performance.now() - at);
  }
  tap("late100");
  out.lateP95 = +timings.sort((a, b) => a - b)[94].toFixed(3);
  for (let i = 0; i < 50; i++) {
    notes.current.done[0] = !!(i % 2);
    await nextTick();
  }
  tap("edit50");
  out.writes = writes;
  out.payloadK = Math.round(bytes / 1024);
  assert.ok(notes.current.done[0]);
  if (!portable) {
    const persisted = JSON.parse(cache.get(storageKey));
    assert.equal(persisted.length, filled ? 30 : 1);
    assert.deepEqual(persisted, JSON.parse(JSON.stringify(notes.records)));
  }
  scope.stop();
  t = performance.now();
  for (let i = 0; i < 3; i++) appointments(cn);
  tap("appointments15k");
  for (let i = 0; i < 3; i++) excerpt(cn);
  tap("excerpt15k");
  return out;
};
(async () => {
  let all = [];
  const rounds = Number(process.argv[3] || 7);
  assert.ok(Number.isSafeInteger(rounds) && rounds > 0);
  const mode = process.argv[4] || "filled";
  assert.ok(["filled", "empty", "portable"].includes(mode));
  portable = mode === "portable";
  for (let i = 0; i < rounds + 1; i++) {
    let result = await test(mode === "filled");
    if (i > 0) all.push(result);
  }
  const median = Object.fromEntries(
    Object.keys(all[0]).map((k) => [
      k,
      all.map((x) => x[k]).sort((a, b) => a - b)[Math.floor(all.length / 2)],
    ]),
  );
  console.log(JSON.stringify({ mode, rounds, chars: data.length, median, all }));
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
