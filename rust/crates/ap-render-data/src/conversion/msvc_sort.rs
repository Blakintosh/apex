//! A bit-for-bit replica of the MSVC (VS2012/2013) `std::sort` APE is built with (C# `MsvcSort`, AP-DATA-62).
//!
//! `std::sort` isn't stable, so wherever APE sorts elements with equal keys the order it leaves depends on the exact
//! algorithm: introsort with `_ISORT_MAX = 32`, median-of-three and Tukey's ninther above 40 elements, the "fat
//! partition" `_Unguarded_partition`, a `1.5 log2(N)` depth budget and a heap-sort fallback (conversion.md §1.9;
//! checked against the partition routines in the exe, e.g. 0x14068EBD0). Sorting proxies (indices, small keyed copies)
//! with the same predicate leaves them in the same order the exe leaves the real elements.

const ISORT_MAX: usize = 32;

/// `std::sort(first, last, pred)`: `less(a, b)` is a strict weak "a before b".
pub fn sort<T: Copy, F: FnMut(&T, &T) -> bool>(a: &mut [T], mut less: F) {
    let n = a.len();
    sort_range(a, 0, n, n as i64, &mut less);
}

fn sort_range<T: Copy, F: FnMut(&T, &T) -> bool>(a: &mut [T], mut first: usize, mut last: usize, mut ideal: i64, less: &mut F) {
    let mut count;
    loop {
        count = last - first;
        if !(ISORT_MAX < count && 0 < ideal) {
            break;
        }
        let (m_first, m_second) = unguarded_partition(a, first, last, less);
        ideal /= 2;
        ideal += ideal / 2;
        if m_first - first < last - m_second {
            sort_range(a, first, m_first, ideal, less);
            first = m_second;
        } else {
            sort_range(a, m_second, last, ideal, less);
            last = m_first;
        }
    }
    if ISORT_MAX < count {
        make_heap(a, first, last, less);
        while 1 < last - first {
            pop_heap(a, first, last, less);
            last -= 1;
        }
    } else if 1 < count {
        insertion_sort(a, first, last, less);
    }
}

fn insertion_sort<T: Copy, F: FnMut(&T, &T) -> bool>(a: &mut [T], first: usize, last: usize, less: &mut F) {
    if first == last {
        return;
    }
    let mut next = first + 1;
    while next != last {
        let val = a[next];
        if less(&val, &a[first]) {
            a.copy_within(first..next, first + 1);
            a[first] = val;
        } else {
            let mut next1 = next;
            let mut first1 = next1 - 1;
            while less(&val, &a[first1]) {
                a[next1] = a[first1];
                next1 = first1;
                first1 -= 1;
            }
            a[next1] = val;
        }
        next += 1;
    }
}

fn med3<T: Copy, F: FnMut(&T, &T) -> bool>(a: &mut [T], first: usize, mid: usize, last: usize, less: &mut F) {
    if less(&a[mid], &a[first]) {
        a.swap(mid, first);
    }
    if less(&a[last], &a[mid]) {
        a.swap(last, mid);
        if less(&a[mid], &a[first]) {
            a.swap(mid, first);
        }
    }
}

fn median<T: Copy, F: FnMut(&T, &T) -> bool>(a: &mut [T], first: usize, mid: usize, last: usize, less: &mut F) {
    if 40 < last - first {
        let step = (last - first + 1) / 8;
        med3(a, first, first + step, first + 2 * step, less);
        med3(a, mid - step, mid, mid + step, less);
        med3(a, last - 2 * step, last - step, last, less);
        med3(a, first + step, mid, last - step, less);
    } else {
        med3(a, first, mid, last, less);
    }
}

