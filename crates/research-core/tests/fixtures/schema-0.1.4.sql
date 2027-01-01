-- Frozen historical schema: v0.1.4 (e2bb74f0f0ac243ee453c53f4e866596e617d1f5)
-- Base schema plus every MODULE_SCHEMAS entry; Core::open sets user_version.


PRAGMA journal_mode=WAL;
PRAGMA foreign_keys=ON;
CREATE TABLE IF NOT EXISTS settings(key TEXT PRIMARY KEY,value TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS papers(id TEXT PRIMARY KEY,zotero_key TEXT NOT NULL DEFAULT '',doi TEXT NOT NULL DEFAULT '',title TEXT NOT NULL,normalized_title TEXT NOT NULL,metadata TEXT NOT NULL,triage TEXT NOT NULL DEFAULT 'Inbox',cached_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS papers_doi ON papers(doi);
CREATE INDEX IF NOT EXISTS papers_zotero ON papers(zotero_key);
CREATE TABLE IF NOT EXISTS identifiers(kind TEXT NOT NULL,value TEXT NOT NULL,paper_id TEXT NOT NULL REFERENCES papers(id),PRIMARY KEY(kind,value));
CREATE TABLE IF NOT EXISTS collections(key TEXT PRIMARY KEY,data TEXT NOT NULL,cached_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS attachments(key TEXT PRIMARY KEY,paper_id TEXT NOT NULL,data TEXT NOT NULL,cached_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS notes(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL DEFAULT '',title TEXT NOT NULL,content TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE VIRTUAL TABLE IF NOT EXISTS notes_fts USING fts5(title,content,content='notes',content_rowid='rowid',tokenize='unicode61');
CREATE TRIGGER IF NOT EXISTS notes_insert AFTER INSERT ON notes BEGIN INSERT INTO notes_fts(rowid,title,content) VALUES(new.rowid,new.title,new.content); END;
CREATE TRIGGER IF NOT EXISTS notes_delete AFTER DELETE ON notes BEGIN INSERT INTO notes_fts(notes_fts,rowid,title,content) VALUES('delete',old.rowid,old.title,old.content); END;
CREATE TRIGGER IF NOT EXISTS notes_update AFTER UPDATE ON notes BEGIN INSERT INTO notes_fts(notes_fts,rowid,title,content) VALUES('delete',old.rowid,old.title,old.content); INSERT INTO notes_fts(rowid,title,content) VALUES(new.rowid,new.title,new.content); END;
CREATE TABLE IF NOT EXISTS annotations(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS evidence(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,field TEXT NOT NULL,data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS chunks(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,text TEXT NOT NULL,page INTEGER,source TEXT NOT NULL,section TEXT NOT NULL DEFAULT '',parser_version TEXT NOT NULL DEFAULT '',fingerprint TEXT NOT NULL,attachment_key TEXT NOT NULL DEFAULT '',kind TEXT NOT NULL DEFAULT '',section_id TEXT NOT NULL DEFAULT '',block_index INTEGER,raw TEXT,quote_source TEXT NOT NULL DEFAULT '');
CREATE INDEX IF NOT EXISTS chunks_attachment ON chunks(paper_id,attachment_key);
CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(text,content='chunks',content_rowid='rowid',tokenize='unicode61');
CREATE TRIGGER IF NOT EXISTS chunks_insert AFTER INSERT ON chunks BEGIN INSERT INTO chunks_fts(rowid,text) VALUES(new.rowid,new.text); END;
CREATE TRIGGER IF NOT EXISTS chunks_delete AFTER DELETE ON chunks BEGIN INSERT INTO chunks_fts(chunks_fts,rowid,text) VALUES('delete',old.rowid,old.text); END;
CREATE TRIGGER IF NOT EXISTS chunks_update AFTER UPDATE ON chunks BEGIN INSERT INTO chunks_fts(chunks_fts,rowid,text) VALUES('delete',old.rowid,old.text); INSERT INTO chunks_fts(rowid,text) VALUES(new.rowid,new.text); END;
CREATE TABLE IF NOT EXISTS index_state(paper_id TEXT PRIMARY KEY,fingerprint TEXT NOT NULL,path TEXT NOT NULL,indexed_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS projects(id TEXT PRIMARY KEY,data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS tasks(id TEXT PRIMARY KEY,data TEXT NOT NULL,status TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS task_runs(id TEXT PRIMARY KEY,task_id TEXT NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,started_at TEXT NOT NULL,completed_at TEXT);
CREATE TABLE IF NOT EXISTS discovery_runs(id TEXT PRIMARY KEY,state TEXT NOT NULL,data TEXT NOT NULL,started_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS research_graphs(id TEXT PRIMARY KEY,name TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS source_attempts(id TEXT PRIMARY KEY,run_id TEXT NOT NULL,source TEXT NOT NULL,query TEXT NOT NULL,status TEXT NOT NULL,http_status INTEGER,count INTEGER,retries INTEGER NOT NULL DEFAULT 0,elapsed_ms INTEGER NOT NULL DEFAULT 0,created_at TEXT NOT NULL,error TEXT);
CREATE TABLE IF NOT EXISTS citations(source_id TEXT NOT NULL,target_id TEXT NOT NULL,data TEXT NOT NULL,PRIMARY KEY(source_id,target_id));
CREATE TABLE IF NOT EXISTS citation_contexts(id TEXT PRIMARY KEY,source_paper_id TEXT NOT NULL REFERENCES papers(id),target_paper_id TEXT NOT NULL REFERENCES papers(id),data TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS citation_contexts_edge ON citation_contexts(source_paper_id,target_paper_id);
CREATE TABLE IF NOT EXISTS agent_sessions(id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS audit_log(id INTEGER PRIMARY KEY AUTOINCREMENT,module TEXT NOT NULL,message TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS attachment_state(paper_id TEXT NOT NULL,attachment_key TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(paper_id,attachment_key));
CREATE TABLE IF NOT EXISTS paper_state(paper_id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS attachment_index(paper_id TEXT NOT NULL,attachment_key TEXT NOT NULL,parser TEXT NOT NULL,fingerprint TEXT NOT NULL,cache_dir TEXT NOT NULL DEFAULT '',data TEXT NOT NULL,indexed_at TEXT NOT NULL,PRIMARY KEY(paper_id,attachment_key,parser));
CREATE TABLE IF NOT EXISTS mineru_overrides(attachment_key TEXT NOT NULL,paper_id TEXT NOT NULL,cache_dir TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(paper_id,attachment_key));

-- MODULE_SCHEMAS: context


-- MODULE_SCHEMAS: diagnostics


-- MODULE_SCHEMAS: providers


-- MODULE_SCHEMAS: research
CREATE TABLE IF NOT EXISTS research_works(paper_id TEXT PRIMARY KEY,openalex_id TEXT NOT NULL DEFAULT '',data TEXT NOT NULL,fetched_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS research_works_openalex ON research_works(openalex_id);
CREATE TABLE IF NOT EXISTS research_extraction_runs(id TEXT PRIMARY KEY,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS research_extraction_tasks(run_id TEXT NOT NULL,paper_id TEXT NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(run_id,paper_id));

-- MODULE_SCHEMAS: summaries
CREATE TABLE IF NOT EXISTS summaries(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,attachment_key TEXT NOT NULL DEFAULT '',version INTEGER NOT NULL,status TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS summaries_paper ON summaries(paper_id,version);
CREATE TABLE IF NOT EXISTS summary_templates(id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS summary_runs(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,status TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS summary_runs_paper ON summary_runs(paper_id,updated_at);

-- MODULE_SCHEMAS: translate
CREATE TABLE IF NOT EXISTS translations(key TEXT PRIMARY KEY,data TEXT NOT NULL,created_at TEXT NOT NULL);

PRAGMA user_version=2;
