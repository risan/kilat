//! Crate docs.
#![allow(dead_code)]
use std::collections::HashMap;

/// A parser.
#[derive(Debug, Clone)]
#[serde(rename = "x[]")]
pub struct Parser<'a, T: Clone + 'static> {
    pub input: &'a str,
    items: HashMap<String, Vec<T>>,
}

impl<'a, T> Parser<'a, T> {
    const MAX: usize = 1_000;

    pub fn new(input: &'a str) -> Self {
        let c = 'a';
        let nl = '\n';
        let q = '\'';
        let u = '\u{1F600}';
        let raw = r#"a "quoted" string"#;
        let bytes = b"abc\x00";
        /* outer /* inner */ still */
        println!("{} {}", c, input.len());
        Self { input, items: HashMap::new() }
    }

    fn next(&mut self) -> Option<char> {
        for i in 0..10 {
            if i == 5 { break; }
        }
        self.input.chars().map(|c: char| c as u8).collect::<Vec<_>>();
        let r#type = pair.0.1;
        Some(match self.kind {
            Kind::A if x => Self::MAX,
            _ => crate::util::default(),
        })
    }
}

macro_rules! square {
    ($x:expr) => { $x * $x };
}

enum Shape { Circle { radius: f64 }, Point }