fn unguarded_partition<T: Copy, F: FnMut(&T, &T) -> bool>(
    a: &mut [T],
    first: usize,
    last: usize,
    less: &mut F,
) -> (usize, usize) {
    let mid = first + (last - first) / 2;
    median(a, first, mid, last - 1, less);
    let mut pfirst = mid;
    let mut plast = pfirst + 1;

    while first < pfirst && !less(&a[pfirst - 1], &a[pfirst]) && !less(&a[pfirst], &a[pfirst - 1]) {
        pfirst -= 1;
    }
    while plast < last && !less(&a[plast], &a[pfirst]) && !less(&a[pfirst], &a[plast]) {
        plast += 1;
    }

    let mut gfirst = plast;
    let mut glast = pfirst;
    loop {
        while gfirst < last {
            if less(&a[pfirst], &a[gfirst]) {
            } else if less(&a[gfirst], &a[pfirst]) {
                break;
            } else {
                if plast != gfirst {
                    a.swap(plast, gfirst);
                }
                plast += 1;
            }
            gfirst += 1;
        }
        while first < glast {
            if less(&a[glast - 1], &a[pfirst]) {
            } else if less(&a[pfirst], &a[glast - 1]) {
                break;
            } else {
                pfirst -= 1;
                if pfirst != glast - 1 {
                    a.swap(pfirst, glast - 1);
                }
            }
            glast -= 1;
        }
        if glast == first && gfirst == last {
            return (pfirst, plast);
        }
        if glast == first {
            if plast != gfirst {
                a.swap(pfirst, plast);
            }
            plast += 1;
            a.swap(pfirst, gfirst);
            pfirst += 1;
            gfirst += 1;
        } else if gfirst == last {
            glast -= 1;
            pfirst -= 1;
            if glast != pfirst {
                a.swap(glast, pfirst);
            }
            plast -= 1;
            a.swap(pfirst, plast);
        } else {
            glast -= 1;
            a.swap(gfirst, glast);
            gfirst += 1;
        }
    }
}

fn push_heap<T: Copy, F: FnMut(&T, &T) -> bool>(a: &mut [T], first: usize, mut hole: usize, top: usize, val: T, less: &mut F) {
    while top < hole {
        let idx = (hole - 1) / 2;
        if !less(&a[first + idx], &val) {
            break;
        }
        a[first + hole] = a[first + idx];
        hole = idx;
    }
    a[first + hole] = val;
}

fn adjust_heap<T: Copy, F: FnMut(&T, &T) -> bool>(a: &mut [T], first: usize, mut hole: usize, bottom: usize, val: T, less: &mut F) {
    let top = hole;
    let mut idx = 2 * hole + 2;
    while idx < bottom {
        if less(&a[first + idx], &a[first + idx - 1]) {
            idx -= 1;
        }
        a[first + hole] = a[first + idx];
        hole = idx;
        idx = 2 * idx + 2;
    }
    if idx == bottom {
        a[first + hole] = a[first + bottom - 1];
        hole = bottom - 1;
    }
    push_heap(a, first, hole, top, val, less);
}

fn make_heap<T: Copy, F: FnMut(&T, &T) -> bool>(a: &mut [T], first: usize, last: usize, less: &mut F) {
    let bottom = last - first;
    let mut hole = bottom / 2;
    while 0 < hole {
        hole -= 1;
        let val = a[first + hole];
        adjust_heap(a, first, hole, bottom, val, less);
    }
}

fn pop_heap<T: Copy, F: FnMut(&T, &T) -> bool>(a: &mut [T], first: usize, last: usize, less: &mut F) {
    let val = a[last - 1];
    a[last - 1] = a[first];
    adjust_heap(a, first, 0, last - 1 - first, val, less);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lcg(seed: &mut u64) -> u64 {
        *seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        *seed >> 33
    }

    #[test]
    fn ap_data_62_sorts_and_is_unstable_like_msvc() {
        let mut seed = 7;
        for n in [0usize, 1, 2, 31, 32, 33, 41, 100, 1000, 5000] {
            // Keys with many ties; the payload records the original position.
            let mut v: Vec<(u32, usize)> = (0..n).map(|i| ((lcg(&mut seed) % 8) as u32, i)).collect();
            sort(&mut v, |a, b| a.0 < b.0);
            assert!(v.windows(2).all(|w| w[0].0 <= w[1].0), "n={n}");
            let mut seen: Vec<usize> = v.iter().map(|p| p.1).collect();
            seen.sort_unstable();
            assert!(seen.iter().enumerate().all(|(i, &p)| i == p));
        }
        // A sorted run of 33 equal keys: one fat partition, nothing moves.
        let mut eq: Vec<(u32, usize)> = (0..33).map(|i| (1, i)).collect();
        sort(&mut eq, |a, b| a.0 < b.0);
        assert!(eq.iter().enumerate().all(|(i, p)| p.1 == i));
    }

    #[test]
    fn ap_data_62_heap_fallback_when_the_budget_runs_out() {
        // An adversarial-ish input with depth budget 0 goes straight to the heap path and still sorts.
        let mut v: Vec<u32> = (0..200).map(|i| (i * 7919) % 211).collect();
        let n = v.len();
        sort_range(&mut v, 0, n, 0, &mut |a: &u32, b: &u32| a < b);
        assert!(v.windows(2).all(|w| w[0] <= w[1]));
    }
}
