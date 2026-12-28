//! The text form of a machine.
//!
//! ```text
//! start even
//! accept even odd
//! even -0-> even
//! even -1,2-> odd      # several symbols, and a comment
//! odd --> even         # no symbol: an ε-arrow
//! idle                 # a name on its own line declares a state
//! odd -"a b"-> "waiting for coin"
//! ```
//!
//! Names and symbols with spaces or odd characters go in double quotes, where
//! `\"`, `\\`, `\n`, `\r` and `\t` are escapes. A comment starts at a `#` that
//! begins a word. `start` and `accept` are keywords only as the first word of
//! a line that is not an arrow, and never in quotes.

use std::borrow::Cow;
use std::fmt;

use rustc_hash::FxHashMap;

use crate::machine::{Machine, Wire, EPSILON};

/// What is wrong with a text, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    /// The first line is line 1.
    pub line: usize,
    pub message: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for Error {}

/// Adds everything that `source` describes to `machine`. After an error, the
/// machine holds the lines before the faulty one.
pub fn parse(source: &str, machine: &mut Machine) -> Result<(), Error> {
    let source = source.strip_prefix('\u{feff}').unwrap_or(source);
    // One text sets the start state once, but it may replace an earlier one.
    let before = machine.start.take();
    let result = source.lines().enumerate().try_for_each(|(i, line)| {
        statement(line, machine).map_err(|message| Error { line: i + 1, message })
    });
    machine.start = machine.start.or(before);
    result
}

/// Splits a label at its commas and trims the spaces around each symbol.
/// Empty pieces are skipped, so `a,` is `a` and `a,,b` is `a` and `b`, but
/// commas on their own are the comma symbol, and a space on its own is the
/// space symbol. An empty label is the empty symbol, for an ε-arrow.
pub fn symbols(text: &str) -> impl Iterator<Item = &str> {
    let whole = if text.chars().all(char::is_whitespace) {
        Some(text)
    } else if text.chars().all(|c| c == ',' || c.is_whitespace()) {
        Some(",")
    } else {
        None
    };
    // This finds nothing if the whole text is one symbol.
    let split = text.split(',').map(str::trim).filter(|piece| !piece.is_empty());
    whole.into_iter().chain(split)
}

/// Reads one line. An error leaves the machine as it was.
fn statement(line: &str, machine: &mut Machine) -> Result<(), String> {
    let bytes = line.as_bytes();
    let comment =
        |at: usize| bytes[at] == b'#' && (at == 0 || line[..at].ends_with(char::is_whitespace));
    let line = line[..seek(line, comment)?.unwrap_or(line.len())].trim();
    if line.is_empty() {
        return Ok(());
    }
    let (first, rest) = name(line)?;

    if let Some(arrow) = rest.strip_prefix('-') {
        if arrow.split(char::is_whitespace).next() == Some(">") {
            return Err(r#"expected a symbol as in "-0->", or "-->" for none, found "->""#.into());
        }
        if let Some(end) = seek(arrow, |at| arrow.as_bytes()[at..].starts_with(b"->"))? {
            let target = arrow[end + 2..].trim_start();
            if target.is_empty() {
                return Err(format!("expected a state after \"{rest}\""));
            }
            let (to, extra) = name(target)?;
            if !extra.is_empty() {
                return Err(format!("expected one arrow per line, found \"{extra}\" after it"));
            }
            for symbol in label(&arrow[..end])? {
                machine.arrow(&first, &symbol, &to);
            }
            return Ok(());
        }
    }

    match &*first {
        keyword @ ("start" | "accept") if !line.starts_with('"') => {
            let mut states = Vec::new();
            let mut left = rest;
            while !left.is_empty() {
                let (state, after) = name(left)?;
                states.push(state);
                left = after;
            }
            match (keyword, &states[..], machine.start) {
                (_, [], _) => Err(format!(
                    "expected a state after \"{keyword}\"; a state with that name needs double quotes"
                )),
                ("accept", ..) => {
                    states.iter().for_each(|state| machine.set_accepting(state));
                    Ok(())
                }
                (_, _, Some(start)) => {
                    let start = quote(&machine.states[start]);
                    Err(format!("expected one start state, but {start} is one already"))
                }
                (_, [state], None) => {
                    machine.set_start(state);
                    Ok(())
                }
                _ => Err(format!("expected one start state, found \"{rest}\"")),
            }
        }
        _ if rest.is_empty() => {
            machine.state(&first);
            Ok(())
        }
        _ => Err(format!("expected an arrow such as \"a -0-> b\", found \"{line}\"")),
    }
}

/// The first place outside double quotes that passes `test`.
fn seek(text: &str, test: impl Fn(usize) -> bool) -> Result<Option<usize>, String> {
    let bytes = text.as_bytes();
    let mut quoted = false;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' if quoted => at += 1,
            b'"' => quoted = !quoted,
            _ if !quoted && test(at) => return Ok(Some(at)),
            _ => {}
        }
        at += 1;
    }
    if quoted {
        return Err(r#"a double quote is never closed; to put one in a name, write "a\"b""#.into());
    }
    Ok(None)
}

