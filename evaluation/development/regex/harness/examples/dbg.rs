use guion_regex::*;
fn main(){
  let a: Vec<String> = std::env::args().collect();
  let re=Regex::new(&a[1], Flags::default()).unwrap();
  let mut it=re.captures_iter(&a[2], Iteration::Rust); let mut v=vec![];
  while let Some(m)=it.next_match().unwrap(){v.push(m)}
  println!("{:?}", v.len());
  let t=regex::Regex::new(&a[1]).unwrap();
  println!("{:?}", t.find_iter(&a[2]).map(|m|(m.start(),m.end())).collect::<Vec<_>>());
}
