use regex_syntax::hir::literal::{Extractor, ExtractKind};
fn main(){
  let a: Vec<String> = std::env::args().collect();
  let hir=regex_syntax::parse(&a[1]).unwrap();
  let mut e=Extractor::new(); e.kind(ExtractKind::Prefix);
  println!("prefix {:?}", e.extract(&hir));
  let mut e=Extractor::new(); e.kind(ExtractKind::Suffix);
  println!("suffix {:?}", e.extract(&hir));
}
