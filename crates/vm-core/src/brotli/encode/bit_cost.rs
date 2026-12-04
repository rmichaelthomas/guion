//! Estimates of the bits a population of symbols costs, with the cost of its code.

use super::util::{fast_log2, Histogram};

pub fn bits_entropy(population: &[u32]) -> f64 {
    let mut sum = 0usize;
    let mut retval = 0f64;
    for &p in population {
        let p = p as usize;
        sum += p;
        retval -= p as f64 * fast_log2(p);
    }
    if sum != 0 {
        retval += sum as f64 * fast_log2(sum);
    }
    if retval < sum as f64 {
        retval = sum as f64;
    }
    retval
}

pub fn population_cost<const N: usize>(histogram: &Histogram<N>) -> f64 {
    const ONE: f64 = 12.0;
    const TWO: f64 = 20.0;
    const THREE: f64 = 28.0;
    const FOUR: f64 = 37.0;
    let data_size = N;
    if histogram.total_count == 0 {
        return ONE;
    }
    let mut count = 0usize;
    let mut s = [0usize; 5];
    for i in 0..data_size {
        if histogram.data[i] > 0 {
            s[count] = i;
            count += 1;
            if count > 4 {
                break;
            }
        }
    }
    if count == 1 {
        return ONE;
    }
    if count == 2 {
        return TWO + histogram.total_count as f64;
    }
    if count == 3 {
        let histo0 = histogram.data[s[0]];
        let histo1 = histogram.data[s[1]];
        let histo2 = histogram.data[s[2]];
        let histomax = histo0.max(histo1.max(histo2));
        return THREE + f64::from(2 * (histo0 + histo1 + histo2) - histomax);
    }
    if count == 4 {
        let mut histo = [0u32; 4];
        for i in 0..4 {
            histo[i] = histogram.data[s[i]];
        }
        for i in 0..4 {
            for j in i + 1..4 {
                if histo[j] > histo[i] {
                    histo.swap(j, i);
                }
            }
        }
        let h23 = histo[2] + histo[3];
        let histomax = h23.max(histo[0]);
        return FOUR + f64::from(3 * h23 + 2 * (histo[0] + histo[1]) - histomax);
    }
    let mut bits = 0.0f64;
    let mut max_depth = 1usize;
    let mut depth_histo = [0u32; 18];
    let log2total = fast_log2(histogram.total_count);
    let mut i = 0;
    while i < data_size {
        if histogram.data[i] > 0 {
            let log2p = log2total - fast_log2(histogram.data[i] as usize);
            let mut depth = (log2p + 0.5) as usize;
            bits += f64::from(histogram.data[i]) * log2p;
            if depth > 15 {
                depth = 15;
            }
            if depth > max_depth {
                max_depth = depth;
            }
            depth_histo[depth] += 1;
            i += 1;
        } else {
            let mut reps = 1u32;
            let mut k = i + 1;
            while k < data_size && histogram.data[k] == 0 {
                reps += 1;
                k += 1;
            }
            i += reps as usize;
            if i == data_size {
                break;
            }
            if reps < 3 {
                depth_histo[0] += reps;
            } else {
                reps -= 2;
                while reps > 0 {
                    depth_histo[17] += 1;
                    bits += 3.0;
                    reps >>= 3;
                }
            }
        }
    }
    bits += (18 + 2 * max_depth) as f64;
    bits += bits_entropy(&depth_histo);
    bits
}
