use bytes::{Buf, BufMut, BytesMut};

fn main() {
    let mut b = BytesMut::with_capacity(8);
    b.put_u32(0xcafebabe);
    b.put_slice(b"welcome");
    b.put_f64_le(2.5);
    let mut all = b.freeze();
    let tail = all.split_off(11);
    println!("{:x} {:?}", all.get_u32(), all);
    let mut tail = tail;
    println!("{}", tail.get_f64_le());
}
