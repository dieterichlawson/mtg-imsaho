//! Written into a copy of the engine by `mtg-mutate`: which change of the
//! code is on. `MTG_MUTANT=ID` turns that one on; with none on, the engine
//! is the engine, and `MTG_MUTANT_TRACE=FILE` has the places a change could
//! be made written there as they are reached, each once.

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::OnceLock;

const UNREAD: u32 = u32::MAX;
static ON: AtomicU32 = AtomicU32::new(UNREAD);
static SEEN: [AtomicBool; PLACES] = [const { AtomicBool::new(false) }; PLACES];
static TRACE: OnceLock<Option<std::fs::File>> = OnceLock::new();

#[must_use]
pub fn is(id: u32) -> bool {
    match ON.load(Relaxed) {
        0 => {
            if !SEEN[id as usize].swap(true, Relaxed) {
                trace(id);
            }
            false
        }
        UNREAD => {
            let on = std::env::var("MTG_MUTANT").ok().map_or(0, |v| v.parse().expect("a number"));
            ON.store(on, Relaxed);
            is(id)
        }
        on => on == id,
    }
}

#[cold]
fn trace(id: u32) {
    let file = TRACE.get_or_init(|| std::env::var("MTG_MUTANT_TRACE").ok()
        .map(|path| std::fs::OpenOptions::new().create(true).append(true).open(path).expect("the trace")));
    if let Some(mut file) = file.as_ref() {
        file.write_all(format!("{id}\n").as_bytes()).expect("the trace");
    }
}

/// `<` is `<=`, and so on: the boundary moved.
pub fn lt<T: PartialOrd + ?Sized>(id: u32, a: &T, b: &T) -> bool { if is(id) { a <= b } else { a < b } }
pub fn le<T: PartialOrd + ?Sized>(id: u32, a: &T, b: &T) -> bool { if is(id) { a < b } else { a <= b } }
pub fn gt<T: PartialOrd + ?Sized>(id: u32, a: &T, b: &T) -> bool { if is(id) { a >= b } else { a > b } }
pub fn ge<T: PartialOrd + ?Sized>(id: u32, a: &T, b: &T) -> bool { if is(id) { a > b } else { a >= b } }

pub fn add<T: std::ops::Add<Output = T> + std::ops::Sub<Output = T>>(id: u32, a: T, b: T) -> T { if is(id) { a - b } else { a + b } }
pub fn sub<T: std::ops::Add<Output = T> + std::ops::Sub<Output = T>>(id: u32, a: T, b: T) -> T { if is(id) { a + b } else { a - b } }
pub fn mul<T: std::ops::Add<Output = T> + std::ops::Mul<Output = T>>(id: u32, a: T, b: T) -> T { if is(id) { a + b } else { a * b } }
pub fn div<T: std::ops::Div<Output = T> + std::ops::Mul<Output = T>>(id: u32, a: T, b: T) -> T { if is(id) { a * b } else { a / b } }
pub fn rem<T: std::ops::Div<Output = T> + std::ops::Rem<Output = T>>(id: u32, a: T, b: T) -> T { if is(id) { a / b } else { a % b } }
pub fn add_assign<T: std::ops::AddAssign + std::ops::SubAssign>(id: u32, a: &mut T, b: T) { if is(id) { *a -= b } else { *a += b } }
pub fn sub_assign<T: std::ops::AddAssign + std::ops::SubAssign>(id: u32, a: &mut T, b: T) { if is(id) { *a += b } else { *a -= b } }

pub fn min<T: Ord>(id: u32, a: T, b: T) -> T { if is(id) { a.max(b) } else { a.min(b) } }
pub fn max<T: Ord>(id: u32, a: T, b: T) -> T { if is(id) { a.min(b) } else { a.max(b) } }

/// Nothing where there may be something.
pub fn none<T>(id: u32, a: Option<T>) -> Option<T> { if is(id) { None } else { a } }

/// The list without the one of its things the change leaves out.
pub fn without<T>(places: &[(u32, usize)], mut list: Vec<T>) -> Vec<T> {
    for &(id, at) in places {
        if is(id) {
            list.remove(at);
            return list;
        }
    }
    list
}

/// The other player.
pub fn other(id: u32, player: crate::ids::PlayerId) -> crate::ids::PlayerId {
    if is(id) { crate::ids::PlayerId(1 - player.0) } else { player }
}
