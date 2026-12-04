use super::filters::BcjKind;
use super::legacy::{raw_decode, RawFilter};
use super::model::Props;
use super::*;

fn sample(n: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut out = Vec::with_capacity(n);
    while out.len() < n {
        match next() % 4 {
            0 => {
                // random bytes
                for _ in 0..(next() % 3000) {
                    out.push(next() as u8);
                }
            }
            1 => {
                // text-like
                for _ in 0..(next() % 2000) {
                    out.push(
                        b"the quick brown fox jumps over a lazy dog, 0123456789\n"
                            [(next() % 54) as usize],
                    );
                }
            }
            2 => {
                // a repeat of earlier data
                if out.len() > 10 {
                    let from = (next() as usize) % out.len();
                    let len = ((next() % 600) as usize).min(out.len() - from);
                    for i in 0..len {
                        out.push(out[from + i]);
                    }
                }
            }
            _ => {
                let b = next() as u8;
                for _ in 0..(next() % 5000) {
                    out.push(b);
                }
            }
        }
    }
    out.truncate(n);
    out
}

fn xz(data: &[u8], preset: u32, extreme: bool) -> Vec<u8> {
    let o = LzmaOpts::from_preset(preset, extreme).unwrap();
    xz_compress(data, &[FilterSpec::Lzma2(o)], CheckKind::Crc64).unwrap()
}

#[test]
fn xz_round_trips_at_every_preset() {
    let data = sample(300_000, 7);
    for preset in 0..=9 {
        for extreme in [false, true] {
            let packed = xz(&data, preset, extreme);
            let back = xz_decompress(&packed, u64::MAX, u64::MAX).unwrap();
            assert!(back == data, "preset {preset} extreme {extreme}");
        }
    }
}

#[test]
fn xz_round_trips_small_and_empty_inputs() {
    for n in [0usize, 1, 2, 3, 4, 5, 17, 100, 4096, 70_000] {
        let data = sample(n, n as u64 + 3);
        for preset in [0, 3, 6, 9] {
            let packed = xz(&data, preset, false);
            assert_eq!(
                xz_decompress(&packed, u64::MAX, u64::MAX).unwrap(),
                data,
                "n {n} preset {preset}"
            );
        }
    }
}

#[test]
fn every_check_round_trips() {
    let data = sample(50_000, 11);
    let o = LzmaOpts::from_preset(6, false).unwrap();
    for check in [
        CheckKind::None,
        CheckKind::Crc32,
        CheckKind::Crc64,
        CheckKind::Sha256,
    ] {
        let packed = xz_compress(&data, &[FilterSpec::Lzma2(o)], check).unwrap();
        assert_eq!(xz_decompress(&packed, u64::MAX, u64::MAX).unwrap(), data);
    }
}

#[test]
fn filters_round_trip() {
    let data = sample(120_000, 5);
    let o = LzmaOpts::from_preset(4, false).unwrap();
    let kinds = [
        BcjKind::X86,
        BcjKind::PowerPc,
        BcjKind::Ia64,
        BcjKind::Arm,
        BcjKind::ArmThumb,
        BcjKind::Sparc,
        BcjKind::Arm64,
        BcjKind::RiscV,
    ];
    for kind in kinds {
        for start in [0, kind.alignment() * 4] {
            let chain = [FilterSpec::Bcj { kind, start }, FilterSpec::Lzma2(o)];
            let packed = xz_compress(&data, &chain, CheckKind::Crc32).unwrap();
            assert_eq!(
                xz_decompress(&packed, u64::MAX, u64::MAX).unwrap(),
                data,
                "{kind:?}"
            );
        }
    }
    for distance in [1, 2, 4, 256] {
        let chain = [FilterSpec::Delta { distance }, FilterSpec::Lzma2(o)];
        let packed = xz_compress(&data, &chain, CheckKind::Crc32).unwrap();
        assert_eq!(xz_decompress(&packed, u64::MAX, u64::MAX).unwrap(), data);
    }
    let chain = [
        FilterSpec::Delta { distance: 4 },
        FilterSpec::Bcj {
            kind: BcjKind::X86,
            start: 0,
        },
        FilterSpec::Lzma2(o),
    ];
    let packed = xz_compress(&data, &chain, CheckKind::Crc32).unwrap();
    assert_eq!(xz_decompress(&packed, u64::MAX, u64::MAX).unwrap(), data);
}

