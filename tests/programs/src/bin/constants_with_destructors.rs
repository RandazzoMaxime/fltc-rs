struct Key(isize, #[allow(dead_code)] Option<String>);
impl Drop for Key { fn drop(&mut self) { println!("drop {}", self.0); } }
const C: &Key = &Key(7, None);
const L: &[Key] = &[Key(1, None), Key(2, None)];
static S: &Key = &Key(9, None);
fn main() { println!("{} {} {} {}", C.0, L.len(), L[1].0, S.0); let t = &Key(3, None); println!("{}", t.0); { let _u = &Key(4, None); } println!("fin"); }
