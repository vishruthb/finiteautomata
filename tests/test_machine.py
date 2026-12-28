"""Building machines, asking about them, and copying them."""

import copy
import gc
import inspect
import itertools
import pickle
import random
import weakref
from concurrent.futures import ThreadPoolExecutor
from enum import Enum

import pytest
from finiteautomata import FiniteAutomata


def test_text_describes_a_machine(parity):
    assert parity.states == ["even", "odd"]
    assert parity.start_state == "even"
    assert parity.accept_states == ["even"]
    assert parity.alphabet == ["0", "1"]
    assert parity.transitions == [
        ("even", "0", "even"),
        ("even", "1", "odd"),
        ("odd", "0", "odd"),
        ("odd", "1", "even"),
    ]


def test_calls_describe_the_same_machine(parity):
    built = FiniteAutomata().start("even").accept("even")
    for state, symbol, target in parity.transitions:
        built.transition(state, symbol, target)
    assert str(built) == str(parity)


def test_every_builder_call_returns_the_machine():
    machine = FiniteAutomata()
    assert machine.state("a", "b") is machine
    assert machine.start("a") is machine
    assert machine.accept("a", "b") is machine
    assert machine.transition(source="a", symbols="x", target="b") is machine
    assert machine.states == machine.accept_states == ["a", "b"]


def test_a_new_machine_is_empty():
    machine = FiniteAutomata()
    assert machine.states == machine.accept_states == machine.transitions == machine.alphabet == []
    assert machine.start_state is None
    assert not machine.accepts("")


def test_text_and_calls_mix():
    machine = FiniteAutomata("start a\na -x-> b").accept("b").transition("b", "x", "c")
    assert machine.states == ["a", "b", "c"]
    assert machine.accepts("x")


def test_wrong_text_names_the_line():
    with pytest.raises(ValueError, match=r"^line 3: "):
        FiniteAutomata("start a\na -x-> b\nwhat is this")


def test_any_object_can_be_a_name():
    machine = FiniteAutomata().start(0).transition(0, "x", (1, 2)).transition((1, 2), "x", "0")
    assert machine.states == ["0", "(1, 2)"]


def test_text_enums_stand_for_their_values():
    class Coin(str, Enum):
        IN = "in"

    machine = FiniteAutomata().start(Coin.IN).accept("x").transition(Coin.IN, Coin.IN, "x")
    machine.transition("x", [Coin.IN], "x")
    assert machine.states == ["in", "x"]
    assert machine.alphabet == ["in"]
    assert machine.accepts([Coin.IN])


@pytest.mark.parametrize(
    ("symbols", "expected"),
    [
        ("a", ["a"]),
        ("a,b", ["a", "b"]),
        ("a, b", ["a", "b"]),
        ("push", ["push"]),
        ("", [""]),
        ("ε", [""]),
        (",", [","]),
        (["a", ","], ["a", ","]),
        (["a,b"], ["a,b"]),
        (("", "x"), ["", "x"]),
        (range(3), ["0", "1", "2"]),
        (set("hgfedcba"), list("abcdefgh")),
        (frozenset(range(12)), [str(number) for number in range(12)]),
        ([], []),
    ],
)
def test_symbols(symbols, expected):
    machine = FiniteAutomata().transition("p", symbols, "q")
    assert [symbol for _, symbol, _ in machine.transitions] == expected
    assert machine.alphabet == [symbol for symbol in expected if symbol]


def test_symbols_of_another_type_are_an_error():
    with pytest.raises(TypeError, match="symbols must be a str or an iterable of symbols, not int"):
        FiniteAutomata().transition("p", 0, "q")


def test_errors_inside_an_iterable_come_through(parity):
    class Broken:
        def __iter__(self):
            raise KeyError("broken")

    for call in (parity.accepts, parity.check, lambda it: parity.transition("p", it, "q")):
        with pytest.raises(KeyError, match="broken"):
            call(Broken())


