use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug)]
enum Message<'a> {
    Ping,
    Data { id: u32, name: &'a str, values: heapless::Vec<i16, 4> },
}

fn main() {
    let values = heapless::Vec::from_slice(&[-1, 300, 5]).unwrap();
    for m in [Message::Ping, Message::Data { id: 70_000, name: "abc", values }] {
        let mut buffer = [0u8; 64];
        let bytes = postcard::to_slice(&m, &mut buffer).unwrap();
        println!("{bytes:?}");
        println!("{:?}", postcard::from_bytes::<Message>(bytes).unwrap());
    }
    println!("{:?}", postcard::from_bytes::<Message>(&[9]).map_err(|e| e.to_string()));
}
