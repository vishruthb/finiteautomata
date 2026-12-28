//! Times the matcher and the text form on machines of several shapes.

use std::hint::black_box;
use std::time::{Duration, Instant};

use finiteautomata::{machine::Machine, matcher::Matcher, notation};

/// The shortest of many runs, in nanoseconds.
fn time<T>(mut run: impl FnMut() -> T) -> f64 {
    let began = Instant::now();
    let mut best = Duration::MAX;
    let mut batch = 1u32;
    while began.elapsed() < Duration::from_millis(300) {
        let start = Instant::now();
        (0..batch).for_each(|_| drop(black_box(run())));
        let spent = start.elapsed();
        best = best.min(spent / batch);
        if spent < Duration::from_micros(20) {
            batch *= 2;
        }
    }
    let start = Instant::now();
    (0..batch).for_each(|_| drop(black_box(run())));
    let exact = start.elapsed().as_nanos() as f64 / batch as f64;
    exact.min(best.as_nanos() as f64 + 1.0)
}

fn random(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn text(symbols: &str, length: usize) -> String {
    let symbols: Vec<char> = symbols.chars().collect();
    let mut seed = 88172645463325252;
    (0..length).map(|_| symbols[(random(&mut seed) >> 20) as usize % symbols.len()]).collect()
}

/// Counts ones modulo `n`.
fn modulo(n: usize) -> Machine {
    let mut m = Machine::default();
    m.set_start("0");
    m.set_accepting("0");
    for i in 0..n {
        m.arrow(&i.to_string(), "0", &i.to_string());
        m.arrow(&i.to_string(), "1", &((i + 1) % n).to_string());
    }
    m
}

/// Accepts inputs whose `n`-th symbol from the end is a one.
fn from_the_end(n: usize) -> Machine {
    let mut m = Machine::default();
    m.set_start("0");
    m.arrow("0", "0", "0");
    m.arrow("0", "1", "0");
    m.arrow("0", "1", "1");
    for i in 1..n {
        m.arrow(&i.to_string(), "0", &(i + 1).to_string());
        m.arrow(&i.to_string(), "1", &(i + 1).to_string());
    }
    m.set_accepting(&n.to_string());
    m
}

/// A complete machine with random targets, and with ε-arrows if asked.
fn scramble(states: usize, symbols: &str, quiet: usize) -> Machine {
    let mut m = Machine::default();
    let mut seed = 2463534242;
    let names: Vec<String> = (0..states).map(|i| format!("q{i}")).collect();
    names.iter().for_each(|name| m.set_accepting(name));
    m.accepting.fill(false);
    m.set_start("q0");
    for from in &names {
        for symbol in symbols.chars() {
            let to = (random(&mut seed) >> 20) as usize % states;
            m.arrow(from, &symbol.to_string(), &names[to]);
        }
    }
    for _ in 0..quiet {
        let (a, b) = (random(&mut seed) as usize % states, random(&mut seed) as usize % states);
        m.arrow(&names[a], "", &names[b]);
    }
    m.set_accepting(&names[states / 2]);
    m
}

fn main() {
    const LENGTH: usize = 1 << 20;
    println!("{:34} {:>12} {:>12} {:>12}", "machine", "new", "8 symbols", "1 MB input");
    let words = {
        let mut m = Machine::default();
        m.set_start("locked");
        m.arrow("locked", "coin", "open");
        m.arrow("locked", "push", "locked");
        m.arrow("open", "coin", "open");
        m.arrow("open", "push", "locked");
        m.set_accepting("open");
        m
    };
    let greek = {
        let mut m = Machine::default();
        m.set_start("a");
        m.set_accepting("a");
        m.arrow("a", "α", "b");
        m.arrow("a", "β", "a");
        m.arrow("b", "α", "a");
        m.arrow("b", "β", "b");
        m
    };
    let cases: Vec<(&str, Machine, String)> = vec![
        ("modulo 3", modulo(3), text("01", LENGTH)),
        ("random, 10,000 states", scramble(10_000, "abc", 0), text("abc", LENGTH)),
        ("3rd from the end", from_the_end(3), text("01", LENGTH)),
        ("10th from the end", from_the_end(10), text("01", LENGTH)),
        ("40th from the end", from_the_end(40), text("01", LENGTH)),
        ("63rd from the end", from_the_end(63), text("01", LENGTH)),
        ("100th from the end", from_the_end(100), text("01", LENGTH)),
        ("random, 10,000 states, 50 ε", scramble(10_000, "abc", 50), text("abc", LENGTH)),
        ("words", words, text("01", LENGTH / 5).replace('0', "coin ").replace('1', "push ")),
        ("greek letters", greek, text("αβ", LENGTH / 2)),
    ];
    for (name, machine, input) in &cases {
        let new = time(|| Matcher::new(machine));
        let matcher = Matcher::new(machine);
        let short = match *name {
            "words" => "coin push coin push coin push coin coin",
            _ => &input[..input.char_indices().nth(8).unwrap().0],
        };
        let quick = time(|| matcher.accepts(black_box(short)));
        let long = time(|| matcher.accepts(black_box(input)));
        let speed = input.len() as f64 / long * 1000.0;
        println!("{name:34} {:>9.2} µs {quick:>9.1} ns {speed:>7.1} MB/s", new / 1000.0);
    }

    println!("\naccepts_all, modulo 3");
    let matcher = Matcher::new(&modulo(3));
    for (count, length) in [(1000, 10), (10_000, 10), (100_000, 10), (1_000_000, 10), (64, 1 << 20)]
    {
        let input = text("01", length);
        let inputs = vec![input.as_str(); count];
        let all = time(|| matcher.accepts_all(&inputs));
        let each = time(|| inputs.iter().map(|input| matcher.accepts(input)).collect::<Vec<_>>());
        println!(
            "{count:>9} x {length:<8} {:>10.1} µs, one by one {:>10.1} µs",
            all / 1e3,
            each / 1e3
        );
    }

    let source = notation::write(&scramble(34_000, "abc", 0));
    let read = || {
        let mut machine = Machine::default();
        notation::parse(&source, &mut machine).unwrap();
        machine
    };
    let machine = read();
    println!("\ntext form, {} lines", source.lines().count());
    println!("parse {:.1} ms", time(read) / 1e6);
    println!("write {:.1} ms", time(|| notation::write(&machine)) / 1e6);
}
