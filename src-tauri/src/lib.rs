mod engine;
mod modules;

use engine::db::Database;
use engine::llm::LocalClient;
use engine::chat::ChatEngine;
use engine::redaction::RedactionEngine;
use engine::remote::RemoteClient;
use engine::vector::VectorStore;
use tauri::Manager;
use tokio::sync::Mutex;

pub struct AppState {
    /// Held only for quick reads and updates. Model calls run on copies
    /// (see ChatEngine::begin_turn) so the rest of the app never waits on
    /// an answer being written.
    pub chat: Mutex<ChatEngine>,
    /// Keeps local answers one at a time, in order, without blocking
    /// anything else.
    pub send_lock: Mutex<()>,
    pub redaction: Mutex<RedactionEngine>,
    pub remote: RemoteClient,
    pub vector: Mutex<VectorStore>,
    pub journal: modules::journal::Journal,
    pub db: Database,
    /// Bumped by Stop. A reply being written watches it, and when it
    /// changes, drops its request (so the model stops too) and keeps what
    /// was written so far.
    pub stop: Stops,
}

/// One Stop per kind of task, so stopping one never cuts another: the
/// journal's Stop doesn't end a chat reply still being written, and the
/// reverse. Each press bumps its counter; a task listens to its own.
pub struct Stops {
    /// A chat reply, in any mode (Private sends included).
    pub chat: tokio::sync::watch::Sender<u64>,
    /// A journal entry drafted from a chat.
    pub draft: tokio::sync::watch::Sender<u64>,
    /// The journal's spelling and grammar fix.
    pub spelling: tokio::sync::watch::Sender<u64>,
}

impl Stops {
    fn new() -> Self {
        let channel = || tokio::sync::watch::channel(0).0;
        Self { chat: channel(), draft: channel(), spelling: channel() }
    }
}

/// Settings key for where the local models run: "auto" or "cpu".
const RUN_ON_KEY: &str = "run_on";

/// While the app is locked (Settings > Privacy > App lock), every request
/// is refused except checking the lock and unlocking it. Work already
/// running carries on.
fn refused_while_locked(
    handler: impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke<tauri::Wry>) -> bool + Send + Sync + 'static {
    move |invoke| {
        let command = invoke.message.command();
        if engine::app_lock::is_locked() && !engine::app_lock::ALLOWED_WHILE_LOCKED.contains(&command) {
            invoke.resolver.reject("locked");
            return true;
        }
        handler(invoke)
    }
}

/// What needs the open database before anything else: tables, older
/// data moved to newer places, settings read at launch. At launch, or
/// right after unlocking when the App lock kept the key.
fn prepare_db(db: &Database, vector: &VectorStore) {
    commands::migrate_plaintext_secrets(db);
    let _ = vector.init_tables();
    if let Err(e) = modules::journal::migrate(db) {
        eprintln!("{e}");
    }
    // Settings > Models: run the local models on the processor only.
    crate::engine::llama::set_processor_only(
        commands::get_setting(db, RUN_ON_KEY).as_deref() == Some("cpu"),
    );
}

/// Background work on the database, started once it's open.
fn start_background(app: tauri::AppHandle, vector: VectorStore, journal: modules::journal::Journal) {
    let vector_tables = vector.clone();
    // Rebuild vectors made by another model and embed anything still
    // missing a vector. In the background, so the window opens at
    // once; each step stops quietly if the runtime or the document
    // search model isn't there yet and tries again next launch. (The
    // installer downloads that model; if it's missing, setup's
    // ensure_installed fetches it again, with progress shown.)
    let reporter = app.clone();
    use tauri::Emitter;
    tauri::async_runtime::spawn(async move {
        match vector.migrate_embeddings().await {
            Ok(()) => {
                let report = |p: &crate::engine::vector::Preparing| {
                    let _ = reporter.emit("documents-preparing", p);
                };
                match vector.fill_missing_embeddings_with(report).await {
                    Ok(n) if n > 0 => eprintln!("Embedded {} document chunks", n),
                    Ok(_) => {}
                    Err(e) => eprintln!("Document re-embedding paused: {}", e),
                }
                if let Err(e) = journal.backfill_embeddings().await {
                    eprintln!("Journal re-embedding paused: {}", e);
                }
            }
            Err(e) => eprintln!("Embedding migration waiting: {}", e),
        }
    });

    // Spreadsheets imported before they were also kept as tables:
    // read again from where they were imported, once. A file that
    // isn't there anymore is marked as looked at, with no table.
    tauri::async_runtime::spawn_blocking(move || {
        let Ok(waiting) = vector_tables.spreadsheets_without_tables() else { return };
        for (doc_id, path) in waiting {
            let tables = crate::engine::tables::tables_of_file(&path);
            if let Err(e) = vector_tables.save_tables(&doc_id, &tables) {
                eprintln!("[tables] couldn't save the tables of {}: {}", path, e);
            }
        }
    });
}

