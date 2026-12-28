// Holds run.js to the answers of trace.rs and timeline.rs. Reads one case per
// line from standard input; the tests in player.rs write them.

import { readFileSync } from "node:fs";
import { deepStrictEqual, ok } from "node:assert";

const read = (name) => readFileSync(new URL(name, import.meta.url), "utf8");
const source = read("run.js");
const { split, settled, trace, frame } = new Function(`${source}; return { split, settled, trace, frame };`)();
// The rest needs a browser, but it has to be valid next to run.js.
new Function(source + read("page.js"));

deepStrictEqual(split("", ["push"]), []);
deepStrictEqual(split(" push  coin ", ["push", " "]), ["push", "coin"]);
const phrases = ["insert", "insert coin", "insert coin (2 €)", "a|b c"];
deepStrictEqual(split("insert coin insert coins", phrases), ["insert coin", "insert", "coins"]);
deepStrictEqual(split("insert coin (2 €) a|b c reinsert coin", phrases), ["insert coin (2 €)", "a|b c", "reinsert", "coin"]);

const rest = (text, symbols) => text.slice(settled(text, symbols));
deepStrictEqual(["push", "push ", "push co", "pull", "p u"].map((text) => rest(text, ["push", "coin"])), ["", "", "co", "", ""]);
deepStrictEqual(["push insert", "insert ", "insert c", "insert coin", "insert x"].map((text) => rest(text, ["push", "insert coin"])),
  ["insert", "insert ", "insert c", "", ""]);

const cases = readFileSync(0, "utf8").trim().split("\n").map((line) => JSON.parse(line));
const near = (a, b, what) => ok(Math.abs(a - b) < 1e-4, `${what}: ${a} is not ${b}`);
let frames = 0;
for (const { machine, timing, input, expected, moments } of cases) {
  const run = trace(machine, input);
  deepStrictEqual(run, expected);
  for (const { time, glow, pulses, head, verdict } of moments) {
    const picture = frame(timing, run, time);
    deepStrictEqual([...picture.glow.keys()].sort(), glow.map(([state]) => state).sort());
    glow.forEach(([state, amount]) => near(picture.glow.get(state), amount, "glow"));
    deepStrictEqual(picture.pulses.map(({ wire }) => wire), pulses.map(([wire]) => wire));
    picture.pulses.forEach((pulse, i) => {
      near(pulse.tail, pulses[i][1], "tail");
      near(pulse.head, pulses[i][2], "head");
    });
    near(picture.head, head, "read head");
    near(picture.verdict, verdict, "verdict");
    frames += 1;
  }
}
console.log(`${cases.length} runs and ${frames} frames agree`);
