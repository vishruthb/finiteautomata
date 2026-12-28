//! The native half of the Python package.
//!
//! `FiniteAutomata` and `Run` extend the classes in this file. Whatever is called
//! often or takes long happens here; files, browsers and the command line are
//! left to Python.

use std::collections::hash_map::Entry;
use std::fmt::Write;
use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write as _};
use std::mem;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use pyo3::exceptions::{PyAttributeError, PyOSError, PyTypeError, PyValueError};
use pyo3::ffi;
use pyo3::prelude::*;
use pyo3::pybacked::PyBackedStr;
use pyo3::types::{IntoPyDict, PyBytes, PyDict, PyFrozenSet, PySet, PyString, PyTuple};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::diagram::Diagram;
use crate::machine::{Arrow, Machine, Names, Wire, EPSILON};
use crate::matcher::Matcher;
use crate::stage::Stage;
use crate::style::{Color, Theme};
use crate::timeline::Timeline;
use crate::trace::Trace;
use crate::{animate, gif, mp4, notation, player, raster, svg};

/// Frames per second.
const FILM_RATE: u32 = 60;
const GIF_RATE: u32 = 25;
/// The longest side, in pixels, of a run that is drawn without a scale. Few
/// video decoders take more.
const LONGEST_SIDE: f32 = 4096.0;
/// The longest side of an MP4 file. Its header holds signed numbers.
const FILM_LIMIT: u32 = 32_766;
/// Inputs with fewer bytes are not worth a release of the GIL.
const SHORT: usize = 4096;

/// A machine together with everything that is derived from it, computed at
/// most once. Runs and drawings hold on to the sheet they started with, so a
/// later change to the machine does not reach them.
#[derive(Default)]
struct Sheet {
    machine: Machine,
    wires: OnceLock<Vec<Wire>>,
    diagram: OnceLock<Diagram>,
    matcher: OnceLock<Matcher>,
}

impl Clone for Sheet {
    fn clone(&self) -> Sheet {
        Sheet { machine: self.machine.clone(), ..Sheet::default() }
    }
}

impl Sheet {
    /// The machine, ready for a change. Forgets whatever was derived from it,
    /// and copies the sheet first if a run or a drawing still holds it.
    fn edit(this: &mut Arc<Sheet>) -> &mut Machine {
        let sheet = Arc::make_mut(this);
        sheet.wires.take();
        sheet.diagram.take();
        sheet.matcher.take();
        &mut sheet.machine
    }

    fn wires(&self) -> &[Wire] {
        self.wires.get_or_init(|| self.machine.wires())
    }

    fn diagram(&self) -> &Diagram {
        self.diagram.get_or_init(|| Diagram::with_wires(&self.machine, self.wires()))
    }

    fn matcher(&self) -> &Matcher {
        self.matcher.get_or_init(|| Matcher::new(&self.machine))
    }

    /// Every arrow once, in order of first appearance.
    fn arrows(&self) -> impl Iterator<Item = &Arrow> {
        let mut seen = FxHashSet::default();
        self.machine.arrows.iter().filter(move |arrow| seen.insert(**arrow))
    }

    fn accepts(&self, input: &Input) -> bool {
        match input {
            Input::Text(text) => self.matcher().accepts(text),
            Input::Symbols(symbols) => self.matcher().accepts_symbols(symbols.iter().map(|s| &**s)),
        }
    }

    /// Splits an input into symbols, with a number for each one that the
    /// machine knows.
    fn read<'a>(&self, input: &'a Input) -> Vec<(&'a str, Option<u32>)> {
        match input {
            Input::Text(text) => self.matcher().read(text),
            Input::Symbols(symbols) => {
                symbols.iter().map(|s| (&**s, self.machine.symbols.get(s))).collect()
            }
        }
    }

    /// Writes the browser player for a list of inputs.
    fn page(&self, theme: &Look, inputs: &[Vec<&str>], title: &str) -> Vec<u8> {
        player::page(&self.machine, self.diagram(), &theme.0, inputs, title)
    }
}

/// The most characters of a short str.
const FEW: usize = 32;

/// Copies the characters of a short str into an array. A longer str gives
/// None.
///
/// The stable ABI of Python 3.9 has no way to look into a str without a copy.
/// This one takes a fraction of the time that a new object takes.
#[inline]
fn peek<'a>(string: &Bound<'_, PyString>, chars: &'a mut [u32; FEW]) -> Option<&'a [u32]> {
    let room = FEW as ffi::Py_ssize_t;
    // SAFETY: Python is attached and `string` is a live str. Python writes at
    // most `room` characters, which is the length of `chars`. Both functions
    // are part of the stable ABI of Python 3.9.
    unsafe {
        let length = ffi::PyUnicode_GetLength(string.as_ptr());
        if length > room {
            return None;
        }
        if ffi::PyUnicode_AsUCS4(string.as_ptr(), chars.as_mut_ptr(), room, 0).is_null() {
            PyErr::take(string.py());
            return None;
        }
        Some(&chars[..length as usize])
    }
}

