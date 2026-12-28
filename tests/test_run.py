"""Runs, step by step."""

import copy
import pickle

import pytest
from finiteautomata import FiniteAutomata, Run


def test_an_accepted_run(parity):
    run = parity.check("11")
    assert isinstance(run, Run)
    assert run
    assert run.accepted is True
    assert run.input == ["1", "1"]
    assert run.steps == [["even"], ["odd"], ["even"]]
    assert run.stuck_at is None
    assert str(run) == "11 accepted: even -1-> odd -1-> even"
    assert repr(run) == "<Run: 11 accepted>"


def test_a_rejected_run(parity):
    run = parity.check("1011")
    assert not run
    assert run.stuck_at is None
    assert str(run) == "1011 rejected: even -1-> odd -0-> odd -1-> even -1-> odd"


def test_a_run_that_gets_stuck(parity):
    run = parity.check("1021")
    assert not run
    assert run.stuck_at == 2
    assert run.steps == [["even"], ["odd"], ["odd"]]
    assert str(run) == "1021 rejected: even -1-> odd -0-> odd, stuck on 2"


def test_the_empty_input(parity):
    run = parity.check("")
    assert run.input == []
    assert run.steps == [["even"]]
    assert str(run) == "ε accepted: even"


def test_a_run_through_sets_of_states(ends_in_ab):
    run = ends_in_ab.check("ab")
    assert run.steps == [["q0"], ["q0", "q1"], ["q0", "q2"]]
    assert str(run) == "ab accepted: q0 -a-> {q0, q1} -b-> {q0, q2}"


def test_empty_moves_belong_to_the_step_before():
    machine = FiniteAutomata("start a\naccept d\na --> b\nb --> c\nc -x-> a\nb -y-> d")
    assert machine.check("xy").steps == [["a", "b", "c"], ["a", "b", "c"], ["d"]]


def test_long_symbols():
    machine = FiniteAutomata("start locked\naccept open\nlocked -coin-> open")
    for input in ("coin push", ["coin", "push"]):
        run = machine.check(input)
        assert run.input == ["coin", "push"]
        assert str(run) == "coin push rejected: locked -coin-> open, stuck on push"


def test_a_machine_without_a_start_state():
    run = FiniteAutomata("a -x-> b").check("x")
    assert not run
    assert run.steps == [[]]
    assert run.stuck_at == 0
    assert str(run) == "x rejected: no start state"


def test_the_summary_is_one_line():
    machine = FiniteAutomata().start("a\nb").transition("a\nb", ["\r"], "c\x1b")
    assert str(machine.check("\r\u2028")) == (
        r"\r\u{2028} rejected: a\nb -\r-> c\u{1b}, stuck on \u{2028}"
    )


@pytest.mark.parametrize("length", [0, 1, 5000])
def test_there_is_one_step_per_symbol(parity, length):
    assert len(parity.check("1" * length).steps) == length + 1


def test_later_changes_do_not_reach_a_run(parity):
    run = parity.check("2")
    parity.transition("even", "2", "even")
    assert not run
    assert run.stuck_at == 0
    assert parity.check("2")
    assert "2" not in run.steps[0]


@pytest.mark.parametrize(
    ("source", "input"),
    [
        ("start a\naccept b\na -x-> a\na -x-> b\na --> c\nd", "xx"),
        ("start a\na -x-> b", "xyx"),
        ("start a\na -x-> b", ""),
        ("start locked\naccept open\nlocked -coin-> open", "coin push"),
        ("start a\na -x-> a", ["x", "two words", "", "x"]),
        ("a -x-> b", "x"),
        ("", "x"),
    ],
)
def test_copies_are_equal(source, input):
    run = FiniteAutomata(source).check(input)
    for twin in (copy.copy(run), copy.deepcopy(run), pickle.loads(pickle.dumps(run))):
        assert type(twin) is Run
        assert (twin.accepted, twin.input) == (run.accepted, run.input)
        assert (twin.steps, twin.stuck_at) == (run.steps, run.stuck_at)
        assert str(twin) == str(run)
        assert twin._repr_html_() == run._repr_html_()


def test_check_can_work_in_another_process(parity):
    # A pool sends the method there and the run back.
    check = pickle.loads(pickle.dumps(parity.check))
    assert str(pickle.loads(pickle.dumps(check("11")))) == str(parity.check("11"))
