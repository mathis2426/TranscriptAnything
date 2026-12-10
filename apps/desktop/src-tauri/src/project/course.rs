//! The course sheet of a project, around `ta_llm::course`: the model
//! chosen for the project (« Rapide / Équilibré / Qualité »), the video
//! frames of its chapters, the user's choices (levels, checklist, images)
//! and the « Par source » notes.
//!
//! Frames: a YouTube source gives a frame from three seconds downloaded
//! around the cited moment (the user added the video: a user-requested
//! download), a local video file is read directly; audio and documents
//! have none. They are saved in the app data (`projects/<id>/frames`).

use std::path::{Path, PathBuf};

use serde::Serialize;
use ta_core::placement::Placement;
use ta_core::project::{Course, Figure, FigureChoice, Level, ProjectPrefs, Theme};
use ta_store::{ProjectSource, SourceInput, Store};

use super::{ProjectManager, store_error};

/// A model tier offered for a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tier {
    pub id: &'static str,
    pub label: &'static str,
    pub model_id: &'static str,
}

/// Rapide (2B), Équilibré (4B), Qualité (9B): the Qwen3.5 GGUF of the
/// catalog (Apache-2.0, pinned).
pub const TIERS: [Tier; 3] = [
    Tier {
        id: "fast",
        label: "Rapide",
        model_id: "qwen3.5-2b-q4_k_m",
    },
    Tier {
        id: "balanced",
        label: "Équilibré",
        model_id: "qwen3.5-4b-q4_k_m",
    },
    Tier {
        id: "quality",
        label: "Qualité",
        model_id: "qwen3.5-9b-q4_k_m",
    },
];

pub fn tier(id: &str) -> Option<&'static Tier> {
    TIERS.iter().find(|t| t.id == id)
}

/// The model of a project: its tier when chosen and installed, else
/// Équilibré, Qualité, Rapide (the first installed); `None`: the usual
/// summary model.
pub fn resolve_model(
    chosen: Option<&str>,
    installed: &dyn Fn(&str) -> bool,
) -> Option<&'static str> {
    if let Some(t) = chosen.and_then(tier)
        && installed(t.model_id)
    {
        return Some(t.model_id);
    }
    ["balanced", "quality", "fast"]
        .into_iter()
        .filter_map(tier)
        .find(|t| installed(t.model_id))
        .map(|t| t.model_id)
}

/// One line of the model menu of a project.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelChoice {
    pub tier: String,
    pub label: String,
    pub model_id: String,
    pub name: String,
    pub installed: bool,
    pub size_mb: Option<u64>,
    /// Where it would run (« carte graphique », « processeur »…).
    pub placement: Option<String>,
    /// Rough duration of a new synthesis, in minutes.
    pub minutes: Option<u32>,
    /// The model the project uses now.
    pub selected: bool,
}

/// LLM calls of a synthesis: grouping, ≤ 4 chapters, 3 final calls, plus
/// one extraction per source still to read.
pub fn synthesis_calls(sources_to_read: usize) -> usize {
    8 + sources_to_read
}

/// Rough minutes for `calls` calls of about 2 500 prompt tokens and 500
/// answer tokens (typical speeds of llama.cpp for these sizes).
pub fn estimate_minutes(model_id: &str, placement: Placement, calls: usize) -> u32 {
    let size = if model_id.contains("9b") {
        2
    } else if model_id.contains("4b") {
        1
    } else {
        0
    };
    // (prompt tokens/s, answer tokens/s)
    let (pp, tg): (f32, f32) = match (placement, size) {
        (Placement::Gpu, 0) => (2000.0, 70.0),
        (Placement::Gpu, 1) => (1200.0, 45.0),
        (Placement::Gpu, _) => (600.0, 25.0),
        (Placement::Hybrid { .. }, 0) => (500.0, 30.0),
        (Placement::Hybrid { .. }, 1) => (300.0, 18.0),
        (Placement::Hybrid { .. }, _) => (150.0, 8.0),
        (_, 0) => (150.0, 18.0),
        (_, 1) => (70.0, 9.0),
        (_, _) => (30.0, 4.0),
    };
    let per_call = 2500.0 / pp + 500.0 / tg + 2.0;
    let seconds = 15.0 + per_call * calls as f32;
    (seconds / 60.0).ceil().max(1.0) as u32
}

/// Where the frames of a source come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrameSource {
    Youtube { url: String },
    File { path: PathBuf },
}

const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "mov", "avi", "webm", "m4v", "wmv", "flv"];

fn is_video_file(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
}