/// Hands the text of a short str to `read`.
fn glance<R>(string: &Bound<'_, PyString>, read: impl FnOnce(&str) -> R) -> Option<R> {
    let mut chars = [0; FEW];
    let mut text = [0; 4 * FEW];
    let mut end = 0;
    for &c in peek(string, &mut chars)? {
        end += char::from_u32(c)?.encode_utf8(&mut text[end..]).len();
    }
    std::str::from_utf8(&text[..end]).ok().map(read)
}

/// Hands the text of a str to `read`.
fn read<R>(string: &Bound<'_, PyString>, mut read: impl FnMut(&str) -> R) -> PyResult<R> {
    match glance(string, &mut read) {
        Some(result) => Ok(result),
        None => Ok(read(&PyBackedStr::try_from(string.clone())?)),
    }
}

/// New Python strings for all names.
fn strings<'py>(py: Python<'py>, names: &Names) -> Vec<Bound<'py, PyString>> {
    names.iter().map(|name| PyString::new(py, name)).collect()
}

/// The object itself, if it is a short plain `str` that holds valid text.
/// Python allows half of a surrogate pair in a `str`, although it is no text.
#[inline]
fn plain<'a, 'py>(object: &'a Bound<'py, PyAny>) -> Option<&'a Bound<'py, PyString>> {
    let string = object.cast_exact().ok()?;
    let mut chars = [0; FEW];
    let valid = peek(string, &mut chars)?.iter().all(|&c| c & !0x7ff != 0xd800);
    valid.then_some(string)
}

/// Turns any object into a plain `str` that holds valid text. An enum member
/// that is a `str` stays its own value.
fn name<'py>(object: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyString>> {
    if let Some(string) = plain(object) {
        return Ok(string.clone());
    }
    let Ok(string) = object.cast::<PyString>() else {
        return name(object.str()?.as_any());
    };
    // Raises an error if this is no valid text.
    let text = PyBackedStr::try_from(string.clone())?;
    Ok(match object.cast_exact::<PyString>() {
        Ok(string) => string.clone(),
        // An instance of a subclass can hold on to anything, even to the
        // machine that remembers it, so its characters are copied.
        Err(_) => PyString::new(object.py(), &text),
    })
}

/// The text of any object.
fn text(object: &Bound<'_, PyAny>) -> PyResult<PyBackedStr> {
    match object.cast::<PyString>() {
        Ok(string) => string.clone().try_into(),
        Err(_) => object.str()?.try_into(),
    }
}

/// Converts every symbol of an iterable. `what` names the object if it is
/// something else.
fn each<'py, T>(
    what: &str,
    object: &Bound<'py, PyAny>,
    convert: impl Fn(&Bound<'py, PyAny>) -> PyResult<T>,
) -> PyResult<Vec<T>> {
    let symbols = object.try_iter().map_err(|error| {
        // Other errors come from the object's own `__iter__`.
        if !error.is_instance_of::<PyTypeError>(object.py()) {
            return error;
        }
        let kind = object.get_type();
        let kind = kind.name().map_or_else(|_| "this".into(), |name| name.to_string());
        PyTypeError::new_err(format!("{what} must be a str or an iterable of symbols, not {kind}"))
    })?;
    symbols.map(|symbol| convert(&symbol?)).collect()
}

/// What a machine reads: one text, or symbols that are already apart.
enum Input {
    Text(PyBackedStr),
    Symbols(Vec<PyBackedStr>),
}

impl Input {
    fn text(&self) -> Option<&str> {
        match self {
            Input::Text(text) => Some(text),
            Input::Symbols(_) => None,
        }
    }

    /// Whether it takes longer to release the GIL than to read this input.
    fn is_short(&self) -> bool {
        match self {
            Input::Text(text) => text.len() < SHORT,
            Input::Symbols(symbols) => symbols.len() < SHORT,
        }
    }
}

impl FromPyObject<'_, '_> for Input {
    type Error = PyErr;

    fn extract(object: Borrowed<'_, '_, PyAny>) -> PyResult<Input> {
        match object.cast::<PyString>() {
            Ok(text) => Ok(Input::Text(text.to_owned().try_into()?)),
            Err(_) => each("an input", &object, text).map(Input::Symbols),
        }
    }
}

