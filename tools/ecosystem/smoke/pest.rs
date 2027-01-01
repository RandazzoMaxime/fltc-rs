use pest::Parser;
use pest::iterators::Pair;

#[derive(pest_derive::Parser)]
#[grammar_inline = r#"
WHITESPACE = _{ " " }
num = @{ ASCII_DIGIT+ }
list = { "[" ~ (value ~ ("," ~ value)*)? ~ "]" }
value = { num | list }
main = { SOI ~ value ~ EOI }
"#]
struct Lists;

fn depth(p: Pair<Rule>) -> usize {
    let rule = p.as_rule();
    p.into_inner().map(depth).max().unwrap_or(0) + usize::from(rule == Rule::list)
}

fn main() {
    for s in ["[1, [2, [3, 4]], []]", "7", "[1,"] {
        match Lists::parse(Rule::main, s) {
            Ok(mut p) => println!("{}", depth(p.next().unwrap())),
            Err(e) => println!("{e}"),
        }
    }
}
