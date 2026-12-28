const { machine, inputs, words, timing } = JSON.parse(document.getElementById("data").textContent);
const [player, view, glow, pulses, tape, track, head, cells, field] =
  ["player", "view", "glow", "pulses", "tape", "track", "head", "cells", "field"].map(find);
const calm = matchMedia("(prefers-reduced-motion: reduce)");
const SPEEDS = [1, 2, 0.5];
/** Seconds that separate the end of one step from the start of the next. */
const HAIR = 1e-4;

/** The symbols on the tape. */
let input = [];
/** Whether the last symbol is still being typed. The run holds before it. */
let unfinished = false;
let run = trace(machine, []);
/** Moments at which the run can stand still. The first is just before the
 *  first move, so only a run that plays from zero waits a little. */
let stops = [];
/** Left edge and width of every cell, and of the end of the tape. */
let places = [];

let speed = 1;
/** The moment on screen and the moment it moves towards. */
let time = 0;
let goal = 0;
let playing = false;
/** Whether the run is catching up with somebody who types. */
let hurried = false;
let clock = 0;
let ticking = false;
let speech = 0;

function find(id) {
  return document.getElementById(id);
}

function make(tag, text = "", className = "") {
  const element = document.createElement(tag);
  element.textContent = text;
  element.className = className;
  return element;
}

// The input

/** Puts a listed input, or else the text of the field, on the tape and works
 *  out its run. The last symbol may still be unfinished, unless the text is
 *  `done`. Returns how many symbols from the start are the same as before. */
function load(listed, done) {
  const before = input;
  const { value } = field;
  const read = (text) => (words ? split(text, machine.symbols) : Array.from(text));
  const typing = words && !listed && !done && document.activeElement === field;
  const end = typing ? settled(value, machine.symbols) : value.length;
  unfinished = end < value.length;
  input = listed ?? read(value);
  run = trace(machine, unfinished ? read(value.slice(0, end)) : input);

  const { length } = run.moves;
  stops = Array.from({ length: length + 1 }, (_, count) => ready(count));
  if (!unfinished) {
    if (length) stops.pop();
    stops.push(begin(timing, length) + timing.verdict);
  }
  layOut();
  explain();
  mark();
  const changed = input.findIndex((symbol, i) => symbol !== before[i]);
  return changed < 0 ? input.length : changed;
}

/** When the run is about to make the move after `count` moves. */
function ready(count) {
  return begin(timing, count) - HAIR;
}

/** When the read head stands on symbol number `index`. */
function arrival(index) {
  const move = run.moves.findIndex(({ reads }) => reads === index);
  return ready(move < 0 ? run.moves.length : move);
}

function layOut() {
  const list = input.map((symbol) => make("span", symbol));
  if (!list.length) list.push(make("span", "ε", "empty"));
  // After a space the next word has a place already.
  else if (words && field.value.endsWith(" ")) list.push(make("span"));
  cells.replaceChildren(...list);
  position = 0;
  measure();
}

function measure() {
  const { left } = track.getBoundingClientRect();
  places = input.map((_, i) => {
    const box = cells.children[i].getBoundingClientRect();
    return { x: box.left - left, width: box.width };
  });
  const last = places.at(-1);
  places.push({ x: last ? last.x + last.width : 0, width: 0 });
  dissolve();
}

/** Tells the style how much of the tape is hidden at either end. */
function dissolve() {
  const { scrollLeft, scrollWidth, clientWidth } = tape;
  tape.style.setProperty("--before", `${scrollLeft}px`);
  tape.style.setProperty("--after", `${scrollWidth - clientWidth - scrollLeft}px`);
}

/** Says how the run ended, and why if it got stuck. */
function explain() {
  player.classList.toggle("accepted", run.accepted);
  find("word").textContent = run.accepted ? "accepted" : "rejected";
  find("reason").replaceChildren(...reasons());
}

