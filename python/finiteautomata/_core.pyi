from collections.abc import Iterable, Sequence
from os import PathLike
from typing import Any, final

from typing_extensions import Self

_Input = str | Iterable[object]

__version__: str
THEMES: tuple[str, ...]
"""The names of the available themes."""

class Machine:
    """The native half of `FiniteAutomata`."""

    def __new__(cls, *args: Any, **options: Any) -> Self: ...
    def state(self, *names: object) -> Self:
        """Add states, and return the machine for the next call.

        Arrows bring their own states, so this only matters for a state
        without arrows, and for the order. A name can be any object; it
        appears as `str()` writes it.
        """

    def start(self, name: object) -> Self:
        """Set the start state, and return the machine for the next call."""

    def accept(self, *names: object) -> Self:
        """Mark states as accepting, and return the machine for the next call."""

    def transition(self, source: object, symbols: _Input, target: object) -> Self:
        """Add an arrow for each symbol, and return the machine for the next call.

        In a str, commas separate the symbols: `"a,b"` adds two arrows, and
        `""` or `"ε"` adds an ε-move, which reads no input. Any other iterable
        gives the symbols one by one, exactly as they are.
        """

    @property
    def states(self) -> list[str]:
        """The names of all states, in order of first appearance."""

    @property
    def start_state(self) -> str | None:
        """The name of the start state, or None."""

    @property
    def accept_states(self) -> list[str]:
        """The names of the accepting states, in order of first appearance."""

    @property
    def transitions(self) -> list[tuple[str, str, str]]:
        """Every arrow as `(source, symbol, target)`, in order of first appearance.

        The symbol of an ε-move is `""`.
        """

    @property
    def alphabet(self) -> list[str]:
        """Every symbol that an arrow reads, in order of first appearance."""

    @property
    def is_deterministic(self) -> bool:
        """Whether no state has an ε-move, or two arrows for one symbol."""

    def accepts(self, input: _Input) -> bool:
        """Tell whether the machine accepts an input.

        This is much faster than `check`, which records every step.
        """

    def accepts_all(self, inputs: Iterable[_Input]) -> list[bool]:
        """Tell for each input whether the machine accepts it, on all cores."""

    def svg(self, *, theme: str | Theme = "paper") -> str:
        """Return the drawing as SVG text."""

    def _read(self, source: str) -> None: ...
    def _paint(
        self,
        format: str,
        title: str,
        theme: str | Theme,
        scale: float = 2.0,
        inputs: Sequence[_Input] = ...,
        file: PathLike[str] | None = None,
    ) -> bytes: ...

class Trace:
    """The native half of `Run`."""

    def __new__(cls, machine: Machine, input: _Input) -> Self: ...
    @property
    def accepted(self) -> bool:
        """Whether the machine accepts the input."""

    @property
    def input(self) -> list[str]:
        """The input, one item per symbol."""

    @property
    def steps(self) -> list[list[str]]:
        """The current states after the start and after each symbol.

        States that ε-moves reach are part of them.
        """

    @property
    def stuck_at(self) -> int | None:
        """The position of the first symbol that no current state could read.

        None if the run reached the end of the input.
        """

    def __bool__(self) -> bool: ...
    def _source(self) -> str: ...
    def _summary(self) -> tuple[str, str, str]: ...
    def _paint(
        self,
        format: str,
        title: str,
        theme: str | Theme,
        scale: float | None = None,
        speed: float = 1.0,
        file: PathLike[str] | None = None,
    ) -> bytes: ...

@final
class Theme:
    """The colours of a drawing.

    Start from the name of a theme (see `THEMES`) or from another `Theme`, and
    change any colour, written as `"#rgb"` or `"#rrggbb"`:

        Theme("night", active="#ffd166", background=None)

    `accept` marks accepting states and the verdict of a successful run,
    `reject` the verdict of a failed one, and `active` the run itself. A
    background of None is transparent.
    """

    background: str | None
    """Behind everything; None is transparent."""
    line: str
    """Arrows and the outlines of states."""
    text: str
    """Names and symbols."""
    fill: str
    """Inside a state."""
    accept: str
    """The rings of an accepting state, and the verdict of a successful run."""
    accept_fill: str
    """Inside an accepting state."""
    reject: str
    """The verdict of a failed run."""
    active: str
    """The current states and the arrows they take."""
    on_active: str
    """Names on top of `active`, `accept` or `reject`."""
    muted: str
    """Input that has been read."""

    def __new__(
        cls,
        base: str | Theme = "paper",
        *,
        background: str | None = ...,
        line: str = ...,
        text: str = ...,
        fill: str = ...,
        accept: str = ...,
        accept_fill: str = ...,
        reject: str = ...,
        active: str = ...,
        on_active: str = ...,
        muted: str = ...,
    ) -> Self: ...
