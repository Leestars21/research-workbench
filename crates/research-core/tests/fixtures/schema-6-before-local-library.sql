-- Frozen schema-6 DDL from canonical 68d539f0eadd825d8addc63b0089e962f06caa79; no real records.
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
CREATE TABLE IF NOT EXISTS source_versions(library_identity TEXT NOT NULL,paper_id TEXT NOT NULL,attachment_key TEXT NOT NULL,content_sha256 TEXT NOT NULL,status TEXT NOT NULL,data TEXT NOT NULL,checked_at TEXT NOT NULL,PRIMARY KEY(library_identity,paper_id,attachment_key,content_sha256));
CREATE TABLE IF NOT EXISTS zotero_sync_state(library_identity TEXT PRIMARY KEY,version INTEGER NOT NULL DEFAULT 0,data TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS reading_messages(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES agent_sessions(id),role TEXT NOT NULL,ordinal INTEGER NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(session_id,ordinal));
CREATE TABLE IF NOT EXISTS reading_attempts(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES agent_sessions(id),message_id TEXT NOT NULL REFERENCES reading_messages(id),status TEXT NOT NULL,sequence INTEGER NOT NULL DEFAULT 0,revision INTEGER NOT NULL DEFAULT 1,data TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS reading_events(attempt_id TEXT NOT NULL REFERENCES reading_attempts(id),event_id TEXT NOT NULL,PRIMARY KEY(attempt_id,event_id));
CREATE TABLE IF NOT EXISTS reading_notes(session_id TEXT PRIMARY KEY REFERENCES agent_sessions(id),note_id TEXT NOT NULL UNIQUE REFERENCES notes(id),revision INTEGER NOT NULL DEFAULT 1,data TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS note_projections(note_id TEXT PRIMARY KEY REFERENCES notes(id) ON DELETE CASCADE,projected_hash TEXT NOT NULL DEFAULT '',target_hash TEXT NOT NULL,state TEXT NOT NULL DEFAULT 'pending',data TEXT NOT NULL DEFAULT '{}',updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS note_sync_bindings(id TEXT PRIMARY KEY,session_id TEXT NOT NULL REFERENCES agent_sessions(id),note_id TEXT NOT NULL REFERENCES notes(id),data TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS note_sync_operations(id TEXT PRIMARY KEY,binding_id TEXT NOT NULL REFERENCES note_sync_bindings(id),revision INTEGER NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,UNIQUE(binding_id,revision));
CREATE INDEX IF NOT EXISTS reading_attempts_session ON reading_attempts(session_id,message_id,updated_at);
CREATE INDEX IF NOT EXISTS note_sync_operations_state ON note_sync_operations(binding_id,state,revision);

CREATE TABLE IF NOT EXISTS research_works(paper_id TEXT PRIMARY KEY,openalex_id TEXT NOT NULL DEFAULT '',data TEXT NOT NULL,fetched_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS research_works_openalex ON research_works(openalex_id);
CREATE TABLE IF NOT EXISTS research_extraction_runs(id TEXT PRIMARY KEY,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS research_extraction_tasks(run_id TEXT NOT NULL,paper_id TEXT NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(run_id,paper_id));

CREATE TABLE IF NOT EXISTS summaries(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,attachment_key TEXT NOT NULL DEFAULT '',version INTEGER NOT NULL,status TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS summaries_paper ON summaries(paper_id,version);
CREATE TABLE IF NOT EXISTS summary_templates(id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS summary_runs(id TEXT PRIMARY KEY,paper_id TEXT NOT NULL,status TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS summary_runs_paper ON summary_runs(paper_id,updated_at);

CREATE TABLE IF NOT EXISTS translations(key TEXT PRIMARY KEY,data TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS journal_records(id TEXT PRIMARY KEY,data TEXT NOT NULL,updated_at TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS local_trash(id TEXT PRIMARY KEY,kind TEXT NOT NULL,object_id TEXT NOT NULL,data TEXT NOT NULL,deleted_at TEXT NOT NULL,restored_at TEXT);
CREATE UNIQUE INDEX IF NOT EXISTS local_trash_active ON local_trash(kind,object_id) WHERE restored_at IS NULL;

CREATE TABLE IF NOT EXISTS model_runs(id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,module TEXT NOT NULL,object_id TEXT NOT NULL DEFAULT '',project_id TEXT NOT NULL DEFAULT '',state TEXT NOT NULL,revision INTEGER NOT NULL DEFAULT 1,request_fingerprint TEXT NOT NULL,data TEXT NOT NULL,started_at TEXT NOT NULL,updated_at TEXT NOT NULL,completed_at TEXT);
CREATE INDEX IF NOT EXISTS model_runs_origin ON model_runs(module,object_id,updated_at,id);
CREATE INDEX IF NOT EXISTS model_runs_project ON model_runs(project_id,updated_at,id);
CREATE TABLE IF NOT EXISTS native_agent_turns(run_id TEXT PRIMARY KEY,revoked INTEGER NOT NULL DEFAULT 0,data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS native_agent_attempts(attempt_id TEXT PRIMARY KEY NOT NULL,run_id TEXT NOT NULL REFERENCES model_runs(id),workspace_id TEXT NOT NULL,turn_index INTEGER NOT NULL CHECK(turn_index>=0),state TEXT NOT NULL CHECK(state IN ('reserved','consumed','response','unknown','tool-ready','completed')),revision INTEGER NOT NULL DEFAULT 1 CHECK(revision>0),run_revision INTEGER NOT NULL,request_fingerprint TEXT NOT NULL,route TEXT NOT NULL,created_at TEXT NOT NULL,consumed_at TEXT,settled_at TEXT,response_calls TEXT NOT NULL DEFAULT '[]');
CREATE UNIQUE INDEX IF NOT EXISTS native_agent_attempt_turn ON native_agent_attempts(run_id,turn_index);
CREATE UNIQUE INDEX IF NOT EXISTS native_agent_attempt_active ON native_agent_attempts(run_id) WHERE state IN ('reserved','consumed','response','unknown');

CREATE TABLE IF NOT EXISTS skill_packages(id TEXT PRIMARY KEY,origin TEXT NOT NULL,builtin_id TEXT,current_revision INTEGER NOT NULL,data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS skill_versions(skill_id TEXT NOT NULL,revision INTEGER NOT NULL,tree_hash TEXT NOT NULL,relative_root TEXT NOT NULL,manifest TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,action TEXT NOT NULL,source_revision INTEGER,PRIMARY KEY(skill_id,revision));
CREATE INDEX IF NOT EXISTS skill_versions_tree ON skill_versions(skill_id,tree_hash,revision);

CREATE TABLE IF NOT EXISTS project_knowledge_files(id TEXT PRIMARY KEY,project_id TEXT NOT NULL,name TEXT NOT NULL,current_version TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE UNIQUE INDEX IF NOT EXISTS project_knowledge_name ON project_knowledge_files(project_id,name);
CREATE TABLE IF NOT EXISTS project_knowledge_versions(file_id TEXT NOT NULL,version TEXT NOT NULL,project_id TEXT NOT NULL,relative_root TEXT NOT NULL,tree_hash TEXT NOT NULL,manifest TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,PRIMARY KEY(file_id,version));
CREATE INDEX IF NOT EXISTS project_knowledge_versions_project ON project_knowledge_versions(project_id,file_id,version);

CREATE TABLE IF NOT EXISTS journal_club_runs(id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,request_fingerprint TEXT NOT NULL,revision INTEGER NOT NULL,state TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL,updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS journal_club_runs_workspace ON journal_club_runs(workspace_id,updated_at,id);
CREATE TABLE IF NOT EXISTS journal_club_steps(run_id TEXT NOT NULL REFERENCES journal_club_runs(id),id TEXT NOT NULL,ordinal INTEGER NOT NULL,model_run_id TEXT NOT NULL UNIQUE,state TEXT NOT NULL,revision INTEGER NOT NULL,data TEXT NOT NULL,PRIMARY KEY(run_id,id),UNIQUE(run_id,ordinal));

CREATE TABLE IF NOT EXISTS journal_club_assets(id TEXT PRIMARY KEY,run_id TEXT NOT NULL REFERENCES journal_club_runs(id),relative_root TEXT NOT NULL,tree_hash TEXT NOT NULL,manifest TEXT NOT NULL,data TEXT NOT NULL,created_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS journal_club_assets_run ON journal_club_assets(run_id,id);
PRAGMA user_version=6;
