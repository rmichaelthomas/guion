use guion_regex::*;
fn main(){
  let a: Vec<String> = std::env::args().collect();
  let mut h="the quick brown fox jumps over the lazy dog, mail bob@example.com on 2026-12-05;\n".to_string();
  for _ in 0..16 { h = format!("{h}{h}"); }
  let n: usize = a.get(2).map_or(5, |s| s.parse().unwrap());
  let re=Regex::with_limit(&a[1], Flags::default(), 1<<28).unwrap();
  let t=std::time::Instant::now(); let mut total=0;
  for _ in 0..n { let mut it=re.captures_iter(&h, Iteration::Rust); while let Some(c)=it.next_match().unwrap(){ total+=c.get(1).unwrap().0 & 1 } }
  println!("guion {} {:?}/iter {}", total, t.elapsed()/(n as u32), re.debug_plan());
  if a.get(3).is_some() { return; }
  let rx=regex::Regex::new(&a[1]).unwrap();
  let t=std::time::Instant::now(); let mut total=0;
  for _ in 0..n { for c in rx.captures_iter(&h) { total+=c.get(1).unwrap().start() & 1 } }
  println!("regex {} {:?}/iter", total, t.elapsed()/(n as u32));
}
