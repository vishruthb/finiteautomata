use super::canvas::blend;
use super::*;
use crate::trace::Trace;

pub fn sample() -> Machine {
    let mut machine = Machine::default();
    machine.set_start("q0");
    for (from, symbol, to) in [
        ("q0", "a", "q0"),
        ("q0", "a", "q1"),
        ("q1", "b", "a long name"),
        ("a long name", "", "q0"),
        ("a long name", "b", "q1"),
    ] {
        machine.arrow(from, symbol, to);
    }
    machine.set_accepting("q1");
    machine.set_accepting("a long name");
    machine
}

fn theme(name: &str) -> Theme {
    Theme::named(name).unwrap()
}

fn clear() -> Theme {
    Theme { background: None, ..theme("night") }
}

/// Runs `machine` on `input`, one symbol per letter, and hands over the scene.
pub fn staged<T>(
    machine: &Machine,
    input: &str,
    work: impl FnOnce(&Diagram, &Stage, &Timeline) -> T,
) -> T {
    let wires = machine.wires();
    let diagram = Diagram::with_wires(machine, &wires);
    let symbols: Vec<String> = input.chars().map(String::from).collect();
    let ids: Vec<_> = symbols.iter().map(|s| machine.symbols.get(s)).collect();
    let trace = Trace::new(machine, &wires, &ids);
    let stage = Stage::new(&diagram, symbols.iter().map(|s| &**s));
    work(&diagram, &stage, &Timeline::new(&trace, 1.0))
}

/// Paints a run frame by frame as opaque RGBA and hands each distinct frame
/// to `sink`, together with the number of frame periods it stays.
#[allow(clippy::too_many_arguments)]
pub fn film(
    machine: &Machine,
    diagram: &Diagram,
    stage: &Stage,
    timeline: &Timeline,
    theme: &Theme,
    scale: f32,
    fps: u32,
    sink: &mut dyn FnMut(&[u8], u32),
) {
    let scene = Scene { machine, diagram, theme: opaque(theme) };
    let film = Film::new(scene, stage, timeline, scale, 1.0 / fps.max(1) as f32);
    let mut reel = film.reel(0..film.length());
    let (mut since, mut shown) = (0, reel.pixels().to_vec());
    while let Some((at, area)) = reel.next() {
        sink(shown.as_flattened(), at - since);
        since = at;
        for row in area.rows(reel.area()) {
            shown[row.clone()].copy_from_slice(&reel.pixels()[row]);
        }
    }
    sink(shown.as_flattened(), film.length() - since);
}

struct Picture {
    size: (u32, u32),
    density: Option<u32>,
    pixels: Vec<Pixel>,
}

fn decode(bytes: &[u8]) -> Picture {
    let mut decoder = ::png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(::png::Transformations::ALPHA);
    let mut reader = decoder.read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    reader.next_frame(&mut data).unwrap();
    let info = reader.info();
    Picture {
        size: (info.width, info.height),
        density: info.pixel_dims.map(|dims| dims.xppu),
        pixels: data.chunks_exact(4).map(|p| [p[0], p[1], p[2], p[3]]).collect(),
    }
}

fn worst(a: &[Pixel], b: &[Pixel]) -> u8 {
    assert_eq!(a.len(), b.len());
    a.as_flattened().iter().zip(b.as_flattened()).map(|(a, b)| a.abs_diff(*b)).max().unwrap()
}

#[test]
fn a_still_has_the_size_that_was_asked_for() {
    let machine = sample();
    let diagram = Diagram::new(&machine);
    for (scale, density) in [(1.0, None), (1.37, Some(5178)), (2.0, Some(7559))] {
        let picture = decode(&png(&machine, &diagram, &theme("paper"), scale));
        let pixels = |length: f32| (length * scale).round() as u32;
        assert_eq!(picture.size, (pixels(diagram.width), pixels(diagram.height)));
        assert_eq!(picture.density, density);
        assert_eq!(picture.pixels[0], [255; 4]);
    }
}

/// The canvas of a still and the PNG made from it.
fn canvas_and_png(theme: Theme, scale: f32) -> (Vec<Pixel>, Vec<Pixel>) {
    let machine = sample();
    let diagram = Diagram::new(&machine);
    let scene = Scene { machine: &machine, diagram: &diagram, theme };
    let mut drawing = Drawing::new(whole(diagram.width, diagram.height, scale), scale);
    scene.wires(&mut drawing);
    scene.states(&mut drawing, &scene.idle());
    let mut canvas = scene.canvas(drawing.clip);
    drawing.strips().for_each(|strip| canvas.paint(strip));
    (canvas.pixels, decode(&png(&machine, &diagram, &theme, scale)).pixels)
}

