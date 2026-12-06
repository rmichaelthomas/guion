fn main(){
  let a: Vec<String> = std::env::args().collect();
  let h=std::fs::read_to_string(&a[2]).unwrap();
  let re=regex::Regex::new(&a[1]).unwrap();
  for _ in 0..3 { let t=std::time::Instant::now(); let n=re.find_iter(&h).count(); println!("{} {:?}", n, t.elapsed()); }
}