def test_wrong_text_is_an_error():
    # None is no text, although it is as false as an empty one.
    with pytest.raises(TypeError):
        FiniteAutomata(None)


@pytest.mark.parametrize(
    ("call", "message"),
    [
        (lambda it: it.transition("a", "x"), "missing 1 required positional argument: 'target'"),
        (lambda it: it.transition("a", "x", "b", "c"), "takes 3 positional arguments but 4"),
        (lambda it: it.transition("a", "x", goal="b"), "unexpected keyword argument 'goal'"),
        (lambda it: it.transition("a", "x", "b", target="b"), "multiple values for argument"),
        (lambda it: it.start(), "missing 1 required positional argument: 'name'"),
        (lambda it: it.start("a", "b"), "takes 1 positional arguments but 2 were given"),
        (lambda it: it.state(name="a"), "unexpected keyword argument 'name'"),
        (lambda it: it.accepts(), "missing 1 required positional argument: 'input'"),
        (lambda it: FiniteAutomata.state("a"), "'str' object"),
    ],
)
def test_wrong_calls_are_errors(call, message):
    machine = FiniteAutomata()
    with pytest.raises(TypeError, match=message):
        call(machine)
    assert machine.states == []


HALF = "\ud800"  # one half of a surrogate pair, which is no text


@pytest.mark.parametrize("wrong", [HALF, "long " * 20 + HALF])
def test_names_that_are_no_text_fail_at_once(wrong):
    machine = FiniteAutomata()
    for call in (
        lambda: machine.state(wrong),
        lambda: machine.start(wrong),
        lambda: machine.accept(wrong),
        lambda: machine.transition(wrong, "x", "b"),
        lambda: machine.transition("a", wrong, "b"),
        lambda: machine.transition("a", "x", wrong),
        lambda: machine.transition("a", ["x", wrong], "b"),
        lambda: machine.accepts(wrong),
        lambda: machine.accepts([wrong]),
    ):
        with pytest.raises(UnicodeEncodeError):
            call()
    assert machine.states == machine.alphabet == []


@pytest.mark.parametrize("letter", ["q", "é", "状", "🙂", "\0"])
@pytest.mark.parametrize("length", [1, 31, 32, 33, 5000])
def test_names_and_words_of_any_length_and_script(letter, length):
    name = letter * length
    machine = FiniteAutomata().start(name).transition(name, [letter], name).accept(name)
    machine.transition(name, name + "!", "end")
    assert machine.states == [name, "end"]
    assert machine.alphabet == [letter, name + "!"]
    single = FiniteAutomata().start(0).accept(0).transition(0, [letter], 0)
    for _ in range(2):  # the first question also prepares the machine
        assert single.accepts(name)
        assert not single.accepts(name + "!")


def test_many_names_and_labels():
    machine, arrows = FiniteAutomata(), []
    for index in range(3000):
        # New strings each time, so that equal names are not one object.
        source, target = f"q{index}", f"q{index * 7 % 3000}"
        machine.transition(source, f"s{index % 1700},t", target)
        arrows += [(source, f"s{index % 1700}", target), (source, "t", target)]
    assert machine.transitions == arrows
    assert len(machine.states) == 3000
    assert len(machine.alphabet) == 1701


def test_questions_between_the_calls_do_not_matter():
    calls = [
        lambda it: it.state("z", "y"),
        lambda it: it.transition("b", "x,y", "a"),
        lambda it: it.accept("c", "a"),
        lambda it: it.transition("a", ["y", "x,y"], "z"),
        lambda it: it.start("d"),
        lambda it: it.start("b"),
        lambda it: it.transition("e", [], "f"),
    ]
    silent, asked = FiniteAutomata(), FiniteAutomata()
    for call in calls:
        call(silent)
        call(asked)
        asked.accepts("x")
    assert silent.states == asked.states == ["z", "y", "b", "a", "c", "d", "e", "f"]
    assert silent.alphabet == asked.alphabet == ["x", "y", "x,y"]
    assert silent.start_state == asked.start_state == "b"
    assert silent.accept_states == asked.accept_states == ["a", "c"]
    assert silent.transitions == asked.transitions