/// Splits the name of a state off the front of a text.
fn name(text: &str) -> Result<(Cow<'_, str>, &str), String> {
    if text.starts_with('"') {
        let (name, rest) = unquote(text)?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return Err(format!("expected a space after {}", quote(&name)));
        }
        return Ok((name.into(), rest.trim_start()));
    }
    let (name, rest) = text.split_at(text.find(char::is_whitespace).unwrap_or(text.len()));
    // Most names need no closer look.
    if name.bytes().any(|byte| matches!(byte, b'>' | b'"' | b',')) {
        inspect(name)?;
    }
    Ok((name.into(), rest.trim_start()))
}

/// Finds what is wrong with a name that has no quotes around it.
fn inspect(name: &str) -> Result<(), String> {
    if let Some(at) = name.find("->") {
        return Err(match name.starts_with('-') {
            true => format!("expected a state before the arrow \"{}\"", &name[..at + 2]),
            false => format!("expected spaces around the arrow in \"{name}\""),
        });
    }
    if name.contains('"') {
        return Err(format!("expected double quotes around the whole name, found {name}"));
    }
    comma_fault(name).map_or(Ok(()), |fault| Err(format!("the name \"{name}\" {fault}")))
}

/// Checks a symbol that has no quotes around it.
fn bare(symbol: &str) -> Result<Cow<'_, str>, String> {
    if symbol.contains(char::is_whitespace) {
        return Err(format!(
            "the symbol \"{symbol}\" has a space; put commas between symbols, or double quotes around one"
        ));
    }
    Ok(symbol.into())
}

/// Reads the symbols between the dash and the head of an arrow.
fn label(text: &str) -> Result<Vec<Cow<'_, str>>, String> {
    if !text.contains('"') {
        return symbols(text).map(bare).collect();
    }
    let mut found = Vec::new();
    let mut rest = Some(text);
    while let Some(text) = rest {
        let comma = seek(text, |at| text.as_bytes()[at] == b',')?;
        let piece = text[..comma.unwrap_or(text.len())].trim();
        rest = comma.map(|at| &text[at + 1..]);
        if piece.starts_with('"') {
            let (symbol, extra) = unquote(piece)?;
            if !extra.is_empty() {
                return Err(format!("expected a comma after {}", quote(&symbol)));
            }
            found.push(symbol.into());
        } else if piece.contains('"') {
            return Err(format!("expected double quotes around the whole symbol, found {piece}"));
        } else if !piece.is_empty() {
            found.push(bare(piece)?);
        }
    }
    Ok(found)
}

/// Reads the quoted text at the front of `text`, and returns what follows it.
/// By now, [`seek`] has made sure that the quote is closed.
fn unquote(text: &str) -> Result<(String, &str), String> {
    let mut name = String::new();
    let mut chars = text[1..].chars();
    loop {
        name.push(match chars.next() {
            Some('"') | None => return Ok((name, chars.as_str())),
            Some('\\') => match chars.next() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some(c @ ('"' | '\\')) => c,
                other => {
                    let escape: String = other.into_iter().collect();
                    return Err(format!("unknown escape \\{escape}; write \\\\ for a backslash"));
                }
            },
            Some(c) => c,
        });
    }
}