#[test]
fn encoding_hardly_changes_a_colour() {
    for theme in Theme::NAMES.map(theme) {
        let (canvas, picture) = canvas_and_png(theme, 1.5);
        assert!(worst(&picture, &canvas) <= 7);
    }
}

#[test]
fn a_loud_theme_does_not_run_out_of_colours() {
    let hex = Color::hex;
    let loud = Theme {
        background: Some(hex(0xfff8e7)),
        line: hex(0xff00aa),
        text: hex(0x003300),
        fill: hex(0x00e5ff),
        accept: hex(0xff6a00),
        accept_fill: hex(0xb4ff39),
        ..theme("paper")
    };
    let (canvas, picture) = canvas_and_png(loud, 3.0);
    assert!(worst(&picture, &canvas) <= 10);
}

#[test]
fn a_faint_fill_stays() {
    let faint =
        Theme { fill: Color::hex(0xfcfcfd), accept_fill: Color::hex(0xfdfcfc), ..theme("paper") };
    let (canvas, picture) = canvas_and_png(faint, 1.0);
    for flat in [faint.fill, faint.accept_fill].map(solid) {
        let mut pixels =
            canvas.iter().zip(&picture).filter(|(&before, _)| before == flat).peekable();
        assert!(pixels.peek().is_some());
        assert!(pixels.all(|(_, &after)| after == flat));
    }
}

#[test]
fn no_background_means_transparent() {
    let machine = sample();
    let diagram = Diagram::new(&machine);
    let picture = decode(&png(&machine, &diagram, &clear(), 2.0));
    assert_eq!(picture.pixels[0][3], 0);
    let node = diagram.nodes[0].at * 2.0;
    let inside = picture.pixels[(node.y as usize - 30) * picture.size.0 as usize + node.x as usize];
    assert_eq!(inside, solid(clear().fill));
    // Laid over the night background, it looks like the opaque picture.
    let behind = solid(theme("night").background.unwrap());
    let laid: Vec<Pixel> = picture
        .pixels
        .iter()
        .map(|&[r, g, b, a]| blend(behind, [r, g, b, 255], a as u32))
        .collect();
    let opaque = decode(&png(&machine, &diagram, &theme("night"), 2.0));
    assert!(worst(&laid, &opaque.pixels) <= 14);
}

#[test]
fn a_clipped_picture_matches_the_full_one() {
    let machine = sample();
    staged(&machine, "aab", |diagram, stage, timeline| {
        let scene = Scene { machine: &machine, diagram, theme: theme("paper") };
        let moment = scene.at(timeline, timeline.begin(1) + 0.2);
        let paint = |clip: Option<Area>| {
            let whole = whole(stage.width, stage.height, 1.3);
            let mut drawing = Drawing::new(clip.unwrap_or(whole), 1.3);
            scene.ground(&mut drawing, stage);
            scene.moment(&mut drawing, stage, &moment);
            let mut canvas = scene.canvas(whole);
            drawing.strips().for_each(|strip| canvas.paint(strip));
            canvas
        };
        let full = paint(None);
        for left in (0..full.area.width()).step_by(37) {
            let clip = Area { left, top: left / 4, right: left + 29, bottom: left / 4 + 90 }
                .meet(full.area);
            let part = paint(Some(clip));
            for row in clip.rows(full.area) {
                assert_eq!(part.pixels[row.clone()], full.pixels[row]);
            }
        }
    });
}

