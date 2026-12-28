"""The command line."""

import io
import subprocess
import sys
from pathlib import Path

import pytest
from conftest import PARITY
from finiteautomata import __version__
from finiteautomata.__main__ import main


@pytest.fixture(autouse=True)
def folder(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    Path("parity.fa").write_text(PARITY, encoding="utf-8")
    return tmp_path


@pytest.fixture
def type_in(monkeypatch):
    """Replaces standard input."""
    return lambda text: monkeypatch.setattr(sys, "stdin", io.StringIO(text))


def test_draw(capsys):
    assert main(["draw", "parity.fa"]) == 0
    assert capsys.readouterr().out == "parity.svg\n"
    assert main(["draw", "parity.fa", "-o", "a/b.png", "--theme", "night", "--scale", "1"]) == 0
    assert Path("parity.svg").exists()
    assert Path("a/b.png").exists()


def test_check_prints_a_table(capsys):
    assert main(["check", "parity.fa", "1011", "11", ""]) == 1
    assert capsys.readouterr().out.splitlines() == [
        "1011  rejected  even -1-> odd -0-> odd -1-> even -1-> odd",
        "11    accepted  even -1-> odd -1-> even",
        "ε     accepted  even",
    ]


def test_check_succeeds_when_everything_is_accepted():
    assert main(["check", "parity.fa", "11", ""]) == 0


def test_check_reads_standard_input(capsys, type_in):
    type_in("11\n\n1\n")
    assert main(["check", "parity.fa"]) == 1
    assert [line.split()[1] for line in capsys.readouterr().out.splitlines()] == [
        "accepted",
        "accepted",
        "rejected",
    ]


def test_check_draws_the_run(capsys):
    assert main(["check", "parity.fa", "-o", "run.gif", "11", "--speed", "2"]) == 0
    assert Path("run.gif").exists()
    assert capsys.readouterr().err == "run.gif\n"


def test_several_inputs_need_a_page(capsys):
    assert main(["check", "parity.fa", "1", "-o", "runs.html", "11"]) == 1
    assert Path("runs.html").exists()
    capsys.readouterr()
    assert main(["check", "parity.fa", "1", "11", "-o", "runs.mp4"]) == 2
    output = capsys.readouterr()
    assert output.out == ""
    assert "runs.mp4 can only show one input; use a .html file for several" in output.err


def test_the_machine_can_come_from_standard_input(capsys, type_in):
    type_in(PARITY)
    assert main(["check", "-", "11"]) == 0
    type_in(PARITY)
    assert main(["draw", "-"]) == 0
    assert Path("automaton.svg").exists()
    type_in(PARITY)
    assert main(["check", "-"]) == 2
    assert "an input is missing" in capsys.readouterr().err


def test_no_input_at_all_is_an_error(capsys, type_in):
    type_in("")
    assert main(["check", "parity.fa"]) == 2
    assert "an input is missing" in capsys.readouterr().err


def test_inputs_may_look_like_options(capsys):
    Path("dash.fa").write_text("start a\naccept a\na --x-> a\n")
    assert main(["check", "dash.fa", "", "--speed", "2", "--", "-x"]) == 0
    assert main(["check", "dash.fa", "--speed", "2", "--", "-x"]) == 0
    assert capsys.readouterr().out.count("-x  accepted") == 2


def test_an_interrupt_is_quiet(capsys, monkeypatch):
    def interrupt(*_, **__):
        raise KeyboardInterrupt

    monkeypatch.setattr(Path, "read_text", interrupt)
    assert main(["draw", "parity.fa"]) == 130
    assert capsys.readouterr().err == ""


def test_show(monkeypatch):
    pages = []
    monkeypatch.setattr("finiteautomata.__main__._browse", pages.append)
    assert main(["show", "parity.fa", "1011", "--theme", "ink", "11"]) == 0
    assert b"<title>parity" in pages[0]


@pytest.mark.parametrize(
    ("arguments", "message"),
    [
        ([], "required"),
        (["paint", "parity.fa"], "paint"),
        (["draw"], "file"),
        (["draw", "parity.fa", "--theme", "neon"], "neon"),
        (["draw", "parity.fa", "extra"], "unrecognized arguments: extra"),
        (["check", "parity.fa", "1", "--sped", "2"], "unrecognized arguments"),
    ],
)
def test_usage_errors(capsys, arguments, message):
    with pytest.raises(SystemExit) as exit:
        main(arguments)
    assert exit.value.code == 2
    assert message in capsys.readouterr().err


@pytest.mark.parametrize(
    ("arguments", "message"),
    [
        (["draw", "nothing.fa"], "nothing.fa: No such file or directory"),
        (["draw", "n\udcff.fa"], r"n\udcff.fa: No such file or directory"),
        (["draw", "broken.fa"], "broken.fa: line 2: "),
        (["draw", "binary.fa"], "binary.fa: "),
        (["draw", "parity.fa", "-o", "a.pdf"], "cannot draw a .pdf file"),
        (["draw", "parity.fa", "-o", "a.mp4"], "a.mp4 shows a run; use check FILE INPUT -o a.mp4"),
        (["draw", "parity.fa", "-o", "a.png", "--scale", "-1"], "scale must be a positive number"),
        (["check", "parity.fa", "1", "-o", "a.gif", "--speed", "99"], "speed must lie between"),
    ],
)
def test_errors_have_no_traceback(capsys, arguments, message):
    Path("broken.fa").write_text("start a\n-> ->\n")
    Path("binary.fa").write_bytes(b"\xff\xfe\x00")
    assert main(arguments) == 2
    error = capsys.readouterr().err
    assert error.startswith(f"finiteautomata: {message}")
    assert error.count("\n") == 1


def test_colour_needs_a_terminal(capsys, monkeypatch):
    monkeypatch.setattr(sys.stdout, "isatty", lambda: True, raising=False)
    monkeypatch.delenv("NO_COLOR", raising=False)
    main(["check", "parity.fa", "11"])
    assert "\033[32maccepted\033[0m" in capsys.readouterr().out
    monkeypatch.setenv("NO_COLOR", "1")
    main(["check", "parity.fa", "11"])
    assert "\033" not in capsys.readouterr().out


def run(*arguments, **options):
    command = [sys.executable, "-m", "finiteautomata", *arguments]
    return subprocess.run(command, capture_output=True, **options)


def test_the_module_runs():
    done = run("check", "parity.fa", input=b"1\n")
    assert done.returncode == 1
    assert done.stdout.decode().split() == ["1", "rejected", "even", "-1->", "odd"]
    assert done.stderr == b""
    assert run("--version").stdout.decode().strip() == __version__


def test_marks_of_other_editors_are_not_input():
    done = run("check", "parity.fa", input=b"\xef\xbb\xbf11\r\n11\r\n")
    assert done.returncode == 0
    assert run("check", "-", "11", input=b"\xef\xbb\xbf" + PARITY.encode()).returncode == 0


def test_old_code_pages_do_not_matter(monkeypatch):
    monkeypatch.setenv("PYTHONIOENCODING", "ascii")
    assert run("check", "parity.fa", "").stdout.decode().split() == ["ε", "accepted", "even"]
