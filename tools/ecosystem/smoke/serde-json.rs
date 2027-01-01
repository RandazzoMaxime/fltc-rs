use serde_json::{Value, json};

fn main() {
    let text = r#"{"a":[1,2.5,-3e10,null,true],"b":{"c":"é\u0041\n"}}"#;
    let v: Value = serde_json::from_str(text).unwrap();
    println!("{v}");
    println!("{}", serde_json::to_string_pretty(&json!({"x": v["a"], "n": v["b"]["c"]})).unwrap());
    println!("{}", serde_json::from_str::<Value>("[1,").unwrap_err());
}