function reasons() {
  if (machine.start === null) return ["there is no start state"];
  if (run.read === input.length) return [];
  const next = input[run.read];
  const symbol = next === " " ? "a space" : make("b", next);
  if (!machine.symbols.includes(next)) return [symbol, " is not in the alphabet"];
  const current = (run.moves.at(-1)?.states ?? run.start).map((state) => nameOf(state));
  if (current.length > 3) return [`none of ${current.length} current states has an arrow for `, symbol];
  const names = current.flatMap((name, i) => [i ? (i < current.length - 1 ? ", " : " and ") : "", name]);
  return [...names, current.length > 1 ? " have no arrow for " : " has no arrow for ", symbol];
}

/** A state name as the drawing writes it: a lone letter takes a subscript. */
function nameOf(state) {
  const name = make("i");
  const text = machine.states[state];
  let at = 0;
  for (const { 0: all, 1: letter, 2: below, index } of
    text.matchAll(/(?<![\p{L}\p{N}_])(\p{L})(_[\p{L}\p{N}]+|\d+(?![\p{L}\p{N}]))/gu)) {
    name.append(text.slice(at, index), letter, make("sub", below.replace(/^_/, "")));
    at = index + all.length;
  }
  name.append(text.slice(at));
  return name;
}

// Time

/** Sets off towards a moment. */
function go(moment, how = {}) {
  clearTimeout(speech);
  find("status").textContent = "";
  goal = moment;
  hurried = Boolean(how.hurried);
  if (calm.matches && !(how.playing && !hurried)) time = goal;
  playing = Boolean(how.playing) && time !== goal;
  if (time === goal) paint();
  if (time === goal || ticking) {
    update();
    if (time === goal) announce();
    return;
  }
  ticking = true;
  clock = performance.now();
  requestAnimationFrame(tick);
  update();
}

function tick(now) {
  const passed = Math.max(0, Math.min(now - clock, 100)) / 1000;
  clock = now;
  const gap = goal - time;
  const steps = Math.abs(gap) / (timing.travel + timing.rest);
  const whole = begin(timing, run.moves.length) + timing.closing;
  // A run that catches up is faster the further it is behind, so that even a
  // long input takes a few seconds only.
  const pace = playing && !hurried
    ? Math.max(speed, whole / timing.longest)
    : speed * Math.max(1, steps) ** 1.25 * (gap < 0 ? 2 : 1);
  time = Math.abs(gap) <= pace * passed ? goal : time + Math.sign(gap) * pace * passed;
  paint();
  ticking = time !== goal;
  if (ticking) return requestAnimationFrame(tick);
  playing = false;
  update();
  announce();
}

function play() {
  if (time >= stops.at(-1)) time = 0;
  go(stops.at(-1), { playing: true });
}

function toggle() {
  playing ? go(time) : play();
}

function step(forward) {
  time = Math.max(time, stops[0]);
  const from = ticking && !playing ? goal : time;
  const next = forward
    ? stops.find((stop) => stop > from + 2 * HAIR)
    : stops.findLast((stop) => stop < from - 2 * HAIR);
  if (next !== undefined) go(next);
}

/** Shows a moment without the way there. */
function jump(moment) {
  time = moment;
  go(moment);
}

// The picture

let lit = new Map();
/** Where the read head was drawn last. */
let position = 0;

function paint() {
  const moment = calm.matches ? stops.findLast((stop) => stop <= time + HAIR) ?? stops[0] : time;
  const picture = frame(timing, run, moment);
  const { children } = glow;
  lit.forEach((_, state) => {
    if (!picture.glow.has(state)) children[state].style.opacity = "";
  });
  picture.glow.forEach((amount, state) => (children[state].style.opacity = amount));
  const moved = picture.glow.size !== lit.size || [...lit.keys()].some((state) => !picture.glow.has(state));
  lit = picture.glow;
  if (moved) follow();

  drawPulses(picture.pulses);
  drawTape(picture.head);
  player.style.setProperty("--verdict", picture.verdict);
}

