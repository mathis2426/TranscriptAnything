//! After « Terminer »: both tracks of the recording go through the batch
//! pipeline of the import (`ta_pipeline::BatchJob`, same models), one after
//! the other with one ASR engine, then are merged into one transcript
//! ([`super::merge`]).
//!
//! Engines are behind [`MeetingEngines`] so the job is tested with fakes.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use ta_audio::recorder::{MIC_FILE, SYSTEM_FILE};
use ta_core::cancel::CancelToken;
use ta_core::job::JobEvent;
use ta_core::lang::LanguageProfile;
use ta_core::transcript::{SourceKind, Transcript};
use ta_core::vad::Vad;
use ta_pipeline::batch::rfc3339_utc;
use ta_pipeline::{BatchAudio, BatchConfig, BatchEngines, BatchJob, TranscriptMeta, WavAudio};

use super::merge::{EchoOptions, merge_tracks};
use super::{MeetingStep, StatusUpdate};
use crate::import::engines::{ImportModel, ImportPlan, LoadedImport, missing_message};

/// Models and engines of the transcription (the import's ones).
pub trait MeetingEngines: Send + Sync + 'static {
    fn models(&self, profile: &LanguageProfile) -> Result<(ImportPlan, Vec<ImportModel>), String>;
    fn load(&self, plan: &ImportPlan, profile: &LanguageProfile) -> Result<LoadedImport, String>;
    /// A second VAD for the second track (a batch job consumes its VAD).
    fn load_vad(
        &self,
        plan: &ImportPlan,
        profile: &LanguageProfile,
    ) -> Result<Box<dyn Vad>, String>;
}

/// A finished recording, ready to be transcribed (kept for « Réessayer »).
#[derive(Debug, Clone, PartialEq)]
pub struct Recorded {
    pub id: String,
    pub dir: PathBuf,
    pub title: String,
    pub profile: LanguageProfile,
    /// The system audio was captured (else `system.wav` is silence).
    pub system_captured: bool,
    /// RFC 3339 start of the recording.
    pub created_at: String,
}

/// How a job ended badly.
#[derive(Debug, Clone, PartialEq)]
pub enum Failure {
    Cancelled,
    Error { message: String, models: bool },
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure::Error {
            message,
            models: false,
        }
    }
}

fn cancelled(cancel: &CancelToken) -> Result<(), Failure> {
    if cancel.is_cancelled() {
        Err(Failure::Cancelled)
    } else {
        Ok(())
    }
}

/// Transcribes one track; `progress` gets its fraction and segment count.
fn transcribe_track(
    rec: &Recorded,
    path: &Path,
    engines: BatchEngines,
    cancel: &CancelToken,
    progress: Arc<dyn Fn(f32, usize) + Send + Sync>,
) -> Result<Transcript, Failure> {
    let mut audio = WavAudio::open(path).map_err(|e| {
        Failure::from(format!(
            "L'enregistrement « {} » est illisible : {e}.",
            path.display()
        ))
    })?;
    let mut segments = 0;
    let job = BatchJob::new(
        BatchConfig::new(rec.id.clone(), rec.profile.clone()),
        engines,
        move |event: JobEvent| match event {
            JobEvent::Progress { fraction, .. } => progress(fraction, segments),
            JobEvent::SegmentUpdated { .. } => {
                segments += 1;
            }
            _ => {}
        },
    );
    let meta = TranscriptMeta {
        id: rec.id.clone(),
        title: rec.title.clone(),
        source: SourceKind::Meeting,
        created_at: rec.created_at.clone(),
        chapters: Vec::new(),
    };
    let out = job.run(&mut audio, meta, cancel).map_err(|e| match e {
        ta_core::Error::Cancelled => Failure::Cancelled,
        other => Failure::from(format!("La transcription a échoué : {other}.")),
    })?;
    Ok(out.transcript)
}

/// Remaining time from the elapsed time and the done fraction.
pub use crate::import::job::eta;

