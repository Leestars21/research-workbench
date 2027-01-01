-- Frozen from production 0.1.5 stage B commit 58982c402f8aa5de60c1d88b7d469787c5c2d869
-- Actual Schema 4 observed after production CLI upgraded published frozen Schema 3.
-- CLI SHA-256: c6023b72b711196920150e31542c0e6e5c2a8cf925110100c7f6613da2ef4786
-- Only DDL; synthetic rows are created by tests in isolated temporary directories.
-- No current-schema generation and no downgrade of current user_version.
-- Replay DDL derived only from actual production B Schema 4 sqlite_master.

-- SQLite internal objects and FTS shadow tables are automatically created.

PRAGMA foreign_keys=ON;

CREATE TABLE settings(key TEXT PRIMARY KEY,value TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE papers(id TEXT PRIMARY KEY,zotero_key TEXT NOT NULL DEFAULT '',doi TEXT NOT NULL DEFAULT '',title TEXT NOT NULL,normalized_title TEXT NOT NULL,metadata TEXT NOT NULL,triage TEXT NOT NULL DEFAULT 'Inbox',cached_at TEXT NOT NULL);

CREATE INDEX papers_doi ON papers(doi);

CREATE INDEX papers_zotero ON papers(zotero_key);

CREATE TABLE identifiers(kind TEXT NOT NULL,value TEXT NOT NULL,paper_id TEXT NOT NULL REFERENCES papers(id),PRIMARY KEY(kind,value));

CREATE TABLE collections(key TEXT PRIMARY KEY,data TEXT NOT NULL,cached_at TEXT NOT NULL);

CREATE TABLE attachments(key TEXT PRIMARY KEY,paper_id TEXT NOT NULL,data TEXT NOT NULL,cached_at TEXT NOT NULL);

CREATE TABLE notes(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL DEFAULT '',title TEXT NOT NULL,content TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE VIRTUAL TABLE notes_fts USING fts5(title,content,content='notes',content_rowid='rowid',tokenize='unicode61');

CREATE TRIGGER notes_insert AFTER INSERT ON notes BEGIN INSERT INTO notes_fts(rowid,title,content) VALUES(new.rowid,new.title,new.content); END;

CREATE TRIGGER notes_delete AFTER DELETE ON notes BEGIN INSERT INTO notes_fts(notes_fts,rowid,title,content) VALUES('delete',old.rowid,old.title,old.content); END;

CREATE TRIGGER notes_update AFTER UPDATE ON notes BEGIN INSERT INTO notes_fts(notes_fts,rowid,title,content) VALUES('delete',old.rowid,old.title,old.content); INSERT INTO notes_fts(rowid,title,content) VALUES(new.rowid,new.title,new.content); END;

CREATE TABLE annotations(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,data TEXT NOT NULL);

CREATE TABLE evidence(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,field TEXT NOT NULL,data TEXT NOT NULL);

CREATE TABLE chunks(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,text TEXT NOT NULL,page INTEGER,source TEXT NOT NULL,section TEXT NOT NULL DEFAULT '',parser_version TEXT NOT NULL DEFAULT '',fingerprint TEXT NOT NULL,attachment_key TEXT NOT NULL DEFAULT '',kind TEXT NOT NULL DEFAULT '',section_id TEXT NOT NULL DEFAULT '',block_index INTEGER,raw TEXT,quote_source TEXT NOT NULL DEFAULT '');

CREATE INDEX chunks_attachment ON chunks(paper_id,attachment_key);

CREATE VIRTUAL TABLE chunks_fts USING fts5(text,content='chunks',content_rowid='rowid',tokenize='unicode61');

CREATE TRIGGER chunks_insert AFTER INSERT ON chunks BEGIN INSERT INTO chunks_fts(rowid,text) VALUES(new.rowid,new.text); END;

CREATE TRIGGER chunks_delete AFTER DELETE ON chunks BEGIN INSERT INTO chunks_fts(chunks_fts,rowid,text) VALUES('delete',old.rowid,old.text); END;

CREATE TRIGGER chunks_update AFTER UPDATE ON chunks BEGIN INSERT INTO chunks_fts(chunks_fts,rowid,text) VALUES('delete',old.rowid,old.text); INSERT INTO chunks_fts(rowid,text) VALUES(new.rowid,new.text); END;

CREATE TABLE index_state(paper_id TEXT PRIMARY KEY,fingerprint TEXT NOT NULL,path TEXT NOT NULL,indexed_at TEXT NOT NULL);

CREATE TABLE projects(id TEXT PRIMARY KEY,data TEXT NOT NULL);

CREATE TABLE tasks(id TEXT PRIMARY KEY,data TEXT NOT NULL,status TEXT NOT NULL);

CREATE TABLE task_runs(id TEXT PRIMARY KEY,task_id TEXT NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,started_at TEXT NOT NULL,completed_at TEXT);

CREATE TABLE discovery_runs(id TEXT PRIMARY KEY,state TEXT NOT NULL,data TEXT NOT NULL,started_at TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE research_graphs(id TEXT PRIMARY KEY,name TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE source_attempts(id TEXT PRIMARY KEY,run_id TEXT NOT NULL,source TEXT NOT NULL,query TEXT NOT NULL,status TEXT NOT NULL,http_status INTEGER,count INTEGER,retries INTEGER NOT NULL DEFAULT 0,elapsed_ms INTEGER NOT NULL DEFAULT 0,created_at TEXT NOT NULL,error TEXT);

CREATE TABLE citations(source_id TEXT NOT NULL,target_id TEXT NOT NULL,data TEXT NOT NULL,PRIMARY KEY(source_id,target_id));

CREATE TABLE citation_contexts(id TEXT PRIMARY KEY,source_paper_id TEXT NOT NULL REFERENCES papers(id),target_paper_id TEXT NOT NULL REFERENCES papers(id),data TEXT NOT NULL);

CREATE INDEX citation_contexts_edge ON citation_contexts(source_paper_id,target_paper_id);

CREATE TABLE agent_sessions(id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE audit_log(id INTEGER PRIMARY KEY AUTOINCREMENT,module TEXT NOT NULL,message TEXT NOT NULL,created_at TEXT NOT NULL);

CREATE TABLE attachment_state(paper_id TEXT NOT NULL,attachment_key TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(paper_id,attachment_key));

CREATE TABLE paper_state(paper_id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE attachment_index(paper_id TEXT NOT NULL,attachment_key TEXT NOT NULL,parser TEXT NOT NULL,fingerprint TEXT NOT NULL,cache_dir TEXT NOT NULL DEFAULT '',data TEXT NOT NULL,indexed_at TEXT NOT NULL,PRIMARY KEY(paper_id,attachment_key,parser));

CREATE TABLE mineru_overrides(attachment_key TEXT NOT NULL,paper_id TEXT NOT NULL,cache_dir TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(paper_id,attachment_key));

CREATE TABLE source_versions(library_identity TEXT NOT NULL,paper_id TEXT NOT NULL,attachment_key TEXT NOT NULL,content_sha256 TEXT NOT NULL,status TEXT NOT NULL,data TEXT NOT NULL,checked_at TEXT NOT NULL,PRIMARY KEY(library_identity,paper_id,attachment_key,content_sha256));

CREATE TABLE zotero_sync_state(library_identity TEXT PRIMARY KEY,version INTEGER NOT NULL DEFAULT 0,data TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE reading_messages(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES agent_sessions(id),role TEXT NOT NULL,ordinal INTEGER NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(session_id,ordinal));

CREATE TABLE reading_attempts(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES agent_sessions(id),message_id TEXT NOT NULL REFERENCES reading_messages(id),status TEXT NOT NULL,sequence INTEGER NOT NULL DEFAULT 0,revision INTEGER NOT NULL DEFAULT 1,data TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE reading_events(attempt_id TEXT NOT NULL REFERENCES reading_attempts(id),event_id TEXT NOT NULL,PRIMARY KEY(attempt_id,event_id));

CREATE TABLE reading_notes(session_id TEXT PRIMARY KEY REFERENCES agent_sessions(id),note_id TEXT NOT NULL UNIQUE REFERENCES notes(id),revision INTEGER NOT NULL DEFAULT 1,data TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE note_projections(note_id TEXT PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,projected_hash TEXT NOT NULL DEFAULT '',target_hash TEXT NOT NULL,state TEXT NOT NULL DEFAULT 'pending',data TEXT NOT NULL DEFAULT '{}',updated_at TEXT NOT NULL);

CREATE TABLE note_sync_bindings(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES agent_sessions(id),note_id TEXT NOT NULL REFERENCES notes(id),data TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE note_sync_operations(id TEXT PRIMARY KEY,binding_id TEXT NOT NULL REFERENCES note_sync_bindings(id),revision INTEGER NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(binding_id,revision));

CREATE INDEX reading_attempts_session ON reading_attempts(session_id,message_id,updated_at);

CREATE INDEX note_sync_operations_state ON note_sync_operations(binding_id,state,revision);

CREATE TABLE research_works(paper_id TEXT PRIMARY KEY,openalex_id TEXT NOT NULL DEFAULT '',data TEXT NOT NULL,fetched_at TEXT NOT NULL);

CREATE INDEX research_works_openalex ON research_works(openalex_id);

CREATE TABLE research_extraction_runs(id TEXT PRIMARY KEY,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE research_extraction_tasks(run_id TEXT NOT NULL,paper_id TEXT NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(run_id,paper_id));

CREATE TABLE summaries(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,attachment_key TEXT NOT NULL DEFAULT '',version INTEGER NOT NULL,status TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE INDEX summaries_paper ON summaries(paper_id,version);

CREATE TABLE summary_templates(id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE summary_runs(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,status TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE INDEX summary_runs_paper ON summary_runs(paper_id,updated_at);

CREATE TABLE translations(key TEXT PRIMARY KEY,data TEXT NOT NULL,created_at TEXT NOT NULL);

CREATE TABLE journal_records(id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE local_trash(id TEXT PRIMARY KEY,kind TEXT NOT NULL,object_id TEXT NOT NULL,data TEXT NOT NULL,deleted_at TEXT NOT NULL,restored_at TEXT);

CREATE UNIQUE INDEX local_trash_active ON local_trash(kind,object_id) WHERE restored_at IS NULL;

CREATE TABLE model_runs(id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,module TEXT NOT NULL,object_id TEXT NOT NULL DEFAULT '',project_id TEXT NOT NULL DEFAULT '',state TEXT NOT NULL,revision INTEGER NOT NULL DEFAULT 1,request_fingerprint TEXT NOT NULL,data TEXT NOT NULL,started_at TEXT NOT NULL,updated_at TEXT NOT NULL,completed_at TEXT);

CREATE INDEX model_runs_origin ON model_runs(module,object_id,updated_at,id);

CREATE INDEX model_runs_project ON model_runs(project_id,updated_at,id);

PRAGMA user_version=4;
