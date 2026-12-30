pub mod store;
mod util;

pub use store::Store;

#[macro_export]
macro_rules! square {
    ($x:expr) => { $x * $x };
}
