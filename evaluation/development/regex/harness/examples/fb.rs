fn main(){
  let mut h=vec![b'x';50]; h.push(b'y');
  let n=100_000_000u64; let t=std::time::Instant::now(); let mut s=0usize;
  for i in 0..n { s+=guion_bytes_search::find_byte(std::hint::black_box(b'y'), std::hint::black_box(&h[(i&1) as usize..])).unwrap(); }
  println!("{} {:?}/call", s, t.elapsed()/(n as u32));
  let t=std::time::Instant::now(); let mut s=0usize;
  for i in 0..n { s+=std::hint::black_box(&h[(i&1) as usize..]).iter().position(|&b| b==b'y').unwrap(); }
  println!("{} scalar {:?}/call", s, t.elapsed()/(n as u32));
}
