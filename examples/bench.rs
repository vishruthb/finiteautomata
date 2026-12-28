//! Times each stage of drawing a random machine.

use std::time::Instant;

use finiteautomata::{diagram::Diagram, machine::Machine, style::Theme, svg};

fn random(states: u32, symbols: u32) -> Machine {
    let mut seed = 0x9e37_79b9u32;
    let mut next = |below: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed % below
    };
    let mut m = Machine::default();
    m.set_start("q0");
    m.set_accepting(&format!("q{}", states - 1));
    for from in 0..states {
        for symbol in 0..symbols {
            let to = if symbol == 0 { (from + 1).min(states - 1) } else { next(states) };
            let letter = ((b'a' + symbol as u8) as char).to_string();
            m.arrow(&format!("q{from}"), &letter, &format!("q{to}"));
        }
    }
    m
}

/// Best of many runs, in microseconds.
fn best<T>(rounds: usize, mut work: impl FnMut() -> T) -> f64 {
    (0..rounds)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(work());
            start.elapsed().as_secs_f64() * 1e6
        })
        .fold(f64::INFINITY, f64::min)
}

fn main() {
    let theme = Theme::named("paper").unwrap();
    println!(
        "{:>7} {:>10} {:>10} {:>10} {:>10} {:>10}",
        "states", "wires", "layout", "svg", "total us", "bytes"
    );
    let mut sizes: Vec<u32> =
        std::env::args().skip(1).filter_map(|size| size.parse().ok()).collect();
    if sizes.is_empty() {
        sizes = vec![3, 10, 30, 100, 300, 1000, 10_000];
    }
    for states in sizes {
        let machine = random(states, 3);
        let rounds = (300_000 / states as usize).clamp(15, 5000);
        let wires = machine.wires();
        let diagram = Diagram::with_wires(&machine, &wires);
        let a = best(rounds, || machine.wires());
        let b = best(rounds, || Diagram::with_wires(&machine, &wires));
        let c = best(rounds, || svg::render(&machine, &diagram, &theme));
        let bytes = svg::render(&machine, &diagram, &theme).len();
        println!("{states:>7} {a:>10.1} {b:>10.1} {c:>10.1} {:>10.1} {bytes:>10}", a + b + c);
    }
}
