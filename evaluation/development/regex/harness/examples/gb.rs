use guion_regex::*;
fn main(){
  let a: Vec<String> = std::env::args().collect();
  let pat=std::fs::read_to_string(&a[1]).unwrap();
  let h=std::fs::read_to_string(&a[2]).unwrap();
  let ours=Regex::with_limit(pat.trim_end_matches('\n'), Flags::default(), 1<<30).unwrap();
  let theirs=regex::Regex::new(pat.trim_end_matches('\n')).unwrap();
  let chars: Vec<char>=h.chars().collect();
  let block=512;
  for (bi,chunk) in chars.chunks(block).enumerate() {
    let s: String=chunk.iter().collect();
    let mut it=ours.find_iter(&s, Iteration::Rust); let mut n=0; while it.next_match().unwrap().is_some(){n+=1}
    let m=theirs.find_iter(&s).count();
    if n!=m { println!("block {} (U+{:04X}..) guion {} regex {}", bi, chunk[0] as u32, n, m); }
  }
}