def test_the_builder_can_be_inspected():
    assert str(inspect.signature(FiniteAutomata().transition)) == "(source, symbols, target)"
    assert str(inspect.signature(FiniteAutomata().accept)) == "(*names)"
    assert FiniteAutomata.transition.__name__ == "transition"


def test_a_repeated_arrow_counts_once():
    machine = FiniteAutomata().transition("p", "a", "q").transition("p", "a,a", "q")
    assert machine.transitions == [("p", "a", "q")]
    assert machine.is_deterministic
    assert repr(machine) == "<FiniteAutomata: 2 states, 1 transition>"


def test_is_deterministic(parity, ends_in_ab):
    assert parity.is_deterministic
    assert not ends_in_ab.is_deterministic
    assert not FiniteAutomata().transition("p", "", "q").is_deterministic


def test_properties_are_copies(parity):
    parity.states.append("other")
    assert parity.states == ["even", "odd"]
    with pytest.raises(AttributeError):
        parity.states = []


def test_accepts(parity):
    assert parity.accepts("")
    assert parity.accepts("11")
    assert not parity.accepts("1011")
    assert not parity.accepts("112")
    assert parity.accepts(["1", "1"])
    assert parity.accepts(iter("11"))
    assert parity.accepts([1, 1])


def test_long_symbols_are_separated_by_spaces():
    machine = FiniteAutomata(
        "start locked\naccept open\nlocked -push-> locked\nlocked -coin-> open"
    )
    assert machine.accepts("push coin")
    assert machine.accepts(["push", "coin"])
    assert not machine.accepts("pushcoin")


def test_symbols_with_a_space_stay_whole():
    machine = FiniteAutomata('start talk\naccept idle\ntalk -"hang up",hold-> idle')
    assert machine.accepts("hang up")
    assert machine.check(" hang up ").input == ["hang up"]
    assert machine.check("hang on").input == ["hang", "on"]
    assert machine.accepts_all(["hang up", "hang", "hold"]) == [True, False, True]


def test_accepts_all(parity):
    assert parity.accepts_all(["", "1", "11"]) == [True, False, True]
    assert parity.accepts_all(word for word in ("1", ["1", "1"])) == [False, True]
    assert parity.accepts_all([]) == []


@pytest.mark.parametrize("wrong", [None, 3])
def test_wrong_inputs(parity, wrong):
    message = "an input must be a str or an iterable of symbols"
    for call in (parity.accepts, parity.check, lambda input: parity.accepts_all([input])):
        with pytest.raises(TypeError, match=message):
            call(wrong)


def test_accepts_all_refuses_one_str(parity):
    with pytest.raises(TypeError, match="not one str"):
        parity.accepts_all("1011")


def test_a_change_reaches_the_next_answer(parity):
    drawings = {parity.svg()}
    for count in range(1, 30):
        assert not parity.accepts("2" * count)
        parity.transition("even" if count == 1 else f"s{count - 1}", "2", f"s{count}")
        parity.accept(f"s{count}")
        assert parity.accepts("2" * count)
        drawings.add(parity.svg())
    assert len(drawings) == 30


def simulate(machine: FiniteAutomata, word: str) -> bool:
    """The textbook algorithm, for comparison."""

    def close(states):
        states = set(states)
        while True:
            more = {t for s, symbol, t in machine.transitions if s in states and symbol == ""}
            if more <= states:
                return states
            states |= more

    states = close({machine.start_state})
    for letter in word:
        states = close(
            t for s, symbol, t in machine.transitions if s in states and symbol == letter
        )
    return not states.isdisjoint(machine.accept_states)


