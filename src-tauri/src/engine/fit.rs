//! Which of Efitra's chat models run comfortably on this computer, and
//! which one to recommend. Used by the first-run screen and by Settings >
//! Models, so both always agree.
//!
//! Worked out from this computer's memory, never from fixed tiers:
//! - With a graphics card (as llama.cpp sees it), the model goes on the
//!   card: the memory is the card's, minus what the desktop keeps.
//! - Without one, the model runs on the processor from system memory,
//!   after the system's share and Efitra's other parts (document search,
//!   Private mode's checker).
//! - On a Mac the card and the system share one memory: the smaller of
//!   the two counts.
//!
//! A model is shown when its file and the smallest context Efitra uses fit
//! in that memory. The recommendation leaves room for a longer context
//! (enough for documents), and is Qwen 3.5 4B whenever it qualifies, since
//! Efitra's evals were run on it.

use super::context::{CPU_ONLY_MAX, MIN_CTX};
use super::llama::{CHAT_EXTRA_MIB, EMBED_GPU_MIB, GPU_MARGIN_MIB};
use super::models::CatalogModel;
use serde::Serialize;

/// Context the recommended model must leave room for on a graphics card
/// (enough for a few pages of documents).
const RECOMMENDED_CTX: u32 = 16384;
/// Memory one more 4096 tokens of context takes (8-bit cache), on the safe
/// side for the listed models. CHAT_EXTRA_MIB covers the first 4096 and
/// llama.cpp's work buffers.
const PER_4K_MIB: u64 = 512;
/// PII-Tracer in memory (its 690 MB file and ONNX Runtime).
const PII_TRACER_MIB: u64 = 1024;
/// The system and other apps keep a quarter of the memory, at least this.
const SYSTEM_MIN_MIB: u64 = 2048;

/// The model Efitra's evals were run on.
const PREFERRED: &str = "qwen3.5:4b";

#[derive(Serialize, Clone, Debug)]
pub struct Machine {
    pub cpu: String,
    pub ram_mib: u64,
    /// The graphics card with the most memory, as llama.cpp names it, and
    /// its memory. None: no card llama.cpp can use.
    pub gpu: Option<(String, u64)>,
    /// Graphics card and system share one memory (Apple Silicon).
    pub unified: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Fit {
    /// Tags of the listed models that run comfortably, smallest first.
    pub shown: Vec<String>,
    pub recommended: String,
    /// Nothing really fits: only the smallest is shown, and may be slow.
    pub slow: bool,
}

/// Memory a model needs with `ctx` tokens of context, in MiB.
fn need_mib(model: &CatalogModel, ctx: u32) -> u64 {
    let extra_4k = (ctx.saturating_sub(MIN_CTX) as u64).div_ceil(4096);
    (model.size >> 20) + CHAT_EXTRA_MIB as u64 + extra_4k * PER_4K_MIB
}

/// Memory for the chat model when it runs on the processor.
fn ram_budget(ram_mib: u64) -> u64 {
    let system = (ram_mib / 4).max(SYSTEM_MIN_MIB);
    ram_mib.saturating_sub(system + EMBED_GPU_MIB as u64 + PII_TRACER_MIB)
}

fn choose(catalog: &[CatalogModel], budget: u64, recommended_ctx: u32) -> Option<Fit> {
    let shown: Vec<&CatalogModel> = catalog.iter().filter(|m| need_mib(m, MIN_CTX) <= budget).collect();
    if shown.is_empty() {
        return None;
    }
    let roomy = |m: &&&CatalogModel| need_mib(m, recommended_ctx) <= budget;
    let recommended = shown
        .iter()
        .filter(roomy)
        .find(|m| m.tag == PREFERRED)
        .or_else(|| shown.iter().filter(roomy).filter(|m| m.recommendable).last())
        .or_else(|| shown.iter().find(|m| m.recommendable))
        .unwrap_or(&shown[0]);
    Some(Fit { shown: shown.iter().map(|m| m.tag.to_string()).collect(), recommended: recommended.tag.to_string(), slow: false })
}

/// The models this machine runs comfortably. `processor_only`: the user
/// keeps the graphics card free (Settings > Models).
pub fn fit(machine: &Machine, catalog: &[CatalogModel], processor_only: bool) -> Fit {
    let ram = ram_budget(machine.ram_mib);
    let on_card = machine.gpu.as_ref().filter(|_| !processor_only).map(|(_, mib)| {
        let card = mib.saturating_sub(GPU_MARGIN_MIB as u64);
        if machine.unified { card.min(ram) } else { card }
    });
    on_card
        .and_then(|budget| choose(catalog, budget, RECOMMENDED_CTX))
        // A small card holds nothing: the processor then.
        .or_else(|| choose(catalog, ram, CPU_ONLY_MAX.min(RECOMMENDED_CTX)))
        .unwrap_or_else(|| Fit { shown: vec![catalog[0].tag.to_string()], recommended: catalog[0].tag.to_string(), slow: true })
}

/// This computer: asks llama.cpp for the graphics cards (cached after the
/// first time) and the system for its memory.
pub async fn machine() -> Machine {
    let gpu = super::llama::main_card().await.map(|c| (c.name, c.mib as u64));
    let (cpu, ram_mib) = tokio::task::spawn_blocking(|| {
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        sys.refresh_cpu_all();
        let cpu = sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default();
        (cpu, sys.total_memory() >> 20)
    })
    .await
    .unwrap_or_default();
    Machine { cpu, ram_mib, gpu, unified: cfg!(target_os = "macos") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::models::CATALOG;

    fn pc(ram_gb: f64, gpu_mib: Option<u64>, unified: bool) -> Machine {
        Machine {
            cpu: String::new(),
            ram_mib: (ram_gb * 1024.0) as u64,
            gpu: gpu_mib.map(|m| ("card".to_string(), m)),
            unified,
        }
    }

    #[test]
    fn expected_machines() {
        // GTX 1070 8 GB, 16 GB of memory.
        let f = fit(&pc(15.9, Some(8281), false), CATALOG, false);
        assert_eq!(f.recommended, "qwen3.5:4b");
        assert!(f.shown.contains(&"qwen3.5:9b".to_string()) && !f.shown.contains(&"ministral-3:14b".to_string()), "{f:?}");
        // MacBook Air M1 16 GB (Metal reports about 2/3 of the memory).
        let f = fit(&pc(16.0, Some(10922), true), CATALOG, false);
        assert_eq!(f.recommended, "qwen3.5:4b");
        assert!(f.shown.contains(&"qwen3.5:9b".to_string()) && !f.shown.contains(&"qwen3.5:27b".to_string()), "{f:?}");
        // 8 GB laptop, no graphics card llama.cpp can use.
        let f = fit(&pc(7.8, None, false), CATALOG, false);
        assert_eq!(f.recommended, "qwen3.5:2b", "{f:?}");
        assert!(!f.shown.contains(&"qwen3.5:4b".to_string()));
        // 4 GB: nothing fits, the smallest, marked slow.
        let f = fit(&pc(4.0, None, false), CATALOG, false);
        assert!(f.slow && f.shown == vec!["qwen3.5:0.8b".to_string()]);
        // A 2 GB card with plenty of memory: the processor's list.
        let f = fit(&pc(32.0, Some(2048), false), CATALOG, false);
        assert!(f.shown.len() > 3 && !f.slow, "{f:?}");
        // Processor only on the 1070 machine: the system memory decides.
        let f = fit(&pc(15.9, Some(8281), false), CATALOG, true);
        assert_eq!(f.recommended, "qwen3.5:4b", "{f:?}");
    }
}
