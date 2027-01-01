use rkyv::{Archive, Deserialize, Serialize, rancor::Error};
use std::collections::HashMap;

#[derive(Archive, Serialize, Deserialize, Debug)]
enum Kind {
    Leaf(u32),
    Node { children: Vec<u32>, name: String },
}

#[derive(Archive, Serialize, Deserialize, Debug)]
struct Doc {
    id: u64,
    tree: Kind,
    tags: HashMap<String, u8>,
    extra: Option<Box<[i16; 5]>>,
}

fn main() {
    let doc = Doc {
        id: 7,
        tree: Kind::Node { children: vec![1, 2, 3], name: "root".into() },
        tags: [("a".to_string(), 1)].into_iter().collect(),
        extra: Some(Box::new([1, -2, 3, -4, 5])),
    };
    let bytes = rkyv::to_bytes::<Error>(&doc).unwrap();
    println!("{:?}", bytes.as_slice());
    let archived = rkyv::access::<ArchivedDoc, Error>(&bytes).unwrap();
    println!("{} {:?}", archived.id, archived.tags.get("a"));
    println!("{:?}", rkyv::deserialize::<Doc, Error>(archived).unwrap());
    println!("{}", rkyv::access::<ArchivedDoc, Error>(&bytes[..8]).is_err());
}
