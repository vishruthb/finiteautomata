"""The command line: draw a machine, check inputs, or play them in the browser."""

from __future__ import annotations

import argparse
import os
import sys
from collections.abc import Callable
from io import TextIOWrapper
from pathlib import Path

from . import THEMES, FiniteAutomata, Run, __version__
from .automaton import _browse, _save


def main(argv: list[str] | None = None) -> int:
    """Run one command and return its exit status."""
    # Names and symbols hold characters that some code pages lack. Input may
    # come from an editor that adds a byte order mark or carriage returns.
    if isinstance(sys.stdin, TextIOWrapper):
        sys.stdin.reconfigure(encoding="utf-8-sig", newline=None)
    for stream in (sys.stdout, sys.stderr):
        if isinstance(stream, TextIOWrapper):
            stream.reconfigure(encoding="utf-8", errors="backslashreplace")
    parser = _parser()
    options = _parse(parser, argv)
    try:
        status: int = options.run(options)
        sys.stdout.flush()
        return status
    except KeyboardInterrupt:
        return 130
    except BrokenPipeError:
        # Whoever read the output has seen enough. The null device keeps the
        # interpreter quiet when it flushes what is left.
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        return 1
    except OSError as error:
        problem = f"{error.filename}: {error.strerror}" if error.filename else str(error)
    except ValueError as error:
        problem = str(error)
    print(f"{parser.prog}: {problem}", file=sys.stderr)
    return 2


def draw(options: argparse.Namespace) -> int:
    if Path(options.output or "").suffix.lower() in (".mp4", ".gif"):
        raise ValueError(f"{options.output} shows a run; use check FILE INPUT -o {options.output}")
    machine, name = _read(options.file)
    print(machine.draw(options.output or f"{name}.svg", theme=options.theme, scale=options.scale))
    return 0


def check(options: argparse.Namespace) -> int:
    inputs, output = options.inputs, options.output
    if not inputs and options.file != "-" and not sys.stdin.isatty():
        inputs = [line.rstrip("\n") for line in sys.stdin]
    if not inputs:
        raise ValueError("an input is missing")
    if output and len(inputs) != 1 and Path(output).suffix.lower() != ".html":
        raise ValueError(f"{output} can only show one input; use a .html file for several")

    machine, _ = _read(options.file)
    runs = [machine.check(input) for input in inputs]
    _print(runs)
    if output and len(runs) == 1:
        film = runs[0].draw(output, theme=options.theme, speed=options.speed)
        print(film, file=sys.stderr)
    elif output:
        page = _save(output, machine._paint, theme=options.theme, inputs=inputs)
        print(page, file=sys.stderr)
    return 0 if all(runs) else 1


def show(options: argparse.Namespace) -> int:
    machine, name = _read(options.file)
    _browse(machine._paint("html", name, options.theme, inputs=options.inputs))
    return 0


def _print(runs: list[Run]) -> None:
    """Print one line per run, in columns."""
    rows = [run._summary() for run in runs]
    width = max(len(input) for input, _, _ in rows)
    colours = {"accepted": "\033[32m", "rejected": "\033[31m"}
    if os.environ.get("NO_COLOR") or not sys.stdout.isatty():
        colours = {}
    elif os.name == "nt":
        os.system("")  # Older consoles show no colours before this.
    for input, verdict, path in rows:
        shown = f"{colours[verdict]}{verdict}\033[0m" if colours else verdict
        print(f"{input:{width}}  {shown}  {path}")


def _read(file: str) -> tuple[FiniteAutomata, str]:
    """Read a machine and find a name for it."""
    if file == "-":
        return FiniteAutomata(sys.stdin.read()), "automaton"
    path = Path(file)
    try:
        return FiniteAutomata(path.read_text(encoding="utf-8")), path.stem
    except ValueError as error:
        raise ValueError(f"{file}: {error}") from None


def _parse(parser: argparse.ArgumentParser, argv: list[str] | None) -> argparse.Namespace:
    """Parse the command line, with inputs on either side of the options."""
    options, extra = parser.parse_known_args(argv)
    # argparse gives up on inputs that follow an option.
    end = extra.index("--") if "--" in extra else len(extra)
    if extra and ("inputs" not in options or any(word.startswith("-") for word in extra[:end])):
        parser.error(f"unrecognized arguments: {' '.join(extra)}")
    if extra:
        options.inputs += extra[:end] + extra[end + 1 :]
    return options


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="finiteautomata",
        description="Draw finite automata and watch them run.",
        epilog='A machine is a text file: "start a", "accept b", "a -0-> b", one per line.',
    )
    parser.add_argument("--version", action="version", version=__version__)
    commands = parser.add_subparsers(metavar="command", required=True)

    def command(run: Callable[[argparse.Namespace], int], help: str) -> argparse.ArgumentParser:
        command = commands.add_parser(run.__name__, help=help, description=help)
        command.set_defaults(run=run)
        command.add_argument("file", help='the machine; "-" reads it from standard input')
        command.add_argument("--theme", choices=THEMES, default="paper", help="default: paper")
        return command

    drawing = command(draw, "draw the machine")
    drawing.add_argument("-o", dest="output", metavar="FILE", help="a .svg, .png or .html file")
    drawing.add_argument("--scale", type=float, default=2.0, help="pixels per unit in a .png")

    checking = command(check, "run inputs through the machine")
    checking.add_argument("inputs", nargs="*", help="default: the lines of standard input")
    checking.add_argument(
        "-o", dest="output", metavar="FILE", help="a .mp4, .gif, .svg, .png or .html file"
    )
    checking.add_argument(
        "--speed", type=float, default=1.0, help="pace of the animation, from 0.1 to 10"
    )

    showing = command(show, "play inputs in the browser")
    showing.add_argument("inputs", nargs="*", help="inputs to start with")
    return parser


if __name__ == "__main__":
    sys.exit(main())
