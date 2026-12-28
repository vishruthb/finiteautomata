"""Files, themes and notebooks."""

import copy
import pickle
import re
import signal
import tempfile
import webbrowser
from pathlib import Path
from threading import Timer
from urllib.parse import urlparse
from urllib.request import url2pathname
from xml.etree import ElementTree

import pytest
from finiteautomata import THEMES, FiniteAutomata, Theme

SIGNATURES = {
    ".svg": rb"<svg ",
    ".png": rb"\x89PNG\r\n\x1a\n",
    ".gif": rb"GIF89a",
    ".mp4": rb"....ftyp",
    ".html": rb"(?i)<!doctype html>",
}


def is_drawing(path: Path) -> bool:
    return re.match(SIGNATURES[path.suffix.lower()], path.read_bytes(), re.DOTALL) is not None


@pytest.mark.parametrize("name", ["a.svg", "a.png", "a.html", "a.PNG", "new/folder/a.svg"])
def test_draw_a_machine(parity, tmp_path, name):
    path = parity.draw(tmp_path / name)
    assert path == tmp_path / name
    assert is_drawing(path)


@pytest.mark.parametrize("name", ["a.svg", "a.png", "a.gif", "a.mp4", "a.html", "new/a.gif"])
def test_draw_a_run(parity, tmp_path, name):
    path = parity.check("10").draw(str(tmp_path / name), scale=0.5)
    assert path == tmp_path / name
    assert is_drawing(path)


def test_a_film_of_a_wide_machine_still_plays(tmp_path):
    machine = FiniteAutomata().start(0)
    for state in range(40):
        machine.transition(state, "a", state + 1)
    data = machine.check("").draw(tmp_path / "a.png").read_bytes()
    assert int.from_bytes(data[16:20], "big") <= 4096


def test_a_film_has_a_largest_size(tmp_path):
    machine = FiniteAutomata().start(0)
    for state in range(100):
        machine.transition(state, "a", state + 1)
    with pytest.raises(ValueError, match=r"a \.mp4 file cannot hold \d+ by \d+ pixels"):
        machine.check("").draw(tmp_path / "a.mp4", scale=10)


def test_a_failed_drawing_leaves_the_file_alone(parity, tmp_path):
    path = tmp_path / "a.mp4"
    path.write_bytes(b"old")
    path.chmod(0o400)
    with pytest.raises(PermissionError) as error:
        parity.check("01").draw(path)
    assert error.value.filename == str(path)
    assert path.read_bytes() == b"old"
    path.chmod(0o600)


@pytest.mark.parametrize("suffix", ["gif", "mp4"])
def test_ctrl_c_stops_a_film(parity, tmp_path, suffix):
    path = tmp_path / f"a.{suffix}"
    path.write_bytes(b"old")
    run = parity.check("01" * 500)
    timer = Timer(0.05, signal.raise_signal, [signal.SIGINT])
    # A program that a shell starts in the background ignores Ctrl-C.
    before = signal.signal(signal.SIGINT, signal.default_int_handler)
    try:
        with pytest.raises(KeyboardInterrupt):
            timer.start()
            run.draw(path, scale=3)
        timer.join()
    finally:
        signal.signal(signal.SIGINT, before)
    assert path.read_bytes() == b"old"


