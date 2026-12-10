//! Projects (several sources digested into one report) and the documents
//! added to them (PDF, DOCX, text, web pages), stored as anchored chunks of
//! text indexed by FTS5.
//!
//! A project source points either to a library transcript (videos,
//! recordings) or to a document; its themes (`ta_core::project::Theme`) are
//! cached here so that adding or removing a source only re-runs the
//! project-level merge. Any change to the sources marks the project
//! synthesis `stale`.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Serialize};
use ta_core::project::{
    Anchor, ProjectPrefs, ProjectSynthesis, SourceDigest, SourceExtract, Theme,
};

use crate::search::{self, fts_query, parse_marked};
use crate::{Error, Highlight, Result, Store, time};

// --- Documents -------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentKind {
    Pdf,
    Docx,
    Text,
    Markdown,
    Web,
}

impl DocumentKind {
    pub const ALL: [DocumentKind; 5] = [
        DocumentKind::Pdf,
        DocumentKind::Docx,
        DocumentKind::Text,
        DocumentKind::Markdown,
        DocumentKind::Web,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            DocumentKind::Pdf => "pdf",
            DocumentKind::Docx => "docx",
            DocumentKind::Text => "text",
            DocumentKind::Markdown => "markdown",
            DocumentKind::Web => "web",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// A piece of a document and where it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentChunk {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<Anchor>,
    pub text: String,
}

/// A document to store.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewDocument {
    pub title: String,
    pub kind: DocumentKind,
    /// File path or URL.
    pub origin: String,
    pub page_count: Option<u32>,
    pub chunks: Vec<DocumentChunk>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentItem {
    pub id: String,
    pub title: String,
    pub kind: DocumentKind,
    pub origin: String,
    pub created_at: String,
    pub char_count: u64,
    pub page_count: Option<u32>,
    pub has_digest: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredDocument {
    pub item: DocumentItem,
    pub chunks: Vec<DocumentChunk>,
    pub digest: Option<SourceDigest>,
}

/// A document passage matching a search.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocumentHit {
    pub document: DocumentItem,
    pub chunk_idx: u32,
    pub anchor: Option<Anchor>,
    pub snippet: String,
    pub highlights: Vec<Highlight>,
}

const DOC_COLUMNS: &str = "documents.id, documents.title, documents.kind, documents.origin,
     documents.created_at, documents.char_count, documents.page_count, documents.digest IS NOT NULL";

fn document_from_row(row: &Row<'_>) -> rusqlite::Result<DocumentItem> {
    let kind: String = row.get(2)?;
    Ok(DocumentItem {
        id: row.get(0)?,
        title: row.get(1)?,
        kind: DocumentKind::parse(&kind).unwrap_or(DocumentKind::Text),
        origin: row.get(3)?,
        created_at: row.get(4)?,
        char_count: row.get::<_, i64>(5)? as u64,
        page_count: row.get(6)?,
        has_digest: row.get(7)?,
    })
}

// --- Projects --------------------------------------------------------------

/// What the user added to a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceInput {
    /// A YouTube link, transcribed (subtitles first).
    Youtube { url: String },
    /// A local audio or video file, transcribed.
    Media { path: String },
    /// A transcript already in the library.
    Transcript { transcript_id: String },
    /// A local PDF, DOCX, text or Markdown file.
    Document { path: String },
    /// A web page, downloaded when the user adds it.
    Web { url: String },
}

/// Where a source is in the project queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceStatus {
    Queued,
    /// Transcribing a video, or reading a document / page.
    Transcribing,
    /// Summarising it and grouping its points by theme.
    Summarizing,
    Ready,
    Error,
}