/// False for what would replace the app in its window: a web page other
/// than Efitra's own (http(s)://tauri.localhost on Windows, the Vite server
/// in a development build) and local files. Everything else goes through
/// (tauri://, about:blank and the like, which the webview itself uses).
fn is_app_page(url: &tauri::Url) -> bool {
    let ok = match url.scheme() {
        "http" | "https" => match url.host_str() {
            Some("tauri.localhost") => true,
            Some("localhost") | Some("127.0.0.1") => cfg!(debug_assertions),
            _ => false,
        },
        "file" => false,
        _ => true,
    };
    if !ok {
        eprintln!("[window] refused to open {url} inside Efitra");
    }
    ok
}

#[cfg(test)]
#[test]
fn only_app_pages_open_in_the_window() {
    let ok = |s: &str| is_app_page(&tauri::Url::parse(s).unwrap());
    assert!(ok("http://tauri.localhost/index.html"));
    assert!(ok("tauri://localhost/"));
    assert!(ok("about:blank"));
    assert!(!ok("https://support.example.com/help"));
    assert!(!ok("http://tauri.localhost.evil.com/"));
    assert!(!ok("file:///C:/Users/me/secret.txt"));
}

/// Some(exit code) when the Windows installer started Efitra to download
/// document search and Private mode's checker (see engine::install_helper);
/// the app doesn't open.
pub fn install_helper() -> Option<i32> {
    engine::install_helper::run_if_asked()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    engine::rename::migrate();
    // Removes the old copy a move of the data folder left behind.
    engine::location::finish_move();
    // Model servers a force-quit or crash left running (Windows and Linux
    // end them with Efitra).
    #[cfg(target_os = "macos")]
    engine::llama::end_leftovers();
    let db_path = Database::db_path().expect("Could not find the data folder");
    // Opens the encrypted database with its key, unless the App lock keeps
    // the key: then it opens when the password is entered.
    let db = Database::closed();
    engine::app_lock::start(&db_path, &db);
    let mut llm = LocalClient::new();
    // No thinking step: measured on qwen3.5:4b, the tool-choice call took
    // 105 s with it (13k characters of reasoning) against 2.5 s without,
    // and an answer 35 s against 4.6 s, with the same result.
    llm.think = Some(false);

    let vector = VectorStore::new(db.clone());
    if db.is_open() {
        prepare_db(&db, &vector);
    }

    let mut chat = ChatEngine::new(db.clone(), llm);
    let journal = modules::journal::Journal::new(db.clone(), vector.clone());
    modules::register_all(&mut chat, vector.clone(), journal.clone());

    let redaction = RedactionEngine::new();
    redaction.start_loading_tracer();

    let vector_bg = vector.clone();
    let journal_bg = journal.clone();
    let db_open = db.is_open();

    tauri::Builder::default()
        // The window only ever shows Efitra itself: a link that slips past
        // the chat's link handling is refused instead of replacing the app.
        .plugin(
            tauri::plugin::Builder::<tauri::Wry>::new("navigation-guard")
                .on_navigation(|_, url| is_app_page(url))
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(move |app| {
            if db_open {
                start_background(app.handle().clone(), vector_bg, journal_bg);
            }
            // App lock: locks after the time without use chosen in Settings,
            // checked here rather than by a timer in the window.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                use tauri::{Emitter, Manager};
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
                    let db = handle.state::<AppState>().db.clone();
                    if engine::app_lock::idle_lock_due(&db) && engine::app_lock::lock(&db).is_ok() {
                        commands::after_lock(handle.clone());
                        let _ = handle.emit("app-locked", ());
                    }
                }
            });
            // First-run downloads a closed Efitra left unfinished.
            let handle = app.handle().clone();
            engine::setup::resume_if_planned(move |st| {
                use tauri::Emitter;
                let _ = handle.emit("setup-progress", st);
            });
            // Document search or Private mode's checker went missing:
            // fetch them again.
            let handle = app.handle().clone();
            engine::setup::ensure_installed(move |st| {
                use tauri::Emitter;
                let _ = handle.emit("setup-progress", st);
            });

            let window = app.get_webview_window("main").unwrap();
            #[cfg(target_os = "macos")]
            {
                use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial, NSVisualEffectState};
                // Only the look: the window opens without it if it fails.
                let _ = apply_vibrancy(
                    &window,
                    NSVisualEffectMaterial::HudWindow,
                    Some(NSVisualEffectState::Active),
                    None,
                );
            }
            #[cfg(target_os = "windows")]
            {
                use window_vibrancy::apply_mica;
                let _ = apply_mica(&window, None);
            }
            let _ = window;

            Ok(())
        })
        .manage(AppState {
            chat: Mutex::new(chat),
            send_lock: Mutex::new(()),
            redaction: Mutex::new(redaction),
            remote: RemoteClient::new(),
            vector: Mutex::new(vector),
            journal,
            db: db.clone(),
            stop: Stops::new(),
        })
        .invoke_handler(refused_while_locked(tauri::generate_handler![
            commands::app_lock_status,
            commands::app_lock_unlock,
            commands::app_lock_lock,
            commands::app_lock_enable,
            commands::app_lock_disable,
            commands::app_lock_change,
            commands::app_lock_set_after,
            commands::app_lock_recover,
            commands::app_lock_word_list,
            commands::app_lock_new_words,
            commands::app_lock_save_words,
            commands::app_lock_replace_words,
            commands::send_message,
            commands::stop_generation,
            commands::get_history,
            commands::list_threads,
            commands::search_threads,
            commands::new_thread,
            commands::switch_thread,
            commands::current_thread,
            commands::check_existing_data,
            commands::use_existing_data,
            commands::app_lock_touch,
            commands::pick_paths,
            commands::delete_thread,
            commands::drop_last_exchange,
            commands::rename_thread,
            commands::check_local_runtime,
            commands::list_models,
            commands::get_run_on,
            commands::set_run_on,
            commands::prepare_model,
            commands::open_mode_documents,
            commands::private_mode_documents,
            commands::document_image,
            commands::open_key_page,
            commands::open_link,
            commands::open_notices,
            commands::redact_preview,
            commands::check_redaction,
            commands::save_provider,
            commands::get_providers,
            commands::remove_provider,
            commands::get_active_provider,
            commands::set_active_provider,
            commands::test_provider,
            commands::list_provider_models,
            commands::set_provider_model,
            commands::llm_review_redaction,
            commands::escalate,
            commands::import_document,
            commands::get_documents,
            commands::delete_document,
            commands::set_document_chat_only,
            commands::pause_documents,
            commands::resume_documents,
            commands::get_selected_documents,
            commands::select_document,
            commands::deselect_document,
            commands::set_document_tag,
            commands::journal_list,
            commands::journal_create,
            commands::journal_draft_from_chat,
            commands::journal_update,
            commands::journal_delete,
            commands::journal_search,
            commands::journal_export,
            commands::journal_export_all,
            commands::get_hardware,
            commands::get_data_folder,
            commands::open_data_folder,
            commands::delete_all_data,
            commands::journal_correct,
            commands::journal_books,
            commands::journal_book_create,
            commands::journal_book_rename,
            commands::journal_book_delete,
            commands::get_onboarding_status,
            commands::first_run_models,
            commands::start_setup,
            commands::check_data_move,
            commands::move_data,
            commands::setup_status,
            commands::cancel_setup,
            commands::local_models_report,
            commands::download_local_model,
            commands::add_local_model,
            commands::cancel_model_download,
            commands::delete_local_model,
            commands::update_check,
            commands::update_install,
            commands::update_check_at_start,
            commands::set_update_check_at_start,
        ]))
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, event| {
            // Managed state isn't guaranteed to be dropped on exit, so stop
            // the llama servers here.
            if let tauri::RunEvent::Exit = event {
                crate::engine::llama::stop_all();
            }
        });
}

mod commands;
