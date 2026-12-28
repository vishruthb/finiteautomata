"""What ships: the stub, and an import that loads next to nothing."""

import ast
import inspect
import subprocess
import sys
from pathlib import Path

import finiteautomata
import pytest
from finiteautomata import _core

STUB = ast.parse(Path(_core.__file__).with_name("_core.pyi").read_text(encoding="utf-8"))
CLASSES = {node.name: node for node in STUB.body if isinstance(node, ast.ClassDef)}


@pytest.mark.parametrize("name", CLASSES)
def test_the_stub_matches_the_native_class(name):
    native = getattr(_core, name)
    documented = {
        node.name: ast.get_docstring(node)
        for node in CLASSES[name].body
        if isinstance(node, ast.FunctionDef) and not node.name.startswith("__")
    }
    if name != "Theme":  # its colours are looked up by name
        members = {member for member in vars(native) if not member.startswith("__")}
        assert members == set(documented)
    for member, text in documented.items():
        if text is not None:
            assert inspect.getdoc(getattr(native, member)) == text
    assert inspect.getdoc(native) == ast.get_docstring(CLASSES[name])


def test_exports():
    assert set(finiteautomata.__all__) <= set(dir(finiteautomata))
    assert finiteautomata.__version__.startswith("2.")


def test_the_import_is_light():
    script = (
        "import sys; before = set(sys.modules); import finiteautomata;"
        "print(*sorted(name for name in set(sys.modules) - before if '.' not in name))"
    )
    done = subprocess.run([sys.executable, "-c", script], capture_output=True, check=True)
    assert done.stdout.split() == [b"finiteautomata"]
