# finiteautomata

Beautiful finite automata diagrams and animated runs, from a few lines of Python.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/vishruthb/finiteautomata/main/docs/run-night.svg">
  <img alt="A four-state automaton reads a, b, a, b, b and accepts it" src="https://raw.githubusercontent.com/vishruthb/finiteautomata/main/docs/run-paper.svg">
</picture>

```bash
pip install finiteautomata
```

There is nothing else to install: no Graphviz, no Cairo, no ffmpeg.

## Draw a machine

```python
from finiteautomata import FiniteAutomata

abb = FiniteAutomata("""
    start q0
    accept q3

    q0 -b-> q0
    q0 -a-> q1
    q1 -a-> q1
    q1 -b-> q2
    q2 -a-> q1
    q2 -b-> q3
    q3 -a-> q1
    q3 -b-> q0
""")

abb.draw("abb.svg")   # or .png, or .html
```

The layout is automatic. Subscripts, loops, arrow curves and labels take care of themselves.

Machines can also be built in code:

```python
parity = FiniteAutomata().start("even").accept("even")
parity.transition("even", "0", "even").transition("even", "1", "odd")
parity.transition("odd", "0", "odd").transition("odd", "1", "even")
```

## Check an input

```python
run = abb.check("ababb")

bool(run)            # True
print(run)           # ababb accepted: q0 -a-> q1 -b-> q2 -a-> q1 -b-> q2 -b-> q3
run.draw("run.mp4")  # or .gif, .svg, .png, .html
```

To try inputs by hand, open the player. Type on the tape and watch the machine run:

```python
abb.show()
```

When only the answers matter:

```python
abb.accepts("ababb")                   # True
abb.accepts_all(["abb", "ab", "a"])    # [True, False, False]
```

Nondeterministic machines and ε-moves work everywhere. All current states light up at once.

## The notation

| Line | Meaning |
| --- | --- |
| `start q0` | The start state |
| `accept q1 q2` | Accepting states |
| `q0 -a-> q1` | On `a`, go from `q0` to `q1` |
| `q0 -a,b-> q1` | On `a` or `b` |
| `q0 --> q1` | An ε-move, which reads nothing |
| `"on hold" -"hang up"-> idle` | Quotes allow spaces and punctuation |
| `# note` | A comment |

Symbols may be whole words. Inputs are then split at spaces: `turnstile.check("coin push push")`. A symbol with a space inside stays whole.

Names and symbols can use Latin, Greek and Cyrillic letters and common mathematical signs such as `∅` and `⊥`. Other characters appear as an empty box.

## The command line

Save the notation in a file and skip Python:

```bash
finiteautomata draw abb.fa -o abb.svg
finiteautomata check abb.fa ababb ab -o runs.html
finiteautomata show abb.fa
```

`check` prints one line per input and exits with status 1 if any input is rejected, so it also fits in a test script.

## Themes

`paper` is the default. `ink` is plain black on white for print, `night` is dark, and `blueprint` is blue.

```python
from finiteautomata import Theme

abb.draw("abb.png", theme="night")
abb.draw("abb.png", theme=Theme("paper", background=None, accept="#7a3cff"))
```

![The same machine in four themes](https://raw.githubusercontent.com/vishruthb/finiteautomata/main/docs/themes.svg)

## Reference

### `FiniteAutomata(source="")`

| Build | |
| --- | --- |
| `.state(*names)` | Adds states. Arrows bring their own, so this is rarely needed. |
| `.start(name)` | Sets the start state. |
| `.accept(*names)` | Marks accepting states. |
| `.transition(source, symbols, target)` | Adds one arrow for each symbol in `"a,b"`. `""` or `"ε"` reads nothing. |

Each of these returns the machine, so calls can be chained.

| Look | |
| --- | --- |
| `.states`, `.start_state`, `.accept_states` | State names |
| `.transitions` | Tuples such as `("q0", "a", "q1")` |
| `.alphabet` | Every symbol that an arrow reads |
| `.is_deterministic` | Whether every step has at most one choice |

| Use | |
| --- | --- |
| `.draw(path, *, theme="paper", scale=2.0)` | Writes a `.svg`, `.png` or `.html` file and returns its path. |
| `.svg(*, theme="paper")` | Returns the drawing as text. |
| `.show(*inputs, theme="paper")` | Opens the player in the browser. |
| `.check(input)` | Runs one input and returns a `Run`. |
| `.accepts(input)`, `.accepts_all(inputs)` | Return the answers only, as fast as possible. |

An input is a string or a list of symbols. In a notebook, machines and runs show themselves.

### `Run`

| | |
| --- | --- |
| `.accepted` | The verdict. `bool(run)` is the same. |
| `.input` | The list of symbols |
| `.steps` | The current states after the start and after each symbol |
| `.stuck_at` | The position of the first symbol that no arrow could read, or `None` |
| `.draw(path, *, theme="paper", scale=None, speed=1.0)` | Writes a `.mp4`, `.gif`, `.svg`, `.html` or `.png` file and returns its path. |
| `.show(*, theme="paper")` | Plays the run in the browser. |

### `Theme(base="paper", **colors)`

The colours are `background`, `line`, `text`, `fill`, `accept`, `accept_fill`, `reject`, `active`, `on_active` and `muted`. A `background` of `None` is transparent. `THEMES` lists the names of the built-in themes.

## Speed

The time from Python to build a random machine with three arrows per state and draw it as SVG:

| States | Version 1 | Version 2 | |
| ---: | ---: | ---: | ---: |
| 3 | 59 µs | 17 µs | 3.5 times as fast |
| 10 | 167 µs | 63 µs | 2.7 times |
| 50 | 853 µs | 660 µs | 1.3 times |
| 100 | 1.7 ms | 0.18 ms | 9.5 times |
| 10,000 | 226 ms | 21 ms | 11 times |

Up to about 50 states, most of that time goes into the search for clear paths for arrows and labels, which version 1 did not do. Larger machines get simpler arrows.

The seven-second video of the run `ababb` above takes 59 ms, the GIF 26 ms. `accepts` reads a million symbols in 2 ms.

All numbers are medians on a laptop from 2019 (Intel Core i9-9880H, Python 3.14).

## From version 1

Version 2 is a new engine with a smaller interface. Calls that build a machine keep working if they pass their arguments by position. For the rest, see the [changelog](https://github.com/vishruthb/finiteautomata/blob/main/CHANGELOG.md).

## Development

The engine is written in Rust, and the package around it in Python.

```bash
uv venv && uv pip install -e . pytest
```

```bash
cargo test && uv run --no-sync pytest
```

## License

MIT. The bundled fonts, [STIX Two](https://github.com/stipub/stixfonts) and [JetBrains Mono](https://github.com/JetBrains/JetBrainsMono), come under the SIL Open Font License.