impl SourceStatus {
    pub const ALL: [SourceStatus; 5] = [
        SourceStatus::Queued,
        SourceStatus::Transcribing,
        SourceStatus::Summarizing,
        SourceStatus::Ready,
        SourceStatus::Error,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SourceStatus::Queued => "queued",
            SourceStatus::Transcribing => "transcribing",
            SourceStatus::Summarizing => "summarizing",
            SourceStatus::Ready => "ready",
            SourceStatus::Error => "error",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectSource {
    pub id: String,
    pub project_id: String,
    pub input: SourceInput,
    pub title: String,
    pub status: SourceStatus,
    pub error: Option<String>,
    pub transcript_id: Option<String>,
    pub document_id: Option<String>,
    pub has_themes: bool,
    /// Milliseconds since the Unix epoch.
    pub added_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectItem {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub updated_ms: i64,
    pub source_count: u32,
    pub ready_count: u32,
    pub has_synthesis: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProjectDetail {
    pub project: ProjectItem,
    pub sources: Vec<ProjectSource>,
    pub synthesis: Option<ProjectSynthesis>,
    /// Sources were added, removed or changed since the synthesis.
    pub stale: bool,
    /// The user's choices (model, chapter levels, checklist, images).
    #[serde(default)]
    pub prefs: ProjectPrefs,
}

/// A ready source with what the synthesis reads from it.
#[derive(Debug, Clone, PartialEq)]
pub struct SourceMaterial {
    pub source: ProjectSource,
    /// Ideas of the source (absent for sources read by an older version).
    pub extract: Option<SourceExtract>,
    pub themes: Vec<Theme>,
}

const PROJECT_COLUMNS: &str = "p.id, p.title, p.created_at, p.updated_ms,
     (SELECT count(*) FROM project_sources s WHERE s.project_pk = p.pk),
     (SELECT count(*) FROM project_sources s WHERE s.project_pk = p.pk AND s.status = 'ready'),
     p.synthesis IS NOT NULL";

fn project_from_row(row: &Row<'_>) -> rusqlite::Result<ProjectItem> {
    Ok(ProjectItem {
        id: row.get(0)?,
        title: row.get(1)?,
        created_at: row.get(2)?,
        updated_ms: row.get(3)?,
        source_count: row.get(4)?,
        ready_count: row.get(5)?,
        has_synthesis: row.get(6)?,
    })
}

const SOURCE_COLUMNS: &str = "s.id, p.id, s.input, s.title, s.status, s.error, s.transcript_id,
     s.document_id, s.themes IS NOT NULL, s.added_ms";

fn source_from_row(row: &Row<'_>) -> rusqlite::Result<ProjectSource> {
    let input: String = row.get(2)?;
    let status: String = row.get(4)?;
    Ok(ProjectSource {
        id: row.get(0)?,
        project_id: row.get(1)?,
        input: serde_json::from_str(&input).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, e.into())
        })?,
        title: row.get(3)?,
        status: SourceStatus::parse(&status).unwrap_or(SourceStatus::Error),
        error: row.get(5)?,
        transcript_id: row.get(6)?,
        document_id: row.get(7)?,
        has_themes: row.get(8)?,
        added_ms: row.get(9)?,
    })
}

/// A new id with a prefix (`pj-`, `ps-`, `doc-`), unique within the database.
fn new_id(prefix: &str) -> String {
    let tr = crate::new_transcript_id();
    format!("{prefix}-{}", tr.trim_start_matches("tr-"))
}

fn clean_title(title: &str) -> Result<String> {
    let title = search::sanitize(title.trim());
    let title = title.trim();
    if title.is_empty() {
        return Err(Error::EmptyTitle);
    }
    Ok(title.chars().take(300).collect())
}

fn not_found(id: &str) -> Error {
    Error::NotFound(id.to_owned())
}

impl Store {
    // --- Documents ---------------------------------------------------------

    /// Stores a document and returns its entry.
    pub fn save_document(&self, doc: &NewDocument) -> Result<DocumentItem> {
        let title = clean_title(&doc.title).unwrap_or_else(|_| "Document".to_owned());
        let id = new_id("doc");
        let now = time::now_ms();
        let char_count: usize = doc.chunks.iter().map(|c| c.text.chars().count()).sum();
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let pk: i64 = tx.query_row(
            "INSERT INTO documents (id, title, kind, origin, created_at, created_ms, char_count,
                 page_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) RETURNING pk",
            params![
                id,
                title,
                doc.kind.as_str(),
                doc.origin,
                time::format_rfc3339_ms(now),
                now,
                char_count as i64,
                doc.page_count,
            ],
            |r| r.get(0),
        )?;
        {
            let mut insert = tx.prepare(
                "INSERT INTO document_chunks (document_pk, idx, anchor, text) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (idx, chunk) in doc.chunks.iter().enumerate() {
                insert.execute(params![
                    pk,
                    idx as i64,
                    chunk
                        .anchor
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?,
                    search::sanitize(&chunk.text),
                ])?;
            }
        }
        let item = Self::document_in(&tx, &id)?.ok_or_else(|| not_found(&id))?;
        tx.commit()?;
        Ok(item)
    }

