//! Times the PNG, GIF and MP4 writers on all cores: the best of all tries that
//! fit into half a second.

use std::time::{Duration, Instant};

use finiteautomata::{
    diagram::Diagram, gif, machine::Machine, mp4, raster, stage::Stage, style::Theme,
    timeline::Timeline, trace::Trace,
};

fn best<T>(mut work: impl FnMut() -> T) -> (Duration, T) {
    let begin = Instant::now();
    let mut fastest: Option<(Duration, T)> = None;
    while fastest.is_none() || begin.elapsed() < Duration::from_millis(500) {
        let start = Instant::now();
        let result = work();
        let time = start.elapsed();
        if fastest.as_ref().is_none_or(|(best, _)| time < *best) {
            fastest = Some((time, result));
        }
    }
    fastest.expect("at least one try")
}

fn demo() -> Machine {
    let mut machine = Machine::default();
    machine.set_start("q0");
    for (from, symbol, to) in
        [("q0", "a", "q1"), ("q1", "a", "q1"), ("q1", "b", "q1"), ("q1", "a", "q2")]
    {
        machine.arrow(from, symbol, to);
    }
    machine.set_accepting("q2");
    machine
}

/// Every state reads `a` to its neighbour and `b` to a distant state.
fn web(states: u32) -> Machine {
    let mut machine = Machine::default();
    machine.set_start("q0");
    for i in 0..states {
        machine.arrow(&format!("q{i}"), "a", &format!("q{}", (i + 1) % states));
        machine.arrow(&format!("q{i}"), "b", &format!("q{}", (i * i + 3) % states));
    }
    machine.set_accepting(&format!("q{}", states - 1));
    machine
}

fn main() {
    let theme = Theme::named("paper").expect("a known theme");
    for (name, machine, input) in [("v1demo", demo(), "abbaba"), ("web20", web(20), "abaababbab")] {
        let wires = machine.wires();
        let diagram = Diagram::with_wires(&machine, &wires);
        println!("{name}, {} x {} units", diagram.width, diagram.height);
        for scale in [1.0, 2.0, 3.0] {
            let (time, bytes) = best(|| raster::png(&machine, &diagram, &theme, scale));
            println!("  png    x{scale}  {time:9.1?}  {:6} bytes", bytes.len());
        }
        let symbols: Vec<String> = input.chars().map(String::from).collect();
        let ids: Vec<Option<u32>> = symbols.iter().map(|s| machine.symbols.get(s)).collect();
        let trace = Trace::new(&machine, &wires, &ids);
        let timeline = Timeline::new(&trace, 1.0);
        let stage = Stage::new(&diagram, symbols.iter().map(|s| &**s));
        let (time, bytes) =
            best(|| raster::run_png(&machine, &diagram, &stage, &timeline, &theme, 2.0, 1.0));
        println!("  run    x2  {time:9.1?}  {:6} bytes", bytes.len());
        let (time, bytes) = best(|| {
            mp4::film(&machine, &diagram, &stage, &timeline, &theme, 2.0, 60, || Ok::<_, ()>(()))
                .unwrap()
        });
        println!("  mp4    x2  {time:9.1?}  {:6} bytes", bytes.len());
        for scale in [1.0, 2.0] {
            let (time, bytes) = best(|| {
                gif::gif(&machine, &diagram, &stage, &timeline, &theme, scale, 33, || {
                    Ok::<_, ()>(())
                })
                .unwrap()
            });
            println!(
                "  gif    x{scale}  {time:9.1?}  {:6} bytes, {:.1} s long",
                bytes.len(),
                timeline.length()
            );
        }
    }
}
