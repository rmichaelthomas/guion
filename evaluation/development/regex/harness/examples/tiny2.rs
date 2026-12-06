use guion_regex::*;
fn count(re:&Regex,h:&str)->u64{ let mut it=re.find_iter(h, Iteration::Rust); let mut n=0; while let Ok(Some(_))=it.next_match(){n+=1} n }
fn main(){
  let a: Vec<String> = std::env::args().collect();
  let re=Regex::with_limit(&a[1], Flags{unicode:true,..Default::default()}, 1<<28).unwrap();
  let h=a[2].clone();
  for iters in [20000u64, 200000, 2000000] {
  let mut best=u128::MAX;
  for _ in 0..9 { let t=std::time::Instant::now(); for _ in 0..iters { let r=count(&re,&h); assert_eq!(r,1);} best=best.min(t.elapsed().as_nanos()/iters as u128); }
  println!("iters {iters}: {best} ns");
  }
}