/** Each pulse is one dash of the wire's own path, with a dot at its head. */
function drawPulses(list) {
  const { children } = pulses;
  for (const dot of [...pulses.querySelectorAll("circle")]) {
    if (!list.some(({ wire }) => String(wire) === dot.dataset.wire)) {
      children[dot.dataset.wire].style.visibility = "";
      dot.remove();
    }
  }
  for (const { wire, tail, head } of list) {
    const path = children[wire];
    path.style.visibility = "visible";
    path.style.strokeDasharray = `${head - tail} 3`;
    path.style.strokeDashoffset = -tail;
    let dot = pulses.querySelector(`circle[data-wire="${wire}"]`);
    if (!dot) {
      dot = document.createElementNS(pulses.namespaceURI, "circle");
      dot.dataset.wire = wire;
      pulses.append(dot);
    }
    const { x, y } = path.getPointAtLength(path.getTotalLength() * head);
    dot.setAttribute("cx", x);
    dot.setAttribute("cy", y);
    dot.setAttribute("r", timing.dot * Math.min(1, (1 - head) / timing.landing));
  }
}

function drawTape(at) {
  const index = Math.floor(at);
  const slide = at - index;
  const here = places[index];
  const next = places[index + 1] ?? here;
  const x = here.x + (next.x - here.x) * slide;
  const width = here.width + (next.width - here.width) * slide;
  head.style.transform = `translateX(${x}px)`;
  head.style.width = `${width}px`;
  // Somebody who types looks at the caret. Otherwise the head stays in the
  // middle while the run plays, and in view when it does not.
  if (!hurried) {
    const middle = x + (width - tape.clientWidth) / 2;
    const slack = playing ? 0 : Math.max(0, (tape.clientWidth - width) / 2 - 24);
    tape.scrollLeft = Math.min(Math.max(tape.scrollLeft, middle - slack), middle + slack);
  }
  // Only the symbols that the head has passed since the last time change.
  const last = Math.min(Math.ceil(Math.max(at, position)), input.length - 1);
  for (let i = Math.floor(Math.min(at, position)); i <= last; i += 1) {
    const { classList, style } = cells.children[i];
    classList.toggle("read", i < at);
    style.setProperty("--under", Math.max(0, 1 - Math.abs(at - i)));
  }
  position = at;
}

/** Keeps the current states in view when the drawing is larger than it. */
function follow() {
  if (view.scrollWidth <= view.clientWidth && view.scrollHeight <= view.clientHeight) return;
  const boxes = [...lit.keys()].map((state) => glow.children[state].getBoundingClientRect());
  if (!boxes.length) return;
  const area = view.getBoundingClientRect();
  const off = (low, high, from, to) => {
    const least = Math.min(...boxes.map((box) => box[low]));
    const most = Math.max(...boxes.map((box) => box[high]));
    return least < from + 16 || most > to - 16 ? (least + most) / 2 - (from + to) / 2 : 0;
  };
  view.scrollBy({
    left: off("left", "right", area.left, area.right),
    top: off("top", "bottom", area.top, area.bottom),
    behavior: calm.matches ? "auto" : "smooth",
  });
}

// Controls

function update() {
  const button = find("play");
  button.classList.toggle("playing", playing);
  button.setAttribute("aria-label", playing ? "Pause" : "Play");
  find("back").setAttribute("aria-disabled", goal <= stops[0]);
  find("forward").setAttribute("aria-disabled", !playing && goal >= stops.at(-1));
}

/** Tells screen readers where the run stands, once it stands still. */
function announce() {
  clearTimeout(speech);
  speech = setTimeout(() => {
    const done = !unfinished && time >= stops.at(-1);
    const names = [...lit.keys()].map((state) => machine.states[state]);
    const reason = find("reason").textContent;
    find("status").textContent = done
      ? find("word").textContent + (reason && `, ${reason}`)
      : names.join(", ");
  }, 400);
}

const texts = inputs.map((list) => list.join(words ? " " : ""));

function listInputs() {
  const check = '<svg viewBox="0 0 14 14" aria-hidden="true"><path d="M2.5 7.5 5.75 10.75 11.5 3.75"/></svg>';
  const cross = '<svg viewBox="0 0 14 14" aria-hidden="true"><path d="m3 3 8 8M11 3l-8 8"/></svg>';
  find("inputs").append(...texts.map((text, i) => {
    const { accepted } = trace(machine, inputs[i]);
    const button = make("button", "", accepted ? "accepted" : "");
    button.type = "button";
    button.title = text;
    button.setAttribute("aria-label", `${text || "ε"}, ${accepted ? "accepted" : "rejected"}`);
    button.innerHTML = accepted ? check : cross;
    button.prepend(text ? make("span", text) : make("i", "ε"));
    button.addEventListener("click", () => choose(i));
    const item = make("li");
    item.append(button);
    return item;
  }));
}

