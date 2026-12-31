// Pure VM fixture: prove archive read-only mode never invokes the fixer.
const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const code = fs.readFileSync(path.join(__dirname, "..", "parse.cjs"), "utf8");

function run(readOnly) {
  let fixes = 0, stdout = "", stderr = "";
  const fakeProcess = {
    argv: ["node", "parse.cjs", "fixture.dem", ...(readOnly ? ["--read-only"] : [])],
    stdout: { write: v => { stdout += v; } },
    stderr: { write: v => { stderr += v; } },
    exit: n => { throw new Error("Unexpected parser exit " + n + ": " + stderr); },
  };
  const requireMock = name => {
    if (name === "fs") return { statSync: () => ({ size: 12 }) };
    if (name === "@laihoe/demoparser2") return {
      parseEvent: () => [], parsePlayerInfo: () => [], parseTicks: () => [],
    };
    if (name === "./defuse-spans.cjs") return require("../defuse-spans.cjs");
    if (name === "./highlights.cjs") return { markHighlights: () => null };
    if (name === "./fixdemo.cjs") return { fixInPlace: () => { fixes++; return null; } };
    throw new Error("Unexpected require: " + name);
  };
  vm.runInNewContext(code, { require: requireMock, process: fakeProcess }, { filename: "parse.cjs" });
  assert.equal(stderr, "");
  const result = JSON.parse(stdout);
  assert.equal(result.readOnly, readOnly);
  assert.equal(result.size, 12);
  return fixes;
}

assert.equal(run(true), 0);
assert.equal(run(false), 1);
console.log("Archive read-only flag: fixer suppressed; normal parser unchanged.");

