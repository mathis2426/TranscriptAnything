//! Versioned migrations. `PRAGMA user_version` holds the number of applied
//! migrations; each one runs in its own transaction. Never edit a released
//! migration: append a new one.

use rusqlite::Connection;

use crate::{Error, Result};

/// Migration `i` brings the schema from version `i` to `i + 1`.
pub(crate) const MIGRATIONS: &[&str] = &[
    // 1 — transcripts, segments and their full-text indexes.
    r#"
    CREATE TABLE transcripts (
        pk            INTEGER PRIMARY KEY,
        id            TEXT NOT NULL UNIQUE,
        title         TEXT NOT NULL,
        -- 'dictation' | 'import' | 'meeting'
        origin        TEXT NOT NULL,
        -- ta_core::transcript::SourceKind, JSON
        source        TEXT NOT NULL,
        created_at    TEXT NOT NULL,
        -- created_at as milliseconds since the Unix epoch (sorting)
        created_ms    INTEGER NOT NULL,
        updated_ms    INTEGER NOT NULL,
        duration      REAL NOT NULL,
        -- ta_core::lang::LanguageProfile, JSON
        profile       TEXT NOT NULL,
        -- Vec<Speaker>, Vec<Chapter>, Option<Summary>, JSON
        speakers      TEXT NOT NULL,
        chapters      TEXT NOT NULL,
        summary       TEXT,
        segment_count INTEGER NOT NULL,
        -- first characters of the text, for the lists
        preview       TEXT NOT NULL,
        -- optional retained audio (reference only)
        audio_path    TEXT
    );
    CREATE INDEX transcripts_created ON transcripts (created_ms DESC);
    CREATE INDEX transcripts_origin ON transcripts (origin, created_ms DESC);

    CREATE TABLE segments (
        id            INTEGER PRIMARY KEY,
        transcript_pk INTEGER NOT NULL REFERENCES transcripts (pk) ON DELETE CASCADE,
        -- position in Transcript::segments
        idx           INTEGER NOT NULL,
        segment_id    INTEGER NOT NULL,
        t0            REAL,
        t1            REAL,
        speaker       INTEGER,
        -- displayed text (cleaned layer), indexed by segments_fts
        text          TEXT NOT NULL,
        -- the whole ta_core::transcript::Segment (words, edits...), JSON
        data          TEXT NOT NULL,
        UNIQUE (transcript_pk, idx)
    );

    -- Accent-insensitive search: « reunion » finds « réunion ».
    CREATE VIRTUAL TABLE segments_fts USING fts5 (
        text,
        content = 'segments',
        content_rowid = 'id',
        tokenize = 'unicode61 remove_diacritics 2'
    );
    CREATE VIRTUAL TABLE titles_fts USING fts5 (
        title,
        content = 'transcripts',
        content_rowid = 'pk',
        tokenize = 'unicode61 remove_diacritics 2'
    );
    -- Deleted rows are really removed from the index (not just marked).
    INSERT INTO segments_fts (segments_fts, rank) VALUES ('secure-delete', 1);
    INSERT INTO titles_fts (titles_fts, rank) VALUES ('secure-delete', 1);

    CREATE TRIGGER segments_ai AFTER INSERT ON segments BEGIN
        INSERT INTO segments_fts (rowid, text) VALUES (new.id, new.text);
    END;
    CREATE TRIGGER segments_ad AFTER DELETE ON segments BEGIN
        INSERT INTO segments_fts (segments_fts, rowid, text) VALUES ('delete', old.id, old.text);
    END;
    CREATE TRIGGER segments_au AFTER UPDATE OF text ON segments BEGIN
        INSERT INTO segments_fts (segments_fts, rowid, text) VALUES ('delete', old.id, old.text);
        INSERT INTO segments_fts (rowid, text) VALUES (new.id, new.text);
    END;

    CREATE TRIGGER transcripts_ai AFTER INSERT ON transcripts BEGIN
        INSERT INTO titles_fts (rowid, title) VALUES (new.pk, new.title);
    END;
    CREATE TRIGGER transcripts_ad AFTER DELETE ON transcripts BEGIN
        INSERT INTO titles_fts (titles_fts, rowid, title) VALUES ('delete', old.pk, old.title);
    END;
    CREATE TRIGGER transcripts_au AFTER UPDATE OF title ON transcripts BEGIN
        INSERT INTO titles_fts (titles_fts, rowid, title) VALUES ('delete', old.pk, old.title);
        INSERT INTO titles_fts (rowid, title) VALUES (new.pk, new.title);
    END;
    "#,
    // 2 — how the text was produced (ta_core::transcript::Provenance, JSON;
    // NULL for older entries).
    r#"
    ALTER TABLE transcripts ADD COLUMN provenance TEXT;
    "#,
    // 3 — projects, their sources, and the documents added to them (text
    // split into anchored chunks, indexed like the segments).
    r#"
    CREATE TABLE documents (
        pk          INTEGER PRIMARY KEY,
        id          TEXT NOT NULL UNIQUE,
        title       TEXT NOT NULL,
        -- 'pdf' | 'docx' | 'text' | 'markdown' | 'web'
        kind        TEXT NOT NULL,
        -- file path or URL
        origin      TEXT NOT NULL,
        created_at  TEXT NOT NULL,
        created_ms  INTEGER NOT NULL,
        char_count  INTEGER NOT NULL,
        page_count  INTEGER,
        -- ta_core::project::SourceDigest, JSON
        digest      TEXT
    );
    CREATE TABLE document_chunks (
        id          INTEGER PRIMARY KEY,
        document_pk INTEGER NOT NULL REFERENCES documents (pk) ON DELETE CASCADE,
        idx         INTEGER NOT NULL,
        -- ta_core::project::Anchor, JSON
        anchor      TEXT,
        text        TEXT NOT NULL,
        UNIQUE (document_pk, idx)
    );
    CREATE VIRTUAL TABLE document_chunks_fts USING fts5 (
        text,
        content = 'document_chunks',
        content_rowid = 'id',
        tokenize = 'unicode61 remove_diacritics 2'
    );
    INSERT INTO document_chunks_fts (document_chunks_fts, rank) VALUES ('secure-delete', 1);
    CREATE TRIGGER document_chunks_ai AFTER INSERT ON document_chunks BEGIN
        INSERT INTO document_chunks_fts (rowid, text) VALUES (new.id, new.text);
    END;
    CREATE TRIGGER document_chunks_ad AFTER DELETE ON document_chunks BEGIN
        INSERT INTO document_chunks_fts (document_chunks_fts, rowid, text)
            VALUES ('delete', old.id, old.text);
    END;

    CREATE TABLE projects (
        pk          INTEGER PRIMARY KEY,
        id          TEXT NOT NULL UNIQUE,
        title       TEXT NOT NULL,
        created_at  TEXT NOT NULL,
        created_ms  INTEGER NOT NULL,
        updated_ms  INTEGER NOT NULL,
        -- ta_core::project::ProjectSynthesis, JSON
        synthesis   TEXT,
        -- the sources changed since the synthesis was written
        stale       INTEGER NOT NULL DEFAULT 0
    );
    CREATE TABLE project_sources (
        pk            INTEGER PRIMARY KEY,
        id            TEXT NOT NULL UNIQUE,
        project_pk    INTEGER NOT NULL REFERENCES projects (pk) ON DELETE CASCADE,
        -- ta_store::SourceInput, JSON
        input         TEXT NOT NULL,
        title         TEXT NOT NULL,
        -- ta_store::SourceStatus
        status        TEXT NOT NULL,
        error         TEXT,
        transcript_id TEXT,
        document_id   TEXT,
        -- Vec<ta_core::project::Theme>, JSON
        themes        TEXT,
        added_ms      INTEGER NOT NULL
    );
    CREATE INDEX project_sources_project ON project_sources (project_pk, pk);
    CREATE INDEX project_sources_status ON project_sources (status, pk);
    "#,
    // 4 — course sheet: ideas of each source (ta_core::project::SourceExtract,
    // JSON) and the user's choices on a project (ProjectPrefs, JSON).
    r#"
    ALTER TABLE project_sources ADD COLUMN extract TEXT;
    ALTER TABLE projects ADD COLUMN prefs TEXT;
    "#,
    // 5 — the multi-source projects and the documents added to them are gone
    // from the product: drop their tables and the full-text index (triggers
    // first, then the child tables, then the parents).
    r#"
    DROP TRIGGER IF EXISTS document_chunks_ai;
    DROP TRIGGER IF EXISTS document_chunks_ad;
    DROP TABLE IF EXISTS document_chunks_fts;
    DROP TABLE IF EXISTS document_chunks;
    DROP TABLE IF EXISTS documents;
    DROP TABLE IF EXISTS project_sources;
    DROP TABLE IF EXISTS projects;
    "#,
];

/// Schema version this build knows.
pub const SCHEMA_VERSION: u32 = MIGRATIONS.len() as u32;

pub fn version(conn: &Connection) -> Result<u32> {
    Ok(conn.pragma_query_value(None, "user_version", |r| r.get::<_, u32>(0))?)
}

/// Applies the missing migrations. A database written by a newer build is
/// refused rather than modified.
pub fn migrate(conn: &mut Connection) -> Result<u32> {
    let current = version(conn)?;
    if current > SCHEMA_VERSION {
        return Err(Error::FutureSchema {
            found: current,
            supported: SCHEMA_VERSION,
        });
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", (i + 1) as u32)?;
        tx.commit()?;
    }
    version(conn)
}
