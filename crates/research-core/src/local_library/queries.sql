-- name: source_bind
INSERT INTO library_sources(source_id,library_identity,scope) VALUES(:source_id,:library_identity,:scope) ON CONFLICT(source_id) DO UPDATE SET library_identity=excluded.library_identity,scope=excluded.scope;
-- name: origin_import
INSERT INTO library_origins(source_id,source_item_key,paper_id,source_version,raw_sha256,metadata_sha256,raw_json) VALUES(:source_id,:source_item_key,:paper_id,:source_version,:raw_sha256,:metadata_sha256,:raw_json) ON CONFLICT(source_id,source_item_key) DO UPDATE SET source_version=excluded.source_version,raw_sha256=excluded.raw_sha256,metadata_sha256=excluded.metadata_sha256,raw_json=excluded.raw_json,revision=library_origins.revision+1 WHERE excluded.source_version!=library_origins.source_version OR excluded.raw_sha256!=library_origins.raw_sha256 OR excluded.metadata_sha256!=library_origins.metadata_sha256 RETURNING paper_id,revision;
-- name: origin_get
SELECT paper_id,revision,source_version,raw_sha256 FROM library_origins WHERE source_id=:source_id AND source_item_key=:source_item_key;
-- name: paper_save
INSERT INTO papers(id,zotero_key,doi,title,normalized_title,metadata,triage,cached_at) VALUES(:paper_id,'',:doi,:title,:normalized_title,:metadata,'Inbox',:timestamp) ON CONFLICT(id) DO UPDATE SET doi=excluded.doi,title=excluded.title,normalized_title=excluded.normalized_title,metadata=excluded.metadata,cached_at=excluded.cached_at;
-- name: record_save
INSERT INTO library_records(paper_id,search_text,created_at,updated_at) VALUES(:paper_id,:search_text,:timestamp,:timestamp) ON CONFLICT(paper_id) DO UPDATE SET search_text=excluded.search_text,updated_at=excluded.updated_at,revision=library_records.revision+1;
-- name: origin_archive
INSERT INTO library_origin_versions(source_id,source_item_key,source_version,raw_sha256,metadata_sha256,raw_json,metadata) VALUES(:source_id,:source_item_key,:source_version,:raw_sha256,:metadata_sha256,:raw_json,:metadata);
-- name: record_cas
UPDATE library_records SET revision=revision+1,updated_at=:timestamp WHERE paper_id=:paper_id AND revision=:expected_revision RETURNING revision;
-- name: tags_clear
DELETE FROM library_record_tags WHERE paper_id=:paper_id;
-- name: tag_upsert
INSERT INTO library_tags(id,name,normalized_name) VALUES(:tag_id,:name,:normalized_name) ON CONFLICT(normalized_name) DO UPDATE SET normalized_name=excluded.normalized_name RETURNING id;
-- name: tag_assign
INSERT INTO library_record_tags(paper_id,tag_id) VALUES(:paper_id,:tag_id) ON CONFLICT DO NOTHING;
-- name: import_binding
SELECT library_identity,scope FROM library_sources WHERE source_id=:source_id;
-- name: import_match
SELECT o.paper_id,o.source_version,o.raw_sha256,o.metadata_sha256,r.revision
FROM library_origins o JOIN library_records r ON r.paper_id=o.paper_id
WHERE o.source_id=:source_id AND o.source_item_key=:item_key;
-- name: import_other_doi
SELECT EXISTS(SELECT 1 FROM papers p INDEXED BY papers_doi
JOIN library_origins o ON o.paper_id=p.id
WHERE p.doi=:doi AND (o.source_id!=:source_id OR o.source_item_key NOT IN (SELECT value FROM json_each(:keys))));
-- name: tags_list
SELECT t.id,t.name FROM library_tags t
WHERE EXISTS (SELECT 1 FROM library_record_tags rt WHERE rt.tag_id=t.id)
ORDER BY t.normalized_name,t.id;
-- name: tags_get
SELECT t.id,t.name FROM library_tags t JOIN library_record_tags rt ON rt.tag_id=t.id WHERE rt.paper_id=:paper_id ORDER BY t.normalized_name,t.id;
-- name: group_create
INSERT INTO library_groups(id,name,parent_id) VALUES(:group_id,:name,:parent_id);
-- name: group_move
UPDATE library_groups SET parent_id=:parent_id,revision=revision+1 WHERE id=:group_id AND revision=:expected_revision RETURNING revision;
-- name: groups_list
SELECT id,name,parent_id,revision FROM library_groups ORDER BY name,id;
-- name: memberships_clear
DELETE FROM library_group_members WHERE paper_id=:paper_id;
-- name: membership_add
INSERT INTO library_group_members(group_id,paper_id) VALUES(:group_id,:paper_id) ON CONFLICT DO NOTHING;
-- name: memberships_get
SELECT group_id FROM library_group_members WHERE paper_id=:paper_id ORDER BY group_id;
-- name: record_get
SELECT p.metadata,p.triage,r.revision,s.source_id,s.library_identity,s.scope,o.source_item_key,o.source_version,o.raw_sha256 FROM library_records r JOIN papers p ON p.id=r.paper_id JOIN library_origins o ON o.paper_id=r.paper_id JOIN library_sources s ON s.source_id=o.source_id WHERE r.paper_id=:paper_id;
-- name: records_list
WITH RECURSIVE selected_groups(id) AS (SELECT id FROM library_groups WHERE id=:group_id UNION SELECT g.id FROM library_groups g JOIN selected_groups sg ON g.parent_id=sg.id WHERE :include_descendants=1), filtered AS (SELECT p.id,p.metadata,p.triage,r.revision,r.updated_at FROM library_records r JOIN papers p ON p.id=r.paper_id WHERE (:query='' OR instr(r.search_text,:query)>0 OR EXISTS(SELECT 1 FROM library_record_tags rt JOIN library_tags t ON t.id=rt.tag_id WHERE rt.paper_id=r.paper_id AND instr(t.normalized_name,:query)>0)) AND (:tag_id='' OR EXISTS(SELECT 1 FROM library_record_tags rt WHERE rt.paper_id=r.paper_id AND rt.tag_id=:tag_id)) AND (:group_id='' OR EXISTS(SELECT 1 FROM library_group_members gm JOIN selected_groups sg ON gm.group_id=sg.id WHERE gm.paper_id=r.paper_id))) SELECT id,metadata,triage,revision FROM filtered ORDER BY updated_at DESC,id ASC LIMIT :limit OFFSET :offset;
-- name: records_count
WITH RECURSIVE selected_groups(id) AS (SELECT id FROM library_groups WHERE id=:group_id UNION SELECT g.id FROM library_groups g JOIN selected_groups sg ON g.parent_id=sg.id WHERE :include_descendants=1) SELECT count(*) FROM library_records r WHERE (:query='' OR instr(r.search_text,:query)>0 OR EXISTS(SELECT 1 FROM library_record_tags rt JOIN library_tags t ON t.id=rt.tag_id WHERE rt.paper_id=r.paper_id AND instr(t.normalized_name,:query)>0)) AND (:tag_id='' OR EXISTS(SELECT 1 FROM library_record_tags rt WHERE rt.paper_id=r.paper_id AND rt.tag_id=:tag_id)) AND (:group_id='' OR EXISTS(SELECT 1 FROM library_group_members gm JOIN selected_groups sg ON gm.group_id=sg.id WHERE gm.paper_id=r.paper_id));