@pytest.mark.parametrize("seed", range(40))
def test_random_machines_agree_with_a_simulator(seed):
    choice = random.Random(seed)
    size = choice.randint(1, 7)
    symbols = ["a", "b", ""] if seed % 2 else ["a", "b"]
    machine = FiniteAutomata().start(0)
    for _ in range(choice.randint(0, 3 * size)):
        machine.transition(choice.randrange(size), choice.choice(symbols), choice.randrange(size))
    machine.accept(*(choice.randrange(size) for _ in range(2)))

    words = [
        "".join(word) for length in range(6) for word in itertools.product("abc", repeat=length)
    ]
    words = choice.sample(words, 60)
    expected = [simulate(machine, word) for word in words]
    assert [machine.accepts(word) for word in words] == expected
    assert machine.accepts_all(words) == expected
    assert [machine.check(word).accepted for word in words] == expected


def test_copies_are_equal_and_independent(ends_in_ab):
    ends_in_ab.state("alone", "start", 'odd "name"')
    for twin in (
        copy.copy(ends_in_ab),
        copy.deepcopy(ends_in_ab),
        pickle.loads(pickle.dumps(ends_in_ab)),
        FiniteAutomata(str(ends_in_ab)),
    ):
        assert type(twin) is FiniteAutomata
        assert twin.states == ends_in_ab.states
        assert twin.start_state == ends_in_ab.start_state
        assert twin.accept_states == ends_in_ab.accept_states
        assert sorted(twin.transitions) == sorted(ends_in_ab.transitions)
        twin.state("new")
        assert "new" not in ends_in_ab.states


def test_copies_keep_the_order():
    machine = FiniteAutomata("p -a-> q\np -b-> r\np -c-> q\nstart p")
    for twin in copy.copy(machine), copy.deepcopy(machine), pickle.loads(pickle.dumps(machine)):
        assert twin.transitions == machine.transitions
        assert twin.alphabet == machine.alphabet
        assert twin.svg() == machine.svg()


class Counter(FiniteAutomata):
    """Accepts words whose length is a multiple of `size`."""

    def __init__(self, size, *, symbol="a"):
        super().__init__()
        self.size = size
        self.start(0).accept(0)
        for state in range(size):
            self.transition(state, symbol, (state + 1) % size)


def test_subclasses_keep_their_type_and_attributes():
    machine = Counter(3, symbol="x")
    assert machine.state("extra") is machine
    assert machine.accepts("xxx")
    assert repr(machine) == "<Counter: 4 states, 3 transitions>"
    twin = pickle.loads(pickle.dumps(machine))
    assert type(twin) is Counter
    assert twin.size == 3
    assert twin.states == machine.states


def test_subclasses_can_extend_the_builder():
    class Loud(FiniteAutomata):
        def transition(self, source, symbols, target):
            return super().transition(source.upper(), symbols, target.upper())

    machine = Loud().start("A").accept("B").transition("a", "x", "b")
    FiniteAutomata.transition(machine, "B", "x", "A")
    assert machine.states == ["A", "B"]
    assert machine.accepts("xxx")


def test_names_do_not_keep_a_machine_alive():
    class Name(str):
        machine = None

    machine = FiniteAutomata()
    name, label = Name("a"), Name("x,y")
    name.machine = label.machine = machine
    machine.transition(name, label, name)
    gone = weakref.ref(machine)
    del machine, name, label
    gc.collect()
    assert gone() is None


def test_a_name_may_use_the_machine_while_it_turns_into_text():
    class Name:
        def __str__(self):
            return f"q{len(machine.states)}"

    machine = FiniteAutomata()
    machine.state(Name(), Name()).transition(Name(), [Name()], "end")
    assert machine.states == ["q0", "q1", "q2", "end"]


def test_threads_share_a_machine(parity):
    def work(index):
        for step in range(40):
            state = f"t{index}.{step % 5}"
            parity.transition(state, "x", "even").accept(state)
            assert parity.accepts("11")
            assert parity.accepts_all(["1", "11"] * 50) == [False, True] * 50
            assert "<svg" in parity.svg()
            assert parity.check("1011").steps[-1] == ["odd"]
        return True

    with ThreadPoolExecutor(8) as pool:
        assert all(pool.map(work, range(8)))
    assert len(parity.states) == 2 + 8 * 5
