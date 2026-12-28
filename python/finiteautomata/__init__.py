"""Finite automata: write them in a few lines, draw them, watch them run.

from finiteautomata import FiniteAutomata

parity = FiniteAutomata('''
    start even
    accept even

    even -0-> even
    even -1-> odd
    odd  -0-> odd
    odd  -1-> even
''')
parity.draw("parity.svg")
parity.check("1011").draw("run.mp4")
"""

from ._core import THEMES, Theme, __version__
from .automaton import FiniteAutomata, Run

__all__ = ["THEMES", "FiniteAutomata", "Run", "Theme", "__version__"]
