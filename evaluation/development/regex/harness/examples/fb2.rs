#[inline(never)]
fn swar(needle: u8, hay: &[u8]) -> Option<usize> {
    let rep = u64::from(needle) * 0x0101_0101_0101_0101;
    let (words, tail) = hay.as_chunks::<8>();
    for (i, w) in words.iter().enumerate() {
        let x = u64::from_le_bytes(*w) ^ rep;
        let z = x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080;
        if z != 0 { return Some(i * 8 + (z.trailing_zeros() / 8) as usize); }
    }
    tail.iter().position(|&b| b == needle).map(|o| words.len() * 8 + o)
}
#[inline(never)]
fn chunk16(needle: u8, hay: &[u8]) -> Option<usize> {
    let (pieces, tail) = hay.as_chunks::<16>();
    for (i, p) in pieces.iter().enumerate() {
        let mut any = 0u8;
        for &b in p { any |= u8::from(b == needle); }
        if any != 0 { return p.iter().position(|&b| b == needle).map(|o| i * 16 + o); }
    }
    tail.iter().position(|&b| b == needle).map(|o| pieces.len() * 16 + o)
}
#[inline(never)]
fn chunk32(needle: u8, hay: &[u8]) -> Option<usize> {
    let (pieces, tail) = hay.as_chunks::<32>();
    for (i, p) in pieces.iter().enumerate() {
        let mut any = 0u8;
        for &b in p { any |= u8::from(b == needle); }
        if any != 0 { return p.iter().position(|&b| b == needle).map(|o| i * 32 + o); }
    }
    tail.iter().position(|&b| b == needle).map(|o| pieces.len() * 32 + o)
}
fn main(){
  let mut h=vec![b'x';50]; h.push(b'y');
  let n=100_000_000u64;
  for (name,f) in [("swar",swar as fn(u8,&[u8])->Option<usize>),("chunk16",chunk16),("chunk32",chunk32)] {
    let t=std::time::Instant::now(); let mut s=0usize;
    for i in 0..n { s+=f(std::hint::black_box(b'y'), std::hint::black_box(&h[(i&1) as usize..])).unwrap(); }
    println!("{name} {} {:?}/call", s, t.elapsed()/(n as u32));
  }
}