/// Runs `work` while other threads use Python, and returns its picture. A
/// picture that found its way into `file` comes back empty. If the folder of
/// `file` is missing, Python makes it and writes the picture.
fn paint<'py>(
    py: Python<'py>,
    file: Option<PathBuf>,
    work: impl FnOnce() -> PyResult<Vec<u8>> + Send,
) -> PyResult<Bound<'py, PyBytes>> {
    let picture = py.detach(|| {
        let picture = work()?;
        let Some(file) = file else { return Ok(picture) };
        go_on()?;
        match save(&file, &picture) {
            Ok(()) => Ok(Vec::new()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(picture),
            Err(error) => Err(failure(&error, file)),
        }
    });
    picture.map(|picture| PyBytes::new(py, &picture))
}

/// Raises the KeyboardInterrupt of a Ctrl-C, or whatever another signal asks for.
fn go_on() -> PyResult<()> {
    Python::attach(|py| py.check_signals())
}

/// Writes a file. An old one keeps its place on the disk, which is several
/// times as fast as giving it up first. The part beyond its end comes first,
/// so that a full disk does not harm it.
fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::options().write(true).create(true).truncate(false).open(path)?;
    let old = file.metadata()?.len();
    let (start, rest) = bytes.split_at(bytes.len().min(old as usize));
    // A pipe is always empty, and has no places to go to.
    if old > 0 {
        file.seek(SeekFrom::End(0))?;
    }
    file.write_all(rest).inspect_err(|_| drop(file.set_len(old)))?;
    if old > 0 {
        file.rewind()?;
        file.write_all(start)?;
    }
    if old > bytes.len() as u64 {
        file.set_len(bytes.len() as u64)?;
    }
    Ok(())
}

/// The error that Python itself would raise.
fn failure(error: &io::Error, file: PathBuf) -> PyErr {
    let (code, text) = (error.raw_os_error(), error.to_string());
    let text = text.split(" (os error").next().map(String::from);
    if cfg!(windows) {
        PyOSError::new_err((0, text, file.into_os_string(), code))
    } else {
        PyOSError::new_err((code, text, file.into_os_string()))
    }
}

/// Writes line breaks and other control characters as escapes.
fn printable(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
            line.extend(c.escape_debug());
        } else {
            line.push(c);
        }
    }
    line
}

fn check_scale(scale: f32) -> PyResult<f32> {
    if scale.is_finite() && scale > 0.0 {
        return Ok(scale);
    }
    Err(PyValueError::new_err(format!("scale must be a positive number, not {scale}")))
}

fn check_speed(speed: f32) -> PyResult<f32> {
    if (0.1..=10.0).contains(&speed) {
        return Ok(speed);
    }
    Err(PyValueError::new_err(format!("speed must lie between 0.1 and 10, not {speed}")))
}

/// Source, symbol and target of an arrow, by name.
type Transition<'py> = (Bound<'py, PyString>, Bound<'py, PyString>, Bound<'py, PyString>);

/// A call of the builder, before the machine knows about it. Every name is a
/// plain `str` with valid text.
enum Call {
    State(Py<PyString>),
    Start(Py<PyString>),
    Accept(Py<PyString>),
    /// An arrow for each symbol of a label such as `a,b`.
    Label([Py<PyString>; 3]),
    /// One arrow. Its symbol is the whole text.
    Arrow([Py<PyString>; 3]),
}

/// Remembers a value for each string. Python keeps the hash of a `str`, so
/// this is quicker than another look at its characters.
struct Memo<'py, T>(FxHashMap<isize, (Bound<'py, PyString>, T)>);

impl<'py, T> Memo<'py, T> {
    /// The value for `name`, which comes from `make` the first time.
    fn find(&mut self, name: Bound<'py, PyString>, make: impl FnMut(&str) -> T) -> PyResult<&T> {
        let found = match self.0.entry(name.hash()?) {
            Entry::Occupied(mut entry) => {
                let known = &entry.get().0;
                // SAFETY: Python is attached and both are live strings. The
                // function is part of the stable ABI of Python 3.9.
                let same = known.is(&name)
                    || unsafe { ffi::PyUnicode_Compare(known.as_ptr(), name.as_ptr()) } == 0;
                if !same {
                    let value = read(&name, make)?;
                    entry.insert((name, value));
                }
                entry.into_mut()
            }
            Entry::Vacant(entry) => {
                let value = read(&name, make)?;
                entry.insert((name, value))
            }
        };
        Ok(&found.1)
    }
}

// The methods that build the machine only take notes. Names turn into numbers
// all at once, as soon as something asks about the machine.
/// The native half of `FiniteAutomata`.
#[pyclass(name = "Machine", module = "finiteautomata._core", subclass)]
#[derive(Default)]
struct Automaton {
    sheet: Arc<Sheet>,
    calls: Vec<Call>,
}

