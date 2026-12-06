use guion_regex::*;
fn main(){
  let a: Vec<String> = std::env::args().collect();
  let h=std::fs::read_to_string(&a[2]).unwrap();
  let n: usize = a.get(3).map_or(200, |s| s.parse().unwrap());
  let re=Regex::with_limit(&a[1], Flags::default(), 1<<28).unwrap();
  let t=std::time::Instant::now();
  let mut total=0;
  for _ in 0..n { let mut it=re.find_iter(&h, Iteration::Rust); while let Some(_)=it.next_match().unwrap(){total+=1} }
  println!("{} {:?}/iter", total, t.elapsed()/(n as u32));
}