#[test]
fn alone_and_raw_round_trip() {
    let data = sample(200_000, 9);
    for preset in [0, 2, 5, 9] {
        let o = LzmaOpts::from_preset(preset, false).unwrap();
        let packed = alone_compress(&data, &o).unwrap();
        assert_eq!(
            lzma_alone_decompress(&packed, u64::MAX, u64::MAX).unwrap(),
            data
        );
        let raw = raw_compress(&data, &[FilterSpec::Lzma2(o)]).unwrap();
        let dict_size = cap(o.dict_size, data.len());
        let mut back = Vec::new();
        raw_decode(
            &raw,
            &[RawFilter::Lzma2 { dict_size }],
            u64::MAX,
            u64::MAX,
            &mut |b| {
                back.extend_from_slice(b);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(back, data);
        let raw1 = raw_compress(&data, &[FilterSpec::Lzma1(o)]).unwrap();
        let mut back = Vec::new();
        raw_decode(
            &raw1,
            &[RawFilter::Lzma1 {
                props: Props {
                    lc: o.lc,
                    lp: o.lp,
                    pb: o.pb,
                },
                dict_size,
            }],
            u64::MAX,
            u64::MAX,
            &mut |b| {
                back.extend_from_slice(b);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(back, data);
    }
}

fn cap(dict: u32, len: usize) -> u32 {
    (len as u64).max(4096).min(u64::from(dict)) as u32
}

#[test]
fn odd_lc_lp_pb_round_trip() {
    let data = sample(80_000, 13);
    for (lc, lp, pb) in [(0, 0, 0), (4, 0, 4), (0, 4, 0), (1, 3, 2), (2, 2, 1)] {
        let mut o = LzmaOpts::from_preset(5, false).unwrap();
        o.lc = lc;
        o.lp = lp;
        o.pb = pb;
        let packed = xz_compress(&data, &[FilterSpec::Lzma2(o)], CheckKind::Crc64).unwrap();
        assert_eq!(
            xz_decompress(&packed, u64::MAX, u64::MAX).unwrap(),
            data,
            "{lc} {lp} {pb}"
        );
    }
}

#[test]
fn every_match_finder_round_trips() {
    let data = sample(150_000, 21);
    for mf in [
        MfKind::Hc3,
        MfKind::Hc4,
        MfKind::Bt2,
        MfKind::Bt3,
        MfKind::Bt4,
    ] {
        for fast in [true, false] {
            let mut o = LzmaOpts::from_preset(6, false).unwrap();
            o.mf = mf;
            o.fast = fast;
            let packed = xz_compress(&data, &[FilterSpec::Lzma2(o)], CheckKind::Crc64).unwrap();
            assert_eq!(
                xz_decompress(&packed, u64::MAX, u64::MAX).unwrap(),
                data,
                "{mf:?} {fast}"
            );
        }
    }
}

#[test]
fn concatenated_streams_and_padding() {
    let a = sample(10_000, 1);
    let b = sample(20_000, 2);
    let mut joined = xz(&a, 3, false);
    joined.extend_from_slice(&[0, 0, 0, 0]);
    joined.extend_from_slice(&xz(&b, 6, false));
    let mut expect = a.clone();
    expect.extend_from_slice(&b);
    assert_eq!(xz_decompress(&joined, u64::MAX, u64::MAX).unwrap(), expect);
}

#[test]
fn limits_and_truncation_are_typed_errors() {
    let data = sample(100_000, 4);
    let packed = xz(&data, 6, false);
    assert!(xz_decompress(&packed, 1000, u64::MAX).is_err());
    assert!(xz_decompress(&packed, u64::MAX, 1000).is_err());
    for cut in [0, 1, 11, 12, 20, packed.len() / 2, packed.len() - 1] {
        assert!(
            xz_decompress(&packed[..cut], u64::MAX, u64::MAX).is_err(),
            "cut {cut}"
        );
    }
}

#[test]
fn window_slides_over_large_input() {
    // More input than the window holds with a small dictionary.
    let data = sample(3_000_000, 17);
    let mut o = LzmaOpts::from_preset(4, false).unwrap();
    o.dict_size = 1 << 16;
    let w = XzWriterProbe::run(&data, o);
    assert_eq!(xz_decompress(&w, u64::MAX, u64::MAX).unwrap(), data);
}

struct XzWriterProbe;
impl XzWriterProbe {
    fn run(data: &[u8], o: LzmaOpts) -> Vec<u8> {
        // Unknown length keeps the full window, which slides.
        let mut w = xzenc::XzWriter::new(&[FilterSpec::Lzma2(o)], CheckKind::Crc64, None).unwrap();
        let mut out = Vec::new();
        for piece in data.chunks(100_000) {
            w.write(piece);
            out.extend_from_slice(&w.take());
        }
        w.finish();
        w.trailer();
        out.extend_from_slice(&w.take());
        out
    }
}

/// A reader that hands out at most `step` bytes per call, so the streaming decoders refill their
/// input buffers many times.
struct Trickle<'a> {
    data: &'a [u8],
    step: usize,
}

impl std::io::Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.step.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

#[test]
fn alone_raw_and_zip_lzma_stream_from_a_reader() {
    let data = sample(900_000, 4);
    let mut random = Vec::new();
    let mut x = 0x1234_5678_9abc_def0u64;
    for _ in 0..400_000 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        random.push(x as u8);
    }
    for input in [&data, &random] {
        let o = LzmaOpts::from_preset(3, false).unwrap();
        let alone = alone_compress(input, &o).unwrap();
        for step in [1usize, 7, 4096, 1 << 20] {
            let mut back = Vec::new();
            let (result, io) = lzma_alone_decompress_stream(
                Trickle { data: &alone, step },
                u64::MAX,
                u64::MAX,
                &mut |b| {
                    back.extend_from_slice(b);
                    Ok(())
                },
            );
            assert!(io.is_none());
            assert_eq!(result.unwrap(), input.len() as u64, "step {step}");
            assert_eq!(&back, input);
        }
        // A cut stream is truncated, and bytes after the end are trailing data, however the
        // reader hands them out.
        let cut = &alone[..alone.len() - 3];
        let (result, _) = lzma_alone_decompress_stream(
            Trickle { data: cut, step: 5 },
            u64::MAX,
            u64::MAX,
            &mut |_| Ok(()),
        );
        // Reading past the end gives zeros, which may decode to an invalid symbol first.
        let code = result.unwrap_err().code;
        assert!(
            code == "E_COMPRESS_TRUNCATED" || code == "E_COMPRESS_CORRUPT",
            "{code}"
        );
        let mut long = alone.clone();
        long.extend_from_slice(&[1, 2, 3]);
        let (result, _) = lzma_alone_decompress_stream(
            Trickle {
                data: &long,
                step: 5,
            },
            u64::MAX,
            u64::MAX,
            &mut |_| Ok(()),
        );
        assert_eq!(result.unwrap_err().code, "E_COMPRESS_TRAILING_DATA");
        for filters in [
            "lzma1:preset=2",
            "delta:dist=3,lzma1:preset=2",
            "x86,lzma2:preset=2",
        ] {
            let raw = raw_compress_filters(input, filters).unwrap();
            for step in [1usize, 5000] {
                let mut back = Vec::new();
                let (result, _) = raw_decompress_stream(
                    Trickle { data: &raw, step },
                    filters,
                    u64::MAX,
                    u64::MAX,
                    &mut |b| {
                        back.extend_from_slice(b);
                        Ok(())
                    },
                );
                result.unwrap();
                assert_eq!(&back, input, "{filters} step {step}");
            }
            // The streaming encoder gives the bytes the in-memory one does.
            let mut streamed = Vec::new();
            raw_compress_stream(&input[..], input.len() as u64, filters, &mut streamed)
                .unwrap()
                .unwrap();
            assert_eq!(streamed, raw, "{filters}");
        }
        let mut streamed = Vec::new();
        alone_compress_stream(&input[..], input.len() as u64, 3, false, &mut streamed).unwrap();
        assert_eq!(streamed, alone);
    }
}
