use crate::util::{self, text::trim as cut};
use super::util::text::*;

pub mod item;

pub struct Store<'a> {
    name: &'a str,
}

pub enum Mode { Read, Write(u8) }

impl<'a> Store<'a> {
    pub const LIMIT: usize = 1;

    pub fn open(name: &'a str) -> Self {
        let name = cut(name);
        let mode = Mode::Read;
        let name = pad(name);
        util::log(name);
        square!(2);
        item::Item::new();
        Self { name }
    }

    pub fn add(&self, count: usize) -> Option<usize> {
        let found = (0..count).map(|n| n + Self::LIMIT).next();
        match found {
            Some(n) if n > 1 => Some(n),
            None => self.none(),
            _ => crate::util::text::nothing(),
        }
    }

    fn none(&self) -> Option<usize> { None }
}