impl Automaton {
    /// The machine after all calls so far.
    fn sheet(slf: &Bound<'_, Self>) -> PyResult<Arc<Sheet>> {
        let mut this = slf.try_borrow_mut()?;
        this.settle(slf.py())?;
        Ok(this.sheet.clone())
    }

    /// Carries out the calls. No Python code runs meanwhile, because all names
    /// are plain strings.
    fn settle(&mut self, py: Python<'_>) -> PyResult<()> {
        if self.calls.is_empty() {
            return Ok(());
        }
        let machine = Sheet::edit(&mut self.sheet);
        machine.arrows.reserve(self.calls.len());
        let mut states = Memo(FxHashMap::default());
        let mut state = |machine: &mut Machine, name: Py<PyString>| {
            states.find(name.into_bound(py), |name| machine.state(name)).copied()
        };
        // The symbols of all labels stand in one list.
        let mut labels = Memo(FxHashMap::default());
        let mut list = Vec::new();
        let mut symbols = Memo(FxHashMap::default());
        for call in mem::take(&mut self.calls) {
            match call {
                Call::State(name) => {
                    state(machine, name)?;
                }
                Call::Start(name) => machine.start = Some(state(machine, name)?),
                Call::Accept(name) => {
                    let state = state(machine, name)?;
                    machine.accepting[state as usize] = true;
                }
                Call::Label([source, label, target]) => {
                    let (from, to) = (state(machine, source)?, state(machine, target)?);
                    let range = labels.find(label.into_bound(py), |label| {
                        let start = list.len();
                        list.extend(notation::symbols(label).map(|name| machine.symbol(name)));
                        start..list.len()
                    })?;
                    let arrows = list[range.clone()].iter();
                    machine.arrows.extend(arrows.map(|&symbol| Arrow { from, symbol, to }));
                }
                Call::Arrow([source, symbol, target]) => {
                    let (from, to) = (state(machine, source)?, state(machine, target)?);
                    let symbol =
                        symbols.find(symbol.into_bound(py), |name| machine.symbol(name))?;
                    machine.arrows.push(Arrow { from, symbol: *symbol, to });
                }
            }
        }
        Ok(())
    }

    /// Takes notes, and returns the machine for the next call.
    fn note(
        slf: Bound<'_, Self>,
        calls: impl IntoIterator<Item = Call>,
    ) -> PyResult<Bound<'_, Self>> {
        slf.try_borrow_mut()?.calls.extend(calls);
        Ok(slf)
    }
}

#[pymethods]
impl Automaton {
    /// Takes any arguments, so that a subclass can choose its own.
    #[new]
    #[pyo3(signature = (*_args, **_options))]
    fn new(_args: &Bound<'_, PyTuple>, _options: Option<&Bound<'_, PyDict>>) -> Automaton {
        Automaton::default()
    }

