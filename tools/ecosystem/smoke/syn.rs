fn main() {
    let file = syn::parse_file("struct A<T: Clone> { x: T, y: u8 } fn f(a: u32) -> u32 { a + 1 } enum E { P, Q(i8) }").unwrap();
    for item in file.items {
        match item {
            syn::Item::Struct(s) => println!("struct {} {}", s.ident, s.fields.len()),
            syn::Item::Fn(f) => println!("fn {} {}", f.sig.ident, f.block.stmts.len()),
            syn::Item::Enum(e) => println!("enum {} {}", e.ident, e.variants.len()),
            _ => println!("other"),
        }
    }
    println!("{}", syn::parse_str::<syn::Expr>("1 +").unwrap_err());
}
