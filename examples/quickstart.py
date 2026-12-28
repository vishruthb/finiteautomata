"""Draw a machine, check a few inputs, and film one run."""

from finiteautomata import FiniteAutomata

parity = FiniteAutomata("""
    start even
    accept even

    even -0-> even
    even -1-> odd
    odd  -0-> odd
    odd  -1-> even
""")

parity.draw("parity.svg")

for word in ("1011", "11", ""):
    print(parity.check(word))

parity.check("1011").draw("run.mp4")