    /// Add states, and return the machine for the next call.
    ///
    /// Arrows bring their own states, so this only matters for a state
    /// without arrows, and for the order. A name can be any object; it
    /// appears as `str()` writes it.
    #[pyo3(signature = (*names))]
    fn state<'py>(
        slf: Bound<'py, Self>,
        names: &Bound<'py, PyTuple>,
    ) -> PyResult<Bound<'py, Self>> {
        names.iter().try_fold(slf, |slf, it| Self::note(slf, [Call::State(name(&it)?.unbind())]))
    }

    /// Set the start state, and return the machine for the next call.
    fn start<'py>(slf: Bound<'py, Self>, name: &Bound<'py, PyAny>) -> PyResult<Bound<'py, Self>> {
        Self::note(slf, [Call::Start(self::name(name)?.unbind())])
    }

    /// Mark states as accepting, and return the machine for the next call.
    #[pyo3(signature = (*names))]
    fn accept<'py>(
        slf: Bound<'py, Self>,
        names: &Bound<'py, PyTuple>,
    ) -> PyResult<Bound<'py, Self>> {
        names.iter().try_fold(slf, |slf, it| Self::note(slf, [Call::Accept(name(&it)?.unbind())]))
    }

    /// Add an arrow for each symbol, and return the machine for the next call.
    ///
    /// In a str, commas separate the symbols: `"a,b"` adds two arrows, and
    /// `""` or `"ε"` adds an ε-move, which reads no input. Any other iterable
    /// gives the symbols one by one, exactly as they are.
    fn transition<'py>(
        slf: Bound<'py, Self>,
        source: &Bound<'py, PyAny>,
        symbols: &Bound<'py, PyAny>,
        target: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, Self>> {
        // All conversions come first: they can run Python code, which may use
        // this very machine.
        let (source, target) = (name(source)?, name(target)?);
        if symbols.is_instance_of::<PyString>() {
            let label = [source, name(symbols)?, target];
            return Self::note(slf, [Call::Label(label.map(Bound::unbind))]);
        }
        let mut literal = each("symbols", symbols, name)?;
        // The order of a set differs from one start of Python to the next.
        if symbols.is_instance_of::<PySet>() || symbols.is_instance_of::<PyFrozenSet>() {
            literal.sort_by_cached_key(|symbol| {
                let text = text(symbol).ok()?;
                Some((text.len(), text))
            });
        }
        // The states count even if there are no symbols.
        let states = [&source, &target].map(|name| Call::State(name.clone().unbind()));
        let arrows = literal
            .into_iter()
            .map(|symbol| Call::Arrow([source.clone(), symbol, target.clone()].map(Bound::unbind)));
        Self::note(slf, states.into_iter().chain(arrows))
    }

    /// Adds the states and arrows that a text describes.
    fn _read(slf: &Bound<'_, Self>, source: PyBackedStr) -> PyResult<()> {
        let mut this = slf.try_borrow_mut()?;
        this.settle(slf.py())?;
        notation::parse(&source, Sheet::edit(&mut this.sheet))
            .map_err(|error| PyValueError::new_err(error.to_string()))
    }

    /// The names of all states, in order of first appearance.
    #[getter]
    fn states<'py>(slf: &Bound<'py, Self>) -> PyResult<Vec<Bound<'py, PyString>>> {
        Ok(strings(slf.py(), &Self::sheet(slf)?.machine.states))
    }

    /// The name of the start state, or None.
    #[getter]
    fn start_state(slf: &Bound<'_, Self>) -> PyResult<Option<String>> {
        let sheet = Self::sheet(slf)?;
        Ok(sheet.machine.start.map(|id| sheet.machine.states[id].into()))
    }

    /// The names of the accepting states, in order of first appearance.
    #[getter]
    fn accept_states(slf: &Bound<'_, Self>) -> PyResult<Vec<String>> {
        let sheet = Self::sheet(slf)?;
        let states = sheet.machine.states.iter().zip(&sheet.machine.accepting);
        Ok(states.filter(|state| *state.1).map(|state| state.0.into()).collect())
    }

    /// Every arrow as `(source, symbol, target)`, in order of first appearance.
    ///
    /// The symbol of an ε-move is `""`.
    #[getter]
    fn transitions<'py>(slf: &Bound<'py, Self>) -> PyResult<Vec<Transition<'py>>> {
        let sheet = Self::sheet(slf)?;
        let states = strings(slf.py(), &sheet.machine.states);
        let symbols = strings(slf.py(), &sheet.machine.symbols);
        // An ε-move has no name.
        let quiet = PyString::new(slf.py(), "");
        let name = |state: u32| states[state as usize].clone();
        let symbol = |id: u32| symbols.get(id as usize).unwrap_or(&quiet).clone();
        Ok(sheet.arrows().map(|a| (name(a.from), symbol(a.symbol), name(a.to))).collect())
    }

    /// Every symbol that an arrow reads, in order of first appearance.
    #[getter]
    fn alphabet<'py>(slf: &Bound<'py, Self>) -> PyResult<Vec<Bound<'py, PyString>>> {
        Ok(strings(slf.py(), &Self::sheet(slf)?.machine.symbols))
    }

    /// Whether no state has an ε-move, or two arrows for one symbol.
    #[getter]
    fn is_deterministic(slf: &Bound<'_, Self>) -> PyResult<bool> {
        let sheet = Self::sheet(slf)?;
        let mut seen = FxHashSet::default();
        let result = sheet.arrows().all(|a| a.symbol != EPSILON && seen.insert((a.from, a.symbol)));
        Ok(result)
    }

    /// Tell whether the machine accepts an input.
    ///
    /// This is much faster than `check`, which records every step.
    fn accepts(slf: &Bound<'_, Self>, input: Input) -> PyResult<bool> {
        let sheet = Self::sheet(slf)?;
        if input.is_short() && sheet.matcher.get().is_some() {
            return Ok(sheet.accepts(&input));
        }
        Ok(slf.py().detach(|| sheet.accepts(&input)))
    }

    /// Tell for each input whether the machine accepts it, on all cores.
    fn accepts_all(slf: &Bound<'_, Self>, inputs: &Bound<'_, PyAny>) -> PyResult<Vec<bool>> {
        if inputs.is_instance_of::<PyString>() {
            return Err(PyTypeError::new_err("inputs must be an iterable of inputs, not one str"));
        }
        let inputs: Vec<Input> =
            inputs.try_iter()?.map(|input| input?.extract()).collect::<PyResult<_>>()?;
        let sheet = Self::sheet(slf)?;
        Ok(slf.py().detach(|| match inputs.iter().map(Input::text).collect::<Option<Vec<_>>>() {
            Some(texts) => sheet.matcher().accepts_all(&texts),
            None => inputs.iter().map(|input| sheet.accepts(input)).collect(),
        }))
    }

    /// Return the drawing as SVG text.
    #[pyo3(signature = (*, theme=Look::default()), text_signature = "($self, *, theme='paper')")]
    fn svg<'py>(slf: &Bound<'py, Self>, theme: Look) -> PyResult<Bound<'py, PyString>> {
        let sheet = Self::sheet(slf)?;
        let picture = slf.py().detach(|| svg::render(&sheet.machine, sheet.diagram(), &theme.0));
        PyString::from_bytes(slf.py(), &picture)
    }

    /// Draws the machine as svg, png or html, into a file if there is one.
    #[pyo3(signature = (format, title, theme, scale=2.0, inputs=Vec::new(), file=None))]
    fn _paint<'py>(
        slf: &Bound<'py, Self>,
        format: PyBackedStr,
        title: PyBackedStr,
        theme: Look,
        scale: f32,
        inputs: Vec<Input>,
        file: Option<PathBuf>,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let scale = check_scale(scale)?;
        let sheet = Self::sheet(slf)?;
        paint(slf.py(), file, || match &*format {
            "svg" => Ok(svg::render(&sheet.machine, sheet.diagram(), &theme.0)),
            "png" => Ok(raster::png(&sheet.machine, sheet.diagram(), &theme.0, scale)),
            "html" => {
                let symbols =
                    |input| sheet.read(input).into_iter().map(|symbol| symbol.0).collect();
                Ok(sheet.page(&theme, &inputs.iter().map(symbols).collect::<Vec<_>>(), &title))
            }
            "mp4" | "gif" => Err(PyValueError::new_err(format!(
                "a .{format} file shows a run; use check(input).draw(\"{title}.{format}\")"
            ))),
            _ => Err(PyValueError::new_err(format!(
                "cannot draw a .{format} file; use .svg, .png or .html"
            ))),
        })
    }

    fn __str__(slf: &Bound<'_, Self>) -> PyResult<String> {
        Ok(notation::write(&Self::sheet(slf)?.machine))
    }

    fn __repr__(slf: &Bound<'_, Self>) -> PyResult<String> {
        let sheet = Self::sheet(slf)?;
        let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        let states = count(sheet.machine.states.len(), "state");
        let arrows = count(sheet.arrows().count(), "transition");
        Ok(format!("<{}: {states}, {arrows}>", slf.get_type().name()?))
    }
}

