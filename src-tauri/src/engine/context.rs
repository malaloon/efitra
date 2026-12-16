//! How much text the local model can take at once (its context window),
//! chosen per machine and per model, and how that room is shared between
//! instructions, documents, chat history and the answer.
//!
//! A bigger window costs memory, and once the model no longer fits on the
//! graphics card it spills to the CPU and gets much slower. So the size is
//! measured on the user's machine: llama.cpp starts the model with the
//! largest context that fits in graphics memory (`--fit`, keeping a margin
//! for other apps, and for document search when it runs on the card too),
//! and Efitra keeps that, up to MAX_CTX. With "Processor only" chosen in
//! Settings, the size is the CPU one, saved separately.
//!
//! Measured on a GTX 1070 (8 GB) with qwen3.5:4b: llama.cpp fits 204544
//! tokens (Qwen 3.5 needs little memory per token), so MAX_CTX applies.
//! With Ollama it was 14336.

use super::db::Database;

/// The smallest size Efitra uses, and the floor.
pub const MIN_CTX: u32 = 4096;
/// Sizes kept, smallest first. The largest caps the context: reading a
/// prompt that long already takes over a minute on a mid-range card.
const STEPS: [u32; 8] = [4096, 8192, 10240, 12288, 14336, 16384, 24576, 32768];
/// Without a graphics card, reading a long prompt is slow: stay small.
pub(crate) const CPU_ONLY_MAX: u32 = 8192;
/// Tokens kept free for the model's answer.
pub const ANSWER_TOKENS: usize = 1500;

/// Rough token count, on the safe side: about 3 characters per token
/// (English is nearer 4, French and Spanish nearer 3).
pub fn tokens(chars: usize) -> usize {
    chars / 3 + 1
}

pub fn chars(tokens: usize) -> usize {
    tokens * 3
}

/// Sizes measured with Ollama were saved as "num_ctx:<model>"; they don't
/// apply to llama.cpp, so these have their own key, one per choice of
/// where the model runs. (Sizes saved as "llama_ctx:<model>" before
/// 2026-11-08 were measured without room for document search on the card,
/// so the card's size is measured again once.)
fn key(model: &str) -> String {
    let place = if super::llama::processor_only() { "cpu" } else { "gpu" };
    format!("llama_ctx:{}:{}", place, model)
}

/// What a saved size was measured on: total RAM and graphics cards. When
/// it changes (new graphics card, more memory), the size is measured again.
/// Blocking (asks the OS for the graphics cards).
/// Read once per launch: memory and graphics cards don't change while
/// Efitra runs, and reading them starts PowerShell on Windows (0.5 to 2 s,
/// on every model pick otherwise).
pub fn machine_signature() -> (String, u64) {
    static SIGNATURE: std::sync::OnceLock<(String, u64)> = std::sync::OnceLock::new();
    SIGNATURE
        .get_or_init(|| {
            let info = super::hardware::read();
            let gb = info.total_ram_bytes / (1 << 30);
            (format!("{}GB|{}", gb, info.gpus.join(",")), info.total_ram_bytes)
        })
        .clone()
}

/// The size saved for this model, whatever machine it was measured on.
/// Cheap: used on every message.
pub fn saved(db: &Database, model: &str) -> Option<u32> {
    read(db, model).map(|(n, _)| n)
}

/// The size saved for this model, only if measured on this machine.
pub fn saved_for(db: &Database, model: &str, signature: &str) -> Option<u32> {
    read(db, model).filter(|(_, sig)| sig == signature).map(|(n, _)| n)
}

fn read(db: &Database, model: &str) -> Option<(u32, String)> {
    let rows = db
        .query_rows(
            "SELECT value FROM settings WHERE key = ?1",
            &[&key(model) as &dyn rusqlite::types::ToSql],
        )
        .ok()?;
    let value = rows.first()?["value"].as_str()?.to_string();
    let (n, sig) = value.split_once('|')?;
    Some((n.parse().ok()?, sig.to_string()))
}

pub fn save(db: &Database, model: &str, num_ctx: u32, signature: &str) {
    let value = format!("{}|{}", num_ctx, signature);
    let _ = db.execute(
        "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
        &[&key(model) as &dyn rusqlite::types::ToSql, &value],
    );
}

/// Finds the largest context size that runs well on this machine and
/// leaves the model loaded at that size, ready for the next message. Takes
/// a few seconds (two model starts). Err if the model couldn't be loaded at
/// all (then nothing should be saved).
pub async fn measure(model: &str) -> Result<u32, String> {
    use super::llama::{ensure, gpus, start_fitted, stop, Role};
    if super::llama::processor_only() || gpus().await.is_empty() {
        // On the processor: memory is rarely the limit, speed is.
        stop(Role::Chat).await;
        return Ok(ensure(Role::Chat, model, CPU_ONLY_MAX).await?.ctx.min(CPU_ONLY_MAX));
    }
    let fitted = start_fitted(model).await?.ctx;
    let chosen = STEPS.iter().rev().copied().find(|&c| c <= fitted).unwrap_or(MIN_CTX);
    // Start again at the chosen size, so the rest of the room is given back.
    stop(Role::Chat).await;
    ensure(Role::Chat, model, chosen).await?;
    Ok(chosen)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real measurement with llama.cpp. Run by hand:
    /// cargo test measure_this_machine -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn measure_this_machine() {
        let _turn = super::super::llama::CHAT_TEST_LOCK.lock().await;
        let (sig, _) = machine_signature();
        let n = measure("qwen3.5:4b").await.unwrap();
        println!("{} -> context {}", sig, n);
        assert!(n >= MIN_CTX);
        super::super::llama::stop(super::super::llama::Role::Chat).await;
    }
}