pub fn quote(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for c in text.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\r' => quoted.push_str("\\r"),
            '\t' => quoted.push_str("\\t"),
            _ => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// What is wrong with the commas in a name that has no quotes. The ones in
/// `{q0,q1}` belong to the name, but in `q0,q1` they look like a list of names.
fn comma_fault(name: &str) -> Option<&'static str> {
    if !name.contains(',') {
        return None;
    }
    let mut depth = 0;
    for byte in name.bytes() {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            _ => {}
        }
        if depth < 0 || (depth == 0 && byte == b',') {
            return Some("has a comma; put spaces between names, or double quotes around one");
        }
    }
    (depth > 0).then_some("has an open bracket; put double quotes around a name with spaces")
}

/// Whether a name or a symbol is safe to write without quotes.
fn is_plain(text: &str) -> bool {
    let odd = |c: char| c.is_whitespace() || c.is_control() || c == '"' || c == '\u{feff}';
    !text.is_empty()
        && !text.contains(odd)
        && !text.starts_with('-')
        && !text.as_bytes().windows(2).any(|pair| pair == b"->")
}

/// Writes a machine as text, with one line for each wire. Reading the text
/// back gives the same states in the same order, and the same wires.
pub fn write(machine: &Machine) -> String {
    let mut writer = Writer { machine, text: String::new(), known: 0 };
    let accepting = (0..).zip(&machine.accepting).filter(|state| *state.1).map(|state| state.0);
    let heads = [
        ("start", machine.start.into_iter().collect::<Vec<u32>>()),
        ("accept", accepting.collect()),
    ];
    // The keywords come first, unless that puts the states out of order.
    let mut late = Vec::new();
    for (keyword, states) in heads {
        if writer.mention(&states) {
            writer.head(keyword, &states);
        } else {
            late.push((keyword, states));
        }
    }
    // Wires follow the order of their first arrows.
    let mut turns: FxHashMap<(u32, u32), usize> = FxHashMap::default();
    for (turn, arrow) in machine.arrows.iter().enumerate() {
        turns.entry((arrow.from, arrow.to)).or_insert(turn);
    }
    let mut wires = machine.wires();
    wires.sort_by_key(|wire| turns[&(wire.from, wire.to)]);
    for wire in &wires {
        writer.wire(wire);
    }
    writer.declare(machine.states.len() as u32);
    for (keyword, states) in late {
        writer.head(keyword, &states);
    }
    writer.text
}

struct Writer<'a> {
    machine: &'a Machine,
    text: String,
    /// The text mentions this many states so far, in order.
    known: u32,
}