/// The native half of `Run`.
#[pyclass(name = "Trace", module = "finiteautomata._core", subclass, frozen)]
struct Record {
    sheet: Arc<Sheet>,
    input: Vec<String>,
    trace: Trace,
}

impl Record {
    /// The current states after the start and after each symbol.
    fn steps(&self) -> Vec<&[u32]> {
        let mut steps = vec![&self.trace.start[..]];
        for step in &self.trace.moves {
            // An ε-step still belongs to the symbol before it.
            if step.reads.is_none() {
                steps.pop();
            }
            steps.push(&step.states);
        }
        steps
    }

    fn name(&self, state: u32) -> &str {
        &self.sheet.machine.states[state]
    }
}

#[pymethods]
impl Record {
    #[new]
    fn new(machine: &Bound<'_, Automaton>, input: Input) -> PyResult<Record> {
        let sheet = Automaton::sheet(machine)?;
        Ok(machine.py().detach(|| {
            let (symbols, ids): (Vec<&str>, Vec<Option<u32>>) =
                sheet.read(&input).into_iter().unzip();
            let trace = Trace::new(&sheet.machine, sheet.wires(), &ids);
            let input = symbols.into_iter().map(String::from).collect();
            Record { sheet: sheet.clone(), input, trace }
        }))
    }

    /// Whether the machine accepts the input.
    #[getter]
    fn accepted(&self) -> bool {
        self.trace.accepted
    }

    /// The input, one item per symbol.
    #[getter]
    fn input(&self) -> &[String] {
        &self.input
    }

    /// The current states after the start and after each symbol.
    ///
    /// States that ε-moves reach are part of them.
    #[getter(steps)]
    fn step_names(&self) -> Vec<Vec<&str>> {
        self.steps().iter().map(|step| step.iter().map(|&s| self.name(s)).collect()).collect()
    }

    /// The position of the first symbol that no current state could read.
    ///
    /// None if the run reached the end of the input.
    #[getter]
    fn stuck_at(&self) -> Option<usize> {
        let read = self.trace.read as usize;
        (read < self.input.len()).then_some(read)
    }

