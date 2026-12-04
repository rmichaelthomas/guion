//! Huffman code construction and the representation of code lengths in the stream.

#[derive(Clone, Copy, Default)]
pub struct HuffmanTree {
    pub total_count: u32,
    pub index_left: i16,
    pub index_right_or_value: i16,
}

impl HuffmanTree {
    pub fn new(count: u32, left: i16, right: i16) -> Self {
        HuffmanTree {
            total_count: count,
            index_left: left,
            index_right_or_value: right,
        }
    }
}

const SHELL_GAPS: [usize; 6] = [132, 57, 23, 10, 4, 1];

/// The sort the reference uses (insertion sort for short inputs, otherwise Shell sort); ties are
/// ordered by it, so the same one is needed to make the same codes.
pub fn sort_huffman_tree_items(
    items: &mut [HuffmanTree],
    n: usize,
    comparator: fn(&HuffmanTree, &HuffmanTree) -> bool,
) {
    if n < 13 {
        for i in 1..n {
            let tmp = items[i];
            let mut k = i;
            let mut j = i - 1;
            while comparator(&tmp, &items[j]) {
                items[k] = items[j];
                k = j;
                if j == 0 {
                    break;
                }
                j -= 1;
            }
            items[k] = tmp;
        }
    } else {
        let mut g = if n < 57 { 2 } else { 0 };
        while g < 6 {
            let gap = SHELL_GAPS[g];
            for i in gap..n {
                let mut j = i;
                let tmp = items[i];
                while j >= gap && comparator(&tmp, &items[j - gap]) {
                    items[j] = items[j - gap];
                    j -= gap;
                }
                items[j] = tmp;
            }
            g += 1;
        }
    }
}

pub fn set_depth(p0: usize, pool: &[HuffmanTree], depth: &mut [u8], max_depth: i32) -> bool {
    let mut stack = [0i32; 16];
    let mut level = 0i32;
    let mut p = p0;
    stack[0] = -1;
    loop {
        if pool[p].index_left >= 0 {
            level += 1;
            if level > max_depth {
                return false;
            }
            stack[level as usize] = i32::from(pool[p].index_right_or_value);
            p = pool[p].index_left as usize;
            continue;
        } else {
            depth[pool[p].index_right_or_value as usize] = level as u8;
        }
        while level >= 0 && stack[level as usize] == -1 {
            level -= 1;
        }
        if level < 0 {
            return true;
        }
        p = stack[level as usize] as usize;
        stack[level as usize] = -1;
    }
}

/// Orders leaves least popular first, ties by the larger symbol first.
fn less(a: &HuffmanTree, b: &HuffmanTree) -> bool {
    if a.total_count != b.total_count {
        return a.total_count < b.total_count;
    }
    a.index_right_or_value > b.index_right_or_value
}

/// Creates the Huffman code lengths of the population counts `data` into `depth`, no deeper
/// than `tree_limit`. `tree` is scratch of at least `2 * length + 1` nodes.
pub fn create_huffman_tree(
    data: &[u32],
    length: usize,
    tree_limit: i32,
    tree: &mut [HuffmanTree],
    depth: &mut [u8],
) {
    let sentinel = HuffmanTree::new(u32::MAX, -1, -1);
    let mut count_limit = 1u32;
    loop {
        let mut n = 0usize;
        let mut i = length;
        while i != 0 {
            i -= 1;
            if data[i] != 0 {
                let count = data[i].max(count_limit);
                tree[n] = HuffmanTree::new(count, -1, i as i16);
                n += 1;
            }
        }
        if n == 1 {
            depth[tree[0].index_right_or_value as usize] = 1;
            break;
        }
        sort_huffman_tree_items(tree, n, less);
        tree[n] = sentinel;
        tree[n + 1] = sentinel;
        let mut i = 0usize;
        let mut j = n + 1;
        let mut k = n - 1;
        while k != 0 {
            let left;
            let right;
            if tree[i].total_count <= tree[j].total_count {
                left = i;
                i += 1;
            } else {
                left = j;
                j += 1;
            }
            if tree[i].total_count <= tree[j].total_count {
                right = i;
                i += 1;
            } else {
                right = j;
                j += 1;
            }
            let j_end = 2 * n - k;
            tree[j_end].total_count = tree[left].total_count.wrapping_add(tree[right].total_count);
            tree[j_end].index_left = left as i16;
            tree[j_end].index_right_or_value = right as i16;
            tree[j_end + 1] = sentinel;
            k -= 1;
        }
        if set_depth(2 * n - 1, tree, depth, tree_limit) {
            break;
        }
        count_limit *= 2;
    }
}