impl Writer<'_> {
    /// Prepares a line that names `states`. Returns false, and changes
    /// nothing, if the line would name a new state ahead of its turn.
    fn mention(&mut self, states: &[u32]) -> bool {
        let mut known = self.known;
        for &state in states {
            if state > known {
                return false;
            }
            known = known.max(state + 1);
        }
        self.known = known;
        true
    }

    /// Declares every state below `end` that has no mention yet.
    fn declare(&mut self, end: u32) {
        for state in self.known..end {
            match &self.machine.states[state] {
                keyword @ ("start" | "accept") => self.text.push_str(&quote(keyword)),
                _ => self.state(state),
            }
            self.text.push('\n');
        }
        self.known = self.known.max(end);
    }

    fn head(&mut self, keyword: &str, states: &[u32]) {
        if states.is_empty() {
            return;
        }
        self.text.push_str(keyword);
        for &state in states {
            self.text.push(' ');
            self.state(state);
        }
        self.text.push('\n');
    }

    fn wire(&mut self, wire: &Wire) {
        let &Wire { from, to, ref symbols } = wire;
        if !self.mention(&[from, to]) {
            self.declare(from.max(to));
            self.mention(&[from, to]);
        }
        self.state(from);
        self.text.push_str(" -");
        if symbols[..] != [EPSILON] {
            for (i, &symbol) in symbols.iter().enumerate() {
                if i > 0 {
                    self.text.push(',');
                }
                self.symbol(symbol);
            }
        }
        self.text.push_str("-> ");
        self.state(to);
        self.text.push('\n');
    }

    fn state(&mut self, state: u32) {
        let name = &self.machine.states[state];
        let plain = is_plain(name) && !name.starts_with('#') && comma_fault(name).is_none();
        self.put(name, plain);
    }

    fn symbol(&mut self, symbol: u32) {
        if symbol == EPSILON {
            return self.text.push('ε');
        }
        let name = &self.machine.symbols[symbol];
        let clear = !name.contains(',') && !name.starts_with('>') && !name.ends_with('-');
        self.put(name, is_plain(name) && clear);
    }

    fn put(&mut self, text: &str, plain: bool) {
        match plain {
            true => self.text.push_str(text),
            false => self.text.push_str(&quote(text)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(source: &str) -> Machine {
        let mut machine = Machine::default();
        parse(source, &mut machine).unwrap_or_else(|error| panic!("{error}\n{source}"));
        machine
    }

    fn error(source: &str) -> String {
        parse(source, &mut Machine::default()).expect_err(source).to_string()
    }

    /// A machine in plain words: its states, its start state, its accepting
    /// states, and its wires.
    type Outline = (Vec<String>, Option<u32>, Vec<bool>, Vec<(u32, u32, Vec<String>)>);

    fn outline(m: &Machine) -> Outline {
        let symbol = |&s: &u32| if s == EPSILON { "ε".into() } else { m.symbols[s].to_string() };
        let wires = m.wires().into_iter();
        let wires = wires.map(|w| (w.from, w.to, w.symbols.iter().map(symbol).collect())).collect();
        (m.states.iter().map(str::to_string).collect(), m.start, m.accepting.clone(), wires)
    }

    /// The symbols of the first wire.
    fn first(source: &str) -> Vec<String> {
        outline(&read(source)).3.swap_remove(0).2
    }

    #[test]
    fn every_kind_of_line() {
        let source =
            "start even\naccept even odd\neven -0-> even\neven -1-> odd        # comment\n\
            q0 -a,b-> q1\nq0 --> q1\nq1 -ε-> q0\nidle\n\"waiting for coin\" -coin-> paid\n";
        let (states, start, accepting, wires) = outline(&read(source));
        assert_eq!(states, ["even", "odd", "q0", "q1", "idle", "waiting for coin", "paid"]);
        assert_eq!(start, Some(0));
        assert_eq!(accepting, [true, true, false, false, false, false, false]);
        let wire = |from, to, symbols: &[&str]| {
            (from, to, symbols.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        };
        let expected = [
            wire(0, 0, &["0"]),
            wire(0, 1, &["1"]),
            wire(2, 3, &["a", "b", "ε"]),
            wire(3, 2, &["ε"]),
            wire(5, 6, &["coin"]),
        ];
        assert_eq!(wires, expected);
    }

    #[test]
    fn keywords_are_names_elsewhere() {
        let m = read("start -0-> accept\naccept -1-> start\nstart start\naccept accept \"start\"");
        assert_eq!(outline(&m).0, ["start", "accept"]);
        assert_eq!((m.start, m.accepting), (Some(0), vec![true, true]));
        let m = read("\"start\"\n\"accept\"\nstart -1");
        assert_eq!(outline(&m).0, ["start", "accept", "-1"]);
        assert_eq!(m.start, Some(2));
    }

    #[test]
    fn whitespace_and_comments() {
        let plain = outline(&read("start é\né -0-> 状態"));
        for source in [
            "\u{feff}start é\r\n\r\n\té -0-> 状態\r\n",
            "# title\n  start\té # why\n   # more\n é   - 0 ->   状態   #\n\n",
            "start é\né -0->状態",
        ] {
            assert_eq!(outline(&read(source)), plain);
        }
        assert_eq!(outline(&read("")), outline(&Machine::default()));
        assert_eq!(outline(&read("q#1 -#,0-> \"# no comment\"")).0, ["q#1", "# no comment"]);
    }

    #[test]
    fn labels_follow_the_comma_rule() {
        let symbols = |text| symbols(text).collect::<Vec<_>>();
        assert_eq!(symbols("a"), ["a"]);
        assert_eq!(symbols("a,b"), ["a", "b"]);
        assert_eq!(symbols(" a , b c "), ["a", "b c"]);
        assert_eq!(symbols(","), [","]);
        assert_eq!(symbols(" ,, "), [","]);
        assert_eq!(symbols(""), [""]);
        assert_eq!(symbols(" "), [" "]);
        assert_eq!(symbols("a,"), ["a"]);
        assert_eq!(symbols(",a"), ["a"]);
        assert_eq!(symbols("a,,b"), ["a", "b"]);
        assert_eq!(symbols("ε,é"), ["ε", "é"]);

        assert_eq!(first("a -0, 1 ,2-> b"), ["0", "1", "2"]);
        assert_eq!(first("a -,-> b"), [","]);
        assert_eq!(first("a -0,ε-> b"), ["0", "ε"]);
        assert_eq!(first("a -0, \"1, 2\",,\",\" , 3-> b"), ["0", "1, 2", ",", "3"]);
        assert_eq!(first("a -\"\"-> b"), ["ε"]);
    }

    #[test]
    fn dashes_and_heads_as_symbols() {
        assert_eq!(first("a ---> b"), ["-"]);
        assert_eq!(first("a ->-> b"), [">"]);
        assert_eq!(first("a -+,--> b"), ["+", "-"]);
        assert_eq!(first("a -\"->\"-> b"), ["->"]);
    }

    #[test]
    fn quotes_and_escapes() {
        let m = read(r#""say \"hi\"" -"\\"-> "tab\there, line\nthere""#);
        assert_eq!(outline(&m).0, ["say \"hi\"", "tab\there, line\nthere"]);
        assert_eq!(&m.symbols[0], "\\");
        assert_eq!(outline(&read("\"\"")).0, [""]);
        assert_eq!(outline(&read("{q0,q1} -0-> (a,[b,c])")).0, ["{q0,q1}", "(a,[b,c])"]);
    }

    #[test]
    fn errors_say_what_to_do() {
        let example = "expected an arrow such as \"a -0-> b\", found";
        for (source, message) in [
            ("a\nb\na -0 b # to -> do", &*format!("line 3: {example} \"a -0 b\"")),
            ("acept even", &*format!("line 1: {example} \"acept even\"")),
            ("\r\na -0->", "line 2: expected a state after \"-0->\""),
            ("-0-> b", "line 1: expected a state before the arrow \"-0->\""),
            ("a-0-> b", "line 1: expected spaces around the arrow in \"a-0->\""),
            ("a -0-> b -1-> c", "line 1: expected one arrow per line, found \"-1-> c\" after it"),
            ("a -0 1-> b", "line 1: the symbol \"0 1\" has a space; put commas between symbols, or double quotes around one"),
            ("a - -> b", "line 1: the symbol \" \" has a space; put commas between symbols, or double quotes around one"),
            ("a -\"0\"1-> b", "line 1: expected a comma after \"0\""),
            ("a -0\"1\"-> b", "line 1: expected double quotes around the whole symbol, found 0\"1\""),
            ("a\"b\" -0-> c", "line 1: expected double quotes around the whole name, found a\"b\""),
            ("\"a\"b", "line 1: expected a space after \"a\""),
            (
                "\"a -0-> b",
                "line 1: a double quote is never closed; to put one in a name, write \"a\\\"b\"",
            ),
            ("\"\\d\"", "line 1: unknown escape \\d; write \\\\ for a backslash"),
            (
                "accept",
                "line 1: expected a state after \"accept\"; a state with that name needs double quotes",
            ),
            (
                "accept a, b",
                "line 1: the name \"a,\" has a comma; put spaces between names, or double quotes around one",
            ),
            (
                "accept {q0, q1}",
                "line 1: the name \"{q0,\" has an open bracket; put double quotes around a name with spaces",
            ),
            ("a -> b", "line 1: expected a symbol as in \"-0->\", or \"-->\" for none, found \"->\""),
            ("a -> b -> c", "line 1: expected a symbol as in \"-0->\", or \"-->\" for none, found \"->\""),
            ("start a b", "line 1: expected one start state, found \"a b\""),
            ("start a\nstart b", "line 2: expected one start state, but \"a\" is one already"),
        ] {
            assert_eq!(error(source), message);
        }
    }

    #[test]
    fn a_second_text_adds_to_the_machine() {
        let mut m = read("start a\na -0-> b");
        parse("b -1-> a", &mut m).unwrap();
        assert_eq!((m.start, m.arrows.len()), (Some(0), 2));
        parse("start b", &mut m).unwrap();
        assert_eq!(m.start, Some(1));
        parse("accept b\nb -0,1 2-> c", &mut m).unwrap_err();
        assert_eq!((m.start, m.states.len()), (Some(1), 2));
        assert_eq!(m.accepting, [false, true]);
    }

    #[test]
    fn writes_readable_text() {
        for source in [
            "",
            "start even\naccept even odd\neven -0-> even\neven -1-> odd\nodd -0-> odd\n",
            "start q0\nq0 -a,b,ε-> q1\nq1 --> q2\naccept q2\n",
            "start start\nstart -0-> int\nidle\n\"accept\"\naccept accept\n",
            "a\nb\na -x-> c\nstart b\n",
            "a -0-> b\nc -1-> d\nb -0-> e\na -1-> c\n",
            "{q0,q1} -\",\",\"-\",\" \",#,\"\\\"\"-> \"waiting for coin\"\nq#1\n\"#1\"\n\"\"\n\"a,b\"\n",
        ] {
            assert_eq!(write(&read(source)), source);
        }
        let grouped = write(&read("a -0-> b\nb -1-> a\na -2-> b\na -0-> b"));
        assert_eq!(grouped, "a -0,2-> b\nb -1-> a\n");
    }

    /// Text that is hard to read back, from a tiny xorshift.
    struct Nasty(u64);

    impl Nasty {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 24) as usize % limit
        }

        fn text(&mut self, most: usize) -> String {
            const PIECES: &[&str] = &[
                "start", "accept", "a", "b", "0", "é", "🦀", "ε", "ϵ", "e\u{301}", "#", "-", ">",
                "->", "-->", "\"", "\\", "\\n", "\n", "\r", "\r\n", "\t", " ", "  ", ",", ",,",
                "{", "}", "(", ")", "'", "\0", "\u{b}", "\u{85}", "\u{a0}", "\u{2028}", "\u{feff}",
                "\u{200b}",
            ];
            (0..self.below(most + 1)).map(|_| PIECES[self.below(PIECES.len())]).collect()
        }
    }

    #[test]
    fn nasty_machines_survive_a_round_trip() {
        let mut random = Nasty(99);
        for _ in 0..20_000 {
            let mut m = Machine::default();
            let names: Vec<String> = (0..1 + random.below(5)).map(|_| random.text(3)).collect();
            for _ in 0..random.below(3) {
                m.state(&names[random.below(names.len())]);
            }
            for _ in 0..random.below(8) {
                let (from, to) = (random.below(names.len()), random.below(names.len()));
                m.arrow(&names[from], &random.text(2), &names[to]);
            }
            if random.below(4) > 0 {
                m.set_start(&names[random.below(names.len())]);
            }
            for _ in 0..random.below(3) {
                m.set_accepting(&names[random.below(names.len())]);
            }
            let text = write(&m);
            let back = read(&text);
            assert_eq!(outline(&back), outline(&m), "{text}");
            assert_eq!(write(&back), text);
        }
    }

    #[test]
    fn no_text_can_crash_the_reader() {
        let mut random = Nasty(5);
        let mut fine = 0;
        for _ in 0..50_000 {
            let source = random.text(9);
            symbols(&source).for_each(drop);
            let mut m = Machine::default();
            if parse(&source, &mut m).is_ok() {
                fine += 1;
                assert_eq!(outline(&read(&write(&m))), outline(&m), "{source:?}");
            }
        }
        assert!(fine > 1000, "{fine}");
    }
}
