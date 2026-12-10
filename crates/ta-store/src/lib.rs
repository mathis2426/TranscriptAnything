//! The transcript library: SQLite (WAL) with versioned migrations and an
//! accent-insensitive FTS5 index over segment text (ADR-007).
//!
//! A [`Store`] holds one connection behind a mutex: it is `Send + Sync` and
//! can be shared (`Arc<Store>`) between Tauri commands and worker threads.
//! Every call is short (one transaction); none touches the network.
//!
//! What is stored for a [`Transcript`]: its metadata in columns (title,
//! origin, source, dates, duration), speakers / chapters / summary as JSON,
//! and one row per segment with its displayed text (cleaned layer) indexed by
//! FTS5 and the whole `Segment` (words, edits) as JSON. Audio is never stored
//! here: only an optional reference to a retained file.

mod projects;
mod schema;
mod search;
pub mod time;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use ta_core::lang::LanguageProfile;
use ta_core::transcript::{Segment, SourceKind, SpeakerId, Summary, Transcript};

pub use projects::{
    DocumentChunk, DocumentHit, DocumentItem, DocumentKind, NewDocument, ProjectDetail,
    ProjectItem, ProjectSource, SourceInput, SourceMaterial, SourceStatus, StoredDocument,
};
pub use schema::SCHEMA_VERSION;
pub use search::{Highlight, fts_query};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("base de données : {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("données illisibles : {0}")]
    Json(#[from] serde_json::Error),
    #[error("fichier : {0}")]
    Io(#[from] std::io::Error),
    #[error("transcription introuvable : {0}")]
    NotFound(String),
    #[error("le titre ne peut pas être vide")]
    EmptyTitle,
    #[error(
        "la bibliothèque a été créée par une version plus récente de l'application (schéma {found}, pris en charge : {supported})"
    )]
    FutureSchema { found: u32, supported: u32 },
}

pub type Result<T> = std::result::Result<T, Error>;

/// How a transcript entered the library.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Dictation,
    /// File or URL (YouTube) import.
    Import,
    Meeting,
}

impl Origin {
    pub const ALL: [Origin; 3] = [Origin::Dictation, Origin::Import, Origin::Meeting];

    pub fn as_str(self) -> &'static str {
        match self {
            Origin::Dictation => "dictation",
            Origin::Import => "import",
            Origin::Meeting => "meeting",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Origin::ALL.into_iter().find(|o| o.as_str() == s)
    }

    /// The natural origin of a source (files and URLs are imports).
    pub fn of_source(source: &SourceKind) -> Self {
        match source {
            SourceKind::Meeting => Origin::Meeting,
            SourceKind::Dictation => Origin::Dictation,
            SourceKind::File { .. } | SourceKind::Url { .. } => Origin::Import,
        }
    }
}

/// A library entry as shown in lists (no segments).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LibraryItem {
    pub id: String,
    pub title: String,
    pub origin: Origin,
    pub source: SourceKind,
    /// RFC 3339.
    pub created_at: String,
    /// Seconds.
    pub duration: f64,
    pub profile: LanguageProfile,
    pub segment_count: u32,
    pub speaker_count: u32,
    pub has_summary: bool,
    /// An audio file is retained for this transcript.
    pub has_audio: bool,
    /// First characters of the text.
    pub preview: String,
}

/// A whole stored transcript.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredTranscript {
    pub item: LibraryItem,
    pub transcript: Transcript,
    pub audio_path: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    #[default]
    Newest,
    Oldest,
    /// Alphabetical, case-insensitive.
    Title,
    Longest,
}

impl SortOrder {
    fn sql(self) -> &'static str {
        match self {
            SortOrder::Newest => "created_ms DESC, pk DESC",
            SortOrder::Oldest => "created_ms ASC, pk ASC",
            SortOrder::Title => "title COLLATE NOCASE ASC, created_ms DESC",
            SortOrder::Longest => "duration DESC, created_ms DESC",
        }
    }
}

