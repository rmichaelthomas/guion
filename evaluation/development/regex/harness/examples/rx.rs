fn main(){
  let a: Vec<String> = std::env::args().collect();
  let h=std::fs::read_to_string(&a[2]).unwrap();
  let re=regex::Regex::new(&a[1]).unwrap();
  let t=std::time::Instant::now(); let c=re.find_iter(&h).count();
  println!("regex {} {:?} for {} bytes", c, t.elapsed(), h.len());
}
