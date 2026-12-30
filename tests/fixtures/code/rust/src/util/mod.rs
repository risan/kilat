pub mod text;

pub fn log<T: ToString>(value: T) -> T { value }