pub const DEFAULT_PAGE_SIZE: u32 = 50;
pub const MAX_PAGE_SIZE: u32 = 500;

fn default_limit() -> u32 {
    DEFAULT_PAGE_SIZE
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    pub origin: Option<Origin>,
    #[serde(default)]
    pub sort: SortOrder,
    #[serde(default = "default_limit")]
    pub limit: u32,
    #[serde(default)]
    pub offset: u32,
}

impl Default for ListQuery {
    fn default() -> Self {
        Self {
            origin: None,
            sort: SortOrder::default(),
            limit: DEFAULT_PAGE_SIZE,
            offset: 0,
        }
    }
}

/// Number of entries per origin (filter chips).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OriginCounts {
    pub all: u32,
    pub dictation: u32,
    pub import: u32,
    pub meeting: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page {
    pub items: Vec<LibraryItem>,
    /// Entries matching the filter (all pages).
    pub total: u32,
    pub offset: u32,
    pub limit: u32,
    pub counts: OriginCounts,
}

fn default_search_limit() -> u32 {
    20
}

fn default_hits() -> u32 {
    3
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    /// What the user typed (words are prefix-matched, accents ignored).
    pub text: String,
    #[serde(default)]
    pub origin: Option<Origin>,
    /// Maximum number of transcripts.
    #[serde(default = "default_search_limit")]
    pub limit: u32,
    /// Maximum number of matching segments returned per transcript.
    #[serde(default = "default_hits")]
    pub hits_per_item: u32,
}

impl SearchQuery {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            origin: None,
            limit: default_search_limit(),
            hits_per_item: default_hits(),
        }
    }
}

/// A matching segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SegmentHit {
    /// Position in `Transcript::segments`.
    pub index: u32,
    pub segment_id: u64,
    pub t0: Option<f64>,
    pub speaker: Option<SpeakerId>,
    /// Excerpt around the match (`…` where cut).
    pub snippet: String,
    pub highlights: Vec<Highlight>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchResult {
    pub item: LibraryItem,
    /// Matches in the title (empty when only the text matches).
    pub title_highlights: Vec<Highlight>,
    /// Number of matching segments.
    pub hit_count: u32,
    pub hits: Vec<SegmentHit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteOutcome {
    pub deleted: bool,
    /// The retained audio file was erased.
    pub audio_removed: bool,
}

/// A new transcript id (`tr-` + time + counter, unique within the library).
pub fn new_transcript_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("tr-{nanos:x}-{:x}{n:x}", std::process::id())
}

const PREVIEW_CHARS: usize = 200;

/// Displayed text of a segment: the cleaned layer (verbatim when no edits).
pub fn segment_text(segment: &Segment) -> String {
    search::sanitize(&segment.clean())
}

fn preview_of(texts: &[String]) -> String {
    let mut out = String::new();
    for t in texts.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(t);
        if out.chars().count() >= PREVIEW_CHARS {
            break;
        }
    }
    if out.chars().count() > PREVIEW_CHARS {
        out = out.chars().take(PREVIEW_CHARS - 1).collect::<String>();
        out = out.trim_end().to_string() + "…";
    }
    out
}

const ITEM_COLUMNS: &str = "id, title, origin, source, created_at, duration, profile, segment_count, \
     json_array_length(speakers), summary IS NOT NULL, audio_path IS NOT NULL, preview";

fn item_from_row(row: &Row<'_>) -> rusqlite::Result<LibraryItem> {
    let json_col = |i: usize| -> rusqlite::Result<String> { row.get(i) };
    let decode = |i: usize, s: String| {
        rusqlite::Error::FromSqlConversionFailure(
            i,
            rusqlite::types::Type::Text,
            format!("invalid JSON: {s}").into(),
        )
    };
    let source_raw = json_col(3)?;
    let profile_raw = json_col(6)?;
    let origin: String = row.get(2)?;
    Ok(LibraryItem {
        id: row.get(0)?,
        title: row.get(1)?,
        origin: Origin::parse(&origin).unwrap_or(Origin::Import),
        source: serde_json::from_str(&source_raw).map_err(|_| decode(3, source_raw))?,
        created_at: row.get(4)?,
        duration: row.get(5)?,
        profile: serde_json::from_str(&profile_raw).map_err(|_| decode(6, profile_raw))?,
        segment_count: row.get(7)?,
        speaker_count: row.get(8)?,
        has_summary: row.get(9)?,
        has_audio: row.get(10)?,
        preview: row.get(11)?,
    })
}

