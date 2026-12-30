//! Readers for Excel and Word files. They keep what is needed to show a file, nothing more.

pub mod breaks;
pub mod plot;
pub mod sheet;
pub mod word;

mod cfb;
mod chart;
mod color;
mod doc;
mod docx;
mod docx_styles;
mod file;
mod numbering;
mod numfmt;
mod package;
mod xls;
mod xlsx;
mod xml;
