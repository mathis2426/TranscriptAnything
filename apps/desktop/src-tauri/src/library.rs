//! The transcript library (`ta-store`) and its exports (`ta-export`).
//!
//! The database lives in the app data directory (`library.sqlite3`, WAL);
//! retained audio files, when a feature keeps some, go to `audio/` next to
//! it and are erased with their transcript.
//!
//! * Other features save a finished transcript with [`save_transcript`].
//! * Live dictation sessions are saved here when they end with text, unless
//!   the user turned it off (« Enregistrer mes dictées dans la
//!   bibliothèque », [`LibrarySettings::save_dictations`]).
//! * Event `library://changed` ([`LibraryChange`]) after every change, so the
//!   screens refresh.
//!
//! Commands: `library_list`, `library_search`, `library_get`,
//! `library_rename`, `library_delete`, `library_export`, `library_settings`,
//! `set_library_settings`. They run on a blocking thread, never on the main
//! thread. Nothing here uses the network.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use ta_core::transcript::{SourceKind, Summary, Transcript};
use ta_export::{ExportOptions, Format};
use ta_store::{
    DeleteOutcome, LibraryItem, ListQuery, Origin, Page, SearchQuery, SearchResult, Store,
    StoredTranscript,
};
use tauri::{AppHandle, Emitter, Manager, Runtime, State};

use crate::live::SessionRecord;

pub const CHANGED_EVENT: &str = "library://changed";
const DB_FILE: &str = "library.sqlite3";
const AUDIO_DIR: &str = "audio";
const SETTINGS_FILE: &str = "library-settings.json";

/// Payload of `library://changed`.
#[derive(Debug, Clone, Serialize)]
pub struct LibraryChange {
    /// `saved`, `renamed` or `deleted`.
    pub kind: &'static str,
    pub id: String,
}

fn yes() -> bool {
    true
}

/// Library preferences (Réglages), stored in the app config directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LibrarySettings {
    /// Save every live dictation that produced text (default: on).
    #[serde(default = "yes")]
    pub save_dictations: bool,
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self {
            save_dictations: true,
        }
    }
}

/// Managed state.
pub struct Library {
    /// The open store, or why it could not be opened (French).
    store: Result<Arc<Store>, String>,
    settings: Mutex<LibrarySettings>,
    config_dir: Option<PathBuf>,
}

impl Library {
    pub fn new(store: Result<Store, String>, config_dir: Option<PathBuf>) -> Self {
        let settings = read_settings(config_dir.as_deref());
        Self {
            store: store.map(Arc::new),
            settings: Mutex::new(settings),
            config_dir,
        }
    }

    pub fn store(&self) -> Result<Arc<Store>, String> {
        self.store.clone()
    }