/// The library database.
pub struct Store {
    conn: Mutex<Connection>,
    audio_dir: Option<PathBuf>,
}

impl Store {
    /// Opens (or creates) the database at `path`, in WAL mode, and applies the
    /// migrations. The parent directory is created if needed.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
        {
            std::fs::create_dir_all(dir)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    /// A private in-memory database (tests, browser-less tools).
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", true)?;
        // Deleted content is overwritten with zeros in the database file.
        conn.pragma_update(None, "secure_delete", true)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        schema::migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
            audio_dir: None,
        })
    }

    /// Directory of the audio files retained by the app. Only files inside it
    /// are erased with their transcript: an audio path elsewhere (the user's
    /// own imported file) is never touched.
    pub fn with_audio_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.audio_dir = Some(dir.into());
        self
    }

    pub fn audio_dir(&self) -> Option<&Path> {
        self.audio_dir.as_deref()
    }

    fn conn(&self) -> MutexGuard<'_, Connection> {
        // A panic while holding the lock leaves a usable connection behind.
        self.conn.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn schema_version(&self) -> Result<u32> {
        schema::version(&self.conn())
    }

    /// Saves `transcript` (replacing any entry with the same id, whose
    /// retained audio reference is kept) and returns its list entry.
    pub fn save(&self, transcript: &Transcript, origin: Origin) -> Result<LibraryItem> {
        let texts: Vec<String> = transcript.segments.iter().map(segment_text).collect();
        let created_ms =
            time::parse_rfc3339_ms(&transcript.created_at).unwrap_or_else(time::now_ms);
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let pk: i64 = tx.query_row(
            "INSERT INTO transcripts (id, title, origin, source, created_at, created_ms, updated_ms,
                 duration, profile, speakers, chapters, summary, segment_count, preview,
                 provenance)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT (id) DO UPDATE SET
                 title = excluded.title, origin = excluded.origin, source = excluded.source,
                 created_at = excluded.created_at, created_ms = excluded.created_ms,
                 updated_ms = excluded.updated_ms, duration = excluded.duration,
                 profile = excluded.profile, speakers = excluded.speakers,
                 chapters = excluded.chapters, summary = excluded.summary,
                 segment_count = excluded.segment_count, preview = excluded.preview,
                 provenance = excluded.provenance
             RETURNING pk",
            params![
                transcript.id,
                transcript.title,
                origin.as_str(),
                serde_json::to_string(&transcript.source)?,
                transcript.created_at,
                created_ms,
                time::now_ms(),
                transcript.duration,
                serde_json::to_string(&transcript.profile)?,
                serde_json::to_string(&transcript.speakers)?,
                serde_json::to_string(&transcript.chapters)?,
                transcript
                    .summary
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                transcript.segments.len() as i64,
                preview_of(&texts),
                transcript
                    .provenance
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
            ],
            |r| r.get(0),
        )?;
        tx.execute("DELETE FROM segments WHERE transcript_pk = ?1", [pk])?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO segments (transcript_pk, idx, segment_id, t0, t1, speaker, text, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?;
            for (idx, (segment, text)) in transcript.segments.iter().zip(&texts).enumerate() {
                insert.execute(params![
                    pk,
                    idx as i64,
                    segment.id as i64,
                    segment.t0(),
                    segment.t1(),
                    segment.speaker.map(|s| s.0),
                    text,
                    serde_json::to_string(segment)?,
                ])?;
            }
        }
        let item = Self::item_in(&tx, &transcript.id)?
            .ok_or_else(|| Error::NotFound(transcript.id.clone()))?;
        tx.commit()?;
        Ok(item)
    }

    /// Replaces (or clears) the summary of a transcript; returns its list
    /// entry (`has_summary` updated).
    pub fn set_summary(&self, id: &str, summary: Option<&Summary>) -> Result<LibraryItem> {
        let json = summary.map(serde_json::to_string).transpose()?;
        let conn = self.conn();
        let n = conn.execute(
            "UPDATE transcripts SET summary = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, json, time::now_ms()],
        )?;
        if n == 0 {
            return Err(Error::NotFound(id.into()));
        }
        Self::item_in(&conn, id)?.ok_or_else(|| Error::NotFound(id.into()))
    }

    /// Records (or clears) the retained audio file of a transcript.
    pub fn set_audio_path(&self, id: &str, path: Option<&Path>) -> Result<()> {
        let path = path.map(|p| p.to_string_lossy().into_owned());
        let n = self.conn().execute(
            "UPDATE transcripts SET audio_path = ?2 WHERE id = ?1",
            params![id, path],
        )?;
        if n == 0 {
            return Err(Error::NotFound(id.into()));
        }
        Ok(())
    }

    fn item_in(conn: &Connection, id: &str) -> Result<Option<LibraryItem>> {
        Ok(conn
            .query_row(
                &format!("SELECT {ITEM_COLUMNS} FROM transcripts WHERE id = ?1"),
                [id],
                item_from_row,
            )
            .optional()?)
    }

    pub fn item(&self, id: &str) -> Result<Option<LibraryItem>> {
        Self::item_in(&self.conn(), id)
    }

    /// The whole transcript, as it was saved.
    pub fn get(&self, id: &str) -> Result<Option<StoredTranscript>> {
        let conn = self.conn();
        let Some(item) = Self::item_in(&conn, id)? else {
            return Ok(None);
        };
        let (pk, speakers, chapters, summary, audio_path, provenance): (
            i64,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
        ) = conn.query_row(
            "SELECT pk, speakers, chapters, summary, audio_path, provenance
             FROM transcripts WHERE id = ?1",
            [id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )?;
        let mut stmt =
            conn.prepare("SELECT data FROM segments WHERE transcript_pk = ?1 ORDER BY idx")?;
        let segments = stmt
            .query_map([pk], |r| r.get::<_, String>(0))?
            .map(|data| Ok(serde_json::from_str::<Segment>(&data?)?))
            .collect::<Result<Vec<_>>>()?;
        let transcript = Transcript {
            id: item.id.clone(),
            title: item.title.clone(),
            source: item.source.clone(),
            created_at: item.created_at.clone(),
            duration: item.duration,
            profile: item.profile.clone(),
            speakers: serde_json::from_str(&speakers)?,
            segments,
            chapters: serde_json::from_str(&chapters)?,
            summary: summary.map(|s| serde_json::from_str(&s)).transpose()?,
            // An unreadable provenance (newer build) is not worth failing.
            provenance: provenance.and_then(|p| serde_json::from_str(&p).ok()),
        };
        Ok(Some(StoredTranscript {
            item,
            transcript,
            audio_path,
        }))
    }

    fn counts_in(conn: &Connection) -> Result<OriginCounts> {
        let mut counts = OriginCounts::default();
        let mut stmt = conn.prepare("SELECT origin, COUNT(*) FROM transcripts GROUP BY origin")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))?;
        for row in rows {
            let (origin, n) = row?;
            counts.all += n;
            match Origin::parse(&origin) {
                Some(Origin::Dictation) => counts.dictation += n,
                Some(Origin::Import) => counts.import += n,
                Some(Origin::Meeting) => counts.meeting += n,
                None => {}
            }
        }
        Ok(counts)
    }

    /// One page of entries, filtered by origin and sorted.
    pub fn list(&self, query: &ListQuery) -> Result<Page> {
        let limit = query.limit.clamp(1, MAX_PAGE_SIZE);
        let origin = query.origin.map(Origin::as_str);
        let conn = self.conn();
        let total: u32 = conn.query_row(
            "SELECT COUNT(*) FROM transcripts WHERE (?1 IS NULL OR origin = ?1)",
            [origin],
            |r| r.get(0),
        )?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {ITEM_COLUMNS} FROM transcripts WHERE (?1 IS NULL OR origin = ?1)
             ORDER BY {} LIMIT ?2 OFFSET ?3",
            query.sort.sql()
        ))?;
        let items = stmt
            .query_map(params![origin, limit, query.offset], item_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Page {
            items,
            total,
            offset: query.offset,
            limit,
            counts: Self::counts_in(&conn)?,
        })
    }

    /// Full-text search over titles and segment text. Results are ranked:
    /// title matches first, then by best segment relevance (BM25).
    pub fn search(&self, query: &SearchQuery) -> Result<Vec<SearchResult>> {
        let Some(fts) = fts_query(&query.text) else {
            return Ok(Vec::new());
        };
        let conn = self.conn();
        // pk -> (title matched, best segment rank, matching segments)
        let mut found = std::collections::HashMap::<i64, (bool, f64, u32)>::new();
        {
            // bm25() cannot be aggregated in SQL: group the matches here.
            let mut stmt = conn.prepare(
                "SELECT s.transcript_pk, bm25(segments_fts)
                 FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid
                 WHERE segments_fts MATCH ?1",
            )?;
            for row in stmt.query_map([&fts], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, f64>(1)?)))? {
                let (pk, rank) = row?;
                let entry = found.entry(pk).or_insert((false, f64::INFINITY, 0));
                entry.1 = entry.1.min(rank);
                entry.2 += 1;
            }
            let mut stmt =
                conn.prepare("SELECT rowid FROM titles_fts WHERE titles_fts MATCH ?1")?;
            for pk in stmt.query_map([&fts], |r| r.get::<_, i64>(0))? {
                found.entry(pk?).or_insert((false, 0.0, 0)).0 = true;
            }
        }
        let origin = query.origin.map(Origin::as_str);
        let mut ranked: Vec<(i64, LibraryItem, bool, f64, u32, i64)> = Vec::new();
        {
            let mut stmt = conn.prepare(&format!(
                "SELECT {ITEM_COLUMNS}, created_ms FROM transcripts
                 WHERE pk = ?1 AND (?2 IS NULL OR origin = ?2)"
            ))?;
            for (pk, (title, rank, count)) in found {
                if let Some((item, created)) = stmt
                    .query_row(params![pk, origin], |r| {
                        Ok((item_from_row(r)?, r.get::<_, i64>(12)?))
                    })
                    .optional()?
                {
                    ranked.push((pk, item, title, rank, count, created));
                }
            }
        }
        ranked.sort_by(|a, b| b.2.cmp(&a.2).then(a.3.total_cmp(&b.3)).then(b.5.cmp(&a.5)));
        ranked.truncate(query.limit.clamp(1, MAX_PAGE_SIZE) as usize);

        let mut hits_stmt = conn.prepare(
            "SELECT s.idx, s.segment_id, s.t0, s.speaker,
                    snippet(segments_fts, 0, char(1), char(2), '…', 16)
             FROM segments_fts JOIN segments s ON s.id = segments_fts.rowid
             WHERE segments_fts MATCH ?1 AND s.transcript_pk = ?2
             ORDER BY s.idx LIMIT ?3",
        )?;
        let mut title_stmt = conn.prepare(
            "SELECT highlight(titles_fts, 0, char(1), char(2)) FROM titles_fts
             WHERE titles_fts MATCH ?1 AND rowid = ?2",
        )?;
        let mut results = Vec::with_capacity(ranked.len());
        for (pk, item, title_match, _, hit_count, _) in ranked {
            let hits = hits_stmt
                .query_map(params![fts, pk, query.hits_per_item], |r| {
                    let marked: String = r.get(4)?;
                    let (snippet, highlights) = search::parse_marked(&marked);
                    Ok(SegmentHit {
                        index: r.get(0)?,
                        segment_id: r.get::<_, i64>(1)? as u64,
                        t0: r.get(2)?,
                        speaker: r.get::<_, Option<u32>>(3)?.map(SpeakerId),
                        snippet,
                        highlights,
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let title_highlights = if title_match {
                title_stmt
                    .query_row(params![fts, pk], |r| r.get::<_, String>(0))
                    .optional()?
                    .map(|marked| search::parse_marked(&marked).1)
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            results.push(SearchResult {
                item,
                title_highlights,
                hit_count,
                hits,
            });
        }
        Ok(results)
    }

    /// Renames an entry (surrounding whitespace is trimmed).
    pub fn rename(&self, id: &str, title: &str) -> Result<LibraryItem> {
        let title = search::sanitize(title.trim());
        if title.trim().is_empty() {
            return Err(Error::EmptyTitle);
        }
        let conn = self.conn();
        let n = conn.execute(
            "UPDATE transcripts SET title = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, title.trim(), time::now_ms()],
        )?;
        if n == 0 {
            return Err(Error::NotFound(id.into()));
        }
        Self::item_in(&conn, id)?.ok_or_else(|| Error::NotFound(id.into()))
    }

    /// Deletes an entry for good: its rows are overwritten in the database
    /// (`secure_delete`, FTS5 `secure-delete`), the write-ahead log is
    /// checkpointed and truncated, and its retained audio file (inside the
    /// audio directory only) is overwritten then removed.
    pub fn delete(&self, id: &str) -> Result<DeleteOutcome> {
        let audio_path = {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            let Some((pk, audio_path)) = tx
                .query_row(
                    "SELECT pk, audio_path FROM transcripts WHERE id = ?1",
                    [id],
                    |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)),
                )
                .optional()?
            else {
                return Ok(DeleteOutcome {
                    deleted: false,
                    audio_removed: false,
                });
            };
            tx.execute("DELETE FROM segments WHERE transcript_pk = ?1", [pk])?;
            tx.execute("DELETE FROM transcripts WHERE pk = ?1", [pk])?;
            tx.commit()?;
            // Old pages may still sit in the WAL: fold it in and truncate it.
            // Best effort (a concurrent reader can delay it).
            let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
            audio_path
        };
        let audio_removed = match audio_path {
            Some(path) => self.erase_audio(Path::new(&path))?,
            None => false,
        };
        Ok(DeleteOutcome {
            deleted: true,
            audio_removed,
        })
    }

    /// Overwrites then removes `path` if it is a file inside the audio
    /// directory. Returns whether a file was erased.
    fn erase_audio(&self, path: &Path) -> Result<bool> {
        let Some(dir) = &self.audio_dir else {
            return Ok(false);
        };
        let (Ok(dir), Ok(file)) = (dir.canonicalize(), path.canonicalize()) else {
            return Ok(false); // Already gone, or no audio directory yet.
        };
        if !file.starts_with(&dir) || !file.is_file() {
            return Ok(false);
        }
        overwrite_with_zeros(&file)?;
        std::fs::remove_file(&file)?;
        Ok(true)
    }
}

/// Best-effort wipe before removal (SSDs may keep old blocks elsewhere).
fn overwrite_with_zeros(path: &Path) -> std::io::Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    let mut file = std::fs::OpenOptions::new().write(true).open(path)?;
    let mut left = file.metadata()?.len();
    file.seek(SeekFrom::Start(0))?;
    let zeros = [0u8; 64 * 1024];
    while left > 0 {
        let n = left.min(zeros.len() as u64) as usize;
        file.write_all(&zeros[..n])?;
        left -= n as u64;
    }
    file.sync_all()
}

#[cfg(test)]
mod projects_tests;
#[cfg(test)]
mod tests;
