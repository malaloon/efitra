pub mod app_lock;
pub mod chat;
pub mod context;
pub mod db;
pub mod db_key;
pub mod fit;
pub mod recovery;
pub mod hardware;
pub mod http;
pub mod install_helper;
pub mod integrity;
pub mod llama;
pub mod llm;
pub mod location;
pub mod models;
pub mod ocr;
pub mod parse;
pub mod pdf_text;
#[cfg(test)]
mod rag_eval;
pub mod pii_tracer;
pub mod redaction;
pub mod remote;
pub mod rename;
pub mod secrets;
pub mod setup;
pub mod tables;
pub mod tools;
pub mod vector;

/// The app's one ONNX Runtime environment, shared by OCR and PII-Tracer:
/// ONNX Runtime allows only one per process, and once it's made another
/// can't be, even after it's dropped. It's tiny and stays for the run;
/// the models' sessions still go when they're dropped.
pub fn onnx_env() -> Result<ort::environment::Environment, String> {
    static ENV: std::sync::Mutex<Option<ort::environment::Environment>> = std::sync::Mutex::new(None);
    let mut env = ENV.lock().map_err(|e| e.to_string())?;
    if env.is_none() {
        *env = Some(ort::init().with_name("efitra").build().map_err(|e| e.to_string())?);
    }
    Ok(env.as_ref().unwrap().clone())
}