/** Marks the listed input that is on the tape. */
function mark() {
  const same = (list) => list.length === input.length && list.every((symbol, i) => symbol === input[i]);
  find("inputs").querySelectorAll("button").forEach((button, i) => {
    button.setAttribute("aria-pressed", same(inputs[i]));
  });
}

function choose(index) {
  field.value = texts[index];
  load(inputs[index]);
  time = 0;
  play();
}

field.addEventListener("input", ({ isComposing }) => {
  if (words && !isComposing) {
    // One space between words, so that the caret and the cells agree.
    const { value, selectionStart: caret } = field;
    const tidy = (text) => text.replace(/^\s+|\s+(?=\s)/g, "");
    if (tidy(value) !== value) {
      field.value = tidy(value);
      const at = tidy(value.slice(0, caret)).length;
      field.setSelectionRange(at, at);
    }
  }
  const same = load();
  // The browser looked for the caret before the tape grew.
  if (field.selectionEnd === field.value.length) tape.scrollLeft = tape.scrollWidth;
  // What comes after the symbol that stopped a run changes nothing.
  if (same <= run.read) time = Math.min(time, arrival(same));
  time = Math.min(time, stops.at(-1));
  go(stops.at(-1), { playing: true, hurried: true });
});

field.addEventListener("click", ({ clientX }) => {
  if (field.selectionStart !== field.selectionEnd) return;
  const x = clientX - track.getBoundingClientRect().left;
  const index = places.findIndex((place) => x >= place.x && x < place.x + place.width);
  if (index >= 0) jump(index < run.read ? arrival(index) : stops.at(-1));
});

/** Takes the symbol that is still being typed as it is. */
function finish() {
  load(null, true);
  go(stops.at(-1), { playing: true, hurried: true });
}

field.addEventListener("blur", () => {
  if (unfinished) finish();
});

tape.addEventListener("scroll", dissolve);
new ResizeObserver(() => {
  measure();
  paint();
  // Only a drawing that scrolls takes the focus, since it then needs the arrows.
  if (view.scrollWidth > view.clientWidth || view.scrollHeight > view.clientHeight) view.tabIndex = 0;
  else view.removeAttribute("tabindex");
}).observe(view);
document.fonts.ready.then(() => {
  measure();
  paint();
});

find("play").addEventListener("click", toggle);
find("restart").addEventListener("click", () => {
  time = 0;
  play();
});
find("back").addEventListener("click", () => step(false));
find("forward").addEventListener("click", () => step(true));
find("speed").addEventListener("click", ({ currentTarget }) => {
  speed = SPEEDS[(SPEEDS.indexOf(speed) + 1) % SPEEDS.length];
  currentTarget.textContent = `${speed}x`;
  currentTarget.setAttribute("aria-label", `Speed ${speed}x`);
});

// After a click with a pointer the keys act on the run, not on the button.
addEventListener("click", ({ detail, target }) => {
  if (detail) target.closest("button")?.blur();
});

addEventListener("keydown", (event) => {
  const { key, target } = event;
  if (event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return;
  if (target === field) {
    if (key === "Enter") unfinished ? finish() : toggle();
    if (key === "Escape") field.blur();
    return;
  }
  const act = {
    " ": toggle,
    ArrowLeft: () => step(false),
    ArrowRight: () => step(true),
    Home: () => jump(stops[0]),
    End: () => jump(stops.at(-1)),
  }[key];
  if (act) {
    // Space presses a focused button, and arrows scroll a focused drawing.
    if (key === " " ? target.closest("button") : target === view && key.startsWith("Arrow")) return;
    event.preventDefault();
    act();
  } else if (key.length === 1 || key === "Backspace") {
    // Any other character belongs on the tape.
    field.focus();
    field.setSelectionRange(field.value.length, field.value.length);
  }
});

player.classList.toggle("words", words);
if (inputs.length > 1) listInputs();
load();
if (texts.length) {
  choose(0);
} else {
  jump(machine.start === null ? stops.at(-1) : stops[0]);
  if (window === top) field.focus({ preventScroll: true });
}
