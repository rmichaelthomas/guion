use guion_regex::*;
fn main(){
  let a: Vec<String> = std::env::args().collect();
  let h=std::fs::read_to_string(&a[2]).unwrap();
  let re=Regex::with_limit(&a[1], Flags{unicode:a.get(3).is_none(),..Default::default()}, 1<<28).unwrap();
  println!("{}", re.debug_plan());
  for _ in 0..3 {
  let t=std::time::Instant::now();
  let mut it=re.find_iter(&h, Iteration::Rust); let mut n=0; while let Some(_)=it.next_match().unwrap(){n+=1}
  println!("dfa {:?}", re.debug_dfa_states()); println!("{} {:?} size {} {:?}", n, t.elapsed(), re.compiled_size(), re.engine());
  }
}