    /// The machine as text.
    fn _source(&self) -> String {
        notation::write(&self.sheet.machine)
    }

    /// Input, verdict and path as text.
    fn _summary(&self) -> (String, &'static str, String) {
        let gap =
            if self.input.iter().any(|symbol| symbol.chars().nth(1).is_some()) { " " } else { "" };
        let input = if self.input.is_empty() { "ε".into() } else { self.input.join(gap) };
        let mut path = String::new();
        for (i, step) in self.steps().iter().enumerate() {
            if i > 0 {
                let _ = write!(path, " -{}-> ", self.input[i - 1]);
            }
            match step[..] {
                [] => path.push_str("no start state"),
                [state] => path.push_str(self.name(state)),
                _ => {
                    let names: Vec<&str> = step.iter().map(|&s| self.name(s)).collect();
                    let _ = write!(path, "{{{}}}", names.join(", "));
                }
            }
        }
        if let Some(at) = self.stuck_at().filter(|_| !self.trace.start.is_empty()) {
            let _ = write!(path, ", stuck on {}", self.input[at]);
        }
        let verdict = if self.trace.accepted { "accepted" } else { "rejected" };
        (printable(&input), verdict, printable(&path))
    }

    /// Draws the run as mp4, gif, svg, png or html, into a file if there is one.
    #[pyo3(signature = (format, title, theme, scale=None, speed=1.0, file=None))]
    fn _paint<'py>(
        slf: &Bound<'py, Self>,
        format: PyBackedStr,
        title: PyBackedStr,
        theme: Look,
        scale: Option<f32>,
        speed: f32,
        file: Option<PathBuf>,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let scale = scale.map(check_scale).transpose()?;
        let speed = check_speed(speed)?;
        let run = slf.get();
        paint(slf.py(), file, || {
            let (machine, diagram) = (&run.sheet.machine, run.sheet.diagram());
            let symbols: Vec<&str> = run.input.iter().map(|symbol| &**symbol).collect();
            let stage = Stage::new(diagram, symbols.iter().copied());
            let timeline = Timeline::new(&run.trace, speed);
            let largest = LONGEST_SIDE / stage.width.max(stage.height);
            let scale = scale.unwrap_or(largest.min(2.0));
            let (width, height) = raster::film_size(&stage, scale);
            if width.max(height) > FILM_LIMIT && &*format == "mp4" {
                return Err(PyValueError::new_err(format!(
                    "a .mp4 file cannot hold {width} by {height} pixels; use a smaller scale"
                )));
            }
            Ok(match &*format {
                "svg" => animate::animated_svg(machine, diagram, &stage, &timeline, &theme.0),
                "html" => run.sheet.page(&theme, &[symbols], &title),
                "gif" => {
                    gif::gif(machine, diagram, &stage, &timeline, &theme.0, scale, GIF_RATE, go_on)?
                }
                "png" => {
                    let end = timeline.length();
                    raster::run_png(machine, diagram, &stage, &timeline, &theme.0, scale, end)
                }
                "mp4" => mp4::film(
                    machine, diagram, &stage, &timeline, &theme.0, scale, FILM_RATE, go_on,
                )?,
                _ => {
                    return Err(PyValueError::new_err(format!(
                        "cannot draw a .{format} file; use .mp4, .gif, .svg, .png or .html"
                    )))
                }
            })
        })
    }

    fn __bool__(&self) -> bool {
        self.trace.accepted
    }

    fn __str__(&self) -> String {
        let (input, verdict, path) = self._summary();
        format!("{input} {verdict}: {path}")
    }

    fn __repr__(slf: &Bound<'_, Self>) -> PyResult<String> {
        let (input, verdict, _) = slf.get()._summary();
        Ok(format!("<{}: {input} {verdict}>", slf.get_type().name()?))
    }
}

/// The colours of a drawing.
///
/// Start from the name of a theme (see `THEMES`) or from another `Theme`, and
/// change any colour, written as `"#rgb"` or `"#rrggbb"`:
///
///     Theme("night", active="#ffd166", background=None)
///
/// `accept` marks accepting states and the verdict of a successful run,
/// `reject` the verdict of a failed one, and `active` the run itself. A
/// background of None is transparent.
#[pyclass(name = "Theme", module = "finiteautomata", frozen, eq)]
#[derive(Clone, Copy, PartialEq)]
struct Look(Theme);

