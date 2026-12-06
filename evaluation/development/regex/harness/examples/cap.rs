use guion_regex::*;
fn main(){
  let a: Vec<String> = std::env::args().collect();
  let h=std::fs::read_to_string(&a[2]).unwrap();
  let n: usize = a.get(3).map_or(3, |s| s.parse().unwrap());
  let re=Regex::with_limit(&a[1], Flags{unicode: a.get(4).map_or(true, |s| s != "ascii"), ..Default::default()}, 1<<28).unwrap();
  let t=std::time::Instant::now(); let mut c=0;
  for _ in 0..n { let mut it=re.captures_iter(&h, Iteration::Rust); c=0; while let Some(m)=it.next_match().unwrap(){ c+=m.len() } }
  println!("guion {} {:?}/iter", c, t.elapsed()/(n as u32));
}
