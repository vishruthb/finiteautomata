// Runs a machine on typed input and says how each moment looks. This is
// trace.rs and timeline.rs once more; a test holds them to the same answers.

const EPSILON = -1;

/** Splits text at its spaces. A symbol such as "insert coin" stays whole. */
function split(text, symbols) {
  const phrases = symbols
    .filter((symbol) => /^\S.*\s.*\S$/.test(symbol))
    .sort((a, b) => b.length - a.length)
    .map((symbol) => symbol.replace(/[^\w\s]/g, "\\$&"));
  return text.match(new RegExp(`(?:${[...phrases, "\\S+"].join("|")})(?!\\S)`, "g")) ?? [];
}

/** Where in `text` an unfinished symbol begins, or the end of the text. */
function settled(text, symbols) {
  for (const { index } of text.matchAll(/(?<!\S)\S/g)) {
    const tail = text.slice(index);
    if (symbols.includes(tail)) break;
    if (symbols.some((symbol) => symbol.startsWith(tail))) return index;
  }
  return text.length;
}

/** Runs `machine` on a list of symbols and records every step. */
function trace(machine, input) {
  const { states: names, symbols, wires, start, accepting } = machine;
  const run = { start: start === null ? [] : [start], moves: [], read: 0, accepted: false };
  if (start === null) return run;

  const ids = new Map(symbols.map((symbol, id) => [symbol, id]));
  const leaving = names.map(() => []);
  wires.forEach(([from], wire) => leaving[from].push(wire));

  const ascending = (a, b) => a - b;
  /** The wires that `states` can take on a symbol, and where they lead. */
  const follow = (states, symbol, known) => {
    const taken = [];
    const next = new Set();
    for (const state of states) {
      for (const wire of leaving[state]) {
        const [, to, carried] = wires[wire];
        if (carried.includes(symbol) && !known?.has(to)) {
          taken.push(wire);
          next.add(to);
        }
      }
    }
    return { taken: taken.sort(ascending), next: [...next].sort(ascending) };
  };

  let states = run.start;
  /** Follows ε-wires one layer at a time until nothing new turns up. */
  const settle = () => {
    const known = new Set(states);
    for (let layer = states; ;) {
      const { taken, next } = follow(layer, EPSILON, known);
      if (!next.length) return;
      next.forEach((state) => known.add(state));
      states = [...known].sort(ascending);
      run.moves.push({ reads: null, taken, states });
      layer = next;
    }
  };

  settle();
  for (const symbol of input) {
    const { taken, next } = follow(states, ids.get(symbol));
    if (!next.length) return run;
    states = next;
    run.moves.push({ reads: run.read, taken, states });
    run.read += 1;
    settle();
  }
  run.accepted = states.some((state) => accepting.includes(state));
  return run;
}

/** Slow, fast, slow. */
function ease(t) {
  t = Math.min(Math.max(t, 0), 1);
  return t * t * (3 - 2 * t);
}

/** When move number `index` sets off, in seconds at normal speed. */
function begin(timing, index) {
  return timing.opening + index * (timing.travel + timing.rest);
}

/** The picture at `time` seconds, at normal speed. */
function frame(timing, run, time) {
  const { travel, rest, fadeOut, fadeIn, tailLag, verdict } = timing;
  const { moves } = run;
  const index = Math.floor((time - timing.opening) / (travel + rest));
  if (index < 0 || index >= moves.length) {
    const done = index >= 0;
    const states = done && moves.length ? moves.at(-1).states : run.start;
    return {
      glow: new Map(states.map((state) => [state, 1])),
      pulses: [],
      head: done ? run.read : 0,
      verdict: done ? ease((time - begin(timing, moves.length)) / verdict) : 0,
    };
  }
  const move = moves[index];
  const before = index ? moves[index - 1].states : run.start;
  const spent = time - begin(timing, index);
  const t = Math.min(spent / travel, 1);

  // An ε-step adds states without leaving the old ones.
  const leaving = move.reads === null ? 1 : 1 - ease(t / fadeOut);
  const arriving = ease((t - fadeIn) / (1 - fadeIn));
  const glow = new Map();
  if (leaving > 0) before.forEach((state) => glow.set(state, leaving));
  if (arriving > 0) {
    move.states.forEach((state) => glow.set(state, Math.max(glow.get(state) ?? 0, arriving)));
  }
  const way = 1 - tailLag;
  const head = ease(t / way);
  const tail = ease((t - tailLag) / way);
  const read = moves.slice(0, index).filter((move) => move.reads !== null).length;
  return {
    glow,
    pulses: t < 1 ? move.taken.map((wire) => ({ wire, tail, head })) : [],
    head: read + (move.reads === null ? 0 : ease((spent - travel) / rest)),
    verdict: 0,
  };
}
