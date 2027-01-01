use winnow::ascii::{digit1, space0};
use winnow::combinator::{alt, delimited, repeat};
use winnow::prelude::*;

fn factor(i: &mut &str) -> ModalResult<i64> {
    delimited(space0, alt((digit1.parse_to::<i64>(), delimited('(', expr, ')'))), space0).parse_next(i)
}

fn term(i: &mut &str) -> ModalResult<i64> {
    let first = factor(i)?;
    repeat(0.., ('*', factor)).fold(move || first, |a, (_, b)| a * b).parse_next(i)
}

fn expr(i: &mut &str) -> ModalResult<i64> {
    let first = term(i)?;
    repeat(0.., (alt(('+', '-')), term))
        .fold(move || first, |a, (op, b)| if op == '+' { a + b } else { a - b })
        .parse_next(i)
}

fn main() {
    for s in ["1 + 2 * 3", "(4 - 1) * (5 + 2) - 3", "1 +"] {
        println!("{:?}", expr.parse(s).ok());
    }
}
