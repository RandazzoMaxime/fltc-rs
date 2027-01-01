fn main() {
    let source = "import os\n\nclass A(B):\n    async def f(self, *a, x: int = 1, **k) -> None:\n        match x:\n            case [1, *r]:\n                return f'{r!r:>4}'\n";
    let parsed = ruff_python_parser::parse_module(source).unwrap();
    println!("{:#?}", parsed.syntax());
    for bad in ["def f(:", "x = = 1", "'open"] {
        match ruff_python_parser::parse_module(bad) {
            Ok(_) => println!("ok"),
            Err(e) => println!("{e}"),
        }
    }
}
