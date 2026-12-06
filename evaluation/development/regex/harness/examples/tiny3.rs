use guion_regex::*;
fn main(){
  let a: Vec<String> = std::env::args().collect();
  let re=Regex::with_limit(&a[1], Flags{unicode:true,..Default::default()}, 1<<28).unwrap();
  let h=a[2].clone();
  let want: u64 = a[3].parse().unwrap();
  let mut total=0u64;
  for _ in 0..200_000_000u64 { let mut it=re.find_iter(&h, Iteration::Rust); let mut n=0; while let Ok(Some(_))=it.next_match(){n+=1} total+=n; assert_eq!(n,want); }
  println!("{total}");
}
