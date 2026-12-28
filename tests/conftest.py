import pytest
from finiteautomata import FiniteAutomata

PARITY = """
    start even
    accept even

    even -0-> even
    even -1-> odd
    odd  -0-> odd
    odd  -1-> even
"""


@pytest.fixture
def parity() -> FiniteAutomata:
    """Accepts words with an even number of ones."""
    return FiniteAutomata(PARITY)


@pytest.fixture
def ends_in_ab() -> FiniteAutomata:
    """Accepts words that end in ab; not deterministic."""
    machine = FiniteAutomata().start("q0").accept("q2")
    return (
        machine.transition("q0", "a,b", "q0")
        .transition("q0", "a", "q1")
        .transition("q1", "b", "q2")
    )