#[test]
fn a_film_shows_every_moment_as_a_fresh_painting_would() {
    let machine = sample();
    let long = "aab".repeat(20);
    for input in ["", "aab", "ba", &long] {
        staged(&machine, input, |diagram, stage, timeline| {
            assert_eq!(
                stage.tape_length > stage.tape_width,
                input == long,
                "only the long tape scrolls"
            );
            let scene = Scene { machine: &machine, diagram, theme: opaque(&clear()) };
            let (fps, mut at, mut last) = (10, 0, Vec::new());
            film(&machine, diagram, stage, timeline, &clear(), 0.8, fps, &mut |pixels, hold| {
                assert_ne!(pixels, last, "equal frames are merged");
                last = pixels.to_vec();
                for i in at..at + hold {
                    let mut drawing = Drawing::new(whole(stage.width, stage.height, 0.8), 0.8);
                    let moment = scene.at(timeline, i as f32 * (1.0 / fps as f32));
                    scene.ground(&mut drawing, stage);
                    scene.moment(&mut drawing, stage, &moment);
                    let mut canvas = scene.canvas(drawing.clip);
                    drawing.strips().for_each(|strip| canvas.paint(strip));
                    assert!(canvas.pixels.as_flattened() == pixels, "frame {i} of {input:?}");
                }
                at += hold;
            });
            assert_eq!(at, (timeline.length() * fps as f32).round() as u32);
        });
    }
}

#[test]
fn the_same_run_gives_the_same_bytes() {
    let machine = sample();
    staged(&machine, "aab", |diagram, stage, timeline| {
        let paint = || run_png(&machine, diagram, stage, timeline, &theme("blueprint"), 1.0, 1.0);
        assert_eq!(paint(), paint());
        assert_eq!(decode(&paint()).size, film_size(stage, 1.0));
    });
}

#[test]
fn an_empty_machine_is_a_blank_picture() {
    let machine = Machine::default();
    let blank = decode(&png(&machine, &Diagram::new(&machine), &theme("paper"), 1.0));
    assert!(blank.pixels.iter().all(|&p| p == [255; 4]));
    staged(&machine, "", |diagram, stage, timeline| {
        let mut frames = 0;
        film(&machine, diagram, stage, timeline, &theme("paper"), 1.0, 30, &mut |_, hold| {
            frames += hold
        });
        assert_eq!(frames, (timeline.length() * 30.0).round() as u32);
    });
}

#[test]
fn odd_scales_are_brought_into_range() {
    let machine = sample();
    staged(&machine, "a", |_, stage, _| {
        for scale in [f32::INFINITY, 1e9, 100.0] {
            let (width, height) = film_size(stage, scale);
            assert!((width as f32) * (height as f32) < MOST_PIXELS * 1.01);
        }
        for scale in [f32::NAN, -1.0, 0.0] {
            assert_eq!(film_size(stage, scale), film_size(stage, SMALLEST_SCALE));
        }
    });
    let mut chain = Machine::default();
    for i in 0..600 {
        chain.arrow(&format!("q{i}"), "a", &format!("q{}", i + 1));
    }
    chain.set_start("q0");
    staged(&chain, "a", |_, stage, _| {
        assert_eq!(film_size(stage, 2.0).0, 65535, "the most a GIF can store")
    });
}

#[test]
fn many_pulses_do_not_repaint_the_same_pixels_over_and_over() {
    let mut machine = Machine::default();
    machine.set_start("q0");
    for i in 0..60 {
        (1..4)
            .for_each(|k| machine.arrow(&format!("q{i}"), "a", &format!("q{}", (i * 3 + k) % 60)));
    }
    staged(&machine, "aaaaaa", |diagram, stage, timeline| {
        let scene = Scene { machine: &machine, diagram, theme: theme("paper") };
        let film = Film::new(scene, stage, timeline, 1.0, 0.02);
        let moment = |time: f32| film.scene.at(timeline, timeline.begin(5) + time);
        assert!(moment(0.3).pulses.len() > 150);
        let areas = film.differences(&moment(0.3), &moment(0.32));
        let whole = film.reel(0..1).area().size();
        assert!(areas.iter().map(Area::size).sum::<usize>() < 2 * whole);
    });
}

#[test]
fn any_bytes_survive_compression() {
    let mut seed = 7u32;
    let mut noise = |below: u32| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed % below) as u8
    };
    for (width, height, below) in
        [(1, 1, 256), (3, 1, 2), (700, 300, 1), (300, 700, 3), (257, 300, 256), (40000, 3, 2)]
    {
        let mut rows = vec![0; (width + 1) * height];
        rows.chunks_exact_mut(width + 1).for_each(|row| row[1..].fill_with(|| noise(below)));
        let bytes = png::gray(&rows, width);
        let mut reader = ::png::Decoder::new(std::io::Cursor::new(&bytes)).read_info().unwrap();
        let mut data = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut data).unwrap();
        assert!(data.chunks_exact(width).eq(rows.chunks_exact(width + 1).map(|row| &row[1..])));
    }
}
