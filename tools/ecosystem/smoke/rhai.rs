fn main() {
    let mut engine = rhai::Engine::new();
    engine.register_fn("triple", |x: i64| x * 3);
    let script = r#"
        fn fib(n) { if n < 2 { n } else { fib(n - 1) + fib(n - 2) } }
        let m = #{ a: fib(18), b: [] };
        for i in 0..10 { m.b.push(triple(i)); }
        `${m.a} ${m.b}`
    "#;
    println!("{}", engine.eval::<String>(script).unwrap());
    println!("{}", engine.eval::<i64>("let x = ").unwrap_err());
}
