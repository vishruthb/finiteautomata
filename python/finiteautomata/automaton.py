"""The two classes of the package: a machine, and one run of it."""

from . import _core

# The annotations are quoted, so that the import loads nothing else.
TYPE_CHECKING = False
if TYPE_CHECKING:
    from collections.abc import Callable, Iterable
    from os import PathLike
    from pathlib import Path
    from typing import Any, Union

    from ._core import Theme

    Input = Union[str, Iterable[object]]


class FiniteAutomata(_core.Machine):
    """A deterministic or nondeterministic finite automaton.

    Describe it as text, one arrow per line:

        FiniteAutomata('''
            start q0
            accept q2

            q0 -a-> q1
            q1 -a,b-> q1
            q1 -b-> q2
        ''')

    or build it with calls, which can be chained and mixed with text:

        FiniteAutomata().start("q0").accept("q2").transition("q0", "a", "q1")

    A label such as ``a,b`` stands for two symbols, and an arrow without a
    label (``q0 --> q1``) is an ε-move, which reads no input.
    """

    def __init__(self, source: str = "") -> None:
        """Read a machine from text.

        Raises ValueError, with the line number, if the text is wrong.
        """
        if source != "":
            self._read(source)

    def check(self, input: "Input") -> "Run":
        """Run the machine on an input and return every step as a `Run`.

        The run is truthy if the machine accepts the input, prints as a line
        of text, and can be drawn as an animation:

            run = machine.check("1011")
            print(run)
            run.draw("run.mp4")

        In a str, each character is one symbol. If the machine has symbols
        that are longer than one character, spaces separate the symbols
        instead (``"push coin"``), and a symbol with a space inside stays
        whole. A list of symbols always works.
        """
        return Run(self, input)

    def draw(
        self,
        path: "str | PathLike[str]" = "automaton.svg",
        *,
        theme: "str | Theme" = "paper",
        scale: float = 2.0,
    ) -> "Path":
        """Draw the machine into a file and return its path.

        The suffix chooses the format: ``.svg``, ``.png``, or ``.html`` for a
        page that plays any input. Without a suffix the file is an SVG.
        Missing folders are created.

        `theme` is one of `THEMES` or a `Theme`. `scale` is the number of
        pixels per unit in a PNG.
        """
        return _save(path, self._paint, theme=theme, scale=scale)

    def show(self, *inputs: "Input", theme: "str | Theme" = "paper") -> None:
        """Open the machine in the browser and play inputs on it."""
        _browse(self._paint("html", "Finite automaton", theme, inputs=inputs))

    def _repr_html_(self) -> str:
        return self.svg()

    def __getstate__(self) -> "tuple[tuple[Any, ...], dict[str, Any]]":
        parts = self.states, self.start_state, self.accept_states, self.transitions
        return parts, self.__dict__

    def __setstate__(self, state: "tuple[tuple[Any, ...], dict[str, Any]]") -> None:
        (states, start, accepting, transitions), attributes = state
        build = _core.Machine  # A subclass may have builder methods of its own.
        build.state(self, *states)
        build.accept(self, *accepting)
        if start is not None:
            build.start(self, start)
        for source, symbol, target in transitions:
            build.transition(self, source, [symbol], target)
        self.__dict__.update(attributes)


class Run(_core.Trace):
    """One run of a machine on one input, made by `FiniteAutomata.check`.

    A run is truthy if the machine accepts the input. It keeps its own copy
    of the machine, so later changes to the machine do not affect it.
    """

    def __getnewargs__(self) -> "tuple[FiniteAutomata, list[str]]":
        # `copy` and `pickle` repeat the run.
        return FiniteAutomata(self._source()), self.input

    def draw(
        self,
        path: "str | PathLike[str]" = "run.svg",
        *,
        theme: "str | Theme" = "paper",
        scale: "float | None" = None,
        speed: float = 1.0,
    ) -> "Path":
        """Draw the run into a file and return its path.

        The suffix chooses the format: ``.mp4``, ``.gif`` or ``.svg`` for an
        animation, ``.html`` for a player, ``.png`` for the last frame.
        Without a suffix the file is an animated SVG. Missing folders are
        created.

        `theme` is one of `THEMES` or a `Theme`. `scale` is the number of
        pixels per unit; leave it out for a size that suits the format.
        `speed` multiplies the pace of the animation.
        """
        return _save(path, self._paint, theme=theme, scale=scale, speed=speed)

    def show(self, *, theme: "str | Theme" = "paper") -> None:
        """Play the run in the browser."""
        _browse(self._paint("html", " ".join(self._summary()[:2]), theme))

    def _repr_html_(self) -> str:
        from base64 import b64encode
        from html import escape

        # An image of its own keeps the animation apart from the page.
        picture = b64encode(self._paint("svg", "", "paper")).decode()
        return f'<img src="data:image/svg+xml;base64,{picture}" alt="{escape(str(self))}">'


def _save(path: "str | PathLike[str]", paint: "Callable[..., bytes]", **options: object) -> "Path":
    """Paint into a file, in the format that its suffix names."""
    from pathlib import Path

    path = Path(path)
    if not path.suffix:
        path = path.with_suffix(".svg")
    picture = paint(path.suffix[1:].lower(), path.stem, file=path, **options)
    if picture:
        # It could not be written there. If the folder was not the reason, the
        # second attempt says what is wrong.
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(picture)
    return path


def _browse(page: bytes) -> None:
    """Open a page in the browser, from a temporary file."""
    import webbrowser
    from pathlib import Path
    from tempfile import NamedTemporaryFile

    with NamedTemporaryFile(prefix="finiteautomata-", suffix=".html", delete=False) as file:
        file.write(page)
    address = Path(file.name).as_uri()
    if not webbrowser.open(address):
        print(f"Open {address} in a browser.")
