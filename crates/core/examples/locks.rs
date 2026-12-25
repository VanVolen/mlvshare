//! Checks that a background thread sees Caps Lock and Num Lock change, and
//! that matching them settles. Leaves both as they were.
use mlvshare_core::input::{locks, Injector};
use std::{sync::mpsc, thread, time::Duration};

fn main() {
    let before = locks();
    let (ask, asked) = mpsc::channel::<()>();
    let (tell, told) = mpsc::channel();
    // Reads early and then again later, like a session's thread.
    thread::spawn(move || while asked.recv().is_ok() { tell.send(locks()).unwrap() });
    let read = || {
        thread::sleep(Duration::from_millis(40));
        ask.send(()).unwrap();
        told.recv().unwrap()
    };
    let mut ok = read() == before;
    let mut i = Injector::default();
    for want in [before ^ 1, before ^ 3, before ^ 2, before] {
        i.match_locks(0x1E, false, want); // a letter: Caps Lock
        i.match_locks(0x4C, false, want); // keypad 5: Num Lock
        let seen = read();
        println!("want {want:02b}, background thread sees {seen:02b}");
        ok &= seen == want;
    }
    println!("{}", if ok { "ok" } else { "FAILED" });
}
