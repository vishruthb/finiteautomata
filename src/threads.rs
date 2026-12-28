//! Shares long lists of work between threads.

use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Mutex, OnceLock};

/// How many threads work at once. More of them would mostly wait for memory:
/// the system hands out fresh pages to one thread at a time.
fn cores() -> usize {
    static CORES: OnceLock<usize> = OnceLock::new();
    *CORES.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(4)))
}

/// Runs `work` on all items and adds what it writes to `out` in the order of
/// the items. `join` moves the content of its second argument to the end of
/// its first. Ask for one worker per 25 microseconds of work or so, since a
/// thread takes about that long to start.
pub fn gather<I: Sync, P: Default + Send>(
    workers: usize,
    items: &[I],
    out: &mut P,
    work: impl Fn(&I, &mut P) + Sync,
    join: impl Fn(&mut P, &mut P),
) {
    let workers = workers.min(cores());
    if workers < 2 {
        return items.iter().for_each(|item| work(item, out));
    }
    let next = AtomicUsize::new(0);
    // Memory that has been used before is quicker than new memory.
    let spare = Mutex::new(Vec::new());
    let (send, receive) = sync_channel(workers);
    let run = |send: SyncSender<(usize, P)>| loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        let Some(item) = items.get(i) else { break };
        let mut part = spare.lock().unwrap().pop().unwrap_or_default();
        work(item, &mut part);
        send.send((i, part)).unwrap();
    };
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let send = send.clone();
            let run = &run;
            scope.spawn(move || run(send));
        }
        drop(send);
        let mut waiting: Vec<Option<P>> = items.iter().map(|_| None).collect();
        let mut joined = 0;
        for (i, part) in receive {
            waiting[i] = Some(part);
            while let Some(mut part) = waiting.get_mut(joined).and_then(Option::take) {
                join(out, &mut part);
                spare.lock().unwrap().push(part);
                joined += 1;
            }
        }
    });
}

/// Runs `work` once for each number below `count` and returns the results in
/// order. Threads that finish early take the next number, so that jobs of
/// any size keep all of them busy.
pub fn each<R: Send>(count: usize, work: impl Fn(usize) -> R + Sync) -> Vec<R> {
    try_each(count, usize::MAX, || Ok::<_, Infallible>(()), work).unwrap_or_else(|e| match e {})
}

/// The same for long work, on at most `most` threads. The calling thread asks
/// `check` before each of its jobs, and an error ends the work early.
pub fn try_each<R: Send, E>(
    count: usize,
    most: usize,
    check: impl Fn() -> Result<(), E>,
    work: impl Fn(usize) -> R + Sync,
) -> Result<Vec<R>, E> {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let next = AtomicUsize::new(0);
    let numbers = || {
        std::iter::repeat_with(|| next.fetch_add(1, Ordering::Relaxed)).take_while(|&i| i < count)
    };
    let job = |i| (i, work(i));
    let mut results = std::thread::scope(|scope| {
        let helper = || numbers().map(job).collect::<Vec<_>>();
        let helpers: Vec<_> =
            (1..cores.min(count).min(most)).map(|_| scope.spawn(helper)).collect();
        let own: Result<Vec<_>, E> = numbers().map(|i| check().map(|()| job(i))).collect();
        if own.is_err() {
            next.store(count, Ordering::Relaxed);
        }
        let mut results = own?;
        for helper in helpers {
            results.extend(helper.join().expect("a worker panicked"));
        }
        Ok(results)
    })?;
    results.sort_unstable_by_key(|&(i, _)| i);
    Ok(results.into_iter().map(|(_, result)| result).collect())
}

/// How many threads may each hold a few copies of a picture of this size, at
/// about ten bytes per pixel, without the use of more than two gigabytes.
pub fn that_fit(width: u32, height: u32) -> usize {
    ((1 << 31) / (10 * width as usize * height as usize)).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_order() {
        for count in [0, 1, 3, 4, 5, 100, 1000] {
            let items: Vec<usize> = (0..count).collect();
            let mut out = vec![7];
            let twice = |&i: &usize, part: &mut Vec<usize>| part.extend([i, i]);
            gather(count, &items, &mut out, twice, Vec::append);
            let expected: Vec<usize> =
                [7].into_iter().chain((0..2 * count).map(|i| i / 2)).collect();
            assert_eq!(out, expected);
        }
    }

    #[test]
    fn an_error_ends_the_work() {
        let asked = AtomicUsize::new(0);
        let check = || match asked.fetch_add(1, Ordering::Relaxed) {
            0 | 1 => Ok(()),
            _ => Err("stop"),
        };
        assert_eq!(try_each(100, 1, check, |i| i), Err("stop"));
        assert_eq!(asked.into_inner(), 3);
        assert_eq!(try_each(100, 3, || Ok::<_, ()>(()), |i| i), Ok((0..100).collect()));
    }
}