def test_the_default_is_svg(parity, tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    assert parity.draw() == Path("automaton.svg")
    assert parity.draw("plain") == Path("plain.svg")
    assert parity.check("1").draw() == Path("run.svg")
    assert all(is_drawing(path) for path in tmp_path.iterdir())


def test_a_drawing_replaces_an_old_file(parity, tmp_path):
    path = tmp_path / "a.svg"
    for old in (b"", b"x" * 10, b"x" * 1_000_000):
        path.write_bytes(old)
        assert parity.draw(path).read_bytes() == parity.svg().encode()


@pytest.mark.parametrize("name", ["taken.svg", "file/a.svg"])
def test_a_file_that_cannot_be_written_is_an_error(parity, tmp_path, name):
    (tmp_path / "taken.svg").mkdir()
    (tmp_path / "file").write_bytes(b"")
    for drawing in (parity, parity.check("1")):
        with pytest.raises(OSError) as error:
            drawing.draw(tmp_path / name)
        assert error.value.filename


def test_unknown_formats_leave_no_trace(parity, tmp_path):
    with pytest.raises(ValueError, match=r'check\(input\)\.draw\("a\.mp4"\)'):
        parity.draw(tmp_path / "new" / "a.mp4")
    with pytest.raises(ValueError, match=r"cannot draw a \.pdf file; use \.svg, \.png or \.html"):
        parity.draw(tmp_path / "new" / "a.pdf")
    with pytest.raises(ValueError, match=r"cannot draw a \.webm file; use \.mp4, \.gif"):
        parity.check("1").draw(tmp_path / "new" / "a.webm")
    assert not any(tmp_path.iterdir())


@pytest.mark.parametrize("scale", [0, -1, float("nan"), float("inf")])
def test_wrong_scales(parity, tmp_path, scale):
    with pytest.raises(ValueError, match="scale must be a positive number"):
        parity.draw(tmp_path / "a.png", scale=scale)
    with pytest.raises(ValueError, match="scale must be a positive number"):
        parity.check("1").draw(tmp_path / "a.png", scale=scale)


def test_wrong_speed(parity, tmp_path):
    with pytest.raises(ValueError, match=r"speed must lie between 0\.1 and 10, not 0"):
        parity.check("1").draw(tmp_path / "a.svg", speed=0)


def test_svg_text(parity):
    text = parity.svg()
    assert ElementTree.fromstring(text).tag == "{http://www.w3.org/2000/svg}svg"
    assert parity._repr_html_() == text
    with pytest.raises(TypeError):
        parity.svg("night")


def test_an_empty_machine_can_be_drawn():
    ElementTree.fromstring(FiniteAutomata().svg())
    ElementTree.fromstring(FiniteAutomata().state("<&>").svg())


def test_a_run_in_a_notebook(parity):
    html = parity.check("1")._repr_html_()
    assert html.startswith('<img src="data:image/svg+xml;base64,')
    assert 'alt="1 rejected: even -1-&gt; odd"' in html


def test_every_theme_looks_different(parity):
    assert len({parity.svg(theme=name) for name in THEMES}) == len(THEMES) == 4
    assert parity.svg(theme=Theme("night")) == parity.svg(theme="night")
    assert parity.svg(theme=Theme()) == parity.svg()


def test_theme_colours_reach_the_drawing(parity):
    theme = Theme(accept="#ABC", background="#123456")
    text = parity.svg(theme=theme)
    assert "#aabbcc" in text and "#aabbcc" not in parity.svg()
    assert "#123456" in text and "#123456" not in parity.svg(theme=Theme(theme, background=None))


def test_theme_values():
    theme = Theme("night", accept="#0f0", background=None)
    assert theme.accept == "#00ff00"
    assert theme.background is None
    assert theme.line == Theme("night").line
    assert theme == Theme(Theme("night", background=None), accept="#00FF00")
    assert theme != Theme("night")
    assert repr(Theme()) == "Theme('paper')"
    assert repr(theme) == "Theme('night', background=None, accept='#00ff00')"
    assert eval(repr(theme)) == theme
    assert copy.copy(theme) == pickle.loads(pickle.dumps(theme)) == theme


def test_wrong_themes(parity):
    names = "paper, ink, night, blueprint"
    with pytest.raises(
        ValueError, match=f'no theme is called "nihgt"; the known names are {names}'
    ):
        parity.svg(theme="nihgt")
    with pytest.raises(ValueError, match="no theme is called"):
        Theme("nihgt")
    with pytest.raises(TypeError, match="a theme must be a name or a Theme, not int"):
        parity.svg(theme=3)
    with pytest.raises(
        TypeError, match='no colour "lines"; the known names are background, line, '
    ):
        Theme(lines="#000")
    for wrong in ("red", "#12", "123456", None, 3):
        with pytest.raises(ValueError, match='line must be a colour such as "#0c8a63", not '):
            Theme(line=wrong)


def test_show_opens_a_page(parity, tmp_path, monkeypatch, capsys):
    pages = []
    monkeypatch.setattr(tempfile, "tempdir", str(tmp_path))
    monkeypatch.setattr(webbrowser, "open", lambda address: not pages.append(address))
    assert parity.show() is None
    assert parity.show("1011", ["1", "1"], theme="night") is None
    assert parity.check("1011").show() is None
    assert capsys.readouterr().out == ""

    monkeypatch.setattr(webbrowser, "open", lambda address: bool(pages.append(address)))
    parity.show()
    assert capsys.readouterr().out == f"Open {pages[-1]} in a browser.\n"
    assert len(set(pages)) == 4
    assert all(is_drawing(Path(url2pathname(urlparse(address).path))) for address in pages)
