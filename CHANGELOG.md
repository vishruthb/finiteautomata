# Changelog

## 2.0.0

A new engine, written in Rust for this package. It replaces the old renderer in full.

### New

- Curved arrows, real subscripts, automatic layout and four themes: `paper`, `ink`, `night` and `blueprint`.
- `check(input)` runs an input and returns a `Run`, which prints as one line and draws itself as a video, a GIF, an animated SVG or a web page.
- `show()` opens a player in the browser: type an input and watch the machine read it.
- `accepts(input)` and `accepts_all(inputs)` for answers without a picture.
- Machines can be written as text: `FiniteAutomata("q0 -a-> q1")`.
- A command line: `finiteautomata draw`, `check` and `show`.
- Nondeterministic machines and ε-moves work everywhere.
- Type hints, and drawings in notebooks.

### Changed

- `draw(path)` writes one file, takes the format from its suffix and returns its `Path`. In version 1 it returned a dictionary.
- PNG files need no extra package. `pip install finiteautomata[cairo]` is now simply `pip install finiteautomata`.
- A comma in `transition` separates symbols: `"a,b"` adds two arrows.
- `states`, `start_state`, `accept_states` and `transitions` are read-only. The lists keep the order in which things were added; `states` and `accept_states` used to be sets.
- Arguments have new names: `transition(source, symbols, target)`, `start(name)` and `draw(path)`. Calls that pass them by position keep working.
- State names are text: `start(0)` makes the state `"0"`.
- `""` and `"ε"` stand for a move that reads nothing. A repeated arrow counts once.
- `draw()` without a path writes `automaton.svg`, no longer `fsm.svg`. A name with a dot needs its suffix: `draw("fsm.v2.svg")`.
- Python 3.9 is the oldest supported version.

### Removed

| Version 1 | Version 2 |
| --- | --- |
| `draw("demo", formats=("svg", "png"))` | `draw("demo.svg")`, then `draw("demo.png")` |
| `draw("demo", view=True)` | `show()` |
| `draw("demo", format="png")` | `draw("demo.png")` |
| `configure_renderer(formats=..., theme=...)` | The suffix and the `theme` of `draw` |
| Gaps, padding and radius in `configure_renderer`, `RendererConfig` | Nothing: the layout is automatic |
| `RendererTheme(state_fill=..., state_border=...)` | `Theme(fill=..., line=...)`, with new colour names |
