use anyhow::{Context, Result, ensure};

fn parse(s: &str) -> Result<u32> {
    let n: u32 = s.parse().with_context(|| format!("not a number: {s}"))?;
    ensure!(n < 100, "too large: {n}");
    Ok(n)
}

fn main() {
    for s in ["12", "abc", "1000"] {
        match parse(s) {
            Ok(n) => println!("{n}"),
            Err(e) => println!("{e:#}"),
        }
    }
}