/// The colours of a theme by name.
fn colors(theme: &Theme) -> [(&'static str, Option<Color>); 10] {
    [
        ("background", theme.background),
        ("line", Some(theme.line)),
        ("text", Some(theme.text)),
        ("fill", Some(theme.fill)),
        ("accept", Some(theme.accept)),
        ("accept_fill", Some(theme.accept_fill)),
        ("reject", Some(theme.reject)),
        ("active", Some(theme.active)),
        ("on_active", Some(theme.on_active)),
        ("muted", Some(theme.muted)),
    ]
}

/// Changes one colour of a theme.
fn recolor(theme: &mut Theme, name: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let slot = match name {
        "background" if value.is_none() => {
            theme.background = None;
            return Ok(());
        }
        "background" => theme.background.insert(theme.fill),
        "line" => &mut theme.line,
        "text" => &mut theme.text,
        "fill" => &mut theme.fill,
        "accept" => &mut theme.accept,
        "accept_fill" => &mut theme.accept_fill,
        "reject" => &mut theme.reject,
        "active" => &mut theme.active,
        "on_active" => &mut theme.on_active,
        "muted" => &mut theme.muted,
        _ => {
            let known = colors(theme).map(|color| color.0).join(", ");
            let message = format!("a theme has no colour \"{name}\"; the known names are {known}");
            return Err(PyTypeError::new_err(message));
        }
    };
    let color =
        value.cast::<PyString>().ok().and_then(|text| Color::parse(&text.to_string_lossy()));
    *slot = color.ok_or_else(|| {
        let value = value.repr().map_or_else(|_| "this".into(), |text| text.to_string());
        PyValueError::new_err(format!("{name} must be a colour such as \"#0c8a63\", not {value}"))
    })?;
    Ok(())
}

#[pymethods]
impl Look {
    #[new]
    #[pyo3(signature = (base=Look::default(), **colors), text_signature = "(base='paper', **colors)")]
    fn new(base: Look, colors: Option<&Bound<'_, PyDict>>) -> PyResult<Look> {
        let mut theme = base.0;
        for (name, value) in colors.into_iter().flatten() {
            recolor(&mut theme, &name.extract::<PyBackedStr>()?, &value)?;
        }
        Ok(Look(theme))
    }

    fn __getattr__(&self, name: PyBackedStr) -> PyResult<Option<String>> {
        match colors(&self.0).into_iter().find(|color| *color.0 == *name) {
            Some((_, color)) => Ok(color.map(|color| color.to_string())),
            None => Err(PyAttributeError::new_err(format!("a theme has no colour \"{name}\""))),
        }
    }

    /// What `copy` and `pickle` make the same theme from.
    fn __getnewargs_ex__<'py>(&self, py: Python<'py>) -> PyResult<((), Bound<'py, PyDict>)> {
        let colors = colors(&self.0).map(|(name, color)| (name, color.map(|c| c.to_string())));
        Ok(((), colors.into_py_dict(py)?))
    }

    /// The shortest call that makes this theme.
    fn __repr__(&self) -> String {
        let calls = Theme::NAMES.map(|name| {
            let base = Theme::named(name).expect("a known theme");
            let changes = colors(&self.0).into_iter().zip(colors(&base)).filter(|(a, b)| a != b);
            let mut call = format!("Theme('{name}'");
            for ((name, color), _) in changes {
                let _ = match color {
                    Some(color) => write!(call, ", {name}='{color}'"),
                    None => write!(call, ", {name}=None"),
                };
            }
            call + ")"
        });
        calls.into_iter().min_by_key(String::len).expect("a known theme")
    }
}

impl Default for Look {
    fn default() -> Look {
        Look(Theme::named("paper").expect("a known theme"))
    }
}

/// A theme is written as its name or as a `Theme`.
impl FromPyObject<'_, '_> for Look {
    type Error = PyErr;

    fn extract(object: Borrowed<'_, '_, PyAny>) -> PyResult<Look> {
        if let Ok(look) = object.cast::<Look>() {
            return Ok(*look.get());
        }
        let Ok(name) = object.cast::<PyString>() else {
            let kind = object.get_type().name()?;
            return Err(PyTypeError::new_err(format!(
                "a theme must be a name or a Theme, not {kind}"
            )));
        };
        let name = name.to_string_lossy();
        Theme::named(&name).map(Look).ok_or_else(|| {
            let known = Theme::NAMES.join(", ");
            PyValueError::new_err(format!(
                "no theme is called \"{name}\"; the known names are {known}"
            ))
        })
    }
}

#[pymodule]
fn _core(module: &Bound<'_, PyModule>) -> PyResult<()> {
    module.add("__version__", env!("CARGO_PKG_VERSION"))?;
    module.add("THEMES", PyTuple::new(module.py(), Theme::NAMES)?)?;
    module.add_class::<Automaton>()?;
    module.add_class::<Record>()?;
    module.add_class::<Look>()
}