/// Transcribes `rec` and merges its tracks. `update` receives status
/// changes (step, fraction, notices).
pub fn transcribe(
    rec: &Recorded,
    engines: &dyn MeetingEngines,
    cancel: &CancelToken,
    update: StatusUpdate,
) -> Result<Transcript, Failure> {
    update(&|s| {
        s.step = Some(MeetingStep::Models);
        s.fraction = None;
        s.eta_s = None;
    });
    let (plan, models) = engines.models(&rec.profile)?;
    if let Some(message) = missing_message(&models) {
        return Err(Failure::Error {
            message: format!(
                "Il manque des modèles pour transcrire en « {} » :\n{message}\nL'enregistrement est conservé : installez-les, puis cliquez sur « Réessayer ».",
                crate::engines::profile_label(&rec.profile)
            ),
            models: true,
        });
    }
    cancelled(cancel)?;
    let loaded = engines.load(&plan, &rec.profile)?;
    if let Some(n) = &loaded.notice {
        let n = n.clone();
        update(&move |s| super::add_notice(s, &n));
    }
    cancelled(cancel)?;

    let mut tracks: Vec<(MeetingStep, PathBuf)> =
        vec![(MeetingStep::TranscribeMic, rec.dir.join(MIC_FILE))];
    if rec.system_captured {
        tracks.push((MeetingStep::TranscribeSystem, rec.dir.join(SYSTEM_FILE)));
    }
    let count = tracks.len();
    let asr = Arc::clone(&loaded.engines.asr);
    let fallback = loaded.engines.fallback.clone();
    let mut first = Some(loaded.engines);
    let started = Instant::now();
    let mut results = Vec::with_capacity(count);
    for (i, (step, path)) in tracks.into_iter().enumerate() {
        let engines = match first.take() {
            Some(e) => e,
            None => BatchEngines {
                vad: engines.load_vad(&plan, &rec.profile)?,
                asr: Arc::clone(&asr),
                fallback: fallback.clone(),
            },
        };
        update(&|s| {
            s.step = Some(step);
            s.fraction = Some(i as f32 / count as f32);
        });
        let done_before = results
            .iter()
            .map(|t: &Transcript| t.segments.len())
            .sum::<usize>();
        let up = Arc::clone(&update);
        let progress = Arc::new(move |f: f32, segments: usize| {
            let overall = (i as f32 + f.clamp(0.0, 1.0)) / count as f32;
            let eta = eta(started.elapsed().as_secs_f64(), f64::from(overall));
            up(&|s| {
                s.fraction = Some(overall);
                s.eta_s = eta;
                s.segments = done_before + segments;
            });
        });
        results.push(transcribe_track(rec, &path, engines, cancel, progress)?);
    }
    cancelled(cancel)?;

    update(&|s| {
        s.step = Some(MeetingStep::Save);
        s.fraction = None;
        s.eta_s = None;
    });
    let mut results = results.into_iter();
    let (mic, provenance) = results
        .next()
        .map(|t| (t.segments, t.provenance))
        .unwrap_or_default();
    let system = results.next().map(|t| t.segments);
    // Hook: a diarizer (`ta_core::diarize::Diarizer` on `system.wav`)
    // would give the turns that split « Participants » here. `ta-diarize`
    // is a stub in v1.
    let merged = merge_tracks(mic, system, None, &EchoOptions::default());
    if merged.segments.is_empty() {
        return Err(Failure::from(
            "Aucune parole n'a été entendue dans l'enregistrement. Vérifiez que le bon micro est choisi et que le son de la réunion sort bien de cet ordinateur.".to_owned(),
        ));
    }
    if merged.echoes_removed > 0 {
        let n = merged.echoes_removed;
        update(&move |s| {
            super::add_notice(
                s,
                &format!(
                    "{n} phrase(s) entendue(s) sur les deux pistes (écho du haut-parleur ou de l'application d'appel) n'ont été gardées qu'une fois."
                ),
            )
        });
    }
    let duration = [MIC_FILE, SYSTEM_FILE]
        .iter()
        .filter_map(|f| WavAudio::open(&rec.dir.join(f)).ok()?.duration_s())
        .fold(0.0, f64::max);
    Ok(Transcript {
        id: rec.id.clone(),
        title: rec.title.clone(),
        source: SourceKind::Meeting,
        created_at: rec.created_at.clone(),
        duration,
        profile: rec.profile.clone(),
        speakers: merged.speakers,
        segments: merged.segments,
        chapters: Vec::new(),
        summary: None,
        provenance,
    })
}

/// RFC 3339 time of now (for [`Recorded::created_at`]).
pub fn now_rfc3339() -> String {
    rfc3339_utc(SystemTime::now())
}
