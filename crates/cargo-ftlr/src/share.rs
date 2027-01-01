//! Work that copies of this process do side by side. Each has all that was loaded, at no cost until it changes
//! it, and what they find out on the way is not shared: only good for work that gives little back.

use std::io::{Read, Write};

unsafe extern "C" {
    fn fork() -> i32;
    fn _exit(code: i32) -> !;
}

/// What `work` gives for each number below `count`, or `None` where the copy that did it broke down.
///
/// # Safety
/// This process may have no other threads that hold locks.
pub unsafe fn split(count: usize, copies: usize, mut work: impl FnMut(usize) -> String) -> Vec<Option<String>> {
    // As many as a pipe takes in without a reader.
    const MOST: usize = 65536 / 4;
    assert!(count <= MOST, "too many parts");
    let mut out: Vec<Option<String>> = vec![None; count];
    let Ok((mut todo, mut list)) = std::io::pipe() else {
        return (0..count).map(|k| Some(work(k))).collect();
    };
    let numbers: Vec<u8> = (0..count as u32).flat_map(u32::to_le_bytes).collect();
    list.write_all(&numbers).expect("a pipe has room");
    drop(list);
    let mut results = vec![];
    for _ in 0..copies {
        let Ok((from, mut to)) = std::io::pipe() else { break };
        // SAFETY: as the caller says, nothing is in the middle of something.
        match unsafe { fork() } {
            0 => {
                let mut number = [0; 4];
                while todo.read_exact(&mut number).is_ok() {
                    let text = work(u32::from_le_bytes(number) as usize);
                    let head = [number, (text.len() as u32).to_le_bytes()].concat();
                    if to.write_all(&head).and_then(|()| to.write_all(text.as_bytes())).is_err() {
                        break;
                    }
                }
                // SAFETY: ends this copy without anything that the first one still has to do.
                unsafe { _exit(0) }
            }
            // Not even one more process: what the others leave is done here.
            -1 => break,
            _ => results.push(from),
        }
    }
    if results.is_empty() {
        return (0..count).map(|k| Some(work(k))).collect();
    }
    for mut from in results {
        let mut all = vec![];
        let _ = from.read_to_end(&mut all);
        let mut rest = &all[..];
        while let Some((head, more)) = rest.split_at_checked(8) {
            let word = |at: usize| u32::from_le_bytes(head[at..at + 4].try_into().expect("four bytes")) as usize;
            let Some((text, more)) = more.split_at_checked(word(4)) else { break };
            out[word(0)] = String::from_utf8(text.to_vec()).ok();
            rest = more;
        }
    }
    out
}
