use serde::de::IntoDeserializer;
use serde::de::value::{Error, MapDeserializer, SeqDeserializer};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
struct Config {
    name: String,
    #[serde(default)]
    count: u32,
}

#[derive(Debug, Deserialize)]
enum Mode {
    Fast,
    Slow,
}

fn main() {
    let map = MapDeserializer::<_, Error>::new([("name", "x")].into_iter());
    println!("{:?}", Config::deserialize(map));
    let seq = SeqDeserializer::<_, Error>::new(1..5u32);
    println!("{:?}", Vec::<u64>::deserialize(seq));
    for s in ["Fast", "Slow", "Other"] {
        let d: serde::de::value::StrDeserializer<Error> = s.into_deserializer();
        println!("{:?}", Mode::deserialize(d).map_err(|e| e.to_string()));
    }
}