    pub fn settings(&self) -> LibrarySettings {
        *self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_settings(&self, settings: LibrarySettings) -> Result<(), String> {
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = settings;
        let Some(dir) = &self.config_dir else {
            return Ok(());
        };
        std::fs::create_dir_all(dir)
            .and_then(|()| {
                std::fs::write(
                    dir.join(SETTINGS_FILE),
                    serde_json::to_vec_pretty(&settings).unwrap_or_default(),
                )
            })
            .map_err(|e| format!("Réglage non enregistré : {e}"))
    }
}

fn read_settings(config_dir: Option<&Path>) -> LibrarySettings {
    config_dir
        .and_then(|d| std::fs::read(d.join(SETTINGS_FILE)).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Opens the library in `data_dir` (created if needed).
pub fn open_store(data_dir: &Path) -> Result<Store, String> {
    let audio = data_dir.join(AUDIO_DIR);
    Store::open(&data_dir.join(DB_FILE))
        .map(|s| s.with_audio_dir(audio))
        .map_err(|e| format!("Bibliothèque indisponible : {e}"))
}

/// Registers the library state. A database that cannot be opened does not
/// stop the app: the commands report why.
pub fn setup<R: Runtime>(app: &AppHandle<R>) {
    let store = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Dossier de données introuvable : {e}"))
        .and_then(|dir| open_store(&dir));
    if let Err(e) = &store {
        eprintln!("library: {e}");
    }
    app.manage(Library::new(store, app.path().app_config_dir().ok()));
}

fn emit<R: Runtime>(app: &AppHandle<R>, kind: &'static str, id: &str) {
    let change = LibraryChange {
        kind,
        id: id.to_string(),
    };
    if let Err(e) = app.emit(CHANGED_EVENT, change) {
        eprintln!("library: cannot emit {CHANGED_EVENT}: {e}");
    }
}

/// Saves a finished transcript in the library (replacing one with the same
/// id) and tells the screens. For the features that produce transcripts
/// (file / YouTube import, meetings, dictation).
pub fn save_transcript<R: Runtime>(
    app: &AppHandle<R>,
    transcript: &Transcript,
    origin: Origin,
) -> Result<LibraryItem, String> {
    let library = app
        .try_state::<Library>()
        .ok_or("Bibliothèque non initialisée")?;
    let item = library
        .store()?
        .save(transcript, origin)
        .map_err(|e| e.to_string())?;
    emit(app, "saved", &item.id);
    Ok(item)
}

/// Stores the summary of a library transcript (local AI summary) and tells
/// the screens.
pub fn save_summary<R: Runtime>(
    app: &AppHandle<R>,
    id: &str,
    summary: &Summary,
) -> Result<LibraryItem, String> {
    let library = app
        .try_state::<Library>()
        .ok_or("Bibliothèque non initialisée")?;
    let item = library
        .store()?
        .set_summary(id, Some(summary))
        .map_err(|e| e.to_string())?;
    emit(app, "saved", &item.id);
    Ok(item)
}

/// A library transcript, read on the calling thread.
pub fn load_transcript<R: Runtime>(app: &AppHandle<R>, id: &str) -> Result<Transcript, String> {
    let library = app
        .try_state::<Library>()
        .ok_or("Bibliothèque non initialisée")?;
    library
        .store()?
        .get(id)
        .map_err(|e| e.to_string())?
        .map(|stored| stored.transcript)
        .ok_or_else(|| "Cette transcription n'est plus dans la bibliothèque.".to_owned())
}

/// Words of a title made from the text of a dictation.
const TITLE_WORDS: usize = 8;
const TITLE_CHARS: usize = 60;

/// « Rappeler l'hôtel demain matin pour confirmer la réservation du… »
fn title_from_text(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut title = String::new();
    let mut cut = false;
    for (i, w) in words.iter().enumerate() {
        if i == TITLE_WORDS || title.chars().count() + w.chars().count() + 1 > TITLE_CHARS {
            cut = true;
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(w);
    }
    if title.is_empty() {
        // A single very long word.
        title = text.chars().take(TITLE_CHARS).collect();
        cut = text.chars().count() > TITLE_CHARS;
    }
    let mut title = title
        .trim_end_matches([',', ';', ':', '.', '…'])
        .to_string();
    if cut {
        title.push('…');
    }
    // Sentence case, as typed.
    let mut chars = title.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => title,
    }
}

/// The library transcript of a live dictation session: its segments with
/// words, a title from the first words. `None` when nothing was said or the
/// session failed.
pub fn dictation_transcript(record: &SessionRecord) -> Option<Transcript> {
    if record.failed {
        return None;
    }
    let segments: Vec<_> = record
        .segments
        .iter()
        .filter(|s| !s.words.is_empty() && !s.clean().trim().is_empty())
        .cloned()
        .collect();
    let text = segments
        .iter()
        .map(|s| s.clean())
        .collect::<Vec<_>>()
        .join(" ");
    if text.trim().is_empty() {
        return None;
    }
    let spoken = segments.iter().filter_map(|s| s.t1()).fold(0.0, f64::max);
    Some(Transcript {
        id: ta_store::new_transcript_id(),
        title: title_from_text(&text),
        source: SourceKind::Dictation,
        created_at: ta_store::time::format_rfc3339_ms(record.started_ms),
        duration: record.duration_s.max(spoken),
        profile: record.profile.clone(),
        speakers: Vec::new(),
        segments,
        chapters: Vec::new(),
        summary: None,
        provenance: None,
    })
}

/// End of a live session ([`crate::live`]): saves it when it produced text
/// and the setting is on.
pub fn on_live_session<R: Runtime>(app: &AppHandle<R>, record: &SessionRecord) {
    let enabled = app
        .try_state::<Library>()
        .is_some_and(|l| l.settings().save_dictations);
    if !enabled {
        return;
    }
    if let Some(transcript) = dictation_transcript(record)
        && let Err(e) = save_transcript(app, &transcript, Origin::Dictation)
    {
        eprintln!("library: dictation {} not saved: {e}", record.job_id);
    }
}

/// Runs `f` on the store, on a blocking thread.
async fn with_store<T, F>(library: &Library, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Store) -> ta_store::Result<T> + Send + 'static,
{
    let store = library.store()?;
    tauri::async_runtime::spawn_blocking(move || f(&store).map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn library_list(
    library: State<'_, Library>,
    query: Option<ListQuery>,
) -> Result<Page, String> {
    let query = query.unwrap_or_default();
    with_store(&library, move |s| s.list(&query)).await
}

#[tauri::command]
pub async fn library_search(
    library: State<'_, Library>,
    query: SearchQuery,
) -> Result<Vec<SearchResult>, String> {
    with_store(&library, move |s| s.search(&query)).await
}

#[tauri::command]
pub async fn library_get(
    library: State<'_, Library>,
    id: String,
) -> Result<Option<StoredTranscript>, String> {
    with_store(&library, move |s| s.get(&id)).await
}

#[tauri::command]
pub async fn library_rename<R: Runtime>(
    app: AppHandle<R>,
    library: State<'_, Library>,
    id: String,
    title: String,
) -> Result<LibraryItem, String> {
    let item = with_store(&library, move |s| s.rename(&id, &title)).await?;
    emit(&app, "renamed", &item.id);
    Ok(item)
}

/// Deletes a transcript for good (database rows overwritten, retained audio
/// erased).
#[tauri::command]
pub async fn library_delete<R: Runtime>(
    app: AppHandle<R>,
    library: State<'_, Library>,
    id: String,
) -> Result<DeleteOutcome, String> {
    let key = id.clone();
    let outcome = with_store(&library, move |s| s.delete(&key)).await?;
    if outcome.deleted {
        emit(&app, "deleted", &id);
    }
    Ok(outcome)
}

/// Exports a transcript: asks where to save it (native save dialog), then
/// writes the file. Returns the path written, `None` if the user cancelled.
#[tauri::command]
pub async fn library_export<R: Runtime>(
    app: AppHandle<R>,
    library: State<'_, Library>,
    id: String,
    format: Format,
    options: Option<ExportOptions>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let key = id.clone();
    let stored = with_store(&library, move |s| s.get(&key))
        .await?
        .ok_or_else(|| format!("Transcription introuvable : {id}"))?;
    let transcript = stored.transcript;
    let content = ta_export::export(&transcript, format, &options.unwrap_or_default());
    let mut dialog = app
        .dialog()
        .file()
        .set_title("Exporter la transcription")
        .set_file_name(ta_export::file_name(&transcript, format))
        .add_filter(format.label(), &[format.extension()]);
    if let Ok(dir) = app.path().document_dir() {
        dialog = dialog.set_directory(dir);
    }
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.set_parent(&window);
    }
    tauri::async_runtime::spawn_blocking(move || {
        let Some(path) = dialog.blocking_save_file() else {
            return Ok(None);
        };
        let path = path
            .into_path()
            .map_err(|e| format!("Emplacement invalide : {e}"))?;
        std::fs::write(&path, content)
            .map_err(|e| format!("Impossible d'écrire {} : {e}", path.display()))?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn library_settings(library: State<'_, Library>) -> LibrarySettings {
    library.settings()
}

#[tauri::command]
pub fn set_library_settings(
    library: State<'_, Library>,
    settings: LibrarySettings,
) -> Result<LibrarySettings, String> {
    library.set_settings(settings)?;
    Ok(library.settings())
}

#[cfg(test)]
mod tests {
    use ta_core::audio::Track;
    use ta_core::edit::{Edit, EditReason};
    use ta_core::lang::LanguageProfile;
    use ta_core::transcript::{Segment, SegmentState, Word};

    use super::*;

    fn segment(id: u64, t0: f64, text: &str) -> Segment {
        let words: Vec<Word> = text
            .split_whitespace()
            .enumerate()
            .map(|(i, w)| Word::new(w, t0 + i as f64 * 0.5, t0 + i as f64 * 0.5 + 0.25))
            .collect();
        Segment {
            id,
            rev: 2,
            state: SegmentState::Sealed,
            track: Track::Mic,
            speaker: None,
            stable_len: words.len(),
            words,
            edits: Vec::new(),
        }
    }

    fn record(segments: Vec<Segment>) -> SessionRecord {
        SessionRecord {
            job_id: "live-1".into(),
            profile: LanguageProfile::FrEnMixed,
            started_ms: ta_store::time::parse_rfc3339_ms("2026-12-09T10:00:00Z").unwrap(),
            duration_s: 2.0,
            segments,
            failed: false,
        }
    }

    #[test]
    fn titles_come_from_the_first_words() {
        assert_eq!(title_from_text("bonjour à tous"), "Bonjour à tous");
        assert_eq!(
            title_from_text(
                "rappeler l'hôtel demain matin pour confirmer la réservation du séminaire"
            ),
            "Rappeler l'hôtel demain matin pour confirmer la réservation…"
        );
        assert_eq!(title_from_text("fin de phrase."), "Fin de phrase");
        let long = "a".repeat(80);
        assert_eq!(title_from_text(&long).chars().count(), TITLE_CHARS + 1);
        assert_eq!(title_from_text("été, puis"), "Été, puis");
    }

    #[test]
    fn dictation_transcripts_keep_spoken_segments_only() {
        let mut filler = segment(2, 3.0, "euh");
        filler.edits = vec![Edit::delete(0, 1, EditReason::Filler)];
        let r = record(vec![
            segment(1, 0.0, "on doit push la feature"),
            filler,
            segment(3, 6.0, ""),
        ]);
        let t = dictation_transcript(&r).unwrap();
        assert_eq!(t.segments.len(), 1);
        assert_eq!(t.title, "On doit push la feature");
        assert_eq!(t.created_at, "2026-12-09T10:00:00.000Z");
        assert_eq!(t.profile, LanguageProfile::FrEnMixed);
        // The words run longer than the recorded wall-clock time here.
        assert_eq!(t.duration, 2.25);
        assert!(t.id.starts_with("tr-"));

        assert!(dictation_transcript(&record(vec![segment(1, 0.0, "")])).is_none());
        let failed = SessionRecord {
            failed: true,
            ..record(vec![segment(1, 0.0, "texte")])
        };
        assert!(dictation_transcript(&failed).is_none());
    }

    #[test]
    fn settings_default_on_and_persist() {
        let dir =
            std::env::temp_dir().join(format!("ta-library-{}", ta_store::new_transcript_id()));
        let lib = Library::new(
            Store::open_in_memory().map_err(|e| e.to_string()),
            Some(dir.clone()),
        );
        assert!(lib.settings().save_dictations);
        lib.set_settings(LibrarySettings {
            save_dictations: false,
        })
        .unwrap();
        let again = Library::new(
            Store::open_in_memory().map_err(|e| e.to_string()),
            Some(dir.clone()),
        );
        assert!(!again.settings().save_dictations);
        // Unknown or missing fields fall back to the default.
        std::fs::write(dir.join(SETTINGS_FILE), "{}").unwrap();
        assert!(read_settings(Some(&dir)).save_dictations);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn opens_the_store_in_the_data_dir() {
        let dir =
            std::env::temp_dir().join(format!("ta-library-{}", ta_store::new_transcript_id()));
        let store = open_store(&dir).unwrap();
        assert!(dir.join(DB_FILE).exists());
        assert_eq!(store.audio_dir(), Some(dir.join(AUDIO_DIR).as_path()));
        drop(store);
        let _ = std::fs::remove_dir_all(dir);
    }
}
