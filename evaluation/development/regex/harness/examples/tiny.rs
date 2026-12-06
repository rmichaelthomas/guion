use guion_regex::*;
fn main(){
  let a: Vec<String> = std::env::args().collect();
  let h=a[2].replace("\\n","\n");
  let h = if let Some(rest)=h.strip_prefix("x*") { let (n,tail)=rest.split_once(',').unwrap(); format!("{}{}", "x".repeat(n.parse().unwrap()), tail) } else { h };
  let n: usize = a.get(3).map_or(5_000_000, |s| s.parse().unwrap());
  let uni = a.get(4).is_none();
  let re=Regex::with_limit(&a[1], Flags{unicode:uni,..Default::default()}, 1<<28).unwrap();
  let t=std::time::Instant::now();
  let mut total=0u64;
  for _ in 0..n { let mut it=re.find_iter(std::hint::black_box(&h), Iteration::Rust); while let Some(_)=it.next_match().unwrap(){total+=1} }
  println!("{} {:?}/iter  [{}]", total, t.elapsed()/(n as u32), re.debug_plan());
}