    fn document_in(conn: &Connection, id: &str) -> Result<Option<DocumentItem>> {
        Ok(conn
            .query_row(
                &format!("SELECT {DOC_COLUMNS} FROM documents WHERE id = ?1"),
                [id],
                document_from_row,
            )
            .optional()?)
    }

    pub fn document(&self, id: &str) -> Result<Option<StoredDocument>> {
        let conn = self.conn();
        let Some(item) = Self::document_in(&conn, id)? else {
            return Ok(None);
        };
        let (pk, digest): (i64, Option<String>) = conn.query_row(
            "SELECT pk, digest FROM documents WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut stmt = conn.prepare(
            "SELECT anchor, text FROM document_chunks WHERE document_pk = ?1 ORDER BY idx",
        )?;
        let rows = stmt.query_map([pk], |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut chunks = Vec::new();
        for row in rows {
            let (anchor, text) = row?;
            chunks.push(DocumentChunk {
                anchor: anchor.map(|a| serde_json::from_str(&a)).transpose()?,
                text,
            });
        }
        Ok(Some(StoredDocument {
            item,
            chunks,
            digest: digest.map(|d| serde_json::from_str(&d)).transpose()?,
        }))
    }

    pub fn set_document_digest(&self, id: &str, digest: Option<&SourceDigest>) -> Result<()> {
        let json = digest.map(serde_json::to_string).transpose()?;
        let n = self.conn().execute(
            "UPDATE documents SET digest = ?2 WHERE id = ?1",
            params![id, json],
        )?;
        if n == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }

    /// Deletes a document and its chunks (overwritten, like transcripts).
    pub fn delete_document(&self, id: &str) -> Result<bool> {
        let conn = self.conn();
        let n = conn.execute("DELETE FROM documents WHERE id = ?1", [id])?;
        Ok(n > 0)
    }

    /// Document passages matching `text` (accent-insensitive), best first.
    pub fn search_documents(&self, text: &str, limit: u32) -> Result<Vec<DocumentHit>> {
        let Some(fts) = fts_query(text) else {
            return Ok(Vec::new());
        };
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {DOC_COLUMNS}, c.idx, c.anchor,
                    snippet(document_chunks_fts, 0, char(1), char(2), '…', 16)
             FROM document_chunks_fts
             JOIN document_chunks c ON c.id = document_chunks_fts.rowid
             JOIN documents ON documents.pk = c.document_pk
             WHERE document_chunks_fts MATCH ?1
             ORDER BY bm25(document_chunks_fts) LIMIT ?2"
        ))?;
        let rows = stmt.query_map(params![fts, limit.clamp(1, 200)], |r| {
            Ok((
                document_from_row(r)?,
                r.get::<_, i64>(8)?,
                r.get::<_, Option<String>>(9)?,
                r.get::<_, String>(10)?,
            ))
        })?;
        let mut hits = Vec::new();
        for row in rows {
            let (document, idx, anchor, marked) = row?;
            let (snippet, highlights) = parse_marked(&marked);
            hits.push(DocumentHit {
                document,
                chunk_idx: idx as u32,
                anchor: anchor.map(|a| serde_json::from_str(&a)).transpose()?,
                snippet,
                highlights,
            });
        }
        Ok(hits)
    }

    // --- Projects ----------------------------------------------------------

    pub fn create_project(&self, title: &str) -> Result<ProjectItem> {
        let title = clean_title(title)?;
        let id = new_id("pj");
        let now = time::now_ms();
        let conn = self.conn();
        conn.execute(
            "INSERT INTO projects (id, title, created_at, created_ms, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![id, title, time::format_rfc3339_ms(now), now],
        )?;
        Self::project_in(&conn, &id)?.ok_or_else(|| not_found(&id))
    }

    fn project_in(conn: &Connection, id: &str) -> Result<Option<ProjectItem>> {
        Ok(conn
            .query_row(
                &format!("SELECT {PROJECT_COLUMNS} FROM projects p WHERE p.id = ?1"),
                [id],
                project_from_row,
            )
            .optional()?)
    }

    /// Projects, most recently changed first.
    pub fn list_projects(&self) -> Result<Vec<ProjectItem>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {PROJECT_COLUMNS} FROM projects p ORDER BY p.updated_ms DESC, p.pk DESC"
        ))?;
        let rows = stmt.query_map([], project_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn rename_project(&self, id: &str, title: &str) -> Result<ProjectItem> {
        let title = clean_title(title)?;
        let conn = self.conn();
        let n = conn.execute(
            "UPDATE projects SET title = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, title, time::now_ms()],
        )?;
        if n == 0 {
            return Err(not_found(id));
        }
        Self::project_in(&conn, id)?.ok_or_else(|| not_found(id))
    }

    /// Deletes a project, its sources and their documents. Library
    /// transcripts are kept (they belong to the library).
    pub fn delete_project(&self, id: &str) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM documents WHERE id IN (
                 SELECT s.document_id FROM project_sources s
                 JOIN projects p ON p.pk = s.project_pk WHERE p.id = ?1)",
            [id],
        )?;
        let n = tx.execute("DELETE FROM projects WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(n > 0)
    }

    /// A project with its sources (in the order they were added) and its
    /// synthesis.
    pub fn project(&self, id: &str) -> Result<Option<ProjectDetail>> {
        let conn = self.conn();
        let Some(project) = Self::project_in(&conn, id)? else {
            return Ok(None);
        };
        let (synthesis, stale, prefs): (Option<String>, bool, Option<String>) = conn.query_row(
            "SELECT synthesis, stale, prefs FROM projects WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {SOURCE_COLUMNS} FROM project_sources s
             JOIN projects p ON p.pk = s.project_pk WHERE p.id = ?1 ORDER BY s.pk"
        ))?;
        let sources = stmt
            .query_map([id], source_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Some(ProjectDetail {
            project,
            sources,
            synthesis: synthesis.map(|s| serde_json::from_str(&s)).transpose()?,
            stale,
            // Unreadable choices are dropped rather than hiding the project.
            prefs: prefs
                .and_then(|p| serde_json::from_str(&p).ok())
                .unwrap_or_default(),
        }))
    }

    /// The user's choices on a project.
    pub fn project_prefs(&self, id: &str) -> Result<ProjectPrefs> {
        let json: Option<Option<String>> = self
            .conn()
            .query_row("SELECT prefs FROM projects WHERE id = ?1", [id], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(json) = json else {
            return Err(not_found(id));
        };
        Ok(json
            .and_then(|p| serde_json::from_str(&p).ok())
            .unwrap_or_default())
    }

    /// Stores the user's choices (the synthesis does not become stale:
    /// they only change how it is shown).
    pub fn set_project_prefs(&self, id: &str, prefs: &ProjectPrefs) -> Result<()> {
        let json = serde_json::to_string(prefs)?;
        let n = self.conn().execute(
            "UPDATE projects SET prefs = ?2 WHERE id = ?1",
            params![id, json],
        )?;
        if n == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }

    /// Changes the user's choices in place.
    pub fn update_project_prefs(
        &self,
        id: &str,
        change: impl FnOnce(&mut ProjectPrefs),
    ) -> Result<ProjectPrefs> {
        let mut prefs = self.project_prefs(id)?;
        change(&mut prefs);
        self.set_project_prefs(id, &prefs)?;
        Ok(prefs)
    }

    fn touch(conn: &Connection, project_id: &str, stale: bool) -> Result<()> {
        conn.execute(
            "UPDATE projects SET updated_ms = ?2, stale = stale OR ?3 WHERE id = ?1",
            params![project_id, time::now_ms(), stale],
        )?;
        Ok(())
    }

    /// Adds a source to a project, queued.
    pub fn add_project_source(
        &self,
        project_id: &str,
        input: &SourceInput,
        title: &str,
    ) -> Result<ProjectSource> {
        let title = clean_title(title).unwrap_or_else(|_| "Source".to_owned());
        let id = new_id("ps");
        let conn = self.conn();
        let n = conn.execute(
            "INSERT INTO project_sources (id, project_pk, input, title, status, added_ms)
             SELECT ?2, pk, ?3, ?4, 'queued', ?5 FROM projects WHERE id = ?1",
            params![
                project_id,
                id,
                serde_json::to_string(input)?,
                title,
                time::now_ms()
            ],
        )?;
        if n == 0 {
            return Err(not_found(project_id));
        }
        Self::touch(&conn, project_id, true)?;
        Self::source_in(&conn, &id)?.ok_or_else(|| not_found(&id))
    }

    fn source_in(conn: &Connection, id: &str) -> Result<Option<ProjectSource>> {
        Ok(conn
            .query_row(
                &format!(
                    "SELECT {SOURCE_COLUMNS} FROM project_sources s
                     JOIN projects p ON p.pk = s.project_pk WHERE s.id = ?1"
                ),
                [id],
                source_from_row,
            )
            .optional()?)
    }

    pub fn project_source(&self, id: &str) -> Result<Option<ProjectSource>> {
        Self::source_in(&self.conn(), id)
    }

    fn update_source(
        &self,
        id: &str,
        sql: &str,
        values: &[&dyn rusqlite::ToSql],
        stale: bool,
    ) -> Result<ProjectSource> {
        let conn = self.conn();
        let mut all: Vec<&dyn rusqlite::ToSql> = vec![&id];
        all.extend_from_slice(values);
        let n = conn.execute(
            &format!("UPDATE project_sources SET {sql} WHERE id = ?1"),
            all.as_slice(),
        )?;
        if n == 0 {
            return Err(not_found(id));
        }
        let source = Self::source_in(&conn, id)?.ok_or_else(|| not_found(id))?;
        Self::touch(&conn, &source.project_id, stale)?;
        Ok(source)
    }

    /// Moves a source along the queue; `error` is kept only for
    /// [`SourceStatus::Error`].
    pub fn set_source_status(
        &self,
        id: &str,
        status: SourceStatus,
        error: Option<&str>,
    ) -> Result<ProjectSource> {
        let error = error.filter(|_| status == SourceStatus::Error);
        self.update_source(
            id,
            "status = ?2, error = ?3",
            &[&status.as_str(), &error],
            false,
        )
    }

    pub fn set_source_title(&self, id: &str, title: &str) -> Result<ProjectSource> {
        let title = clean_title(title)?;
        self.update_source(id, "title = ?2", &[&title], false)
    }

    pub fn link_source_transcript(&self, id: &str, transcript_id: &str) -> Result<ProjectSource> {
        self.update_source(id, "transcript_id = ?2", &[&transcript_id], false)
    }

    pub fn link_source_document(&self, id: &str, document_id: &str) -> Result<ProjectSource> {
        self.update_source(id, "document_id = ?2", &[&document_id], false)
    }

    /// Caches (or clears) the themes of a source; the project synthesis
    /// becomes stale.
    pub fn set_source_themes(&self, id: &str, themes: Option<&[Theme]>) -> Result<ProjectSource> {
        let json = themes.map(serde_json::to_string).transpose()?;
        self.update_source(id, "themes = ?2", &[&json], true)
    }

    /// Caches (or clears) the ideas of a source; the project synthesis
    /// becomes stale.
    pub fn set_source_extract(
        &self,
        id: &str,
        extract: Option<&SourceExtract>,
    ) -> Result<ProjectSource> {
        let json = extract.map(serde_json::to_string).transpose()?;
        self.update_source(id, "extract = ?2", &[&json], true)
    }

    pub fn source_extract(&self, id: &str) -> Result<Option<SourceExtract>> {
        let json: Option<Option<String>> = self
            .conn()
            .query_row(
                "SELECT extract FROM project_sources WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(json
            .flatten()
            .map(|j| serde_json::from_str(&j))
            .transpose()?)
    }

    /// The ready sources of a project with their cached ideas and themes
    /// (sources that have neither are left out).
    pub fn project_material(&self, project_id: &str) -> Result<Vec<SourceMaterial>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SOURCE_COLUMNS}, s.themes, s.extract FROM project_sources s
             JOIN projects p ON p.pk = s.project_pk
             WHERE p.id = ?1 AND s.status = 'ready'
               AND (s.themes IS NOT NULL OR s.extract IS NOT NULL) ORDER BY s.pk"
        ))?;
        let rows = stmt.query_map([project_id], |r| {
            Ok((
                source_from_row(r)?,
                r.get::<_, Option<String>>(10)?,
                r.get::<_, Option<String>>(11)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (source, themes, extract) = row?;
            out.push(SourceMaterial {
                source,
                themes: themes
                    .map(|t| serde_json::from_str(&t))
                    .transpose()?
                    .unwrap_or_default(),
                extract: extract.map(|e| serde_json::from_str(&e)).transpose()?,
            });
        }
        Ok(out)
    }

    pub fn source_themes(&self, id: &str) -> Result<Option<Vec<Theme>>> {
        let json: Option<Option<String>> = self
            .conn()
            .query_row(
                "SELECT themes FROM project_sources WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        Ok(json
            .flatten()
            .map(|j| serde_json::from_str(&j))
            .transpose()?)
    }

    /// Removes a source (and its document); the synthesis becomes stale.
    pub fn remove_project_source(&self, id: &str) -> Result<bool> {
        let Some(source) = self.project_source(id)? else {
            return Ok(false);
        };
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        if let Some(doc) = &source.document_id {
            tx.execute("DELETE FROM documents WHERE id = ?1", [doc])?;
        }
        tx.execute("DELETE FROM project_sources WHERE id = ?1", [id])?;
        Self::touch(&tx, &source.project_id, true)?;
        tx.commit()?;
        Ok(true)
    }

    /// The queued sources of every project, oldest first.
    pub fn queued_sources(&self) -> Result<Vec<ProjectSource>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SOURCE_COLUMNS} FROM project_sources s
             JOIN projects p ON p.pk = s.project_pk
             WHERE s.status = 'queued' ORDER BY s.pk"
        ))?;
        let rows = stmt.query_map([], source_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The oldest queued source of any project.
    pub fn next_queued_source(&self) -> Result<Option<ProjectSource>> {
        Ok(self.queued_sources()?.into_iter().next())
    }

    /// Sources left half-way by a previous run go back to the queue.
    pub fn requeue_interrupted_sources(&self) -> Result<usize> {
        Ok(self.conn().execute(
            "UPDATE project_sources SET status = 'queued', error = NULL
             WHERE status IN ('transcribing', 'summarizing')",
            [],
        )?)
    }

    /// The ready sources of a project with their cached themes.
    pub fn project_themes(&self, project_id: &str) -> Result<Vec<(ProjectSource, Vec<Theme>)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT {SOURCE_COLUMNS}, s.themes FROM project_sources s
             JOIN projects p ON p.pk = s.project_pk
             WHERE p.id = ?1 AND s.status = 'ready' AND s.themes IS NOT NULL ORDER BY s.pk"
        ))?;
        let rows = stmt.query_map([project_id], |r| {
            Ok((source_from_row(r)?, r.get::<_, String>(10)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (source, themes) = row?;
            out.push((source, serde_json::from_str(&themes)?));
        }
        Ok(out)
    }

    /// Projects whose synthesis must be written again and that have no
    /// source left in the queue.
    pub fn stale_projects(&self) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT p.id FROM projects p WHERE p.stale AND NOT EXISTS (
                 SELECT 1 FROM project_sources s WHERE s.project_pk = p.pk
                 AND s.status IN ('queued', 'transcribing', 'summarizing'))
             ORDER BY p.updated_ms",
        )?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Marks a project for a new synthesis (« Régénérer »).
    pub fn mark_project_stale(&self, id: &str) -> Result<()> {
        let n = self
            .conn()
            .execute("UPDATE projects SET stale = 1 WHERE id = ?1", [id])?;
        if n == 0 {
            return Err(not_found(id));
        }
        Ok(())
    }

    /// Stores (or clears) the project synthesis; it is no longer stale.
    pub fn set_project_synthesis(
        &self,
        id: &str,
        synthesis: Option<&ProjectSynthesis>,
    ) -> Result<ProjectItem> {
        let json = synthesis.map(serde_json::to_string).transpose()?;
        let conn = self.conn();
        let n = conn.execute(
            "UPDATE projects SET synthesis = ?2, stale = 0, updated_ms = ?3 WHERE id = ?1",
            params![id, json, time::now_ms()],
        )?;
        if n == 0 {
            return Err(not_found(id));
        }
        Self::project_in(&conn, id)?.ok_or_else(|| not_found(id))
    }
}
