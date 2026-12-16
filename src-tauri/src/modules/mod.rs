pub mod documents;
pub mod journal;

use crate::engine::chat::ChatEngine;
use crate::engine::vector::VectorStore;

pub fn register_all(chat: &mut ChatEngine, vector: VectorStore, journal: journal::Journal) {
    journal::register(chat, journal);
    documents::register(chat, vector);
}
