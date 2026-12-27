//! Interview notes that only say what you really did.

pub mod check;
pub mod claude;
pub mod desk;
pub mod graph;
pub mod profile;
pub mod words;

pub type Error = Box<dyn std::error::Error + Send + Sync>;
pub type Result<T> = std::result::Result<T, Error>;

/// A piece of an answer, as it arrives.
pub struct Part<'a>(pub &'a str);

/// Whatever writes the answers: Claude, or a stand-in for tests.
pub trait Answerer: Send {
    fn ask(&mut self, question: &str, hear: &mut dyn FnMut(Part)) -> Result<()>;
    /// Whether it can take another question after an error.
    fn open(&mut self) -> bool {
        true
    }
}