/// The video a source can give frames from (`None`: audio, document).
pub fn frame_source(store: &Store, source: &ProjectSource) -> Option<FrameSource> {
    match &source.input {
        SourceInput::Youtube { url } => Some(FrameSource::Youtube { url: url.clone() }),
        SourceInput::Media { path } if is_video_file(path) => Some(FrameSource::File {
            path: PathBuf::from(path),
        }),
        SourceInput::Transcript { transcript_id } => {
            let item = store.item(transcript_id).ok().flatten()?;
            match item.source {
                ta_core::transcript::SourceKind::Url { url }
                    if ta_media::validate_youtube_url(&url).is_ok() =>
                {
                    Some(FrameSource::Youtube { url })
                }
                ta_core::transcript::SourceKind::File { path } if is_video_file(&path) => {
                    Some(FrameSource::File {
                        path: PathBuf::from(path),
                    })
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// `<source>-<seconds>.jpg` (ids are made of `[a-z0-9-]`).
pub fn frame_file_name(source_id: &str, t: f64) -> String {
    let id: String = source_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    format!("{id}-{}.jpg", t.max(0.0).round() as u64)
}

/// A frame file name given by the interface: a bare `*.jpg` name.
pub fn valid_frame_name(name: &str) -> bool {
    name.ends_with(".jpg")
        && name.len() <= 120
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
        && !name.starts_with('.')
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 (for a `data:` URL).
pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// What « Par source » shows for one source.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SourceNotes {
    pub source_id: String,
    pub title: String,
    pub overview: String,
    pub themes: Vec<Theme>,
}

/// The overview of a source: its transcript summary or document digest.
pub fn overview_of(store: &Store, source: &ProjectSource) -> String {
    if let Some(tid) = &source.transcript_id {
        return store
            .get(tid)
            .ok()
            .flatten()
            .and_then(|t| t.transcript.summary)
            .map(|s| s.overview)
            .unwrap_or_default();
    }
    source
        .document_id
        .as_deref()
        .and_then(|d| store.document(d).ok().flatten())
        .and_then(|d| d.digest)
        .map(|d| d.overview)
        .unwrap_or_default()
}

impl ProjectManager {
    /// The model tier stored for a project.
    pub(super) fn tier_of(&self, store: &Store, project_id: &str) -> Option<String> {
        store.project_prefs(project_id).ok().and_then(|p| p.model)
    }

    /// Changes the user's choices and tells the interface.
    fn prefs(
        &self,
        project_id: &str,
        change: impl FnOnce(&mut ProjectPrefs),
    ) -> Result<ProjectPrefs, String> {
        let prefs = self
            .store()?
            .update_project_prefs(project_id, change)
            .map_err(store_error)?;
        self.changed(project_id);
        Ok(prefs)
    }

    /// « Essentiel / Important / Bon à savoir » of a chapter (`None`: the
    /// generated level). Shown at once, nothing is generated again.
    pub fn set_level(
        &self,
        project_id: &str,
        chapter_id: &str,
        level: Option<Level>,
    ) -> Result<ProjectPrefs, String> {
        self.prefs(project_id, |p| match level {
            Some(l) => {
                p.levels.insert(chapter_id.to_owned(), l);
            }
            None => {
                p.levels.remove(chapter_id);
            }
        })
    }

    pub fn set_checked(
        &self,
        project_id: &str,
        item_id: &str,
        checked: bool,
    ) -> Result<ProjectPrefs, String> {
        self.prefs(project_id, |p| {
            p.checked.retain(|i| i != item_id);
            if checked {
                p.checked.push(item_id.to_owned());
            }
        })
    }

    /// The model tier of the project (`None`: automatic). Used from the
    /// next generation (« Régénérer »).
    pub fn set_model(
        &self,
        project_id: &str,
        tier_id: Option<&str>,
    ) -> Result<ProjectPrefs, String> {
        if let Some(t) = tier_id
            && tier(t).is_none()
        {
            return Err(format!("Modèle inconnu : {t}."));
        }
        self.prefs(project_id, |p| p.model = tier_id.map(str::to_owned))
    }

    /// The model menu of a project.
    pub fn models(&self, project_id: &str) -> Result<Vec<ModelChoice>, String> {
        let store = self.store()?;
        let detail = store
            .project(project_id)
            .map_err(store_error)?
            .ok_or("Ce projet n'existe plus.")?;
        let to_read = detail
            .sources
            .iter()
            .filter(|s| s.status != ta_store::SourceStatus::Ready)
            .count();
        let backend = &self.inner.backend;
        let planned: Vec<_> = TIERS
            .iter()
            .map(|t| (t, backend.plan_model(t.model_id)))
            .collect();
        let installed = |id: &str| planned.iter().any(|(t, p)| t.model_id == id && p.is_ok());
        let current = resolve_model(detail.prefs.model.as_deref(), &installed);
        let catalog = crate::models::catalog().ok();
        Ok(planned
            .iter()
            .map(|(t, plan)| {
                let entry = catalog.and_then(|c| c.get(t.model_id));
                let placement = plan.as_ref().ok().map(|p| {
                    p.launch
                        .as_ref()
                        .map(|l| l.placement.placement)
                        .unwrap_or(Placement::Gpu)
                });
                ModelChoice {
                    tier: t.id.into(),
                    label: t.label.into(),
                    model_id: t.model_id.into(),
                    name: entry
                        .map(|e| e.name.clone())
                        .unwrap_or_else(|| t.model_id.into()),
                    installed: plan.is_ok(),
                    size_mb: entry.and_then(|e| e.size_mb()),
                    placement: plan.as_ref().ok().map(|p| p.placement.clone()),
                    minutes: placement
                        .map(|p| estimate_minutes(t.model_id, p, synthesis_calls(to_read))),
                    selected: current == Some(t.model_id),
                }
            })
            .collect())
    }

    /// Folder of the frames of a project.
    pub fn frames_dir(&self, project_id: &str) -> Option<PathBuf> {
        self.inner.backend.frames_dir(project_id)
    }

    /// A frame for the moment: kept when already saved, else captured.
    pub(super) fn frame_at(
        &self,
        store: &Store,
        project_id: &str,
        source: &ProjectSource,
        t: f64,
    ) -> Option<Figure> {
        let video = frame_source(store, source)?;
        let dir = self.frames_dir(project_id)?;
        let file = frame_file_name(&source.id, t);
        let path = dir.join(&file);
        if !path.is_file()
            && let Err(e) = self
                .inner
                .backend
                .capture_frame(&video, t, &path, &self.cancel_token())
        {
            eprintln!("projects: no frame for {} at {t}: {e}", source.id);
            return None;
        }
        Some(Figure {
            source_id: source.id.clone(),
            t,
            file,
        })
    }

    /// Frames of the « Essentiel » and « Important » chapters: the first
    /// cited moment that gives one (two tries per chapter).
    pub(super) fn attach_frames(
        &self,
        store: &Store,
        project_id: &str,
        course: &mut Course,
        sources: &[ProjectSource],
    ) {
        for chapter in course
            .chapters
            .iter_mut()
            .filter(|c| c.level != Level::Bonus)
        {
            if self.cancel_token().is_cancelled() {
                return;
            }
            for moment in chapter.moments.iter().take(2) {
                let Some(ta_core::project::Anchor::Time { t }) = moment.anchor else {
                    continue;
                };
                let Some(source) = sources.iter().find(|s| s.id == moment.source_id) else {
                    continue;
                };
                if let Some(f) = self.frame_at(store, project_id, source, t) {
                    chapter.figure = Some(f);
                    break;
                }
            }
        }
    }

    /// « changer »: the next cited moment of the chapter that gives a
    /// frame (blocking: may download a few seconds of video).
    pub fn change_figure(
        &self,
        project_id: &str,
        chapter_id: &str,
    ) -> Result<ProjectPrefs, String> {
        let store = self.store()?;
        let detail = store
            .project(project_id)
            .map_err(store_error)?
            .ok_or("Ce projet n'existe plus.")?;
        let course = detail
            .synthesis
            .as_ref()
            .and_then(|s| s.course.as_ref())
            .ok_or("Ce projet n'a pas encore de fiche.")?;
        let chapter = course
            .chapters
            .iter()
            .find(|c| c.id == chapter_id)
            .ok_or("Chapitre introuvable.")?;
        let moments: Vec<(String, f64)> = chapter
            .moments
            .iter()
            .filter_map(|m| match m.anchor {
                Some(ta_core::project::Anchor::Time { t }) => Some((m.source_id.clone(), t)),
                _ => None,
            })
            .collect();
        if moments.is_empty() {
            return Err("Ce chapitre ne cite aucun moment de vidéo.".into());
        }
        let current = course.figure_of(chapter, &detail.prefs);
        let start = current
            .and_then(|f| {
                moments
                    .iter()
                    .position(|(s, t)| s == &f.source_id && (t - f.t).abs() < 0.5)
            })
            .map(|i| i + 1)
            .unwrap_or(0);
        for k in 0..moments.len() {
            let (source_id, t) = &moments[(start + k) % moments.len()];
            let Some(source) = detail.sources.iter().find(|s| &s.id == source_id) else {
                continue;
            };
            if current.is_some_and(|f| &f.source_id == source_id && (f.t - t).abs() < 0.5)
                && moments.len() > 1
            {
                continue;
            }
            if let Some(f) = self.frame_at(&store, project_id, source, *t) {
                return self.prefs(project_id, |p| {
                    p.figures.insert(chapter_id.to_owned(), FigureChoice::At(f));
                });
            }
        }
        Err("Aucune capture n'a pu être prise pour ce chapitre.".into())
    }

    /// « retirer ».
    pub fn remove_figure(
        &self,
        project_id: &str,
        chapter_id: &str,
    ) -> Result<ProjectPrefs, String> {
        self.prefs(project_id, |p| {
            p.figures
                .insert(chapter_id.to_owned(), FigureChoice::Removed);
        })
    }

    /// A saved frame as a `data:` URL (`None` when missing).
    pub fn frame_data(&self, project_id: &str, file: &str) -> Result<Option<String>, String> {
        if !valid_frame_name(file) {
            return Err("Nom d'image invalide.".into());
        }
        let Some(dir) = self.frames_dir(project_id) else {
            return Ok(None);
        };
        Ok(std::fs::read(dir.join(file))
            .ok()
            .map(|b| format!("data:image/jpeg;base64,{}", base64(&b))))
    }

    /// « Par source »: the summary and the ideas of each ready source.
    pub fn source_notes(&self, project_id: &str) -> Result<Vec<SourceNotes>, String> {
        let store = self.store()?;
        Ok(store
            .project_material(project_id)
            .map_err(store_error)?
            .into_iter()
            .map(|m| {
                let overview = m
                    .extract
                    .as_ref()
                    .map(|e| e.overview.clone())
                    .filter(|o| !o.is_empty())
                    .unwrap_or_else(|| overview_of(&store, &m.source));
                SourceNotes {
                    source_id: m.source.id.clone(),
                    title: m.source.title.clone(),
                    overview,
                    themes: m.themes,
                }
            })
            .collect())
    }
}

/// The sheet in Markdown, with its images copied next to it.
pub fn write_markdown(
    manager: &ProjectManager,
    project_id: &str,
    path: &Path,
) -> Result<(), String> {
    let store = manager.store()?;
    let detail = store
        .project(project_id)
        .map_err(store_error)?
        .ok_or("Ce projet n'existe plus.")?;
    let synthesis = detail
        .synthesis
        .as_ref()
        .ok_or("Ce projet n'a pas encore de synthèse.")?;
    let course = synthesis
        .course
        .as_ref()
        .ok_or("Régénérez la synthèse pour obtenir la fiche de cours.")?;
    let sources: Vec<ta_export::course::SheetSource> =
        crate::notion::report_sources(&store, &detail.sources)
            .into_iter()
            .map(|s| ta_export::course::SheetSource {
                id: s.id,
                title: s.title,
                url: s.url,
            })
            .collect();
    // Images: `<name>_images/` next to the file.
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "fiche".into());
    let folder = format!("{stem}_images");
    let frames = manager.frames_dir(project_id);
    let figures: Vec<&Figure> = course
        .chapters
        .iter()
        .filter_map(|c| course.figure_of(c, &detail.prefs))
        .collect();
    let mut copied = false;
    if let (Some(frames), Some(dir)) = (&frames, path.parent())
        && !figures.is_empty()
    {
        let target = dir.join(&folder);
        for f in &figures {
            let from = frames.join(&f.file);
            if from.is_file() && std::fs::create_dir_all(&target).is_ok() {
                copied |= std::fs::copy(&from, target.join(&f.file)).is_ok();
            }
        }
    }
    let date = crate::notion::format_date(&synthesis.generated_at, "fr");
    let text = ta_export::course::markdown(
        &detail.project.title,
        course,
        &detail.prefs,
        &sources,
        copied.then_some(folder.as_str()),
        &date,
    );
    std::fs::write(path, text).map_err(|e| format!("Impossible d'écrire {} : {e}", path.display()))
}

// --- Commands ----------------------------------------------------------------

use tauri::{AppHandle, Manager, State};

#[tauri::command]
pub fn project_set_level(
    state: State<'_, ProjectManager>,
    id: String,
    chapter_id: String,
    level: Option<Level>,
) -> Result<ProjectPrefs, String> {
    state.set_level(&id, &chapter_id, level)
}

#[tauri::command]
pub fn project_set_checked(
    state: State<'_, ProjectManager>,
    id: String,
    item_id: String,
    checked: bool,
) -> Result<ProjectPrefs, String> {
    state.set_checked(&id, &item_id, checked)
}

#[tauri::command]
pub fn project_set_model(
    state: State<'_, ProjectManager>,
    id: String,
    tier: Option<String>,
) -> Result<ProjectPrefs, String> {
    state.set_model(&id, tier.as_deref())
}

#[tauri::command]
pub async fn project_models(
    state: State<'_, ProjectManager>,
    id: String,
) -> Result<Vec<ModelChoice>, String> {
    let manager = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || manager.models(&id))
        .await
        .map_err(|e| e.to_string())?
}

/// « changer » (may download a few seconds of the video).
#[tauri::command]
pub async fn project_change_figure(
    state: State<'_, ProjectManager>,
    id: String,
    chapter_id: String,
) -> Result<ProjectPrefs, String> {
    let manager = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || manager.change_figure(&id, &chapter_id))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn project_remove_figure(
    state: State<'_, ProjectManager>,
    id: String,
    chapter_id: String,
) -> Result<ProjectPrefs, String> {
    state.remove_figure(&id, &chapter_id)
}

#[tauri::command]
pub fn project_frame(
    state: State<'_, ProjectManager>,
    id: String,
    file: String,
) -> Result<Option<String>, String> {
    state.frame_data(&id, &file)
}

#[tauri::command]
pub fn project_source_notes(
    state: State<'_, ProjectManager>,
    id: String,
) -> Result<Vec<SourceNotes>, String> {
    state.source_notes(&id)
}

/// « Exporter en Markdown »: save dialog, then the `.md` and its images.
#[tauri::command]
pub async fn project_export_markdown(
    app: AppHandle,
    state: State<'_, ProjectManager>,
    id: String,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let manager = state.inner().clone();
    let title = manager
        .store()?
        .project(&id)
        .map_err(store_error)?
        .ok_or("Ce projet n'existe plus.")?
        .project
        .title;
    let mut dialog = app
        .dialog()
        .file()
        .set_title("Exporter la fiche")
        .set_file_name(ta_export::course::file_name(&title))
        .add_filter("Markdown", &["md"]);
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
        write_markdown(&manager, &id, &path)?;
        Ok(Some(path.to_string_lossy().into_owned()))
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_project_model_falls_back_to_the_best_installed_one() {
        let only = |ids: &'static [&'static str]| move |id: &str| ids.contains(&id);
        let all = only(&[
            "qwen3.5-2b-q4_k_m",
            "qwen3.5-4b-q4_k_m",
            "qwen3.5-9b-q4_k_m",
        ]);
        assert_eq!(resolve_model(None, &all), Some("qwen3.5-4b-q4_k_m"));
        assert_eq!(
            resolve_model(Some("quality"), &all),
            Some("qwen3.5-9b-q4_k_m")
        );
        let small = only(&["qwen3.5-2b-q4_k_m"]);
        assert_eq!(
            resolve_model(Some("quality"), &small),
            Some("qwen3.5-2b-q4_k_m")
        );
        let big = only(&["qwen3.5-9b-q4_k_m", "qwen3.5-2b-q4_k_m"]);
        assert_eq!(resolve_model(None, &big), Some("qwen3.5-9b-q4_k_m"));
        assert_eq!(resolve_model(None, &only(&[])), None);
        assert_eq!(resolve_model(Some("nope"), &all), Some("qwen3.5-4b-q4_k_m"));
    }

    #[test]
    fn durations_grow_with_size_and_cpu() {
        let gpu4 = estimate_minutes("qwen3.5-4b-q4_k_m", Placement::Gpu, 10);
        let hybrid9 = estimate_minutes(
            "qwen3.5-9b-q4_k_m",
            Placement::Hybrid { gpu_layers: 20 },
            10,
        );
        let cpu9 = estimate_minutes("qwen3.5-9b-q4_k_m", Placement::Cpu, 10);
        assert!((1..=5).contains(&gpu4), "{gpu4}");
        assert!(gpu4 < hybrid9 && hybrid9 < cpu9, "{gpu4} {hybrid9} {cpu9}");
        assert_eq!(synthesis_calls(2), 10);
    }

    #[test]
    fn frame_names_and_base64() {
        assert_eq!(frame_file_name("ps-abc", 388.4), "ps-abc-388.jpg");
        assert!(valid_frame_name("ps-abc-388.jpg"));
        assert!(!valid_frame_name("../x.jpg"));
        assert!(!valid_frame_name("a/b.jpg"));
        assert!(!valid_frame_name("a.png"));
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(base64(&[0xFF, 0xD8, 0xFF]), "/9j/");
        assert!(is_video_file("C:\\v\\cours.MP4"));
        assert!(!is_video_file("/a/podcast.mp3"));
    }
}
