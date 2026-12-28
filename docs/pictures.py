"""Draw the pictures of the README again: python docs/pictures.py"""

import re
from pathlib import Path

from finiteautomata import THEMES, FiniteAutomata

HERE = Path(__file__).parent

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

divisible = FiniteAutomata("""
    start r0
    accept r0

    r0 -0-> r0
    r0 -1-> r1
    r1 -0-> r2
    r1 -1-> r0
    r2 -0-> r1
    r2 -1-> r2
""")


def main() -> None:
    run = abb.check("ababb")
    run.draw(HERE / "run-paper.svg", theme="paper")
    run.draw(HERE / "run-night.svg", theme="night")
    (HERE / "themes.svg").write_text(sheet([divisible.svg(theme=name) for name in THEMES]))


def sheet(drawings: list[str]) -> str:
    """Put drawings of one size side by side, two in a row."""
    size = re.search(r'width="(\d+)" height="(\d+)"', drawings[0])
    assert size
    width, height = map(int, size.groups())
    parts = [
        drawing.replace("<svg ", f'<svg x="{i % 2 * width}" y="{i // 2 * height}" ', 1)
        for i, drawing in enumerate(drawings)
    ]
    rows = (len(drawings) + 1) // 2
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{2 * width}" height="{rows * height}">\n'
        f"{''.join(parts)}</svg>\n"
    )


if __name__ == "__main__":
    main()