fn reverse(v: &mut [u8], start: usize, end: usize) {
    v[start..end].reverse();
}

fn write_huffman_tree_repetitions(
    previous_value: u8,
    value: u8,
    mut repetitions: usize,
    tree_size: &mut usize,
    tree: &mut [u8],
    extra_bits_data: &mut [u8],
) {
    if previous_value != value {
        tree[*tree_size] = value;
        extra_bits_data[*tree_size] = 0;
        *tree_size += 1;
        repetitions -= 1;
    }
    if repetitions == 7 {
        tree[*tree_size] = value;
        extra_bits_data[*tree_size] = 0;
        *tree_size += 1;
        repetitions -= 1;
    }
    if repetitions < 3 {
        for _ in 0..repetitions {
            tree[*tree_size] = value;
            extra_bits_data[*tree_size] = 0;
            *tree_size += 1;
        }
    } else {
        let start = *tree_size;
        repetitions -= 3;
        loop {
            tree[*tree_size] = 16;
            extra_bits_data[*tree_size] = (repetitions & 0x3) as u8;
            *tree_size += 1;
            repetitions >>= 2;
            if repetitions == 0 {
                break;
            }
            repetitions -= 1;
        }
        reverse(tree, start, *tree_size);
        reverse(extra_bits_data, start, *tree_size);
    }
}

fn write_huffman_tree_repetitions_zeros(
    mut repetitions: usize,
    tree_size: &mut usize,
    tree: &mut [u8],
    extra_bits_data: &mut [u8],
) {
    if repetitions == 11 {
        tree[*tree_size] = 0;
        extra_bits_data[*tree_size] = 0;
        *tree_size += 1;
        repetitions -= 1;
    }
    if repetitions < 3 {
        for _ in 0..repetitions {
            tree[*tree_size] = 0;
            extra_bits_data[*tree_size] = 0;
            *tree_size += 1;
        }
    } else {
        let start = *tree_size;
        repetitions -= 3;
        loop {
            tree[*tree_size] = 17;
            extra_bits_data[*tree_size] = (repetitions & 0x7) as u8;
            *tree_size += 1;
            repetitions >>= 3;
            if repetitions == 0 {
                break;
            }
            repetitions -= 1;
        }
        reverse(tree, start, *tree_size);
        reverse(extra_bits_data, start, *tree_size);
    }
}

/// Changes the population counts so that the code lengths come out with more runs.
pub fn optimize_huffman_counts_for_rle(
    mut length: usize,
    counts: &mut [u32],
    good_for_rle: &mut [u8],
) {
    let streak_limit = 1240usize;
    let mut nonzero_count = 0usize;
    for &count in &counts[..length] {
        if count != 0 {
            nonzero_count += 1;
        }
    }
    if nonzero_count < 16 {
        return;
    }
    while length != 0 && counts[length - 1] == 0 {
        length -= 1;
    }
    if length == 0 {
        return;
    }
    {
        let mut nonzeros = 0usize;
        let mut smallest_nonzero = 1u32 << 30;
        for &count in &counts[..length] {
            if count != 0 {
                nonzeros += 1;
                if smallest_nonzero > count {
                    smallest_nonzero = count;
                }
            }
        }
        if nonzeros < 5 {
            return;
        }
        if smallest_nonzero < 4 {
            let zeros = length - nonzeros;
            if zeros < 6 {
                for i in 1..length - 1 {
                    if counts[i - 1] != 0 && counts[i] == 0 && counts[i + 1] != 0 {
                        counts[i] = 1;
                    }
                }
            }
        }
        if nonzeros < 28 {
            return;
        }
    }
    for slot in &mut good_for_rle[..length] {
        *slot = 0;
    }
    {
        let mut symbol = counts[0];
        let mut step = 0usize;
        for i in 0..=length {
            if i == length || counts[i] != symbol {
                if (symbol == 0 && step >= 5) || (symbol != 0 && step >= 7) {
                    for k in 0..step {
                        good_for_rle[i - k - 1] = 1;
                    }
                }
                step = 1;
                if i != length {
                    symbol = counts[i];
                }
            } else {
                step += 1;
            }
        }
    }
    let mut stride = 0usize;
    let mut limit = 256 * (counts[0] as usize + counts[1] as usize + counts[2] as usize) / 3 + 420;
    let mut sum = 0usize;
    for i in 0..=length {
        if i == length
            || good_for_rle[i] != 0
            || (i != 0 && good_for_rle[i - 1] != 0)
            || (256usize.wrapping_mul(counts[i] as usize))
                .wrapping_sub(limit)
                .wrapping_add(streak_limit)
                >= 2 * streak_limit
        {
            if stride >= 4 || (stride >= 3 && sum == 0) {
                let mut count = (sum + stride / 2) / stride;
                if count == 0 {
                    count = 1;
                }
                if sum == 0 {
                    count = 0;
                }
                for k in 0..stride {
                    counts[i - k - 1] = count as u32;
                }
            }
            stride = 0;
            sum = 0;
            if i + 2 < length {
                limit = 256
                    * (counts[i] as usize + counts[i + 1] as usize + counts[i + 2] as usize)
                    / 3
                    + 420;
            } else if i < length {
                limit = 256 * counts[i] as usize;
            } else {
                limit = 0;
            }
        }
        stride += 1;
        if i != length {
            sum += counts[i] as usize;
            if stride >= 4 {
                limit = (256 * sum + stride / 2) / stride;
            }
            if stride == 4 {
                limit += 120;
            }
        }
    }
}

