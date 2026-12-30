//! Ordered parallel map for work that waits on the filesystem.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Measured on 1,000 fresh files on Windows: the first open of each file costs about 1 ms, which
/// is mostly virus-scanner wait. The status hash pass measured 8 threads as faster than 16.
const MAX_WORKERS: usize = 8;
/// One thread starts in about 0.1 ms, so smaller lists do not repay the threads.
const MIN_ITEMS_PER_WORKER: usize = 4;

/// Applies `work` to each item and returns the results in input order.
pub(crate) fn map_ordered<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let workers = std::thread::available_parallelism()
        .map_or(1, |count| count.get())
        .min(MAX_WORKERS)
        .min(items.len() / MIN_ITEMS_PER_WORKER);
    if workers < 2 {
        return items.iter().map(work).collect();
    }
    // Workers take one item at a time, so one large file does not hold a fixed share of the list.
    let next = AtomicUsize::new(0);
    let mut indexed = std::thread::scope(|scope| {
        let handles = (0..workers)
            .map(|_| {
                scope.spawn(|| {
                    let mut local = Vec::new();
                    loop {
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(index) else {
                            return local;
                        };
                        local.push((index, work(item)));
                    }
                })
            })
            .collect::<Vec<_>>();
        let mut indexed = Vec::with_capacity(items.len());
        for handle in handles {
            match handle.join() {
                Ok(local) => indexed.extend(local),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        indexed
    });
    indexed.sort_unstable_by_key(|(index, _)| *index);
    indexed.into_iter().map(|(_, result)| result).collect()
}

#[cfg(test)]
mod tests {
    use super::map_ordered;

    #[test]
    fn results_keep_input_order_for_serial_and_parallel_lists() {
        for length in [0, 1, 7, 8, 1_000] {
            let items = (0..length).collect::<Vec<usize>>();
            let expected = items.iter().map(|item| item * 3).collect::<Vec<_>>();
            assert_eq!(map_ordered(&items, |item| item * 3), expected);
        }
    }
}
