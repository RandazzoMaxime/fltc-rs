use logos::Logos;

#[derive(Logos, Debug)]
#[logos(skip r"[ \t\n]+")]
enum Token {
    #[token("let")]
    Let,
    #[regex("[a-zA-Z_][a-zA-Z0-9_]*", |l| l.slice().to_owned())]
    Name(String),
    #[regex("[0-9]+", |l| l.slice().parse().ok())]
    Number(u64),
    #[token("=")]
    Assign,
    #[token("+")]
    Plus,
}

fn main() {
    for t in Token::lexer("let x = 12 + lettre + 99999999999999999999 ?") {
        println!("{t:?}");
    }
}