fn decide_over_rle_use(depth: &[u8], length: usize) -> (bool, bool) {
    let mut total_reps_zero = 0usize;
    let mut total_reps_non_zero = 0usize;
    let mut count_reps_zero = 1usize;
    let mut count_reps_non_zero = 1usize;
    let mut i = 0;
    while i < length {
        let value = depth[i];
        let mut reps = 1;
        let mut k = i + 1;
        while k < length && depth[k] == value {
            reps += 1;
            k += 1;
        }
        if reps >= 3 && value == 0 {
            total_reps_zero += reps;
            count_reps_zero += 1;
        }
        if reps >= 4 && value != 0 {
            total_reps_non_zero += reps;
            count_reps_non_zero += 1;
        }
        i += reps;
    }
    (
        total_reps_non_zero > count_reps_non_zero * 2,
        total_reps_zero > count_reps_zero * 2,
    )
}

/// Writes the code lengths `depth` in the stream's run-length representation.
pub fn write_huffman_tree(
    depth: &[u8],
    length: usize,
    tree_size: &mut usize,
    tree: &mut [u8],
    extra_bits_data: &mut [u8],
) {
    let mut previous_value = 8u8;
    let mut new_length = length;
    for i in 0..length {
        if depth[length - i - 1] == 0 {
            new_length -= 1;
        } else {
            break;
        }
    }
    let mut use_rle_for_non_zero = false;
    let mut use_rle_for_zero = false;
    if length > 50 {
        let (non_zero, zero) = decide_over_rle_use(depth, new_length);
        use_rle_for_non_zero = non_zero;
        use_rle_for_zero = zero;
    }
    let mut i = 0;
    while i < new_length {
        let value = depth[i];
        let mut reps = 1;
        if (value != 0 && use_rle_for_non_zero) || (value == 0 && use_rle_for_zero) {
            let mut k = i + 1;
            while k < new_length && depth[k] == value {
                reps += 1;
                k += 1;
            }
        }
        if value == 0 {
            write_huffman_tree_repetitions_zeros(reps, tree_size, tree, extra_bits_data);
        } else {
            write_huffman_tree_repetitions(
                previous_value,
                value,
                reps,
                tree_size,
                tree,
                extra_bits_data,
            );
            previous_value = value;
        }
        i += reps;
    }
}

fn reverse_bits(num_bits: usize, bits: u16) -> u16 {
    bits.reverse_bits() >> (16 - num_bits)
}

/// Turns code lengths into the codes (bit-reversed for writing).
pub fn convert_bit_depths_to_symbols(depth: &[u8], len: usize, bits: &mut [u16]) {
    let mut bl_count = [0u16; 16];
    let mut next_code = [0u16; 16];
    for &d in &depth[..len] {
        bl_count[d as usize] += 1;
    }
    bl_count[0] = 0;
    let mut code = 0i32;
    for i in 1..16 {
        code = (code + i32::from(bl_count[i - 1])) << 1;
        next_code[i] = code as u16;
    }
    for i in 0..len {
        if depth[i] != 0 {
            bits[i] = reverse_bits(depth[i] as usize, next_code[depth[i] as usize]);
            next_code[depth[i] as usize] += 1;
        }
    }
}
